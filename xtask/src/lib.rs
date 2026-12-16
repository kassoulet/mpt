//! Differential tests against libopenmpt's renderer.
//!
//! Both sides render at 48 kHz stereo with volume ramping disabled, so the
//! only intended differences are the mixer gain and the resampler kernel.
//! Everything is compared on *shape* (loudness envelope and stereo balance),
//! not on individual samples, because libopenmpt's pre-amp and our master
//! volume are independently defined.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use openmodplug::{InterpolationMode, Player, RenderConfig};

pub const SAMPLE_RATE: f64 = 48_000.0;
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
    /// Whether our player reached the end of the song on its own.
    pub ours_finished: bool,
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
        self.ours_finished && (self.duration_seconds() - self.reference_seconds()).abs() <= 0.15
    }

    /// Parity verdict, shared by the CLI, the HTML report and the tests.
    pub fn passed(&self) -> bool {
        self.envelope_corr >= 0.90
            && self.envelope_nrmse <= 0.50
            && self.duration_ok()
            && self.balance_delta.abs() <= 0.25
            && self.gain_db.abs() <= Self::MAX_GAIN_DB
    }

    /// Allowed absolute level difference from libopenmpt, in dB.
    pub const MAX_GAIN_DB: f32 = 2.0;
}

#[derive(Debug)]
pub enum CompareError {
    Io(std::io::Error),
    Parse(openmodplug_formats::FormatError),
    NoReference(String),
    EmptyReference,
    SilentReference,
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

/// Every MOD in `testdata/modules`, sorted.
pub fn default_corpus() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata/modules");
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(OsStr::to_str)
                .map(|e| e.eq_ignore_ascii_case("mod"))
                .unwrap_or(false)
        })
        .collect();
    paths.sort();
    paths
}

/// Renders one module with both players and compares their envelopes.
///
/// `sinc` selects the 8-tap windowed-sinc kernel on both sides; linear is
/// used otherwise because it is much faster in debug builds.
pub fn compare(path: &Path, sinc: bool) -> Result<Report, CompareError> {
    let data = fs::read(path)?;
    let module = openmodplug_formats::parse_mod(&data).map_err(CompareError::Parse)?;

    let reference = render_reference(path, sinc)?;
    if reference.is_empty() {
        return Err(CompareError::EmptyReference);
    }
    // Modules using formats or instruments libopenmpt cannot render (e.g.
    // Startrekker AM external synthesis) produce silence; nothing to compare.
    if rms(&reference) < 1e-4 {
        return Err(CompareError::SilentReference);
    }

    let config = RenderConfig {
        sample_rate: SAMPLE_RATE,
        interpolation: if sinc {
            InterpolationMode::WindowedSinc8
        } else {
            InterpolationMode::Linear
        },
        ramp_frames: 0,
        stereo_separation: Some(128),
    };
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
    let ours_finished = player.is_finished();

    let frames = (ours.len() / 2).min(reference.len() / 2);
    let ours_l = left(&ours[..frames * 2]);
    let ours_r = right(&ours[..frames * 2]);
    let ref_l = left(&reference[..frames * 2]);
    let ref_r = right(&reference[..frames * 2]);

    let ours_env = envelope(&ours_l, &ours_r, ENVELOPE_FRAMES);
    let ref_env = envelope(&ref_l, &ref_r, ENVELOPE_FRAMES);
    let scale = rms(&ref_env) / rms(&ours_env).max(1e-12);
    let normalized: Vec<f32> = ours_env.iter().map(|v| v * scale).collect();

    Ok(Report {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        frames_ours: ours.len() / 2,
        frames_ref: reference.len() / 2,
        envelope_corr: correlation(&normalized, &ref_env),
        envelope_nrmse: nrmse(&normalized, &ref_env),
        gain_db: 20.0 * (rms(&ours_env) / rms(&ref_env).max(1e-12)).log10(),
        balance_delta: balance(&ours_l, &ours_r) - balance(&ref_l, &ref_r),
        ours_finished,
    })
}

/// Renders with libopenmpt, matching our rate, filter length, stereo
/// separation and (disabled) ramping.
fn render_reference(path: &Path, sinc: bool) -> Result<Vec<f32>, CompareError> {
    let binary = reference_binary()
        .ok_or_else(|| CompareError::NoReference(String::from("libopenmpt helper unavailable")))?;
    let out = std::env::temp_dir().join(format!(
        "openmodplug-ref-{}-{}.raw",
        std::process::id(),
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

/// Envelope window length in frames (43 ms at 48 kHz).
const ENVELOPE_FRAMES: usize = 2048;
