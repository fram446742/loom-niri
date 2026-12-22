# Backlog closure design

Date: 2026-12-22
Status: approved scope, execution plan pending

## Intent and why

Loom's planned feature work is closed (polish rounds 1-3, reference-fork
integration, AUR release), but the project still carries a documented
backlog: dropped reference features, hundreds of deferred polish minors,
formal-verification coverage that stops at two files, a few technical
follow-ups and housekeeping. This project closes that backlog so the tree
starts from a clean slate.

## Goals

- Every item of `resume-2026-12-12/DROPPED-FEATURES.md` is either ported or
  re-verified against the current code and documented as not-ported for a
  current reason.
- Every one of the 306 deferred polish minors is triaged: fixed, or dismissed
  with a written reason. Nothing is silently dropped.
- The Kani audit covers the whole tree: every pure helper with a property
  worth proving has a harness, it runs green, and the results are documented.
- The technical follow-ups are fixed: the shared state-path resolver is used by
  every crate that reads `XDG_STATE_HOME`, `niri-ipc --all-features` compiles,
  and the overview continuity test covers the combined scenario (or documents
  its threshold).
- Housekeeping is done: merged branches deleted, the dead `kde` remote removed,
  the handoff refreshed, and the AUR package republished from the resulting
  `main`.

## Non-goals

- No new user-facing features outside the reference-fork inventory.
- The standalone `better-nsticky` app stays as it is.
- No change to the upstream-sync policy or the single-Smithay-fork decision.
- Kani stays a dev tool: no crate dependency, and CI integration is not part
  of this project (possible follow-up).

## Anti-goals

- Losing any Loom functionality while porting a reference feature.
- Merging reference forks into the history DAG (they are ported as our own
  commits).
- A triage that discards items without a written reason.
- Parallel worktrees writing the same files.

## Constraints

- One writer per worktree; parallel phases use separate worktrees.
- Kani cannot compile the main `niri` crate (ICE on a dependency intrinsic).
  Harnesses live next to the code behind `#[cfg(kani)]` and are driven by
  `verification/kani`, which includes the real sources.
- Rust edition 2024, MSRV 1.95.
- No new external dependency in shipped crates.
- Every phase keeps the full gate of its area green before merging.

## Approaches considered (decided in conversation)

