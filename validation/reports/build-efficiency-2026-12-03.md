# Build efficiency, 2026-12-03

Machine: Machine A (x86_64, Linux 7.4.0-rc5, rustc 1.102.0-nightly), mold 2.x,
repo at commit after the audit fixes. All times are wall clock for a cold
`CARGO_TARGET_DIR` or the warm shared `target/`; no sccache wrapper.

## Topology

- Root workspace: `niri`, `niri-config`, `niri-ipc`, `niri-visual-tests`.
- 10 excluded workspaces: `loom-audio`, `loom-companion`, `loom-monitor`,
  `loom-portal`, `loom-session`, `loom-settings`, `loom-shot`,
  `loom-sidepanels` (+ `stack/`), `loom-wallpaper`, `loom-tui`, `loom-state`.
- `.cargo/config.toml` sets one shared `target-dir = "target"` for all of them.

## Measurements

| Build | Cold | Warm (settled) | Cold disk |
|---|---|---|---|
| root `cargo build` (`niri`) | 82 s | 0.15 s | 3.2 GB |
| `loom-settings` | 22 s | 0.05 s | 387 MB |
| `loom-audio`, `loom-portal`, `loom-shot`, `loom-sidepanels`, `loom-wallpaper`, `loom-tui` | not re-measured | 17–34 ms | — |
| shared `target/` after all builds | — | — | 32 GB |

Link step, dev profile, niri binary: default linker 18.2 s, mold 12.4 s
(rebuild + link of the bin).

Duplicate crate names across the 11 workspaces (`cargo metadata`): 36 names
with more than one version, e.g. `hashbrown` 0.14/0.15/0.17, `syn` 1/2/3,
`thiserror` 1/2, `rustix` 0.38/1.1, `nom` 7/8, `base64` 0.21/0.23. These are
lockfile drift between workspaces, not duplicated source: the root workspace
alone resolves 512 packages, and every app shares 12–512 of them.

## Decisions

1. **Keep the shared target dir.** With it, a cold `loom-settings` build is
   22 s and the whole app tree reuses the compositor's dependency artifacts.
   Without it each app rebuilds its own copy of 12–512 crates.
2. **Use mold for x86_64 links.** Configured in `.cargo/config.toml`; the niri
   binary relink drops from 18.2 s to 12.4 s. Verified afterwards with
   `cargo test --workspace` (exit 0) and `cargo build` of every workspace.
3. **Do not unify the 12 workspaces into one.** A single lock would force
   version alignment of the 36 drifted names (major upgrades of `syn`,
   `thiserror`, `hashbrown`, `rustix`, `nom`, ...) across all apps, which is a
   dependency migration, not a build-speed change. The shared target already
   deduplicates identical versions; the remaining gain is a few hundred MB of
   duplicate versions, not compile time. Reconsider only with a dependency
   upgrade budget.
4. **No sccache by default.** Cold builds are already 22 s (app) and 82 s
   (compositor) on this machine; a cache daemon adds a moving part and stale
   cache risk for a small win. Opt in per shell with `RUSTC_WRAPPER=sccache`
   when building repeatedly from scratch on slower hardware.
5. **Keep the release profile.** Thin LTO, line-table debug info and
   `overflow-checks` stay; `niri-config` keeps `debug = false` because knuffel
   generates excessive debuginfo. No evidence justified changing them.

## Verification

- `cargo build -p niri` cold/warm, `cargo build --manifest-path
  loom-*/Cargo.toml` warm, `cargo test --workspace`, `cargo test -p niri
  --no-default-features`, `cargo check -p niri --features kde`, `cargo fmt
  --check`: all exit 0 after the mold change.
- Not measured: release cold builds, multi-machine comparison, per-app cold
  disk (only `loom-settings`).
