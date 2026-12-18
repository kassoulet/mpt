//! Per-voice sample playback state: loop-aware reads, pitch stepping, ramps.

use alloc::vec::Vec;
use openmodplug_core::{LoopMode, Sample, SampleData};
use openmodplug_dsp::{Ramp, SampleSource};

/// Render-ready mirror of a [`Sample`]: `f32` frames plus the tuning and loop
/// data a voice needs, so mixing never touches the module AST.
pub(crate) struct SampleFrames {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub stereo: bool,
    pub c5_speed: f64,
    pub relative_note: f64,
    pub finetune: f64,
    pub loop_start: u32,
    pub loop_end: u32,
    /// ProTracker one-shot loop: while the sample is in its first pass,
    /// `loop_end` is the full length; after that wraps, this is the real
    /// loop end to use from then on.
    pub one_shot_loop_end: Option<u32>,
    pub loop_mode: Option<LoopMode>,
    pub sustain_loop_start: u32,
    pub sustain_loop_end: u32,
    pub sustain_loop_mode: Option<LoopMode>,
    /// IT ping-pong loops bounce one frame before the loop end.
    pub pingpong_diff: u32,
    pub imprecise_pingpong: bool,
    pub volume: f32,
    pub pan: Option<u8>,
}

impl SampleFrames {
    pub fn from_sample(sample: &Sample, one_shot_loop: bool) -> Self {
        let mut left = Vec::new();
        let mut right = Vec::new();
        let stereo = match &sample.data {
            SampleData::Mono8(d) => {
                left.extend(d.iter().map(|&x| x as f32 / 128.0));
                false
            }
            SampleData::Mono16(d) => {
                left.extend(d.iter().map(|&x| x as f32 / 32768.0));
                false
            }
            SampleData::Stereo8(d) => {
                left.extend(d.iter().map(|x| x[0] as f32 / 128.0));
                right.extend(d.iter().map(|x| x[1] as f32 / 128.0));
                true
            }
            SampleData::Stereo16(d) => {
                left.extend(d.iter().map(|x| x[0] as f32 / 32768.0));
                right.extend(d.iter().map(|x| x[1] as f32 / 32768.0));
                true
            }
        };

        let len = left.len() as u32;
        let mut loop_start = 0;
        let mut loop_end = 0;
        let mut one_shot_loop_end = None;
        let mut loop_mode = None;
        if let Some(l) = sample.loop_info {
            let start = l.start.min(len);
            let stored_end = l.end.min(len);
            // ProTracker "one-shot" loop: when the loop starts at the sample
            // start, the first pass plays the whole sample, then the stored
            // loop repeats.
            let end = if one_shot_loop && start == 0 && stored_end > 0 && stored_end < len {
                one_shot_loop_end = Some(stored_end);
                len
            } else {
                stored_end
            };
            if end > start {
                loop_start = start;
                loop_end = end;
                loop_mode = Some(l.mode);
            }
        }

        let mut sustain_loop_start = 0;
        let mut sustain_loop_end = 0;
        let mut sustain_loop_mode = None;
        if let Some(l) = sample.sustain_loop {
            let start = l.start.min(len);
            let end = l.end.min(len);
            if end > start {
                sustain_loop_start = start;
                sustain_loop_end = end;
                sustain_loop_mode = Some(l.mode);
            }
        }

        Self {
            left,
            right,
            stereo,
            c5_speed: if sample.c5_speed == 0 {
                8363.0
            } else {
                sample.c5_speed as f64
            },
            relative_note: sample.relative_note as f64,
            finetune: sample.finetune as f64 / 128.0,
            loop_start,
            loop_end,
            one_shot_loop_end,
            loop_mode,
            sustain_loop_start,
            sustain_loop_end,
            sustain_loop_mode,
            pingpong_diff: 0,
            imprecise_pingpong: false,
            volume: sample.global_volume.min(64) as f32 / 64.0,
            pan: sample.default_pan,
        }
    }
}

