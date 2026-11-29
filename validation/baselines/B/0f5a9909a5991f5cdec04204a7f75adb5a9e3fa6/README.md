# Phase 6 candidate baseline — Machine B, 0f5a9909

Not an approved baseline. Core headless slice only; tool/companion cases were not built on B.

- Source commit: `0f5a9909a5991f5cdec04204a7f75adb5a9e3fa6`
- Build: `/tmp/loom-phase3-b/target/debug/loom-niri`, `NIRI_BUILD_COMMIT` pinned
- SHA-256: `e4448920a38e52ccbe38ae63907f5e39b2c74add1aa40277e7769616b8d0f200`
- Host: `cachyos-x8664`, Ryzen 7 6800H, 14 GiB
- GPU0: NVIDIA RTX 3060 Laptop, driver 620.73.04 (MUX Ultimate)
- GPU1: AMD Radeon 680M, RADV Mesa 26.3.1
- Display: card1-eDP-1, 2560x1440@165, no HDR static metadata
- Existing AUR Loom `r3943.g1ed3751-1` was not modified; this run used only `/tmp`.

Cases (machine tag rewritten to B in the copied fixture): layout, virtual output,
overview/grid, sticky, hidden workspaces, keyboard layouts, shader reload,
agent input, animation and maximize animation. **10 passed, 0 failed, 0 skipped.**

**Evidence limit:** only the fingerprint and this summary were retained; the
remote `/tmp` `results.json`/`junit.xml` were not copied back before cleanup.
This directory is therefore a summary baseline, not a machine-readable one. A
rerun on Machine B must write `results.json` and `junit.xml` here before it can
be compared or approved.

The build's version reports the full source commit; the binary was built from a
copy of the clean `0f5a9909` tree without `.git`, with `NIRI_BUILD_COMMIT` set.
