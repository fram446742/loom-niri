# Project status

Last updated: 2026-12-23 (Backlog closure complete; AUR published; Smithay pin refreshed 2026-12-18; current pins are in [`COMPATIBILITY.md`](COMPATIBILITY.md)).

Validation campaign: the reproducible infrastructure, baselines, headless E2E,
live AMD evidence and blocked register live in [`validation/`](../validation/).
Start with `validation/README.md` and `validation/reports/unverified-2026-11-28.md`.

## Safe baseline (`upstream` branch)

The local `upstream` branch is niri upstream `02ee0585` plus documentation, the
upstream drift script, and a pin to the pristine loom-smithay fork
(`a38bb709`, identical to Smithay upstream). It has no behavioural changes. The
integration line is `main`, described below.

## Integration branch: `main`

This is now the main integration line. It keeps niri upstream history as its
base and merges niri-elite as the feature base, then reconciles with current
upstream.

### loom-smithay pin `c845a96c`

The fork starts from the merged `66b0670` + losnoco lineage (`2e8e9edb`) and
is consumed by `rev = c845a96c7d7a238d33652f1e3af43b1a2d00c866`.

- Hybrid NVIDIA/iGPU fix: once an NVIDIA GL renderer exists, GL fence sync is
  disabled for every renderer and shared-context uploads fall back to
  `glFinish`; target textures respect the same capability. Verified on the RTX
  3060 + Radeon 680M laptop with `debug.render-drm-device "/dev/dri/renderD128"`:
  no `GL_INVALID_VALUE ... sync object` errors.

- First parent: `MEKCCK/smithay` `66b0670` (`elite-color-management`):
  stabilised `wp-color-management-v1`, connector colour state, GLES colour
  transforms, DRM async page flips, `wp_tearing_control_v1`, per-client seat
  filtering.
- Second parent: the losnoco lineage (`dba9452b`): Vulkan renderer, DRM colour
  pipelines/colourop, SurfaceBarrier, tone-mapping helpers, Nvidia colour
  guards.
- Verified: `cargo check -p smithay` with niri's GLES feature set and with
  `--all-features` (Vulkan) both pass.
- Not hardware-tested beyond the hybrid NVIDIA/iGPU check above.

### loom-niri `main`

Brings in the full niri-elite feature set:

- grid overview, window minimisation, magnifier, pick-colour overlay;
- agent seat, automation socket and AT-SPI tooling;
- built-in XDG portal backend, native screen-cast picker, SHM fallback;
- SVG cursors, shake-to-enlarge, liquid glass, hot-corner actions;
- HDR / colour management, tearing and `wp_content_type_v1`;
- input bind extensions (press/release, bare modifiers, raw/ASCII keysyms);
- per-feature visual tests merged with upstream's tests.

Added on top of the elite base:

- per-keyboard configuration (core input): named `keyboard "device" { ... }`
  blocks, inheritance from the unnamed block, keymap/repeat/Num Lock/locale1/IPC
  updates on device switches, with headless tests. The first keyboard applies
  its config eagerly when it appears (hotplug included); later keyboards switch
  on first use, and unplugging the active keyboard reverts to the unnamed
  config.
- virtual outputs (core outputs): TTY/headless create/remove over IPC/CLI,
  declarative `create-virtual`, per-output mode/refresh handling.
- isolated outputs (core outputs): compositor chrome is kept off them, the
  overview is suppressed, and `power-off-monitors skip-isolated=true` keeps them
  lit while the rest sleep.

Reconciled with upstream `02ee0585`:

- focus flags on move actions, `pass_through` binds, DPMS frame-callback guards;
- ext-image-copy capture and the newer damage-tracker capture paths;
- stationary view position for tile IPC, station/gesture restriction;
- HDR screencopy uses `CaptureBuffer` and the native portal `node_sink` path.

Added on top of the elite base after the initial merge:

- KDE output order (`kde_output_order_v1`), KDE colour picker and
  `org.kde.kwin.Screenshot` (fullscreen/area/window/window-under-cursor/
  interactive) D-Bus interfaces, all gated by the `kde` feature.
- Global post-process shaders (`global-shader`): multi-pass chains, feedback
  (`niri_prev`/`niri_buffer`), `niri_screen`/`niri_source`, region/cursor mode,
  redraw intelligence and black-seeded first frame.
- Scoped shaders: `region-shader` blocks and per-window `window-rule { shader }`
  chains with content-addressed compile cache and watched-file hot reload.
- Named `window-shaders`/`output-shaders` presets, per-output shader rules,
  `toggle-window-shader`/`cycle-window-shader` and
  `toggle-output-shader`/`cycle-output-shader` actions.
- Focus-ring shaders: animated wax/rainbow ring, per-window watched-file
  decoration shaders, padding envelopes, hot reload.
