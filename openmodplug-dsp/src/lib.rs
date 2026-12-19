//! Resampling and ramping primitives.
//!
//! The resampler is a pure function of a sample position: it never owns voice
//! state, so the sequencer decides how loop points and sample ends behave
//! through the [`SampleSource`] implementation it passes in.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;

use alloc::vec::Vec;
use core::f64::consts::PI;

/// Taps per output sample for [`InterpolationMode::WindowedSinc8`].
pub const SINC_TAPS: usize = 8;
/// Phase resolution of the windowed-sinc table.
pub const SINC_PHASES: usize = 4096;

/// Resampling interpolation used when reading samples at fractional positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum InterpolationMode {
    /// 1-tap zero-order hold.
    Nearest,
    /// 2-tap linear.
    Linear,
    /// 4-tap Catmull-Rom cubic.
    Cubic,
    /// 8-tap Kaiser-windowed sinc, 4096 phases.
    WindowedSinc8,
}

/// Random access to a sample as `f32`, already scaled to roughly `-1..=1`.
///
/// Out-of-range indices must yield silence so the interpolators can read past
/// the end of a one-shot sample without special cases.
pub trait SampleSource {
    /// Returns the sample value at `index`, or `0.0` if `index` is out of range.
    fn sample(&self, index: i64) -> f32;
}

/// Precomputed polyphase windowed-sinc bank.
///
/// Each phase's weights are normalised to unity DC gain, which keeps a
/// constant waveform at constant level regardless of the fractional playback
/// position (no per-phase volume ripple).
pub struct SincTable {
    coeffs: Vec<f32>,
}

impl SincTable {
    /// Builds the Kaiser-windowed sinc table ([`SINC_PHASES`] phases of [`SINC_TAPS`] taps).
    pub fn new() -> Self {
        // Kaiser beta 8.0: ~-80 dB stopband, the usual tracker compromise
        // between alias rejection and transient smearing.
        const BETA: f64 = 8.0;
        let half = SINC_TAPS as f64 / 2.0;
        let i0_beta = bessel_i0(BETA);
        let mut coeffs = alloc::vec![0.0f32; SINC_PHASES * SINC_TAPS];

        for phase in 0..SINC_PHASES {
            let frac = phase as f64 / SINC_PHASES as f64;
            let mut sum = 0.0f64;
            for tap in 0..SINC_TAPS {
                // Tap distance from the output position: -3-frac .. 4-frac,
                // i.e. centred on the 4th sample.
                let d = tap as f64 - (half - 1.0) - frac;
                let x = d / half;
                let window = if x.abs() >= 1.0 {
                    0.0
                } else {
                    bessel_i0(BETA * libm::sqrt(1.0 - x * x)) / i0_beta
                };
                let sinc = if d == 0.0 {
                    1.0
                } else {
                    let a = PI * d;
                    libm::sin(a) / a
                };
                let w = sinc * window;
                coeffs[phase * SINC_TAPS + tap] = w as f32;
                sum += w;
            }
            for tap in 0..SINC_TAPS {
                coeffs[phase * SINC_TAPS + tap] =
                    (coeffs[phase * SINC_TAPS + tap] as f64 / sum) as f32;
            }
        }

        Self { coeffs }
    }

    /// Weights for the phase closest to `frac` (0.0..1.0).
    pub fn weights(&self, frac: f64) -> &[f32] {
        let phase = if frac <= 0.0 {
            0
        } else if frac >= 1.0 {
            SINC_PHASES - 1
        } else {
            (frac * SINC_PHASES as f64) as usize
        };
        &self.coeffs[phase * SINC_TAPS..phase * SINC_TAPS + SINC_TAPS]
    }
}

