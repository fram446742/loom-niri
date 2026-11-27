# Cases

One TOML file per case. The directory name is the layer:

- `static/` — manifest/schema/guard checks that need no compositor.
- `headless/` — cases that start a Loom headless compositor with a fixture.
- `hardware/` — cases that require DRM/KMS, HDR, VRR or physical devices.
- `smoke/` — Phase 0 self-checks of the harness itself.

Every case must reference an existing feature id in
`../inventory/features.toml` and an acceptance id in
`../inventory/acceptance-criteria.md`. A hardware case must set
`requires.drm = true`; the runner skips it unless `--allow-drm` is explicit.

Do not add a case that uses `~/.config/niri`, a production socket or a
system-installed binary. The guards are tested in `smoke/`.

## Headless cases

`headless/` starts a real Loom compositor with `NIRI_BACKEND=headless` and real
`foot` clients through `validation/probes/headless_session.py`. Run them with a
verified build:

```sh
PATH=/path/to/companion/bin:/path/to/tool/bin:$PATH \
python3 -m validation.harness.cli run-suite \
  --case-dir validation/cases/headless --out /tmp/loom-phase3 --machine A \
  --binary /path/to/target/debug/loom-niri --binary-commit <commit>
```

`identity/` contains the `niri` argv[0] variant; run it separately with a
symlink named `niri` because the identity is selected from the invoked name.
The probe requires `foot` for client tests and finds `loom-companion`,
`loomctl`, `loom-monitor`, `loom-session` and `loom-tui` on `PATH` for the
integration cases; their hashes are recorded in the result.
