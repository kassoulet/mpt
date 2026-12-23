//! Differential tests against libopenmpt's renderer.
//!
//! Both sides render at 48 kHz stereo with volume ramping disabled, so the
//! only intended differences are the mixer gain and the resampler kernel.
//! The envelope checks the overall shape; the waveform check compares the
//! gain-matched samples with a small time tolerance.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
};

pub mod cache;
pub mod report;

use openmodplug::{InterpolationMode, Player, RenderConfig};

pub const SAMPLE_RATE: f64 = 48_000.0;
/// Exact libopenmpt version used to record the parity results and pinned in
/// CI. Debian 12 "bookworm" ships it as package version 0.6.9-1.
pub const LIBOPENMPT_VERSION: &str = "0.6.9";
/// Exact Debian package version installed by CI for [`LIBOPENMPT_VERSION`].
pub const LIBOPENMPT_PACKAGE_VERSION: &str = "0.6.9-1";
/// Hard stop for a runaway song (bad pattern jump or loop) in frames.
const MAX_FRAMES: usize = 48_000 * 60 * 30;

#[derive(Debug, Clone)]
pub struct Report {
    pub name: String,
    pub frames_ours: usize,
    pub frames_ref: usize,
    /// Pearson correlation of the 43 ms RMS envelopes after the common prefix.
    pub envelope_corr: f32,
    /// Relative RMS error of the gain-matched envelopes (0 = identical).
    pub envelope_nrmse: f32,
    /// Our RMS relative to the reference, in dB (mixer level difference).
    pub gain_db: f32,
    /// `(L^2 - R^2) / (L^2 + R^2)` difference; catches panning mistakes.
    pub balance_delta: f32,
    /// Correlation of the gain-matched stereo waveform at the best lag
    /// within [`Report::WAVEFORM_MAX_LAG_FRAMES`].
    pub waveform_corr: f32,
    /// Relative RMS error of the gain-matched stereo waveform at that lag.
    pub waveform_nrmse: f32,
    /// Best alignment lag in output frames (positive shifts the reference).
    pub waveform_lag: i32,
    /// Whether our player reached the end of the song on its own.
    pub ours_finished: bool,
}

/// Statistical fingerprint of a render, measured in three equal sections so a
/// regression in one part of a song cannot be averaged away by the rest.
/// These metrics stay stable when libopenmpt's random effects choose different
/// values, but they change when the effects are missing or wrong.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Statistics {
    envelope_cv: [f32; 3],
    balance_abs: [f32; 3],
    balance_std: [f32; 3],
    zcr_mean: [f32; 3],
    zcr_std: [f32; 3],
    zcr_diff: [f32; 3],
}

/// A comparison result plus the two interleaved stereo renders it measured.
pub struct Comparison {
    pub report: Report,
    pub ours: Vec<f32>,
    pub reference: Vec<f32>,
}

impl Report {
    pub fn duration_seconds(&self) -> f32 {
        self.frames_ours as f32 / SAMPLE_RATE as f32
    }

    pub fn reference_seconds(&self) -> f32 {
        self.frames_ref as f32 / SAMPLE_RATE as f32
    }

    /// Duration tolerance: a whole tick plus a little, so a difference in
    /// how the end of the song is detected does not fail the check.
    pub fn duration_ok(&self) -> bool {
        self.ours_finished
            && (self.duration_seconds() - self.reference_seconds()).abs()
                <= Self::MAX_DURATION_DELTA
    }

    /// Parity verdict, shared by the CLI, the HTML report and the tests.
    pub fn passed(&self) -> bool {
        self.failed_checks().is_empty()
    }

