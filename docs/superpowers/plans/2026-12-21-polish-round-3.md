# Polish round 3 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the remaining redesign-scale findings: draft/save semantics, target-key model, per-device keyboards, inline GLSL, numeric allowed values, transactional writes, shared state paths, plugin robustness, the real mirror dry run, page rebuilds, the empty-match decision and shared panel defaults.

**Architecture:** One area per task; implementers read the exact ledger entries and the round-2 reports in `resume-2026-12-12/`. Each area's suite stays green.

**Tech Stack:** Rust 2024 (MSRV 1.95), GTK4/libadwaita, loom-monitor CLI.

**Spec:** the ledger entries and `resume-2026-12-12/{deferred-*-report.md,pending docs}`.

## Global Constraints

- No new external dependency.
- Unknown KDL/JSON content survives every write.
- Each area's tests stay green; `cargo fmt --all --check` clean.
- A task that decides "no change needed" records the decision and why.

## Review Focus

1. A draft edit survives Refresh and a failed save.
2. A target key with an output and a workspace resolves the same in read and write.
3. A per-device keyboard block edits only its own device.
4. A quoted GLSL string containing `{` round-trips.
5. A rejected write leaves no backup and no partial file.
6. A plugin panicking in Drop does not abort the daemon.

---

### Task 1: Numeric allowed values and inline GLSL

**Files:** `loom-settings/src/catalog.rs`, `loom-settings/src/lib.rs`, `loom-settings/src/nodes.rs`, fixture + oracle.
**Ledger:** `max-bpc`, `BorderRule width`, inline GLSL with `{`.

- [ ] `Kind` gains an allowed-value set (or `Kind::OneOfInt(&[i64])`) used by `max-bpc` (6/8/10/12/14/16) and `BorderRule width` (0..65535 float).
- [ ] The scanner treats `{`/`}` inside quoted strings as content, so inline shader sources round-trip.
- [ ] Fixture exercises both; tests; suite; commit.

### Task 2: Draft and save semantics

**Files:** `loom-settings/src/gui/pages/*.rs`, `loom-settings/src/gui/mod.rs`, `loom-settings/src/configset.rs`.
**Ledger:** Refresh discards edits, row actions discard without warning, baseline stale after a failed save, interval+clear save ordering, shared reorder + interval split.

- [ ] One draft model: Refresh and row actions ask before discarding; a failed save keeps the draft and does not advance the baseline; a partial save records what succeeded.
- [ ] Widget tests for each case; suite; commit.

### Task 3: Target-key model

**Files:** `loom-settings/src/integrations.rs`, `loom-settings/src/gui/pages/wallpaper.rs`.
**Ledger:** malformed target keys stored verbatim, same-named workspaces on different outputs collapse, runtime targets go stale.

- [ ] One parser/validator for target keys (`workspace:`, `output:`, `output:/workspace:`, `default`, legacy bare) used by read and write.
- [ ] Distinct rows per output for same-named workspaces; refresh on demand without rebuilding the page.
- [ ] Tests; suite; commit.

### Task 4: Per-device keyboard rows

**Files:** `loom-settings/src/catalog.rs`, `loom-settings/src/lib.rs`.
**Ledger:** per-device keyboard blocks collapse into one row.

- [ ] One owned row set per `keyboard "<device>"` block with the device name in the label; the unnamed block stays the global one.
- [ ] Tests (two devices, edit the second only); suite; commit.

### Task 5: Shared defaults and state paths

**Files:** `loom-settings/src/integrations.rs`, `loom-state/src/lib.rs` (or a small shared module).
**Ledger:** `default_panel()` duplicates serde defaults, empty `XDG_STATE_HOME` differs.

- [ ] One default panel definition shared with `loom-sidepanels` (a small JSON constant or a shared crate function).
- [ ] One state-path resolver used by settings and loomctl (empty XDG falls back the same way).
- [ ] Tests; suite; commit.

### Task 6: Transactional writes and page rebuilds

**Files:** `loom-settings/src/integrations.rs`, `loom-settings/src/gui/pages/sidepanels.rs`.
**Ledger:** state written before rules, Init/Advanced editor do not rebuild the page.

- [ ] Write both files through a staged temp+rename pair (both or neither), with the backup taken once.
- [ ] Rebuild the editor after Init config and after an Advanced JSON edit changes the file.
- [ ] Tests; suite; commit.

### Task 7: loom-monitor mirror dry run

**Files:** `loom-monitor/src/main.rs`.
**Ledger:** `mirror --dry-run` reports an empty plan.

- [ ] The dry run computes the planned mirror steps (`desired_from`) without touching the compositor and prints them.
- [ ] A unit test for the planned steps; suite; commit.

### Task 8: Plugin robustness

**Files:** `loom-companion/companion-plugin/src/lib.rs`, `loom-companion/companion-core/src/process.rs`.
**Ledger:** panics in a plugin `Drop`, stdin writer join outliving the deadline.

- [ ] Contain a panic in a plugin context's `Drop` (catch_unwind around the drop of plugin-owned contexts).
- [ ] Write stdin without a blocking join past the deadline (detached writer or closed pipe on timeout).
- [ ] Tests; companion suite; commit.

### Task 9: Empty match decision and docs

**Files:** `niri-config/src/misc.rs` (doc), `docs/wiki/Overview.md`, `docs/FEATURES.md`.

- [ ] Decision recorded: an empty `match {}` matches every window (current, documented behaviour) because it is the natural match-all; no behaviour change, with the rationale written down.
- [ ] Docs updated; commit.

### Task 10: Docs and final verification

- [ ] Document round 3 in `docs/STATUS.md` and the tool READMEs.
- [ ] Run every suite (compositor, niri-config, niri-ipc, companion, settings under Xvfb, wallpaper, monitor, completions) and record the results.
- [ ] Commit.
