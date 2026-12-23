# mpt

A tracker module decoder in pure Rust: a `#![forbid(unsafe_code)]`,
`no_std`-compatible library that turns MOD, S3M, XM, IT and MPTM files into
PCM audio with a tick-accurate sequencer and a windowed-sinc resampler, and
`mpt-play`, a command-line player built on it.

```
mpt                  the decoder library: module AST (mpt::module),
                     MOD/S3M/XM/IT/MPTM parsers (mpt::formats) and the Player
examples/mpt-play    command-line player (live playback, WAV export, info)
xtask                differential tests against libopenmpt
```

```rust
let module = mpt::parse_module(&std::fs::read("song.it")?)?;
let mut player = mpt::Player::new(module, mpt::RenderConfig::default());
let mut buffer = vec![0.0f32; 4096 * 2];
while !player.is_finished() {
    player.render(&mut buffer); // interleaved stereo
}
```

## Parity with libopenmpt

`xtask` renders each module in `testdata/modules`,
`tests/fixtures/reference` and `tests/fixtures/openmpt-failing` twice — once
with this player, once with libopenmpt through a small C helper
(`xtask/reference.c`)
— and compares loudness envelope, duration, stereo balance and the
sample-level waveform. The waveform check matches the gain first, searches
for the best time offset within ±48 frames (±1 ms), and then measures stereo
correlation and NRMSE against the time-shifted reference. When a comparison
fails, `xtask` renders the module with libopenmpt again. If the two
reference renders differ and our result is no worse than their difference,
`xtask` skips the module only when statistical checks pass. These compare
loudness variability, stereo balance and zero-crossing modulation of our
render with both references, so a missing random waveform or pan swing
fails instead of being hidden by the skip. A result outside these checks
still fails.

```
cargo run -p xtask --release -- --html target/report/index.html
```

`xtask` renders modules in parallel and caches each unchanged result under
`target/parity-cache`, keyed by the module, render settings, libopenmpt
version and workspace source files. With `--html`, a cached report is reused
only when its audio files are present and match the cache key.

Each failed song in the HTML report lists the checks it missed. The page also
has a ranked top-failures list and a filter for song names or failed checks.

The HTML report writes both renders of each module as Ogg Opus files in an
`audio/` folder beside the page for playback and download. Trailing silence is
trimmed from each render before Opus encoding, so the full report stays below
the GitHub Pages 1 GB site limit. After writing the page, `xtask` checks that
the report folder is within the limit and that every linked or cached Opus file
is present and valid. Run the same check without rendering with:

```
cargo run -p xtask --release -- --check-report target/report/index.html
```

CI runs this check after building the full report and before uploading it to
GitHub Pages.

Parity results are recorded against **libopenmpt 0.6.9**. CI pins the exact
Debian 12 "bookworm" packages `libopenmpt-dev=0.6.9-1` and
`libopenmpt0=0.6.9-1` in a `debian:bookworm` container for both the tests and
the published report. `xtask` reads the version reported by the linked
library, prints it in the console output, and shows both the linked and
recorded versions in the HTML report. A local install with another version
prints a warning and reports its actual version, so results are not compared
silently across libopenmpt releases.

CI runs the same comparison on every push and pull request, and publishes
the report to GitHub Pages from `main`. A module passes with envelope
correlation ≥ 0.90, envelope NRMSE ≤ 0.50, waveform correlation ≥ 0.95,
waveform NRMSE ≤ 0.35, duration
within 0.15 s, level within 2 dB and stereo balance within 0.25. The level
check uses the same channel-count pre-amp as libopenmpt.

Requires `libopenmpt-dev` version 0.6.9 (Debian package `0.6.9-1`) and
`pkg-config`; without them the parity tests are skipped and the rest of the
suite still runs.

The deterministic MOD fuzz test (`xtask/tests/fuzz_mod.rs`) checks 24 generated
files by default. Use `MPT_FUZZ_CASES` and `MPT_FUZZ_SEED` for
longer runs or to reproduce a failing seed.

## Command-line player

