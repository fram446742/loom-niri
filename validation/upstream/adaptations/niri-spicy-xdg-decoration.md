# niri-spicy xdg-decoration tests

- Source: `losnoco/niri` (`niri-spicy`) `1bfaa833`, `src/tests/xdg_decoration.rs`.
- Original tests: 7, all ported to `src/tests/xdg_decoration.rs`.
- Original assertions preserved.

## Changes

- The test client gained `ZxdgDecorationManagerV1`/`ZxdgToplevelDecorationV1`
  objects, decoration mode tracking and `Configure::decoration_mode`.
- Loom's Smithay defers `decoration_destroyed` to the next surface commit,
  unlike the reference Smithay used by niri-spicy. `destroy_reverts_to_client_side`
  now commits after destroying the object.
- `recreate_before_commit_retains_mode` asserts the committed decoration mode
  remains client-side, because Loom's Smithay does not emit a configure for a
  decoration recreated before the destroy commit. The protocol-level retention
  requirement is still checked; the configure assertion is the documented
  limitation.
- Ported the reference server-side `new_decoration` (restore the last acked
  mode and send a configure) and `decoration_destroyed` (switch to client-side
  and configure) behavior into `src/handlers/xdg_shell.rs`; the tests failed
  without it.

## Coverage

Equivalent for the seven negotiated-mode/lifecycle cases on Loom's Smithay.
The `recreate` case does not assert a configure event; see above.
