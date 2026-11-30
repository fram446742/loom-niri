# Baseline deviations and binary alignment — 2026-11-30, Machine A

Repository HEAD `3ace3fc76c1b8995e72ed94d35548c34bcb39042` (`3ace3fc7`).
Filesystem observations taken 2026-11-30 15:48–15:52 CET; package state at the
same time.

This ledger precedes any validation claim for this date. The goal baseline
declares the user niri configs immutable and the Machine A AUR install intact;
the user-level files and binaries below were changed anyway. Every claim from a
session that used this machine must be qualified against this ledger, and no
live-session claim may be made for code newer than the running binary (see the
alignment table).

## Mutation ledger

Backups were verified to exist with the hashes shown. `~` is
`/home/franc`. All sha256 values were recomputed in this session.

| Path | What changed | Size (B) | mtime (CET) | sha256 | Rollback source |
|---|---|---|---|---|---|
| `~/.config/loom-niri/cfg/autostart.kdl` | Added the Loom daemon block and the stack line `spawn-sh-at-startup "command -v loom-sidepanels-stack >/dev/null && exec loom-sidepanels-stack listen"` (line 25, immediately after `spawn-at-startup "loom-sidepanels"`). The block itself (companion-if-not-active, audio, wallpaper, sidepanels) was added earlier the same day; see backup history below. | 2310 | 15:30:54.626 | `b30d33335e164d6aac337ddfd5e411b8f4ce20346521c5d14e3c87ad057063df` | `cp autostart.kdl.bak-20261130-153054 autostart.kdl` (pre-stack, keeps Loom daemons; `44db3f77…`). For pre-Loom startup: `cp autostart.kdl.bak-20261130-144221 autostart.kdl` (`a5d248e9…`). |
| `~/.config/loom-niri/cfg/loom-binds.kdl` | Added five `Mod+Ctrl+Alt+{S,A,C,F,R}` binds that spawn `loom-sidepanels-stack {toggle-window right, toggle-window left, send center, flip right, reorder}`. | 2362 | 15:30:54.626 | `80b75676b324eb328b937f504696ba2449850d3e1ca41516008982132c27198c` | `cp loom-binds.kdl.bak-20261130-153054 loom-binds.kdl` (`62a95a29…`, restores the file without the stack binds). |
| `~/.local/bin/loom-sidepanels-stack` | New manually installed release binary, mode 755. Byte-identical to the repo build at `loom-sidepanels/stack/target/release/loom-sidepanels-stack` (same sha256); that path is gitignored. Not owned by pacman. ELF BuildID `10ecf6d9eb224747f82b969cdedb0de53b9c8a5a`. | 3548472 | 15:30:59.057 | `b8aa1981b6fda01a340dff8ab406616549ad62190c5ad0f723fb96dab81aab50` | No backup was taken. Delete the file (`rm ~/.local/bin/loom-sidepanels-stack`) or reinstall the AUR package once it ships the stack binary. |
| `~/.config/loom-sidepanels-stack/config.toml` | New config, byte-identical to the repo default `loom-sidepanels/stack/default_config.toml` (`11a47179…`). Effective values: `[left] enabled=false`, `[right] enabled=true`, widths 400, heights 335, gap 10, peek 10, focus_peek 50, margins 50/10/10/10, `sticky=false`. | 2609 | 15:31:05.643 | `11a47179e90dc7f433b8c17efbebbe92401a616fa3265097eb30811381fc46d7` | No backup. Restore by copying `loom-sidepanels/stack/default_config.toml` over it, or delete it to regenerate defaults. |
| `~/.local/state/loom-wallpaper/scenes.json` | New state: active scene `default` with `"default": "/home/franc/Pictures/Wallpapers/png/moon.png"` and empty `wallpapers` map. | 155 | 14:46:55.750 | `5784a8d21cf58f068d68a43b7cc7f516833f25b0d94cacb74a127bd3e799c701` | No backup. Delete the file; the daemon recreates an empty scene map on next write. |
| `~/.local/state/loom-sidepanels/state.json` | New state, contents exactly `{}` (no panels tracked). | 3 | 15:36:58.041 | `ca3d163bab055381827226140568f3bef7eaac187cebd76878e0b63e9e442356` | No backup. Delete the file; `{}` is the empty state. |

