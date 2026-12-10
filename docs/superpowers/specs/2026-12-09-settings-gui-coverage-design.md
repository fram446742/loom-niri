# Settings GUI coverage

**Date:** 2026-12-09
**Status:** Approved 2026-12-09; implementation plan:
`docs/superpowers/plans/2026-12-09-settings-gui-coverage.md`.

## Intent

`loom-settings` already edits the most common niri config and integrates the
other Loom apps, but several features that exist in the tree are not reachable
from the GUI: shader configuration, hidden workspaces, Auto HDR, monitor
mirroring, and the companion's window workflows (sticky/stage/scratchpad).
The plugin UI is deliberately out of scope until the plugin system exists.

Goal: everything a user can do today with KDL or a Loom CLI for these areas is
available from the GUI, with the same text-preserving, preview-first safety
model. Depth chosen: **edit all KDL values** (option b). Editing the GLSL
source inside the app (option c) is deferred and only sketched here.

## Goals

- Full catalog coverage of the shader KDL blocks and per-workspace `hidden`.
- Displays can mirror an output through `loom-monitor`, and manages Auto HDR
  through `loomctl auto-hdr-pick`.
- Automation can drive the companion's window workflows (sticky, stage,
  scratchpad) through the companion socket.
- Every new action is explicit: preview/dry-run where the tool supports it,
  confirmation otherwise, and no other app's config file is ever rewritten.
- Unit/widget tests for every new page and catalog path.

## Non-goals

- In-app GLSL editing, shader compilation or live preview (option c; future).
- A plugin page (blocked on the hot-reloaded plugin system).
- Editing companion config files directly: the companion remains the owner.
- Mirroring implemented in the compositor: `wl-mirror` through `loom-monitor`
  is the supported path.
- Replacing any tool's config ownership: settings stays a frontend.

## Anti-goals

- A save that silently drops comments/formatting, or writes when validation
  fails.