impl Default for SincTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Resamples `src` at fractional frame position `pos`.
pub fn interpolate<S: SampleSource + ?Sized>(
    mode: InterpolationMode,
    table: &SincTable,
    src: &S,
    pos: f64,
) -> f32 {
    let base = libm::floor(pos);
    let t = (pos - base) as f32;
    let i = base as i64;

    match mode {
        InterpolationMode::Nearest => src.sample(i),
        InterpolationMode::Linear => {
            // libopenmpt's default integer mixer truncates the phase to 14
            // bits and does the interpolation in 16-bit sample units.
            let a = libm::roundf(src.sample(i) * 32768.0) as i64;
            let b = libm::roundf(src.sample(i + 1) * 32768.0) as i64;
            let lo = (((pos - base) * 4294967296.0) as u64) & 0xFFFF_FFFF;
            let fract = (lo >> 18) as i64;
            let out = a + ((fract * (b - a)) / 16384);
            out as f32 / 32768.0
        }
        InterpolationMode::Cubic => {
            let p0 = src.sample(i - 1);
            let p1 = src.sample(i);
            let p2 = src.sample(i + 1);
            let p3 = src.sample(i + 2);
            let c1 = 0.5 * (p2 - p0);
            let c2 = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
            let c3 = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
            ((c3 * t + c2) * t + c1) * t + p1
        }
        InterpolationMode::WindowedSinc8 => {
            let weights = table.weights(t as f64);
            let first = i - (SINC_TAPS as i64 / 2 - 1);
            let mut acc = 0.0f32;
            for (tap, weight) in weights.iter().enumerate() {
                acc += weight * src.sample(first + tap as i64);
            }
            acc
        }
    }
}

/// Converts a linear gain to libopenmpt's integer volume units. OpenMPT
/// stores channel gains with a resolution of 1/4096, so ramps also operate
/// on this integer grid.
pub fn gain_units(value: f32) -> i32 {
    libm::roundf(value.clamp(0.0, 524287.0 / 4096.0) * 4096.0) as i32
}

/// Linear ramp with a per-frame step, used for click-free volume and pan
/// changes. Mirrors libopenmpt's 20.12 fixed-point volume ramp so start
/// values, per-frame truncation and the final snap match the reference.
#[derive(Debug, Clone, Copy)]
pub struct Ramp {
    /// Current ramp volume in 20.12 fixed point (integer volume units << 12).
    value: i32,
    /// Target in integer volume units (1/4096 gain).
    target: i32,
    /// Per-frame increment in 20.12 fixed point.
    step: i32,
    /// Frames left in the current ramp.
    remaining: u32,
}

impl Ramp {
    /// Creates a ramp resting at gain `value`, with no ramp pending.
    pub fn new(value: f32) -> Self {
        let units = gain_units(value);
        Self {
            value: units << 12,
            target: units,
            step: 0,
            remaining: 0,
        }
    }

    /// Jumps to `value` immediately and clears any pending ramp.
    pub fn reset(&mut self, value: f32) {
        let units = gain_units(value);
        self.value = units << 12;
        self.target = units;
        self.step = 0;
        self.remaining = 0;
    }

    /// Starts a ramp towards `target` over `frames` output frames.
    /// `frames == 0` jumps immediately.
    pub fn set(&mut self, target: f32, frames: u32) {
        let new_units = gain_units(target);
        let old_units = self.value >> 12;
        if frames == 0 || new_units == old_units {
            self.value = new_units << 12;
            self.target = new_units;
            self.step = 0;
            self.remaining = 0;
            return;
        }
        let delta = (new_units as i64 - old_units as i64) * 4096;
        let step = (delta / frames as i64) as i32;
        if step == 0 {
            self.value = new_units << 12;
            self.target = new_units;
            self.step = 0;
            self.remaining = 0;
            return;
        }
        let adjustment = ((step as i64 * frames as i64) / 4096) as i32;
        let start = new_units - adjustment;
        self.value = start << 12;
        self.target = new_units;
        self.step = step;
        self.remaining = frames;
    }

    /// Current gain in integer 1/4096 volume units. This matches OpenMPT's
    /// `leftVol`/`rightVol`, which are updated to the truncated ramp value
    /// after mixing.
    pub fn units(&self) -> i32 {
        self.value >> 12
    }

