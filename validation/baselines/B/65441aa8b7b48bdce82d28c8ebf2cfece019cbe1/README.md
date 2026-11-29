# Machine B candidate baseline — 65441aa8

Not an approved baseline. Produced 2026-11-29 on `franc@100.120.20.25`
(cachyos-x8664), kernel 7.3.6-3-cachyos, NVIDIA RTX 3060 Laptop 620.73.04 +
Radeon 680M. The AUR `loom-niri-git` installation was not modified.

- Source: `git archive` of commit `65441aa8b7b48bdce82d28c8ebf2cfece019cbe1`
  extracted under `/var/tmp/loom-b-1795985966/src`.
- Binary: `target/debug/loom-niri`, `NIRI_BUILD_COMMIT` pinned to the commit,
  SHA-256 `eb5d9aef3d3f74a825c0cb1ddde2f18e52b10acd48aa62baeab7262f12d8be4b`.
- Tool matrix: 10/10 Cargo workspaces check + test pass (`workspaces.log`),
  `loom-noctalia-plugins` skipped (no Cargo.toml). Eight rustfmt-version drift
  warnings, no failures.
- Compositor lib suite: 836 passed, 0 failed (`workspace-tests-serial.log`);
  Vulkan subset 52/52 and non-Vulkan 784/784 also pass.
- Headless E2E: **14/14 passed** (`results.json`, `junit.xml`).
- Non-deterministic: one `cargo test --workspace` default-parallel run spun one
  core for 58 minutes after the colorimetry/Vulkan output; the same test binary
  then passed 836/836 in 13 s and serial workspace tests passed. Evidence in
  `parallel-hang.log`. Treat parallelism on this NVIDIA machine as suspect
  until reproduced; do not report it as a pass.
