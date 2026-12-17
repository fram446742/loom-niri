# Settings plugins page Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show the companion's loaded plugins in `loom-settings` and let the user enable/disable/reload them, without the GUI ever editing the companion's config file.

**Architecture:** `integrations.rs` gains thin helpers over the companion's `plugins.*` actions (`list`, `enable`, `disable`, `reload`); the Automation page gains a Plugins group with one row per plugin and action buttons. The companion stays the owner of its config.

**Tech Stack:** Rust 2024 (MSRV 1.95), GTK4/libadwaita, serde_json.

**Spec:** `docs/superpowers/specs/2026-12-09-settings-gui-coverage-design.md` (GUI frontend rule: each app remains the authority for its own config).

## Global Constraints

- The GUI writes only through the companion's CLI/actions; never `loom-companion/config.json`.
- Every external command goes through `CommandRunner`.
- Errors from the companion are surfaced in the UI, never swallowed into a fake success.
- No new external dependency.
- `xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml`, `cargo fmt --check` and `cargo clippy --all-targets` clean.

## Review Focus

1. The companion daemon is not running: the group shows an error row, not an empty success.
2. A plugin in `Failed` state: shown with its error, and the Reload button works.
3. A config reload changes the plugin list: Refresh re-reads it.
4. Enable/disable on an unknown id: the companion's error is shown verbatim.
5. The GUI never writes `loom-companion/config.json`.

---

### Task 1: Companion plugin helpers

**Files:**
- Modify: `loom-settings/src/integrations.rs`
- Test: `loom-settings/src/integrations.rs` (ScriptedRunner)

**Interfaces:**
- Consumes: `companion_run` (`integrations.rs`), `Tool::Companion`.
- Produces:
  - `pub struct CompanionPlugin { pub id: String, pub state: String, pub runtime: String }`
  - `pub fn companion_plugins(runner: &dyn CommandRunner) -> Result<Vec<CompanionPlugin>, IntegrationError>` via `plugins list`.
  - `pub fn companion_plugin_action(runner: &dyn CommandRunner, id: &str, action: &str) -> Result<Value, IntegrationError>` for `enable`/`disable`/`reload`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn parses_the_plugins_context() {
    let runner = ScriptedRunner::new().on(
        "loom-companion",
        &["call", "plugins", "list"],
        CommandResult::output(
            "loom-companion",
            vec!["call", "plugins", "list"],
            0,
            r#"{"kind":"ok","plugins":[{"id":"echo","state":"Loaded","runtime":"Service"},{"id":"boom","state":{"Failed":"timeout"},"runtime":"Compiled"}]}"#,
            "",
        ),
    );
    let plugins = companion_plugins(&runner).unwrap();
    assert_eq!(plugins.len(), 2);
    assert_eq!(plugins[0].id, "echo");
    assert_eq!(plugins[1].state, "Failed: timeout");
}
```

- [ ] **Step 2: Run it to verify it fails** `cargo test --manifest-path loom-settings/Cargo.toml parses_the_plugins_context`.
- [ ] **Step 3: Implement** over `companion_run`, mapping `{"kind":"error"}` to `IntegrationError` (already done by `companion_run`) and flattening the state enum (`Loaded`, `Disabled`, `Failed: <message>`).
- [ ] **Step 4: Run the tests to verify they pass** `cargo test --manifest-path loom-settings/Cargo.toml plugins`.
- [ ] **Step 5: Commit** `git commit -m "feat(settings): companion plugin helpers"`.

---

### Task 2: Plugins group in the Automation page

**Files:**
- Modify: `loom-settings/src/gui/pages/automation.rs`
- Test: `loom-settings/src/gui/mod.rs` (`gui_workflows`)

**Interfaces:**
- Consumes: `companion_plugins`, `companion_plugin_action`.
- Produces: a "Plugins" group with a Refresh action, one row per plugin (id, runtime, state chip) and Enable/Disable/Reload buttons; an error row when the daemon is unreachable.

- [ ] **Step 1: Write the failing widget assertions**: with a scripted runner the group lists two plugins; clicking Reload calls `loom-companion call plugins reload '{"id":"echo"}'`; an unreachable companion shows an error row.
- [ ] **Step 2: Run under Xvfb → FAIL.**
- [ ] **Step 3: Implement**, refreshing the group after each action.
- [ ] **Step 4: Run under Xvfb → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): plugins group"`.

---

### Task 3: Docs and full verification

**Files:**
- Modify: `loom-settings/README.md`

- [ ] **Step 1: Document** the Plugins group and what it cannot do (no config editing).
- [ ] **Step 2: Run the full verification**

```sh
cargo test --manifest-path loom-settings/Cargo.toml
xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml
cargo fmt --check --manifest-path loom-settings/Cargo.toml
cargo clippy --manifest-path loom-settings/Cargo.toml --all-targets
python3 packaging/scripts/generate-completions.py --check
```

- [ ] **Step 3: Commit** `git commit -m "docs: record the plugins page"`.
