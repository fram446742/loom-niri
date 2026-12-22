# Backlog closure Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close Loom's remaining backlog: the brightness OSD, the recommended reference features, a fresh verdict on every dropped item, the triage of all deferred polish minors, the Kani expansion, the technical follow-ups and the final cleanup/release.

**Architecture:** Seven workstreams, each a branch and a worktree merged serially into `main` after its gate: P0 brightness OSD, P1 reference features, P2 dropped-item re-verification, P3 deferred triage, P4 Kani expansion, P5 follow-ups, P6 cleanup/release. P2/P3/P4 start with a discovery task whose output extends the plan at a checkpoint; their fix tasks are written against that output.

**Tech Stack:** Rust (edition 2024, MSRV 1.95), niri/Smithay compositor, GTK4/libadwaita settings, Kani/CBMC for formal verification, git worktrees for parallel work.

**Spec:** `docs/superpowers/specs/2026-12-22-backlog-closure-design.md`

## Global Constraints

- One writer per worktree; parallel workstreams use separate worktrees and merges into `main` are serial.
- No new external dependency in shipped crates. Kani and CBMC stay dev tools.
- Unknown KDL content survives every write.
- Ports never lose Loom functionality: when a reference fork and Loom disagree by design, decide case by case and document why.
- Every task ends with its area's suite green, `cargo fmt --check` clean and clippy without new warnings.
- `loom-monitor`, `loom-settings`, `loom-companion`, `loom-wallpaper` and `loom-session` are separate Cargo workspaces: use `--manifest-path`.
- Widget tests need `xvfb-run -a`.

## Review Focus

- A brightness OSD firing on the SDR/DDC path, or stacking instead of replacing when keys repeat fast.
- A ported reference feature that silently changes a Loom default or drops a Loom behaviour.
- A deferred entry dismissed without a written reason, or a correctness risk classified as a nit.
- A Kani harness that proves nothing (unreachable assertion, unconstrained input) or times out.
- A shared state-path change that moves an existing file for users with a non-empty `XDG_STATE_HOME`.

---

## P0 - Brightness OSD

### Task 1: Brightness OSD in `loomctl brightness`

**Files:**
- Modify: `src/bin/loomctl/brightness.rs`
- Test: unit tests inside `src/bin/loomctl/brightness.rs`

**Interfaces:**
- Produces: `struct BrightnessArgs { direction: String, percent: u64, osd: bool }`, `fn parse_args(args: &[String]) -> BrightnessArgs`, `fn osd_text(reference: i64, peak: Option<f64>) -> String`, `fn throttle_allows(now_ms: u128, last_ms: Option<u128>, window_ms: u128) -> bool`, `fn should_show_osd(osd: bool, hdr_active: bool) -> bool`.
- Consumes: the existing `Pick` fields (`reference`, `peak`) and the HDR branch of `run`.

- [ ] **Step 1: Write the failing tests**

In the existing `mod tests` of `src/bin/loomctl/brightness.rs`:

```rust
#[test]
fn osd_text_mixes_nits_and_peak_percent() {
    assert_eq!(osd_text(259, Some(1100.0)), "259 nits (24%)");
    assert_eq!(osd_text(1100, Some(1100.0)), "1100 nits (100%)");
    assert_eq!(osd_text(50, Some(1100.0)), "50 nits (5%)");
    // No peak, or an implausible one: the same 1000 ceiling hdr_reference uses.
    assert_eq!(osd_text(259, None), "259 nits (26%)");
    assert_eq!(osd_text(259, Some(0.0)), "259 nits (26%)");
}

#[test]
fn throttle_allows_the_first_press_then_one_per_window() {
    assert!(throttle_allows(1000, None, 150));
    assert!(!throttle_allows(1100, Some(1000), 150));
    assert!(throttle_allows(1150, Some(1000), 150));
}

#[test]
fn osd_only_fires_for_hdr_and_when_enabled() {
    assert!(should_show_osd(true, true));
    assert!(!should_show_osd(false, true));
    assert!(!should_show_osd(true, false));
    assert!(!should_show_osd(false, false));
}

#[test]
fn parse_args_accepts_no_osd_anywhere_and_keeps_the_step() {
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(parse_args(&args(&["up"])).osd, true);
    assert_eq!(parse_args(&args(&["down", "--no-osd"])).osd, false);
    assert_eq!(parse_args(&args(&["--no-osd", "down", "20"])).osd, false);
    assert_eq!(parse_args(&args(&["--no-osd", "down", "20"])).percent, 20);
    assert_eq!(parse_args(&args(&["up", "20", "--no-osd"])).percent, 20);
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p niri --bin loomctl brightness`
Expected: FAIL with "cannot find function `osd_text`" (and the other missing items).

