# Pending tests — final pass

Written after the Machine B config migration and live Loom restart on
2026-11-28. Execute these at the end, when the required hardware/authorization
is available. Nothing in this list is claimed as passing.

## Current live state (reference)

- Machine B Loom restarted: `loom-niri.service` active, PID `121865`.
- Config: `~/.config/loom-niri` copied from `~/.config/niri` plus
  `cfg/loom.kdl`, `cfg/loom-binds.kdl`, `cfg/loom-display.kdl`.
- Backup: `~/.config/loom-niri.bak-20261128-123324`.
- Display: `eDP-1` 2560x1440@165.003, VRR on, scale 1.5.
- Idle/sleep inhibitor: transient user unit `loom-caffeine.service`
  (`systemd-inhibit --what=idle:sleep:handle-lid-switch`), active.
- Loom AUR package untouched: `loom-niri-git r3943.g1ed3751-1`; source tree has
  later fixes not installed.

## A. AMD KMS / HDR / VRR / BPC — Machine A

Live runtime HDR-on/VRR-on was observed on 2026-11-28 (`phase4-live-2026-11-28.md`).

Authorization required for VT switch + DRM master + mode/HDR/VRR/BPC changes.

1. HDR signalling on: connector BT.2020/PQ, `HDR_OUTPUT_METADATA`, output JSON
   `hdr_active`, 10-bit scanout while an HDR fullscreen client runs.
2. HDR signalling off after the client exits; SDR mode restored.
3. `hdr mode="on"` (always HDR) and windowed SDR/HDR mixing.
4. `peak-luminance` override and metadata transitions.
5. VRR: capability, enable, and effective refresh behavior under a moving
   workload.
6. max-bpc 8 vs 10: actual scanout format and connector property.
7. Direct scanout: eligible fullscreen buffer uses the expected KMS plane;
   enabling an effect causes composition fallback.
8. Presentation timing / tearing / FIFO with `wp_presentation_feedback`.
9. Screenshot and capture of HDR output; verify SDR conversion.
10. Suspend/resume and hotplug recovery (separate authorization).
11. Physical PQ/color accuracy with a colorimeter. Without it, Level 3 stays
    unverified; EDID is not a measurement.

Prepared artifacts: `validation/fixtures/configs/phase4-hdr.kdl`,
`validation/probes/kms_state.py`, `validation/reports/phase4-prep-2026-11-28.md`.

## B. Machine B NVIDIA live-session tests

The session is now restarted and stable; mutating tests still require approval.

1. Explicit sync under a real NVIDIA KMS session: fence submission, release,
   presentation without GL/fence errors.
2. DMA-BUF import/export and format fallbacks.
3. Direct scanout eligibility and actual plane use.
4. Tearing, FIFO, mailbox and async page flips with presentation evidence.
5. Vulkan renderer path forced/selected; compare against GLES within tolerance.
6. Live portal/PipeWire screencast and screenshot.
7. Tool matrix on B: companion, portal, monitor, session, shot, wallpaper,
   audio, sidepanels, settings, TUI against the live session.
8. Regression comparison with Machine A for the same headless suite and
   physical presentation.

## C. Portal / PipeWire

1. Real compositor portal on a private D-Bus bus (built-in Loom portal requires
   an isolated session manager or `--session`; not yet available).
2. Screenshot/PickColor D-Bus round trips returning valid data.
3. ScreenCast picker: monitor, window and virtual source selection.
4. PipeWire frame decode with expected dimensions/color.
5. Privacy block-out absent from every capture path.
6. KDE Screenshot and ScreenShot2 with Spectacle.
7. HDR-to-SDR capture conversion on a real HDR output.

Existing `loom-portal` tests (42) use a private bus + fake niri backend; they do
not satisfy these live-compositor cases.

## D. Input / layout / interaction

1. Per-device keyboard switching, Num Lock, locale1 and `toggle-dwt`.
2. Press/release, bare-modifier and multi-action binds.
3. Hot corners (top-right overview, bottom-right grid) with real pointer input.
4. Agent-seat pointer drag, scroll, click and capture on a real client.
5. Hidden, isolated and virtual outputs with a real KMS output set.
6. Carousel/overview/zoom under real input and physical refresh.
7. Window groups/tabs, sticky/floating/float-above-fullscreen interaction.
8. Column movement repro: exact keys, expected and observed behavior. The
   copied config uses `Mod+Shift+Up/Down` = `move-window-up/down` and
   `Mod+Ctrl+Up/Down` = `move-window-to-workspace-up/down`.

## E. Performance / stress — physical display

1. Static desktop and animated global shader: frame interval p50/p95/p99.
2. 4K/high-refresh video with direct scanout and composition fallback.
3. 20+ windows, repeated open/close cycles, long-running RSS/VRAM/GTT.
4. Repeated DPMS cycles and recovery.
5. Compare against a recorded baseline; do not claim improvements without one.

Headless baselines already recorded:
`validation/reports/phase5-2026-11-28.md`; synthetic timing p50/p95 8 ms is not
physical presentation.

## F. Blocked/frozen

- Second-GPU scanout on Machine A: frozen, no connector.
- Hotplug/suspend: physical action and authorization.
- Live session replacement during a test: now authorized once for the config
  migration; future replacements still ask.
- Subjective animation/tearing perception: manual supplement only.

## G. User-reported bug repros still needed

1. Column movement up/down: exact keys, expected and observed.
2. Portal picker live: exact command; whether the overlay appears or does not
   respond.
3. “scene in everything”: intended scope (all outputs/workspaces vs default
   scene).
4. Any remaining animation issue after the 165 Hz + restart: which animation,
   which app, and whether it is still instantaneous.
