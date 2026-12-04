# Loom executable ecosystem audit — 2026-12-04

Repository: `/home/franc/Projects/better-niri/better-niri`  
HEAD at audit start: `623a4471dc`; fixes committed as `4dd9f325f1`  
Machine: `cachyos-9950X3D`, Linux `7.4.0-rc5-2-cachyos-rc`  
All tests used temporary XDG/HOME/socket paths; no live compositor, production
config, service or package installation was modified.

## Component inventory

| Executable | Source | Role | Lifecycle / interface | Consumers | Verification |
| --- | --- | --- | --- | --- | --- |
| `loom-niri` / `niri` | root | Compositor | systemd `loom-niri.service`, Wayland, `$NIRI_SOCKET` IPC | all compositor clients | root workspace tests, headless gates |
| `loomctl` | `src/bin/loomctl` | Global dispatcher, doctor, HDR/brightness helpers | one-shot; discovers installed tools or cargo fallback | users, keybinds | 22 unit tests, smoke commands |
| `loom-companion-daemon` | `loom-companion/companion-daemon` | Automation/parking/idle/rotate/screencast socket daemon | user unit `loom-companion.service`; `$XDG_RUNTIME_DIR/loom-companion.sock` (0600) | session, Settings, Noctalia | 246 workspace tests; process/protocol test; CLI E2E |
| `loom-companion` | `loom-companion/loom-companion` | Companion IPC CLI | one-shot/client; same socket | session, Settings, widgets | workspace tests, live daemon E2E |
| `loom-portal` | `loom-portal` | Standalone XDG portal backend | user unit + D-Bus activation; `org.freedesktop.impl.portal.desktop.loom` | xdg-desktop-portal | 52 tests incl. private bus; argument tests |
| `loom-portal-picker` | `loom-portal` | Layer-shell region/output picker | one-shot; Wayland + `NIRI_SOCKET` | loom-portal | 52 tests; argument tests |
| `loom-monitor` | `loom-monitor` | Output profiles/rules | one-shot, `watch`; niri IPC | Settings, session | workspace tests; CLI failure checks |
| `loom-session` | `loom-session` | Context capture/restore | one-shot; niri + companion + hooks | Settings, keybinds | 60 tests |
| `loom-shot` | `loom-shot` | Screenshot/annotation/recording | one-shot UI/CLI | users, compositor UI | workspace tests |
| `loom-wallpaper` | `loom-wallpaper` | Scene/wallpaper renderer | one-shot; `apply` starts worker; `watch` foreground | Settings, session | 98 tests; unknown-option regression |
| `loom-settings` | `loom-settings` | GTK4 Settings | long-lived GUI; reads niri KDL and tool state | users | 140 tests incl. headless pages |
| `loom-settingsctl` | `loom-settings` | Settings/integration CLI | one-shot; reads/writes config, invokes tools | scripts, users | 115 lib tests; CLI argument tests |
| `loom-audio` | `loom-audio` | PipeWire routing/rules | one-shot, `watch`; state JSON | Settings, session | workspace tests |
| `loom-sidepanels` | `loom-sidepanels` | Layer-shell panel daemon | long-lived; Wayland + JSON config | users | workspace tests |
| `loom-sidepanels-stack` | `loom-sidepanels/stack` | Floating panel stack manager | one-shot/listen daemon; TOML config | users | 133 tests |
| `loom-tui` | `loom-tui` | Terminal dashboard | long-lived; loom-state/niri IPC | users | 7 tests; argument regression |

Supporting non-production artifacts: `validation/harness` (27/27 self-tests),
`scripts/pending-checks/*` (manual), `packaging/scripts/*`,
`loom-portal/scripts/*` (installer/smoke), Noctalia Luau widgets, completions.

## Activation and integration graph

```mermaid
flowchart LR
  session[loom-niri-session] --> niri[loom-niri]
  niri -->|NIRI_SOCKET| monitor[loom-monitor]
  niri -->|NIRI_SOCKET| sessionc[loom-session]
  niri -->|NIRI_SOCKET| wallpaper[loom-wallpaper]
  niri -->|NIRI_SOCKET| sidepanels[loom-sidepanels]
  niri -->|NIRI_SOCKET| shot[loom-shot]
  niri -->|NIRI_SOCKET| tui[loom-tui]
  niri -->|D-Bus in-process| portal_builtin[desktop.loom-niri portal]
  companion[loom-companion-daemon] -->|loom-companion.sock| sessionc
  companion -->|loom-companion.sock| settings[loom-settings]
  companion -->|niri IPC + user hooks| niri
  portal[loom-portal] -->|desktop.loom D-Bus| portal_builtin
  portal --> picker[loom-portal-picker]
  settings -->|CLI commands| monitor
  settings -->|CLI commands| sessionc
  settings -->|CLI commands| wallpaper
  settings -->|CLI commands| audio[loom-audio]
  settings -->|CLI commands| companion
  settings -->|CLI commands| sidepanels
  settings -->|CLI commands| portal
  settings -->|systemctl --user| companion
  settings -->|systemctl --user| portal
  sessionc -->|CLI| audio
  sessionc -->|CLI| wallpaper
  sessionc -->|CLI| companion
```

