# openmodplug-dsp

Resampling and ramping primitives used by the
[`openmodplug`](https://crates.io/crates/openmodplug) mixer: nearest,
linear, 4-tap cubic and 8-tap Kaiser-windowed sinc interpolation over any
`SampleSource`, plus linear ramps for click-free volume changes.

The interpolators are pure functions of a sample position and own no voice
state, so the caller decides how loops and sample ends behave.

`#![forbid(unsafe_code)]` and `no_std` (needs `alloc`).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