Backup files referenced above, all verified present:

| Backup | Size (B) | mtime (CET) | sha256 |
|---|---|---|---|
| `autostart.kdl.bak-20261130-144221` | 1824 | 14:42:21.103 | `a5d248e92ed678cfdf91061d61d5b663bed07734bbcb7f0f0adad36cd8f90bba` |
| `autostart.kdl.bak-20261130-144932` | 2103 | 14:49:32.267 | `724da5e52a33e027ab7a07dce45f712abccf93e8dc12f7665a7554db86e92a17` |
| `autostart.kdl.bak-20261130-153054` | 2203 | 15:30:54.618 | `44db3f771b6d00da977de1dc1a5d37a383cbb88af2c088b4a40b339593036725` |
| `loom-binds.kdl.bak-20261130-153054` | 1644 | 15:30:54.618 | `62a95a29d15f0ff43280863cb53efa856d6f4896e022b1073988553fa23fef72` |

`autostart.kdl.bak-20261130-144221` is the last file observed *without* the
Loom daemon block; `144932` adds the block; `153054` changes the companion line
to the `systemctl --user is-active … || exec loom-companion` form. The current
file adds only the stack line on top of `153054` (verified by `diff -u`).

### Pre-existing keybinds.kdl / display.kdl backups

These files were **not** part of the 15:30:54 `autostart`/`loom-binds` edit and
were not written by this ledger. Their current mtimes are 12:31 (before the
14:55 package build and 15:06 session start), consistent with a `cp -a` of the
user's niri config into `~/.config/loom-niri` (directory created 12:43).

| Path | Size (B) | mtime (CET) | sha256 | Relation to backups |
|---|---|---|---|---|
| `keybinds.kdl` | 14135 | 12:31:09.263 | `e07901598c5e9c8050154438d228b80851cfb29fca7fd333b8ebf1ddbd1f2bac` | Backup `keybinds.kdl.backup-2026-09-14` (13719 B, `5062fb40…`, 2026-09-14) is unrelated/older; the current file differs in user content (nsticky scratchpad toggle, `brave-origin`, and brightness binds that call `loom-brightness` with `NIRI_BIN=/var/tmp/loom-release-target/release/loom-niri`). |
| `display.kdl` | 923 | 12:31:01.319 | `769390051110630e9629bc92efcb49a78e2ac3a20dbbb5d0bca9d27c9f8fa028` | Backup `display.kdl.bak-20261128-144443` (861 B, `ed20ddd6…`, 2026-11-28) predates it; the current file adds `output "DP-1" { hdr mode="hybrid" { reference-luminance 300 } }`. |

Attribution of the 12:31 keybinds/display contents cannot be established from
filesystem state alone; they are registered here because they deviate from the
declared immutable user configs.

## Binary and package alignment

| Component | Identity | Size (B) | Version string | sha256 |
|---|---|---|---|---|
| Repo HEAD | `3ace3fc76c1b8995e72ed94d35548c34bcb39042` | — | `3ace3fc7` | — |
| `/usr/bin/loom-niri` (pacman: `loom-niri-git r4025.gd94952a-1`) | installed AUR binary, build 14:55:34, install 15:03:51 | 38856304 | `loom-niri 26.4.0+loom.1 (d94952a1)` | `bdd852f4b2f0f31368416606f5e0a4413000765de3a2b8a11692634eb1bfd1e6` |
| `/usr/bin/loom-sidepanels` (pacman: `loom-sidepanels-git r4025.gd94952a-1`) | installed AUR binary, same package build | 3513992 | `loom-sidepanels 0.2.0` | `3e030525a4b8ae108755192c2133ea898105d4b0e5b1558ebc1e0fb930067a13` |
| Live compositor, pid 7069 | `/var/tmp/loom-release-target/release/loom-niri --session`, started 15:06:10, `loom-niri.service` `ExecStart`, socket `/run/user/1000/loom-niri.wayland-1.7069.sock` | 38090224 | `loom-niri 26.4.0+loom.1 (1dcdc4a4-modified)` | `c1dd2a1f204ae3d44b5ef17b66c07de4c1258a7fd8bdd8e794cb68fc9b10605d` |
| HEAD build (not running) | `/var/tmp/loom-verify-20261130/debug/loom-niri`, 15:47:39 | 604596032 | `loom-niri 26.4.0+loom.1 (3ace3fc7-modified)` | `f6aa4e123c408a8ff3bb1379a4afd5f55f779b6850f2e300f0b16f280f5e4ec7` |
| HEAD sidepanels build (not installed) | `/var/tmp/loom-verify-20261130/debug/loom-sidepanels`, 15:47:50 | 65523072 | `loom-sidepanels 0.2.0` | `7810ca28348908634dc8152c99b58736c8935e0eb181b7f150e2b8d3f18b62f1` |

