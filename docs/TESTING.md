# Testing

Compilation is not validation. This document separates what runs in CI from what
requires real hardware, and records actual results. A feature is only "tested"
when the row says so.

## 0. Validation campaign (Phase 0)

The reproducible campaign lives in [`validation/`](../validation/README.md):
feature manifest, acceptance criteria, upstream revision map, binary-identity
guards, isolated fixtures, JSON/JUnit reports and the case runner. Start with:

```sh
python3 -m validation.harness.cli manifest
python3 -m validation.harness.selftest
```

The result counts in section 1 are the historical 2026-11-25 record and are kept
for context. Phase 1 re-ran the full gate at commit `ad753b89` (2026-11-27):
`scripts/test-all.sh` passed 54/54, the extras passed 10/10, and the approved
JSON/JUnit baseline is stored in
[`validation/baselines/A/ad753b89…/`](../validation/baselines/A/ad753b8908f613c2ee6e6194f47a09fb8c8fd0d0/README.md).
The Phase 1 report is
[`validation/reports/phase1-2026-11-27.md`](../validation/reports/phase1-2026-11-27.md).

Phase 2 (upstream test ports) at commit `ff517672`: workspace 963 passed / 5
ignored, minimal 476 / 4 ignored, `scripts/test-all.sh` 54/54, and the Phase 2
candidate baseline 64/64 with the same check ids as `ad753b89`. The four
ignored shader-scene tests and two GLES-only Vulkan element tests are explicit
coverage gaps. See
[`validation/reports/phase2-2026-11-27.md`](../validation/reports/phase2-2026-11-27.md).
The Phase 2 candidate has not replaced the approved baseline.

## 1. Recorded results (2026-11-25 baseline)

Newer runs are recorded under `validation/reports/` (Phase 2 at `ff517672`,
regression at `dd2b57f8`); the numbers below are the 2026-11-25 baseline.

`scripts/test-all.sh` is the single non-hardware gate. It runs the compositor
suite, the feature matrix, every companion workspace, packaging, completions,
the Noctalia plugins and the external better-nsticky checkout, and writes a TSV
summary under `/tmp/loom-test-run-<timestamp>/summary.tsv`.

| Check | Command | Result |
| --- | --- | --- |
| Compositor workspace | `cargo test --workspace` | **Pass**; latest recorded 980 tests (2026-11-29), baseline run 890 |
| Minimal build | `cargo test -p niri --no-default-features` | **Pass**; latest recorded 488 tests (2026-11-29), baseline run 420 |
| IPC clap feature | `cargo test -p niri-ipc --features clap` | **Pass** |
| Visual-test build | `cargo build -p niri-visual-tests` | **Pass** |
| Feature matrix | `cargo check -p niri --no-default-features --features <each>` for agent, effects, navigation, cursor, kde, dbus, systemd, xdp-gnome-screencast, vulkan; plus the full explicit set | **Pass** |
| Clippy | `cargo clippy --workspace --all-targets` + all companion workspaces | **Pass** (root keeps pre-existing style warnings; companions clean) |
| Format | `cargo fmt --check` in niri and every workspace | **Pass** |
| Companion workspaces | `cargo test --workspace` in each of the ten apps plus the sidepanel stack | **Pass**; counts at the baseline run were companion 225, portal 42, monitor 80, session 54, shot 122, wallpaper 43, settings 98, audio 54, sidepanels 62 (they have since changed; re-run for current numbers) |
| Packaging | `packaging/scripts/verify.sh` | **Pass** |
| Completions | `generate-completions.py --check` | **Pass**, 45 files in sync |
| Noctalia plugins | `loom-noctalia-plugins/verify.sh` + live shell | **Pass**, 8 loaded, refresh/click exercised |
| better-nsticky (external) | `cargo test --all-targets` in the local checkout | **Pass**, 473 tests |
| Automated hardware pass | `HDR_OUTPUT=DP-1 scripts/pending-checks/hardware-validation.sh` on DP-1 | **Pass**: Vulkan, capabilities, VRR, 10-bit, explicit sync, 2 DRM devices, runtime HDR auto/off/auto, screenshot, HDR clip `hdr=true`→`hdr=false` |
| Subjective hardware | tearing game, commit-timing client, second-GPU output, rotated transitions, HDR mixed contrast, popups/animations, real portal client | **Manual**, see `docs/validation/hardware.md` |

