# Full niri catalog coverage Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every niri configuration field the parser accepts is editable from `loom-settings`, proven by a coverage harness rather than by eyeballing.

**Architecture:** A maximal reference config (checked in) is parsed by `niri-config` and every path it contains must resolve to a catalog entry (`catalog_for`). Each domain task extends the reference with the fields of one `niri-config` module, watches the coverage test fail, and fills the catalog until it passes. The GUI keeps the catalog-driven pages and gains internal tabs per domain, following the Wallpaper page's `AdwViewStack` pattern.

**Tech Stack:** Rust 2024 (MSRV 1.95), GTK4/libadwaita, knuffel/KDL, `niri-config` (already a dependency of `loom-settings`).

**Spec:** `docs/superpowers/specs/2026-12-09-settings-gui-coverage-design.md` (this plan extends its phase 1).

## Global Constraints

- The reference config must parse with `niri_config::Config::parse_mem`; a key that the parser rejects is never catalogued.
- Every KDL write goes through the byte-preserving patcher; catalog paths follow the `Segment` path grammar (`output "eDP-1".scale`, `workspace "chat".hidden`).
- `Kind` comes from the Rust type: `bool` property/`unwrap(argument)` → `Bool`; bare child flag → `Flag`; numeric → `Float`/`Int`; enum → `Choice` with the `FromStr` strings; node headers and repeated blocks → `Raw`/`Multiline`.
- No new external dependency beyond what `loom-settings` already has.
- `cargo fmt --check` and `cargo clippy --all-targets` clean in `loom-settings`.

## Review Focus

1. A config using every option of one module: all rows resolve and Preview/Save round-trips.
2. A catalog entry whose path the parser rejects (wrong parent or typo): the coverage test must catch it.
3. Repeated blocks (`window-rule`, `layer-rule`, shader `pass`): editing one must not delete a sibling.
2. An empty config: all pages build and saves write nothing.
5. Included config files: a value defined in an include is saved to that file.

---

### Task 1: Coverage harness and reference config skeleton

**Files:**
- Create: `loom-settings/tests/fixtures/niri-maximal.kdl`
- Create: `loom-settings/tests/reference_coverage.rs`
- Modify: `loom-settings/src/catalog.rs`
- Test: `loom-settings/src/catalog.rs` (unit) and `loom-settings/tests/reference_coverage.rs`

**Interfaces:**
- Consumes: `scan`, `catalog_for`, `niri_config::Config`.
- Produces:
  - `pub fn config_paths(text: &str) -> Result<Vec<String>, PatchError>` in `catalog.rs`: every key path (leaf setting lines, including property-bearing node headers like `geometry x=0`) in file order, recursing into blocks; pure container block paths are not included. Dotted `Segment` strings (`output "eDP-1".scale`), no wildcard expansion.
  - `pub fn uncatalogued_paths(text: &str) -> Result<Vec<String>, PatchError>`: `config_paths` minus every path that `catalog_for(text)` resolves (exact match; template paths count when their block exists).
  - `tests/fixtures/niri-maximal.kdl`: starts as a minimal config that only uses already-catalogued paths (`layout { gaps 12 }`, `output "eDP-1" { scale 1.5 }`, `workspace "chat" { hidden true }`, one `window-shaders` preset with `path`), so the harness is green from Task 1. Each later task extends it with its module's fields.

- [ ] **Step 1: Write the failing tests**

```rust
// catalog.rs
#[test]
fn uncatalogued_paths_reports_unknown_keys() {
    let text = "layout {\n    gaps 12\n    made-up-option 1\n}\n";
    assert_eq!(uncatalogued_paths(text).unwrap(), vec!["layout.made-up-option"]);
}

// tests/reference_coverage.rs
#[test]
fn the_reference_config_parses_and_is_fully_catalogued() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    niri_config::Config::parse_mem(text).expect("the reference config must be valid niri KDL");
    let missing = loom_settings::catalog::uncatalogued_paths(text).unwrap();
    assert!(missing.is_empty(), "uncatalogued paths: {missing:#?}");
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --manifest-path loom-settings/Cargo.toml uncatalogued_paths_reports_unknown_keys the_reference_config_parses`
Expected: FAIL (`uncatalogued_paths` not defined; fixture missing).