Ownership: compositor owns Wayland/niri state; companion owns automation,
parking and its Unix socket; standalone portal owns `desktop.loom` and forwards
capture to the compositor's `desktop.loom-niri`; session owns context JSON and
runs hooks; each companion app owns its own JSON/TOML store. Settings is a
client only and delegates rather than duplicating state.

## Defects fixed

- **Binary contract split** — dispatcher `loom` → `loomctl`; companion CLI
  `loomctl` → `loom-companion`; daemon `loom-companion` →
  `loom-companion-daemon`. All consumers, completions, validation, units and
  packaging were migrated; the packaged companion unit starts the daemon and
  installs distinct files.
- **Silent argument acceptance** — `loom-portal` started the backend on any
  unknown argument; `loom-portal-picker` ignored unknown/extra arguments and
  tried to connect to Wayland; `loom-tui` ignored unknown arguments and entered
  raw mode; `loom-wallpaper` ignored trailing options; `loom-settings` ignored
  unknown arguments and opened GTK; `loom-settingsctl` ignored extra arguments
  on `integrations`, `overview`, `portal`, `noctalia` and no-argument commands.
  All now validate before side effects and return a usage error.
- **Settings tool inventory** — only 6 of 9 shipped tools were reported; added
  `loom-shot`, `loom-portal` and `loom-tui` with labels, override variables and
  probe fixtures.
- **Integration flag ordering** — documented global flags before an integration
  section (`--dry-run displays list`) previously failed; sections are now found
  after global flags.
- Added regression tests for each corrected argument path and an isolated
  daemon protocol test.

## Verification matrix

| Layer | Scope | Result |
| --- | --- | --- |
| Static/format/clippy | `scripts/test-all.sh` full: root fmt/tests/minimal/clippy, feature checks, every companion workspace, completions, packaging, Noctalia | **52 PASS, 0 FAIL, 1 SKIP** (external nsticky checkout absent) |
| Unit/component | companion 246; portal 52; settings 140; session 60; wallpaper 98; sidepanels-stack 133; TUI 7 | pass |
| Process/CLI | companion daemon + CLI on private socket (`status`, `call system ping`); restart over stale socket; invalid-argument tests for portal/picker/TUI/wallpaper/settings/settingsctl | pass |
| D-Bus | portal private-bus suite (registration, sessions, picker, cancellation) | pass |
| Harness | `python3 -m validation.harness.selftest` 27/27; smoke suite 10 pass, 2 expected skips; schema-check ok; `junit.xml` + `results.json` at `/tmp/loom-smoke-audit` | pass |
| Packaging | temporary local-source build of canonical AUR recipe: 14 packages, 204 s; inspected `loom-companion-git`, `loom-portal-git`, `loom-settings-git`, `loom-niri-git`, `loom-desktop-git` | pass with notes |

## Packaged artifacts and fingerprints

Built from the worktree content at `4dd9f325` with a temporary local source
tarball (canonical package functions, `pkgver`/source substituted because the
tree is uncommitted and must not be pushed for this audit).