Note: `cargo check --workspace --all-features` in loom-smithay fails inside
the `profiling` crate because puffin and tracy backends are mutually exclusive;
that is feature unification, not project code.

Do not mark hardware features as tested based on a build. The automated hardware
pass above is real DP-1 evidence; the subjective checklist still needs eyes.

## 2. Non-hardware checks (no GPU required)

```sh
LIBCLANG_PATH=/usr/lib cargo check --workspace
LIBCLANG_PATH=/usr/lib cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --check
./scripts/test-all.sh
```

Additional gates (run locally; not all are wired into GitHub Actions):

- `cargo test -p niri-config` — includes the default-config parse test that
  catches duplicate binds.
- `cargo test -p niri-ipc` — IPC serialization stability.
- `contrib/check-upstream-drift.sh upstream/main` — config/IPC drift report.
- Headless visual tests (`niri-visual-tests`): the main geometry/behaviour gate
  for overview, grid, minimize placeholders, carousel and shader element bounds.
- Build matrix: default features, `--no-default-features` (with the minimal
  feature set), `--no-default-features --features vulkan`, and
  `--features vulkan` (default + Vulkan).
- Vulkan readiness: `niri --check-vulkan` prints the resolved plan as JSON
  (preference, active path, render-tree capability, per-device support and the
  fallback reason). It does not need a running compositor, so it can run in CI
  and on user machines when diagnosing drivers.
- Vulkan TTY output: start niri on a spare TTY with `NIRI_RENDERER=vulkan`.
  Expect core window/layer rendering to work and a startup log naming any
  GLSL-only visual that is disabled. **Passed on 2026-11-24**: "using the Vulkan
  renderer", border/shadow pixel shaders compiled, 4K DP-1 output created. This
  stays a manual check because it owns a DRM device and cannot run in the
  normal test suite.

Debug and release must both build; debug for tests, release for the performance
smoke.

## 2b. Formal verification (Kani)

A few pure layout helpers are formally verified with
[Kani](https://model-checking.github.io/kani/) in addition to the unit tests.
Kani and CBMC are dev tools, not crate dependencies: install them with
`cargo install --locked kani-verifier` and then `kani setup`.

The main `niri` crate cannot be compiled by Kani's bundled toolchain (it hits an
internal compiler error on an intrinsic in the dependency graph), so the
harnesses live next to the code behind `#[cfg(kani)]` and are driven by the
dev-only workspace member `verification/kani`, which includes the real source
files instead of a copy.

