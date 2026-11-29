# Unverified register — 2026-11-28

Detailed final-pass checklist: [`pending-tests-2026-11-28.md`](pending-tests-2026-11-28.md).

This is the current blocked/deferred list. It is intentionally explicit: none of
these may be reported as passing without new evidence.

| Item | Status | Required evidence / blocker |
|---|---|---|
| AMD KMS/HDR/VRR/BPC on Machine A | **Blocked: authorization** | Free VT + DRM master + DP-1 mode/HDR/VRR/BPC change. Prepared: `validation/fixtures/configs/phase4-hdr.kdl`, `validation/probes/kms_state.py`, `phase4-prep-2026-11-28.md`. Needs user approval of the exact VT operation. |
| HDR content path with `wp_color_manager_v1` | **Verified live (Level 1/2)** | 2026-11-29: live session advertises the protocol after the config-carrying restart; mpv fullscreen HDR clip → `hdr_active=true`, `max_bpc=10`, libplacebo target 1080 nits (EDID 1083). Remaining: `auto` enter/leave, direct scanout, presentation timing, capture conversion, physical PQ (colorimeter). |
| SDR gamma ramp on HDR output (oversaturated colours) | **Fixed, live re-check pending** | Live DRM dump showed an SDR night-light LUT (R/G/B maxima 65535/52894/42682) applied to PQ output; captures bypass it. `fix(tty)` defers the ramp while HDR is active; `836` lib tests pass. Needs the rebuilt binary and a session restart to confirm on the panel. See `hdr-gamma-lut-2026-11-29.md`. |
| amdgpu DCN401 MCM-LUT WARN during HDR capture | **Explained: benign driver assert** | amdgpu sets `TF_TYPE_DISTRIBUTED_POINTS` for every shaper colorop; DCN401 `ASSERT(false)`s on that branch but still converts to PWL. First shaper commit (SDR→PQ scanout) triggered it; frames unaffected. Source cross-check only. See `hdr-capture-amdgpu-warn-2026-11-29.md`. |
| Physical HDR/PQ accuracy | **Not measurable in this campaign** | No colorimeter available and none obtainable. Level 3 stays explicitly unverified; do not report physical PQ accuracy. Pipeline/capture evidence is recorded separately. |
| Replace/restart the live Loom session | **Blocked: authorization** | No restart/replacement was performed. Mutating IPC used: `set-window-fullscreen` on the mpv window only, under the user's earlier request to show the HDR clip; everything else was read-only queries. |
| Idle notification vs activity | **Verified (main seat)** | Virtual pointer and keyboard activity reset ext-idle-notify; idle fires only without input. Probe previously bound the agent seat, which explained contradictory results. See `idle-notify-2026-11-29.md`. Remaining: third-party lock/suspend policy. |
| Hotplug / suspend / resume | **Hotplug recovery observed; controlled test pending** | Two spontaneous DP-1 link drops today recovered fully (mode 160 Hz, HDR, 10-bit). See `live-runtime-2026-11-29.md`. Controlled unplug and suspend/resume still need physical action/authorization. |
| Repackage the fixed `loom-shot` and `loom-settings` | **Blocked: packaging** | The checkout fixes the Loom config resolution (and loom-shot include following), but `/usr/bin` still runs the old builds. Rebuild/install the AUR packages after review; do not overwrite the package-managed binaries by hand. |
| Second-GPU scanout, Machine A | **Frozen** | Radeon 610M has no connected display; do not work around. |
| Portal/PipeWire against the real headless compositor | **Blocked: session/D-Bus boundary** | Built-in Loom portal only owns its bus name when started as a session instance (`--session`), which imports environment globally. Existing `loom-portal` tests use a private bus + fake niri backend (42 pass); a real capture E2E needs an authorized isolated session manager/private D-Bus setup. |
| KDE Screenshot/ScreenShot2 with Spectacle | **Protocol verified; Spectacle pending** | Live calls return a full 3840x2160 PNG (old API) and complete raw fd (ScreenShot2, 33,177,600 bytes, DP-1). See `kde-screenshot-2026-11-29.md`. Spectacle's own flow and ColorPicker click remain. |
| Per-device keyboard switching, binds, DWT, hot corners | **Pending** | Headless keyboard-layout IPC and agent text are covered; no virtual/libinput device fixture or compositor key injection yet. |
| Performance/stress (frame p50/p95/p99, CPU/GPU/RSS/VRAM/GTT) | **Partial** | Headless baseline passed (`phase5-2026-11-28.md`); physical frame timing, GPU/VRAM and sustained 4K still need Phase 4 authorization. |
| Machine B full tool/companion matrix | **Verified (except scanout)** | 2026-11-29 at `65441aa8`: 10/10 tool workspaces pass, compositor 836/836 serial, E2E 14/14, NVIDIA driver active; AUR install untouched. One default-parallel test run hung non-deterministically (see `phase6-refresh-2026-11-29.md`). Physical scanout/HDR/VRR and live-session mutation still not run. |
| NVIDIA direct scanout / explicit-sync / tearing under load | **Pending** | Requires a live NVIDIA KMS session and presentation probes; current B run used headless EGL (NVIDIA surfaceless), not scanout. |
| Multi-monitor physical behavior | **Pending** | Only virtual-output/headless monitor focus is covered; one physical output per machine. |
| Subjective animation/tearing perception | **Manual only** | Never substitute for the objective tests; record separately. |

## Reproduce current green scope

```sh
# Machine A compositor/tool tests
cd /home/franc/checkouts/validation-phase0
CARGO_TARGET_DIR=/var/tmp/loom-fix-target cargo test --workspace
CARGO_TARGET_DIR=/var/tmp/loom-fix-target cargo test -p niri --lib --no-default-features

# Phase 3 headless, 14 cases
PATH=/var/tmp/loom-phase3/bin:$PATH \
python3 -m validation.harness.cli run-suite \
  --case-dir validation/cases/headless \
  --out /tmp/loom-phase3-headless --machine A \
  --binary /path/to/target/debug/loom-niri \
  --binary-commit "$(git rev-parse --short HEAD)"

# Machine B NVIDIA core, 8 cases
# See validation/reports/phase6-2026-11-28.md and the B candidate baseline.
```
