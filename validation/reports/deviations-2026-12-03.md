# User-level deviation ledger — 2026-12-03

Machine A (`cachyos-9950X3D`, CachyOS rolling, kernel
`7.4.0-rc5-1-cachyos-rc`, AMD Ryzen 9 9950X3D). Repo
`/home/franc/Projects/better-niri/better-niri`, branch `main`, HEAD
`a83abd48dfdaf91280aa342f83c4ae03fb2fb5a5` (`docs(validation): register
December deviations and desktop-fix evidence`, 2026-12-03 11:09:04). That
commit is docs-only over the last compositor commit
`b62ae8871d64f9c9cb66a4601540f264480ec67a`; the compositor source level is
still `b62ae887`, which is what `/usr/bin/loom-niri` was built from.

Sections 1, 2.2 and 4 were updated after the 11:21 restart of the live
session; the original ledger rows are otherwise unchanged.

All sizes, mtimes and SHA-256 values below were observed in this session with
`stat`/`sha256sum` under the current live user `franc`. No file under
`~/.config` was modified to produce this report. The light fingerprint captured
for this run is `/tmp/loom-fp-A-2026-12-03.json`
(`generated_at 2026-12-03T10:05:05Z`, `NIRI_SOCKET` null in the harness shell,
`WAYLAND_DISPLAY=wayland-1`).

This report extends, and does not replace:

- `baseline-deviations-2026-11-30.md` — config/install deviations up to 11-30.
- `clipboard-2026-11-30.md` — agent-seat / clipboard-manager deviations.
- `source-verification-2026-11-30.md` — source-level verification at HEAD.

## 1. Binary and package alignment

State is kept separate per artefact: **running**, **installed**, **packaged**,
**source**.

| Artefact | Identity | Version / commit | Size | mtime | SHA-256 | State |
|---|---|---|---|---|---|---|
| Live compositor | pid 216757 (`MainPID`, owns `/run/user/1000/loom-niri.wayland-1.216757.sock`), `/usr/bin/loom-niri --session` | `26.4.0+loom.1 (b62ae887)` | 38152280 | 2026-12-03 10:47:34 | `705b11b2a9720ecb04559684a734c19c96c6b3cd18505837df5c613f137401fc` | **running**; `ActiveEnterTimestamp` 2026-12-03 11:21:51 CET |
| Previous live compositor (same session, before restart) | pids 6961/7188, `/var/tmp/loom-release-target/release/loom-niri --session` | `26.4.0+loom.1 (6ed2a33)` | 38093824 | 2026-12-01 16:02:57 | `4cfe4b02c3cb5e874656073c78be3f66601aa65a8b44aa8a6e82d0e3d1919b86` | **stopped** 2026-12-03 11:21; socket `…1.6961.sock` gone |
| `niri` binary in the old build dir | `/var/tmp/loom-release-target/release/niri` | `26.4.0+loom.1 (6ed2a33)` | 38091912 | 2026-12-01 16:02:57 | `175dedeea51c5b4d7717614d3a00820d51d0fb9658204a25ec3ebeba5db072eb` | installed artefact, not running |
| System compositor | `/usr/bin/loom-niri` | `26.4.0+loom.1 (b62ae887)` | 38152280 | 2026-12-03 10:47:34 | `705b11b2a9720ecb04559684a734c19c96c6b3cd18505837df5c613f137401fc` | **installed and running** (pid 216757) |
| Upstream niri | `/usr/bin/niri` | `26.04 (8ed0da4)` | 25594336 | 2026-04-25 21:55:26 | `389f6d1ee656d006d1759c7088e3ba2f6c0129747d8c3dfea4baaac3cd72e6a9` | installed, not running |
| Package: compositor | `loom-niri-git` | `r4045.gb62ae88-1` (provides `loom-niri=r4045.gb62ae88`) | — | — | — | **packaged** |
| Package: sidepanels | `loom-sidepanels-git` | `r4045.gb62ae88-1` | — | — | — | packaged |
| Package: upstream niri | `niri` | `26.04-1.1` | — | — | — | packaged |
| `loom` CLI | `/usr/bin/loom` | `26.4.0+loom.1` | 752784 | 2026-12-03 10:47:35 | `d6572ba0a7437d292cd14353a970dd3ab163c7de82e7635028142499546f1656` | installed |
| Sidepanel stack (packaged) | `/usr/bin/loom-sidepanels-stack` (owned by `loom-sidepanels-git r4045.gb62ae88-1`) | no `--version` flag | 3562728 | 2026-12-03 10:47:35 | `921acb67e0778602c19ade3115dc819b699a64ad9cbc1900d0ed4cabdda649e5` | installed |
| Sidepanel stack (shadowing) | `~/.local/bin/loom-sidepanels-stack` (first on `PATH`) | commit **unverified**; embeds `niri-ipc/src/socket.rs` from this working tree | 3568528 | 2026-12-01 15:06:52 | `96256518775aa4113d21db3004545b5b04b6315a5e61229fb23879619af27bc2` | **running when invoked** |
| Source | `git HEAD` | `a83abd48`, docs-only on top of compositor `b62ae887`, branch `main`, dirty (docs and validation reports) | — | — | — | source |