| Harness | File | Property | Time |
| --- | --- | --- | --- |
| `order_modes_permute_the_input` | `src/layout/sticky_order.rs` | For `recent`, `newest-first` and `oldest-first`, the output is a permutation of the input (the custom mode is regex-driven and stubbed out; it is dead code for these modes) | ~4 s |
| `layout_strip_keeps_tiles_inside_and_in_order` | `src/layout/sticky_strip.rs` | Tiles stay inside the strip in input order, widths fit the usable width, and the scroll is saturated to `0..=max_scroll` | ~20 s |
| `layout_strip_visible_is_the_clipped_tiles` | `src/layout/sticky_strip.rs` | `visible` is exactly the tiles intersected with the strip, and every visible rect lies inside it | ~2 min |
| `axis_map_swaps_main_and_cross_exactly` | `src/layout/axis.rs` | `point_in`/`size_in`/`rect_in` are involutions that swap main and cross exactly (identity on the horizontal axis) | ~0.4 s |
| `resize_edges_in_is_an_involution_preserving_bits` | `src/layout/axis.rs` | `resize_edges_in` is an involution preserving the number of set flags, identity on the horizontal axis, LEFT<->TOP and RIGHT<->BOTTOM on the vertical axis | ~0.1 s |
| `ring_positions_is_a_bijection_around_the_host` | `src/layout/carousel.rs` | For 1-4 outputs, `ring_positions` is a bijection onto `[-host_rank, n-1-host_rank]`, `ring[host] == 0`, order-preserving, host neighbours exactly +-1 | ~15 s |
| `next_wakeup_stays_between_now_and_deadline_on_a_refresh_cycle` | `src/utils/commit_timing.rs` | `target <= deadline` implies wakeup `<= deadline`; `now <= deadline` implies wakeup `>= now`; wakeup is the deadline or a refresh-cycle target | ~4 s |
| `empty_region_gives_empty_output` | `src/utils/region.rs` | An empty region clears the output | ~1.5 s |
| `fit_to_keeps_radii_bounded_and_pairs_within_the_size` | `niri-config/src/appearance.rs` | `fit_to` keeps each radius in `[0, original]` and each pair sum within its dimension; zero stays zero | ~9 s |
| `expanded_by_never_shrinks` | `niri-config/src/appearance.rs` | `expanded_by` never decreases a radius and keeps zero at zero | ~0.2 s |
| `scaled_by_one_is_the_identity_and_zero_flattens` | `niri-config/src/appearance.rs` | `scaled_by(1)` is the identity and `scaled_by(0)` is all zeros | ~0.05 s |
| `with_default_corners_fills_only_an_empty_enabled_set` | `niri-config/src/gestures.rs` | `with_default_corners` is idempotent, preserves `off` and explicit corners, and fills defaults only when enabled with no corner | ~0.1 s |
| `h_v_factors_prefer_the_axis_then_the_base_then_one` | `niri-config/src/input.rs` | Each axis uses its explicit factor, else the base, else 1 | ~0.1 s |
| `matches_accepts_exactly_the_connector_or_the_make_model_serial` | `niri-config/src/output.rs` | For a bounded ASCII target, `OutputName::matches` is exactly case-insensitive equality with the connector or with "make model serial", and only the connector when those are absent | ~37 s |
| `timestamp_duration_round_trip` | `niri-ipc/src/lib.rs` | `Duration -> Timestamp -> Duration` is the identity for `nanos < 1e9` | ~0.03 s |
| `max_bpc_try_from_accepts_exactly_the_supported_values` | `niri-ipc/src/lib.rs` | `MaxBpc::try_from` succeeds exactly for 6/8/10/12/14/16 and maps back to the value | ~0.02 s |
| `clamp_preferring_top_left_keeps_the_rect_inside_and_is_idempotent` | `src/utils/pure.rs` | A fitting rect is clamped inside the area (top-left wins) and clamping is idempotent | ~2.6 s |
| `center_preferring_top_left_is_centered_or_top_left` | `src/utils/pure.rs` | The result is centered when the size fits and top-left aligned otherwise | ~1.4 s |
| `ensure_min_max_size_clamps_and_is_idempotent` | `src/utils/pure.rs` | The value is clamped (min wins on conflict) and the result is a fixed point; the maybe-zero variant keeps zero unless `min == max > 0` | ~0.1 s |
| `overview_zoom_is_bounded_monotone_and_exact_at_the_ends` | `src/layout/pure.rs` | Zoom is in `[0.0001, 1]`, non-increasing in progress, exactly 1 at 0 and for `None`, and the clamped target at 1 | ~1.1 s |
| `new_view_offset_contains_the_column_and_stays_within_one_view` | `src/layout/pure.rs` | For `view_width >= column_width` and non-negative gaps, the offset is at most one view wide and the view contains the column | ~3.3 s |
| `working_area_is_inside_the_parent_and_reserves_the_struts` | `src/layout/pure.rs` | The working area has a non-negative size, starts at or after the strut edges, stays inside the parent when the struts fit, and is the parent when there are no struts at scale 1 | ~3.9 s |
| `toplevel_bounds_reserves_the_border_and_stays_positive` | `src/layout/pure.rs` | The bounds are at least 1x1 and equal the floored working area minus twice the border width (zero when the border is off) | ~0.7 s |
| `bisect_halves_the_bracket_around_a_monotone_threshold` | `src/layout/pure.rs` | The bracket keeps a fitting low end and a non-fitting high end around the threshold and halves exactly per step | ~0.6 s |
| `stretch_rect_interpolates_between_the_ends` | `src/layout/pure.rs` | Progress 0 is `from`, 1 is `to`, and every edge stays between the ends' edges with a non-negative size | ~32 s |
| `lerp_radius_reaches_both_ends_and_stays_between` | `src/layout/pure.rs` | Progress 0 is `from`, 1 is `to`, and each component stays between the ends | ~1.3 s |
| `tab_indicator_config_is_horizontalized_idempotently` | `src/layout/pure.rs` | Left/Top become Top, Right/Bottom become Bottom, other fields are untouched, and it is idempotent | ~0.1 s |
| `best_candidate_is_the_nearest_within_the_threshold` | `loom-settings/src/arrange.rs` | A returned candidate is within the threshold and no closer candidate exists; `None` means nothing is within it | ~0.5 s |
| `intersects_is_symmetric_and_means_positive_overlap` | `loom-settings/src/arrange.rs` | Intersection is symmetric and equivalent to overlapping on both axes | ~0.16 s |
| `lcs_1_1_covers_both_sides_in_order` | `loom-settings/src/diff.rs` | For one line per side, the LCS ops cover every index of both sides exactly once, in order | ~1.4 s |
| `enabled_state_prefers_the_configured_side` | `loom-settings/src/pure.rs` | `enabled_state` matches the switch model: `"false"` counts as absent, `off` wins iff `off_wins`, and both keys present is a tie the switch breaks | ~0.1 s |
| `bool_from_raw_accepts_exactly_the_documented_words` | `loom-settings/src/pure.rs` | Over every UTF-8 string of at most 4 bytes, the accepted boolean spellings are exactly true/yes/on/1 and false/no/off/0 | ~6 s |
| `viewport_round_trips_at_half_scale` | `loom-settings/src/arrange.rs` | At scale 0.5, `to_logical(rectangle(display))` is the display's logical position for 16-bit symbolic coordinates | ~1 s |
| `viewport_round_trips_at_unit_scale_with_an_offset` | `loom-settings/src/arrange.rs` | Same round-trip at scale 1 with a 7.5 offset | ~3.4 s |
| `viewport_round_trips_at_double_scale` | `loom-settings/src/arrange.rs` | Same round-trip at scale 2 | ~1.1 s |

