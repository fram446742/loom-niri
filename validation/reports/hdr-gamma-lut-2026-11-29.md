# HDR colour breakage: SDR gamma LUT applied to PQ output (2026-11-29)

## Symptom

With HDR active, starting/playing an HDR video made the physical picture
oversaturated and hue-shifted ("psychedelic"), while Loom screenshots of the
same content looked correct. Report: Machine A, DP-1 AOC U27G4XM, live Loom
`1ed3751a`, `output "DP-1" { hdr mode="on" }`.

## Live DRM evidence

Read-only dump of `/dev/dri/card1` while the session was running:

| Object | Value |
|---|---|
| DP-1 Colorspace | `BT2020_RGB` (9) |
| DP-1 max bpc | 10 |
| DP-1 HDR_OUTPUT_METADATA | 32-byte blob present |
| Active primary plane | `FB 563`, `XR30` (10-bit RGB), 3840x2160, CRTC 472 |
| CRTC 472 GAMMA_LUT | blob 565, 4096 entries |
| LUT at x=4095 | R=65535, G=52894, B=42682 |

The LUT is a per-channel warm ramp (Noctalia night light, `[nightlight]
enabled = true`), not an identity or PQ curve. It is applied by the CRTC after
composition, which is why captures — taken from the pre-CRTC framebuffer — are
unaffected.

Applying that ramp to PQ code values is destructive: a neutral mid-grey
(`SDR 0.5 -> PQ 0.4498`) becomes G/R = 0.388 and B/R = 0.166 in linear light.
Saturated content shifts hue and saturation far more, matching the report.

## Root cause in Loom

`Tty::set_gamma()` applied gamma-control ramps unconditionally. On HDR outputs
the framebuffer is already PQ/BT.2020, so any SDR ramp on the CRTC distorts the
signal. The post-blend encode path already deferred ramps while it owned the
LUT; HDR did not.

## Fix

- `Surface` now keeps the client's `desired_gamma` separately from the pending
  change.
- While the blend space is HDR, `set_gamma()` defers the ramp and the render
  path resets the CRTC LUT to identity (unless the compositor's PQ post-blend
  encode owns it).
- Returning to SDR re-applies the client's ramp through the existing pending
  path, including after session resume.
- `on_vblank` never applies a deferred ramp while HDR is active.
- Limitation (commented in code): night light/calibration does not operate
  while HDR is active; it would need re-encoding into the PQ blend space.

## Verification

- `cargo check -p niri --lib`: pass.
- `cargo test -p niri --lib`: **836 passed, 0 failed**.
- `cargo clippy -p niri --lib --all-features`: clean (no errors).
- `cargo fmt --check`: clean.
- Headless E2E at this commit: **14/14 passed**; candidate evidence under
  `validation/baselines/A/<commit>/` (not promoted).
- Live verification is **pending**: the installed AUR binary predates the fix
  and replacing/restarting the session needs user authorization. Manual check:
  play the HDR clip fullscreen, confirm the desktop/video colours are no longer
  oversaturated, and that turning night light off no longer changes the picture
  while HDR is active.
