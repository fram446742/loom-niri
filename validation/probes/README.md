# Probes

Executable probes used by validation cases. They are not mocks: each starts the
verified compositor or invokes the real tool binary and asserts public,
observable state.

| Probe | Used by | What it drives |
|---|---|---|
| `headless_session.py` | `cases/headless` | Real Loom headless compositor, real `foot` clients, public IPC, agent seat, screenshots, companion, monitor, session and TUI |
| `harness/fingerprint.py` | fingerprint command/case (not a probe under this directory) | OS, kernel, GPU, DRM/EDID, Rust, Git and binary hashes |
| `drm_gamma_dump.sh` | manual HDR check | Connected connector Colorspace/max bpc/HDR metadata and every CRTC GAMMA_LUT; read-only, no root |
| `idle_notify_probe.sh` | manual idle diagnosis | ext-idle-notify-v1 `idled`/`resumed` transitions against the current Wayland session |

Run a probe directly for diagnosis:

```sh
# The case runner supplies the verified binary and private TMPDIR; for manual
# runs use a clean temp root so the compositor IPC socket stays under SUN_LEN.
work=$(mktemp -d /tmp/loom-probe-XXXXXX)
python3 validation/probes/headless_session.py layout \
  --binary target/debug/loom-niri --work "$work"
```

The probe checks `LOOM_TEST_BINARY_SHA256` and `LOOM_TEST_BINARY_COMMIT` when
the case runner sets them. It refuses to start a second compositor on a
production socket: `Session` constructs a fresh environment and removes
`NIRI_SOCKET`, `LOOM_NIRI_SOCKET`, `WAYLAND_DISPLAY`, `DISPLAY` and the session
bus address before starting.

Manual live-session probes (read-only, no session changes):

```sh
validation/probes/drm_gamma_dump.sh /dev/dri/card1
XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1   validation/probes/idle_notify_probe.sh 15000 40
```

The idle probe prints `IDLED` when the idle timeout expires and `RESUMED` when
the compositor sees activity. Type/move the pointer while it runs: a `RESUMED`
line (or no `IDLED`) means activity reset the timer.

Companion/tool probes locate `loom-companion`, `loom-companion-daemon`, `loom-monitor`,
`loom-session` and `loom-tui` on `PATH`; pass their build directories through
`PATH` for a manual run. The case report records their SHA-256 hashes.

Screenshot files are written under the case temp directory and copied into the
report's `artifacts/` directory. They are full output captures, so a shader or
overview change is visible in the hash.
