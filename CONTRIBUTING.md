# Contributing

Thanks for helping. Bug reports with a module file that plays wrong are as
welcome as code.

## Reporting a playback bug

Open an issue with the module (or a link to it), what you hear, and what
libopenmpt or OpenMPT plays instead. A render from

```
cargo run --release -p xtask -- path/to/module.it
```

shows where the two players differ. If the module cannot be shared, a
cut-down module that still shows the problem is ideal.

## Setting up

The library crates build on stable Rust (see `rust-version` in
`Cargo.toml`). The parity tests also need libopenmpt 0.6.9 and
`pkg-config`; without them those tests are skipped and the rest still run.

Install the Git hooks with [prek](https://prek.j178.dev):

```
prek install
```

They run file hygiene checks, `cargo fmt` and `cargo clippy` with warnings
denied on commit, and reject `Co-authored-by` trailers in commit messages.
Run everything CI's lint job runs with `prek run --all-files`.

## Before opening a pull request

```
cargo test --workspace
cargo run --release -p xtask
```

- Keep the parity corpus passing. If a change improves one module and
  breaks another, say so in the pull request.
- The library crates are `no_std` and `#![forbid(unsafe_code)]`; keep them
  that way.
- Public items need doc comments (`missing_docs` is on).
- Parsers handle untrusted input: return a `FormatError` instead of
  panicking, and never allocate from a header value without bounding it by
  the input size. `xtask/tests/robustness.rs` checks both.
- Add a line to `CHANGELOG.md` under "Unreleased" for user-visible changes.

## Test files

Record the source of every test module in the matching `MANIFEST.md` or
`testdata/README.md`, with its download URL and SHA-256 checksum.

## License

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed under the MIT and Apache-2.0 licences, without
any additional terms or conditions.
