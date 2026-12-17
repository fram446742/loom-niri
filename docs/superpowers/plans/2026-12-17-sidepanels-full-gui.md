# Sidepanels full GUI coverage Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every field of `loom-sidepanels`' config file is visible and editable in `loom-settings`: panel scalars, rows, per-output overrides, profiles and behaviour rules.

**Architecture:** `integrations.rs` gains typed views mirroring the sidepanels JSON plus atomic, backed-up writers (the same pattern as the existing toggle writers). The Side panels page gains tabs: Panels (list + form), Rows (per panel), Outputs, Profiles, Rules. `loom-sidepanels` stays the owner of its file; the GUI edits it explicitly.

**Tech Stack:** Rust 2024 (MSRV 1.95), serde_json, GTK4/libadwaita.

**Spec:** `docs/superpowers/specs/2026-12-09-settings-gui-coverage-design.md` (each app remains the authority for its own config).

## Global Constraints

- The GUI edits `loom-settings`' target file atomically with a timestamped backup, never silently.
- Unknown JSON fields are preserved on write (parse into `serde_json::Value`, patch the known field, write back).
- Every option exists in the config file, the CLI where the tool has one, and the GUI.
- No new external dependency.
- `xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml`, `cargo fmt --check` and `cargo clippy --all-targets` clean.

## Review Focus

1. A config with unknown/future fields: editing one panel field leaves the rest byte-identical.
2. A v1 legacy config (bare panel object): read and migrated display without data loss.
3. Two outputs with overrides: editing one leaves the other alone.
4. A panel with many rows and module actions: reorder/add/remove keeps every row.
5. A malformed config: the page shows an error row and writes nothing.

---

### Task 1: Typed sidepanels config view

**Files:**
- Modify: `loom-settings/src/integrations.rs`
- Test: `loom-settings/src/integrations.rs`

**Interfaces:**
- Consumes: `sidepanels_path`, `IntegrationError`.
- Produces:
  - `pub struct SidepanelsConfigView { pub version: u32, pub enabled: bool, pub active_profile: Option<String>, pub outputs: BTreeMap<String, SidepanelsOverrides>, pub panels: Vec<SidepanelsPanel>, pub profiles: BTreeMap<String, Vec<SidepanelsPanel>>, pub rules: Vec<SidepanelsRule> }`
  - `pub struct SidepanelsPanel { pub output: Option<String>, pub side: String, pub width: u32, pub margin: u32, pub padding: u32, pub row_height: u32, pub title: String, pub height: Option<u32>, pub auto_hide: bool, pub reveal: u32, pub floating: bool, pub theme: Value, pub rows: Vec<Value> }`
  - `pub struct SidepanelsOverrides { pub side: Option<String>, pub width: Option<u32>, pub margin: Option<u32>, pub padding: Option<u32>, pub row_height: Option<u32>, pub title: Option<String>, pub theme: Value }`
  - `pub struct SidepanelsRule { pub app: String, pub workspace: Option<String>, pub show: Vec<String>, pub hide: Vec<String>, pub order: Vec<String> }`
  - `pub fn read_sidepanels_full(path: &Path) -> Result<Option<SidepanelsConfigView>, IntegrationError>` (None when the file is missing; the page offers `loom-sidepanels --init`)

- [ ] **Step 1: Write the failing test** with a fixture (`loom-settings/tests/fixtures/sidepanels-config.json`) containing two panels (one with auto_hide/floating/height), a row, an output override, a profile and a rule; assert every scalar field and the raw `theme`/`rows`.
- [ ] **Step 2: Run it to verify it fails** `cargo test --manifest-path loom-settings/Cargo.toml sidepanels_full`.
- [ ] **Step 3: Implement** the view types and the reader (missing file = defaults; malformed = IntegrationError).
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): typed sidepanels config view"`.

---

### Task 2: Panel scalar writers

**Files:**
- Modify: `loom-settings/src/integrations.rs`
- Test: `loom-settings/src/integrations.rs`

**Interfaces:**
- Produces:
  - `pub fn set_panel_field(path: &Path, index: usize, field: &str, value: &str) -> Result<(), IntegrationError>` (string/number/bool encoded from the field's type)
  - `pub fn add_panel(path: &Path) -> Result<usize, IntegrationError>`
  - `pub fn remove_panel(path: &Path, index: usize) -> Result<(), IntegrationError>`
  - `pub fn move_panel(path: &Path, from: usize, to: usize) -> Result<(), IntegrationError>`

- [ ] **Step 1: Write the failing tests**: set `auto_hide` true, `width` 320, `title` "BAR", `side` "right"; add a panel (defaults), remove and move it; a field with an unknown name is an error; after each write the file still parses and unknown sibling fields survive.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** over `serde_json::Value`, writing atomically with a `.bak-<epoch>` backup (reuse the existing helper used by `set_bar_enabled`).
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): sidepanels panel writers"`.

