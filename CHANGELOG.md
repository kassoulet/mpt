# Changelog

All notable changes to the openmodplug crates are recorded here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the
crates follow [Semantic Versioning](https://semver.org/); while at 0.x, a
minor version bump may break the API.

## [Unreleased]

### Added

- First release of `openmodplug-core`, `openmodplug-dsp`,
  `openmodplug-formats` and `openmodplug`: MOD, S3M, XM, IT and MPTM
  parsing and playback, tested against libopenmpt 0.6.9. Licensed under
  MIT OR Apache-2.0.
- `render_wav`, `pipe` and `info` examples, and a live player using cpal in
  `examples/cpal-player`.
- `FormatError` implements `Display` and `core::error::Error`.

### Fixed

- Malformed XM, S3M and IT files can no longer make the parsers allocate
  gigabytes: sample lengths and total pattern size are bounded by the input.
- Envelope loop and sustain points beyond the last node no longer panic the
  player.