**Alignment result (post-restart).** Live, `/usr/bin`, package and the
compositor source level now agree: pid 216757 runs `/usr/bin/loom-niri`
`26.4.0+loom.1 (b62ae887)`, hash `705b11b2…`; `loom-niri-git` is
`r4045.gb62ae88-1`; the last compositor commit is `b62ae887`. The restart at
11:21:51 closed the 9-commit gap recorded earlier (the 10:26 session ran the
`6ed2a33` `/var/tmp` build). HEAD `a83abd48` only adds validation documents, so
it does not move the binary/source alignment off `b62ae887`.

**Previous finding, now superseded.** Before 11:21 the live compositor was 9
commits behind (`6ed2a33`) while `/usr/bin` and `pacman` were at `b62ae88`;
that is why this report originally classified all post-`6ed2a33` fixes as
source-only. After the restart the six layout/tab-group fixes and the companion
timeout fix are live (see §4).

`~/.local/bin/loom-sidepanels-stack` differs from the packaged binary (size and
hash) and has no version string; its commit cannot be established from the
artefact. It shadows `/usr/bin/loom-sidepanels-stack` because `~/.local/bin`
precedes `/usr/bin` on `PATH`.

## 2. Mutation ledger

Everything below changed at or after 2026-11-29. `rollback` names an existing
file that restores the previous content, or says explicitly that none exists.
Backups are included as rows so their own hashes are registered.

### 2.1 Compositor configuration (`~/.config/loom-niri`)

