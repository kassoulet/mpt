# Changelog

All notable changes to the `mpt` crate are recorded here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the
crate follows [Semantic Versioning](https://semver.org/); while at 0.x, a
minor version bump may break the API.

## [Unreleased]

## [0.2.0] - 2026-12-23

### Changed

- Breaking: `Player::set_instrument_mute_status` and
  `Player::get_instrument_mute_status` are renamed to
  `Player::set_instrument_muted` and `Player::is_instrument_muted`,
  following Rust naming conventions.
- Breaking: `Instrument::autovibrato` is renamed to `auto_vibrato`, like
  `Sample::auto_vibrato`.
- Breaking: `Module`, `Instrument`, `Sample`, `PlaybackQuirks`,
  `ModuleFormat` and `Position` are `#[non_exhaustive]`, so new fields,
  quirk flags and formats can be added without a breaking release. Build
  them from `Default::default()` and set the fields instead of using struct
  literals, and add a wildcard arm when matching on `ModuleFormat`.

## [0.1.1] - 2026-12-23

### Added

- Instrument and sample mute control: `Player::set_instrument_mute_status`
  and `Player::get_instrument_mute_status`. Like libopenmpt, the 0-based
  index selects instruments in instrument mode and samples otherwise, and
  the mute applies to the next note trigger or retrigger.

## [0.1.0] - 2026-12-23

### Added

- First release of `mpt`: MOD, S3M, XM, IT and MPTM parsing (`mpt::formats`,
  into the `mpt::module` AST) and playback (`mpt::Player`), tested against
  libopenmpt 0.6.9. Licensed under MIT OR Apache-2.0.
- `mpt-play`, a command-line player in `examples/mpt-play`: live playback
  with cpal, `--wav` export, `--info` and `--interp`.
- `render_wav`, `pipe` and `info` library examples.
- `FormatError` implements `Display` and `core::error::Error`.

### Fixed

- Malformed XM, S3M and IT files can no longer make the parsers allocate
  gigabytes: sample lengths and total pattern size are bounded by the input.
- Envelope loop and sustain points beyond the last node no longer panic the
  player.

[Unreleased]: https://github.com/kassoulet/mpt/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/kassoulet/mpt/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/kassoulet/mpt/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kassoulet/mpt/releases/tag/v0.1.0
