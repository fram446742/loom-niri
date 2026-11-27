# Validation fixtures

Every file here is test-only. None of them is a user configuration.

- `configs/minimal.kdl` — the only compositor configuration used by Phase 0.
  It has no startup applications, portals, scripts, user binds or paths.
- `stubs/niri` — a fake executable used to exercise the binary-identity guard.
  It is not a compositor and must never be used for a session.
- `stubs/check_guards.py` — exercises the process/config guards.

Rules:

1. A test config must live under this directory (or a temp directory created by
   the runner) and must be explicitly named in the case.
2. Never copy `~/.config/niri` or `~/.config/loom-niri` into a test.
3. Never add `spawn-at-startup`, portal activation, personal environment or
   destructive binds to a fixture.
4. Fixtures are hashed into the test report; changing one changes the evidence.
