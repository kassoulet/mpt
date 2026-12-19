# openmodplug-core

The module AST shared by the openmodplug crates: an owned, inspectable model
of a tracker module with its orders, patterns, instruments, envelopes and
samples. Effects are stored as raw `(op, param)` pairs with documented
canonical opcodes; nothing in this crate interprets playback.

Use [`openmodplug-formats`](https://crates.io/crates/openmodplug-formats) to
parse files into a `Module` and
[`openmodplug`](https://crates.io/crates/openmodplug) to play it. A module
built in code plays the same way.

`#![forbid(unsafe_code)]` and `no_std` (needs `alloc`).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
