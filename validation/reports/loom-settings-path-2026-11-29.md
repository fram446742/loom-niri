# loom-settings edited the wrong desktop config — 2026-11-29, Machine A

Found while checking whether other Loom tools repeat the `niri/` vs
`loom-niri/` config-path mistake fixed in `loom-shot`.

## Finding

`loom-settings/src/lib.rs::config_path()` returned:

- `$NIRI_CONFIG` if set,
- otherwise `$XDG_CONFIG_HOME/niri/config.kdl` (or `~/.config/niri/config.kdl`).

On a Loom install the live config is `~/.config/loom-niri/config.kdl`. The GUI
(`gui/mod.rs`) and CLI (`loom-settingsctl`) both resolve the config through this
function and `save()` writes it in place with a timestamped backup. A user
changing a setting would therefore have edited the **upstream niri** config — on
this machine `~/.config/niri`, which the campaign marks as immutable.

Classification: **IMPLEMENTATION BUG**, data-safety relevant (wrong-file write).

## Fix

`config_path()` now:

1. returns `$LOOM_NIRI_CONFIG`, else `$NIRI_CONFIG`;
2. picks the first existing of `<config>/loom-niri/config.kdl` and
   `<config>/niri/config.kdl` (Loom first);
3. defaults to the Loom path when neither exists.

The pure selector `pick_config_path(base)` makes the ordering testable without
touching process environment. CLI help text now documents the Loom precedence.

## Verification

Unit: `config_path_prefers_loom_config_and_falls_back`; `cargo test` in
`loom-settings` → **99 passed, 0 failed** (82 lib + 2 + 15), `cargo fmt --check`
clean.

System-level, isolated `HOME`, `--dry-run` (nothing written):

| Home contents | `set` target config |
|---|---|
| both `loom-niri` and `niri` configs | `<home>/.config/loom-niri/config.kdl` |
| only `niri` config | `<home>/.config/niri/config.kdl` |
| neither | `<home>/.config/loom-niri/config.kdl` |

The JSON `config` field and the unified diff confirmed the intended file (e.g.
`gaps 8` from the Loom config, not `gaps 4` from the niri one). Evidence dirs:
`/tmp/loom-settings-path.bxQK7p`, `/tmp/loom-settings-niri.0Ixr0q`,
`/tmp/loom-settings-empty.atIFRP`.

Limitation: the installed `/usr/bin/loom-settingsctl` and GUI still carry the old
resolution until the package is rebuilt; and neither binary expands `include`
for `list`, so included binds are not shown (separate pre-existing limitation,
not changed here).
