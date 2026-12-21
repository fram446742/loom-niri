# Packaging and compatibility

How Loom Niri is packaged, which system versions it needs, and what is known
to work with it. The packaging tree is deliberately additive: it does not
change niri's source, workspace manifests or `Cargo.lock`.

- `packaging/arch/` — Arch/CachyOS split source package base (`loom-niri`)
  plus one package per companion and the `loom-desktop` meta package.
- `packaging/aur/` — the published AUR VCS recipe `loom-niri-git` (tracks
  `main`), which produces `loom-niri-git`, the `loom-*-git` companion packages
  and `loom-desktop-git`. There is no pinned-source AUR recipe in this tree.
- `packaging/profiles/` — minimal, desktop and full installation profiles.
- `packaging/scripts/` — profile builds, manifest report and the packaging
  verifier.

## Compatibility matrix

| Distribution / channel | Status | Artifacts | Notes |
| --- | --- | --- | --- |
| Arch Linux | source package provided | `packaging/arch/PKGBUILD` | Split build: `loom-niri`, one package per companion and `loom-desktop`. Not in an official repository. |
| CachyOS | source package provided | same as Arch | CachyOS is Arch-compatible; `makepkg` works as-is. Use the tuned toolchain your system provides. |
| AUR | published as `loom-niri-git` | `packaging/aur/loom-niri-git` | VCS package tracking `main`. |
| Fedora | unmaintained in this tree | `niri.spec.rpkg` | The upstream spec exists but is not validated against this branch's extra crates and portal files. |
| NixOS | compositor only | `flake.nix` | The flake builds niri, not the excluded companion workspaces. |
| Debian/Ubuntu | metadata only | `Cargo.toml` `[package.metadata.deb]` | No Debian source package is maintained here. |
| Other distributions | build from source | `packaging/profiles/` | Use the profile scripts or reproduce their `cargo` commands. |

Conflicts: `loom-niri` installs `/usr/bin/loom-niri`, `/usr/bin/loom-niri-session`
and its own session files, so it coexists with niri. Only `loom-niri-replace`
installs `/usr/bin/niri` and `/usr/bin/niri-session`; it conflicts with `niri`
and `niri-git` and replaces them. In the AUR recipe the same packages carry the
`-git` suffix (`loom-niri-git`, `loom-niri-replace-git`, ...).

### Required build versions

Values below come from the current manifests. Re-run
`packaging/scripts/manifest-report.sh` after dependency bumps.

| Requirement | Current value | Notes |
| --- | --- | --- |
| Rust | MSRV `1.95` | The checked-out toolchain in this environment is `1.102.0-nightly`; stable should work at the declared MSRV. |
| Cargo edition | 2024 | Requires a recent toolchain. |
| libclang | any recent LLVM/Clang | Needed by bindgen for PipeWire/SPA. Set `LIBCLANG_PATH=/usr/lib` if detection fails. |
| PipeWire | crate `0.10.1`, feature `v0_3_33` | Runtime server 0.3.33 or newer; Arch has 1.6.x. |
| GTK4 | crate `0.11` | Runtime 4.24.1 was used for the profile checks; `loom-settings` needs the GTK4 development files to build. |
| Wayland / libinput / libdrm / libgbm / libEGL | current Arch packages | See `packaging/arch/PKGBUILD` `depends` for the packaged set. |
| Vulkan loader + ICD | `vulkan-icd-loader` and a GPU driver | The pinned package builds the Vulkan renderer. Runtime use is opt-in. |
| D-Bus | session bus | Required by `niri`'s `dbus`/`systemd` features and `loom-portal`. |
| systemd | user manager | Needed for `loom-niri.service`/`niri.service`, `loom-niri-session`/`niri-session`, the optional `loom-portal.service` and `loom-companion.service` units and companion idle integration. |
| dinit | optional | Only the `full` profile enables niri's `dinit` feature. `resources/dinit/` is not installed by the packages yet. |

## Installation profiles

Profiles are TOML files describing the exact Cargo features for niri
(`--no-default-features` plus the listed set) and the companion components to
build. They do not depend on niri's `default` feature list, so a future default
change cannot silently alter a profile.

