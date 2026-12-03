# Loom validation infrastructure

This directory is the Phase 0 foundation for the functional validation campaign.
It does not claim that any feature works. It records what exists, what must be
observed, and how every run identifies its machine, binary and configuration.

The authoritative human provenance for adapted upstream tests remains
[`docs/REFERENCE_TESTS.md`](../docs/REFERENCE_TESTS.md). `inventory/features.toml`
is the machine-readable coverage manifest; `upstream/` adds source revisions and
the current gap list without replacing that document.

## Safety rules enforced here

- A case never uses `~/.config/niri`, `~/.config/loom-niri`, a production
  `NIRI_SOCKET`/`LOOM_NIRI_SOCKET`, or a system-installed `niri`/`loom-niri`
  binary.
- Every case runs with private `HOME`, `XDG_*`, `TMPDIR` and no compositor
  socket unless it explicitly opts into a production target.
- DRM/KMS cases are skipped unless `--allow-drm` is given; that flag is only for
  a prepared, authorized Phase 4 run.
- A binary is accepted only after its path and `argv[0]` identity are checked;
  SHA-256, `--version` commit and profile are recorded and are enforced when a
  caller declares an expected commit or profile. Dirty trees are refused unless
  `--allow-dirty-binary` (runner) or `--allow-dirty` (verify-binary) is explicit.
- Cleanup deletes only a harness-created temp directory carrying
  `.loom-validation-owner`; there are no wildcard deletions.

Every operation that can affect a live session, display state or persistent
data, with its rollback and safer alternative, is listed in
[`RISK_REGISTER.md`](RISK_REGISTER.md).

## Current evidence index

Start with [`reports/`](reports/):

| Report | Covers |
|---|---|
| `phase0-2026-11-27.md` | Infrastructure, guards, smoke cases |
| `phase1-2026-11-27.md` | Full automated baseline and gate |
| `phase2-2026-11-27.md` | Ported upstream tests and provenance |
| `phase3-2026-11-27.md` | Headless E2E cases |
| `phase4-live-2026-11-28.md`, `live-runtime-2026-11-29.md` | Live AMD HDR/VRR/10-bit/sync/capture evidence |
| `phase5-2026-11-28.md` | Headless performance baseline |
| `phase6-2026-11-28.md` | Machine B NVIDIA core |
| `regression-2026-11-29.md` | Full workspace/tool regression |
| `source-verification-2026-11-30.md` | Sidepanels HiDPI and grid key handling at HEAD: unit tests, headless cases, binary fingerprint |
| `baseline-deviations-2026-11-30.md` | User-config and install deviations, binary/package alignment and blocked operations |
| `clipboard-2026-11-30.md` | Wayland↔X11 clipboard root cause, agent-seat fallout and single-manager inventory |
| `desktop-fixes-2026-12-01.md` | Helper port, settings/wallpaper/config, sidepanels, Background full-output pin, CI hardening and live binary alignment at `b62ae887` |
| `deviations-2026-12-03.md` | User-level mutation ledger (config, units, helpers, state) with hashes, rollback sources, and live/installed/packaged/source alignment |
| `harness-2026-12-03.md` | Harness entrypoint/emitter audit, manifest/report-path check, dirty-binary and production-env fixes, doc claim corrections |
| `unverified-2026-11-28.md` | Everything still blocked or pending |

A feature may link evidence with `reports = [...]` in `inventory/features.toml`
(file names under `reports/`); the harness refuses a declared report file that
is missing. Linking reports is optional, so a feature without live evidence can
still carry its source, tests and campaign status.

## Quick start (non-disruptive)

```sh
cd <repo-root>

# Manifest and self-tests
python3 -m validation.harness.cli manifest
python3 -m validation.harness.selftest

# Smoke cases, JSON + JUnit reports
python3 -m validation.harness.cli run-suite \
  --case-dir validation/cases/smoke \
  --out /tmp/loom-validation-smoke --machine A

# Phase 3 headless E2E (verified build from a clean checkout)
PATH=/path/to/companion/bin:/path/to/tool/bin:$PATH \
python3 -m validation.harness.cli run-suite \
  --case-dir validation/cases/headless \
  --out /tmp/loom-phase3-headless --machine A \
  --binary /path/to/target/debug/loom-niri \
  --binary-commit <commit>

# Fingerprint (standalone; can be piped over SSH)
python3 validation/harness/fingerprint.py --machine A --out /tmp/loom-fp-A.json
python3 validation/harness/fingerprint.py --machine A --light
```

Run everything from the repository root. `python3 -m validation.harness.cli`
requires the package layout; the standalone fingerprint script does not import
the harness.

## Commands

| Command | Purpose |
|---|---|
| `cli.py manifest` | Parse and validate `features.toml`; print status counts. |
| `cli.py fingerprint` | Record OS, kernel, CPU, GPU, Vulkan, DRM, EDID/HDR, packages, Rust, Git and binary hashes. |
| `cli.py verify-binary --binary PATH --identity niri --expect-commit REV` | Refuse a missing, system, wrong-commit, dirty or wrong-identity binary. |
| `cli.py run --case FILE --out DIR` | Run one TOML case in a private temp environment. |
| `cli.py run-suite --case-dir DIR --out DIR` | Run a directory and write `results.json`, `junit.xml`, `summary.txt`. |
| `cli.py schema-check RESULT.json` | Validate a result against `schemas/result.schema.json`. |