- [ ] **Step 3: Implement the args parser, the text formatter and the throttle**

In `src/bin/loomctl/brightness.rs`:

- `parse_args` drops every `"--no-osd"`, then keeps the existing positional rules: first positional is the direction (`up` default, anything but `up`/`down` prints usage and returns 2), second is the percent through `parse_percent`. `osd` is true unless `--no-osd` was present.
- `osd_text(reference, peak)`: percent is `(reference as f64 / peak).round()` clamped to 0..=100, where `peak` is `peak.filter(|p| *p > 50.0).unwrap_or(1000.0)` (the same rule as `hdr_reference`); the text is `"{reference} nits ({percent}%)"`.
- `throttle_allows(now_ms, last_ms, window_ms)`: true when `last_ms` is `None` or `now_ms - last_ms >= window_ms`.
- A `fn show_osd(text: &str, percent: u8)` that runs `noctalia msg osd-show brightness <text>` and, if that exits non-zero, `noctalia msg brightness-osd <percent>%`, both with stdout/stderr null.
- A throttle stamp at `$XDG_RUNTIME_DIR/loom/brightness-osd.stamp` (create the directory); when `XDG_RUNTIME_DIR` is unset, always show. Read/write the stamp as decimal milliseconds. tmpfs only: no disk state, no persistence.

- [ ] **Step 4: Wire it into the HDR branch**

In `run`, only after the HDR `Command` returned success: if `should_show_osd(args.osd, true)` and `have("noctalia")` and the throttle allows, call `show_osd(&osd_text(reference, pick.peak), percent)`. The SDR (Noctalia/DDC) branches never show it. Update `print_usage` with the `--no-osd` line.

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p niri --bin loomctl brightness`
Expected: PASS. Then run `cargo fmt --check` and `cargo clippy --bin loomctl`.

- [ ] **Step 6: Live check and commit**

Press the brightness keys (or run `loomctl brightness down`) with HDR active: the OSD shows the nits and percent, repeats within 150 ms do not stack, and `loomctl brightness down --no-osd` shows nothing.

```bash
git add src/bin/loomctl/brightness.rs
git commit -m "feat(loomctl): show the HDR reference brightness as an OSD"
```

---

## P1 - Reference features

### Task 1.1: hide/unhide workspace and the `focus` flag (#2)

**Files:**
- Modify: `niri-config/src/binds.rs:565,842-850`, `src/layout/mod.rs:957-978`, `src/input/mod.rs:3774-3776`, `docs/wiki/Configuration:-Key-Bindings.md:656-669`, `docs/wiki/Configuration:-Named-Workspaces.md:27`
- Test: `niri-config/src/lib.rs` tests, `src/layout/tests.rs`

**Interfaces:**
- Produces: `toggle_workspace_visibility(&mut self, workspace_name: String) -> Option<bool>`, `hide_workspace(&mut self, workspace_name: &str) -> Option<bool>`, `unhide_workspace(&mut self, workspace_name: &str) -> Option<bool>` on the layout; config variants `ToggleWorkspaceVisibility(String, focus: bool)`, `HideWorkspace(String)`, `UnhideWorkspace(String, focus: bool)`.
- Consumes: the existing monitor primitives `unhide_workspace_by_id:1512`, `hide_workspace_by_name:1544`, `hide_workspace_by_id:1552`, `hide_workspace_by_idx:1567` (already match biri).

- [ ] **Step 1: Write the failing config test**: port biri's `parse_hidden_workspace_actions` (`biri/main:niri-config/src/lib.rs:713-763`) into Loom's tests module (`niri-config/src/lib.rs` `mod tests` at `:728`): the three bind forms parse, and `focus=true` is carried.
- [ ] **Step 2: Run it to verify it fails** (`cargo test -p niri-config hidden_workspace`).
- [ ] **Step 3: Change the config enum** to the three biri variants (`binds.rs:531-539` shape) with `#[knuffel(property(name = "focus"), default = false)]`, and map each IPC variant directly at `:842-850` instead of degrading to the toggle.
- [ ] **Step 4: Change the layout API** to the three `Option<bool>`-returning functions (biri `src/layout/mod.rs:889,906,924`), keeping Loom's existing manual hide/unhide inside them.
- [ ] **Step 5: Write the failing layout test**: port biri's `hide_unhide_workspace_by_name` (`biri/main:src/layout/tests.rs:2273-2342`) using Loom's existing ops (`Op::SetWorkspaceName:622`, `Op::FocusWorkspaceDown:624`, `Op::FocusWorkspace:668`).
- [ ] **Step 6: Implement the three input arms** modeled on biri `src/input/mod.rs:3358-3385`: toggle focuses when it becomes visible, hide only hides, unhide focuses when the workspace exists and `focus` is set, via `self.do_action(Action::FocusWorkspace(WorkspaceReference::Name(name)), allow_when_locked, time)`.
- [ ] **Step 7: Document** the three actions and `focus=true` in both wiki pages.
- [ ] **Step 8: Run** `cargo test -p niri-config` and `cargo test -p niri --lib`, then commit `feat(layout): real hide/unhide workspace actions with a focus flag`.

