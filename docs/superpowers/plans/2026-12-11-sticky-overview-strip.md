# Sticky overview strip Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Sticky windows get a first-class place in both overviews: grid cells by default in the grid overview, a normalized scrollable strip with configurable order and drag reordering, all mirrored in KDL, IPC and settings.

**Architecture:** `niri-config` gains a `sticky-strip` block under `overview` and `grid-overview`; a pure ordering module and a pure strip-layout module live under `src/layout/`; the overview and grid render paths consume their rects; `niri-ipc` gains two bindable actions; `loom-settings` catalogs the options.

**Tech Stack:** Rust 2024 (MSRV 1.95), knuffel/KDL, Smithay, GTK4/libadwaita for settings.

**Spec:** `docs/superpowers/specs/2026-12-11-sticky-overview-strip-design.md`

## Global Constraints

- Every option exists in KDL, in IPC when it is dynamic, and in the settings GUI.
- Sticky windows belong to the monitor (`Monitor.sticky`), never to a workspace.
- The overview strip is per monitor; the grid strip shows the focused monitor's windows.
- Runtime state (drag order, IPC overrides) is never written back to the config.
- `cargo test --workspace`, `cargo fmt --check` and `cargo clippy --all-targets` clean.
- The `loom-settings` task runs after the catalog plan finishes (same workspace).

## Review Focus

1. A sticky window that is minimized, closed mid-drag, or created after the runtime custom order was seeded.
2. A config with both blocks and repeated `custom-order` blocks: merge order is deterministic.
3. A strip taller than the working area or with a window aspect extreme: layout stays inside the rectangle.
4. Dragging with the strip disabled never moves the window to another workspace or monitor.
5. Runtime override + config reload: the override is transient, the config wins after reload.

---

### Task 1: Config

**Files:**
- Modify: `niri-config/src/misc.rs`, `niri-config/src/lib.rs`
- Test: `niri-config/src/misc.rs`

