# Polish round 2: larger deferred tasks Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the larger deferred findings of every earlier plan, implement the upstream sync system, and verify every new feature.

**Architecture:** Each task consolidates one area (settings, compositor, packaging, companion, sync, testing). Implementers read the exact ledger entries in `.superpowers/sdd/*/progress.md` and the cleanup reports in `resume-2026-12-12/`, fix with TDD, and keep each area's suite green.

**Tech Stack:** Rust 2024 (MSRV 1.95), GTK4/libadwaita, Python 3 (completion generator), GitHub Actions for the drift bot.

**Spec:** `docs/superpowers/specs/2026-12-18-upstream-sync-design.md` for Task 9; the per-item descriptions come from the ledgers and `resume-2026-12-12/DEFERRED.md`.

## Global Constraints

- Every fix keeps the owning tool's config authority rules and goes through existing helpers.
- No new external dependency.
- Each area's tests stay green; `cargo fmt --all --check` clean.
- A task may skip an item only with a written reason in its report.

## Review Focus

1. A skipped item is justified in writing, not silently dropped.
2. Unknown JSON fields still survive every new writer.
3. No new unbounded lock hold, allocation in a hot path, or reference cycle.
4. The drift bot fails loudly, not silently.
5. Every new feature surface has at least one automated test or a documented manual check.

---

### Task 1: Settings row metadata and validation

**Files:** `loom-settings/src/catalog.rs`, `loom-settings/src/gui/settings.rs`, `loom-settings/src/integrations.rs`, tests in place.
**Ledger:** `2026-12-11-settings-full-niri-catalog`, `2026-12-17-sidepanels-full-gui`, `2026-12-17-settings-plugins-page` entries about default values, `max-bpc`, theme/panel JSON.

- [ ] Show the effective default for Bool/number rows whose key is absent (a Bool default-true must not look off; a number shows its default instead of 0).
- [ ] Restrict `max-bpc` to 6/8/10/12/14/16 (`niri_ipc::MaxBpc::try_from`).
- [ ] Validate `theme`/panel JSON against the owning app's rules before writing (reject on error, keep the form).
- [ ] Tests for each; run the loom-settings suite; commit.

### Task 2: Settings repeatable keys

**Files:** `loom-settings/src/catalog.rs`, `loom-settings/src/nodes.rs`, fixture + oracle.
**Ledger:** repeated-key entries (`open-on-output`, `ignore-drm-device`, `open-on-output` in workspaces).

- [ ] Model repeated keys as ordered lists with add/remove/move instead of one text row that edits the first occurrence.
- [ ] Tests: two `open-on-output` entries survive an edit of one; removal deletes the right one.
- [ ] Run the suite; commit.

### Task 3: Settings presets and widget ownership

**Files:** `loom-settings/src/gui/pages/{sidepanels,shaders}.rs`, `loom-settings/src/catalog.rs`.
**Ledger:** cross-file duplicate presets, Rc cycles.

- [ ] Warn when a preset name exists in more than one file (merged-config duplicate) and disable its rows.
- [ ] Break the Add/Save closure ownership cycles (weak handles) in the sidepanels and plugins pages.
- [ ] Tests (duplicate preset disables the row; no cycle by construction documented); run; commit.

### Task 4: ConfigSet duplicate-key model

**Files:** `loom-settings/src/configset.rs`, `loom-settings/src/lib.rs`.
**Ledger:** `ConfigSet::apply` collapses repeated keys.

- [ ] Apply patches per occurrence (index-aware) instead of removing duplicates, with a test: two identical keys, edit the second only.
- [ ] Run the suite; commit.

### Task 5: Sticky strip internals

**Files:** `src/layout/{sticky_order,sticky_strip,monitor,mod}.rs`.
**Ledger:** `2026-12-11-sticky-overview-strip` entries.

- [ ] Cache compiled regexes per config generation (no recompile per frame).
- [ ] Separate runtime order state per strip (overview and grid).
- [ ] Drag reorder resolves the target by window id, not index.
- [ ] Tests for each (regex cache hit, per-strip override, id-based reorder); `cargo test -p niri --lib sticky`; commit.

### Task 6: Grid sticky visuals

**Files:** `src/layout/{workspace,monitor}.rs`, `src/layout/grid_overview.rs`.
**Ledger:** Task 5 of the sticky plan (focus ring, minimized highlight, tab indicator, close-animation pop).

- [ ] Sticky grid cells get the same focus ring/tab indicator/minimized highlight as other cells.
- [ ] Sticky cells animate with the grid close instead of popping to floating positions.
- [ ] Tests; `cargo test -p niri --lib`; commit.

### Task 7: Completion generator hardening

**Files:** `packaging/scripts/generate-completions.py`, `packaging/completions/specs/*.json`, tool help sources.
**Ledger:** `2026-12-18-cli-completions-help` entries.

- [ ] Add a Python test suite (stdlib `unittest`) for the loader/normalizer/emitters, run from `scripts/test-all.sh`.
- [ ] Support value kinds in the spec: optional values (`--opt[=value]`) and inline `--opt=value` completion.
- [ ] Per-command help audit: every subcommand's `--help` is complete and consistent (the ledger lists the gaps).
- [ ] Verify `--check` and the shell syntax checks; commit.

### Task 8: Companion robustness leftovers

**Files:** `loom-companion/companion-daemon/src/{lib,main}.rs`, `loom-companion/companion-plugin/src/lib.rs`, `loom-companion/companion-parking/src/lib.rs`.
**Ledger:** `2026-12-10-plugin-system`, `2026-12-18-nsticky-parity` remaining entries.

- [ ] Unload plugins on daemon shutdown (signal handling, not only `--once`).
- [ ] Do not hold the plugin-manager mutex across service connect/describe/join.
- [ ] Clean stale cross-lot parking records when a window is restored.
- [ ] Tests for each; companion workspace suite; commit.

### Task 9: Upstream sync system

**Files:** `.github/workflows/drift.yml` (new), `contrib/check-upstream-drift.sh`, `CONTRIBUTING.md`, `docs/UPSTREAM.md`.
**Spec:** `docs/superpowers/specs/2026-12-18-upstream-sync-design.md`.

- [ ] A scheduled workflow runs the drift script for every reference remote and opens/updates one issue with the per-remote counts (upstream first).
- [ ] Document the upstream-only merge lineage policy and `git rerere` in CONTRIBUTING/UPSTREAM.
- [ ] Test the workflow script locally (dry run of the drift computation); commit.

### Task 10: Feature verification pass

**Files:** tests across the workspaces; `resume-2026-12-12/FEATURE-CHECKLIST.md` (new).

- [ ] For every plan delivered in this session, list its Review Focus items and confirm each has an automated test or is marked manual/hardware.
- [ ] Add the missing automated tests (or record why an item is manual).
- [ ] Run every suite (compositor, niri-config, niri-ipc, companion, settings under Xvfb, wallpaper, monitor, completions) and record the results.
- [ ] Commit the checklist and the added tests.

### Task 11: Docs and final verification

**Files:** `README.md`, `docs/*.md`, per-tool READMEs as needed.

- [ ] Document the round-2 fixes and the sync policy.
- [ ] Run the full verification and `mkdocs build --strict`.
- [ ] Commit.
