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

fn song_anchor(name: &str) -> String {
    format!("song-{}", audio_base(name))
}

fn failed_check_spans(failures: &[String]) -> String {
    failures
        .iter()
        .map(|detail| format!("<span class=\"failed-check\">{}</span>", escape(detail)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Filter controls for the song list. Filters by song name or failed check.
const REPORT_SCRIPT: &str = r#"<script>
(function () {
  var input = document.getElementById("song-filter");
  var only = document.getElementById("only-failures");
  var count = document.getElementById("filter-count");
  var songs = Array.prototype.slice.call(document.querySelectorAll("section.song"));
  var groups = Array.prototype.slice.call(document.querySelectorAll("details.song-group"));
  var top = document.getElementById("top-failures");
  var topItems = top ? Array.prototype.slice.call(top.querySelectorAll("li")) : [];
  function apply() {
    var query = input.value.trim().toLowerCase();
    var onlyFailed = only.checked;
    var active = query !== "" || onlyFailed;
    var shown = 0;
    songs.forEach(function (song) {
      var name = song.querySelector("h3").textContent.toLowerCase();
      var checks = Array.prototype.map.call(song.querySelectorAll(".failed-check"), function (el) {
        return el.textContent;
      }).join(" ").toLowerCase();
      var visible = (query === "" || name.indexOf(query) !== -1 || checks.indexOf(query) !== -1)
        && (!onlyFailed || song.classList.contains("fail"));
      song.hidden = !visible;
      if (visible) shown += 1;
    });
    groups.forEach(function (group) {
      var any = Array.prototype.some.call(group.querySelectorAll("section.song"), function (song) {
        return !song.hidden;
      });
      group.hidden = !any;
      if (any && active) group.open = true;
    });
    if (top) {
      var topShown = 0;
      topItems.forEach(function (item) {
        var visible = query === "" || item.textContent.toLowerCase().indexOf(query) !== -1;
        item.hidden = !visible;
        if (visible) topShown += 1;
      });
      top.hidden = topShown === 0;
    }
    count.textContent = shown === songs.length
      ? ""
      : "Showing " + shown + " of " + songs.length + " songs";
  }
  function openHashTarget() {
    var target = document.getElementById(location.hash.slice(1));
    var group = target && target.closest("details.song-group");
    if (group) group.open = true;
  }
  input.addEventListener("input", apply);
  only.addEventListener("change", apply);
  window.addEventListener("hashchange", openHashTarget);
  openHashTarget();
})();
</script>"#;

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
            let failures = report.failed_checks();
            let ok = failures.is_empty();
            let verdict = if ok { "ok" } else { "fail" };
            let ours = format!("audio/{}", audio_filename(&report.name, "ours"));
            let reference = format!("audio/{}", audio_filename(&report.name, "libopenmpt"));
            let failed_block = if ok {
                String::new()
            } else {
                format!(
                    "<div class=\"failed-checks\"><em>failed checks</em> {}</div>\n\
                     ",
                    failed_check_spans(&failures)
                )
            };
            sections.push_str(&format!(
                "<section class=\"song {verdict}\" id=\"{anchor}\">\n\
                 <div class=\"song-head\"><h3>{name}</h3><span class=\"verdict\">{label}</span></div>\n\
                 <div class=\"metrics\">\
                 <span><em>ours</em> {duration:.3} s</span>\
                 <span><em>ref</em> {ref_seconds:.3} s</span>\
                 <span><em>envelope corr</em> {envelope_corr:.3}</span>\
                 <span><em>nrmse</em> {envelope_nrmse:.3}</span>\
                 <span><em>gain</em> {gain_db:.2} dB</span>\
                 <span><em>balance Δ</em> {balance_delta:.3}</span>\
                 <span><em>wave corr</em> {waveform_corr:.3}</span>\
                 <span><em>wave nrmse</em> {waveform_nrmse:.3}</span>\
                 <span><em>lag</em> {waveform_lag:+}</span>\
                 </div>\n\
                 {failed_block}<div class=\"renders\">\
                 <div class=\"render\"><span class=\"label\">ours</span>\
                 <audio controls preload=\"none\"><source src=\"{ours}\" type=\"audio/ogg; codecs=opus\"></audio>\
                 <a href=\"{ours}\" download>download</a></div>\
                 <div class=\"render\"><span class=\"label\">libopenmpt</span>\
                 <audio controls preload=\"none\"><source src=\"{reference}\" type=\"audio/ogg; codecs=opus\"></audio>\
                 <a href=\"{reference}\" download>download</a></div>\
                 </div>\n\
                 </section>\n",
                anchor = song_anchor(&report.name),
                name = escape(&report.name),
                label = if ok { "ok" } else { "FAIL" },
                duration = report.duration_seconds(),
                ref_seconds = report.reference_seconds(),
                envelope_corr = report.envelope_corr,
                envelope_nrmse = report.envelope_nrmse,
                gain_db = report.gain_db,
                balance_delta = report.balance_delta,
                waveform_corr = report.waveform_corr,
                waveform_nrmse = report.waveform_nrmse,
                waveform_lag = report.waveform_lag,
            ));
        }
        sections.push_str("</details>\n");
    }
    let mut top: Vec<(&Report, Vec<String>)> = reports
        .iter()
        .filter_map(|(report, _)| {
            let failures = report.failed_checks();
            (!failures.is_empty()).then_some((report, failures))
        })
        .collect();
    top.sort_by(|(a, a_fail), (b, b_fail)| {
        b_fail
            .len()
            .cmp(&a_fail.len())
            .then_with(|| a.name.cmp(&b.name))
    });
    let top_failures = if top.is_empty() {
        String::new()
    } else {
        let mut items = String::new();
        for (report, failures) in &top {
            items.push_str(&format!(
                "<li><a href=\"#{anchor}\">{name}</a> {checks}</li>\n",
                anchor = song_anchor(&report.name),
                name = escape(&report.name),
                checks = failed_check_spans(failures),
            ));
        }
        format!(
            "<section class=\"top-failures\" id=\"top-failures\">\n\
             <h2>Top failures <span class=\"group-count\">{count} songs · ranked by failed checks</span></h2>\n\
             <ol>\n{items}</ol>\n\
             </section>\n",
            count = top.len(),
            items = items,
        )
    };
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
[hidden] {{ display: none !important; }}
.filter {{ display: flex; flex-wrap: wrap; align-items: center; gap: .4rem 1rem; margin: 1rem 0; padding: .5rem .75rem; border: 1px solid #d0d7de; border-radius: 6px; background: #f6f8fa; font-size: .9rem; }}
.filter input[type="search"] {{ font: inherit; padding: .15rem .4rem; min-width: 15rem; }}
.filter input[type="checkbox"] {{ vertical-align: middle; }}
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
.failed-checks {{ display: flex; flex-wrap: wrap; align-items: center; gap: .25rem .4rem; margin: .1rem 0 .45rem; font-size: .85rem; }}
.failed-checks em {{ color: #57606a; font-style: normal; margin-right: .2rem; }}
.failed-check {{ display: inline-block; padding: 0 .45rem; border-radius: 999px; background: #ffebe9; border: 1px solid #ffcecb; color: #a40e26; font-variant-numeric: tabular-nums; }}
.top-failures {{ margin: 1.5rem 0; padding: .65rem 1rem; border: 1px solid #cf222e; border-radius: 6px; background: #fff5f5; }}
.top-failures h2 {{ font-size: 1.1rem; margin: 0; }}
.top-failures ol {{ margin: .4rem 0 0; padding-left: 1.5rem; }}
.top-failures li {{ margin: .3rem 0; }}
.top-failures li .failed-check {{ margin-left: .25rem; }}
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
<p>Each failed song lists the checks it missed. The filter finds a song by name
or failed check, and the list below ranks failures by number of failed checks.</p>
<div class="filter">
<label>Filter <input type="search" id="song-filter" placeholder="name or failed check" autocomplete="off"></label>
<label><input type="checkbox" id="only-failures"> Only failures</label>
<span id="filter-count" class="group-count"></span>
</div>
{top_failures}
{sections}
<h2>Skipped</h2>
<ul>
{skipped_rows}</ul>
<footer>Passing needs envelope correlation ≥ 0.90, NRMSE ≤ 0.50, waveform
correlation ≥ 0.95, waveform NRMSE ≤ 0.35, duration within 0.15 s of
libopenmpt, level within 2 dB and stereo balance within 0.25.</footer>
{script}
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
        top_failures = top_failures,
        script = REPORT_SCRIPT,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(name: &str) -> Report {
        Report {
            name: name.to_owned(),
            frames_ours: 48_000,
            frames_ref: 48_000,
            envelope_corr: 0.99,
            envelope_nrmse: 0.02,
            gain_db: 0.0,
            balance_delta: 0.0,
            waveform_corr: 0.99,
            waveform_nrmse: 0.02,
            waveform_lag: 0,
            ours_finished: true,
        }
    }

    #[test]
    fn html_lists_failed_checks_and_ranks_top_failures() {
        let mut one = report("one.it");
        one.envelope_corr = 0.80;
        let mut two = report("two.it");
        two.gain_db = 4.0;
        two.balance_delta = 0.5;
        two.ours_finished = false;
        let reports = vec![
            (report("ok.it"), "demo-songs"),
            (one, "demo-songs"),
            (two, "demo-songs"),
        ];
        let html = render_html(false, "0.6.9", &reports, &[]);
        assert!(html.contains("id=\"song-one.it\""));
        assert!(html.contains("envelope corr 0.800 &lt; 0.90"));
        assert!(html.contains("render did not reach the end of the song"));
        assert!(html.contains("level +4.00 dB (limit ±2.0 dB)"));
        assert!(html.contains("balance Δ +0.500 (limit ±0.25)"));
        assert!(html.contains("id=\"top-failures\""));
        assert!(html.contains("id=\"song-filter\""));
        assert!(html.contains("id=\"only-failures\""));
        // two.it failed more checks, so it comes before one.it.
        let top = &html[html.find("id=\"top-failures\"").unwrap()..];
        assert!(top.find("two.it").unwrap() < top.find("one.it").unwrap());

        let passing = render_html(false, "0.6.9", &reports[..1], &[]);
        assert!(!passing.contains("id=\"top-failures\""));
    }
}
