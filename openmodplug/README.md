# openmodplug

A tracker music player engine in pure Rust. It plays ProTracker MOD,
Scream Tracker 3 S3M, FastTracker 2 XM, Impulse Tracker IT and OpenMPT MPTM
modules with a tick-accurate sequencer and a windowed-sinc resampler, and is
tested sample by sample against libopenmpt.

- `#![forbid(unsafe_code)]`
- `no_std` (needs `alloc`)
- Renders interleaved stereo `f32` at any sample rate

```rust,no_run
use openmodplug::{Player, RenderConfig};

let data = std::fs::read("song.it")?;
let module = openmodplug_formats::parse_module(&data)?;
let mut player = Player::new(module, RenderConfig::default());
let mut buffer = vec![0.0f32; 4096 * 2];
while !player.is_finished() {
    player.render(&mut buffer); // interleaved stereo, 48 kHz by default
    // send `buffer` to an audio device or encoder
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

Modules are loaded with [`openmodplug-formats`](https://crates.io/crates/openmodplug-formats).

## Examples

```text
cargo run --release -p openmodplug --example render_wav -- song.xm song.wav
cargo run --release -p openmodplug --example pipe -- song.xm | aplay -f FLOAT_LE -c 2 -r 48000
cargo run -p openmodplug --example info -- song.xm
```

The repository also has a live player using cpal in `examples/cpal-player`.

## Crates

| Crate | Contents |
| --- | --- |
| `openmodplug-core` | Module AST: patterns, samples, instruments, orders |
| `openmodplug-formats` | MOD, S3M, XM, IT and MPTM parsers |
| `openmodplug-dsp` | Interpolation kernels and click-free ramps |
| `openmodplug` | Mixer, voices and the `Player` |

See the [repository](https://github.com/kassoulet/openmodplug) for the
libopenmpt parity report and what is not implemented yet.

openmodplug is not affiliated with ModPlug, OpenMPT or libmodplug.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