```sh
packaging/scripts/build-profile.sh --list
packaging/scripts/build-profile.sh --check minimal
packaging/scripts/build-profile.sh --build desktop
packaging/scripts/build-profile.sh --check --with-apps full
```

| Profile | Intended use | niri features | Components |
| --- | --- | --- | --- |
| `minimal` | Smallest compositor; no optional modules or companion apps. | none | niri |
| `desktop` | Daily-driver GLES build; user-facing modules and the core apps. | `agent`, `cursor`, `dbus`, `effects`, `kde`, `navigation`, `systemd`, `xdp-gnome-screencast` | niri, portal, shot, settings, monitor, session, wallpaper, audio, sidepanels |
| `full` | Everything, including experimental and optional integration. | `agent`, `cursor`, `dbus`, `dinit`, `effects`, `kde`, `navigation`, `systemd`, `vulkan`, `xdp-gnome-screencast` | all of `desktop` plus companion and tui |

`build-profile.sh` validates every feature against `cargo metadata` before
running cargo and fails with the available feature list when a name is unknown.
`--check` checks niri only by default; add `--with-apps` to check the companion
workspaces too. `--build` always builds the listed companion apps.

### Source build without the scripts

```sh
export LIBCLANG_PATH=/usr/lib
cargo build --release -p niri                      # default features
cargo build --release -p niri --no-default-features # minimal
cargo build --release -p niri --no-default-features \
  --features agent,cursor,dbus,effects,kde,navigation,systemd,xdp-gnome-screencast

for manifest in loom-portal loom-companion loom-monitor loom-session \
                loom-shot loom-wallpaper loom-settings loom-audio \
                loom-sidepanels; do
  cargo build --release --manifest-path "$manifest/Cargo.toml"
done
```

The companion directories are separate Cargo workspaces. `loom-portal`,
`loom-companion` and the other apps each keep their own `Cargo.lock`, so a
root `cargo build` does not build them.

## Split packages

Every recipe is a **split package base**. One source checkout and a single
`build()` produce all packages below; `package_<name>()` only stages files, so
installing a subset never rebuilds niri or another Rust crate.

| Package | Binaries | Contents | depends / optdepends |
| --- | --- | --- | --- |
| `loom-niri` | `loom-niri`, `loom-niri-session` | coexisting compositor, own XDG paths, session/desktop files, `loom-niri.portal`, systemd units, completions, config, docs | niri's GL/Wayland/PipeWire/Vulkan libraries; optional portals, terminal/launcher, GPU drivers |
| `loom-niri-replace` | `niri`, `niri-session` | compositor under the niri names; conflicts with niri/niri-git | same as `loom-niri` |
| `loom-portal` | `loom-portal`, `loom-portal-picker` | `loom.portal`, systemd user unit, D-Bus activation file, example `portals.conf` | `dbus`, `systemd`; optional `xdg-desktop-portal{,-gtk}` |
| `loom-companion` | `loom-companion`, `loom-companion-daemon` | automation/parking daemon, control CLI and optional systemd user unit | `gcc-libs`, `glibc`; optional `systemd`, `libpulse`, `libnotify` |
| `loom-monitor` | `loom-monitor` | output profile save/apply/rollback | `gcc-libs`, `glibc`; optional `wl-mirror` |
| `loom-session` | `loom-session` | named workspace/window/output contexts | `gcc-libs`, `glibc` |
| `loom-shot` | `loom-shot` | screenshot capture, built-in annotations | `gcc-libs`, `glibc`; optional `satty`, `wl-clipboard`, `wf-recorder`, `gstreamer`, `tesseract`, `xdg-desktop-portal` |
| `loom-wallpaper` | `loom-wallpaper` | per-workspace wallpaper scenes | `gcc-libs`, `glibc`, `lcms2`, `wayland`; optional `swaybg`, `swww`, `ffmpeg` |
| `loom-settings` | `loom-settings`, `loom-settingsctl` | GTK4 settings UI, CLI and desktop entry | `gtk4`/`libadwaita`, `gcc-libs`, `glibc` |
| `loom-audio` | `loom-audio` | rule-based PipeWire routing and default sink | `libpipewire`, `gcc-libs`, `glibc`; optional `pipewire`, `wireplumber`, `libpulse`, `pulseaudio` |
| `loom-sidepanels` | `loom-sidepanels`, `loom-sidepanels-stack` | layer-shell panels, floating stacks and optional minimap | `cairo`, `glib2`, `wayland`, `gcc-libs`, `glibc`; optional `playerctl`, `libpulse`, `wireplumber`, `libnotify` |
| `loom-tui` | `loom-tui` | terminal dashboard over `loom-state` | `gcc-libs`, `glibc` |
| `loom-noctalia-plugins` | — | Noctalia plugin source (Luau bar widgets) installed under `/usr/share/loom/noctalia-plugins` | optional `noctalia`, `loom-companion`, `loom-monitor`, `loom-session`, `loom-shot`, `loom-audio`, `loom-wallpaper`, `loom-sidepanels` |
| `loom-desktop` | `loomctl` | meta package and unified tool selector, post-install notes | depends on every package above |

