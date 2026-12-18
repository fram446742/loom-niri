# Upstream sync system

**Date:** 2026-12-18
**Status:** Design

## Intent

Keeping this fork in sync with niri upstream and the reference forks is manual
and error-prone: merges entangle histories, drift is only noticed when someone
looks, and a rewrite once broke reference ancestry without anyone noticing.
The goal is a sync that is predictable, cheap to run, and automatic where it
can be.

## What exists today

- `contrib/check-upstream-drift.sh` reports drift; nothing runs it on a
  schedule.
- Reference forks are added as git remotes and merged into `main`, which makes
  their commits ancestors of ours (and entangles the DAG).
- `docs/UPSTREAM.md` documents a merge-based policy and a conflict map;
  `docs/COMPATIBILITY.md` records the pinned combinations.
- Integration rounds are done by hand in worktrees.

## Options considered

1. **Merge everything into `main` (today).** Simple to start, but each fork's
   history becomes part of ours; a fork rewriting a branch or our own rewrite
   breaks ancestry, and conflicts compound with every source.
2. **Patch-series downstream (stgit/quilt/jj).** Our features become an
   ordered patch series rebased on upstream. Clean upstream story and easy
   rebases, but hundreds of interlocking patches over a 4000-line divergence
   are a full-time job to keep green.
3. **Upstream-only merge lineage + ports for the rest (recommended).**
   `main` merges *only* `niri-wm/niri`. Every other reference fork is read and
   ported deliberately as our own commits (noting the source in the message).
   Upstream stays a true parent, so syncing is a normal `git merge upstream/main`
   with small drift; the other forks never entangle our DAG.
4. **Rebase our fork onto upstream.** Rewrites everything on every sync and
   loses merge provenance; rejected.

## Recommended design (option 3)

- **One lineage:** `main` keeps `upstream/main` as its only external ancestor.
  Reference forks stay as remotes for reading (`git log`, `git diff`) and for
  the drift report, never as merge parents.
- **Small, frequent upstream merges:** a scheduled job merges upstream weekly
  (or opens a PR when it moves), so the conflict set stays small.
- **Drift bot:** a GitHub Action runs `contrib/check-upstream-drift.sh` daily,
  computes `git rev-list --count main..<ref>` for every reference remote, and
  opens/updates one issue listing what moved (upstream first).
- **Modular changes:** keep Loom's features in new modules with thin
  registration diffs (the `UPSTREAM.md` conflict map), so upstream merges touch
  few shared lines.
- **`git rerere` on:** record conflict resolutions and reuse them on the next
  merge of the same files.
- **Port records:** when a reference feature is ported, the commit names the
  source repo/commit; when skipped, the reason goes in
  `docs/ECOSYSTEM_RESEARCH.md`.
- **`jj` optionally** for the rebase-heavy porting work (it records conflict
  resolutions per commit and rebases large stacks without losing them).

## What this does not solve

- A reference fork rewriting its own history: we never merge it, so it cannot
  break us.
- Upstream itself rewriting history: rare; the merge then has a wider base and
  `rerere` mitigates it.
- Automatic conflict *resolution*: conflicts in shared files still need a human
  (or an agent) - the system keeps them small and visible, not zero.

## Migration

1. Stop merging non-upstream forks into `main` (keep their remotes).
2. Add the drift Action.
3. Enable `rerere` locally and document it in `CONTRIBUTING.md`.
4. Keep the current `main` as is; the next upstream sync is a plain merge.
