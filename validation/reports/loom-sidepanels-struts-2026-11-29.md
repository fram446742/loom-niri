# loom-sidepanels-stack wrote struts into the niri config — 2026-11-29, Machine A

Fourth instance of the niri/loom-niri path class, found by sweeping every tool
for config-path assumptions after `loom-shot`, `loom-settings` and
`loom-portal`.

## Finding

`loom-sidepanels/stack/src/struts.rs::locate_niri_config()` resolved
`<config>/niri/config.kdl` unconditionally. `sync_struts_to_niri_config()` then
writes the managed `layout { struts { … } }` block into that file (with a
one-time backup) and asks the compositor to reload.

On a Loom session this edits the **upstream niri** config in
`~/.config/niri`, which the campaign treats as immutable, while the live Loom
config stays untouched. Classification: **IMPLEMENTATION BUG**, data-safety
relevant (wrong-file write).

## Fix

`locate_niri_config()` now honours `LOOM_NIRI_CONFIG`/`NIRI_CONFIG`, then picks
the first existing of `<config>/loom-niri/config.kdl` and
`<config>/niri/config.kdl`, defaulting to the Loom path. The pure selector
`locate_in(base)` keeps the ordering testable without process environment.

## Verification

New test `locate_in_prefers_the_loom_config` covers the three cases (neither,
niri only, both). `cargo test` in `loom-sidepanels/stack` → **105 passed, 0
failed**; `cargo fmt --check` clean.

Limitation: the installed stack binary still resolves the niri path until the
package is rebuilt; no live struts write was performed.