- Overview runtime zoom presets and `overview-zoom-cycle/in/out` actions.
- Layer-rule background-effect `ignore-opacity` (alpha-mask surface sampling).
- Hidden workspaces (`hidden`, `toggle-workspace-visibility`, hidden-aware
  focus/IPC/unhide rules) and sticky windows (`open-sticky`,
  `toggle-window-sticky`, monitor-level sticky space), plus
  `float-above-fullscreen`.
- Real tile groups with tab titles/indicator, auto-grouping, expel-to-column and
  group-aware movement; groups flatten under upstream tabbed columns.
- Layer open/close fade animations with a Vulkan-aware closing snapshot, and the
  KDE `org.kde.KWin.ScreenShot2` fd interface.
- HDR scanout colour transforms, post-blend PQ encode and the HDR cursor-plane
  transform in the TTY path (KMS validation still needs the hardware run).
- Overview preset-based zoom cycling with `overview-zoom-cycle/in/out` and
  automatic overview open/close, the `overview-zoom` animation, and a zoom
  target that persists across close (clamped at the carousel assembled zoom).
- Decoration light spill from focus-ring/border shaders.
- `kde` Cargo feature (default on) gating all KDE interop.
- Headless/virtual outputs compile configured global and scoped shaders at
  startup.
- Consolidated multi-monitor carousel, phases 1-2: `overview.consolidated-carousel`
  config, focused-output overview scoping, centered-output state and rotation,
  participant selection, card geometry with host clamping, scale-normalized
  rotating sibling rendering with edge fades, arrow/shift-scroll rotation, and
  the reveal/lens zoom bands, damage-gated per-output panel sources, and the
  cover-flow perspective panel stack, concave panels, pull-back choreography
  cancelled by user input, rotation from any overview zoom, and click-to-rotate
  side panels, and the Enter/click lens focus-jump to the real output.

Verified on this branch:

| Check | Result |
| --- | --- |
| `scripts/test-all.sh --quick` | **32/32 PASS** (2026-11-26, after the Loom rename: compositor, 10 tool workspaces, sidepanel stack, packaging, completions, plugins, nsticky) |
| `scripts/test-all.sh` | **54/54 PASS** (2026-11-26, Loom rename: compositor, feature matrix, visual tests, 10 tool workspaces, sidepanel stack, packaging, completions, plugins, nsticky) |
| `cargo test --workspace` | last recorded **980 passed** (2026-11-29, `dd2b57f8`); earlier 942 passed / 1 ignored (2026-11-27, `HEAD 1ed3751a`) |
| `cargo test -p niri --no-default-features` | last recorded **488 passed** (2026-11-29); earlier 461 passed (2026-11-27) |
| Feature matrix | pass for agent, effects, navigation, cursor, kde, dbus, systemd, xdp-gnome-screencast, vulkan, and the full explicit set |
| `cargo test -p niri-ipc --features clap` | pass |
| `cargo build -p niri-visual-tests` | pass |
| `niri --check-vulkan` | pass, probes two RADV devices; `NIRI_RENDERER=vulkan` resolves to `path: Vulkan` |
| Automated hardware pass (DP-1) | pass: Vulkan, capabilities, VRR, 10-bit, explicit sync, 2 DRM devices, runtime HDR auto/off/auto, screenshot IPC, HDR clip `hdr=true`→`hdr=false` |
| Renderer cache cleanup (DPMS) | pass: `cargo test -p niri --lib renderer_cleanup` (EGL, no outputs and monitors off; dead imports reclaimed, live ones kept) |
| `cargo clippy --workspace --all-targets` | pass (no errors; pre-existing style warnings in elite code) |
| `cargo fmt --check` (niri + 9 workspaces) | pass |
| `cargo build --release` | not re-run in this pass; packaging verifies all profiles with debug `cargo check` |

**Manual/remaining:** subjective full-client checks (tearing in a game, a
commit-timing client, an output on the second GPU, rotated transitions, HDR
mixed contrast, popups/animations, a real portal client), hardware profiling
across DPMS cycles, and the KMS validation of the HDR scan-out, post-blend and
cursor-plane path in `docs/UNIMPLEMENTED.md`. The compositor-side handling of
output removal and suspended toggles is covered by `remove_output` and
`suspended` tests; the physical hotplug and suspend/resume checks still need
the machine. Physical HDR colorimetry (panel ΔE) needs a colorimeter and stays
unverified; only pipeline/capture evidence exists. See
`docs/validation/hardware.md` and `docs/TESTING.md`.

## Polish round 2 (2026-12-21)

The second polish round closed the larger deferred findings of the settings,
sticky-strip, completion, companion and upstream-sync plans. Per-item
accounting is in the round's SDD reports and in
[`resume-2026-12-12/FEATURE-CHECKLIST.md`](../resume-2026-12-12/FEATURE-CHECKLIST.md),
which maps every Review Focus item of the delivered plans to a test.