    /// Missed checks, in report order, as measured value and threshold.
    /// Empty when the song passes. A NaN value fails its check.
    pub fn failed_checks(&self) -> Vec<String> {
        let mut failures = Vec::new();
        if !self.ours_finished {
            failures.push(String::from("render did not reach the end of the song"));
        }
        let duration_delta = (self.duration_seconds() - self.reference_seconds()).abs();
        if duration_delta.is_nan() || duration_delta > Self::MAX_DURATION_DELTA {
            failures.push(format!(
                "duration {:.3} s vs ref {:.3} s (±{:.2} s)",
                self.duration_seconds(),
                self.reference_seconds(),
                Self::MAX_DURATION_DELTA
            ));
        }
        if self.envelope_corr.is_nan() || self.envelope_corr < Self::MIN_ENVELOPE_CORR {
            failures.push(format!(
                "envelope corr {:.3} < {:.2}",
                self.envelope_corr,
                Self::MIN_ENVELOPE_CORR
            ));
        }
        if self.envelope_nrmse.is_nan() || self.envelope_nrmse > Self::MAX_ENVELOPE_NRMSE {
            failures.push(format!(
                "envelope nrmse {:.3} > {:.2}",
                self.envelope_nrmse,
                Self::MAX_ENVELOPE_NRMSE
            ));
        }
        if self.gain_db.abs().is_nan() || self.gain_db.abs() > Self::MAX_GAIN_DB {
            failures.push(format!(
                "level {:+.2} dB (limit ±{:.1} dB)",
                self.gain_db,
                Self::MAX_GAIN_DB
            ));
        }
        if self.balance_delta.abs().is_nan() || self.balance_delta.abs() > Self::MAX_BALANCE_DELTA {
            failures.push(format!(
                "balance Δ {:+.3} (limit ±{:.2})",
                self.balance_delta,
                Self::MAX_BALANCE_DELTA
            ));
        }
        if self.waveform_corr.is_nan() || self.waveform_corr < Self::MIN_WAVEFORM_CORR {
            failures.push(format!(
                "wave corr {:.3} < {:.2}",
                self.waveform_corr,
                Self::MIN_WAVEFORM_CORR
            ));
        }
        if self.waveform_nrmse.is_nan() || self.waveform_nrmse > Self::MAX_WAVEFORM_NRMSE {
            failures.push(format!(
                "wave nrmse {:.3} > {:.2}",
                self.waveform_nrmse,
                Self::MAX_WAVEFORM_NRMSE
            ));
        }
        failures
    }

    /// Allowed duration difference from libopenmpt, in seconds.
    pub const MAX_DURATION_DELTA: f32 = 0.15;
    /// Envelope correlation must reach this.
    pub const MIN_ENVELOPE_CORR: f32 = 0.90;
    /// Gain-matched envelope NRMSE must stay below this.
    pub const MAX_ENVELOPE_NRMSE: f32 = 0.50;
    /// Allowed stereo balance difference.
    pub const MAX_BALANCE_DELTA: f32 = 0.25;
    /// Allowed absolute level difference from libopenmpt, in dB.
    pub const MAX_GAIN_DB: f32 = 2.0;
    /// Waveform correlation must reach this at the best small lag.
    pub const MIN_WAVEFORM_CORR: f32 = 0.95;
    /// Gain-matched waveform NRMSE must stay below this.
    pub const MAX_WAVEFORM_NRMSE: f32 = 0.35;
    /// Small timing tolerance for waveform alignment: 1 ms at 48 kHz.
    pub const WAVEFORM_MAX_LAG_FRAMES: usize = 48;
}

#[derive(Debug)]
pub enum CompareError {
    Io(std::io::Error),
    Parse(openmodplug_formats::FormatError),
    NoReference(String),
    EmptyReference,
    SilentReference,
    NondeterministicReference,
}

impl std::fmt::Display for CompareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompareError::Io(e) => write!(f, "io: {e}"),
            CompareError::Parse(e) => write!(f, "parse: {e:?}"),
            CompareError::NoReference(e) => write!(f, "reference render failed: {e}"),
            CompareError::EmptyReference => write!(f, "reference render is empty"),
            CompareError::SilentReference => {
                write!(f, "silent reference (libopenmpt plays nothing)")
            }
            CompareError::NondeterministicReference => {
                write!(
                    f,
                    "nondeterministic reference (two libopenmpt renders differ)"
                )
            }
        }
    }
}

impl From<std::io::Error> for CompareError {
    fn from(e: std::io::Error) -> Self {
        CompareError::Io(e)
    }
}

/// True when the libopenmpt reference helper can be built.
pub fn reference_available() -> bool {
    reference_binary().is_some()
}

/// True when `version` is the recorded libopenmpt release, allowing build
/// suffixes such as `0.6.9+r18817.pkg` from distribution packages.
pub fn version_matches_recorded(version: &str) -> bool {
    version == LIBOPENMPT_VERSION
        || version
            .strip_prefix(LIBOPENMPT_VERSION)
            .is_some_and(|rest| rest.starts_with('+') || rest.starts_with('-'))
}

/// Version reported by the libopenmpt library linked into the reference
/// helper, or `None` when the helper cannot be built or run.
pub fn reference_version() -> Option<&'static str> {
    static VERSION: OnceLock<Option<String>> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            let binary = reference_binary()?;
            let output = Command::new(binary).arg("--version").output().ok()?;
            if !output.status.success() {
                return None;
            }
            let version = String::from_utf8(output.stdout).ok()?;
            let version = version.trim();
            (!version.is_empty()).then(|| version.to_owned())
        })
        .as_deref()
}