`loom-monitor`, `loom-session` and `loom-sidepanels` need no niri package
beyond the IPC socket; `loom-companion`, `loom-shot`, `loom-settings` and
`loom-audio` are equally independent. Only `loom-niri-replace` conflicts with
`niri`/`niri-git`; `loom-niri` coexists with them.

### Install examples

Build the whole split once, then install only what you need:

```sh
cd packaging/arch
makepkg -s                                  # build every split in one pass

# the glob below also matches loom-niri-replace; name the file explicitly
sudo pacman -U loom-niri-*.pkg.tar.zst    # compositor (and replace variant)
sudo pacman -U loom-niri-*.pkg.tar.zst \
  loom-portal-*.pkg.tar.zst \
  loom-settings-*.pkg.tar.zst             # compositor + portal + settings
makepkg -si                                 # install the whole split, meta included
```

`makepkg --packagelist` prints the exact file name of every split if you need to
disambiguate. `loom-desktop` depends on every split, so install the whole set
(plain `makepkg -si`) rather than the meta package alone. Install
`loom-niri-replace` instead of `loom-niri` when replacing niri; the companion
packages have no such conflict.

Each package owns its own `/usr/share/doc/<package>/` README, license and
component files. `loom-portal` owns `loom.portal`, its systemd/D-Bus files
and `/usr/share/doc/loom-portal/portals.conf.loom.example`;
`loom-niri` owns `loom-niri.portal` and `loom-niri-portals.conf`;
`loom-niri-replace` owns `niri.portal` and `niri-portals.conf`. The `loom-desktop`
package installs the `loomctl` selector (`loomctl shot`, `loomctl monitor`, …) and
its `.install` script only prints instructions; it never starts or enables a
service.

### Interaction with the profiles

The installation profiles describe *developer source builds*, not the Arch
subpackages. Both use the same boundaries:

| Profile | Roughly equivalent Arch package set |
| --- | --- |
| `minimal` | build niri with no optional features; install `loom-niri` for the default-feature compositor binary |
| `desktop` | `loom-niri` + `loom-portal`, `loom-shot`, `loom-settings`, `loom-monitor`, `loom-session`, `loom-wallpaper`, `loom-audio`, `loom-sidepanels`, `loom-noctalia-plugins` |
| `full` | `loom-desktop` (every split, including `loom-companion`) |

The packages always build the compositor with its default Cargo features; use
`packaging/scripts/build-profile.sh` when you need a different feature set.

There are no man pages in the tree yet.

## Shell completions

Every packaged binary ships bash, fish and zsh completions under the standard
locations (`/usr/share/bash-completion/completions/<bin>`,
`/usr/share/fish/vendor_completions.d/<bin>.fish`,
`/usr/share/zsh/site-functions/_<bin>`). The companion CLIs parse arguments by
hand, so the trees are declared in one JSON spec per binary under
`packaging/completions/specs/<bin>.json` and generated by:

```sh
python3 packaging/scripts/generate-completions.py               # regenerate all
python3 packaging/scripts/generate-completions.py --bin loomctl # one binary
python3 packaging/scripts/generate-completions.py --check       # CI/verify
```

