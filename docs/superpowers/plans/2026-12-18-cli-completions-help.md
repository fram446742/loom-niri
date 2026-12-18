# CLI completions and help Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every Loom CLI has complete, contextual shell completions (bash, fish, zsh) and a complete, consistent `--help`, generated from one declaration per binary.

**Architecture:** The hand-written `CLIS` dict in `packaging/scripts/generate-completions.py` becomes one JSON spec per binary under `packaging/completions/specs/<bin>.json` with a nested command tree (each command has its own options, optional value/choices). The generator emits per-subcommand completions with descriptions for fish/zsh, supports `--bin <name>` for isolated regeneration, and `--check` stays the CI gate. Each binary's spec is filled from its real parser, and its help text is completed in the same task that audits it.

**Tech Stack:** Python 3 (stdlib only) for the generator, Rust for the CLIs.

**Spec:** the CLI parity rule in `docs/MODULES.md` and `docs/FEATURES.md` ("every option in config, CLI and GUI").

## Global Constraints

- No new dependency for the generator (stdlib only).
- The generated files stay committed under `packaging/completions/` and installed by the packages.
- `python3 packaging/scripts/generate-completions.py --check` must pass after every task.
- A binary's spec is the single source of truth for its completions; do not hand-edit generated files.
- Help text lists every command the parser accepts and no command it does not.

## Review Focus

1. An option that takes a value (`--path PATH`): the next word is not completed as a command.
2. Nested subcommands (`loomctl shot record --codec <TAB>`): the options of the deepest command are offered.
3. A command alias or repeated flag: completed once, without duplicates.
4. A CLI whose parser gained a command but whose spec did not: the audit step must catch it.
5. Descriptions with quotes/spaces: fish/zsh output stays valid shell.

---

### Task 1: Spec files and contextual generator

**Files:**
- Modify: `packaging/scripts/generate-completions.py`
- Create: `packaging/completions/specs/loomctl.json`
- Test: `packaging/scripts/generate-completions.py --check`

**Interfaces:**
- Produces: a spec schema `{"bin": str, "about": str, "options": [Option], "commands": [Command]}` with `Option { "name": str, "value": str|null, "choices": [str]|null, "about": str }` and `Command { "name": str, "about": str, "options": [Option], "commands": [Command] }`; `--bin <name>` regenerates only that binary's three files; `--check` verifies all committed outputs.

- [ ] **Step 1: Write the failing check** by creating `specs/loomctl.json` with one nested command (`shot` → `record` with `--codec` choices) and running `--check`: it must fail because the generated files do not match.
- [ ] **Step 2: Implement** the loader, the nested emitter for bash/fish/zsh, and `--bin`; regenerate.
- [ ] **Step 3: Verify** `python3 packaging/scripts/generate-completions.py --check` passes and `grep -A3 "record" packaging/completions/fish/loomctl.fish` shows the codec choices.
- [ ] **Step 4: Commit** `git commit -m "build(completions): per-binary specs with nested commands"`.

---

### Task 2: loomctl and companion CLI specs and help

**Files:**
- Modify: `packaging/completions/specs/loomctl.json`, `packaging/completions/specs/loom-companion.json`, `packaging/completions/specs/loom-companion-daemon.json`, `src/bin/loomctl/main.rs`, `loom-companion/loom-companion/src/main.rs`
- Test: `generate-completions.py --check` and the CLIs' own help tests.

- [ ] **Step 1: Audit** each parser (`loomctl` tool list and flags, companion client commands, daemon flags) and list every command/option missing from the spec or the help.
- [ ] **Step 2: Fill the specs and the help text** (grouped by category, one line per command, options with values, examples section).
- [ ] **Step 3: Verify** `--check`, `cargo run --bin loomctl -- --help`, `loom-companion --help`, `loom-companion-daemon --help`.
- [ ] **Step 4: Commit** `git commit -m "feat(cli): complete loomctl and companion completions and help"`.

---

### Task 3: Tool specs and help, batch A

**Files:**
- Modify: `packaging/completions/specs/{loom-shot,loom-monitor,loom-session,loom-wallpaper}.json` and the matching `--help` sources under `loom-*/src`.
- Test: `generate-completions.py --check` plus each tool's `--help` smoke test.

- [ ] **Step 1: Audit each parser**, command by command, including nested verbs (`shot record`, `monitor rules`, `session history`, `wallpaper scene`).
- [ ] **Step 2: Fill the specs and complete the help** (every command, options with values and choices, consistent style).
- [ ] **Step 3: Verify** `--check` and `--bin` regeneration for each of the four.
- [ ] **Step 4: Commit** `git commit -m "feat(cli): complete shot, monitor, session, wallpaper completions and help"`.

---

### Task 4: Tool specs and help, batch B

**Files:**
- Modify: `packaging/completions/specs/{loom-audio,loom-sidepanels,loom-sidepanels-stack,loom-settings,loom-settingsctl,loom-portal,loom-portal-picker,loom-tui,loom-brightness,loom-auto-hdr,loom-doctor}.json` (names as declared by the generator) and the matching help sources.
- Test: `generate-completions.py --check`.

- [ ] **Step 1: Audit each parser** as in Task 3.
- [ ] **Step 2: Fill the specs and complete the help.**
- [ ] **Step 3: Verify** `--check`.
- [ ] **Step 4: Commit** `git commit -m "feat(cli): complete the remaining tool completions and help"`.

---

### Task 5: Docs and full verification

**Files:**
- Modify: `packaging/scripts/generate-completions.py` (module docstring), `docs/PACKAGING.md`, `loom-settings/README.md` if it lists CLIs.

- [ ] **Step 1: Document** the spec schema and how to add a command (one JSON edit, `--bin`, `--check`).
- [ ] **Step 2: Run the full verification**

```sh
python3 packaging/scripts/generate-completions.py --check
cargo test --workspace
cargo test --manifest-path loom-companion/Cargo.toml --workspace
cargo fmt --all --check
```

- [ ] **Step 3: Commit** `git commit -m "docs: completion specs"`.