Exit codes: `0` pass/skip, `1` a case failed or errored, `2` guard/usage refusal.

## Result record

Every case emits a JSON record with: schema version, case id, feature, layer,
machine, commit, verified binary metadata (path, identity, SHA-256, version,
commit, dirty state, profile, declared features), config SHA-256, requirements,
environment summary, command, exit code, assertion list, artifact paths, status,
duration, stdout/stderr tails, case path, temp dir and timestamps. JUnit is
generated from the same records.
Reports are written to `--out` (default: a new `/tmp/loom-validation-report-*`).

The temp directory is kept by default as evidence. Use `--cleanup` only after
review; it verifies the owner marker and path before removing anything. The
runner keeps the private tree under `/tmp` so compositor IPC socket paths stay
below the 108-byte `sun_path` limit.

## Case format

See `cases/smoke/*.toml`. Required fields:

```toml
id = "SMOKE-ECHO"              # uppercase, stable
feature = "infra.reporting"    # must exist in features.toml
layer = "static"               # static|unit|integration|e2e|graphics|hardware|performance
machine = "any"                # A|B|any
description = "..."
command = ["${PYTHON}", "-c", "print('ok')"]
assertions = [
  { kind = "exit_code", equals = 0 },
  { kind = "stdout_contains", text = "ok" },
]
```

Optional: `timeout_s`, `cwd` (`repo`/`temp`/path), `env` table, `config` path,
`binary` path, `binary_identity`, `binary_commit`, `binary_profile`,
`binary_features`, `dependencies` (executable names checked before the case),
`artifacts`, `requires = { graphical, drm, compositor, production, private_bus,
hardware }`. A missing dependency skips the case with an explicit reason.

Placeholders: `${REPO}`, `${TMP}`, `${PYTHON}`, `${BINARY}`. The runner expands
them after creating the private temp tree. `${BINARY}` is the verified binary
path, never a fallback.

Supported assertions: `exit_code`, `stdout_contains`, `stderr_contains`,
`stdout_matches`, `file_exists`, `file_sha256`, `json_path_equals`.

## Fixtures

`fixtures/configs/minimal.kdl` is the only compositor fixture in Phase 0. It has
no startup apps, scripts, portals, personal binds or user paths. Never point a
test at a user configuration. `fixtures/stubs/` contains fake binaries and guard
checks used only by the smoke tests; they must never be used as a compositor.

## Isolation

- Each case gets `mktemp -d`-style `loom-validation-<ID>-*` containing `home`,
  `config`, `cache`, `state`, `data`, `run`, `tmp`, stdout/stderr and an owner
  marker.
- `NIRI_SOCKET`, `LOOM_NIRI_SOCKET`, `WAYLAND_DISPLAY`, `DISPLAY` and
  `DBUS_SESSION_BUS_ADDRESS` are removed from the child environment.
- A test that needs a compositor must point at the verified binary and the
  fixture; a test that needs DRM must be marked and explicitly authorized.
- `scripts/pending-checks/lib-guard.sh` applies the same rules to the legacy
  manual scripts.

## Maintenance

1. Add one entry to `inventory/features.toml` with source, implementation, local
   tests, upstream tests, acceptance IDs and status. Record the levels actually
   demonstrated in `verified` (the campaign's independent levels); link evidence
   with `reports = ["…"]` (file names under `reports/`). `manifest` refuses
   missing report links and unknown verification levels.
2. Add or reference an acceptance criterion in `inventory/acceptance-criteria.md`.
3. Add a case under `cases/<layer>/`; link its feature id.
4. Run the case and store the result under a reviewed baseline path, not
   directly over an approved baseline.
5. When porting an upstream test, record the repository, commit, original test
   name and adaptation in `upstream/provenance.md` and `docs/REFERENCE_TESTS.md`.

`status` is the campaign workflow state (TESTS_IDENTIFIED, TESTING, PASSED,
BLOCKED, …). Verification is tracked separately in `verified`, never collapsed
into a single PASS: COMPILED, STATICALLY VALIDATED, UNIT TESTED, INTEGRATION
VERIFIED, END-TO-END VERIFIED, HARDWARE VERIFIED, PERFORMANCE VERIFIED,
REGRESSION VERIFIED, FULLY VERIFIED. `forget` nothing: a feature can be UNIT
TESTED and still blocked on HARDWARE VERIFIED.

## Scope and current state

Implemented: manifest, acceptance structure, upstream revision map, JSON schema
+ JUnit, fingerprint, binary guard, production socket/config/DRM guards, minimal
fixture, case runner, self-tests, smoke cases and maintenance docs. Phases 1–3
added the full automated baseline, the ported upstream tests and the 14-case
headless E2E suite; Phase 5 added a headless performance baseline and Phase 6
ran the eight-case NVIDIA core on Machine B. Evidence lives under `reports/`.

Still blocked, and never reported as passing: live KMS/HDR/VRR/BPC runs that
need VT/DRM authorization, physical HDR colorimetry, controlled hotplug and
suspend/resume, Spectacle's own flow, a real portal/PipeWire session, and the
NVIDIA scanout/presentation checks. See `reports/unverified-2026-11-28.md`.