    /// Advances one frame and returns the new gain.
    pub fn tick(&mut self) -> f32 {
        if self.remaining > 0 {
            self.value = self.value.wrapping_add(self.step);
            self.remaining -= 1;
            let gain = (self.value >> 12) as f32 * (1.0 / 4096.0);
            if self.remaining == 0 {
                self.value = self.target << 12;
                self.step = 0;
            }
            return gain;
        }
        (self.value >> 12) as f32 * (1.0 / 4096.0)
    }

    /// Starts OpenMPT's `FadeSong` ramp: from the current integer gain
    /// straight towards zero over `frames` frames.
    pub fn fade_to_zero(&mut self, frames: u32) {
        if frames == 0 {
            self.value = 0;
            self.target = 0;
            self.step = 0;
            self.remaining = 0;
            return;
        }
        let units = self.units();
        let step = ((-(units as i64) * 4096) / frames as i64) as i32;
        self.value = units << 12;
        self.target = 0;
        self.step = step;
        self.remaining = frames;
    }
}

/// Modified Bessel function of the first kind, order 0, by its power series.
fn bessel_i0(x: f64) -> f64 {
    let half = x * 0.5;
    let mut sum = 1.0;
    let mut term = 1.0;
    for k in 1..=32 {
        let f = half / k as f64;
        term *= f * f;
        sum += term;
        if term < 1e-18 * sum {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slice<'a>(&'a [f32]);

    impl SampleSource for Slice<'_> {
        fn sample(&self, index: i64) -> f32 {
            if index < 0 {
                0.0
            } else {
                self.0.get(index as usize).copied().unwrap_or(0.0)
            }
        }
    }

    #[test]
    fn sinc_phases_have_unity_dc_gain() {
        let table = SincTable::new();
        for phase in 0..SINC_PHASES {
            let frac = phase as f64 / SINC_PHASES as f64;
            let sum: f32 = table.weights(frac).iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "phase {phase} sums to {sum}");
        }
    }

    #[test]
    fn sinc_weights_are_symmetric_about_the_half_phase() {
        let table = SincTable::new();
        let w = table.weights(0.5);
        for tap in 0..SINC_TAPS / 2 {
            assert!((w[tap] - w[SINC_TAPS - 1 - tap]).abs() < 1e-6);
        }
        // Offsetting by one sample mirrors the tap order.
        let a = table.weights(0.25);
        let b = table.weights(0.75);
        for tap in 0..SINC_TAPS {
            assert!((a[tap] - b[SINC_TAPS - 1 - tap]).abs() < 1e-6);
        }
    }

    #[test]
    fn linear_is_exact_on_a_ramp() {
        let data = [0.0, 1.0, 2.0, 3.0, 4.0];
        let src = Slice(&data);
        let table = SincTable::new();
        for pos in [0.0, 0.25, 0.5, 1.75, 3.5] {
            let got = interpolate(InterpolationMode::Linear, &table, &src, pos);
            let base = pos.floor() as usize;
            let want = data[base] + (data[base + 1] - data[base]) * (pos - base as f64) as f32;
            assert!((got - want).abs() < 1e-6, "pos {pos}: {got} != {want}");
        }
    }

    #[test]
    fn sinc_preserves_a_constant_signal() {
        let data = [0.5f32; 64];
        let src = Slice(&data);
        let table = SincTable::new();
        for step in 0..64 {
            let pos = 8.0 + step as f64 * 0.1739;
            let got = interpolate(InterpolationMode::WindowedSinc8, &table, &src, pos);
            assert!((got - 0.5).abs() < 1e-4, "pos {pos}: {got}");
        }
    }

    #[test]
    fn ramp_snaps_to_target() {
        let mut ramp = Ramp::new(0.0);
        ramp.set(1.0, 4);
        let mut last = 0.0;
        for _ in 0..4 {
            last = ramp.tick();
        }
        assert_eq!(last, 1.0);
        assert_eq!(ramp.units(), 4096);
    }

    #[test]
    fn fade_to_zero_handles_zero_frames() {
        let mut ramp = Ramp::new(1.0);
        ramp.fade_to_zero(0);
        assert_eq!(ramp.units(), 0);
        assert_eq!(ramp.tick(), 0.0);
    }
}