| Path | Change (observed) | Size | mtime | SHA-256 | Rollback |
|---|---|---|---|---|---|
| `cfg/keybinds.kdl` | brightness binds now `loom brightness up` / `loom brightness down` instead of direct `loom-brightness` invocation | 13977 | 2026-12-01 13:45:01 | `e24c8bb3b395e21a8372dad125046f330e5131e28cdb10583102463be80894db` | `cfg/keybinds.kdl.20261201-134457.bak` (`e07901598c5e9c8050154438d228b80851cfb29fca7fd333b8ebf1ddbd1f2bac`) |
| `cfg/layout.kdl` | managed strut `right 0` → `right 10` | 1322 | 2026-12-01 15:45:14 | `d9db82e2dc5ee861c3d41b3f1c9046b339744344655830c0ffd9f682d69e8a3e` | `cfg/layout.kdl.bak-20261201-143013` (`eb43ce8a776cc3613d1f26c62146f8b8ddc59ebace1042c2e85d41ff38781ee4`); `cfg/layout.kdl.loom-sidepanels-stack.bak` is byte-identical to it |
| `cfg/misc.kdl` | added `agent { hide-seat-from "xwayland-satellite" "vicinae-server" "vicinae-data-control-server" "noctalia" }` | 1427 | 2026-11-30 18:35:25 | `3418b37e9325815623440495af89ef5af615f4ce9012aa0b99a56c59da37f381` | `cfg/misc.kdl.bak-20261130-181948` (`f9d73c9d0b4338c015f92f43aebca21946176320d140b9367c8b95f5079c6cd6`) |
| `cfg/autostart.kdl` | removed both `wl-paste --watch cliphist store` lines; comment left in place | 2155 | 2026-11-30 18:39:58 | `9df6eb26997cf6f1fe12923769388095b7bac2e173d23da7b11be5bc4d01117a` | `cfg/autostart.kdl.bak-20261130-182949` (`b30d33335e164d6aac337ddfd5e411b8f4ce20346521c5d14e3c87ad057063df`) |
| `cfg/display.kdl` | added `hdr mode="hybrid" { reference-luminance 300 }` on `output "DP-1"` | 923 | 2026-12-01 13:56:59 | `769390051110630e9629bc92efcb49a78e2ac3a20dbbb5d0bca9d27c9f8fa028` | `cfg/display.kdl.bak-20261128-144443` (`ed20ddd6646dfaddabeaa80a4b40a5ca6f7488abd72ad2b88694ccef4391145b`) |
| `cfg/loom-binds.kdl` | added five `loom-sidepanels-stack` binds (`Mod+Ctrl+Alt+S/A/C/F/R`) | 2362 | 2026-11-30 15:30:54 | `80b75676b324eb328b937f504696ba2449850d3e1ca41516008982132c27198c` | `cfg/loom-binds.kdl.bak-20261130-153054` (`62a95a29d15f0ff43280863cb53efa856d6f4896e022b1073988553fa23fef72`) |
| `config.kdl` | re-written include/bind layout (11-30) | 475 | 2026-11-30 12:43:40 | `98142e5818c9ba576fc21d32199738a2e22e479d82e592fa6d9237b2db004d29` | **no backup** |
| `cfg/loom.kdl` | Loom feature block (grid overview, magnifier, gestures, cursor, shaders) | 1664 | 2026-11-30 11:46:43 | `33c1456c25521055e7ef3f04525ef83c07ae4d004a4a17ef4ddabeeec9734857` | **no backup** |
| `cfg/auto-hdr.kdl` | generated per-app shader rule for `so.stencil.tern` | 215 | 2026-11-30 12:52:14 | `33a40715abcd83143626b6421f76e274ec5e74484afc9820d3cbb1ca0cbf68ff` | **no backup**; regenerable only through the removed `loom-auto-hdr-pick` (see §2.3) |
| `shaders/auto-hdr-16358cdf6cf77f92.glsl` | generated Auto-HDR shader | 2025 | 2026-11-30 12:52:14 | `c2b56692fc66b71c556ae342d163148a20c72a15e7026b9d9ef193883dc1ef5a` | **no backup**; shader source is not reproducible from repo |

Additional backup rows (pre-existing or intermediate, hashed for the record):

| Path | Size | mtime | SHA-256 |
|---|---|---|---|
| `cfg/autostart.kdl.bak-20261130-144221` | 1824 | 2026-11-30 14:42:21 | `a5d248e92ed678cfdf91061d61d5b663bed07734bbcb7f0f0adad36cd8f90bba` |
| `cfg/autostart.kdl.bak-20261130-144932` | 2103 | 2026-11-30 14:49:32 | `724da5e52a33e027ab7a07dce45f712abccf93e8dc12f7665a7554db86e92a17` |
| `cfg/autostart.kdl.bak-20261130-153054` | 2203 | 2026-11-30 15:30:54 | `44db3f771b6d00da977de1dc1a5d37a383cbb88af2c088b4a40b339593036725` |
| `cfg/loom-binds.kdl.bak-20261130-153054` | 1644 | 2026-11-30 15:30:54 | `62a95a29d15f0ff43280863cb53efa856d6f4896e022b1073988553fa23fef72` |
| `cfg/keybinds.kdl.backup-2026-09-14` | 13719 | 2026-09-14 15:39:58 | `5062fb400ef9262844ffc7a9734b663393d3c81496276d93d64a0da181abc9da` |
| `cfg/layout.kdl.backup-2026-09-14` | 1125 | 2026-09-14 15:27:07 | `352befac801722f92ef128aeffb1d39a32361f7e37b6a0355c69d347d07bee8f` |
| `cfg/rules.kdl.backup-2026-09-14` | 5037 | 2026-09-14 15:39:58 | `10915f3cb6130d1b5ceb30998bc4cc2fa1e1e5e644f1460e539fb356b704ed92` |