The strip harnesses are bounded: the working area is at most 8x8 with an origin
in -2..=2, percent heights are limited to 0/25/50/100, aspects to 0..=2, there
are two tiles, and the scroll is in -8..=8. Every input is an integer, so all
f64 intermediates are exact and the proofs are about the geometry, not about
rounding.

The Viewport round-trips fix the scale and offset to exact binary fractions (0.5, 1 and 2,
with and without a 7.5 offset), so every f64 step is exact, and the only symbolic inputs are
the 16-bit logical coordinates.

Run from `verification/kani`:

```sh
cargo kani -Z stubbing --harness order_modes_permute_the_input
cargo kani --no-assertion-reach-checks --harness layout_strip_keeps_tiles_inside_and_in_order
cargo kani --no-assertion-reach-checks --harness layout_strip_visible_is_the_clipped_tiles
```

The niri-source harnesses added with the backlog closure, also from `verification/kani`:

```sh
cargo kani --harness axis_map_swaps_main_and_cross_exactly
cargo kani --harness resize_edges_in_is_an_involution_preserving_bits
cargo kani --harness ring_positions_is_a_bijection_around_the_host
cargo kani --harness next_wakeup_stays_between_now_and_deadline_on_a_refresh_cycle
cargo kani --harness empty_region_gives_empty_output
cargo kani --harness clamp_preferring_top_left_keeps_the_rect_inside_and_is_idempotent
cargo kani --harness center_preferring_top_left_is_centered_or_top_left
cargo kani --harness ensure_min_max_size_clamps_and_is_idempotent
cargo kani --harness overview_zoom_is_bounded_monotone_and_exact_at_the_ends
cargo kani --harness new_view_offset_contains_the_column_and_stays_within_one_view
```

