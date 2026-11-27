# biri carousel tests

- Source: `barrulus/biri` `5b465e4c`, `src/tests/carousel.rs`.
- Original tests: 4, all ported to `src/tests/carousel.rs`; assertions preserved.

## Findings

Porting exposed a Loom input-dispatch bug: Return in the carousel lens was
handled inside `res.should_forward()`, after the hardcoded overview bind had
already intercepted it. The reference handles it in the
`InterceptAndHandle` branch. `src/input/mod.rs` now does the same; all four
tests pass, including `carousel_enter_moves_pointer_to_selected_output`.

No API adaptation was needed beyond the reference fixture helpers already
present in Loom.