| Binary | Package | SHA-256 (debug) | Version |
| --- | --- | --- | --- |
| `loomctl` | `loom-desktop-git` | `ee0ead3462435443952d9685aa027a8135014f0c8ef0d08c56091e926d394524` | `26.4.0+loom.1` |
| `loom-companion` | `loom-companion-git` | `0fca30907f171af59425e059baf97513402704edeec814996e42fd9a07b8b8be` | `0.1.0` |
| `loom-companion-daemon` | `loom-companion-git` | `ef5caa7a79d7e05d5f7aaa48f6488bf159a7f72c5f8a7f388d614dbd5da1bc0c` | `0.1.0` |
| `loom-portal` | `loom-portal-git` | `740cd412baa7eedf0ae45160658fd6010361c3f29a87ce5a2e092e91ade01e5f` | `0.1.0` |
| `loom-portal-picker` | `loom-portal-git` | `dec7ac41656c7f391bbbe32a93eac50a0f4b4b35a1bdbd5c551e6847b34f0886` | `0.1.0` |
| `loom-tui` | `loom-tui-git` | `8414c9e50e74bad451f9b2cef779b6da182b837d631993e529dc0386e6dafc71` | `0.1.0` |
| `loom-settingsctl` | `loom-settings-git` | `f948d7716d3d5fdef428c70fabe7f353f5f2a852b3cef5f401f3ebcecdae6f7b` | `0.1.0` |
| `loom-wallpaper` | `loom-wallpaper-git` | `6be7df5a5bcee70b21abb7c86ef52dceb686d7ce67516ee814c15468e7a6cbb4` | `0.1.0` |

Packaged hashes for the inspected binaries: companion
`8a42adc3…`, daemon `930a1519…`, portal `20cae93b…`, dispatcher
`ce3481bc…`. Units verified inside packages:
`loom-companion.service` → `/usr/bin/loom-companion-daemon`;
`loom-portal.service` and its D-Bus file → `/usr/bin/loom-portal`;
`loom-niri.service` → `loom-niri --session`. `loom.portal` names
`org.freedesktop.impl.portal.desktop.loom`; built-in `loom-niri.portal` names
`...desktop.loom-niri`. No obsolete `/usr/bin/loom` or `/usr/bin/loomctl`
companion collision remains.

## Performance and stability

- Companion daemon: process-level startup + real request + SIGTERM + restart
  over a stale socket verified. No formal idle CPU/RSS measurement was captured;
  the daemon has 1 s rotation/screentime and 5 s idle tickers (config-gated).
- No soak test or live hardware/display/audio/wallpaper verification was run.
- The existing EGL focus-ring pixel test flaked once in an earlier root run and
  passed alone and in the final full run; treated as a pre-existing GPU/EGL
  determinism issue, not changed.

## Limitations

- **Hardware verified:** none in this session (no authorized live compositor,
  KMS/HDR, display, PipeWire, portal or screenshot workflow).
- **Integration tested:** companion daemon/CLI, portal private bus, Settings
  integration against real CLI binaries, harness smoke suite.
- **Unit tested only:** most CLI internals and store migrations.
- **Packaging:** built from a temporary local source tarball, not from a pushed
  commit; AUR was not published. Package warnings remain for embedded
  `$srcdir` strings (`usr/bin/loom-tui`, `usr/bin/loomctl`).
- `nsticky` external tests skipped (checkout absent).
- User-owned `docs/*.md` changes were preserved and not committed; they still
  describe the pre-audit names.

## Follow-up verification (same day, HEAD `b763cb2f`)

The first pass left three contract defects and two packaging-documentation
defects that only show up when the renamed binaries are exercised from the
consumers.

### Implementation fixes

| Commit | Area | Defect | Fix |
| --- | --- | --- | --- |
| `37cba6f2` | Settings integration | The diagnostics page called the removed `loom` dispatcher, so “Run loom doctor” always reported a missing program. | Calls `loomctl doctor --all`; the scripted reference runner and a new test pin the program and arguments. |
| `4b8d713e` | `loomctl` | `doctor` probed `pgrep -x loom-companion`, which can never match the renamed `loom-companion-daemon`, so a healthy daemon was reported as stopped. Trailing arguments to `doctor`, `search` and `completions` were silently ignored. | Probes the daemon name and rejects extra arguments with exit 2. |
| `b763cb2f` | Packaging | `loom-companion-daemon` completions existed but neither recipe installed them. AUR optdepends named non-existent non-`-git` packages. The meta README started the CLI instead of the daemon and printed commands/paths that did not match the installed names. | Installs both completion sets; uses `-git` optdepends; corrects startup, session/renderer commands, package names and doc paths; `verify.sh` now fails when a declared binary lacks an install call or an AUR dependency lacks `-git`. |

`.SRCINFO` was regenerated with `packaging/scripts/update-srcinfo.sh`; it
advertises `r4145.gb763cb2` for the `b763cb2f` tree, the same one-commit lag the
VCS recipe convention expects for the stamping commit.

### Current-state verification