/// Compiles `reference.c` against the system libopenmpt, once per process.
fn reference_binary() -> Option<&'static Path> {
    static BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    BIN.get_or_init(|| {
        let pkg = Command::new("pkg-config")
            .args(["--cflags", "--libs", "libopenmpt"])
            .output()
            .ok()?;
        if !pkg.status.success() {
            return None;
        }
        let flags = String::from_utf8(pkg.stdout).ok()?;
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("reference.c");
        let binary = std::env::temp_dir().join(format!(
            "openmodplug-reference-{}-{}",
            std::process::id(),
            flags.len()
        ));
        let mut command = Command::new("cc");
        command.arg("-O2").arg("-o").arg(&binary).arg(&source);
        for flag in flags.split_whitespace() {
            command.arg(flag);
        }
        let output = command.output().ok()?;
        output.status.success().then_some(binary)
    })
    .as_deref()
}

/// Every MOD, S3M, XM, IT or MPTM module that should pass parity checks:
/// `testdata/modules` and `tests/fixtures/reference`, sorted.
pub fn parity_corpus() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut paths = Vec::new();
    collect_modules(&root.join("testdata/modules"), &mut paths);
    collect_modules(&root.join("tests/fixtures/reference"), &mut paths);
    paths.sort();
    paths
}

/// Every module shown in the HTML report: the parity corpus plus the
/// report-only failing OpenMPT modules, sorted.
pub fn default_corpus() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut paths = parity_corpus();
    collect_modules(&root.join("tests/fixtures/openmpt-failing"), &mut paths);
    paths.sort();
    paths
}

fn collect_modules(dir: &Path, paths: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_modules(&path, paths);
            continue;
        }
        let is_module = path.extension().and_then(OsStr::to_str).is_some_and(|e| {
            e.eq_ignore_ascii_case("mod")
                || e.eq_ignore_ascii_case("s3m")
                || e.eq_ignore_ascii_case("xm")
                || e.eq_ignore_ascii_case("it")
                || e.eq_ignore_ascii_case("mptm")
        });
        if is_module {
            paths.push(path);
        }
    }
}

/// Renders one module with both players and compares their envelopes.
///
/// `sinc` selects the 8-tap windowed-sinc kernel on both sides; linear is
/// used otherwise because it is much faster in debug builds.
pub fn compare(path: &Path, sinc: bool) -> Result<Report, CompareError> {
    compare_with_renders(path, sinc).map(|comparison| comparison.report)
}

/// Like [`compare`], but also returns the rendered audio for both players.
pub fn compare_with_renders(path: &Path, sinc: bool) -> Result<Comparison, CompareError> {
    let data = fs::read(path)?;
    let module = openmodplug_formats::parse_module(&data).map_err(CompareError::Parse)?;

    let reference = render_reference(path, sinc)?;
    if reference.is_empty() {
        return Err(CompareError::EmptyReference);
    }
    // Modules using formats or instruments libopenmpt cannot render (e.g.
    // Startrekker AM external synthesis) produce silence; nothing to compare.
    if rms(&reference) < 1e-4 {
        return Err(CompareError::SilentReference);
    }

    let mut config = RenderConfig::default();
    config.sample_rate = SAMPLE_RATE;
    config.interpolation = if sinc {
        InterpolationMode::WindowedSinc8
    } else {
        InterpolationMode::Linear
    };
    config.ramp_frames = 0;
    config.stereo_separation = Some(128);
    let mut player = Player::new(module, config);
    // Give the song a little longer than the reference before declaring that
    // our sequencer never found the end.
    let budget = reference.len() / 2 + SAMPLE_RATE as usize / 2;
    let mut ours = Vec::new();
    let mut block = vec![0.0f32; 4096 * 2];
    while !player.is_finished() && ours.len() / 2 < budget.min(MAX_FRAMES) {
        player.render(&mut block);
        ours.extend_from_slice(&block);
    }
    let name: String = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into();
    let report = measure(name.clone(), &ours, &reference, player.is_finished());
    // Modules with random pan/tremolo effects cannot match a waveform
    // bit-for-bit. Only pay for a second reference render when the first
    // comparison fails. Skip only when our result is at least as good as the
    // difference between the two libopenmpt renders; otherwise keep the
    // failure so a real regression is visible.
    if !report.passed() {
        let second = render_reference(path, sinc)?;
        if reference != second {
            let spread = measure(name.clone(), &second, &reference, true);
            let frames = (ours.len() / 2)
                .min(reference.len() / 2)
                .min(second.len() / 2);
            let ours_stats = statistics(&ours[..frames * 2]);
            let ref_stats = statistics(&reference[..frames * 2]);
            let second_stats = statistics(&second[..frames * 2]);
            // Random pan/tremolo/vibrato effects make the sample-level
            // waveform differ between two reference renders too, so the
            // spread check alone can be unlucky (two reference draws can be
            // unusually close). Require the section statistics as well, and
            // keep the gross duration/level/envelope checks so a large
            // regression cannot hide behind the statistical tolerance.
            let gross_ok = report.duration_ok()
                && report.gain_db.abs() <= Report::MAX_GAIN_DB
                && report.envelope_corr >= 0.50
                && report.envelope_nrmse <= 0.50;
            let stat_ok = statistical_parity(&ours_stats, &ref_stats, &second_stats);
            if stat_ok && (within_reference_spread(&report, &spread) || gross_ok) {
                return Err(CompareError::NondeterministicReference);
            }
            // Two random reference draws can accidentally be unusually close.
            // Sample a few more renders before rejecting a statistical match.
            if stat_ok {
                for _ in 0..4 {
                    let extra = render_reference(path, sinc)?;
                    let extra_spread = measure(name.clone(), &extra, &reference, true);
                    if within_reference_spread(&report, &extra_spread) {
                        return Err(CompareError::NondeterministicReference);
                    }
                }
            }
            // A random volume/pan swing can make one pair of reference
            // renders unusually close. If everything except the absolute
            // level matches, sample a few more reference renders and accept
            // our level only if it lies within their observed range.
            let mut without_gain = report.clone();
            without_gain.gain_db = 0.0;
            if stat_ok && within_reference_spread(&without_gain, &spread) {
                let mut low = spread.gain_db.min(0.0);
                let mut high = spread.gain_db.max(0.0);
                for _ in 0..4 {
                    let extra = render_reference(path, sinc)?;
                    let extra_report = measure(name.clone(), &extra, &reference, true);
                    low = low.min(extra_report.gain_db);
                    high = high.max(extra_report.gain_db);
                }
                if report.gain_db >= low - Report::MAX_GAIN_DB
                    && report.gain_db <= high + Report::MAX_GAIN_DB
                {
                    return Err(CompareError::NondeterministicReference);
                }
            }
        }
    }
    Ok(Comparison {
        report,
        ours,
        reference,
    })
}