- A GUI control that pretends to change something the daemon does not expose.
- Two sources of truth for a value (KDL and a tool's JSON edited from the GUI
  without the owner's CLI).

## Constraints

- Byte-preserving KDL patcher, timestamped backups, validation before write.
- `loom-settings` is GTK4/libadwaita; `gui` feature; CLI-only builds must keep
  working.
- No new workspace crate; reuse `niri-config`/`niri-ipc` where parsing is needed.
- External tools are invoked through the existing `CommandRunner` abstraction
  so tests can fake them.
- GTK widget tests follow the existing pattern in `loom-settings/src/gui/`.

## Approaches considered

- **A - extend the Compositor page only.** Add every shader path and the
  workspace template to `CATALOG`. Smallest change, but the page grows from
  ~100 settings to ~180 and mixes static config with per-preset/per-workspace
  lists.
- **B - dedicated pages, catalog for static blocks, integrations for runtime
  flows (recommended).** New `Shaders` and `Workspaces` pages use the existing
  catalog machinery for static KDL; Displays and Automation gain sections that
  call the owning tool for runtime state (Auto HDR, mirroring, companion
  windows). Keeps each page coherent and testable.
- **C - full in-app editor.** B plus a GLSL editor, shader validation and a
  preview. Rejected for now: needs a shader compiler/preview pipeline and a much
  larger UI; kept as the future option c.

B is the design below.

## Design

### 1. Catalog and template extensions (`loom-settings/src/catalog.rs`)

- Add `SettingSpec` entries for every field of:
  - `global-shader.*` (`niri-config/src/global_shader.rs`, 26 fields plus
    `pass` children),
  - `region-shader.*` (`region_shader.rs`, 15),
  - `output { shader { ... } }` (`output_shader.rs`, 16) through the existing
    `OutputTemplate`,
  - `layout { focus-ring | border { shader { ... } } }`
    (`decoration_shader.rs`, 11).
  Paths and defaults are copied from `niri-config`, not invented; a catalog test
  asserts every spec path parses against a reference config.
- Add `WorkspaceTemplate` (same idea as `OutputTemplate`): one owned setting
  per `workspace "<name>"` block, exposing `hidden`. `catalog_for()` resolves it
  from the config text.
- Add `PresetTemplate` for `window-shaders { preset "<name>" { ... } }` and
  `output-shaders { preset "<name>" { ... } }`, exposing each preset's
  `path`/`enable` fields.
- Window-rule shaders stay in the existing raw nested-block editor of the
  Window rules page: add a "shader snippet" helper that inserts a validated
  `shader { path "…" }` block, without a per-field form inside each rule.

### 2. New pages

- `Page::Shaders` (`gui/pages/shaders.rs`): catalog groups for Global, Region,
  Output, Focus ring/border and Presets. Preview/Save like Compositor.
- `Page::Workspaces` (`gui/pages/workspaces.rs`): named workspaces with the
  `hidden` toggle; also a read-only list of the runtime workspaces from niri
  IPC so the user can see which one they are editing.
- Register both in `Page::ALL`, the sidebar groups, and the `edit_in_place`
  match in `gui/mod.rs` so the header shows Preview/Reload/Save.

### 3. Displays additions (`gui/pages/displays.rs` + `integrations.rs`)

- **Mirroring:** per output, a "Mirror of" selector (none or another output).
  Validation mirrors `loom-monitor`'s: no self-mirror, source must exist and be
  enabled, mirror + isolated is rejected. Apply through `loom-monitor`'s mirror
  step; a missing `wl-mirror` is shown as a failed step while the rest of the
  apply continues, matching the CLI.
- **Auto HDR:** a section that reads the generated
  `~/.config/loom-niri/cfg/auto-hdr.kdl` and
  `~/.local/state/loom/auto-hdr.json`, lists per-app rules, and offers:
  "Pick window…" (runs `loomctl auto-hdr-pick --reference N` as a child
  process), "Remove app" (delete the JSON entry and regenerate), and "Add
  include" (patch `include "./cfg/auto-hdr.kdl"` if missing). The picker needs
  a running compositor; the UI says so when IPC is unavailable.

### 4. Automation additions (`gui/pages/automation.rs`)

- A "Windows" section backed by `loomctl companion call …`:
  - sticky: `windows list-sticky`, `windows toggle-sticky`, `windows set-sticky`;
  - stage: `stage list`, `stage toggle`, `stage restore`;
  - scratchpad: `scratchpad list`, `scratchpad toggle`, `scratchpad assign`.
- Each row shows the window id/title/app-id from the companion JSON; actions
  refresh the list after the call and surface the companion's error text.
- No direct edits of `loom-companion/config.json`.

### 5. Deferred: option c

A future spec adds an in-app shader editor: GLSL text area with syntax
highlighting, validation through the compositor's shader compile path, and a
live preview using an offscreen render. It builds on the Shaders page and does
not change this design's catalog model.

## Testing

- `catalog.rs` unit tests: every new path resolves on the default config and
  round-trips through the patcher unchanged.
- Template tests: multiple `workspace`/`preset` blocks, missing blocks,
  duplicate names.
- Page widget tests: pages build, search finds the new settings, Preview shows
  a diff and Save patches only the changed line (existing GTK test pattern).
- Integration tests with a fake `CommandRunner`: Auto HDR child process,
  mirror apply validation, companion calls and error propagation.
- `mkdocs`/docs not affected; `loom-settings --check` (CLI validation) on a
  config exercising every new section.
- Manual: run the GUI against a real config with each new page, Preview and
  Save, then diff the file.

## Builder-check resolutions (my calls)

- **Repeated sibling blocks** (`global-shader.pass` chains, duplicate preset
  names): no index support in the path grammar. Ordered/repeated blocks are
  edited as one raw KDL fragment per block, and duplicate preset names are
  reported as a validation warning instead of silently collapsing.
- **Node properties** (`region-shader geometry x=…`, `light …`,
  `preset "name" amount=…`): one `Kind::Raw` row per node header, the same
  pattern already used for `hdr mode`.
- **Dependencies**: `niri-config` may be used by `loom-settings` (runtime and
  tests) for KDL validation: the real parser is the single source of truth for
  what the compositor accepts, and hand-copied schemas drift. The catalog stays
  hand-written. The runtime workspace list uses `niri msg --json workspaces`
  through `CommandRunner` (consistent with Displays, easy to fake).
- **Inline `source`**: excluded from per-field rows (no GLSL editing in this
  iteration); offered as a raw fragment editor so it is not hidden.
- **Create/delete**: named blocks (workspaces, presets) get add/remove; an
  absent `region-shader` gets an "add block" raw action. Existing blocks are
  always editable.

## Resolved with the human partner

1. **Mirroring ownership.** Add a small `loom-monitor mirror set|clear`
   command; it is also reachable as `loomctl monitor mirror …` and from the
   Displays page. Settings never edits the profile-store JSON directly.
2. **Auto HDR removal.** Extend `loomctl auto-hdr-pick` with
   `--remove APP_ID`; the Displays page exposes the same action.

Cross-cutting requirement: every capability of a specific tool is reachable
from `loomctl <tool>` and from the settings GUI. New commands added by this
project ship all three surfaces; existing parity gaps are recorded rather than
silently ignored.

## What is left to the builder

- Exact field list and help text per shader option (read from `niri-config`).
- Whether `region-shader` is repeatable; the template follows whatever the
  parser allows.
- Widget layout details within each page.