A spec is `{"bin", "about", "options", "commands"}`: `bin` is the binary name
and must match the file stem, `about` is the one-line summary, and `options`
and `commands` describe the root. Each command has its own `about`, `options`
and nested `commands`, plus an optional `files` flag when its positional
argument is a path. An option is
`{"name", "value", "choices", "optional", "about"}`: `name` is the long option
without dashes, `value` names its argument (`--path PATH`), `choices` lists the
accepted words (implying a value when omitted), and `optional` marks a value
that may be omitted (`--opt[=VALUE]`; it never consumes the next word, but
`--opt=<TAB>` still completes the value). Options and commands are deduped by
name and nothing is inherited, so repeat a global option on each command that
accepts it.

To add or change a command or option, edit that binary's spec only (one JSON
edit), run `--bin <bin>` to regenerate its three files, and commit them with the
spec. `generate-completions.py --check` verifies the committed files are in
sync and reports stale or orphan files, and
`packaging/scripts/test_generate_completions.py` unit-tests the loader and the
three emitters (both run in `scripts/test-all.sh`);
`verify.sh` checks that every split package installs the completions for its
own binaries. `niri` keeps its upstream-generated completions.

## Portal setup

The fork can use two Screenshot/ScreenCast backends:

1. **niri's built-in backend** — `/usr/share/xdg-desktop-portal/portals/niri.portal`
   and `niri-portals.conf`, which selects `niri` for Screenshot and ScreenCast.
   This is the default for a `niri` desktop session.
2. **loom-portal** — a standalone daemon with its own bus name
   `org.freedesktop.impl.portal.desktop.loom`, descriptor
   `loom.portal`, D-Bus activation file and optional systemd user unit. It
   delegates capture to niri's IPC and adds the external layer-shell picker.

`loom-niri` and `loom-portal` install their descriptors side by side. The
broker decides through `portals.conf`; installing a global file that forces
`loom` for every desktop would be wrong, so `loom-portal` ships its
preference file as
`/usr/share/doc/loom-portal/portals.conf.loom.example`. Install
`loom-portal` to use the standalone backend; the built-in backend alone only
needs `loom-niri`.

To select the standalone backend for the current user:

```ini
# ~/.config/xdg-desktop-portal/portals.conf
[preferred]
org.freedesktop.impl.portal.Screenshot=loom;
org.freedesktop.impl.portal.ScreenCast=loom;
# Keep or add fallbacks for the other interfaces, for example:
org.freedesktop.impl.portal.Access=gtk;
org.freedesktop.impl.portal.Notification=gtk;
org.freedesktop.impl.portal.Secret=oo7-portal;gnome-keyring;
```

Then:

```sh
systemctl --user daemon-reload
systemctl --user enable --now loom-portal.service
systemctl --user restart xdg-desktop-portal.service
```

`xdg-desktop-portal` is the broker and must be installed.
`xdg-desktop-portal-gtk` supplies the file chooser, Access, Notification and
other interfaces that neither niri nor loom-portal implements. Without a
Secret provider, applications that expect the Secret portal will not find one;
`oo7-portal` or `gnome-keyring` are the common choices.

If the service is not enabled, the D-Bus activation file can start
`loom-portal` on demand. Run `journalctl --user -u loom-portal` or check
`busctl --user status org.freedesktop.impl.portal.desktop.loom` when capture
fails.

`loom-niri-session`/`niri-session` restarts `xdg-desktop-portal.service` after the compositor imports the
session environment, because the broker may have been D-Bus activated with the
wrong environment. This is part of `resources/loom-niri.service` and
`resources/niri.service`.

## Vulkan and GPU notes

- The `vulkan` feature is in niri's default feature set, so `loom-niri` is
  built with loom-smithay's Vulkan renderer. It does not mean Vulkan is used
  at runtime.
- Runtime selection is `NIRI_RENDERER=auto|gles|vulkan` (default `auto`).
  `auto` probes physical devices and falls back to EGL/GLES with a logged
  reason when Vulkan is unavailable.
- `niri --check-vulkan` prints the resolved plan as JSON without starting a
  session. Use it after driver updates and on hybrid-GPU laptops.
- The GLES path remains the compatibility baseline. Vulkan SDR is
  experimental; Vulkan + HDR is only validated for fullscreen passthrough.
  GLSL-only visual effects are skipped on the Vulkan path.
