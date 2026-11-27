# biri resource shader collection test

- Source: `barrulus/biri` `5b465e4c`, `src/tests/shaders.rs`,
  `egl_umbriel_shader_collection_compiles` (the second test in that file).
- Ported as `src/tests/shaders.rs::egl_resource_shader_collection_compiles`.
- Resources restored from the Umbriel port commit `d0e0693c`:
  `focus-ring`, `window`, `drag`, `close`, `cursor`, `screen`, `terminals`
  and the shader-cycle scripts, 94 files in total.

## Coverage

- Every `focus-ring` `.frag` is loaded through the decoration-shader registry.
- Every `window` `.frag` is loaded through the scoped-shader registry.
- `close/close-paper.kdl` is parsed and its custom open/close shaders compile.
- Every `.kdl` preset in `focus-ring`, `drag`, `window` and `close` is parsed.
- `draw-inside` is implemented for focus rings and borders, so the presets that
  use it load and render over the client instead of being rejected.
- The `drag-physics` config block, the elastic sheet solver and the
  `drag_physics` shader are ported; `jelly.kdl` drives both the solver tests and
  the interactive-move layout test.

`Shaders::get().drag_physics` is compiled at startup. The biri assertion is
therefore covered directly rather than skipped; the only adaptation is that
Loom's shader element renders the deformation on GLES while Vulkan keeps the
normal tile (the sheet is a GLES-only effect).
