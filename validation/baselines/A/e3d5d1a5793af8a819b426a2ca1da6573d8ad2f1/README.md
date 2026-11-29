# Candidate E2E baseline — Machine A, current HEAD

Not an approved baseline. Headless E2E only (14 cases); the full watchdog gate
and unit suites are recorded in `validation/reports/regression-2026-11-29.md`.

- Commit: see the directory name.
- Binary: `/var/tmp/loom-cm-target/debug/loom-niri` built with
  `NIRI_BUILD_COMMIT` pinned to this commit, debug profile.
- Result: **14 passed, 0 failed, 0 skipped** (`results.json`, `junit.xml`).
- Includes the HDR gamma-ramp fix (`src/backend/tty.rs`), which the headless
  suite does not exercise; its live check is separate.

Promote only after review; do not overwrite `A/ad753b89...`.
