# Building and maintenance

Everything about working on this repository. For what the project is and what it
does, see the [README](../README.md).

## Building

Niri needs a Rust toolchain (1.95 or newer, edition 2024), the usual Wayland/DRM/pango
dependencies, and — for screencasting — the `libpipewire` headers plus
`libclang` for bindgen.

On Arch Linux the system libraries are usually already installed; the build
tools you may be missing are `rust` (or rustup) and `clang`:

```sh
sudo pacman -S --needed rust clang
```

bindgen does not always search `/usr/lib` for libclang, so point it there:

```sh
LIBCLANG_PATH=/usr/lib cargo build --release
```

Install the Loom-named binary and its session launcher:

```sh
sudo install -Dm755 target/release/loom-niri /usr/local/bin/loom-niri
sudo install -Dm755 resources/loom-niri-session /usr/local/bin/loom-niri-session
```

`loom-niri-session` resolves `loom-niri` through `PATH`, so a binary in
`/usr/local/bin` wins over a distribution package in `/usr/bin` and survives
package upgrades.
If you would rather replace the packaged `niri` binary (keeping a backup),
install the same build under the upstream names instead:

```sh
sudo cp -a /usr/bin/niri /usr/bin/niri.bak
sudo install -Dm755 target/release/niri /usr/bin/niri
sudo install -Dm755 resources/niri-session /usr/bin/niri-session
```

The version string carries the Loom metadata (`niri 26.4.0+loom.1 (...)`), so a
running fork build can never be mistaken for mainline niri.

## Installing from the AUR

The package files live in [`packaging/aur`](../packaging/aur) (`loom-niri-git`).
It builds from this repository's `main` branch and produces two compositor
packages: `loom-niri-git` (binary `loom-niri`, own XDG paths, coexists with niri)
and `loom-niri-replace-git` (binary `niri`, conflicts with `niri`/`niri-git`).

```sh
paru -S loom-niri-git     # or: yay -S loom-niri-git
```

## Syncing upstreams

```sh
git remote add upstream https://github.com/niri-wm/niri.git
git remote add shorin   https://github.com/SHORiN-KiWATA/niri.git
git remote add urayde   https://github.com/urayde/niri.git
git fetch upstream main
git fetch shorin main
git fetch urayde main
git merge upstream/main     # mainline first: it is the base for everything else
git merge shorin/main       # grid overview, magnifier, agent seat, portal
git merge urayde/main       # tearing, drm-syncobj, fifo, pointer warp
```

What to expect while merging:

- **binds and input** are the most volatile area. Upstream keeps reworking key
  handling while SHORiN's input layer lags behind it: take upstream's structure
  and re-express SHORiN's additions on top of it.
- **grid overview** comes from SHORiN — prefer their implementation over local
  patches.
- **screencasting and the portal backend** are fork-only; neither upstream has
  them, so those files resolve to this fork's side.
- **the default config** is a common conflict source: both upstreams edit it, and
  a duplicated bind makes `can_create_default_config` fail.
  `cargo test -p niri-config` catches that.

After every merge:

```sh
LIBCLANG_PATH=/usr/lib cargo test --workspace
```

## Smithay

This build pins a single Smithay fork,
[`fram446742/loom-smithay`](https://github.com/fram446742/loom-smithay), by commit
(see [`COMPATIBILITY.md`](COMPATIBILITY.md) for the current pin). It starts from
the revision niri upstream pins and carries
reviewed commits on top: colour management/HDR, DRM colour pipelines, async
flips and tearing, SurfaceBarrier/commit timing, the Vulkan renderer, and
per-client seat filtering for the agent seat.

When one of those lands upstream, drop the corresponding commit, rebase what is
left and bump the two `rev` lines in `Cargo.toml`
(`[workspace.dependencies.smithay]` and `smithay-drm-extras`), plus
`Cargo.lock`.

`zaroutt/Niri-glass` shares no history with this repository and cannot be
merged either: port `src/render_helpers/liquid_glass.rs`,
`src/render_helpers/shaders/clipped_surface.frag` and the `lg_*` uniforms in
`src/render_helpers/shaders/mod.rs` by hand when it changes.
