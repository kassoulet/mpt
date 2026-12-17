# openmodplug

A tracker music player engine in pure Rust: `#![forbid(unsafe_code)]`,
`no_std`-compatible library crates, a tick-accurate sequencer and a
windowed-sinc resampler.

```
openmodplug-core      module AST (patterns, samples, effects, orders)
openmodplug-formats   parsers for ProTracker MOD, S3M, XM and Impulse Tracker IT
openmodplug-dsp       interpolation kernels and click-free ramps
openmodplug           mixer, voices, Player (the facade)
xtask                 differential tests against libopenmpt
```

```rust
let module = openmodplug_formats::parse_module(&std::fs::read("song.it")?)?;
let mut player = openmodplug::Player::new(module, openmodplug::RenderConfig::default());
let mut buffer = vec![0.0f32; 4096 * 2];
while !player.is_finished() {
    player.render(&mut buffer); // interleaved stereo
}
```

## Parity with libopenmpt

`xtask` renders each module in `testdata/modules` twice — once with this
player, once with libopenmpt through a small C helper (`xtask/reference.c`)
— and compares loudness envelope, duration, stereo balance and the
sample-level waveform. The waveform check matches the gain first, searches
for the best time offset within ±48 frames (±1 ms), and then measures stereo
correlation and NRMSE against the time-shifted reference.

```
cargo run -p xtask --release -- --html target/report/index.html
```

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
files by default. Use `OPENMODPLUG_FUZZ_CASES` and `OPENMODPLUG_FUZZ_SEED` for
longer runs or to reproduce a failing seed.

## Development

Enable the repository's Git hooks once after cloning:

```
git config core.hooksPath .githooks
```

The `pre-commit` hook runs `cargo fmt --all --check` and
`cargo clippy --workspace --all-targets -- -D warnings`. The `commit-msg`
hook rejects commit messages with a `Co-authored-by:` trailer.

## Scope

Implemented: MOD, S3M, XM and IT parsing. MOD supports 15/31-sample files,
`M.K.`, `6CHN`/`8CHN`/`xxCH`, `TDZx`, `FLTx`/`EXOx`, `FA0x` and `CD6x`/`CD8x`.
Samples may be 8-bit or 16-bit, mono or stereo, with forward, ping-pong and
IT sustain loops. The player provides tick-accurate sequencing (speed/tempo,
pattern delay and loop, note delay/cut/retrigger, order jump/break), Amiga
LRRL panning, ProTracker one-shot loops, volume/panning/pitch/filter
envelopes, NNA and duplicate checks with background voices, resonant filters,
tremolo, IT global volume and global volume slides, IT MIDI filter macros,
song-loop detection
(a repeat visit to the start row is not a loop), and format quirks for
ProTracker, ST3, FT2 and old ModPlug files. Resampling supports nearest,
linear, cubic and 8-tap windowed-sinc modes with click-free ramps.

The parsers reject short files, unknown `TDZx` channel counts, empty order
lists, missing patterns and truncated sample data.

On the current corpus, 168 of 172 compared modules pass the libopenmpt 0.6.9
parity check. Twelve modules are skipped because libopenmpt renders them as
silence (including the four `flt_am_*` modules), and `ice21_ambiguous.xm` is
skipped because it has no valid XM signature. Known failures are
`pattern_loop_mpt_breakjump.xm`, `s3m_sample_porta.s3m`, `storlek_19.it` and
`storlek_20.it`. The two `storlek` modules use random pan/tremolo effects in
libopenmpt, so exact waveform comparison is not deterministic.

Not implemented: panbrello, glissando, S3M/IT finetune, full IT MIDI output
(only filter macros are applied), Startrekker AM external synthesis, and
MPTM-specific features.
