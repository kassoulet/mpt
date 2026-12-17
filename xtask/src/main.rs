use std::{
    env, fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use xtask::{Report, SAMPLE_RATE};

fn main() -> ExitCode {
    let mut sinc = false;
    let mut html: Option<PathBuf> = None;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--sinc" => sinc = true,
            "--html" => match args.next() {
                Some(path) => html = Some(PathBuf::from(path)),
                None => {
                    eprintln!("--html needs a path");
                    return ExitCode::from(2);
                }
            },
            "-h" | "--help" => {
                println!("usage: xtask [--sinc] [--html report.html] [module ...]");
                println!();
                println!("Without paths, compares every module in testdata/modules.");
                return ExitCode::SUCCESS;
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    if paths.is_empty() {
        paths = xtask::default_corpus();
    }
    if !xtask::reference_available() {
        eprintln!("libopenmpt not found; install it (with pkg-config) to run parity checks");
        eprintln!(
            "parity results are recorded against libopenmpt {} (Debian package {})",
            xtask::LIBOPENMPT_VERSION,
            xtask::LIBOPENMPT_PACKAGE_VERSION
        );
        return ExitCode::from(2);
    }
    let reference_version = xtask::reference_version().unwrap_or("unknown");
    println!(
        "reference: libopenmpt {reference_version} (recorded {}, Debian package {})",
        xtask::LIBOPENMPT_VERSION,
        xtask::LIBOPENMPT_PACKAGE_VERSION
    );
    if !xtask::version_matches_recorded(reference_version) {
        eprintln!(
            "warning: local libopenmpt {reference_version} differs from recorded version {}",
            xtask::LIBOPENMPT_VERSION
        );
    }

    let wav_dir = match &html {
        Some(path) => {
            let dir = report_dir(path).join("wavs");
            if let Err(err) = fs::create_dir_all(&dir) {
                eprintln!("cannot create {}: {err}", dir.display());
                return ExitCode::FAILURE;
            }
            Some(dir)
        }
        None => None,
    };

    let mut failures = 0;
    let mut reports: Vec<Report> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    println!(
        "{:<28} {:>8} {:>8} {:>6} {:>6} {:>7} {:>7} {:>6} {:>6} {:>4}  verdict",
        "module", "ours", "ref", "corr", "nrmse", "gain", "bal", "wcorr", "wnrm", "lag"
    );
    for path in &paths {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        match xtask::compare_with_renders(path, sinc) {
            Ok(xtask::Comparison {
                report,
                ours,
                reference,
            }) => {
                if let Some(dir) = &wav_dir {
                    if let Err(err) = write_render_wavs(dir, &report.name, &ours, &reference) {
                        eprintln!("cannot write WAV for {}: {err}", report.name);
                        return ExitCode::FAILURE;
                    }
                }
                if !report.passed() {
                    failures += 1;
                }
                println!(
                    "{:<28} {:>8.3} {:>8.3} {:>6.3} {:>6.3} {:>7.2} {:>7.3} {:>6.3} {:>6.3} {:>+4}  {}",
                    report.name,
                    report.duration_seconds(),
                    report.reference_seconds(),
                    report.envelope_corr,
                    report.envelope_nrmse,
                    report.gain_db,
                    report.balance_delta,
                    report.waveform_corr,
                    report.waveform_nrmse,
                    report.waveform_lag,
                    if report.passed() { "ok" } else { "FAIL" }
                );
                reports.push(report);
            }
            Err(err) => {
                println!("{:<28} {err}", name);
                skipped.push(format!("{name}: {err}"));
            }
        }
    }
    println!(
        "\n{} compared, {failures} failed, {} skipped",
        reports.len(),
        skipped.len()
    );

    if let Some(path) = html {
        match fs::write(
            &path,
            render_html(sinc, reference_version, &reports, &skipped),
        ) {
            Ok(()) => println!("report written to {}", path.display()),
            Err(err) => {
                eprintln!("cannot write {}: {err}", path.display());
                return ExitCode::FAILURE;
            }
        }
    }
    if failures > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn report_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn wav_base(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn wav_filename(name: &str, side: &str) -> String {
    format!("{}-{side}.wav", wav_base(name))
}

fn write_render_wavs(
    dir: &Path,
    name: &str,
    ours: &[f32],
    reference: &[f32],
) -> std::io::Result<()> {
    write_wav(&dir.join(wav_filename(name, "ours")), ours)?;
    write_wav(&dir.join(wav_filename(name, "libopenmpt")), reference)
}

/// Short silence tail kept after the last audible sample in report WAVs.
const WAV_TAIL_FRAMES: usize = 2400;

fn quantize_wav_sample(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let frames = samples.len() / 2;
    // Drop trailing silence so long pattern tails do not bloat the published
    // report past GitHub Pages' 1 GB site limit.
    let mut end_frame = frames;
    while end_frame > 0 {
        let i = (end_frame - 1) * 2;
        if quantize_wav_sample(samples[i]) != 0 || quantize_wav_sample(samples[i + 1]) != 0 {
            break;
        }
        end_frame -= 1;
    }
    let frames = (end_frame + WAV_TAIL_FRAMES).min(frames);
    let riff_len = u32::try_from(frames * 4 + 36).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "render is too long for a WAV file",
        )
    })?;
    let data_len = riff_len - 36;
    let sample_rate = SAMPLE_RATE as u32;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&riff_len.to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&2u16.to_le_bytes());
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&(sample_rate * 4).to_le_bytes());
    header.extend_from_slice(&4u16.to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_len.to_le_bytes());

    let mut file = BufWriter::new(fs::File::create(path)?);
    file.write_all(&header)?;
    let mut chunk = Vec::with_capacity(4096 * 4);
    for block in samples[..frames * 2].chunks(4096 * 2) {
        chunk.clear();
        for &sample in block {
            let value = quantize_wav_sample(sample);
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        file.write_all(&chunk)?;
    }
    file.flush()
}

