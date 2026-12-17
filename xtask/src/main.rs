use std::{env, fs, path::PathBuf, process::ExitCode};

use xtask::Report;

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
        match xtask::compare(path, sinc) {
            Ok(report) => {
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
        if let Some(dir) = path.parent() {
            if let Err(err) = fs::create_dir_all(dir) {
                eprintln!("cannot create {}: {err}", dir.display());
                return ExitCode::FAILURE;
            }
        }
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

/// One self-contained page, so CI can publish it as-is.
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
        rows.push_str(&format!(
            "<tr class=\"{verdict}\"><td>{}</td><td>{:.3}</td><td>{:.3}</td>\
             <td>{:.3}</td><td>{:.3}</td><td>{:.2}</td><td>{:.3}</td>\
             <td>{:.3}</td><td>{:.3}</td><td>{:+}</td><td>{}</td></tr>\n",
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
tr.fail td {{ background: #fff5f5; }}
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
libopenmpt <code>{reference_version}</code> (recorded version <code>{recorded_version}</code>, Debian package <code>{package_version}</code>).</p>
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