- Install `vulkan-icd-loader` plus the ICD for the GPU: `vulkan-radeon` (AMD),
  `vulkan-intel` (Intel) or `nvidia-utils` (NVIDIA). `mesa` is already a hard
  dependency for EGL/GBM/GLES.
- On hybrid systems, leave `NIRI_RENDERER=auto` and check the probe output
  before forcing Vulkan. Software EGL (llvmpipe) is not a supported compositor
  path here.

## Known-good tools

These are the tools the default config, companion apps and portal integration
are designed around. "Used by" is the actual integration point, not a claim
that the combination was hardware-tested in this tree.

| Tool | Package (Arch) | Used by | Notes |
| --- | --- | --- | --- |
| alacritty | `alacritty` | niri default config | `Mod+T` terminal. |
| fuzzel | `fuzzel` | niri default config | `Mod+D` launcher. |
| mako / dunst | `mako`, `dunst` | desktop session | Notification daemon; either works. |
| waybar | `waybar` | niri default config | Optional bar. |
| loom-sidepanels | `loom-sidepanels` | companion apps | Layer-shell bar/panels with exclusive zones. |
| swaybg | `swaybg` | loom-wallpaper | Default `LOOM_WALLPAPER_COMMAND`. |
| swww | `swww` | loom-wallpaper | Supported through a custom command template. |
| swaylock | `swaylock` | niri default config | `Super+Alt+L`. |
| satty | `satty` | loom-shot | Interactive `--annotate` workflow. |
| wl-clipboard | `wl-clipboard` | loom-shot | `--copy` writes PNG via `wl-copy`. |
| pactl | `libpulse` | loom-audio, loom-sidepanels | PulseAudio-compatible PipeWire backend and volume module. |
| wpctl | `wireplumber` | loom-audio, loom-sidepanels | Native PipeWire CLI backend/fallback. |
| playerctl | `playerctl` | loom-sidepanels | Media module; missing tool renders blank. |
| grim / slurp | — | not used | niri and loom-shot capture through niri IPC. |
| xdg-desktop-portal | `xdg-desktop-portal` | portals | Broker for niri.portal and loom.portal. |
| xdg-desktop-portal-gtk | `xdg-desktop-portal-gtk` | portals | Fallback interfaces. |
| xdg-desktop-portal-gnome | `xdg-desktop-portal-gnome` | niri README | Fallback ScreenCast backend; the fork's built-in backend does not need it. |
| xwayland-satellite | `xwayland-satellite` | niri | X11 application support. |
| polkit-gnome | `polkit-gnome` | desktop session | Authentication agent. |
| dbus | `dbus` | niri-session | `dbus-update-activation-environment`; falls back to `systemctl --user import-environment`. |
| systemd | `systemd` | niri, companion idle | `systemctl`, `loginctl`, `busctl`. |
| pipewire + wireplumber | `pipewire`, `wireplumber` | niri screencast, loom-audio | PipeWire server and session manager. |

## AUR

The VCS recipe is `loom-niri-git` (`packaging/aur/loom-niri-git/`). It produces:

- `loom-niri-git` — coexisting compositor, binary `loom-niri`, own XDG paths;
- `loom-niri-replace-git` — compositor installed as `niri`, conflicts with
  `niri`/`niri-git`;
- `loom-portal-git`, `loom-companion-git`, `loom-monitor-git`,
  `loom-session-git`, `loom-shot-git`, `loom-wallpaper-git`,
  `loom-settings-git`, `loom-audio-git`, `loom-sidepanels-git`,
  `loom-tui-git`, `loom-noctalia-plugins-git`;
- `loom-desktop-git`, the meta package for the coexisting compositor.

Install with `paru -S loom-niri-git` (or `yay`). The stable and `-bin` sets can
be added later with the same names without the suffix.

## Verification

```sh
packaging/scripts/verify.sh
packaging/scripts/update-srcinfo.sh
```

The verifier checks shell syntax, the stable and VCS package sets and their
`package_<name>()` functions, the `-git` suffix rule, referenced source and
install artifacts, generated completions and the `.SRCINFO` package list. It
does not run a full makepkg build; CI and release builds do that.