/// A single physical voice. `pos` is in frames and always wrapped into the
/// loop (or left to run off the end for one-shots) by [`Voice::advance`].
#[derive(Clone)]
pub(crate) struct Voice {
    pub active: bool,
    pub released: bool,
    pub sample: usize,
    pub pos: f64,
    pub step: f64,
    pub len: u32,
    pub c5_speed: f64,
    pub loop_start: u32,
    pub loop_end: u32,
    pub one_shot_loop_end: Option<u32>,
    pub loop_mode: Option<LoopMode>,
    pub sustain_loop_start: u32,
    pub sustain_loop_end: u32,
    pub sustain_loop_mode: Option<LoopMode>,
    pub normal_loop_start: u32,
    pub normal_loop_end: u32,
    pub normal_loop_mode: Option<LoopMode>,
    pub sample_len: u32,
    pub pingpong_diff: u32,
    pub imprecise_pingpong: bool,
    /// Mirrors OpenMPT's CHN_WRAPPED_LOOP interpolation flag. It is set
    /// after a forward loop wrap and stays set until the position leaves the
    /// first interpolation-lookahead samples of the loop.
    pub wrapped_loop: bool,
    pub gain: f32,
    /// True when the sample is played from its end towards its start.
    pub reverse: bool,
    /// Left and right channel gains after volume, pan and sample gain.
    pub left: Ramp,
    pub right: Ramp,
    /// Decaying DC offset left after the channel stops (anti-click tail),
    /// stored in integer mixer units (1/2^27).
    pub offset_left: i64,
    pub offset_right: i64,
    /// Swap-to-empty tails start at the next mixer chunk boundary.
    pub offset_delay: bool,
    /// Last mixed contribution, used to seed the anti-click tail if the
    /// channel is stopped before the next frame.
    pub last_left: f32,
    pub last_right: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VoiceEvent {
    None,
    LoopEnd,
    SampleEnd,
}

impl Voice {
    pub fn new() -> Self {
        Self {
            active: false,
            released: false,
            sample: 0,
            pos: 0.0,
            step: 0.0,
            len: 0,
            c5_speed: 8363.0,
            loop_start: 0,
            loop_end: 0,
            one_shot_loop_end: None,
            loop_mode: None,
            sustain_loop_start: 0,
            sustain_loop_end: 0,
            sustain_loop_mode: None,
            normal_loop_start: 0,
            normal_loop_end: 0,
            normal_loop_mode: None,
            sample_len: 0,
            pingpong_diff: 0,
            imprecise_pingpong: false,
            wrapped_loop: false,
            gain: 1.0,
            reverse: false,
            left: Ramp::new(0.0),
            right: Ramp::new(0.0),
            offset_left: 0,
            offset_right: 0,
            offset_delay: false,
            last_left: 0.0,
            last_right: 0.0,
        }
    }

    /// Starts a new note at `semis` semitones above the sample's C-5 rate.
    /// Volume ramps up from silence; the caller sets the target afterwards.
    fn load_sample_loops(&mut self, meta: &SampleFrames) {
        self.sample_len = meta.left.len() as u32;
        self.c5_speed = meta.c5_speed;
        self.normal_loop_start = meta.loop_start;
        self.normal_loop_end = meta.loop_end;
        self.normal_loop_mode = meta.loop_mode;
        self.sustain_loop_start = meta.sustain_loop_start;
        self.sustain_loop_end = meta.sustain_loop_end;
        self.sustain_loop_mode = meta.sustain_loop_mode;
        self.one_shot_loop_end = meta.one_shot_loop_end;
        self.pingpong_diff = meta.pingpong_diff;
        self.imprecise_pingpong = meta.imprecise_pingpong;
        self.apply_active_loop();
    }

    /// Selects the sustain loop while the note is held, otherwise the
    /// normal sample loop.
    fn apply_active_loop(&mut self) {
        self.loop_start = self.normal_loop_start;
        self.loop_end = self.normal_loop_end;
        self.loop_mode = self.normal_loop_mode;
        if self.sustain_loop_mode.is_some() {
            self.loop_start = self.sustain_loop_start;
            self.loop_end = self.sustain_loop_end;
            self.loop_mode = self.sustain_loop_mode;
        }
        self.len = self.sample_len;
        if self.loop_mode.is_some() && self.len > self.loop_end {
            self.len = self.loop_end;
        }
        if self.one_shot_loop_end.is_some() {
            self.loop_end = self.len;
            self.len = self.sample_len;
        }
    }