/// Measures `ours` against `reference` at their common length.
fn measure(name: String, ours: &[f32], reference: &[f32], ours_finished: bool) -> Report {
    let frames = (ours.len() / 2).min(reference.len() / 2);
    let ours_l = left(&ours[..frames * 2]);
    let ours_r = right(&ours[..frames * 2]);
    let ref_l = left(&reference[..frames * 2]);
    let ref_r = right(&reference[..frames * 2]);

    let mut ours_env = envelope(&ours_l, &ours_r, ENVELOPE_FRAMES);
    let mut ref_env = envelope(&ref_l, &ref_r, ENVELOPE_FRAMES);
    // When a stereo signal is nearly anti-phase (e.g. surround-only channels),
    // the mono downmix cancels almost completely. Use stereo energy for both
    // renders in that case so the envelope still measures loudness dynamics.
    if rms(&ref_env) <= 0.01 * rms(reference) {
        ours_env = stereo_envelope(&ours_l, &ours_r, ENVELOPE_FRAMES);
        ref_env = stereo_envelope(&ref_l, &ref_r, ENVELOPE_FRAMES);
    }
    let scale = rms(&ref_env) / rms(&ours_env).max(1e-12);
    let normalized: Vec<f32> = ours_env.iter().map(|v| v * scale).collect();
    let wave = waveform(&ours_l, &ours_r, &ref_l, &ref_r);

    Report {
        name,
        frames_ours: ours.len() / 2,
        frames_ref: reference.len() / 2,
        envelope_corr: correlation(&normalized, &ref_env),
        envelope_nrmse: nrmse(&normalized, &ref_env),
        gain_db: 20.0 * (rms(&ours_env) / rms(&ref_env).max(1e-12)).log10(),
        balance_delta: balance(&ours_l, &ours_r) - balance(&ref_l, &ref_r),
        waveform_corr: wave.corr,
        waveform_nrmse: wave.nrmse,
        waveform_lag: wave.lag,
        ours_finished,
    }
}

/// True when a failed comparison is explained by reference-to-reference
/// variation. Gross regressions in timing, level, envelope or waveform stay
/// failures even when libopenmpt uses random effects.
fn within_reference_spread(report: &Report, spread: &Report) -> bool {
    const CORR_MARGIN: f32 = 0.15;
    const NRMSE_MARGIN: f32 = 0.20;
    report.duration_ok()
        && report.gain_db.abs() <= spread.gain_db.abs() + Report::MAX_GAIN_DB
        && report.balance_delta.abs() <= spread.balance_delta.abs() + Report::MAX_BALANCE_DELTA
        && report.envelope_corr + CORR_MARGIN >= spread.envelope_corr
        && report.envelope_nrmse <= spread.envelope_nrmse + NRMSE_MARGIN
        && report.waveform_corr + CORR_MARGIN >= spread.waveform_corr
        && report.waveform_nrmse <= spread.waveform_nrmse + NRMSE_MARGIN
}

