# HDR capture path and loom-shot metadata — 2026-11-29, Machine A

Live session: Loom AUR `1ed3751a`, `hdr mode="on"` on DP-1, HDR10 clip playing
fullscreen in mpv with `wp_color_manager_v1` bound (see
`phase4-live-2026-11-28.md`).

## Capture results

`loom-shot screen --hdr=<mode>` while the HDR clip was fullscreen:

| Mode | Result |
|---|---|
| `keep` | PNG 3840x2160, 8-bit RGBA |
| `sdr` | PNG 3840x2160, 8-bit RGBA |
| `tonemap` | refused: "capture is already 8-bit SDR; niri tone-maps screenshots while capturing, so --hdr=tonemap would apply a second pass" |

The refusal is correct for this compositor: Loom renders screencopy SDR with the
output reference luminance, so there is no PQ data left for a second pass. Both
written captures are 8-bit SDR, 3.8 Mpx, ~6.7 MB each.

## Finding: loom-shot looks for the wrong config

Capture metadata reported:

```json
{"output": "DP-1", "max_bpc": 10, "niri_tone_maps_capture": true,
 "configured": false, "reference_luminance": null,
 "config_path": "/home/franc/.config/niri/config.kdl"}
```

Root cause (`loom-shot/src/hdr.rs::config_paths`): the candidate list was
hard-coded to `NIRI_CONFIG`, `$XDG_CONFIG_HOME/niri/config.kdl`,
`~/.config/niri/config.kdl` and `/etc/niri/config.kdl`. Loom's config lives at
`~/.config/loom-niri/config.kdl` (and `LOOM_NIRI_CONFIG`), so HDR detection always
reported `configured: false` and `reference_luminance: null` on a Loom session.

Classification: **IMPLEMENTATION BUG** (tool), not a compositor defect. The
capture itself was correct.

## Fix

`config_paths()` now checks `LOOM_NIRI_CONFIG` then `NIRI_CONFIG`, then
`<config>/loom-niri/config.kdl` before `<config>/niri/config.kdl`, and
`/etc/loom-niri/config.kdl` before `/etc/niri/config.kdl`. The niri fallback is
kept for binaries running under the legacy identity.

Regression test `hdr::tests::config_paths_prefer_loom_naming` asserts the
ordering. Verification: `cargo test` in `loom-shot` → **132 passed, 0 failed**;
`cargo fmt --check` clean.

Limitation: the installed `/usr/bin/loom-shot` still carries the old list until
the package is rebuilt; the live metadata above is from that binary.
