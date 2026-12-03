# Desktop fixes, CI hardening and live alignment — 2026-12-01, Machine A

Scope: the work committed between `6ed2a337` (2026-12-01 15:59) and HEAD
`b62ae887` (2026-12-01 21:23), plus the three feature commits immediately
before it (`2a763dcd`, `62ee7b12`, `64b262c5`). Levels are reported
separately; a change present in the running session is not the same as a
change observed to behave correctly.

## Repository and machine

HEAD `b62ae8871d64f9c9cb66a4601540f264480ec67a` (main). Fingerprint
`/tmp/loom-fp-A-2026-12-03.json`: cachyos-9950X3D, CachyOS rolling, kernel
`7.4.0-rc5-1-cachyos-rc`, Ryzen 9 9950X3D (32 threads), rustc
1.102.0-nightly (c82ce1563), cargo 1.102.0-nightly (ae8f06eb4). The
fingerprint records `git.dirty_count: 7` because the checkout is shared with
concurrent validation work; no binary below was selected by tree state.

## Binaries and package

| Artifact | Identity | SHA-256 |
|---|---|---|
| Installed `/usr/bin/loom-niri` | `loom-niri 26.4.0+loom.1 (b62ae887)` | `705b11b2a9720ecb04559684a734c19c96c6b3cd18505837df5c613f137401fc` |
| Installed `/usr/bin/loom` | `loom 26.4.0+loom.1` (no commit in `--version`) | `d6572ba0a7437d292cd14353a970dd3ab163c7de82e7635028142499546f1656` |
| Live compositor `/var/tmp/loom-release-target/release/loom-niri` | `loom-niri 26.4.0+loom.1 (6ed2a33)` | `4cfe4b02c3cb5e874656073c78be3f66601aa65a8b44aa8a6e82d0e3d1919b86` |

```
$ pacman -Q loom-niri-git
loom-niri-git r4045.gb62ae88-1        # built 2026-12-03 10:39:54, installed 10:47:36
```

The live session is pinned by
`~/.config/systemd/user/loom-niri.service.d/90-loom-hdr-verify.conf`
(`ExecStart=/var/tmp/loom-release-target/release/loom-niri --session`) and
has run since 2026-12-03 10:26:26 (PID 6961, `--session`). It **predates**
the six layout commits `87f88960`…`b62ae887`; `git merge-base --is-ancestor`
confirms `2a763dcd`, `62ee7b12`, `64b262c5` and `6ed2a337` are in the live
binary, while `87f88960`/`b62ae887` are not. `/usr/bin` is newer than the
session.

## Verification states

`C` COMPILED · `U` UNIT TESTED · `H` E2E-HEADLESS · `HW` HARDWARE VERIFIED ·
`L` LIVE-SESSION VERIFIED. `—` means no evidence was produced. No
E2E-headless case from `validation/cases/` was run for these commits.

## Claims matrix

| # | Claim | C | U | H | HW | L | Evidence |
|---|---|---|---|---|---|---|---|
| 1a | brightness/auto-hdr/auto-hdr-pick/doctor are `loom` subcommands; shell helpers deleted | ✓ | 20 loom-bin tests | — | — | ✓ doctor | `2a763dcd`; `src/bin/loom/main.rs:30-41,319-322`; `scripts/loom-*` absent; `/usr/bin/loom doctor` exit 0 |
| 1b | Dynamic HDR peak: `hdr_peak_luminance` in IPC; brightness clamps to EDID peak | ✓ | 7 niri-ipc tests | — | — | ✓ field served | `2a763dcd`; `niri-ipc/src/lib.rs:1828`; `src/ipc/client.rs:958`; `src/bin/loom/brightness.rs:91-99`; live query returned 1083.0 |
| 1c | doctor discovers the newest Loom socket and checks built-ins | ✓ | in 20 above | — | — | ✓ | `doctor.rs:48-90`; live run PASS "IPC responds: … (6ed2a33)" |
| 2a | scenes.json accepts empty/removed active scene; disable/unset; state re-read every second | ✓ | 59 wallpaper | — | — | — | `62ee7b12`; `loom-wallpaper/src/lib.rs:84,105-117,459`; daemon not running live |
| 2b | Wallpaper surface requests DontCare; Background layers use the full output rect | ✓ | — | — | — | present only | `62ee7b12` (`native.rs:669`), `6ed2a337` (pin `f57c8bf9`); no before/after capture retained |
| 2c | Settings/tools use Loom `load-config-file`; `NIRI_CONFIG` fallback | ✓ | 84 settings lib (+1 env pgrep) | — | — | — | `62ee7b12`; `loom-settings/src/integrations.rs:570-574`; `src/identity.rs:80-83` |
| 3a | Bar/stack use last focused window id when focus is cleared | ✓ | 74 bar | — | — | — | `64b262c5`; `loom-sidepanels/src/main.rs:75,281-285,686-690`; sidepanels not running live |
| 3b | Stack rows follow enabled panels | ✓ | 74 bar | — | — | — | `64b262c5` (commit body) |
| 3c | Struts editor is comment/brace/CRLF/float/include-safe; placement not double-counted | ✓ | 120 stack | — | — | — | `64b262c5`; `loom-sidepanels/stack/src/struts.rs:25-38,101-215,285` |
| 3d | Floating full-height card; listener reconnects | ✓ | 120 stack | — | — | — | `64b262c5`; `loom-sidepanels/src/lib.rs:437-438` |
| 4 | CI hardening: libclang discovery, Fedora shaderc, snapshot, companion tree-kill | ✓ | 20 layout/companion tests in commits | — | — | — | `882aa229`, `ebee489e`, `d96790c4`; final run success (below) |
| 5 | Randomized layout classes fixed; 41 seeds; 1M cases over five runs; 401 layout tests | ✓ | 401 layout | — | — | **not live** | `87f88960`, `6fa2cf5d`, `bf84b619`, `2f27238f`, `60572b00`, `b62ae887`; seeds file 41 `cc` lines |
| 6 | Live session `6ed2a33`; `/usr/bin b62ae887`; package r4045; HEAD b62ae887 | — | — | — | — | ✓ | `ps`, `--version`, `pacman -Q`, `git rev-parse`; SHA-256 above |