| Area | What changed |
| --- | --- |
| Settings | Bool/number rows show niri's effective default when the key is absent; `max-bpc` accepts only 6/8/10/12/14/16; sidepanels theme/panel JSON is validated by the owning app before the write; repeated keys are ordered lists edited per occurrence instead of collapsing duplicates; a preset name declared by two files is warned once and its rows disabled; the sidepanels/plugins pages no longer form `Rc` cycles. |
| Sticky strip | Compiled order regexes are cached per config instead of per frame; the overview and grid strips keep separate runtime order; drag reorder resolves the target by window id; sticky grid cells get the focus ring, tab indicator and minimized highlight and animate out with the grid close. |
| Completions and help | A stdlib `unittest` suite covers the generator; specs model optional values (`--opt[=value]`) and inline `--opt=value` completion; `--help` works after core `loom-settingsctl`, `loomctl` and `loom-sidepanels` subcommands, and `--apply` is no longer offered where it is rejected. |
| Companion | Plugins unload on SIGINT/SIGTERM shutdown, not only `--once`; the plugin-manager lock is not held across service connect/describe/join; cross-lot parking records are pruned when a window is restored. |
| Upstream sync | `main` keeps `upstream/main` as its only external ancestor and reference forks are ported, never merged; `git rerere` is documented; the daily drift workflow opens or updates one issue with the per-remote counts. |

Final verification on 2026-12-21 on the integrated tree: `scripts/test-all.sh`
**55/55 PASS** (compositor, feature matrix, visual-test build, ten tool
workspaces, sidepanel stack, packaging, completions and its generator tests,
Noctalia plugins, better-nsticky) and `mkdocs build --strict` passes. The
compositor workspace run was 1171 passed, the minimal build 601, settings 261,
companion 355 and the completion generator 36 tests.

## Polish round 3 (2026-12-22)

The third polish round closed the remaining redesign-scale findings of the
settings, sticky-strip and monitor plans: draft/save semantics, the target-key
model, per-device keyboards, inline GLSL, numeric allowed values, transactional
writes, shared state paths, the real mirror dry run, page rebuilds, the
empty-match decision and shared panel defaults. Per-item accounting is in the
round's SDD reports (`.superpowers/sdd/2026-12-21-polish-round-3/`).

| Area | What changed |
| --- | --- |
| Settings | `max-bpc` is a combo of niri's allowed 6/8/10/12/14/16 and border/focus-ring `width` accepts 0..65535 as a float or int; a `{`/`}` inside a quoted inline GLSL source is content, not a block; one draft model asks before Reload/Refresh/row actions discard, keeps the draft and baseline after a failed save, records a partial save, clears before interval/shuffle edits and keeps interval/shuffle on the legacy playlist for a shared reorder; one target-key parser validates read and write, keeps malformed stored keys visible read-only, gives same-named workspaces one row per output and refreshes runtime targets in place; each named `keyboard "<device>"` block has its own row set while the unnamed block stays global; the sidepanels page rebuilds after Init and Advanced saves; Auto HDR writes its state and KDL include as a staged pair. |
| Shared state | `loom-state` owns the panel defaults (`PANEL_DEFAULTS`) and the one state-path resolver: `$XDG_STATE_HOME` only when set and non-empty, else `$HOME/.local/state`. Settings, sidepanels and loomctl use it, so the GUI and the daemon agree. |
| Monitor | `mirror set/clear --dry-run` computes the planned steps (keep, replace, start, stop) and classifies dead/recycled children like the real sync, without touching the compositor or the state file. |
| Sticky strip | The empty `match {}` decision is recorded as documented behaviour: every property is a wildcard, so an empty match matches every window; `custom-order` is positional and first-match-wins, so an empty entry placed first takes every window. No behaviour change. |

Final verification on 2026-12-22 in the `polish3/settings` worktree:
`cargo test -p niri` **994 passed**, `-p niri-config` **159**, `-p niri-ipc`
**14**, settings under Xvfb **279**, wallpaper **120**, monitor **112**, the
companion workspace **355**, and the completion generator **36** plus a clean
`--check`. `cargo test -p niri-ipc --all-features` still does not compile
(E0277, `HdrModeArg`/`HdrToSet` are not `JsonSchema`); that is a pre-existing
feature-gated failure, not from this round.

## Backlog closure (2026-12-23)

Every workstream of [`superpowers/plans/2026-12-22-backlog-closure.md`](superpowers/plans/2026-12-22-backlog-closure.md) is closed and merged into `main`.