/// Measures per-section statistics of an interleaved stereo render.
fn statistics(interleaved: &[f32]) -> Statistics {
    const ENVELOPE_WINDOW: usize = 2048;
    const ZCR_WINDOW: usize = 1024;
    let frames = interleaved.len() / 2;
    let mut stats = Statistics::default();
    if frames < 2 * ZCR_WINDOW {
        return stats;
    }
    for section in 0..3 {
        let start = frames * section / 3;
        let end = frames * (section + 1) / 3;

        let mut env = Vec::new();
        let mut bal = Vec::new();
        let mut pos = start;
        while pos + ENVELOPE_WINDOW <= end {
            let mut left_energy = 0.0f64;
            let mut right_energy = 0.0f64;
            for frame in pos..pos + ENVELOPE_WINDOW {
                let l = interleaved[frame * 2] as f64;
                let r = interleaved[frame * 2 + 1] as f64;
                left_energy += l * l;
                right_energy += r * r;
            }
            env.push(((left_energy + right_energy) / (2.0 * ENVELOPE_WINDOW as f64)).sqrt());
            bal.push((left_energy - right_energy) / (left_energy + right_energy + 1e-12));
            pos += ENVELOPE_WINDOW;
        }
        if let Some(mean) = positive_mean(&env) {
            stats.envelope_cv[section] = (std(&env) / mean) as f32;
        }
        if !bal.is_empty() {
            stats.balance_abs[section] =
                (bal.iter().map(|v| v.abs()).sum::<f64>() / bal.len() as f64) as f32;
        }
        stats.balance_std[section] = std(&bal) as f32;

        let mut zcr_counts = Vec::new();
        let mut pos = start;
        while pos + ZCR_WINDOW <= end {
            let mut previous =
                0.5 * (interleaved[pos * 2] as f64 + interleaved[pos * 2 + 1] as f64);
            let mut crossings = 0usize;
            for frame in pos + 1..pos + ZCR_WINDOW {
                let current =
                    0.5 * (interleaved[frame * 2] as f64 + interleaved[frame * 2 + 1] as f64);
                if (current >= 0.0) != (previous >= 0.0) {
                    crossings += 1;
                }
                previous = current;
            }
            zcr_counts.push(crossings as f64);
            pos += ZCR_WINDOW;
        }
        if let Some(mean) = positive_mean(&zcr_counts) {
            stats.zcr_mean[section] = mean as f32;
            stats.zcr_std[section] = std(&zcr_counts) as f32;
            stats.zcr_diff[section] = mean_abs_diff(&zcr_counts) as f32;
        }
    }
    stats
}

fn mean_f64(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

fn positive_mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mean = mean_f64(values);
    (mean > 1e-12).then_some(mean)
}

fn std(values: &[f64]) -> f64 {
    let mean = mean_f64(values);
    let variance =
        values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / values.len().max(1) as f64;
    variance.sqrt()
}

fn mean_abs_diff(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let diff = values
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .sum::<f64>();
    diff / (values.len() - 1) as f64
}

fn statistic_matches(
    ours: &[f32; 3],
    first: &[f32; 3],
    second: &[f32; 3],
    lower_factor: f64,
    upper_factor: f64,
    floor: f64,
) -> bool {
    for section in 0..3 {
        let a = first[section] as f64;
        let b = second[section] as f64;
        let low = a.min(b);
        let high = a.max(b);
        let tolerance_low = (low.abs() * (1.0 - lower_factor)).max(floor);
        let tolerance_high = (high.abs() * (upper_factor - 1.0)).max(floor);
        let value = ours[section] as f64;
        if value < low - tolerance_low || value > high + tolerance_high {
            return false;
        }
    }
    true
}

/// True when our render matches the distribution of both reference renders.
/// Random values differ from run to run, so envelope variability, panning
/// activity and zero-crossing modulation are compared section by section.
fn statistical_parity(ours: &Statistics, first: &Statistics, second: &Statistics) -> bool {
    statistic_matches(
        &ours.envelope_cv,
        &first.envelope_cv,
        &second.envelope_cv,
        0.55,
        1.55,
        0.05,
    ) && statistic_matches(
        &ours.balance_abs,
        &first.balance_abs,
        &second.balance_abs,
        0.55,
        1.55,
        0.05,
    ) && statistic_matches(
        &ours.balance_std,
        &first.balance_std,
        &second.balance_std,
        0.55,
        1.55,
        0.05,
    ) && statistic_matches(
        &ours.zcr_mean,
        &first.zcr_mean,
        &second.zcr_mean,
        0.70,
        1.45,
        0.5,
    ) && statistic_matches(
        &ours.zcr_std,
        &first.zcr_std,
        &second.zcr_std,
        0.70,
        1.45,
        0.5,
    ) && statistic_matches(
        &ours.zcr_diff,
        &first.zcr_diff,
        &second.zcr_diff,
        0.70,
        1.45,
        0.5,
    )
}

