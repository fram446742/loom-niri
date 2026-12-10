# Settings GUI coverage Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Expose shader configuration, hidden workspaces, output mirroring, Auto HDR and companion window workflows in `loom-settings`, with each capability also available from its owning tool CLI and from `loomctl`.

**Architecture:** Static KDL settings flow through the hand-written catalog in `loom-settings/src/catalog.rs`, extended with workspace and preset templates; two new catalog-driven pages (`Shaders`, `Workspaces`) reuse the existing text-preserving patcher. Runtime flows call the owning tool through `CommandRunner`. `loom-monitor` and `loomctl auto-hdr-pick` gain the small commands settings needs, and the completions table is regenerated.

**Tech Stack:** Rust 2024 (MSRV 1.95), GTK4/libadwaita, knuffel/KDL, serde_json.

**Spec:** `docs/superpowers/specs/2026-12-09-settings-gui-coverage-design.md`

## Global Constraints

- No new dependency except `niri-config`, which is allowed (runtime included) for KDL validation: the real parser is the single source of truth for what the compositor accepts. Catalog constants are also validated against a reference config in tests.
- Every KDL write goes through the byte-preserving patcher (`patch`, `patch_many`, `remove_key`, `ConfigSet::apply`) with validation, backup and atomic write; never rewrite another app's config.
- Every external command goes through `CommandRunner`.
- Parity: each new capability ships in the owning tool CLI, is reachable via `loomctl <tool> …`, and has a settings GUI action.
- No GLSL editing in this iteration (`source` is raw-fragment only); no plugin page.
- `cargo fmt --check` and `cargo clippy --all-targets` clean in every touched workspace.

## Review Focus

1. Repeated siblings: a shader with two `pass { }` children or duplicated preset names — editing one must not delete the other.
2. Empty config: a config with no shader/workspace/`hdr` blocks — pages build and saves write nothing.
3. Node properties: `geometry x=0 y=0` edited as raw — invalid text must be rejected before save.
4. Missing tool or no compositor socket — the GUI shows the error, never a fake success.
5. Included config files: a value defined in an included file is saved to that file, not the root.

---

### Task 1: Shader catalog specs (static blocks)

**Files:**
- Modify: `loom-settings/src/catalog.rs`
- Test: `loom-settings/src/catalog.rs` (`mod tests`, around line 1350)

