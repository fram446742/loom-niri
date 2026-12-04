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
