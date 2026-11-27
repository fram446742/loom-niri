# niri-spicy shader runtime tests

- Source: `losnoco/niri` (`niri-spicy`) `1bfaa833`, `src/tests/shader_runtime.rs`
  (16 tests) and `src/tests/gpu.rs` (harness).
- Ported: `src/tests/shader_runtime.rs`, `src/tests/gpu.rs`, and the test-only
  draw audit in `src/render_helpers/shader_element.rs`.

## Active (16)

`border_draws_gles`, `border_draws_vulkan`, `shadow_draws_gles`,
`shadow_draws_vulkan`, `resize_draws_gles`, `resize_draws_vulkan`,
`framebuffer_effect_draws_gles`, `framebuffer_effect_draws_vulkan`,
`scene_with_effects_draws_gles`, `scene_window_open_draws_gles`,
`scene_window_close_draws_gles`, `scene_window_resize_draws_gles`,
`scene_overview_draws_gles`, `scene_hdr_content_draws_gles`,
`scene_recent_windows_draws_gles`, `scene_xray_layer_surface_draws_gles`.

## Fixes exposed by the ports

- The GLES x-ray composite did not record its `postprocess_and_clip` draw.
  Added the audit hook in `XrayElement`'s GLES path.
- Recent-windows titles were pushed as plain textures. Ported the
  `GradientFadeTextureRenderElement` title path, so long titles fade with the
  `gradient_fade` program instead of being clipped.
- `ShadowRenderElement` and `FramebufferEffectElement` lacked
  `RenderElement<VulkanRenderer>` implementations even though the shader
  element and the Vulkan capture path already existed. Added trait impls that
  forward to the existing Vulkan draws.
- `tests::shaders` was not registered in `src/tests/mod.rs`; the resource test
  never ran in Phase 2. Registered it and fixed its headless renderer setup.

## Adaptations

- `blend::set_frame_blend` takes `Option<&mut GlesRenderer>` in Loom; call sites
  pass `Some(renderer)`.
- `Headless::renderer()` is private; the harness uses
  `Headless::with_primary_renderer`.
- `RenderCtx` requires `intent` and `shader_time`; set to `Normal` and `0.0`.
- `FramebufferEffect::render` takes ten arguments in Loom; the test passes the
  neutral values for the added brightness/contrast/liquid-glass/padding/mask
  parameters, and `RenderParams::original_geometry`.
- Test windows/layers use Loom's single-pixel buffer attachment instead of the
  reference shm buffer helper; the shader tests only need a textured surface.
- `TtyOffscreen` is imported from `backend::tty` so the minimal build works.

The audit module records each `ShaderRenderElement` draw and the custom texture
programs that the renderer draws; coverage of uniform binding is unchanged.