| Layer | Command | Result |
| --- | --- | --- |
| Format | `cargo fmt --all -- --check`; `loom-settings/cargo fmt --check` | clean |
| Root tests | `cargo test --workspace` | 1074 passed |
| Minimal tests | `cargo test -p niri --no-default-features` | 543 passed |
| Feature check | `cargo check -p niri --features kde` | 0 errors (pre-existing duplicate-bin manifest warning) |
| CLI tests | `cargo test --bin loomctl` | 23 passed |
| Settings | `loom-settings/cargo test` | 141 passed |
| Companion | `loom-companion/cargo test` | 246 passed |
| Portal | `loom-portal/cargo test` | 52 passed (includes private-bus suite) |
| Tools | per-workspace `cargo test` | monitor 96, session 60, shot 141, wallpaper 107, audio 56, sidepanels 81, stack 133, tui 7 |
| Clippy | root and settings `--all-targets` | no new warnings from the changed files; compositor warnings are pre-existing |
| Harness | `python3 -m validation.harness.selftest` | 27/27 |
| Smoke | `run-suite --case-dir validation/cases/smoke --out /tmp/loom-smoke-audit2` | 10 passed, 2 expected skips; `schema-check results.json` = ok (12 results) |
| Packaging static | `packaging/scripts/verify.sh` | all checks passed |
| Completions | `generate-completions.py --check` | 45 files up to date |
| Units | `systemd-analyze verify --user` on substitute portal unit + companion + compositor units | clean |
| Isolation | unknown-argument sweep for all 15 tools; companion daemon socket mode 0600, real `status`/`ping`, SIGTERM and restart over a stale socket; Settings integrations against the real debug binaries | pass; no production socket or config touched |

### Package build

Built from `git archive HEAD` (`b763cb2f`) with the canonical recipe in
`/tmp/loom-audit-pkg`, 14 split packages in 194 s. Inspected archives:

- `loom-companion-git`: both binaries, `loom-companion.service` with
  `ExecStart=/usr/bin/loom-companion-daemon`, bash/fish/zsh completions for
  both binary names.
- `loom-desktop-git`: `/usr/bin/loomctl`, its completions, README and LICENSE.
  README starts `loom-companion-daemon`, runs `loom-niri --check-vulkan` and
  points at `/usr/share/doc/loom-niri-git/PACKAGING.md`.
- `loom-portal-git`: both binaries, unit and D-Bus activation file both naming
  `/usr/bin/loom-portal`, `loom.portal` and the sample `portals.conf`.
- `loom-niri-git`: `loom-niri`, session launcher, unit, portal descriptor,
  desktop entry, completions and docs.
- No `/usr/bin/loom` or companion binary at `/usr/bin/loomctl` exists.

Package SHA-256 of the extracted release binaries:

| Binary | SHA-256 |
| --- | --- |
| `loom-companion` | `6187523c4e7efa4637ac285c686aee0f850b84c68959661e1d3e8c382dd4cfae` |
| `loom-companion-daemon` | `0c935f23131263df855d42b3314ae73e79f59ba923d4bee5bf5b943db1176185` |
| `loomctl` | `e87731eb4475190aae6dc6db22d764bd2bd162990ff18e87978fce1497c709f2` |
| `loom-portal` | `421db79b640cae27d9b39b7b979cf2b94b3df5f0cf9d3e1446518684ed38d8e3` |
| `loom-portal-picker` | `8da102b2a9561e5341898197d55bcd879945d87cc2be051900b8023f0f2ea388` |

The only packaging warning is the known `$srcdir` reference in `loomctl` (and
the same class of embedded path in `loom-tui`), which does not affect runtime
behaviour. AUR was not published.

### Limitations after follow-up

- No hardware verification: live compositor, KMS/HDR, PipeWire, portal capture
  and screenshot workflows remain unverified in this environment.
- User-owned `docs/*.md` changes remain uncommitted and still describe older
  binary names; they were deliberately left untouched.
- `nsticky` external checkout is absent, so its suite remains skipped.
- Package-source build used a local `git archive` rather than the AUR git
  source; the build logic and install functions are the canonical ones.

### Idle footprint (isolated, short sample)

Measured after startup on temporary XDG/runtime paths, with no compositor
session and no production socket:

| Process | RSS | Threads | FDs | Idle CPU | Sample |
| --- | --- | --- | --- | --- | --- |
| `loom-companion-daemon --no-track` | 6.1 MB | 5 | 4 | 0% | 1 s after readiness, socket 0600 |
| `loom-portal` on a private session bus | 6.2 MB | 4 | 7 | 0% | 1 s after D-Bus registration |

These are short idle samples, not a soak test. The companion tickers are
config-gated (5 s idle, 1 s rotation/screentime); the portal waits on its D-Bus
connection. No optimization was made because no measured defect was found.
