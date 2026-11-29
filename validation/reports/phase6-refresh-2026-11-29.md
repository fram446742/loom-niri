# Phase 6 refresh — Machine B NVIDIA (2026-11-29)

Machine B came back online. Read-only fingerprint: RTX 3060 Laptop (10de:2520,
620.73.04) as card1, Radeon 680M card0, kernel 7.3.6-3-cachyos; AUR Loom
`r3943.g1ed3751` active and untouched.

## Results at commit `65441aa8`

| Check | Result |
|---|---|
| Tool workspaces (`scripts/check-workspaces.sh`, temp target) | 10/10 pass; 1 skip (Noctalia plugins, no Cargo.toml); 8 fmt-version warnings |
| Compositor lib tests (serial workspace) | 836 passed, 0 failed |
| Non-Vulkan subset | 784 passed |
| Vulkan subset | 52 passed |
| Headless E2E (`cases/headless`, machine tag rewritten B) | **14/14 passed** |

Artifacts: `validation/baselines/B/65441aa8b7b48bdce82d28c8ebf2cfece019cbe1/`
(results, JUnit, fingerprint, workspace logs, raw parallel-hang log).

## Non-deterministic finding

A default-parallel `cargo test --workspace` hung for 58 minutes at 99% CPU on
one thread; the log stopped after a Vulkan snapshot test. The same binary then
passed 836/836 in 13 s, and serial workspace tests passed. No ptrace permission
to capture a stack. Classification: NON-DETERMINISTIC FAILURE, NVIDIA test
parallelism suspect; not counted as a pass for the affected run.

## Still not run on B

Physical scanout/HDR/VRR (panel has no HDR EDID), live-session mutation,
NVIDIA direct-scanout and explicit-sync under load. Those remain in the
unverified register.