The `loom-settings` harnesses run from `loom-settings/verification/kani`:

```sh
cargo kani --harness best_candidate_is_the_nearest_within_the_threshold
cargo kani --harness intersects_is_symmetric_and_means_positive_overlap
cargo kani --no-assertion-reach-checks --harness lcs_1_1_covers_both_sides_in_order
cargo kani --no-assertion-reach-checks --harness enabled_state_prefers_the_configured_side
cargo kani --no-assertion-reach-checks --harness bool_from_raw_accepts_exactly_the_documented_words
cargo kani --no-assertion-reach-checks --harness viewport_round_trips_at_half_scale
cargo kani --no-assertion-reach-checks --harness viewport_round_trips_at_unit_scale_with_an_offset
cargo kani --no-assertion-reach-checks --harness viewport_round_trips_at_double_scale
```

Loops whose bounds are symbolic need an explicit `#[kani::unwind]`, otherwise
CBMC unwinds them to the full integer range and the proof never terminates.


The config and ipc harnesses run from the repository root:

```sh
cargo kani -p niri-config --harness fit_to_keeps_radii_bounded_and_pairs_within_the_size
cargo kani -p niri-config --harness expanded_by_never_shrinks
cargo kani -p niri-config --harness scaled_by_one_is_the_identity_and_zero_flattens
cargo kani -p niri-config --harness with_default_corners_fills_only_an_empty_enabled_set
cargo kani -p niri-config --harness h_v_factors_prefer_the_axis_then_the_base_then_one
cargo kani -p niri-config --harness matches_accepts_exactly_the_connector_or_the_make_model_serial
cargo kani -p niri-ipc --harness timestamp_duration_round_trip
cargo kani -p niri-ipc --harness max_bpc_try_from_accepts_exactly_the_supported_values
```

`-Z stubbing` is needed because Kani cannot compile the `regex` crate; the stub
replaces the custom order, which these harnesses never use.
`--no-assertion-reach-checks` keeps the strip proofs under two minutes. The
strip harnesses request the `kissat` solver with `#[kani::solver(kissat)]`.

`cargo test -p niri --lib sticky` remains the normal test gate; Kani is not run
in CI.

Surveyed and rejected: the `loom-settings` patcher. A proof of "a no-op edit is
byte-identical" would need a symbolic `&str` fed through the UTF-8 scanning state
machine, string parsing, and a long allocation-heavy pipeline, which is far
outside what Kani can do in bounded time.

Also surveyed and rejected, with the exact command and outcome:

- `panel_placement` beyond `d = 0`, `kelvin_to_rgb`, `guess_monitor_scale`: they call
  `powf`/`ln`/`sqrt`, which Kani does not model.
- `region_to_non_overlapping_rects` with symbolic rects:
  `cargo kani --harness region_to_non_overlapping_rects_is_a_disjoint_cover_inside_the_bounds`
  from `verification/kani` did not finish within 20 minutes (tried with symbolic and with
  fixed 1-3 rect counts); the band sweep's symbolic `BTreeSet`/`Vec` operations do not
  converge in bounded time.
- `OutputName::matches` with symbolic `String` contents:
  `cargo kani -p niri-config --harness output_name_matches_its_formatted_name_and_ignores_ascii_case`
  ran for over 10 minutes without a verdict and was killed. The harness above replaces the
  target with a bounded ASCII byte array and concrete name fields, which converges.
  `OutputName::compare` was not attempted: its symbolic `Option<String>` fields are too
  expensive.
- `OutputAction::validate`: retried with the modeline ordering assumed (eight symbolic `u16`s,
  `modeline_ordering_implies_validate_ok`) and with per-branch concrete CustomMode refresh
  values (`custom_mode_validate_accepts_exactly_a_positive_refresh`, `#[kani::unwind(20)]`).
  No verdict in 400 s and 300 s (200 s when bounded), killed. Kani unwinds the formatting
  loops of the error paths without a bound, so even merged concrete values do not converge.