    pub fn start(
        &mut self,
        sample: usize,
        meta: &SampleFrames,
        semis: f64,
        offset: u32,
        rate: f64,
        gain_scale: f32,
    ) {
        self.sample = sample;
        self.load_sample_loops(meta);
        self.gain = meta.volume * gain_scale;
        self.pos = offset as f64;
        if self.loop_mode.is_some() && self.pos >= self.len as f64 {
            self.pos = self.loop_start as f64;
        }
        self.active = self.len > 0 && self.pos < self.len as f64;
        self.released = false;
        self.offset_left = 0;
        self.offset_right = 0;
        self.offset_delay = false;
        self.reverse = false;
        self.wrapped_loop = false;
        self.step = meta.c5_speed * libm::exp2(semis / 12.0) / rate;
    }

    pub fn release(&mut self, frames: u32) {
        self.released = true;
        self.left.set(0.0, frames);
        self.right.set(0.0, frames);
    }

    pub fn retrigger(&mut self) {
        self.pos = 0.0;
        self.active = self.sample_len > 0;
        self.released = false;
        self.offset_left = 0;
        self.offset_right = 0;
        self.offset_delay = false;
        self.reverse = false;
        self.wrapped_loop = false;
        self.apply_active_loop();
    }

    /// Switches the playing sample while keeping the current pitch timebase,
    /// as OpenMPT's InstrumentChange does for a portamento note in IT/S3M
    /// sample mode. The new sample starts at position 0.
    pub fn change_sample(&mut self, sample: usize, meta: &SampleFrames, gain_scale: f32) {
        self.sample = sample;
        self.load_sample_loops(meta);
        self.pos = 0.0;
        self.gain = meta.volume * gain_scale;
        self.active = self.len > 0;
        self.wrapped_loop = false;
    }

    /// Releases an IT sustain loop, restoring the normal sample loop.
    pub fn key_off(&mut self) {
        if self.sustain_loop_mode.is_none() {
            return;
        }
        self.wrapped_loop = false;
        if self.normal_loop_mode.is_some() {
            if self.normal_loop_mode != Some(LoopMode::PingPong) {
                self.reverse = false;
            }
            self.loop_start = self.normal_loop_start;
            self.loop_end = self.normal_loop_end;
            self.loop_mode = self.normal_loop_mode;
            self.len = self.sample_len.min(self.loop_end);
            if self.pos > self.len as f64 && self.loop_end > self.loop_start {
                let start = self.loop_start as f64;
                let span = (self.loop_end - self.loop_start) as f64;
                self.pos = start + (self.pos - start) % span;
            }
        } else {
            self.loop_mode = None;
            self.loop_start = 0;
            self.loop_end = 0;
            self.len = self.sample_len;
            self.reverse = false;
        }
        self.sustain_loop_mode = None;
    }

    /// Advances the read position by one output frame and deactivates
    /// one-shots that ran past their end. Reports loop wraps and sample
    /// ends so the player can apply ProTracker sample swaps.
    pub fn advance(&mut self) -> VoiceEvent {
        let event = self.advance_inner();
        if self.wrapped_loop && self.loop_mode.is_some() {
            let start = self.loop_start as i64;
            let index = libm::floor(self.pos) as i64;
            if index < start || index >= start + 16 {
                self.wrapped_loop = false;
            }
        } else if self.loop_mode.is_none() {
            self.wrapped_loop = false;
        }
        event
    }

