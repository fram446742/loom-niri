# Source verification of sidepanels HiDPI and grid key handling — 2026-11-30, Machine A

Scope: the two code surfaces landed just before this pass, verified at the
current HEAD rather than at the older installed packages:

| Commit | Subject | Surface |
|---|---|---|
| `801bfc36` | fix(sidepanels): render at the output buffer scale | `loom-sidepanels` render path and Wayland scale plumbing |
| `e8560ad2` | feat(grid): keep unbound keys inside the grid overview | `src/input/mod.rs` key interception |
| `d94952a1` | feat(grid): navigate overview cells with arrow keys | `src/input/mod.rs` hardcoded grid binds |

## Repository state

```
HEAD             3ace3fc76c1b8995e72ed94d35548c34bcb39042 (main)
git status       6 modified under docs/, 1 untracked docs/AUDIT_2026-11-27.md
```

The dirt is documentation only (`docs/ARCHITECTURE.md`, `AUDIT.md`,
`COMPATIBILITY.md`, `ECOSYSTEM.md`, `FEATURES.md`, `MODULES.md`, plus
untracked `docs/AUDIT_2026-11-27.md`). No source, build or config file is
modified; it only makes `git describe`/`--version` report
`3ace3fc7-modified`, which is why `--allow-dirty` is passed to the binary
check. Nothing in the changed code paths imports `docs/`.

## Environment

Fingerprint: `/tmp/fp-a-20261130.json` (written by
`python3 -m validation.harness.cli fingerprint --machine A`).

- Host `cachyos-9950X3D`, kernel `7.4.0-rc4-1-cachyos-rc`, CachyOS rolling.
- CPU AMD Ryzen 9 9950X3D (32 threads); GPUs RX 9070 XT (`card1`, connected
  DP-1, HDR EDID) and Raphael iGPU (`card0`); Mesa/RADV 26.3.1.
- `rustc 1.102.0-nightly (c82ce1563 2026-11-27)`,
  `cargo 1.102.0-nightly (ae8f06eb4 2026-11-21)`, wayland 1.26.0.
- Session is live Loom (`XDG_SESSION_DESKTOP=loom-niri`), but every build,
  test and case below ran isolated: `CARGO_TARGET_DIR` outside the checkout
  and probes that unset `NIRI_SOCKET`/`LOOM_NIRI_SOCKET`/`WAYLAND_DISPLAY`/
  `DISPLAY`/`DBUS_SESSION_BUS_ADDRESS`. No production socket, config or
  service was touched.

## Commands and raw logs

All commands run from the repository root with
`CARGO_TARGET_DIR=/var/tmp/loom-verify-20261130`. Raw logs in
`/var/tmp/loom-verify-20261130-logs/`.

```
cargo test --manifest-path loom-sidepanels/Cargo.toml --lib          # sidepanels-lib.log
cargo test --manifest-path loom-sidepanels/stack/Cargo.toml          # sidepanels-stack.log
cargo test -p niri --lib 'input::tests::grid_'                       # niri-grid-input.log
cargo build -p niri                                                  # build-niri.log
cargo build --manifest-path loom-sidepanels/Cargo.toml               # build-sidepanels.log
python3 -m validation.harness.cli verify-binary \
  --binary /var/tmp/loom-verify-20261130/debug/loom-niri \
  --identity loom-niri --expect-commit 3ace3fc7... --allow-dirty --profile debug
```

Unit test results:

| Suite | Result |
|---|---|
| `loom-sidepanels --lib` | **71 passed, 0 failed, 0 ignored** |
| `loom-sidepanels/stack` (one lib target; two extra 0-test targets) | **105 passed, 0 failed, 0 ignored** |
| `niri --lib input::tests::grid_` | **6 passed, 0 failed, 0 ignored, 837 filtered out** |

The sidepanels count includes `tests::renders_background_header_and_rows`,
extended by `801bfc36` to assert the scaled path: `render_with_scale(260, 200,
None, 2)` yields 520x400, stride 2080, data len 520*400*4, and
`render_strip_scaled(10, 100, 2)` yields 20x200.

The grid filter selects the six tests covering the changed code:
`grid_and_overview_hjkl_are_hardcoded_focus_binds` (now also asserts
Left/Right/Up/Down mapping and that arrows fall through with modifiers),
`grid_takes_unbound_keys_from_windows_inside_it` (new
`grid_should_block_window_input` matrix), plus the pre-existing
return/escape/click/wheel grid tests.

## Binary under test

`cargo build -p niri` finished the dev profile; the manifest has two bin
targets sharing `src/main.rs` (`loom-niri`, `niri`), so both were produced.

```
path     /var/tmp/loom-verify-20261130/debug/loom-niri
sha256   f6aa4e123c408a8ff3bb1379a4afd5f55f779b6850f2e300f0b16f280f5e4ec7
version  loom-niri 26.4.0+loom.1 (3ace3fc7-modified)
verify-binary  commit 3ace3fc7, profile debug, dirty true, identity loom-niri
```

Sidepanels client built from the same tree (HEAD includes `801bfc36`) and put
first on `PATH` for the sidepanels case:

