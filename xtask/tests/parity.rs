//! End-to-end parity with libopenmpt on the bundled MOD corpus.
//!
//! Skipped (with a printed note) when libopenmpt is not installed. The linear
//! kernel keeps the suite fast in debug builds; set
//! `OPENMODPLUG_PARITY_SINC=1` to exercise the 8-tap windowed sinc.

use std::path::Path;

/// Modules that must match libopenmpt. The rest of the corpus is still
/// rendered and compared, but differences are reported by the `xtask` table
/// and the published report instead of failing the build: they need features
/// that are not implemented yet (see the README's "Not implemented" list).
const KNOWN_GOOD: &[&str] = &[
    "TDZ3.MOD",
    "pattern_loop_dt.mod",
    "pattern_loop_dt_breakjump.mod",
    "pattern_loop_octalyser.mod",
    "pattern_loop_octalyser_breakjump.mod",
];

#[test]
fn renders_match_libopenmpt() {
    if !xtask::reference_available() {
        eprintln!("libopenmpt not found; skipping parity test");
        return;
    }
    let sinc = std::env::var("OPENMODPLUG_PARITY_SINC").is_ok_and(|v| v == "1");

    let corpus = xtask::default_corpus();
    assert!(!corpus.is_empty(), "testdata/modules has no MOD files");

    let mut failures = Vec::new();
    let mut skipped = Vec::new();
    let mut compared = 0;
    for path in &corpus {
        let name = file_name(path);
        let report = match xtask::compare(path, sinc) {
            Ok(report) => report,
            Err(xtask::CompareError::Parse(err)) => panic!("{name}: {err:?}"),
            // Formats or instruments libopenmpt cannot render have nothing to
            // compare against; report them instead of failing.
            Err(err) => {
                skipped.push(format!("{name}: {err}"));
                continue;
            }
        };
        compared += 1;
        if !report.passed() {
            failures.push(format!(
                "{name}: corr {:.3}, nrmse {:.3}, {:.2}s vs {:.2}s, balance {:.3}",
                report.envelope_corr,
                report.envelope_nrmse,
                report.duration_seconds(),
                report.reference_seconds(),
                report.balance_delta,
            ));
        }
    }

    let regressions: Vec<&String> = failures
        .iter()
        .filter(|line| KNOWN_GOOD.iter().any(|name| line.starts_with(name)))
        .collect();
    assert!(
        regressions.is_empty(),
        "{} known-good modules regressed:\n{}",
        regressions.len(),
        regressions
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    for expected in KNOWN_GOOD {
        assert!(
            corpus
                .iter()
                .any(|path| file_name(path) == *expected),
            "{expected} missing from the corpus"
        );
    }
    if !failures.is_empty() {
        eprintln!(
            "{} of {compared} modules still differ from libopenmpt ({} skipped):\n{}",
            failures.len(),
            skipped.len(),
            failures.join("\n")
        );
    }
}

#[test]
fn every_corpus_module_parses() {
    let corpus = xtask::default_corpus();
    assert!(corpus.len() >= 10, "corpus unexpectedly small");
    for path in corpus {
        let data = std::fs::read(&path).expect("read module");
        if let Err(err) = openmodplug_formats::parse_mod(&data) {
            panic!("{}: {err:?}", file_name(&path));
        }
    }
}

/// `testdata/rejected` holds files that only *look* like mods: Ice Tracker
/// music with a `.mod` extension, which libopenmpt rejects as well.
#[test]
fn packed_ice_modules_are_rejected() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata/rejected");
    let mut checked = 0;
    for entry in std::fs::read_dir(dir).expect("testdata/rejected") {
        let path = entry.expect("entry").path();
        let data = std::fs::read(&path).expect("read file");
        assert!(
            openmodplug_formats::parse_mod(&data).is_err(),
            "{} should not parse as a MOD",
            file_name(&path)
        );
        checked += 1;
    }
    assert!(checked >= 10, "only {checked} rejected files");
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}