    fn advance_inner(&mut self) -> VoiceEvent {
        let delta = if self.reverse { -self.step } else { self.step };
        self.pos += delta;
        match self.loop_mode {
            Some(LoopMode::Forward) if self.loop_end > self.loop_start => {
                let start = self.loop_start as f64;
                if delta >= 0.0 {
                    if self.pos >= self.loop_end as f64 {
                        if let Some(short) = self.one_shot_loop_end {
                            if short > self.loop_start && self.loop_end != short {
                                let full_len = self.loop_end as f64 - start;
                                self.pos = start + (self.pos - start) % full_len;
                                self.loop_end = short;
                            }
                        }
                        let len = self.loop_end as f64 - start;
                        if self.pos >= self.loop_end as f64 {
                            self.pos = start + (self.pos - start) % len;
                        }
                        self.wrapped_loop = true;
                        return VoiceEvent::LoopEnd;
                    }
                } else if self.pos < start {
                    self.pos = (self.loop_end - 1) as f64;
                    self.wrapped_loop = false;
                    return VoiceEvent::LoopEnd;
                }
            }
            Some(LoopMode::PingPong) if self.loop_end > self.loop_start + 1 => {
                let start = self.loop_start as f64;
                let end = self.loop_end as f64;
                let diff = self.pingpong_diff as f64;
                let len = (end - start - diff).max(1.0);
                if delta >= 0.0 {
                    if self.pos >= end {
                        if self.imprecise_pingpong {
                            let fract = self.pos - libm::floor(self.pos);
                            let (inv_int, inv_frac) = if fract == 0.0 {
                                (1.0, 0.0)
                            } else {
                                (0.0, 1.0 - fract)
                            };
                            let mut np = end - (libm::floor(self.pos) - end) - inv_int + inv_frac;
                            let frac = np - libm::floor(np);
                            if libm::floor(np) <= start || libm::floor(np) >= end {
                                np = end - (diff + 1.0).min(end) + frac;
                            }
                            self.pos = np;
                        } else {
                            let overshoot = self.pos - end;
                            self.pos = if overshoot < len {
                                (end - diff) - overshoot
                            } else {
                                start
                            };
                        }
                        self.reverse = true;
                        return VoiceEvent::LoopEnd;
                    }
                } else if self.pos < start {
                    let overshoot = start - self.pos;
                    self.pos = if overshoot < len {
                        start + overshoot
                    } else {
                        start
                    };
                    self.reverse = false;
                    if self.pos >= end {
                        self.pos = end - 1.0;
                    }
                    return VoiceEvent::LoopEnd;
                }
            }
            _ => {
                if delta >= 0.0 {
                    if self.pos >= self.len as f64 {
                        self.active = false;
                        return VoiceEvent::SampleEnd;
                    }
                } else if self.pos < 0.0 {
                    self.active = false;
                    return VoiceEvent::SampleEnd;
                }
            }
        }
        VoiceEvent::None
    }
}

/// Loop-aware read view over one channel of a sample.
pub(crate) struct Reader<'a> {
    pub data: &'a [f32],
    pub start: u32,
    pub end: u32,
    pub mode: Option<LoopMode>,
    /// ProTracker one-shot first pass: the sample loop ends at the sample
    /// length, so lookahead past the last frame reads zero padding instead
    /// of wrapping to the loop start.
    pub zero_end: bool,
    pub wrapped_loop: bool,
    pub pingpong_diff: u32,
}

impl SampleSource for Reader<'_> {
    fn sample(&self, index: i64) -> f32 {
        let len = self.data.len() as i64;
        if index < 0 || len == 0 {
            return 0.0;
        }
        if self.wrapped_loop && self.mode == Some(LoopMode::PingPong) && self.end > self.start + 1 {
            let start = self.start as i64;
            let loop_len = (self.end - self.start) as i64;
            if index >= start && index <= start + 16 {
                let p = index - start;
                let mapped = start + loop_len - 1 - self.pingpong_diff as i64 - p;
                if mapped >= 0 && mapped < len {
                    return self.data[mapped as usize];
                }
            }
        }
        let i = match self.mode {
            Some(LoopMode::Forward) if self.end > self.start && !self.zero_end => {
                let start = self.start as i64;
                let len = self.end as i64 - start;
                if index < start {
                    if !self.wrapped_loop {
                        // The first pass plays the sample data before the loop.
                        index
                    } else {
                        // After wrapping, interpolation taps before the loop
                        // start read the loop tail.
                        start + (index - start).rem_euclid(len)
                    }
                } else {
                    start + (index - start).rem_euclid(len)
                }
            }
            Some(LoopMode::PingPong) if self.end > self.start + 1 => {
                let start = self.start as i64;
                let l = self.end as i64 - start;
                if index < start {
                    index
                } else {
                    let period = 2 * l;
                    let k = (index - start) % period;
                    if k < l {
                        start + k
                    } else {
                        start + (period - 1 - k)
                    }
                }
            }
            _ => {
                // Non-looped samples hold their last value up to the end
                // instead of fading to zero through the interpolator.
                if self.mode.is_none() && !self.zero_end && index >= len && len > 0 {
                    return self.data[(len - 1) as usize];
                }
                index
            }
        };
        if i < 0 || i >= len {
            0.0
        } else {
            self.data[i as usize]
        }
    }
}