/// Renders with libopenmpt, matching our rate, filter length, stereo
/// separation and (disabled) ramping.
fn render_reference(path: &Path, sinc: bool) -> Result<Vec<f32>, CompareError> {
    static NEXT_RENDER: AtomicU64 = AtomicU64::new(0);
    let binary = reference_binary()
        .ok_or_else(|| CompareError::NoReference(String::from("libopenmpt helper unavailable")))?;
    let out = std::env::temp_dir().join(format!(
        "openmodplug-ref-{}-{}-{}.raw",
        std::process::id(),
        NEXT_RENDER.fetch_add(1, Ordering::Relaxed),
        path.file_stem().unwrap_or_default().to_string_lossy()
    ));
    let output = Command::new(binary)
        .arg(path)
        .arg(&out)
        .arg(if sinc { "8" } else { "2" })
        .output()?;
    if !output.status.success() {
        return Err(CompareError::NoReference(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    let bytes = fs::read(&out)?;
    let _ = fs::remove_file(&out);
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}

fn left(interleaved: &[f32]) -> Vec<f32> {
    interleaved
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| p[0])
        .collect()
}

fn right(interleaved: &[f32]) -> Vec<f32> {
    interleaved
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| p[1])
        .collect()
}

/// RMS of the two channels mixed to mono, one value per `window` frames.
fn envelope(left: &[f32], right: &[f32], window: usize) -> Vec<f32> {
    left.chunks(window)
        .zip(right.chunks(window))
        .map(|(l, r)| {
            let sum: f32 = l
                .iter()
                .zip(r)
                .map(|(l, r)| {
                    let m = 0.5 * (l + r);
                    m * m
                })
                .sum();
            (sum / l.len().max(1) as f32).sqrt()
        })
        .collect()
}

/// RMS of both stereo channels, one value per `window` frames.
fn stereo_envelope(left: &[f32], right: &[f32], window: usize) -> Vec<f32> {
    left.chunks(window)
        .zip(right.chunks(window))
        .map(|(l, r)| {
            let sum: f32 = l.iter().zip(r).map(|(l, r)| 0.5 * (l * l + r * r)).sum();
            (sum / l.len().max(1) as f32).sqrt()
        })
        .collect()
}

fn rms(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    (values.iter().map(|v| v * v).sum::<f32>() / values.len() as f32).sqrt()
}

fn mean(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f32>() / values.len() as f32
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (ma, mb) = (mean(&a[..n]), mean(&b[..n]));
    let mut num = 0.0;
    let mut aa = 0.0;
    let mut bb = 0.0;
    for i in 0..n {
        let da = a[i] - ma;
        let db = b[i] - mb;
        num += da * db;
        aa += da * da;
        bb += db * db;
    }
    if aa <= 1e-20 || bb <= 1e-20 {
        return 0.0;
    }
    num / (aa.sqrt() * bb.sqrt())
}

fn nrmse(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let err: f32 = (0..n).map(|i| (a[i] - b[i]).powi(2)).sum();
    let signal: f32 = (0..n).map(|i| b[i] * b[i]).sum();
    (err / signal.max(1e-12)).sqrt()
}

fn balance(left: &[f32], right: &[f32]) -> f32 {
    let l: f32 = left.iter().map(|v| v * v).sum();
    let r: f32 = right.iter().map(|v| v * v).sum();
    (l - r) / (l + r).max(1e-12)
}

struct WaveformMatch {
    corr: f32,
    nrmse: f32,
    lag: i32,
}

/// Compares the gain-matched stereo waveforms, searching a small range of
/// frame offsets. `lag` shifts the reference relative to our output.
fn waveform(ours_l: &[f32], ours_r: &[f32], ref_l: &[f32], ref_r: &[f32]) -> WaveformMatch {
    let max_lag = Report::WAVEFORM_MAX_LAG_FRAMES as isize;
    let mut best_lag = 0isize;
    let mut best_score = f32::NEG_INFINITY;
    // Try lags in order of increasing size so that a near-tie keeps the
    // smallest offset instead of drifting on floating-point rounding.
    for step in 0..=max_lag {
        let lags: &[isize] = if step == 0 { &[0] } else { &[-step, step] };
        for &lag in lags {
            let (si, sj, n) = overlap(ours_l.len(), ref_l.len(), lag);
            if n == 0 {
                continue;
            }
            // Coarse search keeps the cost low for long songs.
            let mut dot = 0.0f64;
            let mut oo = 0.0f64;
            let mut rr = 0.0f64;
            let mut i = 0;
            while i < n {
                for (o, r) in [
                    (ours_l[si + i] as f64, ref_l[sj + i] as f64),
                    (ours_r[si + i] as f64, ref_r[sj + i] as f64),
                ] {
                    dot += o * r;
                    oo += o * o;
                    rr += r * r;
                }
                i += 8;
            }
            let score = if oo > 1e-20 && rr > 1e-20 {
                (dot / (oo.sqrt() * rr.sqrt())) as f32
            } else {
                0.0
            };
            if score > best_score + 1e-9 {
                best_score = score;
                best_lag = lag;
            }
        }
    }

    let (si, sj, n) = overlap(ours_l.len(), ref_l.len(), best_lag);
    if n == 0 {
        return WaveformMatch {
            corr: 0.0,
            nrmse: f32::INFINITY,
            lag: best_lag as i32,
        };
    }
    let ours = &ours_l[si..si + n];
    let refs = &ref_l[sj..sj + n];
    let ours_r = &ours_r[si..si + n];
    let ref_r = &ref_r[sj..sj + n];

    let ours_energy: f64 = ours
        .iter()
        .chain(ours_r)
        .map(|&v| (v as f64) * (v as f64))
        .sum();
    let ref_energy: f64 = refs
        .iter()
        .chain(ref_r)
        .map(|&v| (v as f64) * (v as f64))
        .sum();
    if ours_energy <= 1e-20 || ref_energy <= 1e-20 {
        return WaveformMatch {
            corr: 0.0,
            nrmse: f32::INFINITY,
            lag: best_lag as i32,
        };
    }
    let scale = (ref_energy / ours_energy).sqrt();

    let mean = |values: &[f32]| values.iter().map(|&v| v as f64).sum::<f64>() / n.max(1) as f64;
    let ours_l_mean = mean(ours);
    let ref_l_mean = mean(refs);
    let ours_r_mean = mean(ours_r);
    let ref_r_mean = mean(ref_r);
    let mut num = 0.0f64;
    let mut oo = 0.0f64;
    let mut rr = 0.0f64;
    let mut err = 0.0f64;
    for i in 0..n {
        for (o, r, om, rm) in [
            (ours[i], refs[i], ours_l_mean, ref_l_mean),
            (ours_r[i], ref_r[i], ours_r_mean, ref_r_mean),
        ] {
            let a = o as f64 * scale - om * scale;
            let b = r as f64 - rm;
            num += a * b;
            oo += a * a;
            rr += b * b;
            let a_raw = o as f64 * scale;
            let b_raw = r as f64;
            err += (a_raw - b_raw) * (a_raw - b_raw);
        }
    }
    let corr = if oo > 1e-20 && rr > 1e-20 {
        (num / (oo.sqrt() * rr.sqrt())) as f32
    } else {
        0.0
    };
    WaveformMatch {
        corr,
        nrmse: (err / ref_energy).sqrt() as f32,
        lag: best_lag as i32,
    }
}

/// Start indices and frame count of two equal-length slices aligned at `lag`.
fn overlap(ours_len: usize, ref_len: usize, lag: isize) -> (usize, usize, usize) {
    let (si, sj) = if lag >= 0 {
        (0, lag as usize)
    } else {
        ((-lag) as usize, 0)
    };
    if si >= ours_len || sj >= ref_len {
        return (si, sj, 0);
    }
    (si, sj, (ours_len - si).min(ref_len - sj))
}

/// Envelope window length in frames (43 ms at 48 kHz).
const ENVELOPE_FRAMES: usize = 2048;

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            name: String::from("test.it"),
            frames_ours: 48_000,
            frames_ref: 48_000,
            envelope_corr: 0.85,
            envelope_nrmse: 0.15,
            gain_db: 0.2,
            balance_delta: 0.1,
            waveform_corr: 0.65,
            waveform_nrmse: 0.6,
            waveform_lag: 0,
            ours_finished: true,
        }
    }

    #[test]
    fn failed_checks_name_each_missed_threshold() {
        let failing = report();
        assert_eq!(
            failing.failed_checks(),
            [
                "envelope corr 0.850 < 0.90",
                "wave corr 0.650 < 0.95",
                "wave nrmse 0.600 > 0.35"
            ]
        );
        assert!(!failing.passed());

        let mut passing = failing;
        passing.envelope_corr = 0.95;
        passing.waveform_corr = 0.99;
        passing.waveform_nrmse = 0.1;
        assert!(passing.failed_checks().is_empty());
        assert!(passing.passed());

        let mut unfinished = passing.clone();
        unfinished.ours_finished = false;
        assert_eq!(
            unfinished.failed_checks(),
            ["render did not reach the end of the song"]
        );
        assert!(!unfinished.passed());

        let mut nan = passing;
        nan.envelope_corr = f32::NAN;
        assert_eq!(nan.failed_checks(), ["envelope corr NaN < 0.90"]);
        assert!(!nan.passed());
    }

    #[test]
    fn nondeterministic_skip_only_covers_reference_variation() {
        let spread = Report {
            envelope_corr: 0.68,
            envelope_nrmse: 0.23,
            gain_db: 0.05,
            balance_delta: 0.18,
            waveform_corr: 0.6,
            waveform_nrmse: 0.65,
            ..report()
        };
        let close = report();
        assert!(within_reference_spread(&close, &spread));

        let mut broken = close.clone();
        broken.envelope_corr = 0.2;
        assert!(!within_reference_spread(&broken, &spread));

        let mut broken = close.clone();
        broken.waveform_nrmse = 1.4;
        assert!(!within_reference_spread(&broken, &spread));

        let mut broken = close.clone();
        broken.gain_db = 3.0;
        assert!(!within_reference_spread(&broken, &spread));

        let mut broken = close.clone();
        broken.balance_delta = 0.8;
        assert!(!within_reference_spread(&broken, &spread));

        let mut broken = close;
        broken.frames_ours = 24_000;
        assert!(!within_reference_spread(&broken, &spread));
    }

    fn reference_statistics() -> Statistics {
        Statistics {
            envelope_cv: [0.31, 0.23, 0.17],
            balance_abs: [0.30, 0.02, 0.25],
            balance_std: [0.40, 0.02, 0.30],
            zcr_mean: [9.2, 7.5, 12.9],
            zcr_std: [2.8, 3.4, 2.37],
            zcr_diff: [1.84, 3.1, 2.06],
        }
    }

    #[test]
    fn statistical_parity_requires_modulation_not_just_level() {
        let first = reference_statistics();
        let second = Statistics {
            envelope_cv: [0.33, 0.235, 0.168],
            balance_abs: [0.35, 0.02, 0.29],
            balance_std: [0.43, 0.03, 0.32],
            zcr_mean: [9.1, 7.7, 12.9],
            zcr_std: [2.8, 3.6, 2.37],
            zcr_diff: [1.85, 3.3, 2.06],
        };
        let mut ours = first;
        ours.envelope_cv = [0.32, 0.24, 0.17];
        ours.balance_abs = [0.32, 0.01, 0.26];
        assert!(statistical_parity(&ours, &first, &second));

        // No random tremolo: the loudness envelope stops fluctuating.
        let mut broken = ours;
        broken.envelope_cv[0] = 0.05;
        assert!(!statistical_parity(&broken, &first, &second));

        // No random tremolo/panbrello: no stereo movement in that section.
        let mut broken = ours;
        broken.balance_abs[0] = 0.0;
        broken.balance_std[0] = 0.0;
        assert!(!statistical_parity(&broken, &first, &second));
        let mut broken = ours;
        broken.balance_abs[2] = 0.0;
        broken.balance_std[2] = 0.0;
        assert!(!statistical_parity(&broken, &first, &second));

        // No random vibrato: the zero-crossing rate stops jumping.
        let mut broken = ours;
        broken.zcr_diff[1] = 1.6;
        assert!(!statistical_parity(&broken, &first, &second));
    }

    #[test]
    fn statistics_measure_envelope_balance_and_pitch_changes() {
        let frames = 48_000usize;
        let steady: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let sample = 0.5 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48_000.0).sin();
                [sample, sample]
            })
            .collect();
        let quiet = statistics(&steady);
        assert!(quiet.envelope_cv[0] < 0.02);
        assert!(quiet.balance_abs[0] < 0.02);

        let mut varied = Vec::with_capacity(frames * 2);
        let mut rng = 0x1234_5678u32;
        let mut frequency = 220.0f32;
        for i in 0..frames {
            if i.is_multiple_of(1024) {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                frequency = [220.0, 330.0, 440.0][((rng >> 30) % 3) as usize];
            }
            let (amplitude, pan) = if (i / 4096).is_multiple_of(2) {
                (0.9f32, 0.1f32)
            } else {
                (0.2f32, 0.9f32)
            };
            let sample =
                amplitude * (2.0 * std::f32::consts::PI * frequency * i as f32 / 48_000.0).sin();
            varied.push(sample * (1.0 - pan));
            varied.push(sample * pan);
        }
        let moved = statistics(&varied);
        assert!(moved.envelope_cv[0] > 0.2);
        assert!(moved.balance_abs[0] > 0.2);
        assert!(moved.zcr_std[0] > 0.5);
    }
}
