# Loom baseline — Machine A — ad753b89

Approved 2026-11-27. This is the known-good automated baseline from Phase 1.

| Item | Value |
|---|---|
| Commit | `ad753b8908f613c2ee6e6194f47a09fb8c8fd0d0` |
| Commit subject | `test(visual): initialize frame blend state in headless renderers` |
| Machine | A: Ryzen 9 9950X3D, RX 9070 XT + Radeon 610M |
| Kernel / Mesa | 7.3.6-3-cachyos / Mesa 26.3.1-5 (RADV) |
| Rust | 1.102.0-nightly (20fe935d5) |
| Work dir | `/var/tmp/loom-phase1-baseline` (temporary; may be removed after review) |
| Gate result | 64 checks: 64 passed, 0 failed, 0 skipped |
| Test executions | 3022 passed, 12 ignored, 0 failed |

## Contents

- `baseline.json` — aggregate machine-readable baseline: commit, fingerprint,
  every check, durations, test counts and log paths.
- `junit.xml` — 64 JUnit testcases.
- `summary.txt` — human summary.
- `fingerprint.json` — full Machine A fingerprint (OS, kernel, CPU, GPU,
  Vulkan, DRM, EDID/HDR flags, packages, Rust, Git, binaries).
- `test-all.out` — final `scripts/test-all.sh` terminal output (`PASS=54 FAIL=0
  SKIP=0`).
- `test-all-summary.tsv` — durable copy of the 54-row gate summary.

The `log` fields in `baseline.json` point at the temporary work dir. The
durable summary, test counts and command names are in this directory; raw logs
were intentionally not committed.

## Scope

Covered: static checks, compositor unit/integration tests, feature matrix,
tool workspaces, sidepanel stack, Smithay tests, packaging, completions,
Noctalia plugin manifests, nsticky, and the eight headless visual binaries.

Not covered: feature acceptance on hardware, KMS/HDR/VRR, direct scanout,
presentation timing, NVIDIA execution, hotplug, suspend/resume, live portals.
This baseline does not make any feature FULLY VERIFIED.

## Provenance

- Phase 1 report: `validation/reports/phase1-2026-11-27.md`.
- Visual harness fix: `ad753b89` (adds `FrameBlendState::init` to all eight
  headless renderers; production backends already did this).
- Phase 0 infrastructure: `5e406e17`, `4402f93a`.
- Baseline report commit: `f927e2d1` (docs only).

## Reproduce

```sh
cd /home/franc/checkouts/validation-phase0
export CARGO_TARGET_DIR=/var/tmp/loom-phase1-baseline/target
export TEST_LOG_DIR=/var/tmp/loom-phase1-baseline/logs-final
export LIBCLANG_PATH=/usr/lib
scripts/test-all.sh
```

The Smithay and visual-binary extras are described in the Phase 1 report.