Unchanged config files present in the same directory, hashed to bound the
ledger: `cfg/input.kdl` `b983e084…` (2026-06-29), `cfg/animation.kdl`
`38ecec4f…` (2026-06-29), `cfg/rules.kdl` `b4893d9e…` (2026-09-14).

### 2.2 Systemd user units

| Path / unit | Change | Size | mtime | SHA-256 | Rollback |
|---|---|---|---|---|---|
| `~/.config/systemd/user/loom-niri.service.d/90-loom-hdr-verify.conf` | **removed (moved) 2026-12-03 ~11:21**; it pinned `ExecStart=` to the stale `/var/tmp/loom-release-target/release/loom-niri --session` | — | — | — | **gone**; restore by copying `90-loom-hdr-verify.conf.bak-20261203` back and running `systemctl --user daemon-reload` |
| `~/.config/systemd/user/loom-niri.service.d/90-loom-hdr-verify.conf.bak-20261203` | the old drop-in, preserved as backup (same bytes as the removed file) | 88 | 2026-11-29 23:53:19 | `441462e6841b6abd3416d38ba0bfdb01b4d12c2ee25bbae9a1b781690b65f88c` | — |
| `xwayland-satellite.service` | disabled (`systemctl --user is-enabled` → `disabled`, inactive/dead); unit itself is the system file `/usr/lib/systemd/user/xwayland-satellite.service`, unmodified | — | 2026-09-29 23:03 (unit) | — | `systemctl --user enable --now xwayland-satellite.service` |

After `daemon-reload`, the effective `ExecStart` is the packaged default
`ExecStart=loom-niri --session` from `/usr/lib/systemd/user/loom-niri.service`;
the bare name resolves to `/usr/bin/loom-niri` on the session manager's
`PATH`. `systemctl --user show loom-niri.service -p ExecStart` reports
`path=loom-niri ; argv[]=loom-niri --session`. Reason recorded: the packaged
`/usr/bin/loom-niri` is now the current build, so the `/var/tmp` pin was stale.


`~/.config/systemd/user/loom-niri.service` does not exist (no user override
besides the drop-in). `loom-niri.service.wants/` contains only symlinks
(`vicinae.service` → `/usr/lib/systemd/user/vicinae.service`).

### 2.3 Helper binaries (`~/.local/bin`)

| Path | Change | Size | mtime | SHA-256 | Rollback |
|---|---|---|---|---|---|
| `loom-sidepanels-stack` | locally built copy shadowing the packaged binary | 3568528 | 2026-12-01 15:06:52 | `96256518775aa4113d21db3004545b5b04b6315a5e61229fb23879619af27bc2` | **no backup of this exact build**; reinstall/link `/usr/bin/loom-sidepanels-stack` (`921acb67…`) |
| `loom-brightness` | **removed**; replaced by `loom brightness` | — | — | absent | `loom-brightness.bak-20261201-142112` (3703, `755`) and `loom-brightness.20261201-134443.bak` (2254, `755`) |
| `loom-doctor` | **removed**; replaced by `loom doctor` | — | — | absent | `loom-doctor.bak-20261201-142112` (6149, `755`) and `loom-doctor.bak-20261201-135711` (5822, `755`) |
| `loom-auto-hdr` | **removed** | — | — | absent | `loom-auto-hdr.bak-20261201-142112` (643, `755`) |
| `loom-auto-hdr-pick` | **removed** | — | — | absent | `loom-auto-hdr-pick.bak-20261201-142112` (3518, `755`) |

