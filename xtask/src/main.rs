use std::{
    collections::BTreeSet,
    env, fs,
    io::BufWriter,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
};

use opus_pure::{Application, OggOpusWriter, OpusEncoder, OpusHead, MAX_PACKET_BYTES};
use xtask::cache::{Cache, CacheEntry};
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

    let cache = match Cache::open(xtask::cache::default_cache_dir(), reference_version, sinc) {
        Ok(cache) => Some(cache),
        Err(err) => {
            eprintln!("warning: parity cache disabled: {err}");
            None
        }
    };

    let mut failures = 0;
    let mut reports: Vec<(Report, &'static str)> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    println!(
        "{:<28} {:>8} {:>8} {:>6} {:>6} {:>7} {:>7} {:>6} {:>6} {:>4}  verdict",
        "module", "ours", "ref", "corr", "nrmse", "gain", "bal", "wcorr", "wnrm", "lag"
    );
    let results = run_songs(&paths, sinc, audio_dir.as_deref(), cache.as_ref());
    for (path, result) in paths.iter().zip(results) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        match result {
            Ok(SongOutcome::Compared { report, section }) => {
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
                reports.push((report, section));
            }
            Ok(SongOutcome::Skipped(message)) => {
                println!("{:<28} {message}", name);
                skipped.push(format!("{name}: {message}"));
            }
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::FAILURE;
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

enum SongOutcome {
    Compared {
        report: Report,
        section: &'static str,
    },
    Skipped(String),
}

fn run_songs(
    paths: &[PathBuf],
    sinc: bool,
    audio_dir: Option<&Path>,
    cache: Option<&Cache>,
) -> Vec<Result<SongOutcome, String>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let next = AtomicUsize::new(0);
    let worker_count = std::thread::available_parallelism()
        .map_or(1, |count| count.get())
        .min(paths.len());
    let chunks = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let next = &next;
            handles.push(scope.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= paths.len() {
                        break;
                    }
                    local.push((index, process_song(&paths[index], sinc, audio_dir, cache)));
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("parity worker panicked"))
            .collect::<Vec<_>>()
    });
    let mut results: Vec<Option<Result<SongOutcome, String>>> = Vec::with_capacity(paths.len());
    results.resize_with(paths.len(), || None);
    for chunk in chunks {
        for (index, result) in chunk {
            results[index] = Some(result);
        }
    }
    results
        .into_iter()
        .map(|result| result.expect("missing parity result"))
        .collect()
}

fn process_song(
    path: &Path,
    sinc: bool,
    audio_dir: Option<&Path>,
    cache: Option<&Cache>,
) -> Result<SongOutcome, String> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let cache_key = cache.and_then(|cache| cache.key(path));
    if let (Some(cache), Some(key)) = (cache, cache_key.as_deref()) {
        if let Some(entry) = cache.load(key, &name) {
            match entry {
                CacheEntry::Skipped(message) => return Ok(SongOutcome::Skipped(message)),
                CacheEntry::Report(report) => {
                    if audio_ready(audio_dir, &report.name, key) {
                        return Ok(SongOutcome::Compared {
                            report,
                            section: source_section(path),
                        });
                    }
                }
            }
        }
    }
    match xtask::compare_with_renders(path, sinc) {
        Ok(xtask::Comparison {
            report,
            ours,
            reference,
        }) => {
            if let Some(dir) = audio_dir {
                if let Err(err) =
                    write_render_audio(dir, &report.name, &ours, &reference, cache_key.as_deref())
                {
                    return Err(format!("cannot write audio for {}: {err}", report.name));
                }
            }
            if let (Some(cache), Some(key)) = (cache, cache_key.as_deref()) {
                let _ = cache.store(key, &name, &CacheEntry::Report(report.clone()));
            }
            Ok(SongOutcome::Compared {
                report,
                section: source_section(path),
            })
        }
        Err(err) => {
            let message = err.to_string();
            // Module errors are stable, but an I/O failure may be temporary.
            if !matches!(err, xtask::CompareError::Io(_)) {
                if let (Some(cache), Some(key)) = (cache, cache_key.as_deref()) {
                    let _ = cache.store(key, &name, &CacheEntry::Skipped(message.clone()));
                }
            }
            Ok(SongOutcome::Skipped(message))
        }
    }
}

