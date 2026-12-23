# mpt

A tracker module decoder in pure Rust. It parses ProTracker MOD,
Scream Tracker 3 S3M, FastTracker 2 XM, Impulse Tracker IT and OpenMPT MPTM
modules and renders them to PCM audio with a tick-accurate sequencer and a windowed-sinc resampler, and is
tested sample by sample against libopenmpt.

- `#![forbid(unsafe_code)]`
- `no_std` (needs `alloc`)
- Renders interleaved stereo `f32` at any sample rate

```rust,no_run
use mpt::{Player, RenderConfig};

let data = std::fs::read("song.it")?;
let module = mpt::parse_module(&data)?;
let mut player = Player::new(module, RenderConfig::default());
let mut buffer = vec![0.0f32; 4096 * 2];
while !player.is_finished() {
    player.render(&mut buffer); // interleaved stereo, 48 kHz by default
    // send `buffer` to an audio device or encoder
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

The parsers in `mpt::formats` are meant for untrusted input: they return an
error instead of panicking on malformed data, and a header cannot make them
allocate much more memory than the file could fill. `mpt::module` holds the
parsed data (patterns, samples, instruments, orders), which you can also
inspect or build by hand.

## Examples

```text
cargo run --release -p mpt --example render_wav -- song.xm song.wav
cargo run --release -p mpt --example pipe -- song.xm | aplay -f FLOAT_LE -c 2 -r 48000
cargo run -p mpt --example info -- song.xm
```

The repository also has `mpt-play`, a command-line player using cpal, in
`examples/mpt-play`.

See the [repository](https://github.com/kassoulet/openmodplug) for the
libopenmpt parity report and what is not implemented yet.

mpt is not affiliated with ModPlug, OpenMPT or libmodplug.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