For the four removed scripts the `.bak-*` copies are the only rollback; their
mtime is 2026-12-01 13:57–14:06. Removing `loom-auto-hdr-pick` is why
`cfg/auto-hdr.kdl` and its shader are not regenerable.

### 2.4 Sidepanel stack configuration (`~/.config/loom-sidepanels-stack`)

| Path | Change | Size | mtime | SHA-256 | Rollback |
|---|---|---|---|---|---|
| `config.toml` | active profile/config for the floating stacks | 2913 | 2026-12-01 14:27:47 | `1f1e3719b6154b6095589323d9bd33b2d840c3115986a849194a6e955c4f314e` | `config.toml.bak-20261201-142454` (2913, `1f1e3719…`, byte-identical) |
| `config.toml.bak-20261201-142421` | intermediate | 2913 | 2026-12-01 14:01:24 | `1f1e3719b6154b6095589323d9bd33b2d840c3115986a849194a6e955c4f314e` | — |
| `config.toml.bak-20261201-140124` | intermediate | 2790 | 2026-12-01 13:57:14 | `92dcc13b9ddf8a2ef225dae84e48203ff12a9dcfa15fb85d62572001aa3f26f4` | — |
| `config.toml.bak-20261201-135714` | oldest in series | 2609 | 2026-11-30 15:31:05 | `11a47179e90dc7f433b8c17efbebbe92401a616fa3265097eb30811381fc46d7` | — |

`config.toml` is byte-identical to the two newest backups, so the final
14:27 edit produced no content change relative to the 14:01 state (mtime-only
mutation).

### 2.5 Runtime state (`~/.local/state`)

| Path | Content / meaning | Size | mtime | SHA-256 | Rollback |
|---|---|---|---|---|---|
| `loom-sidepanels/state.json` | `{}` — no saved stack state | 2 | 2026-12-03 10:26:28 | `44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a` | **no backup** (empty state; safe to delete) |
| `loom-wallpaper/scenes.json` | `"active": "none"`, default image `~/Pictures/Wallpapers/png/moon.png` | 152 | 2026-12-01 13:30:53 | `803f155fa01835b9c21db41b38d5cfa93bc9e8c113a4ca5e24dd2402d8d521ff` | `scenes.json.bak-1796128253347` (`5784a8d2…`, active `"default"`) |
| `loom-wallpaper/scenes.json.bak-1796128253347` | previous active scene | 155 | 2026-12-01 13:30:53 | `5784a8d21cf58f068d68a43b7cc7f516833f25b0d94cacb74a127bd3e799c701` | — |
| `loom-wallpaper/scenes.json.bak-1796132807996764612` | intermediate (already `none`) | 152 | 2026-12-01 13:30:53 | `803f155fa01835b9c21db41b38d5cfa93bc9e8c113a4ca5e24dd2402d8d521ff` | — |
| `loom/auto-hdr.json` | Auto-HDR registry: `so.stencil.tern` → generated shader, reference 400.0 | 138 | 2026-11-30 12:52:14 | `8bab9c7cb955b88460391b1e8ca4855ebc2f52c9167b4001a1891d00927e019c` | **no backup** |

No other Loom-named state directories exist under `~/.local/state`
(`loom`, `loom-sidepanels`, `loom-wallpaper` are the complete set; other
entries such as `loom-companion`, `loom-shot` are application runtime dirs not
touched by this deviation set and are outside this ledger).

### 2.6 Restart hygiene — stale `app-niri-*` scopes (defect, not a config choice)

The pre-restart session (pid 6961, started 10:26:26) exited at ~11:21 without
stopping the transient scopes it had created. The following scopes from the old
session were stopped manually after the restart and are now absent
(`systemctl --user status` → "could not be found"):

- `app-niri-loom\x2daudio-7163.scope`
- `app-niri-noctalia-7156.scope`
- `app-niri-nsticky-7196.scope`

`nsticky` was then restarted as the transient unit
`app-niri-nsticky-manual.service` (`[systemd-run] /usr/bin/nsticky`), active
since 2026-12-03 11:24:01, MainPID 224479.

