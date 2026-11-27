# Probes

Phase 0 defines the directory but does not add probe binaries yet. Phase 3–5
need small clients that provide objective evidence:

- `presentation` — `wp_presentation_feedback` timestamps for A8/A15.
- `syncobj` — explicit-sync fence submission and completion for A6.
- `scanout` — KMS plane inspection/fallback for A9.
- `colour` — known pattern rendering and readback for A2/A3/A4.
- `capture` — PipeWire/screencopy frame extraction for A12.

Every probe must use the same binary/config isolation and report format as the
case runner. Do not add a probe that only checks whether a protocol global
exists; it must assert the observable result.
