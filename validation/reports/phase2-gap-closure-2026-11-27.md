# Phase 2 gap closure — 2026-11-27

Scope: close the explicit gaps recorded by the Phase 2 report (`82d2f308`).
No hardware, DRM/KMS, display or live-session operation was performed.

## Pin

| Item | Value |
|---|---|
| Commit | `9b0df925fb69748fecbdf80ff7ca8627297a65e1` |
| Parent | `82d2f308` (Phase 2 report) |

## Closed

| Gap | Resolution | Verification |
|---|---|---|
| 4 ignored scene tests | Added the missing GLES x-ray `postprocess_and_clip` audit hook; ported MRU title `GradientFadeTextureRenderElement` rendering | `scene_with_effects`, `scene_overview`, `scene_recent_windows`, `scene_xray_layer_surface` pass |
| 2 unported Vulkan element tests | Implemented `RenderElement<VulkanRenderer>` for `ShadowRenderElement` and `FramebufferEffectElement` using the existing Vulkan draw paths | `shadow_draws_vulkan`, `framebuffer_effect_draws_vulkan` pass |
| biri resource test never ran | `src/tests/shaders` was missing from `src/tests/mod.rs`; registered it and repaired its headless-renderer/config setup | 47 shader tests pass |
| biri resources absent | Restored 94 shader-resource files from the Umbriel port (`d0e0693c`): focus-ring, window, drag, close, cursor, screen, terminals and scripts | Resource test compiles every focus-ring/window `.frag`, parses every focus-ring/drag/window/close `.kdl`, and compiles `close-paper` open/close |
| `drag_physics` absent | Ported the config block, Umbriel sheet solver, render element, shader and interactive-move wiring | 4 drag-physics tests + `drag_physics_follows_move_release_and_disable` pass |
| `draw-inside` absent | Ported decoration-shader option, focus-ring full-quad mode, border uniform and GLSL mask branch | `egl_draw_inside_is_opt_in_and_tracks_focus` passes |

## Results

| Check | Result |
|---|---|
| `cargo test --workspace` | **834 passed, 0 ignored, 0 failed** |
| `cargo test -p niri --lib` | **834 passed, 0 ignored, 0 failed** |
| `cargo test -p niri --lib --no-default-features` | **482 passed, 0 ignored, 0 failed** |
| `cargo test -p niri-config` | **129 passed, 0 failed** |
| `cargo test -p niri --lib shader` | **47 passed, 0 failed** |
| `scripts/test-all.sh` | **54/54 PASS** |
| `cargo fmt --all -- --check` | clean |
| `cargo clippy -p niri --all-targets` | no errors; pre-existing warnings only |

The previously pre-existing ignored decoration-light test is active. It now
runs in an isolated child process because Mesa's surfaceless EGL state is
shared within a test binary; ten consecutive full-suite runs passed.

## Notes

- Vulkan keeps the normal tile during an active drag sheet; the deformation
  shader is GLES-only by design, matching the existing GLES-only element paths.
- `draw-inside` renders one full quad above the client instead of eight hollow
  border segments, so `FocusRing::render_light` now limits its sources
  accordingly.
- The resource assets are from `d0e0693c`, which was not an ancestor of the
  Phase 2 branch; they were re-applied as product assets and verified here
  rather than cherry-picked.
