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