fn audio_ready(audio_dir: Option<&Path>, name: &str, key: &str) -> bool {
    let Some(dir) = audio_dir else {
        return true;
    };
    let stamp = dir.join(audio_stamp_filename(name));
    fs::read_to_string(stamp).is_ok_and(|text| text == key)
        && ["ours", "libopenmpt"].into_iter().all(|side| {
            fs::metadata(dir.join(audio_filename(name, side)))
                .is_ok_and(|metadata| metadata.len() > 0)
        })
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

const REPORT_SECTIONS: [&str; 7] = [
    "demo-songs",
    "mod-player-tests",
    "it-player-tests",
    "xm-player-tests",
    "s3m-player-tests",
    "mptm-player-tests",
    "other-modules",
];

fn reference_test_paths() -> &'static BTreeSet<String> {
    static PATHS: OnceLock<BTreeSet<String>> = OnceLock::new();
    PATHS.get_or_init(|| {
        let manifest =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/reference/MANIFEST.md");
        let Ok(text) = fs::read_to_string(manifest) else {
            return BTreeSet::new();
        };
        text.lines()
            .filter_map(|line| {
                let mut columns = line.split('|').map(str::trim);
                columns.next()?;
                let path = columns.next()?.trim_matches('`');
                columns.next()?;
                columns.next()?;
                let artist = columns.next()?;
                (artist == "OpenMPT test suite").then(|| path.to_owned())
            })
            .collect()
    })
}

fn extension_section(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
    if extension.eq_ignore_ascii_case("mod") {
        "mod-player-tests"
    } else if extension.eq_ignore_ascii_case("it") {
        "it-player-tests"
    } else if extension.eq_ignore_ascii_case("xm") {
        "xm-player-tests"
    } else if extension.eq_ignore_ascii_case("s3m") {
        "s3m-player-tests"
    } else if extension.eq_ignore_ascii_case("mptm") {
        "mptm-player-tests"
    } else {
        "other-modules"
    }
}

fn source_section(path: &Path) -> &'static str {
    let path = path.to_string_lossy().replace('\\', "/");
    const REFERENCE: &str = "tests/fixtures/reference/";
    if let Some(index) = path.find(REFERENCE) {
        let relative = &path[index + REFERENCE.len()..];
        if !reference_test_paths().contains(relative) {
            return "demo-songs";
        }
    }
    extension_section(&path)
}