**Defect:** the compositor does not stop its `app-niri-*` scopes on exit, so
scopes leak across session restarts. The cleanup is manual and was incomplete:
`app-niri-sh-7209.scope` (loom-companion wrapper, Ppid 1297, started
2026-12-03 10:26:28) was **also still active** after the restart and was
stopped at 11:26; only the new companion remains (pid 216990, `loomctl status`
reports it). This is tracked as restart hygiene, not as a user configuration
deviation: no user config file selects this behavior.

## 3. Discrepancies found while verifying

1. **Layout strut value.** The assignment context said `struts { right 410 }`;
   the observed `cfg/layout.kdl` contains `right 10` (backup: `right 0`).
   The ledger records the observed value. If 410 was intended, that intent was
   never written to this file.
2. **Drop-in date.** The `90-loom-hdr-verify.conf` drop-in was dated
   2026-11-29 23:53, not 2026-12-01 as implied by the change list. It was moved
   to `.bak-20261203` at ~11:21 on 2026-12-03.
3. **misc.kdl seat list.** Four clients are hidden, not three: `vicinae-server`
   *and* `vicinae-data-control-server` in addition to `xwayland-satellite` and
   `noctalia`.
4. **`keybinds.kdl` backup mtime.** `cfg/keybinds.kdl.20261201-134457.bak` has
   mtime 2026-11-30 12:31 despite its 2026-12-01 filename; content is the
   pre-`loom brightness` bind (see §2.1), so it is still a valid rollback.
5. **Live binary lag, resolved.** Until 11:21 the live compositor was 9 commits
   behind (`6ed2a33`) and predated the package install (§1). The restart at
   11:21:51 moved live onto `/usr/bin/loom-niri` `b62ae887`, so the gap is
   closed; the earlier finding is retained as history, not as current state.
6. **Local sidepanel-stack binary has no verifiable commit** and differs from
   the packaged `r4045.gb62ae88` binary.
7. **HEAD is not `b62ae887`.** Observed HEAD is
   `a83abd48` (`docs(validation): register December deviations and desktop-fix
   evidence`), one docs-only commit after `b62ae887`. The compositor/binary
   level is still `b62ae887`.
8. **Restart hygiene is incomplete.** Three stale scopes were stopped after the
   restart, and `app-niri-sh-7209.scope` (loom-companion wrapper, started
   10:26:28) was stopped at 11:26; one companion (pid 216990) remains; see §2.6.

## 4. What is source-only vs live

**Live (observed at `b62ae887`).** pid 216757 runs `/usr/bin/loom-niri`
`26.4.0+loom.1 (b62ae887)` (hash `705b11b2…`) from the packaged unit
`ExecStart=loom-niri --session`, socket
`/run/user/1000/loom-niri.wayland-1.216757.sock`, `ActiveEnterTimestamp`
2026-12-03 11:21:51. This is the same commit as `loom-niri-git
r4045.gb62ae88-1` and the last compositor commit. The six layout/tab-group
fixes (`2f27238f`, `60572b00`, `b62ae887`, `bf84b619`, `6fa2cf5d`,
`87f88960`) and the companion timeout fix (`d96790c4`) are therefore **present
in the running compositor**. Disabling `xwayland-satellite.service` is live
state (`disabled`/`inactive`). The on-disk config in §2.1 predates the 11:21
start, so this session started from exactly those files.

**Source-only (not compositor code in the running binary).** HEAD `a83abd48`
is a docs/validation commit only; it contains no compositor change beyond
`b62ae887`. Any claim about the packaged `/usr/bin/loom-sidepanels-stack`
binary remains unexercised, because the running helper is the unversioned
local build in `~/.local/bin` (§1). CI changes (`882aa229`, `ebee489e`) affect
no runtime behaviour.

**Not "live" merely because the binary is current.** Presence of the layout
fixes in the running binary is a build-level fact; behaviour of those fixes was
not re-tested in this session, and the randomized/proptest evidence remains the
repository test suite's claim at `b62ae887`.