**Interfaces:**
- Consumes: `SettingSpec`, `Kind`, `catalog_for`, `patch`, `set_hdr_mode` (`loom-settings/src/lib.rs:792`).
- Produces: `CATALOG` entries for `global-shader.*`, `region-shader.*`, the decoration shader blocks (parent path read from `niri-config`) and the per-output `shader.*` template; `pub fn set_block_header(text: &str, path: &str, raw_header: &str) -> Result<String, PatchError>` in `lib.rs` for property-bearing block headers.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn shader_settings_resolve_on_a_reference_config() {
    let text = r#"
global-shader {
    enable
    path "/tmp/global.frag"
}
region-shader {
    enable
    geometry x=0 y=0 width=100 height=100
}
output "eDP-1" {
    shader {
        enable
        path "/tmp/output.frag"
    }
}
"#;
    for path in [
        "global-shader.enable",
        "global-shader.path",
        "region-shader.enable",
        "region-shader.geometry",
        r#"output "eDP-1".shader.enable"#,
        r#"output "eDP-1".shader.path"#,
    ] {
        assert!(
            loom_settings::catalog_for(text).iter().any(|s| s.path == path),
            "missing catalog path {path}"
        );
    }
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path loom-settings/Cargo.toml shader_settings_resolve_on_a_reference_config`
Expected: FAIL with `missing catalog path global-shader.enable`.

- [ ] **Step 3: Add one `SettingSpec` per field**

Read the knuffel attributes in `niri-config/src/global_shader.rs`, `region_shader.rs`, `output_shader.rs` and `decoration_shader.rs`; add each child/property with its KDL name, a `section` of `Global shader`, `Region shader`, `Decoration shader` or `Outputs / Shader`, and a `Kind` taken from the Rust type (`bool` → `Flag`/`Bool`, numeric → `Float`/`Int`, string → `Text`/`Choice`). Add the per-output shader fields to `OUTPUT_TEMPLATES`. `geometry`, `light` and preset property lines use `Kind::Raw`.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --manifest-path loom-settings/Cargo.toml shader_settings_resolve_on_a_reference_config`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/src/catalog.rs
git commit -m "feat(settings): catalog shader blocks"
```

---

### Task 2: Named templates and block add/remove

**Files:**
- Modify: `loom-settings/src/catalog.rs`, `loom-settings/src/nodes.rs`
- Test: `loom-settings/src/catalog.rs`, `loom-settings/src/nodes.rs`

**Interfaces:**
- Consumes: `scan`, `Segment`, `PatchError`.
- Produces:
  - `pub fn workspace_names(text: &str) -> Result<Vec<String>, PatchError>`
  - `pub fn preset_names(text: &str, parent: &str) -> Result<Vec<String>, PatchError>`
  - `pub struct WorkspaceTemplate { pub suffix: &'static str, pub label: &'static str, pub help: &'static str, pub kind: Kind, pub section: &'static str }`
  - `pub const WORKSPACE_TEMPLATES: &[WorkspaceTemplate]`
  - `pub struct PresetTemplate { pub suffix: &'static str, pub label: &'static str, pub help: &'static str, pub kind: Kind }`
  - `pub const PRESET_TEMPLATES: &[(&str, &[PresetTemplate])]`
  - `pub fn add_workspace(text: &str, name: &str) -> Result<String, PatchError>`
  - `pub fn remove_workspace(text: &str, name: &str) -> Result<String, PatchError>`
  - `pub fn add_shader_preset(text: &str, parent: &str, name: &str) -> Result<String, PatchError>`
  - `pub fn remove_shader_preset(text: &str, parent: &str, name: &str) -> Result<String, PatchError>`

- [ ] **Step 1: Write the failing tests**

```rust
// catalog.rs
#[test]
fn named_templates_expand_per_block() {
    let text = r#"
workspace "chat" { hidden true }
workspace "media"
window-shaders {
    preset "video" { path "/tmp/v.frag" }
}
"#;
    let paths: Vec<String> = loom_settings::catalog_for(text).into_iter().map(|s| s.path).collect();
    assert!(paths.contains(&r#"workspace "chat".hidden"#.to_owned()));
    assert!(paths.contains(&r#"workspace "media".hidden"#.to_owned()));
    assert!(paths.contains(&r#"window-shaders.preset "video".path"#.to_owned()));
}

// nodes.rs
#[test]
fn add_and_remove_named_blocks_round_trip() {
    let text = add_workspace("", "scratch").unwrap();
    assert!(text.contains(r#"workspace "scratch""#));
    let text = remove_workspace(&text, "scratch").unwrap();
    assert!(!text.contains("scratch"));
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --manifest-path loom-settings/Cargo.toml named_templates_expand_per_block add_and_remove_named_blocks_round_trip`
Expected: FAIL (functions and templates not defined).

- [ ] **Step 3: Implement**

Mirror `output_names` (`catalog.rs:1228`) with `scan(text)`: a workspace is a top-level block whose first segment is `workspace` with one argument; a preset is a block whose path is `[<parent>, preset "name"]`. Extend `catalog_for` to append the templates. In `nodes.rs`, follow the `add_startup`/`remove_startup` pattern: append `workspace "<name>" {\n}\n` (quoting via `quote_if_needed`), locate and delete the exact block range for removal, and create/remove `preset "<name>" { }` inside the parent block.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path loom-settings/Cargo.toml named_templates_expand_per_block add_and_remove_named_blocks_round_trip`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/src/catalog.rs loom-settings/src/nodes.rs
git commit -m "feat(settings): workspace and shader-preset editing"
```

---

### Task 3: Shaders page

**Files:**
- Create: `loom-settings/src/gui/pages/shaders.rs`
- Modify: `loom-settings/src/gui/pages/mod.rs`, `loom-settings/src/gui/mod.rs`

**Interfaces:**
- Consumes: `crate::gui::App`, `loom_settings::catalog_for`.
- Produces: `pub fn build(app: &Rc<App>) -> gtk::Widget`; `Page::Shaders` with `name() == "shaders"`.

- [ ] **Step 1: Write the failing widget test** in `loom-settings/src/gui/mod.rs` tests, next to the existing page-count test:

```rust
#[test]
fn shaders_page_builds() {
    // Same GTK application setup as the existing headless widget test in gui/mod.rs.
    let widget = pages::build(&app, Page::Shaders);
    assert!(widget.is::<gtk::ScrolledWindow>() || widget.is::<adw::PreferencesPage>());
}
```

- [ ] **Step 2: Run it to verify it fails**

Run: `xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml shaders_page_builds`
Expected: FAIL to compile (`Page::Shaders` does not exist).

- [ ] **Step 3: Implement the page**

`shaders.rs` follows `compositor.rs`: group `catalog_for(&text)` by `section` for `Global shader`, `Region shader`, `Decoration shader`, `Outputs / Shader` and presets, with a search index, Preview and Save through the existing save path. Register `Page::Shaders` in the enum, `ALL`, `name` (`"shaders"`), `title` (`"Shaders"`), `icon` (`"applications-graphics-symbolic"`), `search_terms`, `build`, the sidebar group at `gui/mod.rs:1248-1263` and `edit_in_place` at `gui/mod.rs:1291`.

- [ ] **Step 4: Run it to verify it passes**

Run: `xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml shaders_page_builds`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/src/gui/pages/shaders.rs loom-settings/src/gui/pages/mod.rs loom-settings/src/gui/mod.rs
git commit -m "feat(settings): shaders page"
```

---

### Task 4: Workspaces page with runtime list

**Files:**
- Create: `loom-settings/src/gui/pages/workspaces.rs`
- Modify: `loom-settings/src/gui/pages/mod.rs`, `loom-settings/src/gui/mod.rs`, `loom-settings/src/integrations.rs`

**Interfaces:**
- Consumes: `niri_json` (`integrations.rs`), `catalog_for`.
- Produces: `pub fn workspaces(runner: &dyn CommandRunner) -> Result<Vec<WorkspaceSummary>, IntegrationError>` and `pub struct WorkspaceSummary { pub id: u64, pub idx: u8, pub name: Option<String>, pub output: Option<String>, pub is_active: bool, pub is_focused: bool }`; `Page::Workspaces`.

- [ ] **Step 1: Write the failing tests**

```rust
// integrations.rs tests, following parses_hdr_outputs_and_maps_the_runtime_command
#[test]
fn parses_niri_workspaces_json() {
    let niri = niri_program();
    let runner = ScriptedRunner::new().on(
        &niri,
        &["msg", "--json", "workspaces"],
        CommandResult::output(
            niri.as_str(),
            vec!["msg", "--json", "workspaces"],
            0,
            r#"[{"id":1,"idx":1,"name":"chat","output":"eDP-1","is_active":true,"is_focused":true,"active_window_id":null}]"#,
            "",
        ),
    );
    let list = workspaces(&runner).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name.as_deref(), Some("chat"));
    assert!(list[0].is_focused);
}
```

- [ ] **Step 2: Run it to verify it fails**

Run: `cargo test --manifest-path loom-settings/Cargo.toml parses_niri_workspaces_json`
Expected: FAIL (`workspaces` not defined).

- [ ] **Step 3: Implement**

`workspaces` calls `niri_json(runner, &["msg", "--json", "workspaces"])` and deserializes into `WorkspaceSummary` (field `active_window_id` ignored). `workspaces.rs` shows the named-workspace catalog rows (hidden toggle, add/remove block) plus a read-only list of runtime workspaces from `workspaces()`, refreshing on demand. Register `Page::Workspaces` like Task 3 (`name "workspaces"`, `title "Workspaces"`, icon `"view-grid-symbolic"`, `edit_in_place`).

- [ ] **Step 4: Run it to verify it passes**

Run: `cargo test --manifest-path loom-settings/Cargo.toml parses_niri_workspaces_json`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/src/gui/pages/workspaces.rs loom-settings/src/gui/pages/mod.rs loom-settings/src/gui/mod.rs loom-settings/src/integrations.rs
git commit -m "feat(settings): workspaces page"
```

---

### Task 5: `loom-monitor mirror` and Displays UI

**Files:**
- Modify: `loom-monitor/src/main.rs`, `loom-settings/src/integrations.rs`, `loom-settings/src/gui/pages/displays.rs`, `packaging/scripts/generate-completions.py`
- Test: `loom-monitor/src/main.rs` (unit tests), `loom-settings/src/integrations.rs` (`ScriptedRunner`)

**Interfaces:**
- Consumes: `OutputProfile.mirror` (`loom-monitor/src/schema.rs:207-209`), `mirror::sync` (`loom-monitor/src/mirror.rs:197`), `Tool::Monitor`.
- Produces:
  - CLI: `loom-monitor mirror set --profile NAME --output OUT --mirror-of SRC [--dry-run] [--json]` and `loom-monitor mirror clear --profile NAME --output OUT`.
  - `fn apply_mirror(store: &mut Store, profile: &str, output: &str, mirror_of: Option<&str>) -> Result<(), String>`
  - `pub fn monitor_mirror_set(runner: &dyn CommandRunner, profile: &str, output: &str, source: &str) -> Result<Value, IntegrationError>`
  - `pub fn monitor_mirror_clear(runner: &dyn CommandRunner, profile: &str, output: &str) -> Result<Value, IntegrationError>`

- [ ] **Step 1: Write the failing tests**

```rust
// loom-monitor/src/main.rs (or the module owning the store)
fn profile_with_outputs(names: &[&str]) -> Profile {
    let mut profile = Profile::default();
    for name in names {
        profile.outputs.insert((*name).to_owned(), OutputProfile::default());
    }
    profile
}

#[test]
fn mirror_set_updates_the_profile() {
    let mut store = Store::default();
    store.insert("desk", profile_with_outputs(&["eDP-1", "HDMI-1"]));
    apply_mirror(&mut store, "desk", "HDMI-1", Some("eDP-1")).unwrap();
    assert_eq!(
        store.get("desk").unwrap().outputs["HDMI-1"].mirror.as_deref(),
        Some("eDP-1")
    );
}

#[test]
fn mirror_rejects_a_missing_source() {
    let mut store = Store::default();
    store.insert("desk", profile_with_outputs(&["eDP-1", "HDMI-1"]));
    assert!(apply_mirror(&mut store, "desk", "HDMI-1", Some("DP-9")).is_err());
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --manifest-path loom-monitor/Cargo.toml mirror_set_updates_the_profile mirror_rejects_a_missing_source`
Expected: FAIL (`apply_mirror` not defined).

- [ ] **Step 3: Implement**

Add a `mirror` positional branch next to `"position"`/`"arrange"` (`loom-monitor/src/main.rs:411-412`) with `set`/`clear` sub-verbs and the flags above. `apply_mirror` loads the store, finds the profile, validates the target exists and is not the output itself, sets/clears `OutputProfile.mirror`, saves, and (unless `--dry-run`) reuses `mirror::sync`. `--json` emits the standard envelope. Add the commands to the `loom-monitor` table in `packaging/scripts/generate-completions.py`, then regenerate completions.

In settings: `monitor_mirror_set/clear` call `run_tool(runner, Tool::Monitor, &["mirror", ...])` and parse JSON. The Displays arrangement editor gets a "Mirror of" combo per output bound to the selected profile, with the same validation message the CLI returns.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path loom-monitor/Cargo.toml mirror_ && python3 packaging/scripts/generate-completions.py --check`
Expected: PASS and completions in sync.

- [ ] **Step 5: Commit**

```bash
git add loom-monitor/src/main.rs loom-settings/src/integrations.rs loom-settings/src/gui/pages/displays.rs packaging/scripts/generate-completions.py packaging/completions
git commit -m "feat(monitor): mirror command and displays control"
```

---

### Task 6: `auto-hdr-pick --remove`

**Files:**
- Modify: `src/bin/loomctl/auto_hdr_pick.rs`, `src/bin/loomctl/main.rs`, `loom-settings/src/integrations.rs`, `loom-settings/src/gui/pages/displays.rs`, `packaging/scripts/generate-completions.py`

**Interfaces:**
- Consumes: `auto-hdr.json` state and the generated `cfg/auto-hdr.kdl` (see `apply` in `auto_hdr_pick.rs`).
- Produces: `loomctl auto-hdr-pick --remove APP_ID`; `pub fn auto_hdr_rules() -> Result<Vec<AutoHdrRule>, IntegrationError>` and `pub fn auto_hdr_remove(runner: &dyn CommandRunner, app_id: &str) -> Result<(), IntegrationError>`.

- [ ] **Step 1: Write the failing tests** for the pure regeneration helper:

```rust
#[test]
fn removing_an_app_drops_its_rule_and_keeps_the_rest() {
    let json = r#"{"steam_app_1":{"reference":300.0},"firefox":{"reference":203.0}}"#;
    let (json, kdl) = remove_app(json, "steam_app_1").unwrap();
    assert!(!json.contains("steam_app_1"));
    assert!(json.contains("firefox"));
    assert!(!kdl.contains("steam_app_1"));
    assert!(kdl.contains("firefox"));
}
```

- [ ] **Step 2: Run it to verify it fails**

Run: `cargo test --bin loomctl removing_an_app_drops_its_rule_and_keeps_the_rest`
Expected: FAIL (`remove_app` not defined).

- [ ] **Step 3: Implement**

Refactor the existing KDL generation into `pub(crate) fn render_kdl(state: &Value) -> String`, then add `remove_app(json_text, app_id) -> Result<(String, String), String>` that deletes the entry and re-renders. Extend `Invocation` with `Remove { app_id: String }`, parse `--remove APP_ID` (mutually exclusive with `--reference`/`--app-id` in run mode), update the usage string in `main.rs`, and write the JSON + KDL with the same atomic/backup path as `apply`. The settings function runs `loomctl` with `["auto-hdr-pick", "--remove", app_id]`; the Displays Auto HDR section lists rules from the JSON and offers remove with confirmation.

- [ ] **Step 4: Run it to verify it passes**

Run: `cargo test --bin loomctl removing_an_app_drops_its_rule_and_keeps_the_rest`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/bin/loomctl/auto_hdr_pick.rs src/bin/loomctl/main.rs loom-settings/src/integrations.rs loom-settings/src/gui/pages/displays.rs packaging/scripts/generate-completions.py packaging/completions
git commit -m "feat(loomctl): remove Auto HDR apps"
```

---

### Task 7: Automation window workflows

**Files:**
- Modify: `loom-settings/src/gui/pages/automation.rs`, `loom-settings/src/integrations.rs`
- Test: `loom-settings/src/integrations.rs`

**Interfaces:**
- Consumes: `companion_run(runner, namespace, action, params, dry_run)` (`integrations.rs:3444`).
- Produces: `pub fn companion_windows(runner: &dyn CommandRunner) -> Result<Vec<CompanionWindow>, IntegrationError>` with `pub struct CompanionWindow { pub id: u64, pub title: String, pub app_id: String, pub sticky: bool, pub staged: bool, pub scratchpad: Option<String> }`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn lists_sticky_and_staged_windows() {
    let runner = ScriptedRunner::new()
        .on(
            "loom-companion",
            &["call", "windows", "list-sticky"],
            CommandResult::output(
                "loom-companion",
                vec!["call", "windows", "list-sticky"],
                0,
                r#"{"kind":"ok","sticky":[{"id":7,"title":"Term","app_id":"foot","sticky":true}]}"#,
                "",
            ),
        )
        .on(
            "loom-companion",
            &["call", "stage", "list"],
            CommandResult::output(
                "loom-companion",
                vec!["call", "stage", "list"],
                0,
                r#"{"kind":"ok","windows":[{"id":8,"title":"Chat","app_id":"fractal","staged":true}]}"#,
                "",
            ),
        );
    let windows = companion_windows(&runner).unwrap();
    assert_eq!(windows.len(), 2);
    assert!(windows[0].sticky);
    assert!(windows[1].staged);
}
```

- [ ] **Step 2: Run it to verify it fails**

Run: `cargo test --manifest-path loom-settings/Cargo.toml lists_sticky_and_staged_windows`
Expected: FAIL (`companion_windows` not defined).

- [ ] **Step 3: Implement**

`companion_windows` calls `companion_run` for `windows list-sticky`, `stage list` and `scratchpad list`, merges by window id and maps errors to `IntegrationError`. The Automation page adds a "Windows" group: one row per window with Sticky toggle (`windows toggle-sticky`), Stage toggle (`stage toggle`), Scratchpad assign (`scratchpad assign`) and a refresh; every action goes through `companion_run` and refreshes on success.

- [ ] **Step 4: Run it to verify it passes**

Run: `cargo test --manifest-path loom-settings/Cargo.toml lists_sticky_and_staged_windows`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/src/gui/pages/automation.rs loom-settings/src/integrations.rs
git commit -m "feat(settings): companion window workflows"
```

---

### Task 8: Pass-chain and multi-line shader editor

**Files:**
- Modify: `loom-settings/src/lib.rs`, `loom-settings/src/catalog.rs`, `loom-settings/src/gui/pages/shaders.rs`
- Test: `loom-settings/src/lib.rs`, `loom-settings/src/catalog.rs`

**Interfaces:**
- Consumes: `scan`, `Kind`, `catalog_for`, the Shaders page (Task 3).
- Produces: `Kind::Multiline`; `pub fn set_pass_chain(text: &str, parent_path: &str, raw: &str) -> Result<String, PatchError>`; catalog rows `global-shader.pass-chain`, `region-shader.pass-chain`, `output "<name>".shader.pass-chain` of kind `Multiline`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn replaces_a_whole_pass_chain() {
    let text = "global-shader {\n    enable\n    pass {\n        path \"/a.frag\"\n    }\n    pass {\n        path \"/b.frag\"\n    }\n    redraw \"auto\"\n}\n";
    let out = set_pass_chain(text, "global-shader", "    pass {\n        path \"/c.frag\"\n    }").unwrap();
    assert!(!out.contains("/a.frag"));
    assert!(!out.contains("/b.frag"));
    assert!(out.contains("/c.frag"));
    assert!(out.contains("redraw \"auto\""));
}
```

- [ ] **Step 2: Run it to verify it fails**

Run: `cargo test --manifest-path loom-settings/Cargo.toml replaces_a_whole_pass_chain`
Expected: FAIL (`set_pass_chain` not defined).

- [ ] **Step 3: Implement**

Find every direct `pass` child block of the parent in the scan, replace the span from the first block start to the last block end with the re-indented raw lines, and validate the round trip. Apply the same treatment to repeated `region-shader` blocks: the flat `region-shader.*` rows resolve to the first block only, so expose the repeated set through the same multi-line raw editor. Also make `scan` handle children written on a block's header line (`workspace "chat" { hidden true` / `}`) so `patch` edits such a block instead of appending a duplicate workspace. Add `Kind::Multiline` and handle it in every `match` over `Kind`: the CLI rejects it for `set` unless `--raw`, the GUI renders a `TextView` row. Catalog rows call `set_pass_chain`.

- [ ] **Step 4: Run it to verify it passes**

Run: `cargo test --manifest-path loom-settings/Cargo.toml replaces_a_whole_pass_chain`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-settings/src/lib.rs loom-settings/src/catalog.rs loom-settings/src/gui/pages/shaders.rs
git commit -m "feat(settings): pass-chain editor"
```

---

### Task 9: Docs and full verification

**Files:**
- Modify: `loom-settings/README.md`, `loom-monitor/README.md`, `docs/COMPANION.md` (only the commands that changed)

- [ ] **Step 1: Update the docs**

Add `Shaders` and `Workspaces` to the page table, `mirror set|clear` to loom-monitor's command list, `auto-hdr-pick --remove` to the Auto HDR docs, and the `loomctl` forms of both.

- [ ] **Step 2: Run the full verification**

```sh
cargo test --manifest-path loom-settings/Cargo.toml
cargo test --manifest-path loom-settings/Cargo.toml --no-default-features
xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml
cargo test --manifest-path loom-monitor/Cargo.toml
cargo test -p niri-config
python3 packaging/scripts/generate-completions.py --check
cargo fmt --check --manifest-path loom-settings/Cargo.toml
cargo clippy --manifest-path loom-settings/Cargo.toml --all-targets
```

Expected: all pass; the widget tests run under Xvfb, not skipped.

- [ ] **Step 3: Commit**

```bash
git add loom-settings/README.md loom-monitor/README.md docs/COMPANION.md
git commit -m "docs: record the new settings coverage"
```