- `state_home_from`:
  `cargo kani -p loom-state --harness state_home_prefers_a_non_empty_xdg_then_home` with
  `#[kani::unwind(4)]` and a three-value `OsString` pool (absent / empty / `"/state"`) ran
  out of memory after 80 s; an earlier run timed out at 400 seconds. `OsString`/`PathBuf`
  under Kani's memory model is too expensive even with a small concrete value pool.
- `lcs_ops`/`coarse_ops` beyond 1x1: retried with one harness per concrete length pair,
  `#[kani::solver(kissat)]`, `--no-assertion-reach-checks` and the tightest unwind per pair
  (4-7), with `u8` elements (two values, since only equality matters) instead of symbolic
  `&str`. `lcs_1_1_covers_both_sides_in_order` verifies in ~1.4 s; 1x2, 2x1, 2x2 and 3x3 each
  ran out of memory after 95-160 s (kissat, cadical and minisat alike). Extracting the
  backtracking (`backtrack_covers_both_sides_in_order`, symbolic `[u32; 4]` table) and
  `coarse_ops` at 1x1 (`coarse_3_3_covers_both_sides_in_order`) also ran out of memory after
  ~100-160 s, as did the symbolic `&str` model at 1x2. CBMC's symex finishes in seconds; the
  solver then exhausts memory on the bit-blasted formula.
- `Viewport::fit` with symbolic areas was not attempted: it divides by symbolic f64 values,
  which Kani does not model well. The exact-scale round-trips of `rectangle`/`to_logical`
  above are the bounded substitute.

## 3. Feature test plan

### Rendering and colour

| Test | Method | Hardware |
| --- | --- | --- |
| HDR output engages | `niri msg outputs` + `drm_info`/kernel logs show BT.2020 and HDR metadata; monitor reports HDR | HDR-capable GPU + monitor |
| SDR/HDR mixing | SDR window on HDR desktop is not washed out; compare reference-luminance settings | same |
| HDR capture | Screenshot and PipeWire cast are tone-mapped, not blown out | same |
| Tone mapping | mpv `--vo=gpu-next` HDR clip; check peak luminance behaviour | same |
| 10-bit scanout | `drm_info` plane format; no per-frame failures | panel supporting 10-bit |
| Direct scanout | Fullscreen video stays on a plane; `niri msg` debug/logs | any |
| Vulkan vs GLES | Same scene, compare colours/captures; force each path | Vulkan-capable GPU |
| Vulkan fallback | Request Vulkan with unsupported GPU; expect GLES + warning | VM or `VK_ICD` trick |
| Format import | Wine/Proton game, NV12 video, DMA-BUF clients | Nvidia + AMD |
| Shaders × HDR | Global/window shader on an HDR output; verify working space and capture gate | HDR GPU |

### Presentation and DRM

| Test | Method | Hardware |
| --- | --- | --- |
| Tearing | `allow-tearing` game/fullscreen video; observe immediate presentation | AMD/Intel/Nvidia |
| FIFO | Client that queues frames is throttled, no runaway buffers | any |
| Explicit sync | `linux-drm-syncobj` client; no flicker/crash | any |
| Async flips | Enable debug option; check logs for async vs fallback per driver | AMD (primary), Nvidia |
| Pointer warp | Pointer-lock game warps without hide/show | any |
| VRR | On-demand/fullscreen rule; verify refresh changes | VRR display |
| Multi-monitor mixed refresh | 60 Hz + 144 Hz, check frame clocks and latency | two outputs |
| Resolution change / hotplug | Plug/unplug, change mode, verify no stale buffers | any |
| DPMS cycle + memory | 100 × power off/on; sample VRAM/GTT before/after | AMD (`mem_info_vram_used`, `mem_info_gtt_used`) |
| Suspend/resume | `systemctl suspend`, resume, verify outputs and clients | laptop |

### Layout and UX

