# Wallpaper scene editor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One scene selector, a draft editor with Save/Revert, list-based editing and multi-image picking in the Wallpaper settings page, backed by per-workspace and per-monitor image/playlist targets in `loom-wallpaper`.

**Architecture:** `loom-wallpaper` gains a `playlists` map keyed by target and an output-aware `resolve_at`; its CLI gains `--for <target>` on the playlist verbs. `loom-settings` gains integration helpers over the CLI JSON and rebuilds the Wallpaper page around one shared selection and a draft.

**Tech Stack:** Rust 2024 (MSRV 1.95), serde_json, GTK4/libadwaita.

**Spec:** `docs/superpowers/specs/2026-12-11-wallpaper-scene-editor-design.md`

## Global Constraints

- The tool owns its config: the GUI writes only through `loom-wallpaper` CLI/JSON.
- Existing scene files keep working: bare workspace keys and the scene-level playlist.
- No new external dependency.
- `cargo test --workspace`, `cargo fmt --check` and `cargo clippy --all-targets` clean.
- Every option exists in the config file, the CLI and the GUI.

## Review Focus

1. A scene with only legacy keys/playlist: resolution is unchanged.
2. The same workspace on two monitors with different targets: each output gets its own image.
3. A target that has both an image and a playlist: the documented priority applies.
4. Multi-select with one file vs several: image vs playlist, and the other kind is cleared.
5. Save with one failing CLI step: the error is reported per step and the rest of the draft is not silently lost.

---

### Task 1: Store v2 and target resolution

**Files:**
- Modify: `loom-wallpaper/src/lib.rs`
- Test: `loom-wallpaper/src/lib.rs` (test module)

**Interfaces:**
- Consumes: `Playlist` (`schedule.rs`), `Store`, `Scene`.
- Produces:
  - `Scene.playlists: BTreeMap<String, Playlist>` (serde default, skip when empty).
  - `pub fn target_key(workspace: Option<&str>, output: Option<&str>) -> Option<String>`: `Some("default")` when both are none, `Some("workspace:<w>")`, `Some("output:<o>")`, `Some("output:<o>/workspace:<w>")`.
  - `pub fn resolve_at<'a>(scene: &'a Scene, workspace: Option<&str>, output: Option<&str>, minute_of_day: u32, now: u64) -> Option<&'a String>` (replaces the old signature; `plan_for_outputs_at` passes the output name).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn resolution_prefers_the_most_specific_target() {
    let mut scene = Scene::default();
    scene.wallpapers.insert("default".into(), "/default.png".into());
    scene.wallpapers.insert("output:DP-1".into(), "/dp1.png".into());
    scene.wallpapers.insert("workspace:chat".into(), "/chat.png".into());
    scene.wallpapers.insert("output:DP-1/workspace:chat".into(), "/chat-dp1.png".into());
    assert_eq!(resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(), "/chat-dp1.png");
    assert_eq!(resolve_at(&scene, Some("chat"), Some("HDMI-1"), 0, 0).unwrap(), "/chat.png");
    assert_eq!(resolve_at(&scene, Some("web"), Some("DP-1"), 0, 0).unwrap(), "/dp1.png");
    assert_eq!(resolve_at(&scene, Some("web"), Some("HDMI-1"), 0, 0).unwrap(), "/default.png");
}

#[test]
fn legacy_scene_playlist_is_the_last_fallback() {
    let mut scene = Scene::default();
    scene.playlist = Some(Playlist { images: vec!["/p1.png".into()], interval_secs: 10, shuffle: false });
    assert_eq!(resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(), "/p1.png");
    scene.playlists.insert("workspace:chat".into(), Playlist { images: vec!["/p2.png".into()], interval_secs: 10, shuffle: false });
    assert_eq!(resolve_at(&scene, Some("chat"), Some("DP-1"), 0, 0).unwrap(), "/p2.png");
}