**Unverified.** The commit of `~/.local/bin/loom-sidepanels-stack`; whether
`loom brightness` (the installed `loom` CLI, `d6572ba0…`) produces the same
DDC/software brightness behavior as the removed script — only the bind text
was verified, not a key press; HDR behavior of the `hybrid` output mode added
on 12-01 (no live HDR observation was made); and full cleanup of pre-restart
scopes (§2.6).

## 5. Verification commands used

```sh
stat -c '%n|%s|%y|%a' <path>; sha256sum <path>
find ~/.config/loom-niri ~/.config/loom-sidepanels-stack ~/.local/bin \
     ~/.local/state ~/.config/systemd/user -newermt '2026-11-29' -type f
pgrep -a -x loom-niri; readlink -f /proc/<pid>/exe
/usr/bin/loom-niri --version; sha256sum /usr/bin/loom-niri
systemctl --user show loom-niri.service \
  -p ActiveEnterTimestamp -p ExecStart -p MainPID -p ActiveState
systemctl --user cat loom-niri.service
systemctl --user list-units 'app-niri*' --all --no-pager
ls -la /run/user/$(id -u)/*loom-niri*
pacman -Qi loom-niri-git loom-sidepanels-git niri; pacman -Qo <binary>
git rev-parse HEAD; git log --oneline -3
git merge-base --is-ancestor b62ae887 HEAD; git rev-list --count b62ae887..HEAD
python3 validation/harness/fingerprint.py --machine A --light \
  --out /tmp/loom-fp-A-2026-12-03.json
```

## 6. Addendum after the source audit (HEAD `e953ea4d`, same day)

The audit that produced commits `d1026ca0..e953ea4d` (65 commits after
`b62ae887`, including the earlier 11:09 docs commit) changed compositor and
tool code again. `b62ae887` remains the last commit the live session and
`/usr/bin` were built from; the restart at 11:21 predates this range, so every
fix below is **source-level only** until a rebuild plus an authorized restart.

| Artefact | State at this addendum |
|---|---|
| Live compositor | pid 216757, `26.4.0+loom.1 (b62ae887)`, unchanged by this audit |
| `/usr/bin/loom-niri` | `b62ae887`, unchanged |
| Package `loom-niri-git` / `loom-sidepanels-git` | `r4045.gb62ae88-1`; not rebuilt, so the installed package does not contain the stack-manager packaging change from `0a13391f` |
| `~/.local/bin/loom-sidepanels-stack` | still present, still shadows `/usr/bin`; commit still unverified |
| Source HEAD | `e953ea4d`, branch `main`, clean except the uncommitted `docs/*.md` files below |

Changes in this range, with the state they reach:

- `COMPILED` + `UNIT TESTED`: config/IPC validation, D-Bus lock-screen and
  ownership guards, HDR format fallbacks and colour-management advertisement,
  tab-group/overview layout fixes, agent-seat takeover and lock gating,
  settings catalog/arrange and JSON editor, validation harness guards,
  molded links, and the minimal/KDE companion test fixes. Evidence:
  `cargo test --workspace` (exit 0), `cargo test -p niri
  --no-default-features` (exit 0), `cargo check -p niri --features kde`
  (exit 0), `cargo fmt --check` and `cargo clippy` (exit 0), plus the harness
  selftest 27/27 and smoke suite 10 passed / 2 skipped.
- `HARDWARE VERIFIED`: none for this range. No compositor restart, DRM/HDR
  probe, live picker, portal screencast or sidepanel layout run was performed
  during the audit.
- Packaging: both PKGBUILDs now build and install `loom-sidepanels-stack`
  from its own workspace, but no package was rebuilt or installed (requires
  authorization).

Uncommitted at the time of writing: `docs/ARCHITECTURE.md`, `docs/AUDIT.md`,
`docs/ECOSYSTEM.md`, `docs/FEATURES.md`, `docs/MODULES.md` and
`docs/AUDIT_2026-11-27.md`. They were left untouched by the audit commits on
purpose.