## Evidence notes

### 1. Helper port (`2a763dcd`)

Commit body records "20 loom-bin tests and 7 niri-ipc tests pass". The old
helper scripts (`scripts/loom-auto-hdr`, `-auto-hdr-pick`, `-brightness`,
`-doctor`) no longer exist; `src/bin/loom/{main,auto_hdr,auto_hdr_pick,brightness,doctor}.rs`
replace them and embed `auto-hdr.glsl`.

Live commands run now against the installed package and the live session:

```
$ loom doctor
== compositor ==
  PASS  loom-niri IPC responds: Compositor version: 26.4.0+loom.1 (6ed2a33)
== configuration ==
  PASS  config validates with loom-settingsctl
== installed tools ==
  PASS  all known Loom tools are installed
== display / HDR ==
  PASS  at least one output is connected
  INFO  out DP-1: mode=hybrid active=false ref=300.0nit
  PASS  DDC/CI monitor detected
== Loom helpers ==
  PASS  loom brightness is available
  PASS  loom auto-hdr-pick is available
  PASS  loom auto-hdr is available
0 failure(s), 2 warning(s).        # exit 0
```

```
$ /var/tmp/loom-release-target/release/loom-niri msg --json outputs | jq …
{"output":"DP-1","hdr_mode":"hybrid","hdr_peak_luminance":1083.0}
```

This verifies the running compositor serves the new field; it does not
exercise a brightness write or HDR clamping.

### 2. Settings/wallpaper/config (`62ee7b12`)

Commit body records "wallpaper 59 tests, settings lib 84 pass (one pgrep test
is environmental)". `src/identity.rs` accepts `LOOM_NIRI_CONFIG` then
`NIRI_CONFIG`; the reload path uses `msg action load-config-file` (the old
`reload-config` action does not exist).

Wallpaper visual evidence was **not** produced: the state file has
`"active": "none"`, no `loom-wallpaper` process is running, and Noctalia owns
the visible background. A single after-the-fact capture exists at
`/tmp/wallpaper-live-2026-12-03.png` (3840×2160; `(0,0)=(9,8,5)`,
`(1920,5)=(0,0,0)`, `(3839,0)=(19,25,23)`), but without a pre-fix frame it
cannot attribute the result to the DontCare/full-output change.

### 3. Sidepanels (`64b262c5`)

Commit body records "74 bar and 120 stack tests pass". The struts editor
splits code from comments, counts braces outside strings/comments, splits on
`\n` only to preserve CRLF, follows `include` lines, and preserves unrelated
lines. No `loom-sidepanels` process is running in the live session, so no
live behaviour is claimed.

### 4. Smithay Background full-output (`f57c8bf9`, pinned by `6ed2a337`)

`Cargo.toml:52,57` and `Cargo.lock:3490` both pin
`f57c8bf9d3ab1e088fa4991ef0021f79d357190b`. The fork commit message states
Background surfaces are arranged on the full output rect and their zone
subtraction skipped, leaving Bottom/Top/Overlay semantics unchanged
(`src/desktop/wayland/layer.rs`, +51/−12). The live binary contains the pin
(ancestry), but the only visual evidence is the inconclusive capture above.

