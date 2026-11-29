# Risk register — operations that require explicit authorization

This register lists every operation in the campaign that can affect a live
session, hardware state or persistent data. Nothing here may be executed
silently: the harness refuses DRM/KMS and system binaries by default, and the
operator scripts ask for their own flags. For each item: why it is needed, what
can go wrong, what it can interrupt, rollback, and the safer alternative.

| # | Operation | Why | Risk | Interrupts | Rollback | Safer alternative |
|---|---|---|---|---|---|---|
| R1 | Restart/replace the live Loom session or send mutating IPC | Load a rebuilt binary, re-test HDR content path | Client apps lose state; unsaved work | **Yes**, whole session | Restart the previous package binary (`loom-niri.service`); configs unchanged | Test against a headless/private instance first (used for the color-management fix) |
| R2 | Switch VT and take DRM/KMS master for a Phase 4 run | Real connector, scanout and plane evidence | Screen blank/frozen; session input lost | Yes, until switching back | `Ctrl+Alt+F<previous VT>`; kill only the spawned PID | Read-only `kms_state.py` against the running session (no master) |
| R3 | Change HDR/VRR/BPC/mode/output state | A1/A3/A5 evidence | Panel blacks out, mode loss, transient flicker | Yes | Runtime `hdr auto` / `vrr off` / `max-bpc 16`; config unchanged | Headless output description tests (already green); no physical claim |
| R4 | Suspend/resume | A1 recovery, DPMS cleanup | Machine sleeps; SSH drops | Yes, whole machine | Wake; check `loom-niri.service` and output JSON | `loginctl lock-session` / DPMS off without suspend |
| R5 | Physical cable hotplug | A1 output lifecycle | Display/session instability | Yes | Reconnect; session may need restart | Automated `remove_output`/`suspended` unit tests (green); no plane claim |
| R6 | Write outside a test temp dir | Persist source/config changes | Overwrites user data | No, but data loss | Restore from the timestamped backup if one exists | Keep all test output under `mktemp -d`; commit source changes on the isolated branch |
| R7 | Install/update packages or tools | Missing probe dependency | System-wide changes, AUR rebuilds | Possibly session | Package manager rollback; not always clean | Use existing tools; ask the user to install; prefer portable scripts |
| R8 | Modify Machine B's `paru` Loom package | None — forbidden | Replaces the live installation | Yes | Repackage the exact prior version | Build from source into `/tmp` and run with an explicit path (done) |
| R9 | Modify `~/.config/niri` or the live Loom config | None — forbidden for tests | Breaks the user's desktop | Yes | Restore backup | Author a minimal fixture config in a temp dir (done) |
| R10 | Second-GPU scanout on Machine A | Untestable now (no connector) | N/A | N/A | N/A | Frozen; do not work around; revisit when a display is attached |
| R11 | Driver/kernel/MUX/firmware changes | Out of scope | System unbootable risks | Yes | Out of scope | None by the agent; user-only |
| R12 | Copying source/artifacts to Machine B | Isolated build/tests | Fills disk if unbounded | No | Delete only the created `/tmp` tree, after path check | Keep one small temp tree; no home-directory writes |

## Enforcement in the harness

- DRM/KMS cases are skipped unless `--allow-drm` is passed, and that flag is
  only for a prepared Phase 4 run.
- System-installed binaries are refused unless `--allow-system`; every accepted
  binary is checked by path, `argv[0]`, SHA-256, `--version` commit and profile.
- Production sockets (`NIRI_SOCKET`, `LOOM_NIRI_SOCKET`, `WAYLAND_DISPLAY`,
  `DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`) are stripped from case environments,
  and the guards reject production config paths.
- Cleanup only removes a directory carrying the harness owner marker; there are
  no wildcard deletions.
- Legacy operator scripts (`scripts/pending-checks/*.sh`,
  `validation/probes/phase4_hdr.sh`) require `LOOM_ALLOW_DRM=1` and an explicit
  free VT; they are dry-run by default.

## Current approval state

Approved up to and including Phase 3 headless E2E and isolated Machine B
headless runs. R2/R3 remain pending for Phase 4; R1 was exercised only as
read-only IPC plus a headless instance; R4/R5 are untouched. See
[`reports/unverified-2026-11-28.md`](reports/unverified-2026-11-28.md).