---

### Task 3: Row editors

**Files:**
- Modify: `loom-settings/src/integrations.rs`
- Test: `loom-settings/src/integrations.rs`

**Interfaces:**
- Produces:
  - `pub fn add_row(path: &Path, panel: usize, row: &Value) -> Result<usize, IntegrationError>`
  - `pub fn remove_row(path: &Path, panel: usize, row: usize) -> Result<(), IntegrationError>`
  - `pub fn move_row(path: &Path, panel: usize, from: usize, to: usize) -> Result<(), IntegrationError>`
  - `pub fn set_row_field(path: &Path, panel: usize, row: usize, field: &str, value: &str) -> Result<(), IntegrationError>` for `label`, `icon`, `command`, `separator`, `workspaces`, `apps`; `module`/`click`/`scroll-up`/`scroll-down` are edited as raw JSON through `set_row_raw`.

- [ ] **Step 1: Write the failing tests** for add/remove/move and each scalar field, plus raw JSON for a module and a click action; a row with a module survives a label edit.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** with the same atomic writer.
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): sidepanels row editors"`.

---

### Task 4: Output overrides, profiles and rules

**Files:**
- Modify: `loom-settings/src/integrations.rs`
- Test: `loom-settings/src/integrations.rs`

**Interfaces:**
- Produces:
  - `pub fn set_output_override(path: &Path, output: &str, field: &str, value: &str) -> Result<(), IntegrationError>`, `pub fn remove_output_override(path: &Path, output: &str) -> Result<(), IntegrationError>`
  - `pub fn create_profile(path: &Path, name: &str) -> Result<(), IntegrationError>`, `rename_profile`, `delete_profile`, `activate_profile`
  - `pub fn add_rule(path: &Path) -> Result<usize, IntegrationError>`, `remove_rule`, `set_rule_field(path: &Path, index: usize, field: &str, value: &str)`

- [ ] **Step 1: Write the failing tests** for each helper, including duplicate profile names and rule list fields (`show`, `hide`, `order` as comma-separated or JSON arrays).
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): sidepanels outputs, profiles and rules"`.

---

### Task 5: Panels tab

**Files:**
- Modify: `loom-settings/src/gui/pages/sidepanels.rs`
- Test: `loom-settings/src/gui/mod.rs` (`gui_workflows`)

**Interfaces:**
- Consumes: `read_sidepanels_full`, `set_panel_field`, `add_panel`, `remove_panel`, `move_panel`.
- Produces: a Panels tab with a list (side/title/output/size summary) and a form per selected panel with every scalar field (side choice, width/margin/padding/row-height/height integers, title text, auto-hide/floating switches, reveal integer, output text), plus Add/Remove/Up/Down and Save.

- [ ] **Step 1: Failing widget assertions**: the two fixture panels are listed; editing auto-hide and saving calls the integration; Add/Remove update the list.
- [ ] **Step 2: Run under Xvfb → FAIL.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run under Xvfb → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): sidepanels panels tab"`.

---

### Task 6: Rows tab

**Files:**
- Modify: `loom-settings/src/gui/pages/sidepanels.rs`
- Test: `loom-settings/src/gui/mod.rs`

**Interfaces:**
- Consumes: the row editors from Task 3.
- Produces: a Rows tab: panel selector, row list (label/module summary), add/remove/move, a form per row (label, icon, command, separator switch, workspaces/apps text, module and action JSON entries).

- [ ] **Step 1: Failing assertions**: rows are listed for the selected panel; add/move/remove call the CLI helpers; editing a label keeps the module JSON.
- [ ] **Step 2: Run → FAIL.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): sidepanels rows tab"`.

---

### Task 7: Outputs, Profiles and Rules tabs

**Files:**
- Modify: `loom-settings/src/gui/pages/sidepanels.rs`
- Test: `loom-settings/src/gui/mod.rs`

**Interfaces:**
- Consumes: Task 4 helpers.
- Produces: Outputs (one form per output override + remove), Profiles (list, create/rename/activate/delete), Rules (list with app/workspace/show/hide/order fields).

- [ ] **Step 1: Failing assertions** for each tab.
- [ ] **Step 2: Run → FAIL.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): sidepanels outputs, profiles and rules tabs"`.

---

### Task 8: Docs and full verification

**Files:**
- Modify: `loom-settings/README.md`, `loom-sidepanels/README.md`

- [ ] **Step 1: Document** the tabs and the field coverage.
- [ ] **Step 2: Run the full verification**

```sh
cargo test --manifest-path loom-settings/Cargo.toml
xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml
cargo fmt --check --manifest-path loom-settings/Cargo.toml
cargo clippy --manifest-path loom-settings/Cargo.toml --all-targets
python3 packaging/scripts/generate-completions.py --check
```

- [ ] **Step 3: Commit** `git commit -m "docs: sidepanels GUI coverage"`.