`examples/mpt-play` plays a module on the default audio device with
[cpal](https://crates.io/crates/cpal), writes it to a WAV file, or lists its
contents. It is a separate crate because cpal needs the ALSA headers
(`libasound2-dev`) on Linux:

```
cd examples/mpt-play
cargo run --release -- ../../testdata/modules/TDZ3.MOD
cargo run --release -- --wav out.wav ../../testdata/modules/TDZ3.MOD
cargo run --release -- --info ../../testdata/modules/TDZ3.MOD
cargo run --release -- --help
```

## Library examples

The library itself has three small examples with no extra dependencies:

```
cargo run --release -p mpt --example render_wav -- song.xm song.wav
cargo run --release -p mpt --example pipe -- song.xm | aplay -f FLOAT_LE -c 2 -r 48000
cargo run -p mpt --example info -- song.xm
```

`render_wav` writes a 16-bit WAV file, `pipe` streams raw `f32` PCM to any
player that reads stdin (`aplay`, `pw-play`, `ffplay`), and `info` lists a
module's contents.

## Development

Install the Git hooks with [prek](https://prek.j178.dev) once after cloning:

```
prek install
```

They run file hygiene checks, `cargo fmt` and `cargo clippy` with warnings
denied, and reject commit messages with a `Co-authored-by:` trailer
(`prek.toml`). CI runs the same hooks with `prek run --all-files`, and also
checks the documentation, a `no_std` build, the minimum Rust version
(`rust-version` in `Cargo.toml`), `cargo package` for each crate, and the
cpal example. `xtask/tests/robustness.rs` parses and plays corrupted copies
of every test module and fails on a panic or an unbounded allocation.

See [CONTRIBUTING.md](CONTRIBUTING.md) for more, and
[SECURITY.md](SECURITY.md) to report a vulnerability.

## Scope

Implemented: MOD, S3M, XM, IT and MPTM parsing. MOD supports 15/31-sample
files, `M.K.`, `6CHN`/`8CHN`/`xxCH`, `TDZx`, `FLTx`/`EXOx`, `FA0x` and
`CD6x`/`CD8x`. Samples may be 8-bit or 16-bit, mono or stereo, with forward,
ping-pong and IT sustain loops, IT sample auto-vibrato, and IT215 sample
compression. MPTM adds Hertz period mode, `.FSM` period flags and XTPM
instrument filter modes. The player provides tick-accurate sequencing
(speed/tempo, pattern delay and loop, note delay/cut/retrigger, order
jump/break), Amiga LRRL panning, ProTracker one-shot loops,
volume/panning/pitch/filter envelopes, NNA and duplicate checks with
background voices, resonant filters, tremolo, IT vibrato/tremolo waveforms
(including random), IT panbrello, IT instrument pan swing and random sample
auto-vibrato, IT global volume and global volume slides, IT MIDI filter
macros, S3M AdLib instruments through an OPL3 emulator ported from
libopenmpt, song-loop detection (a repeat visit to the start row is not a
loop), format quirks for ProTracker, ST3, FT2 and old ModPlug files, and
instrument/sample mute control (`Player::set_instrument_mute_status`).
Resampling supports nearest, linear, cubic and 8-tap windowed-sinc modes
with click-free ramps.

The parsers reject short files, unknown `TDZx` channel counts, empty order
lists, missing patterns and truncated sample data.

The parity report includes `testdata/modules`, the 148 reference songs in
`tests/fixtures/reference`, and the 117 failing OpenMPT test modules in
`tests/fixtures/openmpt-failing`. The report-only modules are not part of the
passing parity test corpus, so each failure can be played and compared directly
against libopenmpt without breaking the parity test. On the test modules in
`testdata/modules`, 177 of 177 compared modules pass the libopenmpt 0.6.9 parity
check. Fifteen modules are skipped: twelve because libopenmpt renders them as
silence (including the four `flt_am_*` modules), one because
`ice21_ambiguous.xm` has no valid XM signature, and two because their
libopenmpt renders are nondeterministic (`storlek_19.it` and
`storlek_20.it`).

Not implemented: glissando, S3M/IT finetune, full IT MIDI output (only filter
macros are applied), Startrekker AM external synthesis, and MPTM OPL FM
instruments.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Parts are derived from OpenMPT / libopenmpt under the BSD-3-Clause
licence; see [NOTICE](NOTICE). mpt is not affiliated with ModPlug,
OpenMPT or libmodplug.

The test modules are not part of the crate and keep their own licences;
see `testdata/README.md` and the `MANIFEST.md` files.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.