fn audio_base(name: &str) -> String {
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

fn audio_filename(name: &str, side: &str) -> String {
    format!("{}-{side}.opus", audio_base(name))
}

/// Sidecar file that ties the audio pair to the cached report's cache key.
fn audio_stamp_filename(name: &str) -> String {
    format!("{}.key", audio_base(name))
}

fn write_render_audio(
    dir: &Path,
    name: &str,
    ours: &[f32],
    reference: &[f32],
    key: Option<&str>,
) -> std::io::Result<()> {
    write_opus(&dir.join(audio_filename(name, "ours")), ours)?;
    write_opus(&dir.join(audio_filename(name, "libopenmpt")), reference)?;
    let stamp = dir.join(audio_stamp_filename(name));
    match key {
        Some(key) => fs::write(stamp, key),
        None => {
            let _ = fs::remove_file(stamp);
            Ok(())
        }
    }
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
    reports: &[(Report, &'static str)],
    skipped: &[String],
) -> String {
    let passed = reports.iter().filter(|(r, _)| r.passed()).count();
    let mut sections = String::new();
    for group in REPORT_SECTIONS {
        let total = reports
            .iter()
            .filter(|(_, section)| *section == group)
            .count();
        if total == 0 {
            continue;
        }
        let group_passed = reports
            .iter()
            .filter(|(report, section)| *section == group && report.passed())
            .count();
        sections.push_str(&format!(
            "<details class=\"song-group\" id=\"{group}\" open>\n\
             <summary><h2>{group} <span class=\"group-count\">{total} songs · {group_passed} ok</span></h2></summary>\n",
        ));
        for (report, section) in reports {
            if *section != group {
                continue;
            }
            let verdict = if report.passed() { "ok" } else { "fail" };
            let ours = format!("audio/{}", audio_filename(&report.name, "ours"));
            let reference = format!("audio/{}", audio_filename(&report.name, "libopenmpt"));
            sections.push_str(&format!(
                "<section class=\"song {verdict}\">\n\
                 <div class=\"song-head\"><h3>{}</h3><span class=\"verdict\">{}</span></div>\n\
                 <div class=\"metrics\">\
                 <span><em>ours</em> {:.3} s</span>\
                 <span><em>ref</em> {:.3} s</span>\
                 <span><em>envelope corr</em> {:.3}</span>\
                 <span><em>nrmse</em> {:.3}</span>\
                 <span><em>gain</em> {:.2} dB</span>\
                 <span><em>balance Δ</em> {:.3}</span>\
                 <span><em>wave corr</em> {:.3}</span>\
                 <span><em>wave nrmse</em> {:.3}</span>\
                 <span><em>lag</em> {:+}</span>\
                 </div>\n\
                 <div class=\"renders\">\
                 <div class=\"render\"><span class=\"label\">ours</span>\
                 <audio controls preload=\"none\"><source src=\"{ours}\" type=\"audio/ogg; codecs=opus\"></audio>\
                 <a href=\"{ours}\" download>download</a></div>\
                 <div class=\"render\"><span class=\"label\">libopenmpt</span>\
                 <audio controls preload=\"none\"><source src=\"{reference}\" type=\"audio/ogg; codecs=opus\"></audio>\
                 <a href=\"{reference}\" download>download</a></div>\
                 </div>\n\
                 </section>\n",
                escape(&report.name),
                if report.passed() { "ok" } else { "FAIL" },
                report.duration_seconds(),
                report.reference_seconds(),
                report.envelope_corr,
                report.envelope_nrmse,
                report.gain_db,
                report.balance_delta,
                report.waveform_corr,
                report.waveform_nrmse,
                report.waveform_lag,
            ));
        }
        sections.push_str("</details>\n");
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
.song-group {{ margin: 2rem 0; }}
.song-group > summary {{ cursor: pointer; border-bottom: 2px solid #d0d7de; padding-bottom: .35rem; }}
.song-group[open] > summary {{ margin-bottom: .8rem; }}
.song-group > summary h2 {{ display: inline; font-size: 1.25rem; margin: 0; }}
.group-count {{ color: #57606a; font-size: .85rem; font-weight: 400; margin-left: .5rem; }}
.song {{ border: 1px solid #d0d7de; border-radius: 6px; padding: .65rem 1rem; margin: .8rem 0; }}
.song.fail {{ border-color: #cf222e; background: #fff5f5; }}
.song-head {{ display: flex; align-items: baseline; justify-content: space-between; gap: 1rem; }}
.song-head h3 {{ font-size: 1.05rem; margin: 0; }}
.verdict {{ font-weight: 600; color: #1a7f37; }}
.song.fail .verdict {{ color: #cf222e; }}
.metrics {{ display: flex; flex-wrap: wrap; gap: .15rem 1.1rem; margin: .35rem 0 .45rem; font-variant-numeric: tabular-nums; font-size: .9rem; }}
.metrics em {{ color: #57606a; font-style: normal; }}
.renders {{ display: flex; flex-wrap: wrap; gap: .15rem 1.5rem; }}
.render {{ display: inline-flex; align-items: center; gap: .4rem; margin: .15rem 0; }}
.label {{ color: #57606a; font-size: .85rem; }}
audio {{ width: 13rem; height: 2rem; }}
.render a {{ font-size: .85rem; }}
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
{sections}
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
