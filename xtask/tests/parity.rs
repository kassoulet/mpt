//! End-to-end parity with libopenmpt on the bundled module corpus.
//!
//! Skipped (with a printed note) when libopenmpt is not installed. The linear
//! kernel keeps the suite fast in debug builds; set
//! `OPENMODPLUG_PARITY_SINC=1` to exercise the 8-tap windowed sinc.

use std::path::Path;

#[test]
fn renders_match_libopenmpt() {
    if !xtask::reference_available() {
        eprintln!(
            "libopenmpt not found; skipping parity test (results are recorded against libopenmpt {})",
            xtask::LIBOPENMPT_VERSION
        );
        return;
    }
    let reference_version = xtask::reference_version().unwrap_or("unknown");
    eprintln!(
        "parity reference: libopenmpt {reference_version} (recorded {})",
        xtask::LIBOPENMPT_VERSION
    );
    let sinc = std::env::var("OPENMODPLUG_PARITY_SINC").is_ok_and(|v| v == "1");

    let corpus = xtask::default_corpus();
    assert!(!corpus.is_empty(), "testdata/modules has no module files");

    let mut failures = Vec::new();
    let mut skipped = Vec::new();
    let mut compared = 0;
    for path in &corpus {
        let name = file_name(path);
        let report = match xtask::compare(path, sinc) {
            Ok(report) => report,
            Err(xtask::CompareError::Parse(err))
                if name == "ice21_ambiguous.xm"
                    && err == openmodplug_formats::FormatError::Unsupported =>
            {
                skipped.push(format!("{name}: parse: {err:?}"));
                continue;
            }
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
                "{name}: corr {:.3}, nrmse {:.3}, {:.2}s vs {:.2}s, gain {:.2} dB, balance {:.3}, wave corr {:.3}, wave nrmse {:.3} @ {:+} frames",
                report.envelope_corr,
                report.envelope_nrmse,
                report.duration_seconds(),
                report.reference_seconds(),
                report.gain_db,
                report.balance_delta,
                report.waveform_corr,
                report.waveform_nrmse,
                report.waveform_lag,
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {compared} modules differ from libopenmpt {reference_version} (recorded {}, {} skipped):\n{}",
        failures.len(),
        xtask::LIBOPENMPT_VERSION,
        skipped.len(),
        failures.join("\n")
    );
    if !skipped.is_empty() {
        eprintln!(
            "{compared} modules matched libopenmpt {reference_version}; {} skipped:\n{}",
            skipped.len(),
            skipped.join("\n")
        );
    }
}

#[test]
fn every_corpus_module_parses() {
    let corpus = xtask::default_corpus();
    assert!(corpus.len() >= 10, "corpus unexpectedly small");
    for path in corpus {
        let data = std::fs::read(&path).expect("read module");
        let name = file_name(&path);
        if let Err(err) = openmodplug_formats::parse_module(&data) {
            // This XM has no valid XM signature; libopenmpt rejects it too.
            if name == "ice21_ambiguous.xm" && err == openmodplug_formats::FormatError::Unsupported
            {
                continue;
            }
            panic!("{name}: {err:?}");
        }
    }
}

/// `testdata/rejected` holds files that only *look* like modules: Ice Tracker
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