/// One page plus sidecar WAV files, so CI can publish it as-is.
fn render_html(
    sinc: bool,
    reference_version: &str,
    reports: &[Report],
    skipped: &[String],
) -> String {
    let passed = reports.iter().filter(|r| r.passed()).count();
    let mut rows = String::new();
    for report in reports {
        let verdict = if report.passed() { "ok" } else { "fail" };
        let ours = format!("wavs/{}", wav_filename(&report.name, "ours"));
        let reference = format!("wavs/{}", wav_filename(&report.name, "libopenmpt"));
        let renders = format!(
            "<div class=\"render\"><span class=\"label\">ours</span>\
             <audio controls preload=\"none\" src=\"{ours}\"></audio>\
             <a href=\"{ours}\" download>download</a></div>\
             <div class=\"render\"><span class=\"label\">libopenmpt</span>\
             <audio controls preload=\"none\" src=\"{reference}\"></audio>\
             <a href=\"{reference}\" download>download</a></div>"
        );
        rows.push_str(&format!(
            "<tr class=\"{verdict}\"><td>{}</td><td>{:.3}</td><td>{:.3}</td>\
             <td>{:.3}</td><td>{:.3}</td><td>{:.2}</td><td>{:.3}</td>\
             <td>{:.3}</td><td>{:.3}</td><td>{:+}</td><td>{}</td></tr>\n\
             <tr class=\"audio\"><td colspan=\"11\">{}</td></tr>\n",
            escape(&report.name),
            report.duration_seconds(),
            report.reference_seconds(),
            report.envelope_corr,
            report.envelope_nrmse,
            report.gain_db,
            report.balance_delta,
            report.waveform_corr,
            report.waveform_nrmse,
            report.waveform_lag,
            if report.passed() { "ok" } else { "FAIL" },
            renders,
        ));
    }
    let mut skipped_rows = String::new();
    for note in skipped {
        skipped_rows.push_str(&format!("<li>{}</li>\n", escape(note)));
    }
    format!(
        r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<title>openmodplug parity report</title>
<style>
body {{ font: 15px/1.5 system-ui, sans-serif; margin: 2rem auto; max-width: 62rem; padding: 0 1rem; color: #1b1f23; }}
h1 {{ font-size: 1.5rem; margin-bottom: .25rem; }}
p.lead {{ margin-top: 0; color: #57606a; }}
table {{ border-collapse: collapse; width: 100%; font-variant-numeric: tabular-nums; }}
th, td {{ padding: .3rem .5rem; border-bottom: 1px solid #d0d7de; text-align: right; }}
th:first-child, td:first-child {{ text-align: left; }}
tr.audio td {{ text-align: left; }}
tr.audio .render {{ display: inline-flex; align-items: center; gap: .4rem; margin: .15rem 1.5rem .15rem 0; vertical-align: middle; }}
tr.audio .label {{ color: #57606a; font-size: .85rem; }}
tr.audio audio {{ width: 13rem; height: 2rem; }}
tr.audio a {{ font-size: .85rem; }}
tr.fail td, tr.fail + tr.audio td {{ background: #fff5f5; }}
tr.fail td:last-child {{ color: #cf222e; font-weight: 600; }}
tr.ok td:last-child {{ color: #1a7f37; }}
.summary {{ font-size: 1.1rem; margin: 1rem 0; }}
.summary b {{ font-size: 1.4rem; }}
footer {{ margin-top: 2rem; color: #57606a; font-size: .9rem; }}
code {{ background: #f6f8fa; padding: 0 .2rem; border-radius: 3px; }}
</style>
<h1>openmodplug ↔ libopenmpt parity</h1>
<p class="lead">Both players render the same tracker module at 48 kHz stereo; the loudness
envelope, stereo balance and gain-matched waveform samples are compared against
libopenmpt <code>{reference_version}</code> (recorded version <code>{recorded_version}</code>, Debian package <code>{package_version}</code>).
Each render is also available as a 16-bit stereo WAV file for playback or download.</p>
<p class="summary"><b>{passed}/{total}</b> modules match libopenmpt
({failed} failed, {skipped} skipped) · kernel: <code>{kernel}</code></p>
<table>
<thead><tr><th>module</th><th>ours (s)</th><th>ref (s)</th><th>envelope corr</th>
<th>nrmse</th><th>gain (dB)</th><th>balance Δ</th><th>wave corr</th>
<th>wave nrmse</th><th>lag</th><th>verdict</th></tr></thead>
<tbody>
{rows}</tbody>
</table>
<h2>Skipped</h2>
<ul>
{skipped_rows}</ul>
<footer>Passing needs envelope correlation ≥ 0.90, NRMSE ≤ 0.50, waveform
correlation ≥ 0.95, waveform NRMSE ≤ 0.35, duration within 0.15 s of
libopenmpt, level within 2 dB and stereo balance within 0.25.</footer>
</html>
"#,
        total = reports.len(),
        failed = reports.len() - passed,
        skipped = skipped.len(),
        reference_version = escape(reference_version),
        recorded_version = xtask::LIBOPENMPT_VERSION,
        package_version = xtask::LIBOPENMPT_PACKAGE_VERSION,
        kernel = if sinc {
            "8-tap windowed sinc"
        } else {
            "linear"
        },
    )
}