| Workstream | Outcome |
| --- | --- |
| P0 Brightness OSD | `loomctl brightness` shows an HDR-aware OSD (nits and peak percent) with throttling and an SDR/DDC path. |
| P1 Reference features | Real hide/unhide workspace actions with the `focus` flag, keyboard focus refresh after batched IPC actions, and animated focus-ring/shadow fades. |
| P2 Dropped-item re-verification | 17 items audited: 10 present/equivalent, 5 still missing and kept as Loom design (no caller or a deliberate default/API shape), 2 not applicable. Zero ports; the table is in the external `DROPPED-FEATURES.md`. |
| P3 Deferred triage | 23 must-fix rows closed (16 settings, 1 companion/nsticky, 6 wallpaper/sidepanels, 0 compositor), plus further rows fixed or dismissed with a written reason. |
| P4 Kani expansion | 33 bounded harnesses in the tree across layout, config, IPC and settings helpers, each with a non-vacuity check; proofs rejected for Kani/CBMC limits are recorded with command and time in [`TESTING.md`](TESTING.md). |
| P5 Follow-ups | Shared state-path resolver, `niri-ipc --all-features`, start-time ownership in `loom-monitor`, and the combined overview-continuity scenario. |
| P6 Cleanup and release | `formal/kani` deleted, dead `kde` remote removed, config validated, docs refreshed, AUR `loom-niri-git` published at `r4858.gea0b299`. |

Final verification on the merged tree: the first full `scripts/test-all.sh` run had 52 PASS and 3 FAIL (a root clippy build of the Kani member without its included test dependencies, and rustfmt drift in `loom-settings` and `loom-companion`); after fixing them in `e9361a4ec`/`ea0b299f6`, the full matrix re-ran with **55 PASS, 0 FAIL, 0 SKIP**. Exact counts: workspace root 1188, minimal build 616, `niri-ipc --features clap` 15, settings 291, wallpaper 122, monitor 117, companion 364, sidepanels 82, and the completion generator 36/36 with 45 files up to date. `loom-niri validate -c resources/loom-config/config.kdl` exits 0.

## What is published

- `fram446742/loom-smithay` (pinned at `c845a96c` by this tree).
- `fram446742/loom-smithay` branch `integration/hdr-color` (`344be37b`, the
  previous losnoco-base experiment; kept for comparison).
- `fram446742/loom-niri` branch `main` is the integration line. The old
  upstream-safe baseline is kept locally as `upstream`.
- `loom-niri-git` on the AUR (`r4858.gea0b299`, `pkgrel` 1).

## Architecture decision (2026-11-23)

The module boundary is now documented and drives the next integrations:

- **Core**: presentation/HDR/colour, sync/tearing/FIFO, input (including
  per-keyboard), layout/window primitives, outputs, protocols, config/IPC.
- **Built-in modules**: `effects` (all shader scopes + liquid glass presets),
  `navigation` (grid/carousel/zoom/magnifier), `cursor` (SVG/shake), `agent`
  (on by default; `agent { off }` disables it), `kde`, `vulkan`.
- **Companions**: loom-companion (absorbs nsticky's staging/scratchpad
  workflow), loom-session, loom-sidepanels, loom-shot, loom-monitor,
  loom-audio, loom-wallpaper, loom-settings, loom-portal (separate
  portal daemon); shell integration stays Noctalia-only.

See `docs/MODULES.md` and `docs/ECOSYSTEM.md`. Per-keyboard configuration is
done: `input { keyboard "Device Name" { … } }` blocks merge over the unnamed
block, the active keymap/repeat config is resolved per physical device, the
first keyboard's config is applied as soon as the device appears (so the first
keystroke is already correct), later keyboards switch on first use, and
unplugging the active keyboard reverts to the unnamed config. Layout changes
emit `KeyboardLayoutsChanged` and `niri msg keyboard-layouts` reflects the
active keymap.

## Integration work log (open and done)

Ordered by plan value. Each item names the upstream references so it can be
picked up without re-auditing. Items marked **done** stay for the references
they cite.

1. **Hardware validation** of the current branch on AMD/Intel/Nvidia and
   multi-monitor (HDR, VRR, tearing, explicit sync, DPCM, multi-GPU,
   screencasting). The running compositor must stay untouched; use the
   headless/visual-test harness.
2. **Carousel — done.** Cover-flow redesign, lens, pull-back, click-to-rotate,
   lens focus-jump, plus the robustness/refinement series (exit/hotplug/refocus
   `da80bb8a`, `54366b6a`, ring reconciliation `a0428f1e`, sibling progress
   gating + lens workspace switching `c298638a`, lens workspace/column routing
   `920551ce`, `b2af6a07`, continuous placement `30dc96e1`, live-zoom/target-scale
   bake `186f66e9`, generation preservation `82cce136`, superseded-code cleanup
   and default-config docs `e79bd375`).
3. **Portrait / vertical main axis — done.** `MainAxis::Vertical` is implemented
   and parsed in `niri-config/src/layout.rs`, mapped by `src/layout/axis.rs`
   (`AxisMap`, wheel/gesture `axis_policy`) and exercised by
   `src/layout/tests.rs` (vertical main-axis placement and axis-map tests).
