# nsticky parity in Loom Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Loom (companion + compositor) covers every nsticky workflow the user uses, keeping the standalone better-nsticky untouched.

**Architecture:** Companion gains window-triggered rules (so floating-only sticky and game staging become config), a stage restore picker, and scratchpad spawn/app matching; the compositor gains an optional cross-output sticky follow. Documentation records the parity table.

**Tech Stack:** Rust 2024 (MSRV 1.95), niri IPC/config, serde_json.

**Spec:** `/home/franc/Projects/better-niri/resume-2026-12-12/nsticky-migration-plan.md` (the 18-row parity table).

## Global Constraints

- The standalone better-nsticky repository is not modified.
- Every new option is mirrored in the owning tool's config, its CLI and the settings GUI.
- Rules never execute implicitly beyond their declared trigger.
- No new external dependency.

## Review Focus

1. A rule with a window trigger fires once per opened window, not once per event batch.
2. A rule that matches floating-only windows does not fire for tiled ones.
3. The picker with an empty stage lot exits cleanly.
4. Cross-output sticky follow keeps the window on exactly one output.
5. A config with no window-triggered rules behaves exactly as before.

---

### Task 1: Window-triggered rules in companion

**Files:**
- Modify: `loom-companion/companion-rules/src/lib.rs`, `loom-companion/companion-niri/src/lib.rs`
- Test: both files' test modules

**Interfaces:**
- Consumes: `Event::WindowOpenedOrChanged`, the existing rule engine (`RuleMatch` with `is_floating`).
- Produces: `Rule.trigger: Option<String>` accepting `window-opened`, `window-changed` (in addition to the workspace triggers); the niri bridge evaluates matching rules when a window opens/changes and dispatches their steps through the registry.

- [ ] **Step 1: Write the failing test**: a rule `{"trigger":"window-opened","match":{"app_id":"mpv","is_floating":true},"steps":[{"namespace":"windows","action":"set-sticky","params":{}}]}` fires exactly once for a new floating mpv window and not for a tiled one.
- [ ] **Step 2: Run it to verify it fails.**
- [ ] **Step 3: Implement** the trigger parse + the window-event evaluation (reuse the workspace-triggered machinery; no implicit execution outside the declared trigger).
- [ ] **Step 4: Run the tests to verify they pass** `cargo test --manifest-path loom-companion/Cargo.toml --workspace`.
- [ ] **Step 5: Commit** `git commit -m "feat(companion): window-triggered rules"`.

---

### Task 2: Stage restore picker

**Files:**
- Modify: `loom-companion/companion-niri/src/stage.rs`, `loom-companion/loom-companion/src/main.rs`
- Test: the stage module's tests

**Interfaces:**
- Produces: `stage restore --pick` (or `stage pick`): lists the staged windows (title/app-id), runs the configured menu command (`menu` in companion config, default `vicinae dmenu` when present, otherwise fzf, otherwise numbered stdin), and restores the selected window.

- [ ] **Step 1: Write the failing test** with a scripted menu command returning the second entry; assert exactly that window is restored.
- [ ] **Step 2: Run it to verify it fails.**
- [ ] **Step 3: Implement** with a bounded menu command and an empty-lot fast path.
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(companion): stage restore picker"`.

---

### Task 3: Scratchpad spawn and app matching

**Files:**
- Modify: `loom-companion/companion-niri/src/scratchpad.rs`, `loom-companion/companion-config/src/lib.rs`
- Test: both modules

**Interfaces:**
- Produces: a `scratchpads` config section: `{"term": {"spawn": ["foot","--app-id","dropdown-terminal"], "app_id": "dropdown-terminal", "float": true}}`; `scratchpad toggle <name>` spawns the configured command when no window matches and tracks it by app-id.

- [ ] **Step 1: Write the failing tests**: a toggle with no matching window spawns once (a scripted spawner), a second toggle hides it, and a config without the section behaves as before.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(companion): configurable scratchpad spawn"`.

---

### Task 4: Cross-output sticky follow

**Files:**
- Modify: `niri-config/src/misc.rs` (a `sticky-follow` option under the window-rule/sticky config), `src/layout/monitor.rs`, `src/layout/mod.rs`
- Test: `niri-config/src/misc.rs`, `src/layout/tests.rs`

**Interfaces:**
- Produces: `sticky-follow "focused|own-output"` (default `own-output`). With `focused`, when the focused workspace moves to another output, the sticky windows follow it; the window is never on two outputs.

- [ ] **Step 1: Write the failing tests**: a sticky window on DP-1 with `focused` moves to DP-2 when a DP-2 workspace becomes focused; with `own-output` it stays.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** (move the tile between `Monitor.sticky` spaces, preserving focus).
- [ ] **Step 4: Run the tests to verify they pass** `cargo test -p niri --lib sticky`.
- [ ] **Step 5: Commit** `git commit -m "feat(layout): sticky follow focused output"`.

---

### Task 6: Minimized picker and last-minimized restore

**Files:**
- Modify: `loom-companion/companion-niri/src/windows.rs`, `loom-companion/companion-niri/src/stage.rs` (reuse the bounded menu helper), `loom-companion/companion-daemon/src/lib.rs` (event tracking)
- Test: both modules

**Interfaces:**
- `windows.pick-minimized`: list minimized windows from the niri cache (id, app-id, title), run the configured menu command (the same bounded one as the stage picker), restore the selection with `toggle-window-minimized --id`; an empty list exits cleanly without running the menu.
- `windows.restore-last-minimized`: keep a per-daemon stack of windows entering the minimized state (from niri events) and restore the most recent; an empty stack is a clean no-op.
- Tests: scripted menu, empty fast path, last-minimized order across minimize/restore, and a minimized window that closes mid-stack.

- [ ] **Step 1: Write the failing tests** with a scripted menu and a fake niri cache.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** (reuse `stage.rs`'s menu runner; track minimize events in the daemon).
- [ ] **Step 4: Run the workspace tests to verify they pass.**
- [ ] **Step 5: Commit** `git commit -m "feat(companion): minimized picker and last-minimized restore"`.

---

### Task 5: Documentation and parity record

**Files:**
- Modify: `loom-companion/README.md`, `docs/wiki/Floating-Windows.md`, `docs/FEATURES.md`

- [ ] **Step 1: Document** the parity table with the new capabilities, the stage-workspace equivalence (companion minimizes into the `stage` lot instead of a dedicated workspace), and the settings GUI rows (Task 8 of each owning plan).
- [ ] **Step 2: Run the full verification** for companion and the compositor.
- [ ] **Step 3: Commit** `git commit -m "docs: nsticky parity in Loom"`.
