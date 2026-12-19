# openmodplug-formats

Parsers for tracker modules: ProTracker MOD (and its many variants), Scream
Tracker 3 S3M, FastTracker 2 XM, Impulse Tracker IT and OpenMPT MPTM. Each
parser turns a byte slice into an
[`openmodplug-core`](https://crates.io/crates/openmodplug-core) `Module`.

```rust,no_run
let data = std::fs::read("song.s3m")?;
let module = openmodplug_formats::parse_module(&data)?;
println!("{} ({:?}, {} patterns)", module.title, module.format, module.patterns.len());
# Ok::<(), Box<dyn std::error::Error>>(())
```

The parsers are meant for untrusted input. They return an error instead of
panicking on malformed data, which CI checks against corrupted copies of the
test corpus, and a header cannot make them allocate much more memory than
the file could fill. `#![forbid(unsafe_code)]` and `no_std` (needs
`alloc`).

Use [`openmodplug`](https://crates.io/crates/openmodplug) to play the result.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