#[test]
fn serialises_without_the_new_map_when_empty() {
    let json = serde_json::to_string(&Scene::default()).unwrap();
    assert!(!json.contains("playlists"));
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p loom-wallpaper resolution_prefers`
Expected: FAIL (wrong `resolve_at` arity / no `playlists`).

- [ ] **Step 3: Implement**

Add the map and `target_key`; extend `resolve_at` with the priority from the design; update `plan_for_outputs_at` and every caller (`grep -rn "resolve_at(" loom-wallpaper/`). Keep the legacy bare-key meaning in a small `target_candidates` helper.

- [ ] **Step 4: Run the tests to verify they pass** `cargo test --manifest-path loom-wallpaper/Cargo.toml`.
- [ ] **Step 5: Commit** `git commit -m "feat(wallpaper): per-target images and playlists"`.

---

### Task 2: CLI `--for <target>`

**Files:**
- Modify: `loom-wallpaper/src/main.rs`
- Test: `loom-wallpaper/src/main.rs` (test module) and the usage string

**Interfaces:**
- Produces:
  - `scene playlist <scene> [--for <target>] add|remove|list|interval|shuffle`; JSON gains `"target": <target-or-null>`; `scene show <scene>` already prints the whole scene (verify it includes both maps).
  - `fn edit_playlist(store: &mut Store, scene: &str, target: Option<&str>, verb: &str, arg: Option<&str>) -> Result<Value, String>` in `main.rs`, called by the argument handler so the behaviour is testable without a store file.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn playlist_for_a_target_edits_that_target() {
    let mut store = Store {
        enabled: true,
        active: Some("desk".into()),
        scenes: BTreeMap::from([("desk".into(), Scene::default())]),
        ..Default::default()
    };
    let out = edit_playlist(&mut store, "desk", Some("output:DP-1"), "add", Some("/a.png")).unwrap();
    assert_eq!(out["target"], "output:DP-1");
    assert!(store.scenes["desk"].playlists.contains_key("output:DP-1"));
    assert!(store.scenes["desk"].playlist.is_none());
}
```

- [ ] **Step 2: Run it to verify it fails** `cargo test -p loom-wallpaper playlist_for_a_target`.
- [ ] **Step 3: Implement** the flag parsing (before the verb), target-aware playlist lookup in each verb, and the usage text.
- [ ] **Step 4: Run the tests to verify they pass** `cargo test --manifest-path loom-wallpaper/Cargo.toml`.
- [ ] **Step 5: Commit** `git commit -m "feat(wallpaper): playlist --for target"`.

---

### Task 3: Settings integration helpers

**Files:**
- Modify: `loom-settings/src/integrations.rs`
- Test: `loom-settings/src/integrations.rs` (ScriptedRunner tests)

**Interfaces:**
- Consumes: `Tool::Wallpaper`, `tool_json`.
- Produces:
  - `pub struct WallpaperTarget { pub key: String, pub image: Option<String>, pub playlist: Option<WallpaperPlaylist> }`
  - `pub struct WallpaperPlaylist { pub images: Vec<String>, pub interval_secs: u64, pub shuffle: bool }`
  - `pub fn wallpaper_targets(runner: &dyn CommandRunner, scene: &str) -> Result<Vec<WallpaperTarget>, IntegrationError>`
  - `pub fn wallpaper_set_target_image(runner: &dyn CommandRunner, scene: &str, target: &str, image: &str) -> Result<Value, IntegrationError>`
  - `pub fn wallpaper_clear_target(runner: &dyn CommandRunner, scene: &str, target: &str) -> Result<Value, IntegrationError>`
  - `pub fn wallpaper_playlist(runner: &dyn CommandRunner, scene: &str, target: &str, verb: &str, arg: Option<&str>) -> Result<Value, IntegrationError>`

- [ ] **Step 1: Write the failing test** with a captured `scene show` JSON fixture containing both maps, asserting `wallpaper_targets` returns image and playlist per key.
- [ ] **Step 2: Run it to verify it fails.**
- [ ] **Step 3: Implement** over the CLI, mapping errors to `IntegrationError`.
- [ ] **Step 4: Run the tests to verify they pass** `cargo test --manifest-path loom-settings/Cargo.toml wallpaper`.
- [ ] **Step 5: Commit** `git commit -m "feat(settings): wallpaper target helpers"`.

---

### Task 4: One scene selector and scene actions

**Files:**
- Modify: `loom-wallpaper/src/main.rs` (scene create/rename/duplicate verbs), `loom-settings/src/integrations.rs`, `loom-settings/src/gui/pages/wallpaper.rs`
- Test: `loom-settings/src/gui/mod.rs` (`gui_workflows`), `loom-wallpaper/src/main.rs`

**Interfaces:**
- Consumes: `wallpaper_scenes`, `wallpaper_scene_use`, the scene CLI verbs.
- Produces:
  - CLI: `scene create <name>`, `scene rename <old> <new>`, `scene duplicate <src> <dst>` (the store stays the owner; errors for duplicate/missing names).
  - Integration: `wallpaper_scene_create/rename/duplicate(runner, …) -> Result<Value, IntegrationError>`.
  - GUI: a single `adw::ComboRow` shared by every group, plus a menu button with New / Duplicate / Rename / Delete.

- [ ] **Step 1: Write the failing widget assertions**: one combo with title "Scene" exists on the page; the export combo is gone; a "New scene" menu action exists.
- [ ] **Step 2: Run under Xvfb → FAIL.**
- [ ] **Step 3: Implement**, removing the duplicate selectors in `scene_editor` and Export and routing them through the shared selection.
- [ ] **Step 4: Run under Xvfb → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): one wallpaper scene selector"`.

