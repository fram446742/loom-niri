# biri resource shader collection test

- Source: `barrulus/biri` `5b465e4c`, `src/tests/shaders.rs`,
  `egl_umbriel_shader_collection_compiles` (the second test in that file).
- Ported as `src/tests/shaders.rs::egl_resource_shader_collection_compiles`.

## Reduced coverage

Loom ships only `resources/shaders/focus-ring` (three `.frag` files and one
`.kdl` preset). Biri's `window`, `drag` and `close` resource directories, its
`drag_physics` program and its custom open/close presets are not part of the
Loom tree. The port compiles every shipped focus-ring `.frag` through the same
registry used at startup and parses every shipped `.kdl` preset.

The absent directories are documented here instead of being asserted against
files Loom does not ship, and no product shader resources were added by this
port.