4. **Vulkan renderer** — wired for the TTY backend (`TtyGpuManager`/`TtyRenderer`
   over GLES or Vulkan, `NIRI_RENDERER`). Borders and shadows now also render on
   Vulkan: their GLSL sources are compiled to SPIR-V through loom-smithay's
   custom pixel pipeline at renderer init, together with the rounded-corner
   clipping texture program and the configured decoration shaders; a test
   compiles them on a real `VulkanRenderer`. Resize animations keep their animated stretch on GLES; on
   Vulkan the window renders normally during a resize (no red fallback, no
   stretch). Runtime validation on a real TTY passed on 2026-11-24 with the
   clipping/decoration build (Vulkan renderer active, border/shadow/clipping/
   decoration shaders compiled, 4K DP-1 output created, no renderer errors
   during a ~2.5 minute session).
   HDR fullscreen passthrough works on Vulkan (validated 2026-11-24: the DRM
   compositor came up with hdr=true, 10-bit formats, and "updated HDR
   signalling" while a fullscreen HDR10 clip played with mpv tone-mapping to
   the display's 1083-nit peak); SDR/HDR mixed compositing now runs on Vulkan
   too: HDR frames install the `texture_hdr` override for default texture draws
   (SDR greys/edges are PQ-encoded instead of raw sRGB, which fixes the rough
   text/antialiasing seen before), solid colours are sRGB→PQ encoded on the
   CPU, HDR-PQ content passes through on HDR frames and converts back with
   `texture_hdr_to_sdr` for SDR captures, and niri's own Vulkan programs read
   the frame blend state. Capture state is cleared after the output so
   screenshots/screencasts stay SDR; 10-bit scanout formats are unchanged.
   HDR is now enabled by default in `auto` mode on HDR-capable outputs (no
   `hdr` block needed); `mode="off"` disables it permanently, `mode="on"`
   keeps it always on and `hybrid` follows any visible HDR window (not
   recommended for daily use: frequent modesets and SDR appearance changes).
   `niri msg output <out> hdr auto|hybrid|on|off
   [--reference-luminance N]` is a temporary runtime override, the output JSON
   exposes `hdr_supported`/`hdr_enabled`/`hdr_active`/`hdr_mode`, and
   loom-settings offers the same selector in Displays. Switching HDR
   enabledness reconnects the output so the 10-bit scanout formats are
   re-probed.
   Screen capture protocols run on Vulkan too: wlr-screencopy (output/window/
   region, SHM and dmabuf), ext-image-copy-capture (SHM advertised, dmabuf
   accepted), and screencast frames (SHM advertised on Vulkan; dmabuf handled)
   render through the active renderer, with damage/cursor semantics unchanged.
   Transition captures are transform-aware (all eight transforms covered by a
   readback test), and popup/layer-popup background effects now draw on Vulkan
   instead of being gated on GLES. MRU title/scope/fade textures, the
   screencast picker transition/panel/preview bakes, the window opening
   animation and the tile alpha fade now bake through the generic offscreen
   path too; the custom open/close shaders remain GLES-only with a Vulkan
   texture fallback. The remaining `as_gles` uses are per-backend dispatch,
   GLES fast paths with a generic fallback, colour-management capture setup, or
   genuinely GLES-only raw shader programs. Textured `ShaderRenderElement`s now draw on
   Vulkan: the panel and decoration-light programs are compiled to SPIR-V and
   their sampler maps resolve `TtyOffscreen::Vulkan` textures. `OffscreenBuffer`
   is backend-agnostic (it stores a `TtyOffscreen`), so the carousel panel-source
   bake now runs on the active renderer and carousel panels draw on Vulkan; the
   decoration-light producer also runs on Vulkan: its emission prepass uses the
   backend-agnostic `OffscreenBuffer` and its dual-Kawase blur is the extracted
   `VulkanBlur` (`blur_vulkan.rs`), the same ladder the per-window effect uses. The per-window background effect does draw on
   Vulkan: `blur_down`/`blur_up` and the background composite
   (`clipped_surface.frag` + `postprocess.frag`, including the liquid-glass
   uniforms) are compiled for Vulkan and run through `render_custom_passes`
   over framebuffer captures; xray keeps its GLES path because its shared
   backdrop buffers are GLES offscreen textures. All of this is covered by
   real-device readback tests that skip when no Vulkan device exists.
5. **KDE screenshot2 — done.** `src/dbus/kwin_screenshot.rs` serves
   `org.kde.kwin.Screenshot` (fullscreen/area/window/window-under-cursor/
   interactive) on top of niri's capture pipeline, alongside the colour picker
   and output order.
6. **Ecosystem** — `loom-companion` foundation is in `loom-companion/`:
   a separate Cargo workspace (excluded from niri's) with `companion-core`
   (JSON-line UDS protocol + registry), `companion-parking`,
   `companion-automation` (registry-dispatched sequences),
   `companion-hooks`, `companion-system`, the `loom-companion` daemon and
   `loomctl`; `companion-niri` adds a `compositor.*` bridge that performs
   typed niri actions and queries outputs/workspaces/windows over IPC, and
   subscribes to the event stream to auto-track `auto:workspaces` /
   `auto:windows` parking lots (activation, focus, close, minimize, urgency),
   and `parker.*` consumes them to park/restore a window or a whole workspace
   (minimize/unminimize through niri, snapshots persisted in the `parker` lot).
   Phase B is in: `rules.*` (declarative match + explain/apply/run through the
   registry), `windows.run-or-raise`/`singleton`/`find`, and opt-in terminal
   `swallow.*` (minimize the terminal while a launched child lives, restore on
   close, with an app-id allowlist and persisted pairs).
   Phase C ecosystem adapters are in: optional `session.*`, `monitor.*`,
   `audio.*` and `wallpaper.*` namespaces storing explicit commands and event
   hooks (execution only via explicit dispatch, disabled by default). The first
   companion apps are in: `loom-monitor/` snapshots output profiles and
   applies them through niri IPC with `--dry-run`, `__previous` rollback and
   `restore`; `loom-session/` saves workspaces/windows and restores them
   (matches by app id/title, moves/floats windows, focuses named workspaces,
   spawns configured missing apps, reports unmatched ones); `loom-shot/`
   captures UI/output/window screenshots to generated paths with optional
   `wl-copy` and `satty` post-processing; `loom-wallpaper/` maps named
   workspace scenes to images and applies them once or by following niri's
   event stream (`swaybg`/`swww` style command templates, one process per
   output); `loom-settings/` edits niri's KDL config through a
   text-preserving patcher (comments/formatting kept, timestamped backups) with
   a GTK4 frontend plus a scriptable `loom-settingsctl`; `loom-audio/`
   routes playback streams by app rule to sinks through `pactl` (priority,
   glob/substring matching, dry-run, default sink, watcher);
   `loom-sidepanels/` creates persistent layer-shell side panels per output
   (exclusive zone, click commands, module rows refreshed on an interval,
   cairo-rendered, configurable theme) with a testable model/renderer.
   Later rounds added workspace/output placement (`layout` target resolution,
   `windows.move-to-workspace`/`follow-to-workspace`/`move-to-output`/
   `focus-output`), cross-workspace swallowing with bounded pair storage and
   `swallow.reload`, and daemon resilience (tolerant event parsing, reconnects
   from a snapshot, bounded window cache, oversized-request rejection,
   idempotent raise/restore). `loom-portal/` is installable on its own:
   `loom.portal`, `portals.conf` snippet, D-Bus/systemd units, install and
   uninstall scripts, and a private-bus smoke test.
   The nsticky workflow is absorbed: `stage.*` (on the shared parking state),
   `scratchpad.*` named slots with persistence/reconcile, native
   `windows.toggle-sticky`/`set-sticky`/`list-sticky` and the `nsticky.*`
   compatibility namespace with a migration table. `loom-shot/` now handles
   HDR capture (`--hdr=keep|sdr|tonemap`, PQ tone mapping for 16-bit sources),
   built-in `rect`/`text`/`arrow` annotations, PNG/JPEG/WebP output and JSON
   metadata sidecars.
   Idle and orientation are companion modules: `idle.*` (lock/DPMS/suspend/
   command timeouts, user/audio/fullscreen inhibitors, logind shell-out,
   idempotent ticks, explain) and `rotate.*` (iio-sensor-proxy or a configured
   sensor command, hysteresis, transform+position through `Request::Output`,
   lock/manual set), both inert by default. `loom-session/` gained named
   contexts with outputs, hooks and ordered, idempotent restore that waits for
   late apps. `loom-sidepanels/` gained built-in modules (clock, niri
   workspaces with per-chip click and scroll cycling, window title, media,
   battery, cpu, memory, network, volume, custom), safe click/scroll actions,
   panels on all four edges (several per output), config v2 with per-output
   overrides, validation and file-watch reload. Delivered in the `loom-*`
   family: `loom-audio/` has a native PipeWire backend (registry
   enumeration, port-link moves, metadata default sink, per-stream
   volume/mute) with `pactl`/`wpctl` fallbacks, backend selection and restore;
   `companion-adapters` now routes niri and companion events to the
   session/monitor/audio/wallpaper adapters with quoted templates, dedup,
   timeouts, concurrency limits and an opt-in failure policy.
   `loom-wallpaper/` gained a native layer-shell backend (one background
   surface per output, cover-scaled `wl_shm` images, reload on file change,
   reconnect/hotplug) with `auto|native|command` selection and command
   fallback. Phase 8 packaging is in `packaging/`: Arch/AUR recipes for
   `loom-niri`/`loom-niri-replace` and `loom-desktop`, pinned and `-git` variants, feature
   profiles (minimal/desktop/full), `verify.sh`, and `docs/PACKAGING.md` with
   the compatibility matrix. The Arch/AUR recipes are now split into
   `loom-niri`, `loom-portal`, `loom-companion`, `loom-monitor`,
   `loom-session`, `loom-shot`, `loom-wallpaper`, `loom-settings`,
   `loom-audio`, `loom-sidepanels`, `loom-tui`, `loom-noctalia-plugins` and the
   `loom-desktop` meta package,
   with ownership/staging checks in `verify.sh`. Remaining release tasks: AUR
   publishing/signing and the subjective hardware checklist. `loom-settings/` now covers layout, input
   (keyboard/touchpad/mouse/trackpoint/touch/tablet), per-output settings,
   binds with flags and multi-action, window/layer rules, startup, environment,
   animations, gestures, overview, cursor, clipboard and screenshot path, with
   byte-preserving edits, dry-run diffs, export/import and a libadwaita control
   center with Overview, Compositor, Displays, Sessions, Wallpaper, Audio, Side
   panels, Automation, Services and About pages.
   `loom-monitor/` now has schema v2 (matching by name/make/model/serial,
   max BPC, HDR notes, VRR aliases), layout validation, ordered apply,
   partial-failure rollback, rules with priorities, a debounced watch mode and
   JSON reports; `loom-shot/` added `record` with `wf-recorder`/command
   backends, region/window/output selection, codecs/containers, audio, HDR
   handling, PID state, `--stop` and JSON reports.
   Delivered since: session orchestration of monitor/audio/wallpaper/companion
   profiles with partial-success reports, history/snapshots, import/export and
   `.desktop`/Flatpak launches; monitor confirmation timer (`apply
   --confirm-timeout`, `confirm`, `cancel`); the shot editor
   (blur/pixelate/redaction/crop/zoom/spotlight/lines, annotation log with
   undo/redo, capture history, OCR and multi-output stitching); companion
   protocol v2 (request ids, error codes, UDS event subscriptions), window
   marks, workspace-triggered rules, automation history and an optional config
   file; and the Noctalia plugin source (loaded live; refresh/click/right-click
   handlers exercised in an isolated headless niri session).
   App depth also landed: sidepanels auto-hide/peek, floating panels,
   app/workspace rules, named layouts, session state and SIGHUP reload;
   audio sources, named profiles, focus/workspace context rules, hotplug gating
   and `diagnose`; wallpaper cross-fades, playlists, time rules, per-session
   scenes and scene import/export. `loom-settings/` now also exposes the
   other apps through their own CLIs/JSON (displays, sessions, wallpaper, audio,
   side panels, automation) with preview-then-apply, and degrades per tool when
   something is missing. The companion daemon ships a systemd user unit, and
   `scripts/check-workspaces.sh` plus a `loom-workspaces` CI job run fmt/check/
   test for every workspace, every companion binary answers `--version`, and the
   split packages install bash/fish/zsh completions generated by
   `packaging/scripts/generate-completions.py`.
   The optional GUI pieces are in too: loom-monitor `position`/`arrange`
   (validated, dry-run, rollback), loom-audio `volume`/`mute` for sinks and
   sources, a GTK display arrangement editor (drag, snap, overlap validation,
   preview/apply) and an audio mixer with sliders and mute toggles.
   A live Noctalia check is recorded for 8 of the 9 plugins: they loaded in the
   running shell with no Lua errors (see
   `docs/validation/noctalia-live-2026-11-24.md`); `loom-screentime` was added
   after that run and has no live load yet. The temporary source/plugins were
   removed afterwards. better-nsticky has the
   capability-gated native sticky delegation as
   `contrib/patches/nsticky-native-sticky.patch` (applied to the local external
   checkout, 473 tests): `sticky add/remove/list` and the focused/app-id/title
   toggles use `Request::Capabilities` + `Action::ToggleWindowSticky` when the
   compositor supports it, staging clears/restores the native flag, and stock
   niri keeps the move-based fallback.
   On the compositor side all planned core protocol ports
   (`wp-commit-timing-v1` and SurfaceBarrier/atomic transactions) are wired.
   The automated hardware pass ran on the real DP-1/Vulkan session: Vulkan
   renderer + plan, capability report, VRR on/read-back, 10-bit scanout,
   explicit sync, two DRM devices, runtime HDR `auto → off → auto`, an IPC
   screenshot and the HDR clip entering/leaving signalling (`hdr=true` then
   `hdr=false`) all passed. The remaining items are the subjective/full-client
   checks (tearing in a game, a commit-timing client, cross-GPU output,
   rotated transitions, HDR mixed contrast, popups/animations, a real portal
   client) and DPMS VRAM/GTT cleanup, which needs a reproduced leak before any
   mitigation. The pass is scripted in
   `scripts/pending-checks/hardware-validation.sh`; see
   `docs/validation/hardware.md`. Noctalia widget load,
   update and click/right-click handlers were exercised both in the live shell
   and in an isolated headless niri session (see the validation note).
7. **Built-in module features** — `vulkan` is wired end to end for the TTY
   backend: the `vulkan` Cargo feature (default on) compiles loom-smithay's
   `renderer_vulkan`; `niri --check-vulkan` probes Vulkan 1.3 devices and
   reports whether `VulkanRenderer::new` succeeds per device; `NIRI_RENDERER`
   (`auto`/`gles`/`vulkan`) resolves into a plan and startup logs the
   availability/fallback once. The TTY backend now holds a `TtyGpuManager`
   enum over `GbmGlesBackend` and `VulkanBackend`, and renders through
   `TtyRenderer`/`TtyFrame` enums, so `NIRI_RENDERER=vulkan` drives outputs with
   the Vulkan renderer (windows, layer surfaces, UI textures, screenshots'
   texture path). Borders and shadows are compiled for Vulkan, and the
   per-window background effect (blur plus the background composite, including
   liquid glass) now draws on Vulkan too; textured `ShaderRenderElement`s
   resolve `VulkanTexture` samplers. Global and scoped shader passes, carousel
   panel contents (baked through the generic offscreen), decoration light
   (emission plus the reusable Vulkan Dual-Kawase blur), animated resize
   (crossfade shader with no red fallback), screen transitions and the
   magnified screenshot UI bake/open draw on Vulkan. The screenshot UI,
   `screenshot`/`screenshot-screen`/`screenshot-window` IPC actions and the
   portal's full-desktop/area capture and pick-colour magnifier capture through
   the generic offscreen and read back generically, so a Vulkan-only session
   can open the UI and save PNGs. The visuals whose producers remain GLES-only
   also cover screen capture. Shared xray
   backdrops draw on Vulkan too: `EffectBuffer` bakes a `TtyOffscreen`,
   `XrayAlphaMask` is backend-agnostic, the backdrop blurs with `VulkanBlur`
   and `xray_postprocess_and_clip` composites per window/layer; the per-window
   framebuffer effect remains the fallback. Closing and unmap animations draw
   from pre-baked backend-agnostic tile snapshots; the custom close shader
   itself stays GLES-only and Vulkan uses the texture/scale/alpha fallback. Vulkan transition captures are stored unrotated
   (rotated outputs rely on the output frame). The probe has been validated on real hardware
   (RADV, two usable devices) and the feature matrix builds
   (`--no-default-features`, `--no-default-features --features vulkan`,
   default). Runtime TTY validation of the Vulkan output path was recorded on
   2026-11-24 (see item 4); re-run it after renderer changes.
   `kde`, `cursor`, `effects` and `navigation` are done. The vertical main axis is available
   globally, per output and per workspace; axis-aware wheel/gesture input
   (`axis_policy`), spatial-movement and move-grab mapping, touch-overview
   gestures and closing-window view offsets are ported. `effects`
   gates the global/region/output/window shader engine and decoration light
   (render path, reload hooks, continuous-redraw gates, backend pass
   registration, decoration-light damage ordering, and the tty ping-pong
   handoff). `navigation` gates the screen magnifier end to end (actions,
   drag grab, center animation, cursor pre-transform, render pass, capture
   suppression, screencast mapping) and the grid-overview entry points
   (toggle/open/close actions, hot corner, four-finger gesture, hardcoded
   H/J/K/L binds), the grid gesture state, the grid focus-ring/tab-indicator/
   minimized-highlight visual updates, the grid renderer, and the whole
   `grid_overview` model plus the `Workspace.grid_overview` field (methods
   fall back to no-op stubs). `navigation` also gates the consolidated
   carousel: rotation/pullback state and methods, panel content sources and
   offscreen buffers, per-host panel element caches and click hit geometry,
   panel rendering, the panel prepasses and the panel render-element
   variants, with stubs for the helpers the remaining render path queries.
   The true minimal build is verified per package with
   `cargo check -p niri --no-default-features`, since workspace builds unify
   defaults from other members.
8. **Multi-action binds — done.** Binds hold ordered action lists per phase
   (`press`/`release` sections included), the parser reports and skips a bad
   action while keeping the rest, `allow-when-locked` requires every action to
   be `spawn`/`spawn-sh`, and the hotkey overlay, MRU and screenshot UI consume
   all actions. `niri msg actions` and `Request::Actions` run a batch validated
   up front and executed in one idle callback. DWT was already integrated
   separately.