### 5. CI hardening (`882aa229`…`b62ae887`)

- `882aa229`: exports `LIBCLANG_PATH` from `find /usr/lib/llvm-*/lib`, adds
  `libshaderc-devel` to Fedora deps (`.github/workflows/ci.yml:14,249-254`).
- `ebee489e`: config parse snapshot carries the new renderer field; companion
  timeout tests use a 10 s sleep against a 5 s bound.
- `d96790c4`: commands spawn in their own process group; timeout kills the
  group; test asserts a recorded grandchild is gone.
- Layout series: `87f88960`, `6fa2cf5d`, `bf84b619`, `2f27238f`, `60572b00`,
  `b62ae887`. The last commit records "41 seeds, 1M fresh release cases over
  five runs, and 401 layout tests pass"; `proptest-regressions/layout/tests.txt`
  contains exactly 41 `cc ` seed lines.

Final workflow run:

```
https://github.com/fram446742/loom-niri/actions/runs/46737175342
event workflow_dispatch · head b62ae887 · conclusion success
15 jobs: 12 success, 3 skipped (build-docs, publish-docs, publish-wiki)
```

The six layout commits are **not** in the live binary: the session runs
`6ed2a33`, built before them. They remain COMPILED + UNIT TESTED only.

## Not substantiated

- **Wallpaper before/after pixels.** No pre-fix capture is retained in the
  repo or `/tmp`; the current frame is not a controlled comparison.
- **"15 layout classes".** No committed artifact states 15. The six layout
  commits contain 16 bullet-level fixes; that is the traceable count, and
  this report does not assert 15.
- **Brightness/HDR hardware behaviour.** `doctor` only detects a DDC/CI
  monitor; no brightness write or reference-luminance change was executed.
- **`auto-hdr-pick` GUI and sidepanels visuals.** Not exercised.
- **E2E-headless.** No `validation.harness.cli run-suite` case was run for
  these commits, so the H column is empty throughout.

## Live alignment consequence

The installed package (`b62ae887`) and HEAD match; the compositor actually
running is `6ed2a33`. Therefore the CI/randomized-layout fixes and the
sizing-sync fix become live only after the pinned `/var/tmp` build is
rebuilt and the session restarted. No live claim is made for them.

## Post-restart verification — 2026-12-03 11:21

The drop-in was moved to `90-loom-hdr-verify.conf.bak-20261203`, the user
manager reloaded, and the session restarted onto the packaged binary. The
restart was executed by the transient unit `loom-restart-verify`, which wrote
`/tmp/loom-post-restart-evidence.txt`.

| Check | Observed |
|---|---|
| Live compositor | pid 216757, `/usr/bin/loom-niri --session`, `niri 26.4.0+loom.1 (b62ae887)`, ActiveEnter `2026-12-03 11:21:51`, socket `loom-niri.wayland-1.216757.sock` |
| ExecStart | `loom-niri --session` (bare name resolves to `/usr/bin/loom-niri`); drop-in absent |
| Package | `loom-niri-git r4045.gb62ae88-1`, `loom-sidepanels-git r4045.gb62ae88-1` |
| Clipboard | Wayland→X11 and X11→Wayland both delivered clipboard and primary text on the new session (GTK4 probe, unique app ids; X11 leg lists TIMESTAMP/UTF8_STRING/COMPOUND_TEXT/TEXT/STRING) |
| Layers | Top: `loom-sidepanels`; Background: `loom-wallpaper`, `noctalia-wallpaper`; Bottom: Noctalia desktop widgets |
| `loom doctor` | 0 failures, 2 warnings (`no portals.conf`; DDC/CI present) |
| HDR IPC | `hdr_mode hybrid`, `hdr_active false`, `hdr_peak_luminance 1083.0`, reference 300 |

The six layout commits are therefore **LIVE** at `b62ae887` from this point
on, for the process-level checks above. Visual sidepanels/wallpaper behaviour
was not captured in a controlled before/after and stays unclaimed.

**Restart hygiene defect (not fixed):** four scopes created by the previous
session survived the compositor restart — `app-niri-loom\x2daudio-7163`,
`app-niri-noctalia-7156`, `app-niri-nsticky-7196` and the companion wrapper
`app-niri-sh-7209` — leaving duplicate audio and companion processes until
they were stopped manually. `nsticky` was restarted and one companion remains
(pid 216990; `loomctl status` answers). The compositor does not stop its
`app-niri-*` scopes when it exits, so a session restart leaves stale daemons
behind. This is a code-level follow-up, not a configuration deviation.