| Test | Method |
| --- | --- |
| Hidden workspaces | Declare/toggle; verify strip, overview, IPC and move/focus edge cases |
| Virtual outputs | Create/remove at runtime; headless and TTY; capture target |
| Isolated outputs | Overview/switcher/notifications stay off; windows render |
| Sticky windows | Follow workspace/output; toggling; carousel panels |
| Float above fullscreen | Floating rule stays visible over fullscreen |
| Per-keyboard | Two keyboards with different layouts; Num Lock, locale1, IPC events |
| Vertical axis | Portrait output, gestures, directional focus/move, config reload |
| Grid overview | Open/close, focus/move, tab cells, minimized cells, per monitor |
| Minimize | Actions, open-minimized rule, restore, IPC, animation |
| Magnifier | Movement binds, pick-colour overlay |
| Carousel | Multi-monitor rotate, lens interaction, hotplug |
| Shaders | Global/region/window/output, multipass, feedback, hot reload, fps cap, capture gate |
| Liquid glass | Toggle, performance, transparency, HDR interaction |
| SVG cursors / shake | Theme load, shake thresholds, hold/grow |
| KDE blur / screenshot | Konsole blur, Spectacle capture, colour picker, output order |

### Input

Press/release binds, bare modifiers, raw/ASCII keysym fallbacks, multi-action
binds, `toggle-dwt`, pointer warp, confine-to-fullscreen, agent seat isolation.

### Portals and capture

- `xdg-desktop-portal` ScreenCast with the native backend: output, window and
  region selection, permission persistence, cursor inclusion.
- SHM fallback in a VM without GBM.
- `ext-image-copy-capture` clients directly.
- HDR→SDR cast/screenshot.
- KDE screenshot D-Bus and Spectacle.
- `block-out-from` and `block-out-blur` privacy: blocked content never appears in
  any capture path, including shaders-in-capture.

### Stability and performance

- Idle CPU when effects are off; no redraw loop with static shaders.
- Frame time on 4K/144 Hz with blur/shader enabled and disabled.
- Scanout preserved when effects are inactive.
- No allocation growth over a 10-minute animated shader run.
- VRAM/GTT after DPMS cycles and after closing fullscreen games.
  - Automated: `cargo test -p niri --lib renderer_cleanup` imports two EGL
    textures, drops one (and later the other) with no output rendering, and
    asserts the 1 s fallback timer reclaims it while live textures survive.
    Run once with no outputs and once with `deactivate_monitors`.
  - Manual: driver counters (DRM fdinfo / `amdgpu_top` / `nvtop`) across real
    DPMS cycles and a fullscreen game exit.
- Input latency (high-speed camera or `libinput debug-events` + frame timing)
  before/after effects.

## 4. Hardware matrix

Record the actual machine for each result; do not generalize from one GPU.

| Class | Example | Required for |
| --- | --- | --- |
| AMD iGPU/dGPU (Mesa RADV/radeonsi) | CachyOS desktop | HDR, VRR, tearing, async flips, DPMS memory, Vulkan |
| Intel (Mesa ANV/i915/Xe) | laptop | HDR, VRR, multi-GPU, Vulkan |
| Nvidia proprietary | hybrid laptop/desktop | fences, explicit sync, Vulkan, tearing fallbacks |
| VM (llvmpipe/virgl) | QEMU | software EGL, SHM casts, Vulkan fallback |
| Multi-GPU hybrid | dGPU render + iGPU scanout | render-node selection, format copy |
| HDR monitor | DisplayHDR panel | HDR metadata, tone mapping, captures |
| VRR monitor | FreeSync/GSync | VRR |

Tools: `drm_info`, `niri msg outputs --json`, `niri msg casts`, kernel logs,
`/sys/kernel/debug/dri/*`, `radeontop`/`nvtop`, `pw-top`, `wl-screenrec`,
`gamescope`, `mpv --vo=gpu-next`, `vkcube`, OBS.

## 5. Reporting rules

- State the commit, kernel, Mesa/Nvidia driver and monitor for every hardware
  result.
- Separate "builds", "unit tests pass", "headless visual test passes" and
  "verified on hardware".
- File known failures with logs and reproduction steps; do not hide them behind
  a green CI badge.
- Re-run the relevant rows after every upstream merge that touches rendering,
  DRM or input.
