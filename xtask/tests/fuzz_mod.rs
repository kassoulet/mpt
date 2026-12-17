//! Randomized differential test for small MOD files.
//!
//! Each case generates a deterministic, valid 31-sample `M.K.` MOD from a
//! seed, renders it with both players, and checks the same parity rules as
//! the corpus test. Set `OPENMODPLUG_FUZZ_CASES` for a longer run and
//! `OPENMODPLUG_FUZZ_SEED` to reproduce a failing case.

use std::path::PathBuf;

const DEFAULT_CASES: usize = 24;
const DEFAULT_SEED: u64 = 0x4d4f_4446_555a_5a21;

const PERIODS: [u16; 36] = [
    856, 808, 762, 720, 678, 640, 604, 570, 538, 508, 480, 453, 428, 404, 381, 360, 339, 320, 302,
    285, 269, 254, 240, 226, 214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120, 113,
];

#[test]
fn generated_mod_files_match_libopenmpt() {
    if !xtask::reference_available() {
        eprintln!(
            "libopenmpt not found; skipping MOD fuzz test (recorded libopenmpt {})",
            xtask::LIBOPENMPT_VERSION
        );
        return;
    }
    let cases = env_number("OPENMODPLUG_FUZZ_CASES", DEFAULT_CASES);
    let base_seed = env_number("OPENMODPLUG_FUZZ_SEED", DEFAULT_SEED);
    let version = xtask::reference_version().unwrap_or("unknown");
    eprintln!(
        "MOD fuzz: {cases} cases against libopenmpt {version} (recorded {})",
        xtask::LIBOPENMPT_VERSION
    );

    let dir = std::env::temp_dir();
    let mut failures = Vec::new();
    let mut compared = 0;
    for case in 0..cases {
        let seed = base_seed.wrapping_add((case as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let module = generate_mod(seed);
        let path: PathBuf = dir.join(format!(
            "openmodplug-fuzz-{}-{seed:016x}.mod",
            std::process::id()
        ));
        std::fs::write(&path, &module).expect("write generated MOD");
        match xtask::compare(&path, false) {
            Ok(report) if report.passed() => {
                let _ = std::fs::remove_file(&path);
                compared += 1;
            }
            Ok(report) => {
                failures.push(format!(
                    "seed {seed:#018x} ({path:?}): corr {:.3}, nrmse {:.3}, {:.2}s vs {:.2}s, gain {:.2} dB, balance {:.3}, wave corr {:.3}, wave nrmse {:.3} @ {:+} frames",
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
            Err(err) => {
                failures.push(format!("seed {seed:#018x} ({path:?}): {err}"));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {cases} generated MOD files differ from libopenmpt {version} (recorded {}):\n{}",
        failures.len(),
        xtask::LIBOPENMPT_VERSION,
        failures.join("\n")
    );
    eprintln!("MOD fuzz: {compared} generated modules matched libopenmpt {version}");
}

fn env_number<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// Small deterministic PRNG so every seed maps to one exact MOD file.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 ^ (self.0 >> 29)
    }

    fn byte(&mut self) -> u8 {
        (self.next() >> 24) as u8
    }

    fn range(&mut self, max: usize) -> usize {
        (self.next() % max as u64) as usize
    }
}

/// Build one valid 4-channel, 31-sample `M.K.` MOD with one or two samples,
/// one or two 64-row patterns, and sparse random notes and effects.
fn generate_mod(seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let pattern_count = 1 + rng.range(2);
    let sample_count = if rng.range(4) == 0 { 1 } else { 2 };
    let mut module = vec![0u8; 1084];

    let title = b"openmodplug fuzz MOD";
    module[..title.len()].copy_from_slice(title);
    module[950] = pattern_count as u8;
    module[951] = 0x7f;
    for i in 0..pattern_count {
        module[952 + i] = i as u8;
    }
    module[1080..1084].copy_from_slice(b"M.K.");

    let mut samples = Vec::with_capacity(sample_count);
    for index in 0..sample_count {
        let bytes = (1 + rng.range(192)) * 2;
        let looped = rng.range(3) != 0;
        let (loop_start, loop_len) = if looped {
            let start = rng.range(bytes / 4) & !1;
            let len = (2 + rng.range((bytes - start) / 2)) * 2;
            (start, len.min(bytes - start))
        } else {
            (0, 0)
        };
        let volume = 16 + rng.range(49) as u8;
        let finetune = rng.range(16) as u8;
        let header = 20 + index * 30;
        let name = format!("sample {}", index + 1);
        module[header..header + name.len()].copy_from_slice(name.as_bytes());
        module[header + 22..header + 24].copy_from_slice(&((bytes / 2) as u16).to_be_bytes());
        module[header + 24] = finetune;
        module[header + 25] = volume;
        module[header + 26..header + 28].copy_from_slice(&((loop_start / 2) as u16).to_be_bytes());
        module[header + 28..header + 30].copy_from_slice(&((loop_len / 2) as u16).to_be_bytes());

        let mut data = Vec::with_capacity(bytes);
        let mode = rng.range(4);
        let mut phase = rng.byte();
        for _ in 0..bytes {
            let value = match mode {
                0 => phase,
                1 => {
                    phase = phase.wrapping_add(13);
                    phase
                }
                2 => {
                    if phase < 128 {
                        96
                    } else {
                        0u8.wrapping_sub(96)
                    }
                }
                _ => rng.byte(),
            };
            data.push(value);
            if mode != 2 {
                phase = phase.wrapping_add(1);
            }
        }
        samples.push(data);
    }

    let mut pattern_data = Vec::with_capacity(pattern_count * 64 * 4 * 4);
    for pattern in 0..pattern_count {
        for row in 0..64 {
            for channel in 0..4 {
                let (period, sample, effect, param) = if pattern == 0 && row == 0 && channel == 0 {
                    // Guarantee that every generated song produces sound.
                    (PERIODS[12 + rng.range(12)], 1u8, 0u8, 0u8)
                } else {
                    random_cell(&mut rng, sample_count)
                };
                pattern_data.push((sample & 0xf0) | ((period >> 8) as u8 & 0x0f));
                pattern_data.push(period as u8);
                pattern_data.push(((sample & 0x0f) << 4) | (effect & 0x0f));
                pattern_data.push(param);
            }
        }
    }
    module.extend_from_slice(&pattern_data);
    for data in samples {
        module.extend_from_slice(&data);
    }
    module
}

fn random_cell(rng: &mut Rng, sample_count: usize) -> (u16, u8, u8, u8) {
    let roll = rng.range(100);
    if roll < 58 {
        return (0, 0, 0, 0);
    }
    let mut period = 0u16;
    let mut sample = 0u8;
    if roll < 84 {
        period = PERIODS[rng.range(PERIODS.len())];
        sample = 1 + rng.range(sample_count) as u8;
    } else if roll < 90 {
        // Instrument swap without a new note.
        sample = 1 + rng.range(sample_count) as u8;
    }
    let (effect, param) = random_effect(rng);
    (period, sample, effect, param)
}

fn random_effect(rng: &mut Rng) -> (u8, u8) {
    let op = match rng.range(16) {
        0 => 0,     // arpeggio
        1 => 1,     // porta up
        2 => 2,     // porta down
        3 => 3,     // tone porta
        4 => 4,     // vibrato
        5 => 5,     // tone porta + volume slide
        6 => 6,     // vibrato + volume slide
        7 => 7,     // tremolo
        8 => 8,     // set pan
        9 => 9,     // sample offset
        10 => 0x0a, // volume slide
        11 => 0x0b, // position jump
        12 => 0x0c, // set volume
        13 => 0x0d, // pattern break
        14 => 0x0e, // extended
        _ => 0x0f,  // speed / tempo
    };
    let param = match op {
        0x01 | 0x02 => rng.range(0x20) as u8,
        0x03 => rng.range(0x40) as u8,
        0x04 | 0x07 => rng.byte(),
        0x05 | 0x06 | 0x0a => rng.byte(),
        0x08 => rng.byte(),
        0x09 => rng.range(16) as u8,
        0x0b => rng.range(2) as u8,
        0x0c => rng.range(65) as u8,
        0x0d => {
            let tens = rng.range(7);
            let ones = rng.range(10);
            (tens * 16 + ones) as u8
        }
        0x0e => {
            let sub = match rng.range(11) {
                0 => 0x1,
                1 => 0x2,
                2 => 0x5,
                3 => 0x6,
                4 => 0x8,
                5 => 0x9,
                6 => 0xa,
                7 => 0xb,
                8 => 0xc,
                9 => 0xd,
                _ => 0xe,
            };
            (sub << 4) | (rng.range(16) as u8)
        }
        _ => {
            if rng.range(2) == 0 {
                1 + rng.range(15) as u8
            } else {
                0x20 + rng.range(0xe0) as u8
            }
        }
    };
    // Keep sample offsets in range for the short generated samples.
    let param = if op == 0x09 { param.min(8) } else { param };
    (op, param)
}
