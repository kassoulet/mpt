use std::{
    env, fs,
    io::BufWriter,
    path::{Path, PathBuf},
    process::ExitCode,
};

use opus_pure::{Application, OggOpusWriter, OpusEncoder, OpusHead, MAX_PACKET_BYTES};
use xtask::report::check_report as verify_report;
use xtask::Report;

fn main() -> ExitCode {
    let mut sinc = false;
    let mut allow_failures = false;
    let mut html: Option<PathBuf> = None;
    let mut check_report: Option<PathBuf> = None;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--sinc" => sinc = true,
            "--allow-failures" => allow_failures = true,
            "--html" => match args.next() {
                Some(path) => html = Some(PathBuf::from(path)),
                None => {
                    eprintln!("--html needs a path");
                    return ExitCode::from(2);
                }
            },
            "--check-report" => match args.next() {
                Some(path) => check_report = Some(PathBuf::from(path)),
                None => {
                    eprintln!("--check-report needs a path");
                    return ExitCode::from(2);
                }
            },
            "-h" | "--help" => {
                println!(
                    "usage: xtask [--sinc] [--allow-failures] [--html report.html] [--check-report report.html] [module ...]"
                );
                println!();
                println!("Without paths, compares every module in testdata/modules, tests/fixtures/reference and tests/fixtures/openmpt-failing.");
                println!("--check-report validates report size and audio files without rendering.");
                println!("--allow-failures keeps exit status 0 when parity modules fail; real errors still fail.");
                return ExitCode::SUCCESS;
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    if let Some(path) = check_report {
        if html.is_some() || !paths.is_empty() {
            eprintln!("--check-report cannot be combined with --html or module paths");
            return ExitCode::from(2);
        }
        return match verify_report(&path) {
            Ok(check) => {
                println!("report check passed: {}", check.summary());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("report check failed for {}:\n{err}", path.display());
                ExitCode::FAILURE
            }
        };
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

    let audio_dir = match &html {
        Some(path) => {
            let dir = report_dir(path).join("audio");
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
                if let Some(dir) = &audio_dir {
                    if let Err(err) = write_render_audio(dir, &report.name, &ours, &reference) {
                        eprintln!("cannot write audio for {}: {err}", report.name);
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
        match verify_report(&path) {
            Ok(check) => println!("report check passed: {}", check.summary()),
            Err(err) => {
                eprintln!("report check failed for {}:\n{err}", path.display());
                return ExitCode::FAILURE;
            }
        }
    }
    if failures > 0 && !allow_failures {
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

fn audio_filename(name: &str, side: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{base}-{side}.opus")
}

fn write_render_audio(
    dir: &Path,
    name: &str,
    ours: &[f32],
    reference: &[f32],
) -> std::io::Result<()> {
    write_opus(&dir.join(audio_filename(name, "ours")), ours)?;
    write_opus(&dir.join(audio_filename(name, "libopenmpt")), reference)
}

/// Short silence tail kept after the last audible sample in report audio.
const AUDIO_TAIL_FRAMES: usize = 2400;
/// Report audio sample rate and 20 ms Opus frame size.
const OPUS_SAMPLE_RATE: i32 = 48_000;
const OPUS_FRAME_FRAMES: usize = 960;
/// Stereo bitrate for report audio.
const OPUS_BITRATE: i32 = 96_000;

fn audible(sample: f32) -> bool {
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16 != 0
}

fn write_opus(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let frames = samples.len() / 2;
    let mut end_frame = frames;
    while end_frame > 0 {
        let i = (end_frame - 1) * 2;
        if audible(samples[i]) || audible(samples[i + 1]) {
            break;
        }
        end_frame -= 1;
    }
    let frames = (end_frame + AUDIO_TAIL_FRAMES).min(frames);
    let mut encoder = OpusEncoder::new(OPUS_SAMPLE_RATE, 2, Application::Audio).map_err(opus_io)?;
    encoder.bitrate_bps = OPUS_BITRATE;
    let head = OpusHead::for_encoder(&encoder, OPUS_SAMPLE_RATE as u32);
    let pre_skip = i64::from(head.pre_skip);
    let packet_frames = (frames + pre_skip as usize).div_ceil(OPUS_FRAME_FRAMES);
    let final_granule = pre_skip + frames as i64;
    let file = BufWriter::new(fs::File::create(path)?);
    let mut writer = OggOpusWriter::new(file, head).map_err(opus_io)?;
    let mut packet = vec![0u8; MAX_PACKET_BYTES];
    let mut block = vec![0.0f32; OPUS_FRAME_FRAMES * 2];
    for packet_index in 0..packet_frames {
        let start = (packet_index * OPUS_FRAME_FRAMES).min(frames);
        let end = (start + OPUS_FRAME_FRAMES).min(frames);
        block.fill(0.0);
        block[..(end - start) * 2].copy_from_slice(&samples[start * 2..end * 2]);
        let len = encoder
            .encode(&block, OPUS_FRAME_FRAMES, &mut packet)
            .map_err(opus_io)?;
        if packet_index + 1 == packet_frames {
            let duration = u32::try_from(final_granule - writer.granule()).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid Opus final granule position",
                )
            })?;
            writer
                .write_packet_with_duration(&packet[..len], duration)
                .map_err(opus_io)?;
        } else {
            writer.write_packet(&packet[..len]).map_err(opus_io)?;
        }
    }
    writer.finish().map_err(opus_io)?;
    Ok(())
}

fn opus_io(err: opus_pure::Error) -> std::io::Error {
    std::io::Error::other(err)
}

/// One page plus sidecar Opus files, so CI can publish it as-is.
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
        let ours = format!("audio/{}", audio_filename(&report.name, "ours"));
        let reference = format!("audio/{}", audio_filename(&report.name, "libopenmpt"));
        let renders = format!(
            "<div class=\"render\"><span class=\"label\">ours</span>\
             <audio controls preload=\"none\"><source src=\"{ours}\" type=\"audio/ogg; codecs=opus\"></audio>\
             <a href=\"{ours}\" download>download</a></div>\
             <div class=\"render\"><span class=\"label\">libopenmpt</span>\
             <audio controls preload=\"none\"><source src=\"{reference}\" type=\"audio/ogg; codecs=opus\"></audio>\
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
Each render is also available as an Ogg Opus audio file for playback or
download. Current Chrome, Firefox, Edge, and Safari 18.4 or newer can play
Opus in the page; use the download links in older browsers.</p>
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
