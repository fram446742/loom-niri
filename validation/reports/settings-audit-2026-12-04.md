# Settings/ecosystem audit — 2026-12-04

Scope: Loom Settings and the companion binaries/units it controls. Tests ran in
isolated temp directories; no live compositor, production config, system service
or D-Bus state was touched.

## Contract changes

| Role | Before | After |
| --- | --- | --- |
| Global dispatcher | `loom` | `loomctl` |
| Companion CLI | `loomctl` (inside `loom-companion`) | `loom-companion` |
| Companion daemon | `loom-companion` | `loom-companion-daemon` |

Updated every live consumer: dispatcher tools/completions, Settings integrations
and fixtures, session profiles, Noctalia widgets, validation probes/cases,
packaging recipes, service `ExecStart`, install hooks and READMEs. Historical
validation reports/baselines and uncommitted `docs/*.md` were left untouched.

## Defects fixed

- Packaging installed the daemon as `loom-companion` and the CLI as `loomctl`,
  colliding with the dispatcher name. Recipes now install
  `/usr/bin/loom-companion`, `/usr/bin/loom-companion-daemon` and
  `/usr/bin/loomctl`, and the companion unit starts the daemon path.
- Settings reported only 6 of the 9 shipped tools, leaving `loom-shot`,
  `loom-portal` and `loom-tui` unlisted despite existing icon/probe paths. The
  inventory now covers all 9 with their override variables and labels.
- Dispatcher-generated bash/zsh completions defined `_loom` but registered
  `_loomctl`; the function names now match.
- `loom-tui` advertised the retired `loom tui` invocation; its help and README
  now name `loom-tui` / `loomctl tui`.
- Added an isolated process/protocol test: spawn
  `loom-companion-daemon --once --no-track` on a private temp socket, send
  `{"kind":"list"}`, assert the `contexts` response, and kill the child on
  failure.

## Verification

All commands below ran after the final edits.

| Gate | Result |
| --- | --- |
| `loom-companion` `cargo test` | 246 passed (31 suites, includes new protocol test) |
| `niri` dispatcher (`--bin loomctl`) tests | 22 passed |
| `loom-settings` `cargo test` | 136 passed (5 suites) |
| `loom-session` `cargo test` | 60 passed (5 suites) |
| `loom-tui` `cargo test` | 6 passed |
| `niri --lib` tests | 889 passed on rerun |
| `packaging/scripts/verify.sh --skip-srcinfo` | all checks passed |
| `generate-completions.py --check` | 45 files in sync |
| `scripts/test-all.sh --quick` | 30 pass, 1 skip |
| Dispatcher smoke | `loomctl 26.4.0+loom.1`; `companion`/`companion-daemon` dispatch to the new binaries |

## Limitations

- `layout::focus_ring::tests::egl_decoration_light_spills_onto_window_content`
  flaked once in the full run (array comparison of two EGL renders) and passed
  alone and in the rerun. It is an existing GPU/EGL determinism flake, not
  touched by this work.
- `nsticky-tests` skipped because no external checkout was configured.
- No makepkg build or live session was run; package checks are static plus the
  built binary/unit path inspection. `docs/*.md` remain user-owned and stale for
  the new names.