- [ ] **Step 3: Implement**

`config_paths` walks `scan(text)` blocks, recursing into children and keys, joining `Segment::to_string()` with `.`. `uncatalogued_paths` compares against `catalog_for(text)` by exact path. Build the reference from `resources/default-config.kdl`, deleting anything the parser rejects, and add the output/workspace/preset blocks.

- [ ] **Step 4: Run them to verify they pass**

Run: `cargo test --manifest-path loom-settings/Cargo.toml uncatalogued_paths_reports_unknown_keys the_reference_config_parses`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/src/catalog.rs loom-settings/tests/fixtures/niri-maximal.kdl loom-settings/tests/reference_coverage.rs
git commit -m "test(settings): reference-config coverage harness"
```

---

### Task 2: Layout and decoration domains

**Files:**
- Modify: `loom-settings/tests/fixtures/niri-maximal.kdl`, `loom-settings/src/catalog.rs`

**Interfaces:**
- Consumes: `niri-config/src/layout.rs`, `appearance.rs`, `workspace.rs`, `utils.rs` and the harness from Task 1.
- Produces: catalog entries for every child/property of `LayoutPart`, `FocusRing`, `Border`, `Shadow`, `InsertHint`, struts, tab indicators and `Workspace` layout overrides.

- [ ] **Step 1: Extend the reference with the module's fields**

Read every `#[knuffel(...)]` attribute in those files. Add each child with a plausible argument (enum values from the `FromStr`/`Parse` impls; properties as `key=value`; required arguments always present). Add one `workspace "chat" { layout { … } }` if the module has workspace-level layout overrides.

- [ ] **Step 2: Run the coverage test to see it fail**

Run: `cargo test --manifest-path loom-settings/Cargo.toml the_reference_config_parses`
Expected: FAIL listing the new paths as uncatalogued.

- [ ] **Step 3: Add the catalog entries**

One `SettingSpec` per missing path with a label, help text and the `Kind` from the Rust type (Global Constraints). Group them under sections `Layout`, `Layout / Focus ring`, `Layout / Border`, `Layout / Shadow`, `Layout / Insert hint`, `Workspaces / Layout`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path loom-settings/Cargo.toml`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/tests/fixtures/niri-maximal.kdl loom-settings/src/catalog.rs
git commit -m "feat(settings): complete layout catalog coverage"
```

---

### Task 3: Input domain

**Files:**
- Modify: `loom-settings/tests/fixtures/niri-maximal.kdl`, `loom-settings/src/catalog.rs`

**Interfaces:**
- Consumes: `niri-config/src/input.rs`, `gestures.rs`, `drag_physics.rs`.
- Produces: entries for keyboard (incl. a named `keyboard "Device"` block), touchpad, mouse, trackpoint, trackball, touch, tablet and global input fields, under sections `Input / …`.