| Question | Options | Chosen | Why |
| --- | --- | --- | --- |
| The 306 deferred minors | Fix all literally / round 3 only / triage then fix | Triage then fix | Most are nits or already-fixed duplicates; a triage keeps every item decided without pretending all deserve code. |
| Kani scope | Full audit / layout only / +CI / document only | Full audit with harnesses | The goal is formal verification wherever it is useful, not only where it started. |
| The 13 not-recommended dropped features | Re-verify then port cheap / document only / port everything still missing | Re-verify, then judge each case on its merits: port and document, or document only | The user wants no half-decisions and also the best performance/practice trade-off per case; #7/#8/#9/#10 especially are judged one by one against Loom's current design instead of ported blindly. |
| biri focus-ring/shadow fades (#1) | Port / not | Port | The only visibly user-facing dropped feature left. |
| hide/unhide workspace (#2) | Implement real actions / drop IPC variants | Implement real actions | The IPC already advertises them; silently toggling is worse than either fix. |
| Execution | Sequential / parallel phases | Parallel phases in separate worktrees | Matches how the project has been run, with file-ownership rules to avoid collisions. |

## Workstreams

Each workstream is one branch and one worktree, merged into `main` in order
once its gate is green.

### P1 - Reference features to port (`feat/reference-parity`)

- #2: real `hide-workspace` / `unhide-workspace` actions plus the `focus` flag
  on `toggle-workspace-visibility`, with binds, IPC coherence and the wiki
  section.
- #16: `update_keyboard_focus()` at the batch IPC idle site.
- #1: biri's animated focus-ring/shadow fades, adapted to Loom's
  `focus_ring_anim` implementation.

### P2 - Re-verification of the dropped items (`feat/dropped-recheck`)

- Re-check the 13 not-recommended items and #5 against the current code, with
  fresh evidence (symbols and file:line).
- For each item still missing, decide case by case: port and document, or
  keep Loom's current design and document why. #7/#8/#9/#10 are the delicate
  ones (bookkeeping, a deliberately chosen animation default, navigation
  helpers, an API shape): weigh the performance/practice gain against drift
  from the reference forks before deciding.
- Every row of `DROPPED-FEATURES.md` ends with a current verdict.
- #11/#14 (fork packaging, Smithay pins) remain N/A by design.

### P3 - Deferred minors (`polish/deferred`)

- One triage ledger covering all 306 entries: `fix`, `dismiss (reason)` or
  `duplicate of N` / `already fixed`.
- The ledger is reviewed before code starts.
- Fixes are batched by crate and file ownership, each batch with its own gate.
- Dismissals are summarized in `docs/STATUS.md`; the working ledger lives in
  `.superpowers/sdd/2026-12-22-deferred-triage/progress.md`.

### P4 - Kani expansion (`formal/kani-expansion`)

- Audit every pure helper in the tree (layout math, config parsing helpers,
  state-path resolution, sticky order/strip, IPC-less serialization helpers)
  and classify each as harness-worthy, bounded-harness, or rejected with a
  reason.
- Add harnesses to `verification/kani` for the `niri` crate and add per-crate
  Kani verification members where a separate workspace is needed.
- Every new harness is bounded (like the strip harnesses), runs green, and is
  documented in `docs/TESTING.md` with its property and time.
- Rejected candidates are recorded with their reason, extending the existing
  "surveyed and rejected" section.

### P5 - Technical follow-ups (`fix/followups`)

- Move the remaining `XDG_STATE_HOME` readers (`loom-wallpaper`,
  `loom-session`, `loom-monitor`, `loom-shot`, `loom-companion`) onto the shared
  resolver.
- Make `cargo test -p niri-ipc --all-features` compile (the pre-existing E0277
  on `HdrModeArg`/`HdrToSet` serialization) and keep the default feature set
  green.
- Cover the combined "vertical main axis + top bar + reserved strip" overview
  scenario, or document the 1.008 px threshold with its reason.
- Decide the fate of the bounded `spawn` wait in `loom-monitor` (keep with a
  comment, or replace with a start-time based ownership check).

### P6 - Cleanup and release (`chore/backlog-closure`)

- Delete merged branches (`formal/kani`) and the dead `kde` remote.
- Refresh `HANDOFF-2026-12-22.md` and `docs/STATUS.md`.
- Regenerate `.SRCINFO` and republish the AUR package from the final `main`.

## Parallelism and ownership

- P1, P2, P3 and P5 start in parallel worktrees; one writer per worktree.
- P1, P2 and P4 touch the same compositor files, so P4 starts only after P1
  and P2 are merged (P4's harnesses live next to the code they verify).
- P3 is settings/companion-heavy and runs alongside the compositor work.
- Merges into `main` are serial, in phase order, each after its own gate.
- If two workstreams turn out to need the same file, the later one waits for
  the merge instead of duplicating the edit.

## Verification

- Per phase: the suites of the touched area (compositor lib tests, settings
  under Xvfb, companion, monitor, wallpaper, config), fmt and clippy.
- Every ported feature keeps or extends its reference-fork tests when they
  exist.
- Kani: each harness green, with its runtime recorded.
- Final: the full matrix on the merged `main`, plus a fresh `loom-niri validate`
  of `resources/loom-config`.

## Definition of done

- `DROPPED-FEATURES.md` has no unresolved rows.
- The deferred ledger has zero untriaged entries.
- Every Kani candidate is either a green harness or a documented rejection.
- No crate reads `XDG_STATE_HOME` without the shared resolver.
- `cargo test -p niri-ipc --all-features` compiles.
- `main` is clean: no merged work branches, no dead remotes, AUR republished,
  handoff current.

## Calls made resolving the builder check

- **P3 baseline:** the universe is the 306 `minor (deferred)` entries across the
  `.superpowers/sdd/*/progress.md` ledgers. The triage is seeded with the
  verdicts already recorded in `resume-2026-12-12/DEFERRED.md` and the
  2026-12-18 cleanup reports: entries already marked fixed are verified against
  the current code instead of re-fixed. The 5 `minor (parked)` lines get a
  verdict too; `out-of-scope` lines are enumerated but stay out.
- **Dismissal bar:** correctness, data loss, security, crashes and
  user-visible bugs must be fixed. Style, naming, test-shape and
  documentation nits may be dismissed with a written reason.
- **Record location:** the durable record goes in the repo (`docs/STATUS.md`
  summary plus the updated `docs/TESTING.md` for Kani). The working triage
  ledger lives in the main checkout's `.superpowers`, not inside a worktree,
  so it survives the worktree's removal. `DROPPED-FEATURES.md` lives outside
  the repo; P2 updates it there and mirrors the final verdicts into
  `docs/STATUS.md`.
- **Deliberate Loom differences** (#7, #8, #9, #10): judged one by one, as
  recorded in the approaches table and P2.

## What is left to the builder

- Batching and ordering of the deferred fixes inside P3.
- Harness bounds and solver choices for the new Kani proofs.
- Exact squash/commit granularity per workstream.