**Interfaces:**
- Consumes: knuffel derive, `MergeWith`.
- Produces in `misc.rs`:
  - `pub struct StickyStrip { pub enable: bool, pub height: StickyStripHeight, pub placement: StickyStripPlacement, pub order: StickyStripOrder, pub custom_order: Vec<StickyOrderMatch> }`
  - `pub enum StickyStripHeight { Percent(f64), Px(f64) }`
  - `pub enum StickyStripPlacement { Reserve, Overlay }`
  - `pub enum StickyStripOrder { Recent, NewestFirst, OldestFirst, Custom }`
  - `pub struct StickyOrderMatch { pub app_id: Vec<String>, pub title: Option<String>, pub exclude_title: Option<String>, pub floating: Option<bool>, pub output: Option<String> }`
  - `pub struct StickyStripPart { … }` with `#[knuffel(child)]` fields and `custom_order: Option<StickyOrderPart>`.
  - `Overview.sticky_strip: StickyStrip` and `GridOverview.sticky_strip: StickyStrip`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn parses_both_sticky_strip_blocks() {
    let config = Config::parse_mem(r#"
        overview {
            sticky-strip {
                enable
                height "20%"
                placement "overlay"
                order "newest-first"
                custom-order {
                    match app-id="zen" title="(?i)picture-in-picture"
                    match app-id=["mpv","celluloid"] floating=true
                }
            }
        }
        grid-overview {
            sticky-strip {
                height 120
                order "custom"
            }
        }
    "#).unwrap();
    let overview = &config.overview.sticky_strip;
    assert!(overview.enable);
    assert_eq!(overview.height, StickyStripHeight::Percent(20.0));
    assert_eq!(overview.placement, StickyStripPlacement::Overlay);
    assert_eq!(overview.order, StickyStripOrder::NewestFirst);
    assert_eq!(overview.custom_order.len(), 2);
    assert_eq!(overview.custom_order[0].app_id, vec!["zen"]);
    assert_eq!(overview.custom_order[1].floating, Some(true));
    assert_eq!(config.grid_overview.sticky_strip.height, StickyStripHeight::Px(120.0));
}

#[test]
fn sticky_strip_defaults_differ_per_block() {
    let config = Config::default();
    assert!(config.overview.sticky_strip.enable);
    assert_eq!(config.overview.sticky_strip.placement, StickyStripPlacement::Reserve);
    assert!(!config.grid_overview.sticky_strip.enable);
    assert_eq!(config.grid_overview.sticky_strip.placement, StickyStripPlacement::Overlay);
}

#[test]
fn rejects_out_of_range_height_and_unknown_pattern_fields() {
    assert!(Config::parse_mem(r#"overview { sticky-strip { height "2%" } }"#).is_err());
    assert!(Config::parse_mem(r#"overview { sticky-strip { height "5000" } }"#).is_err());
    assert!(Config::parse_mem(r#"overview { sticky-strip { custom-order { match bogus="x" } } }"#).is_err());
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p niri-config parses_both_sticky_strip_blocks`
Expected: FAIL (unknown field `sticky-strip`).

- [ ] **Step 3: Implement**

Add the types with knuffel derives; `StickyStripHeight` parses a quoted `"20%"` or a number (`"120"` or `120`), validating 5-50% and 32-1024 px. `MergeWith<StickyStripPart>` merges fields (`enable` ORs, later `height`/`placement`/`order` win, `custom_order` appends). Defaults: `Overview` sets enable true/reserve; `GridOverview` sets enable false/overlay.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p niri-config`
Expected: PASS.

- [ ] **Step 5: Commit** `git commit -m "feat(config): sticky strip options"`.

---

### Task 2: Ordering model

**Files:**
- Create: `src/layout/sticky_order.rs`
- Modify: `src/layout/mod.rs` (`mod sticky_order;`), `src/layout/floating.rs` (record `sticky_since`/last focus)
- Test: `src/layout/sticky_order.rs`

**Interfaces:**
- Consumes: `niri_config::{StickyStripOrder, StickyOrderMatch}`.
- Produces:
  - `pub struct StickyFacts { pub app_id: String, pub title: String, pub floating: bool, pub output: String }`
  - `pub fn order_sticky<K: Copy + Eq + Ord>(entries: &[(K, StickyFacts, u64, u64)], order: StickyStripOrder, custom: &[K], matches: &[StickyOrderMatch]) -> Vec<K>` where the tuple is `(key, facts, sticky_since, last_focused)` and `K` is the layout's `W::Id`.
  - `FloatingSpace` records `sticky_since` (monotonic counter) when a tile is added and exposes `last_focused`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn order_modes_sort_by_the_right_key() {
    let entries = vec![
        (1, facts("zen", "Picture-in-Picture"), 10, 30),
        (2, facts("mpv", "video"), 20, 10),
        (3, facts("foot", "term"), 30, 20),
    ];
    assert_eq!(order_sticky(&entries, StickyStripOrder::Recent, &[], &[]), vec![1, 3, 2]);
    assert_eq!(order_sticky(&entries, StickyStripOrder::NewestFirst, &[], &[]), vec![3, 2, 1]);
    assert_eq!(order_sticky(&entries, StickyStripOrder::OldestFirst, &[], &[]), vec![1, 2, 3]);
}

#[test]
fn custom_order_uses_match_entries_then_runtime_order() {
    let entries = vec![
        (1, facts("zen", "Picture-in-Picture"), 10, 30),
        (2, facts("mpv", "video"), 20, 10),
    ];
    let matches = vec![StickyOrderMatch { title: Some("(?i)picture".into()), ..Default::default() }];
    assert_eq!(order_sticky(&entries, StickyStripOrder::Custom, &[2], &matches), vec![1, 2]);
    assert_eq!(order_sticky(&entries, StickyStripOrder::Custom, &[2, 1], &matches), vec![2, 1]);
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p niri order_modes_sort_by_the_right_key`
Expected: FAIL (module missing).

- [ ] **Step 3: Implement**

Tie-break every mode by the default workspace order (stable sort). `recent` sorts by `last_focused` descending (never focused = 0, then by `sticky_since`). `custom` first places ids in the runtime list order, then the `match` groups in config order, then the rest in default order; a window matching an earlier group never moves to a later one. `match` fields: `app_id` any-of, `title`/`exclude_title` regex (compile errors are config errors surfaced once), `floating`, `output`.

- [ ] **Step 4: Run the tests to verify they pass** `cargo test -p niri sticky_order`.
- [ ] **Step 5: Commit** `git commit -m "feat(layout): sticky strip ordering"`.

---

### Task 3: Strip layout geometry

**Files:**
- Create: `src/layout/sticky_strip.rs`
- Modify: `src/layout/mod.rs`
- Test: `src/layout/sticky_strip.rs`

**Interfaces:**
- Consumes: `StickyStripHeight`.
- Produces:
  - `pub struct StripLayout { pub strip: Rectangle<f64, Logical>, pub tiles: Vec<(u64, Rectangle<f64, Logical>)>, pub content_width: f64, pub max_scroll: f64 }`
  - `pub fn layout_strip(area: Rectangle<f64, Logical>, height: StickyStripHeight, sizes: &[(u64, f64 /*aspect*/)], scroll: f64) -> StripLayout`
  - `pub fn scroll_step() -> f64` (60 px).

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn tiles_share_the_row_height_and_keep_their_aspect() {
    let area = Rectangle::from_size(Size::new(1000., 600.));
    let layout = layout_strip(area, StickyStripHeight::Percent(15.), &[(1, 16. / 9.), (2, 1.)], 0.);
    assert_eq!(layout.strip.size.h, 90.);
    assert_eq!(layout.tiles[0].1.size.h, 90.);
    assert!((layout.tiles[0].1.size.w - 160.).abs() < 0.01);
    assert_eq!(layout.tiles[1].1.size.w, 90.);
    assert!(layout.content_width >= 160. + 90. + 8.);
}
```

- [ ] **Step 2: Run it to verify it fails** `cargo test -p niri sticky_strip`.
- [ ] **Step 3: Implement** clamp the height to the area (8 px padding, 8 px gap), clamp each tile width to the strip width, saturate scroll to `0..=max_scroll`, and keep every tile inside the strip rectangle.
- [ ] **Step 4: Run it to verify it passes** `cargo test -p niri sticky_strip`.
- [ ] **Step 5: Commit** `git commit -m "feat(layout): sticky strip geometry"`.

---

### Task 4: Normal overview integration

**Files:**
- Modify: `src/layout/mod.rs` (overview render/geometry), `src/layout/monitor.rs`, `src/input/mod.rs` (wheel over the strip, drag clamp)
- Test: `src/layout/tests.rs`

**Interfaces:**
- Consumes: `StickyStrip`, `layout_strip`, `order_sticky`.
- Produces: `Monitor::sticky_strip_rect(&self) -> Option<Rectangle<f64, Logical>>` when enabled; wheel handling while the pointer is over it; drag clamping to the focus rectangle when the strip is disabled.

- [ ] **Step 1: Write the failing tests**
  - Strip enabled: sticky tiles render at the strip rects, in order, and the workspace area is shrunk by the strip height when `placement=reserve` and unchanged when `overlay`.
  - Strip disabled: dragging a sticky tile outside the focused workspace rectangle clamps it inside; it never changes workspace index or monitor.
  - Wheel over the strip scrolls it (`max_scroll` bound).
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** the integration, using `sticky_strip_rect` for hit testing and clamping.
- [ ] **Step 4: Run the tests to verify they pass** `cargo test -p niri sticky`.
- [ ] **Step 5: Commit** `git commit -m "feat(layout): sticky strip in the overview"`.

---

### Task 5: Grid overview integration

**Files:**
- Modify: `src/layout/grid_overview.rs`, `src/layout/mod.rs`
- Test: `src/layout/grid_overview.rs`

**Interfaces:**
- Consumes: the grid cell model and `GridItem`.
- Produces: sticky windows appended as cells to the focused monitor's active workspace grid when the grid strip is disabled; the strip path when enabled.

- [ ] **Step 1: Write the failing tests**
  - Disabled strip: a sticky window has a grid cell in the active workspace with the standard cell size, and `window_visual_transform` returns a real transform (not the `if is_sticky { None }` shortcut).
  - Enabled strip: the window is in the strip and not in the grid.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement**, removing the sticky shortcut only for the cell path and keeping the strip path above.
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(layout): sticky windows in the grid overview"`.

---

### Task 6: Drag reordering

**Files:**
- Modify: `src/layout/monitor.rs` (drag state), `src/input/mod.rs`
- Test: `src/layout/tests.rs`

**Interfaces:**
- Consumes: the strip layout.
- Produces: `Layout::sticky_strip_runtime_order(&mut self, monitor) -> &mut Vec<W::Id>` and `Layout::reorder_sticky_strip(&mut self, from: usize, to: usize)`, which switches the order to `Custom` for the session.

- [ ] **Step 1: Write the failing tests**: dragging tile 3 before tile 1 changes the displayed order and sets the runtime order to custom; the configured order is restored by `reset_runtime_order` (a config reload calls it).
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement**, reusing the existing floating drag grab for the strip.
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(layout): drag to reorder the sticky strip"`.

---

### Task 7: IPC actions

**Files:**
- Modify: `niri-ipc/src/lib.rs`, `src/input/mod.rs`
- Test: `niri-ipc/src/lib.rs`, `src/input/mod.rs`

**Interfaces:**
- Produces: `Action::ToggleStickyStrip`, `Action::ToggleGridStickyStrip`, `Action::CycleStickyStripOrder`, with transient per-monitor overrides cleared on config reload and reported in the overview state.

- [ ] **Step 1: Write the failing tests**: serde round-trip of the three actions; a layout test toggling the strip and cycling the order.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(ipc): sticky strip actions"`.

---

### Task 8: Settings GUI

**Files:**
- Modify: `loom-settings/src/catalog.rs`, `loom-settings/tests/fixtures/niri-maximal.kdl`, `loom-settings/tests/reference_coverage.rs`, `loom-settings/tests/coverage.rs`, `loom-settings/src/gui/pages/compositor.rs` (custom-order list editor, next to the rule editors)
- Test: `loom-settings/tests/coverage.rs`

**Interfaces:**
- Consumes: the new KDL paths.
- Produces: catalog rows for `overview.sticky-strip.*` and `grid-overview.sticky-strip.*` (`enable`, `height`, `placement`, `order`), plus a list editor for `custom-order` match entries.

- [ ] **Step 1: Extend the reference fixture** with both blocks and the custom-order entries; run the reference coverage test and see it fail.
- [ ] **Step 2: Run it to verify it fails.**
- [ ] **Step 3: Add the catalog rows and the custom-order list editor** (add/remove/reorder entries with app-id, title, exclude-title, floating, output).
- [ ] **Step 4: Run the full `loom-settings` suite → PASS.**
- [ ] **Step 5: Commit** `git commit -m "feat(settings): sticky strip options"`.

---

### Task 9: Docs and full verification

**Files:**
- Modify: `docs/wiki/Overview.md`, `docs/wiki/Grid-Overview.md`, `docs/wiki/Floating-Windows.md`, `docs/FEATURES.md`

- [ ] **Step 1: Document** the two blocks, the order modes, the drag behaviour and the default placement differences.
- [ ] **Step 2: Run the full verification**

```sh
cargo test --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --manifest-path loom-settings/Cargo.toml
xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml
python3 packaging/scripts/generate-completions.py --check
```

Expected: all pass.

- [ ] **Step 3: Commit** `git commit -m "docs: sticky strip in the overviews"`.
