# openmodplug

A tracker music player engine in pure Rust: `#![forbid(unsafe_code)]`,
`no_std`-compatible library crates, a tick-accurate sequencer and a
windowed-sinc resampler.

```
openmodplug-core      module AST (patterns, samples, effects, orders)
openmodplug-formats   parsers (ProTracker MOD today; XM/IT/S3M rejected)
openmodplug-dsp       interpolation kernels and click-free ramps
openmodplug           mixer, voices, Player (the facade)
xtask                 differential tests against libopenmpt
```

```rust
let module = openmodplug_formats::parse_mod(&std::fs::read("song.mod")?)?;
let mut player = openmodplug::Player::new(module, openmodplug::RenderConfig::default());
let mut buffer = vec![0.0f32; 4096 * 2];
while !player.is_finished() {
    player.render(&mut buffer); // interleaved stereo
}
```

## Parity with libopenmpt

`xtask` renders each module in `testdata/modules` twice — once with this
player, once with libopenmpt through a small C helper (`xtask/reference.c`)
— and compares loudness envelope, duration and stereo balance. Samples are
not compared directly: libopenmpt's pre-amp and resampler differ by design.

```
cargo run -p xtask --release -- --html target/report/index.html
```

CI runs the same comparison on every push to `main` and publishes the table
to GitHub Pages. A module passes with envelope correlation ≥ 0.90, NRMSE
≤ 0.50, duration within 0.15 s, level within 2 dB and stereo balance within
0.25. The level check uses the same channel-count pre-amp as libopenmpt.

Requires `libopenmpt-dev` and `pkg-config`; without them the parity tests are
skipped and the rest of the suite still runs.

## Scope

Implemented: MOD parsing (15/31-sample, `M.K.`, `6CHN`/`8CHN`/`xxCH`, `TDZx`,
`FLTx`/`EXOx`, `FA0x`, `CD6x`/`CD8x`), signed 8-bit samples, Amiga LRRL
panning (25% / 75%), ProTracker one-shot loops, tick-accurate sequencing
(speed/tempo, pattern delay and loop, note delay/cut/retrigger, order
jump/break), instrument changes without a note, song-loop detection (a
repeat visit to the start row is not a loop), and the classic effects. The
parser rejects short files, unknown `TDZx` channel counts, empty order lists,
missing patterns and truncated sample data.

All non-silent modules in `testdata/modules` pass the parity check. The four
`flt_am_*` modules are skipped because libopenmpt renders them as silence.

Not implemented: XM/IT/S3M parsing, envelopes, NNA/duplicate checks,
Startrekker AM filter synthesis, filters, tremolo, panbrello, global
volume/tempo slides, IT MIDI macros.