- [ ] **Step 1: Extend the reference** with every field of those modules (named keyboard block included; properties with arguments).
- [ ] **Step 2: Run** `cargo test --manifest-path loom-settings/Cargo.toml the_reference_config_parses` → FAIL with the missing list.
- [ ] **Step 3: Add the catalog entries** (`Kind` from the Rust type; `Choice` from the parser's accepted strings).
- [ ] **Step 4: Run** the full `loom-settings` suite → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(settings): complete input catalog coverage"`.

---

### Task 4: Outputs and workspaces domain

**Files:**
- Modify: `loom-settings/tests/fixtures/niri-maximal.kdl`, `loom-settings/src/catalog.rs`

**Interfaces:**
- Consumes: `niri-config/src/output.rs`, `output_shader.rs`, `workspace.rs`.
- Produces: every `Output` child/property (mode, modeline, position, transform, scale, max-bpc, VRR, tearing, HDR, hot corners, background/backdrop, isolated, virtual, lease, focus-at-startup, layout overrides, shader) as `OUTPUT_TEMPLATES`, plus `workspace "x"` fields (hidden, open-on-output, layout overrides).

- [ ] **Step 1: Extend the reference** with an output block carrying every field and a workspace block with its fields.
- [ ] **Step 2: Run** the coverage test → FAIL.
- [ ] **Step 3: Add the entries** to `OUTPUT_TEMPLATES` / `WORKSPACE_TEMPLATES`.
- [ ] **Step 4: Run** the full suite → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(settings): complete output and workspace coverage"`.

---

### Task 5: Animations, gestures, overview, cursor, clipboard, misc and debug

**Files:**
- Modify: `loom-settings/tests/fixtures/niri-maximal.kdl`, `loom-settings/src/catalog.rs`

**Interfaces:**
- Consumes: `niri-config/src/{misc,debug,recent_windows,screen_cast_picker}.rs`.
- Produces: entries for every animation curve/duration, gesture option, overview option, cursor, clipboard, recent-windows, cast-picker and miscellaneous setting.

- [ ] **Step 1: Extend the reference** with every field from those modules.
- [ ] **Step 2: Run** the coverage test → FAIL.
- [ ] **Step 3: Add the entries.**
- [ ] **Step 4: Run** the full suite → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(settings): complete misc catalog coverage"`.

---

### Task 6: Shader and preset blocks

**Files:**
- Modify: `loom-settings/tests/fixtures/niri-maximal.kdl`, `loom-settings/src/catalog.rs`, `loom-settings/src/gui/pages/shaders.rs`

**Interfaces:**
- Consumes: `niri-config/src/{global_shader,region_shader,window_shaders,output_shader,decoration_shader,shader_presets}.rs`.
- Produces: every shader field (including nested `pass` children through `Kind::Multiline`), the preset blocks of both parents, and the built-in preset list exposed in the Shaders page as read-only rows with a copy-to-config action.

- [ ] **Step 1: Extend the reference** with every shader field and two preset blocks.
- [ ] **Step 2: Run** the coverage test → FAIL.
- [ ] **Step 3: Add the entries** and the built-in preset rows (`niri_config::shader_presets::BUILTIN_PRESET_NAMES`).
- [ ] **Step 4: Run** the full suite → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(settings): complete shader and preset coverage"`.

---

### Task 7: Internal tabs and page organization

**Files:**
- Modify: `loom-settings/src/gui/pages/{mod,compositor,shaders,workspaces}.rs`, `loom-settings/src/gui/mod.rs`

**Interfaces:**
- Consumes: the section names the catalog now produces.
- Produces: each catalog page organized like Wallpaper (several `PreferencesPage`s in one `AdwViewStack` with an `AdwViewSwitcherTitle`): Compositor gets Layout / Input / Outputs / Animations / Misc; Shaders gets Global / Region / Decoration / Outputs / Presets; Workspaces gets Appearance / Bindings.

- [ ] **Step 1: Write the failing widget assertions** in the existing `gui_workflows` test: each page exposes one stack child per group and the switcher titles match the section prefixes.
- [ ] **Step 2: Run** under Xvfb → FAIL.
- [ ] **Step 3: Implement** the stacks, reusing the Wallpaper page's construction.
- [ ] **Step 4: Run** `xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(settings): tabbed catalog pages"`.

---

### Task 8: Docs and full verification

**Files:**
- Modify: `loom-settings/README.md`

- [ ] **Step 1: Update the coverage table** with the new sections and tab layout.
- [ ] **Step 2: Run the full verification**

```sh
cargo test --manifest-path loom-settings/Cargo.toml
cargo test --manifest-path loom-settings/Cargo.toml --no-default-features
xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml
cargo fmt --check --manifest-path loom-settings/Cargo.toml
cargo clippy --manifest-path loom-settings/Cargo.toml --all-targets
```

Expected: all pass.

- [ ] **Step 3: Commit** `git commit -m "docs: record full catalog coverage"`.