/// Linear pan law. OpenMPT panning runs from 0 to 256, so 128 is exactly
/// centre. Stereo separation is applied to the stereo mix afterwards.
pub(crate) fn pan_gains(vol: f32, pan: f32) -> (f32, f32) {
    if pan >= 255.0 {
        return (0.0, vol);
    }
    let pan = (pan / 256.0).clamp(0.0, 1.0);
    (vol * (1.0 - pan), vol * pan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    fn read(reader: &Reader, count: usize) -> Vec<f32> {
        (0..count as i64).map(|i| reader.sample(i)).collect()
    }

    fn sample_frames(
        len: usize,
        loop_range: Option<(u32, u32, LoopMode)>,
        sustain_range: Option<(u32, u32, LoopMode)>,
    ) -> SampleFrames {
        let (loop_start, loop_end, loop_mode) = match loop_range {
            Some((start, end, mode)) => (start, end, Some(mode)),
            None => (0, 0, None),
        };
        let (sustain_loop_start, sustain_loop_end, sustain_loop_mode) = match sustain_range {
            Some((start, end, mode)) => (start, end, Some(mode)),
            None => (0, 0, None),
        };
        SampleFrames {
            left: vec![0.0; len],
            right: Vec::new(),
            stereo: false,
            c5_speed: 8363.0,
            relative_note: 0.0,
            finetune: 0.0,
            loop_start,
            loop_end,
            one_shot_loop_end: None,
            loop_mode,
            sustain_loop_start,
            sustain_loop_end,
            sustain_loop_mode,
            pingpong_diff: 0,
            imprecise_pingpong: false,
            volume: 1.0,
            pan: None,
        }
    }

    #[test]
    fn change_sample_restarts_from_position_zero() {
        let first = sample_frames(100, None, None);
        let looped = sample_frames(100, Some((10, 50, LoopMode::Forward)), None);
        let mut voice = Voice::new();
        voice.start(0, &first, 0.0, 0, 48_000.0, 1.0);
        voice.pos = 42.5;
        voice.wrapped_loop = true;
        voice.change_sample(1, &looped, 1.0);
        assert_eq!(voice.pos, 0.0);
        assert!(!voice.wrapped_loop);
        assert!(voice.active);
        assert_eq!(voice.loop_start, 10);
    }

    #[test]
    fn retrigger_keeps_sustain_loop_and_new_notes_clear_wrapped_loop() {
        let meta = sample_frames(
            100,
            Some((10, 80, LoopMode::Forward)),
            Some((20, 40, LoopMode::PingPong)),
        );
        let mut voice = Voice::new();
        voice.start(0, &meta, 0.0, 0, 48_000.0, 1.0);
        voice.wrapped_loop = true;
        assert_eq!(voice.loop_start, 20);
        assert_eq!(voice.loop_mode, Some(LoopMode::PingPong));
        voice.retrigger();
        assert!(!voice.wrapped_loop);
        assert_eq!(voice.pos, 0.0);
        assert_eq!(voice.loop_start, 20);
        assert_eq!(voice.loop_mode, Some(LoopMode::PingPong));
        voice.wrapped_loop = true;
        voice.key_off();
        assert!(!voice.wrapped_loop);
        assert_eq!(voice.loop_start, 10);
        assert_eq!(voice.loop_mode, Some(LoopMode::Forward));
        voice.wrapped_loop = true;
        voice.start(0, &meta, 0.0, 0, 48_000.0, 1.0);
        assert!(!voice.wrapped_loop);
    }

    #[test]
    fn forward_loop_wraps_to_the_loop_start() {
        let data = [0.0, 1.0, 2.0, 3.0];
        let reader = Reader {
            data: &data,
            start: 1,
            end: 4,
            mode: Some(LoopMode::Forward),
            zero_end: false,
            wrapped_loop: false,
            pingpong_diff: 0,
        };
        assert_eq!(read(&reader, 6), vec![0.0, 1.0, 2.0, 3.0, 1.0, 2.0]);
    }

    #[test]
    fn ping_pong_loop_reflects() {
        let data = [0.0, 1.0, 2.0, 3.0];
        let reader = Reader {
            data: &data,
            start: 0,
            end: 4,
            mode: Some(LoopMode::PingPong),
            zero_end: false,
            wrapped_loop: false,
            pingpong_diff: 0,
        };
        assert_eq!(
            read(&reader, 8),
            vec![0.0, 1.0, 2.0, 3.0, 3.0, 2.0, 1.0, 0.0]
        );
    }
}