### Task 1.2: keyboard focus after a batch IPC action (#16)

**Files:**
- Modify: `src/ipc/server.rs:494`

- [ ] **Step 1: Apply the guarded pattern** used one block above (`:467-469`):
```rust
if state.niri.advance_animations() {
    state.update_keyboard_focus();
}
```
- [ ] **Step 2: Verify** `cargo test -p niri --lib` stays green and `cargo build -p niri` succeeds. There is no automated test for the IPC idle closure (it needs the server's `ClientCtx`); note that in the commit message and check manually with `loom-niri msg actions focus-window ...` if desired.
- [ ] **Step 3: Commit** `fix(ipc): refresh keyboard focus after a batched action advances animations`.

### Task 1.3: animated focus-ring and shadow fades (#1)

**Files:**
- Modify: `src/layout/tile.rs:386-396,915-981,1111-1117,1126-1150,2400,2490,2771`, `src/layout/shadow.rs:35-42,76`, `src/layout/workspace.rs:1797-1804,1859-1894,5068-5077`, `src/layout/scrolling.rs:4728,5460`, `src/layout/floating.rs:1470,1510,1654`, `src/layout/mod.rs:8609,8628,8633`
- Test: `src/layout/tile.rs` tests, `src/layout/tests/animations.rs`, `src/layout/tests.rs:7293-7351`

**Interfaces:**
- Produces: `FocusTransition { target: Option<bool>, animation: Option<Animation> }` with `set_target`, `value() -> f64`, `advance`, `is_ongoing`, `is_fading_out`; `Tile::update_focus(&mut self, is_selected: bool, is_active: bool)`; `Workspace::refresh(is_active, is_focused, focus_ring)`; `ShadowRenderElement` taking `focus_progress: f64`.

- [ ] **Step 1: Port `FocusTransition` with its tests** from biri `tile.rs:44-94` and `:96-147` into `src/layout/tile.rs`.
- [ ] **Step 2: Replace Loom's ring fields** (`focus_ring_shown/focus_ring_anim/focus_ring_was_active:386-396`) with `focus_ring_transition`, `focus_ring_fade_out_active_color` and `shadow_transition`; advance both in `advance_animations:915`; update `are_animations_ongoing:960` and `decorations_are_animating:2771`.
- [ ] **Step 3: Feed progress to the render elements**: ring width/alpha/active-colour from `focus_ring_transition.value()` (`:1126-1150`), shadow from `shadow_transition.value()` (`:1111`), and change `shadow.rs:35-42,76` to mix inactive→active by `focus_progress: f64` (biri `shadow.rs:84-93`).
- [ ] **Step 4: Plumb `focus_ring` through refresh**: `Workspace::refresh` (`:5068`) passes `focus_ring && !floating_is_active` to scrolling and `focus_ring && floating_is_active` to floating (biri `workspace.rs:2103-2117`); `ScrollingSpace::refresh:5460` and `FloatingSpace::refresh:1654` call `tile.update_focus(selected, active)`; `src/layout/mod.rs:8609` computes `let workspace_focus_ring = !mon.sticky_is_active();`, `:8628` passes the sticky variant, `:8633` uses `ws.refresh(false, false, true)` for `NoOutputs`.
- [ ] **Step 5: Retire the render-time show logic**: remove `update_focus_rings_shown()` (`workspace.rs:1804,1874-1894`) and pass `1.` for the workspace shadow (`:1859-1866`). Update the render predicates (`scrolling.rs:4728`, `floating.rs:1470,1510`, `tile.rs:2400,2490`) to `focus_ring || transition.is_fading_out()`.
- [ ] **Step 6: Port the animation tests** from biri `src/layout/tests/animations.rs:1189-1290` into Loom's `src/layout/tests/animations.rs` (`make_options` exists at `:25`) and update Loom's ring tests (`src/layout/tests.rs:7293-7351`) to assert progress values.
- [ ] **Step 7: Run** `cargo test -p niri --lib` and commit `feat(layout): animate focus-ring and shadow fades`.

---

## P2 - Dropped-item re-verification

### Task 2.1: Re-verify every dropped item

**Files:**
- Read: `resume-2026-12-12/DROPPED-FEATURES.md`, the four merge reports
- Modify (outside the repo): `resume-2026-12-12/DROPPED-FEATURES.md`
- Modify: `docs/STATUS.md`

- [ ] **Step 1:** For each of the 13 not-recommended items and #5, check the current code for the named symbols and record `present / superseded / still missing` with file:line evidence.
- [ ] **Step 2:** For every still-missing item decide `port` or `keep Loom and document`, weighing performance/practice gain against drift from the reference fork (#7/#8/#9/#10 especially). Record the reason in the table.
- [ ] **Step 3:** Update `DROPPED-FEATURES.md` (external) and mirror the verdicts into `docs/STATUS.md`.
- [ ] **Step 4:** Commit the mirrored doc: `docs: re-verify the dropped reference features`.

### Task 2.2: Port the items decided as `port`

**Files:** the files named by Task 2.1's verdict table.

- [ ] **Step 1:** One task-sized change per item: port the reference code, adapt it to Loom's current design (never replace Loom behaviour blindly), and keep or extend the reference-fork tests when they exist.
- [ ] **Step 2:** Each item ends with its area suite green and its own commit `feat(<area>): port <item> from <fork>`.
- [ ] **Step 3:** Items decided `keep Loom` get no code change; their verdict is already in Task 2.1's table.

---

## P3 - Deferred triage and fixes

Source material (main checkout, not the worktree):
- `.superpowers/sdd/*/progress.md` - the 306 `minor (deferred)` entries (universe), 5 `minor (parked)`, the `out-of-scope` lines.
- `resume-2026-12-12/DEFERRED.md` - a verbatim copy of those lines, useful as a seed index (it carries no verdicts).
- `resume-2026-12-12/deferred-{core,companion,settings}-report.md` - verdict tables (`fixed` with commit, `skipped` with reason, `needs larger task`) covering 272 of the 306.

Dismissal bar: correctness, data loss, security, crashes and user-visible bugs MUST be fixed. Style, naming, test-shape and documentation nits may be dismissed with a written reason.

### Task 3.1: Seed and complete the triage ledger

**Files:**
- Create: `.superpowers/sdd/2026-12-22-deferred-triage/progress.md` (main checkout; gitignored)
- Read: the ledgers, `DEFERRED.md`, the three cleanup reports

**Interfaces:**
- Produces: one row per entry, `entry | class | verdict | reason | must-fix`, where `verdict` is `fix`, `dismiss`, `duplicate of <entry>` or `already fixed (verify)`; and a `## Must-fix` section listing every `must-fix: yes` row grouped by area (settings, companion/nsticky, wallpaper/sidepanels, compositor/CLI).

- [ ] **Step 1: Seed.** Copy every entry from the 272 covered ones with the cleanup report's status: `fixed` becomes `already fixed (verify)` (the commit is named), `skipped` and `needs larger task` are re-decided under the dismissal bar.
- [ ] **Step 2: Fill the gaps.** Decide the 34 uncovered (polish rounds 2-3) and the 5 `parked` entries; enumerate the `out-of-scope` lines with a one-line verdict without taking them into scope.
- [ ] **Step 3: Classify and mark the must-fix set** under the bar above, citing the ledger line for each row.
- [ ] **Step 4: Verify the seeded `already fixed` rows** against the current code (the named commit is in history; check the code still holds the fix). Downgrade any that regressed.
- [ ] **Step 5: Gate.** Zero untriaged rows. Commit the ledger's summary into `docs/STATUS.md` only after the fixes (Task 3.6).

### Task 3.2: Fix batch - settings catalog and GUI

**Files:** the `loom-settings` files named by the must-fix rows of `2026-12-09-settings-gui-coverage`, `2026-12-11-settings-full-niri-catalog` and `2026-12-17-settings-plugins-page`.

- [ ] For every must-fix row of those ledgers: write the failing test that pins the fixed behaviour, fix it, run `xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml`, commit per coherent group.
- [ ] Every dismissed row keeps its reason in the ledger.

### Task 3.3: Fix batch - wallpaper and sidepanels

**Files:** the files named by the must-fix rows of `2026-12-11-wallpaper-scene-editor` and `2026-12-17-sidepanels-full-gui`.

- [ ] Same cycle as Task 3.2, with the settings suite plus `cargo test --manifest-path loom-wallpaper/Cargo.toml`.

### Task 3.4: Fix batch - companion and nsticky

**Files:** the files named by the must-fix rows of `2026-12-10-plugin-system` and `2026-12-18-nsticky-parity`.

- [ ] Same cycle, with `cargo test --manifest-path loom-companion/Cargo.toml`.

### Task 3.5: Fix batch - polish leftovers

**Files:** the files named by the must-fix rows of `2026-12-21-polish-round-2`, `2026-12-21-polish-round-3` and `2026-12-11-sticky-overview-strip`.

- [ ] Same cycle, with the relevant workspace suites.

### Task 3.6: Close the ledger

- [ ] Re-run the four gates of Tasks 3.2-3.5 on the merged branch.
- [ ] Write the dismissal summary (counts + one line per dismissed class) into `docs/STATUS.md`.
- [ ] Confirm zero untriaged rows and zero open must-fix rows.

---

## P5 - Technical follow-ups

### Task 5.1: One state-path resolver everywhere

**Files (7 direct readers):**
- Modify: `loom-wallpaper/src/lib.rs:121-131`, `loom-monitor/src/schema.rs:19-34`, `loom-session/src/lib.rs:244-267`, `loom-session/src/profiles.rs:169-199`, `loom-shot/src/history.rs:141-149`, `loom-shot/src/record.rs:397,412,989-996`, `loom-companion/companion-core/src/lib.rs:1267-1275`
- Modify: each crate's `Cargo.toml` (add `loom-state = { path = ... }`) and `loom-monitor/README.md:485`

**Interfaces:**
- Consumes: `loom_state::state_home() -> PathBuf` and `loom_state::state_path(relative: &str) -> PathBuf`.

- [ ] **Step 1: Write the failing tests.** For each crate, two tests: a non-empty `XDG_STATE_HOME` is used verbatim (unchanged behaviour, so a fix cannot move existing files), and an empty value falls back to `$HOME/.local/state` (with a mutex or single-test serialization, restoring the variable after); for `loom-shot`'s injectable `Env`, the same pair with `state_home: Some("")` expecting the shared fallback. Keep both tests per crate.
- [ ] **Step 2: Run them to verify they fail** (currently the empty value yields a relative path like `loom-wallpaper/scenes.json`).
- [ ] **Step 3: Replace each resolver with the shared one**, preserving every existing precedence: `LOOM_SESSION_STATE` in `loom-session/src/lib.rs:259` stays first, and `loom-shot`'s `Env.state_home` stays injectable (normalise it rather than always overriding, so the `temp_dir` fallback at `:994` stays reachable). `loom-companion` is a separate workspace: `loom-state = { path = "../../loom-state" }`.
- [ ] **Step 4: Run the tests**: per crate (`cargo test --manifest-path <crate>/Cargo.toml`, `loom-companion` included).
- [ ] **Step 5: Commit** per crate group with `fix(<crate>): use the shared state-path resolver`.

### Task 5.2: `niri-ipc --all-features` compiles

**Files:**
- Modify: `niri-ipc/src/lib.rs:1809-1822` (`HdrModeArg`), `:1825-1835` (`HdrToSet`)

- [ ] **Step 1: Reproduce:** `cargo check -p niri-ipc --all-features` → E0277 at `:1903` and `:1726`.
- [ ] **Step 2: Add the house-pattern derive** `#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]` to both types (neighbours: `VrrToSet:1840`, `MaxBpc:2003`). No feature re-wiring.
- [ ] **Step 3: Verify:** `cargo test -p niri-ipc --all-features` and `cargo test -p niri-ipc` both green.
- [ ] **Step 4: Commit** `fix(niri-ipc): derive JsonSchema for the HDR output types`.

### Task 5.3: Overview continuity - combined scenario

**Files:**
- Modify: `src/layout/tests.rs:17216-17288` (scenario table `:17229-17235`, thresholds `:17195-17206`)

- [ ] **Step 1: Add the sixth scenario** `("top bar + sticky strip, vertical", sticky_vertical.clone(), Some(top_bar), true)` to the table.
- [ ] **Step 2: Run it** `cargo test -p niri --lib overview_close_is_continuous_at_the_overview_boundary` and observe the 1.008 px first-frame step against the arbitrary `< 1.` guard.
- [ ] **Step 3: Replace the absolute guard with a documented one**: keep `boundary_step <= largest_normal` and change the absolute guard to a documented `2.0` with a comment (the guarded regression is a ≥30 px origin jump; 1.008 px is rounding scale), or use the local-neighbour bound described in the recon. Do not raise it without the comment.
- [ ] **Step 4: Run the suite** `cargo test -p niri --lib` and commit `test(layout): cover the combined vertical + bar + strip overview exit`.

### Task 5.4: Start-time ownership in loom-monitor

**Files:**
- Modify: `loom-monitor/src/mirror.rs` (`MirrorChild:143-150`, `spawn:470-504`, `owns:580-595`, `classify:431`, `reap:409-455`), `loom-monitor/README.md:481`
- Test: `loom-monitor/src/mirror.rs` tests

**Interfaces:**
- Produces: `fn start_time(pid: u32) -> Option<u64>` (field 22 of `/proc/<pid>/stat`, parsed after the last `)`), `MirrorChild.start_time: Option<u64>` with `#[serde(default)]`.

- [ ] **Step 1: Write the failing tests**: `owns` is true for a live child with its recorded start time, false when the recorded value is `start_time + 1`; an old `mirrors.json` without the field still classifies via the cmdline fallback.
- [ ] **Step 2: Verify they fail.**
- [ ] **Step 3: Implement**: record the start time at spawn, persist it, and compare it in `owns` (cmdline fallback when `None`). Remove the bounded 100 ms wait from `spawn`.
- [ ] **Step 4: Run** `cargo test --manifest-path loom-monitor/Cargo.toml` (the pre-existing `reap_drops_a_disconnected_child` must stay green repeatedly, e.g. 20 runs of that filter).
- [ ] **Step 5: Update `README.md:481` and commit** `fix(monitor): identify mirrored children by start time`.

---

## P4 - Kani expansion

Rules for every harness below: it is bounded (small integer ranges so every f64 intermediate is exact), it has a `#[cfg(kani)]` harness next to the code and an `include!` line in `verification/kani/src/lib.rs`, it runs green with `cargo kani` from the owning workspace member, its time is recorded, and a **non-vacuity check** is done once: temporarily assert the negation (or run it on a known-bad mutant), confirm Kani reports FAILURE, then restore. A harness that cannot fail is a bug.

Existing flags: `-Z stubbing` for anything pulling `regex`; `#[kani::solver(kissat)]` and `--no-assertion-reach-checks` for expensive proofs.

### Task 4.1: Directly includable niri harnesses

**Files:** `src/layout/carousel.rs`, `src/layout/axis.rs`, `src/utils/commit_timing.rs`, `src/utils/region.rs`, `verification/kani/src/lib.rs`, `docs/TESTING.md`

- [ ] **Step 1: AxisMap** (`src/layout/axis.rs:20,37,49,103,127`): `point_in`/`size_in`/`rect_in` are involutions that swap main/cross exactly; `resize_edges_in` is an involution mapping LEFT<->TOP and RIGHT<->BOTTOM (identity on horizontal) and preserves the set-bit count. Bounded: `main_axis` 2 values, coordinates -4..=4, `ResizeEdge` 16 low bits. Needs a minimal `crate::utils::ResizeEdge` shim in `verification/kani`.
- [ ] **Step 2: ring_positions** (`src/layout/carousel.rs:39`): bijection onto `[-host_rank, n-1-host_rank]`, `ring[host_idx] == 0`, order-preserving, host neighbours exactly ±1. Bounded `n <= 4`, coords -2..=2.
- [ ] **Step 3: next_wakeup_time** (`src/utils/commit_timing.rs:24`): `target <= deadline` implies result `<= deadline`; `now <= deadline` implies result `>= now`; result is `deadline` or `target + k*refresh`. Bounded durations 0..=20 ms, refresh {1,3,5}.
- [ ] **Step 4: region_to_non_overlapping_rects** (`src/utils/region.rs:94`): outputs are pairwise interior-disjoint, inside the bounding box, and for an Add-only region the union is preserved; empty gives empty. Bounded 1-3 rects, coords -2..=2, sizes 0..=3 (needs `tracy-client`).
- [ ] **Step 5: Run each, do the non-vacuity check, record times in `docs/TESTING.md`**, commit `test(kani): prove the axis, carousel, timing and region helpers`.

### Task 4.2: niri helpers that need a pure-module extraction

**Files:** `src/layout/scrolling.rs:7623,7657`, `src/utils/mod.rs:495,505,515,527`, `src/layout/mod.rs:9205`, `src/layout/grid_overview.rs:1931,2045,2083`, `src/layout/tile.rs:356`, plus the new small module(s), `verification/kani/src/lib.rs`

- [ ] **Step 1: Extract** each pure helper that currently pulls the compositor graph (`compute_new_view_offset`, `compute_working_area`, `compute_toplevel_bounds` if chosen, `clamp_preferring_top_left_in_area`/`center_preferring_top_left_in_area`, `ensure_min_max_size(_maybe_zero)`, `compute_overview_zoom`, `bisect`, `stretch_rect`/`lerp_radius`, `normalize_tab_indicator_config`) into a small dependency-light module, keeping the public path stable for callers. This is the only code change in this task; the existing unit tests are the regression gate.
- [ ] **Step 2: Harness `compute_new_view_offset`**: when `view_width > new_col_width >= 0` and `gaps >= 0`, the new view interval contains the new column and `abs(r) <= view_width`. Bounded 0..=8.
- [ ] **Step 3: Harness `compute_working_area`**: non-negative size, output inside `parent_area`, struts move/shrink correctly, rounding never escapes. Bounded loc -2..=2, size 0..=8, scale {1,2}, struts 0..=4.
- [ ] **Step 4: Harness the `utils` helpers**: clamp/center containment and idempotence; `ensure_min_max_size` range and idempotence. Bounded as in the survey.
- [ ] **Step 5: Harness `compute_overview_zoom`**: result in `[0.0001, 1]`, monotone non-increasing in progress, exact at 0 and 1. Bounded quarters.
- [ ] **Step 6: Harness `bisect`, `stretch_rect`/`lerp_radius` and `normalize_tab_indicator_config`** with the survey's bounds.
- [ ] **Step 7: Run all, non-vacuity check, record times**, commit `test(kani): prove the extracted layout helpers`.

### Task 4.3: niri-config harnesses

**Files:** `niri-config/src/appearance.rs:174,196,221`, `niri-config/src/output.rs:370,421`, `niri-config/src/gestures.rs:123`, `niri-config/src/input.rs:249`, `verification/kani/src/lib.rs`

- [ ] **Step 1: CornerRadius** (`fit_to`/`expanded_by`/`scaled_by`): `fit_to` keeps radii in `[0, original]` and pair sums within each dimension; zero stays zero; `expanded_by` never decreases for non-negative width; `scaled_by(1)` identity, `scaled_by(0)` zero. Bounded on exact binary fractions.
- [ ] **Step 2: OutputName::matches/compare**: reflexivity on the formatted name, ASCII-case-insensitivity, antisymmetry of `compare`. Bounded short ASCII strings.
- [ ] **Step 3: HotCorners::with_default_corners and ScrollFactor::h_v_factors** with the survey's bounds.
- [ ] **Step 4: Run, non-vacuity check, record**, commit `test(kani): prove the config geometry and naming helpers`.

### Task 4.4: niri-ipc and loom-state harnesses

**Files:** `niri-ipc/src/lib.rs:2514,2523,2675,2801`, `niri-ipc/src/state.rs:142`, `loom-state/src/lib.rs:126`, `verification/kani/Cargo.toml` (add `niri-ipc` and `loom-state`)

- [ ] **Step 1: `state_home_from`**: non-empty XDG used verbatim; otherwise `HOME/.local/state`; otherwise `.local/state`; empty behaves as unset. Bounded ASCII `OsString`s.
- [ ] **Step 2: Timestamp conversions**: round trips are identities under the documented bounds.
- [ ] **Step 3: MaxBpc::try_from** exhaustive over all 256 `u8`.
- [ ] **Step 4: OutputAction::validate** for Modeline/CustomMode: `Ok` implies the full ordering chain, `Err` if any pair is violated. Bounded u16 fields.
- [ ] **Step 5: WorkspacesState::apply**: after a focused activation at most one focused workspace; a non-focused one changes nothing; activation sets/clears `is_active` correctly per output. Bounded 1-2 workspaces.
- [ ] **Step 6: Run, non-vacuity check, record**, commit `test(kani): prove the ipc timestamp, bpc, output and state helpers`.

### Task 4.5: loom-settings Kani member

**Files:** create `loom-settings/verification/kani/{Cargo.toml,src/lib.rs}`; `loom-settings/src/arrange.rs:168,305,325,340,357,378,388`, `loom-settings/src/diff.rs:13,56`, `loom-settings/src/configset.rs:440`, `loom-settings/src/catalog.rs:4199`

- [ ] **Step 1:** Add the verification member inside the `loom-settings` workspace, depending on `loom-settings` with `--no-default-features` (the pure modules do not need GTK).
- [ ] **Step 2: Viewport** (`fit`/`rectangle`/`to_logical`): every rectangle is inside the padded area; `to_logical(rectangle(d))` round-trips; `scale > 0` and `<= min(available/logical)`. Bounded 1-2 displays.
- [ ] **Step 3: lcs_ops** (and `coarse_ops`): every `before` index exactly once as Equal/Delete, every `after` index once as Equal/Insert, Equal pairs equal with increasing indices. Bounded n,m <= 3 over a 2-element alphabet.
- [ ] **Step 4: best_candidate, snap_position, intersects, bounds** with the survey's bounds.
- [ ] **Step 5: enabled_state truth table and catalog::normalize** with the survey's fixed string pool.
- [ ] **Step 6: Run, non-vacuity check, record**, commit `test(kani): verify the settings pure helpers`.

### Task 4.6: Document the Kani results

- [ ] Extend the harness table of `docs/TESTING.md` with every new harness, its property and time.
- [ ] Extend "surveyed and rejected" with the survey's rejects (`panel_placement` beyond `d = 0`, `kelvin_to_rgb`, `guess_monitor_scale`) and their reason (unmodeled `powf`/`ln`/`sqrt`), so nobody re-proposes them.
- [ ] Run the full documented Kani command set once and commit `docs: record the expanded Kani coverage`.

---

## P6 - Cleanup and release

### Task 6.1: Branch and remote cleanup

- [ ] Delete the merged `formal/kani` branch (`git branch -d formal/kani`); the Kani work continues in P4 on a new branch.
- [ ] Remove the dead `kde` remote (`git remote remove kde` - its local path no longer exists).
- [ ] Confirm `git branch --no-merged main` is empty and only `main` remains (plus the current work branches).

### Task 6.2: Documentation refresh

- [ ] Run the full matrix on the merged `main` (compositor, niri-config, niri-ipc, settings under Xvfb, wallpaper, monitor, companion, completions) and record the exact counts in `docs/STATUS.md`; re-run any failure alone to separate a known flake from a regression.
- [ ] Update `docs/STATUS.md` with the final state of every workstream.
- [ ] Rewrite `resume-2026-12-12/HANDOFF-2026-12-22.md` (external) to the post-closure state: merged work, Kani results, the triage summary and the remaining follow-ups.
- [ ] Run `loom-niri validate` on `resources/loom-config` and commit the docs.

### Task 6.3: AUR release

- [ ] Run `packaging/scripts/update-srcinfo.sh` on the final `main` and commit the refreshed `.SRCINFO`.
- [ ] Copy the recipe files into `aur-publish/`, commit `Update to <pkgver>` and push to the AUR.
- [ ] Verify the published `.SRCINFO` advertises the new `pkgver`.
