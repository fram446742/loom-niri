# Upstream test provenance and gaps

`docs/REFERENCE_TESTS.md` remains the canonical, human-readable record of which
reference tests were ported and how they were adapted. This directory adds the
machine-readable revisions in `sources.toml` and the current gap list below; it
does not replace or fork that document.

## Mapping status (verified 2026-11-27)

| Source | Revision | Relevant suites | Local | Gap |
|---|---|---|---|---|
| niri | `02ee0585` | 14 test modules, 328 test functions | Superset of upstream files | none known |
| niri-elite | `31458c94` | grid 30, color 13, confine 11 | grid 30, color 14, confine 11 | none |
| biri | `5b465e4c` | virtual_output 5, keyboard 6, shaders 2, carousel 4 | 5, 6, 1, 0 | shader test 1/2; carousel 0/4 |
| niri-spicy | `1bfaa833` | suspended 2, color 13, shader_runtime 16, xdg_decoration 7 | 2, 14, 0, 0 | shader_runtime 16; xdg_decoration 7 |
| kde-niri | `b09a30b7` | animations 17 | animations 21 | none; local adds coverage |
| loom-smithay | `70bff21b` | 101 test functions | not in gate | add to Phase 1 gate |
| nsticky | `f4f5bfd` | 238 static test functions | test-all fallback to `better-nsticky` | path/provenance naming |
| urayde | `80e0f89` | no mapped suite | local parse/config tests only | tearing/FIFO/warp behaviour not ported as tests |
| demoji | `3d4ba3e` | config-level tests cited in REFERENCE_TESTS | adapted | no local checkout to re-verify |

## Required adaptations

Each port must record:

- Original repository, commit and test name.
- Original assertion and expected behaviour.
- API/fixture changes and why.
- Whether coverage is equivalent.
- Any new limitation.

The Phase 2 ports are:

1. `niri-spicy/src/tests/shader_runtime.rs` (16).
2. `niri-spicy/src/tests/xdg_decoration.rs` (7).
3. `biri/src/tests/carousel.rs` (4).
4. The missing second `biri/src/tests/shaders.rs` test.

Do not port these in Phase 0.

## Cases where upstream tests cannot cover integration

These need Loom-specific evidence and must not be reported as covered by an
upstream test:

- Exact Loom identity selection (`niri` vs `loom-niri`) and socket/config paths.
- Built-in XDG portal plus the separate `loom-portal` backend.
- KDE ScreenShot2 on top of Loom's capture pipeline.
- Companion daemons and ecosystem CLI behaviour.
- HDR scanout on the Loom Smithay fork and the hybrid-NVIDIA GL fence workaround.
- Any behaviour that depends on Loom-specific IPC actions or configuration keys.
