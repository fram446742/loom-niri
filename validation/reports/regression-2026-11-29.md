# Regression pass — 2026-11-29, Machine A

Scope: broader regression after the color-management advertisement change
(`31c10ac8`, release-visible behavior in `Niri::new`/`reload_config`).
Repository HEAD `dd2b57f8` (report-only commits after the code change).
Build/test directory: `/var/tmp/loom-cm-target` (outside the checkout).

Environment fingerprint: `/tmp/fp-a.json` (machine A, kernel/driver/GPU/DRM).

## Results

| Suite | Result |
|---|---|
| `cargo test --workspace` | **980 passed, 0 failed, 0 ignored** (35 test binaries/suites) |
| `cargo test -p niri --no-default-features` | **488 passed, 0 failed, 0 ignored** |
| `cargo clippy -p niri --lib --all-features` | exit 0; 19 pre-existing style warnings, none at the changed lines |
| `cargo fmt --check` | clean |

Raw logs: `/tmp/loom-ws.log`, `/tmp/loom-nodef.log`, `/tmp/loom-clippy.log`.
The workspace total grew from the documented 942 because Phases 2–3 added
tests; this pass is the current known-good baseline candidate at `dd2b57f8`
(not promoted over the reviewed `ad753b89` baseline, which is suite-level).

## Headless E2E regression at the changed commit

`run-suite --case-dir validation/cases/headless` against the verified
`/var/tmp/loom-cm-target/debug/loom-niri` (commit `718a5cd2`, debug) with the
Phase 3 tool binaries on `PATH`:

**14 passed, 0 failed, 0 skipped**; JUnit `tests=14 failures=0 errors=0`.
Artifacts: `/tmp/loom-e2e-20261129.sj2CKd/` (`results.json`, `junit.xml`,
`summary.txt`, per-case artifacts).

Tool binaries were the Phase 3 build (`0f5a9909`) while the compositor is
`718a5cd2`; the compositor is the changed component, so this is a valid
regression signal for the change, but the tool/compositor version skew is
recorded here.

## Tool gate after the four Loom-name fixes

`./scripts/test-all.sh --quick` with a clean environment and
`CARGO_TARGET_DIR=/var/tmp/loom-testall-target`:

**PASS=32 FAIL=0 SKIP=0** (suite matrix, every tool workspace, packaging,
completions, Noctalia plugins, nsticky). Logs:
`/tmp/loom-test-run-20261129-clean/`.

The full gate (no `--quick`) also ran: **PASS=54 FAIL=0 SKIP=0**, including
`root-clippy`, every feature matrix check and per-tool clippy. Logs:
`/tmp/loom-test-run-20261129-full/`.

The built `loom-settingsctl` with the real `HOME` also reports
`~/.config/loom-niri/config.kdl` as the target of a `--dry-run set`, confirming
the fix outside the isolated-HOME matrix.

The first run of this gate failed six checks; all were environment problems:

- `root-tests`, `minimal-tests`, `niri-ipc-clap`, `visual-tests-build`: the
  checkout's `target/` directory gives `Stale file handle` on this filesystem;
  a `CARGO_TARGET_DIR` outside the checkout fixes it.
- `loom-companion-tests`: the shell still exported the live
  `NIRI_SOCKET`/`WAYLAND_DISPLAY`, so `dpms` really reached a compositor and
  returned `Ok`. Cleared environment → passes.
- `loom-session-tests` (`optional_profile_failures_mark_partial_but_do_not_abort`):
  the `Auto` monitor path falls back to a host-installed `loom-monitor`; the
  installed AUR binary returns a different status. The test now points
  `PATH` at an empty directory so it deterministically exercises the
  "not installed → missing" branch (test isolation fix, assertions unchanged).

## Failure encountered and classified

First workspace run failed one test:
`identity::tests::argv0_selects_the_identity` observed `LOOM_IDENTITY=loom-niri`
because the manual Phase 4/E2E probes had exported `LOOM_IDENTITY`,
`NIRI_BACKEND=headless` and a private `NIRI_SOCKET`/`XDG_RUNTIME_DIR` into the
persistent shell.

- Classification: **ENVIRONMENT PROBLEM**, not a regression.
- Fix: unset those variables and rerun; all tests pass.
- Note: the validation harness already scrubs `NIRI_SOCKET`,
  `LOOM_NIRI_SOCKET`, `WAYLAND_DISPLAY`, `DISPLAY` and
  `DBUS_SESSION_BUS_ADDRESS` from case child environments; this leak came from
  manual shell probes, not the harness.
