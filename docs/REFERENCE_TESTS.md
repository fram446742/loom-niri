# Reference test coverage

This file records which tests from the source repositories were ported or
adapted, so a green suite points at behaviour that the references also exercise
instead of only our own assumptions. Entries that could not be ported say why.

Machine-readable source revisions and the current gap list are in
[`validation/upstream/`](../validation/upstream/provenance.md). That directory
does not replace this document.

| Feature | Reference test | Ours | Status |
| --- | --- | --- | --- |
| xdg-toplevel Suspended while locked/off | niri-spicy `83783afb` `src/tests/suspended.rs` (2 tests) | `src/tests/suspended.rs` | Ported verbatim (API adapted) |
| HDR peak-luminance metadata | niri-spicy `34722b2a` assertions in `backend/tty.rs` | `backend/tty.rs::hdr_metadata_luminance_priorities` | Assertions ported |
| Per-output tearing parse | niri-spicy `2a052fa9` `parse_tearing_mode` | `niri-config/src/output.rs` (`impl FromStr for TearingMode`) | Ported |
| HDR scanout colour pipeline | niri-spicy `96c7e4a7^` blend/colorimetry tests | `render_helpers/colorimetry.rs`, `blend.rs`, Vulkan renderer tests | Ported/adapted by the HDR port |
| NVIDIA frame-fence wait | niri-spicy `1bfaa833` | none | Reference has no tests for this path; hardware-only |
| Overview focus-ring/shadow overrides | demoji `36f6868f` config test | `niri-config/src/lib.rs::reference_test_ports` | Ported (config level) |
| Focused-workspace-only decorations | demoji `41022fe2` | covered indirectly by layout render tests | No dedicated reference test |
| Sticky focus switching/centering | biri `699e508b` (2 tests) | `layout/tests.rs::sticky_*` | Ported; the centering test is adapted to our `TestWindow` |
| Carousel pointer warp | biri `87b37916` `src/tests/carousel.rs` (4 tests) | `src/tests/carousel.rs` | Ported in Phase 2; porting exposed and fixed the Return-in-lens dispatch ordering. |
| Spawn floating at cursor | Naxdy `be7586dc` | none | The reference only updated call sites; it has no behavioural test |
| Blur brightness/contrast | Naxdy `5059f785` | `niri-config` config test | Config covered; reference had no render test |
| Window groups/tabbed tiles | Naxdy `src/layout/tests/animations.rs` group tests | `layout/tests/animations.rs` (`appear_group_indicator`, `move_window_into_and_out_of_group_*`) plus `layout/tests.rs` model/geometry tests | Animation ops ported; exact pixel snapshots adapted because our tabs reserve a title band and normalise position |
| Layer fade in/out | Naxdy `4df357ee`, `230e5705` | `layer::tests` | Reference has no fade tests (only the expected `Animations` config literal, ported); ours cover alpha progression, cleanup and blocked-out outputs |
| KDE Screenshot2 | Naxdy `99f238db` | `dbus::kwin_screenshot2` | Reference has no tests; ours cover metadata, pipe writer, PNG decode, introspection and a private-bus fd round trip |
| Floating sidepanel stacks | zgavin/niri-sidepanels test suite | `loom-sidepanels/stack` (the imported reference suite) | Imported with the port |
| Companion rules/run-or-raise/scratchpads | Piri/nsticky test suites | `companion-rules`, `companion-niri`, `nsticky` tests | Behavioural ports, not line-by-line copies |
| Session restore/snapshots | nirinit/niri-session-manager tests | `loom-session` tests | Behavioural ports |
| Monitor profiles/rollback | niri_display_manager/nirilayout tests | `loom-monitor` tests | Behavioural ports |
| KDL editing | NiriMod tests | `loom-settings` tests | Behavioural ports |
| Audio routing | PWSW tests | `loom-audio` tests | Behavioural ports |
| Screenshots/annotations/pins | Nirisnap/niri-shot tests | `loom-shot` tests | Behavioural ports plus our pin tests |
| Noctalia widgets | Noctalia plugin examples | `loom-noctalia-plugins/verify.sh` | Syntax/manifest checks; live shell check manual |
| XDG decoration | niri-spicy `1bfaa833` `src/tests/xdg_decoration.rs` (7 tests) | `src/tests/xdg_decoration.rs` | Ported; client fixture and `decoration_destroyed`/`new_decoration` server behavior added. Recreated-before-commit asserts mode retention, not a configure (Loom Smithay defers the destroy). |
| Shader runtime | niri-spicy `1bfaa833` `src/tests/shader_runtime.rs` (16 tests) | `src/tests/shader_runtime.rs`, `src/tests/gpu.rs` | **16/16 active and passing.** GLES x-ray/MRU audit gaps and Vulkan element impls were fixed in the Phase 2 closure. See `validation/upstream/adaptations/niri-spicy-shader-runtime.md`. |
| Resource shader collection | biri `5b465e4c` `src/tests/shaders.rs` second test | `src/tests/shaders.rs::egl_resource_shader_collection_compiles` | **All shipped focus-ring/window `.frag` files compile and all focus-ring/drag/window/close `.kdl` presets parse.** Resources, `draw-inside` and `drag_physics` were restored in the Phase 2 closure. See `validation/upstream/adaptations/biri-shader-resource.md`. |

## Rules

- When a feature comes from a reference with tests, port the applicable tests
  before claiming the feature is integrated.
- When a reference has no test for a behaviour (hardware paths, cursor warps,
  pure call-site changes), state that here instead of implying coverage.
- Behavioural ports (different language or architecture) list the test suite
  they were modelled on; they do not pretend to be verbatim copies.
