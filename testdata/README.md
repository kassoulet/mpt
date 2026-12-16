# Reference modules

Test material only, not part of the crates. Nothing here is loaded by the
library at build time.

- `modules/` — modules downloaded from the public test suites of
  [libxmp](https://github.com/libxmp/libxmp/tree/master/test-dev/data) and
  [OpenMPT](https://github.com/openmpt/openmpt/tree/master/test). The `.mod`
  files are the parity corpus for `xtask` and the `renders_match_libopenmpt`
  test; the `.it`, `.xm` and `.s3m` files are kept for the formats that are
  not parsed yet.
- `rejected/` — files that only look like MODs (Ice Tracker music with a
  `.mod` extension). libopenmpt rejects them too; the parser must not accept
  them, and `packed_ice_modules_are_rejected` checks that.

Each module keeps its original filename so it can be traced back to the
upstream test suite. Licences are those of the respective upstream projects;
they are test fixtures, not redistributed as part of the library.