Package facts:

- Installed: `loom-niri-git r4025.gd94952a-1` and
  `loom-sidepanels-git r4025.gd94952a-1`, both built 2026-11-30 14:55:34 and
  installed 15:03:51; `loom-wallpaper-git`, `loom-audio-git`,
  `loom-companion-git` are the same `r4025.gd94952a-1`.
- The `-modified` suffix on the live binary reflects a working tree that is
  dirty only in `docs/`; the code is at `1dcdc4a4`, an ancestor of HEAD.
- Running daemons at observation time: `loom-wallpaper watch` (pid 7157),
  `loom-audio watch` (pid 7159), `loom-companion` (pid 7178), all execing the
  installed `/usr/bin` binaries (hashes `90d7f222…`, `7a4c0552…`,
  `dfc0528d…`). No `loom-sidepanels` or `loom-sidepanels-stack` process is
  running.
- Journal: `app-niri-loom-sidepanels-7164.scope` started 15:06:12 and ended
  15:15:50 (2.475 s CPU over 9 min 38 s wall, 25.3 MB peak, `Result=success`);
  no sidepanels-stack scope exists.
  The stack was therefore never started in the live session.

### Does the installed package ship `loom-sidepanels-stack`?

**No.** `pacman -Ql loom-sidepanels-git` lists `/usr/bin/loom-sidepanels` only;
`pacman -Ql loom-niri-git | grep stack` is empty; `/usr/bin/loom-sidepanels-stack`
does not exist. `pacman -Qo ~/.local/bin/loom-sidepanels-stack` reports
`No package owns` it.

Cause, verified from git: the installed package was built from `d94952a1`, whose
`packaging/aur/loom-niri-git/PKGBUILD` installed only `loom-sidepanels`
(`git show d94952a1:packaging/aur/loom-niri-git/PKGBUILD`, lines 416–417).
Commit `587c13e5` added the stack install, and the current HEAD PKGBUILDs
declare it:

- `packaging/aur/loom-niri-git/PKGBUILD:419-420`:
  `install -Dm755 "${srcdir}/target/release/loom-sidepanels-stack" "${pkgdir}/usr/bin/loom-sidepanels-stack"`
- `packaging/arch/PKGBUILD:410-411`: same line.
- `587c13e5` also added `loom-sidepanels/stack` to `_app_manifests`.

Until the AUR package is rebuilt from `587c13e5` or later, the installed package
cannot provide the stack binary; the working copy in `~/.local/bin` is the only
one on the system.

## Claim matrix

States are deliberately narrow. "COMPILED" means the artifact was observed on
disk with the stated version/hash; it does not mean tests were run in this
ledger. No feature below is claimed live-verified.

