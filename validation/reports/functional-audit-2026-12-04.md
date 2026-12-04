# Loom Settings functional audit — 2026-12-04

Scope: `loom-settings` GUI, the effective compositor configuration, companion stores,
file pickers, colour pickers and the Noctalia palette. Baseline `a70c2cab`, audited
through `974a234d`.

## Root causes corrected

1. The GUI edited one KDL file while the real config is split through `include`.
   Values therefore fell back to widget defaults and Save wrote the wrong file.
2. Structural pages (binds, rules, startup) read only that one file.
3. The `on`/`off` switches for focus ring, border, shadow and insert hint were
   duplicated and read only one spelling; niri merges them differently per block.
4. Animation overrides (`window-movement`, `overview-open-close`,
   `overview-window-close`) were treated as keys although they are blocks with a
   `spring` child.
5. The “Editing file” selector changed the whole editor instead of what was shown,
   and file dialogs had no type filters.
6. Saving through a symlink replaced the link; this breaks the Noctalia palette
   shared between the niri and Loom config trees.
7. Tests constructed pages and structures without exercising load → edit → save →
   reload.

## Implemented

- `ConfigSet` resolves includes in textual order, reads the last effective value,
  writes each setting to its owning file, preserves comments and unknown sections,
  collapses duplicate keys and sends new keys to the user file that owns the block.
- Compositor/Displays read the real effective values; binds, rules, startup and
  environment aggregate across files and show their owner.
- Preview, save and validation work per owning file with backups and symlink-safe
  writes. Structural edits refuse to run over unsaved catalog changes.
- Paired `on`/`off` switches fold the niri merge rules; animation rows edit real
  springs.
- Session and wallpaper file dialogs filter JSON/images and validate the picked
  path. The Advanced “View file” selector only changes the viewed file.
- Colour rows have a GTK colour dialog with alpha and a Noctalia palette menu. The
  Theme tab lists and edits the generated palette, and can link it into both config
  trees. Colours owned by the generated palette are overridden in the root instead
  of rewriting Noctalia’s file.

## Verification

| Check | Result |
|---|---|
| `cargo test` (loom-settings) | 113 library + 4 GUI/CLI + 19 coverage tests pass |
| GUI workflow test | 10 pages, tab switching, effective values, add/remove bind/rule/startup, palette chip, theme save, picked-path propagation, filters |
| `cargo clippy --all-targets` (loom-settings) | no issues |
| `cargo fmt` | clean |
| loom-sidepanels / stack | 81 / 133 tests pass |
| `cargo test --workspace` | 1073 pass |
| `cargo test -p niri --no-default-features` | 542 pass |
| `cargo check -p niri --features kde` | 0 errors, pre-existing warning |
| Harness self-test | 27/27 |
| Smoke suite | 10 passed, 2 guarded skips; `results.json` + `junit.xml` |
| Schema check | `schema: ok (12 results)` |

Isolation: all settings/ConfigSet tests use temporary directories; the palette is
read only from the app’s own config tree; GUI runs use a dedicated application id
and no `NIRI_SOCKET`.

## Remaining limitations

- Native `GtkFileDialog` interaction is owned by GTK/portal; the application-side
  path propagation and validation are automated.
- Live PipeWire, systemd, niri IPC, HDR and display mutations are not exercised
  without explicit authorization.
- AUR: the canonical `packaging/aur/loom-niri-git` recipe was published as
  `loom-niri-git r4133.g609146f-1` after a clean `/tmp` makepkg build of all 14
  packages. The packaged `loom-niri` reports `26.4.0+loom.1 (609146f4)`; packaged
  `loom-settings` contains the new pickers and effective-config code.