```
path     /var/tmp/loom-verify-20261130/debug/loom-sidepanels
sha256   7810ca28348908634dc8152c99b58736c8935e0eb181b7f150e2b8d3f18b62f1
version  loom-sidepanels 0.2.0
```

The probe was the source-built binary, not the installed one: the case JSON
records `observations.sidepanels_sha256` = `7810ca28…`, matching the build
above. For reference, the installed `/usr/bin/loom-sidepanels` is
`0.2.0` sha256 `3e030525…` (AUR `loom-sidepanels-git r4025.gd94952a-1`),
i.e. older than `801bfc36`; it was not used and is not what this pass
verified.

## Headless E2E results

Each case run separately; JSON in `results/`, JUnit written from that result
with the harness's own `validation.harness.report.write_junit`. Artifacts
under `/var/tmp/loom-verify-20261130-cases/`.

```
python3 -m validation.harness.cli run \
  --case validation/cases/headless/headless-sidepanels.toml \
  --out /var/tmp/loom-verify-20261130-cases/headless-sidepanels \
  --machine A --binary /var/tmp/loom-verify-20261130/debug/loom-niri \
  --binary-commit 3ace3fc7... --allow-dirty-binary      # PATH prepended with the source sidepanels build

python3 -m validation.harness.cli run \
  --case validation/cases/headless/headless-overview-grid.toml \
  --out /var/tmp/loom-verify-20261130-cases/headless-overview-grid \
  --machine A --binary /var/tmp/loom-verify-20261130/debug/loom-niri \
  --binary-commit 3ace3fc7... --allow-dirty-binary
```

| Case | Status | Assertions | JUnit | Duration |
|---|---|---|---|---|
| `HEADLESS-SIDEPANELS` | passed | 4/4 | `tests=1 failures=0 errors=0` | 1.37 s |
| `HEADLESS-OVERVIEW-GRID` | passed | 4/4 | `tests=1 failures=0 errors=0` | 1.62 s |

Observations recorded by the probes:

- Sidepanels: layer namespace `loom-sidepanels`, layer `Top`, output
  `HEADLESS-1`; config init/check exited 0 and the compact default profile
  is present; screenshot sha256 captured.
- Overview grid: overview open/close via IPC, then grid overview opened and
  the rendered screen hash changed (`base_sha256` `fc5035cb…` →
  `grid_sha256` `96c7fafc…`) before closing.

Per-case artifacts (result JSON, JUnit, probe stdout/stderr, screenshots):

```
/var/tmp/loom-verify-20261130-cases/headless-sidepanels/{results,junit.xml,artifacts}
/var/tmp/loom-verify-20261130-cases/headless-overview-grid/{results,junit.xml,artifacts}
```

## Claims matrix

| Claim | Status | Evidence |
|---|---|---|
| Both changed surfaces compile at HEAD | **COMPILED** | `cargo build -p niri`, sidepanels build, exit 0 |
| `render_with_scale`/`render_strip_scaled` produce physical-pixel buffers at 2x while logical layout is unchanged | **UNIT TESTED** | 2x assertions in `renders_background_header_and_rows` |
| Arrow keys map to the same grid focus actions as h/j/k/l; ignore-grid-overview windows keep arrows | **UNIT TESTED** | `grid_and_overview_hjkl_are_hardcoded_focus_binds` |
| Unbound keys are intercepted only for grid open + layout focus + window inside the grid, never for overview/lock focus | **UNIT TESTED** | `grid_takes_unbound_keys_from_windows_inside_it` |
| HEAD-built sidepanels still initializes/configures and attaches a Top layer surface; screenshot matches | **E2E-HEADLESS VERIFIED** | `HEADLESS-SIDEPANELS` passed, source-built client sha recorded |
| Grid overview still opens, renders differently from base, and closes | **E2E-HEADLESS VERIFIED** | `HEADLESS-OVERVIEW-GRID` passed with distinct screen hashes |
| HiDPI appearance on a real scaled output (sharpness at 1.5x/2x, no reflow) | **NOT VERIFIED** | headless output is scale 1; see limitation |
| `set_buffer_scale` and `scale_factor_changed` handling when a real output changes scale | **NOT VERIFIED** | not exercised by the headless case |
| Arrow navigation and unbound-key swallowing through real keyboard input end to end | **NOT VERIFIED** | headless cases do not synthesize key events |
| Live-session behavior on the running compositor | **NOT VERIFIED** | installed binaries are older; no live session was used by design |

## Limitations (explicit)

- The headless output is built by `virtual_output::build_headless_virtual_output`
  without any explicit scale (Smithay default 1), and the case config sets no
  output scale. The sidepanels E2E therefore proves the HEAD client still
  behaves correctly on the scale-1 path; the 2x render math is proven only by
  the unit test, and the compositor-side buffer-scale plumbing is not
  exercised above 1.
- The grid E2E drives IPC actions only. Key routing changes in
  `src/input/mod.rs` are covered by the six unit tests; no headless keyboard
  input was injected in this pass.
- The installed AUR packages (`r4025.gd94952a-1`) predate these commits. The
  headless cases used the compositor and sidepanels binaries built from HEAD
  under `/var/tmp`; the installed `/usr/bin/loom-sidepanels` was deliberately
  not used.