---

### Task 5: Draft editor with Save/Revert and list-based entries

**Files:**
- Modify: `loom-settings/src/gui/pages/wallpaper.rs`
- Test: `loom-settings/src/gui/mod.rs`

**Interfaces:**
- Produces: a `WallpaperDraft` struct held in `Rc<RefCell<…>>`: `{ target: String, image: Option<String>, playlist: Option<WallpaperPlaylist>, fit, backdrop, transition, easing, random }`; Save applies it through the CLI in order and collects per-step errors; Revert reloads from `wallpaper_targets`.

- [ ] **Step 1: Failing assertions**: editing a playlist interval does not call the runner until Save; Save calls `scene playlist … interval`; Revert restores the loaded value.
- [ ] **Step 2: Run → FAIL.**
- [ ] **Step 3: Implement** the draft, the playlist list (add/remove/move) and the time-rule list (add/remove), replacing the index entry rows.
- [ ] **Step 4: Run → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): wallpaper draft editor"`.

---

### Task 6: Multi-image picker, share toggles and target selectors

**Files:**
- Modify: `loom-wallpaper/src/main.rs` (playlist `move` verb), `loom-settings/src/integrations.rs`, `loom-settings/src/gui/pages/wallpaper.rs`
- Test: `loom-settings/src/gui/mod.rs`, `loom-wallpaper/src/main.rs`

**Interfaces:**
- Produces:
  - `fn pick_images(parent: &impl IsA<gtk::Window>) -> Vec<PathBuf>` using `gtk::FileDialog::open_multiple`.
  - `scene playlist <scene> [--for <target>] move <from> <to>` and `wallpaper_playlist_move(runner, scene, target, from, to) -> Result<Value, IntegrationError>`, so the Up/Down buttons persist without replacing the whole playlist.
  - The two `AdwSwitchRow`s; the per-workspace/per-monitor rows derived from `wallpaper_targets`.

- [ ] **Step 1: Failing assertions**: with both toggles on, one target row exists; with both off, one row per runtime workspace/output pair; picking several files adds them to the playlist and clears the image.
- [ ] **Step 2: Run → FAIL.**
- [ ] **Step 3: Implement** the picker (one file → image, several → playlist) and the toggles driving the visible rows.
- [ ] **Step 4: Run → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): wallpaper multi-image and targets"`.

---

### Task 7: Docs and full verification

**Files:**
- Modify: `loom-settings/README.md`, `loom-wallpaper/README.md`, `docs/wiki/Window-Effects.md` (or the wallpaper page if it exists)

- [ ] **Step 1: Document** the target keys, the priority order, `--for`, the share toggles and the draft.
- [ ] **Step 2: Run the full verification**

```sh
cargo test --workspace
cargo test --manifest-path loom-settings/Cargo.toml
xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml
cargo fmt --all --check
cargo clippy --workspace --all-targets
python3 packaging/scripts/generate-completions.py --check
```

- [ ] **Step 3: Commit** `git commit -m "docs: wallpaper scene editor"`.