| Feature (commit) | Source at HEAD | COMPILED | UNIT TESTED | E2E-HEADLESS | HARDWARE VERIFIED | LIVE-SESSION VERIFIED |
|---|---|---|---|---|---|---|
| Sidepanels HiDPI buffer scale (`801bfc36`, 15:23) | Yes; `loom-sidepanels/src/main.rs:435,718` call `set_buffer_scale` | Yes, `/var/tmp/loom-verify-20261130/debug/loom-sidepanels` (15:47:50, `7810ca28…`). Not in the installed 0.2.0 (built 14:55, pre-commit) | Yes: `loom-sidepanels --lib` 71 passed; `tests::renders_background_header_and_rows` asserts `render_with_scale(260,200,None,2)` → 520x400, stride 2080, data len 520*400*4, and `render_strip_scaled(10,100,2)` → 20x200 | **Passed**: `HEADLESS-SIDEPANELS` 4/4 assertions, JUnit `tests=1 failures=0 errors=0` (isolated headless output, scale 1) | Not verified | **NOT live-verified.** Live binary is `1dcdc4a4`; the running sidepanels process exited at 15:15 and predates `801bfc36`; headless output is scale 1, so scaled appearance is not exercised |
| Sidepanels stack (`587c13e5`, 15:36) | Yes; `loom-sidepanels/stack/` present | Yes; release build `b8aa1981…` identical to `~/.local/bin`, built 15:30 | Yes: `loom-sidepanels/stack` 105 passed, 0 failed (window rules, state, config) | Not run in this ledger | Not verified | **NOT live-verified.** No stack process or scope; the autostart line was added 15:30, after session start 15:06 |
| Grid overview arrow keys (`d94952a1`, 14:51) | Yes; `src/input/mod.rs:7026-7033` plus unit assertions at `7811+` | Yes; `/usr/bin/loom-niri` (`d94952a1`) and HEAD debug build `f6aa4e12…` | Yes: `niri --lib input::tests::grid_` 6 passed, 0 failed, 837 filtered — includes `grid_and_overview_hjkl_are_hardcoded_focus_binds` (Left/Right/Up/Down) and `grid_takes_unbound_keys_from_windows_inside_it` | **Passed**: `HEADLESS-OVERVIEW-GRID` 4/4 assertions, JUnit `tests=1 failures=0 errors=0` (IPC-driven, no synthesized keys) | Not verified | **NOT live-verified.** Live binary is `1dcdc4a4` (13:18), which predates `d94952a1`; headless cases inject no key events |
| Wallpaper default scene on unnamed workspaces (`55396529`, 14:46) | Yes; ancestor of `d94952a1` | Yes; running `/usr/bin/loom-wallpaper` is built from `d94952a1` (`90d7f222…`, pid 7157) | Crate has 55 `#[test]` items; no test named for this fix was executed here | Not run in this ledger | Not verified | **Not asserted.** The daemon runs and journal shows no error, but no observation confirms the default scene was applied to an unnamed workspace |

Unit-test and headless-case artifacts for these rows are detailed in
[`source-verification-2026-11-30.md`](source-verification-2026-11-30.md)
(isolated run at HEAD `3ace3fc7`, binaries and case outputs under
`/var/tmp/loom-verify-20261130-*`).

Note on the "COMPILED" column: the HEAD debug build is `3ace3fc7-modified`
because the checkout has documentation edits; all source directories relevant
to these features are clean in `git status`.

## Blocked operations (require explicit authorization)

1. Rebuilding and restarting the compositor (`loom-niri`) from HEAD, including
   replacing the live `/var/tmp` binary or the systemd session.
2. Rebuilding/installing the AUR package (`paru -Syu --devel`, or
   `paru -S --reinstall loom-niri-git loom-sidepanels-git`) so the installed
   package matches HEAD and ships `loom-sidepanels-stack`.
3. Restarting user services/daemons (`loom-niri.service`, `loom-companion`,
   `loom-audio`, `loom-wallpaper`, `loom-sidepanels`, `loom-portal`) or
   re-running the session to pick up `autostart.kdl`/`loom-binds.kdl`.
4. KMS/HDR/VRR changes, output mode changes, or anything that re-syncs the
   connector (the live display is `DP-1 3840x2160@160.001`, scale 1.5, HDR
   hybrid reference 300).
5. Phase 4 live runs and any DRM/VT-touching validation.
6. Second-GPU scanout and real HDR colorimetry measurements.

## What this changes for validation

- Source-level and source-built-binary claims at HEAD `3ace3fc7` may be made
  (e.g. the HEAD debug builds above), provided the claim names the artifact and
  its `-modified` state.
- Live-session claims for `801bfc36`, `587c13e5`, `d94952a1`, and the
  `55396529` behaviour may **not** be made from the current session: the live
  compositor is `1dcdc4a4`, older than all four commits.
- The installed AUR package is `r4025.gd94952a-1`; it predates `801bfc36` and
  `587c13e5`, and it does not ship `loom-sidepanels-stack`. Any statement that
  "the installed desktop includes the sidepanel stack manager" is false until
  the package is rebuilt.
- The autostart and bind changes are inert in the running session (session
  start 15:06, edits 15:30); they take effect only after a restart, which is
  blocked without authorization.
