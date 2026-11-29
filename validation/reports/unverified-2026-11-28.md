# Unverified register — 2026-11-28

Detailed final-pass checklist: [`pending-tests-2026-11-28.md`](pending-tests-2026-11-28.md).

This is the current blocked/deferred list. It is intentionally explicit: none of
these may be reported as passing without new evidence.

| Item | Status | Required evidence / blocker |
|---|---|---|
| AMD KMS/HDR/VRR/BPC on Machine A | **Blocked: authorization** | Free VT + DRM master + DP-1 mode/HDR/VRR/BPC change. Prepared: `validation/fixtures/configs/phase4-hdr.kdl`, `validation/probes/kms_state.py`, `phase4-prep-2026-11-28.md`. Needs user approval of the exact VT operation. |
| HDR content path with `wp_color_manager_v1` | **Blocked: restart** | Root cause found and fixed (advertisement re-evaluated on config reload; unit test green; fresh headless instance: mpv message absent after reload). The live session still runs the old binary; re-test mpv PQ/HDR headroom after restarting with the new build and an `hdr` config node. |
| Physical HDR/PQ accuracy | **Blocked: hardware** | Colorimeter; EDID/CRC and metadata are only capability evidence. Level 3 must stay unverified. |
| Replace/restart the live Loom session | **Blocked: authorization** | Any restart/replacement or mutating IPC on the production session. Currently only read-only queries were used. |
| Hotplug / suspend / resume | **Blocked: physical action** | Requires physical cable/device action or suspend authorization; no automated fixture. |
| Second-GPU scanout, Machine A | **Frozen** | Radeon 610M has no connected display; do not work around. |
| Portal/PipeWire against the real headless compositor | **Blocked: session/D-Bus boundary** | Built-in Loom portal only owns its bus name when started as a session instance (`--session`), which imports environment globally. Existing `loom-portal` tests use a private bus + fake niri backend (42 pass); a real capture E2E needs an authorized isolated session manager/private D-Bus setup. |
| KDE Screenshot/ScreenShot2 with Spectacle | **Pending** | Needs a Plasma/client environment and a live portal broker. |
| Per-device keyboard switching, binds, DWT, hot corners | **Pending** | Headless keyboard-layout IPC and agent text are covered; no virtual/libinput device fixture or compositor key injection yet. |
| Performance/stress (frame p50/p95/p99, CPU/GPU/RSS/VRAM/GTT) | **Partial** | Headless baseline passed (`phase5-2026-11-28.md`); physical frame timing, GPU/VRAM and sustained 4K still need Phase 4 authorization. |
| Machine B full tool/companion matrix | **Partial** | Core headless 8/8 on NVIDIA; tool/companion builds were not run on B, and no live-session mutation was attempted. |
| NVIDIA direct scanout / explicit-sync / tearing under load | **Pending** | Requires a live NVIDIA KMS session and presentation probes; current B run used headless EGL (NVIDIA surfaceless), not scanout. |
| Multi-monitor physical behavior | **Pending** | Only virtual-output/headless monitor focus is covered; one physical output per machine. |
| Subjective animation/tearing perception | **Manual only** | Never substitute for the objective tests; record separately. |

## Reproduce current green scope

```sh
# Machine A compositor/tool tests
cd /home/franc/checkouts/validation-phase0
CARGO_TARGET_DIR=/var/tmp/loom-fix-target cargo test --workspace
CARGO_TARGET_DIR=/var/tmp/loom-fix-target cargo test -p niri --lib --no-default-features

# Phase 3 headless, 12 cases
PATH=/var/tmp/loom-phase3/bin:$PATH \
python3 -m validation.harness.cli run-suite \
  --case-dir validation/cases/headless \
  --out /tmp/loom-phase3-headless --machine A \
  --binary /var/tmp/loom-phase3/target/debug/loom-niri \
  --binary-commit 0f5a9909

# Machine B NVIDIA core, 8 cases
# See validation/reports/phase6-2026-11-28.md and the B candidate baseline.
```
