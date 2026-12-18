# Reference modules

Test material only, not part of the crates. Nothing here is loaded by the
library at build time.

- `modules/` — modules downloaded from the public test suites of
  [libxmp](https://github.com/libxmp/libxmp/tree/master/test-dev/data) and
  [OpenMPT](https://github.com/openmpt/openmpt/tree/master/test). They are
  part of the parity corpus for `xtask` and the `renders_match_libopenmpt`
  test, together with the reference songs in `tests/fixtures/reference`. The
  failing OpenMPT modules in `tests/fixtures/openmpt-failing` appear only in
  the HTML parity report.
  Four local IT fixtures (`it_old_modplug_playback.it`,
  `it_nna_background_voice.it`, `it_nna_note_fade_background.it` and
  `it_dna_background_voice.it`) cover old ModPlug playback and NNA/DNA
  background voices. Parity results are recorded against libopenmpt 0.6.9
  (Debian package `0.6.9-1`); see the main README for the pinned CI setup.
- `rejected/` — files that only look like MODs (Ice Tracker music with a
  `.mod` extension). libopenmpt rejects them too; the parser must not accept
  them, and `packed_ice_modules_are_rejected` checks that.

Downloaded modules keep their original filename and upstream licence so
they can be traced back to their test suite. The local IT fixtures were
generated for this repository. All files here are test fixtures, not
redistributed as part of the library.
