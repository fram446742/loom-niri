# HDR notes

This is the working reference for the HDR path. It records what is implemented,
what was compared against COSMIC's experimental HDR fork, and what still needs
hardware.

## Implemented

- Per-output `hdr mode="auto|hybrid|on|off"` (default `auto` on HDR-capable
  outputs; `off` opts out) with EDID capability checks, reference white,
  peak-luminance override and connector metadata.
- `wp_color_manager_v1` exposure gated on an HDR-configured output.
- Per-surface content classification from `wp_color_management_surface_v1`:
  sRGB, wide-gamut SDR, PQ, HLG, extended-linear/scRGB and Windows-BT.2100.
- sRGB→PQ blending with BT.709→BT.2020 gamut conversion, reference-white
  scaling and ICtCp tone mapping where content exceeds the sink.
- Per-element `ScanoutColorTransform`, post-blend PQ encode through the CRTC
  gamma LUT, and an HDR cursor-plane transform.
- SDR capture/readback paths and HDR-aware screenshot metadata in loom-shot.
- 10-bit `wl_shm` formats (`Xrgb2101010`, `Xbgr2101010`) are advertised so a
  color-managed client can provide a 10-bit surface.
- Gamma-control (night light/calibration) ramps are deferred while the output
  is HDR: the CRTC carries PQ code values, so an SDR ramp would distort hue and
  saturation (and is invisible to captures). The ramp is re-applied when the
  output returns to SDR. Re-encoding it into the blend space is still open.

## Per-application Auto HDR

`loomctl auto-hdr-pick` picks a window, resolves its `app-id`, and writes a
`window-rule { shader { path ... } }` plus a per-application copy of the
embedded Auto HDR shader (`src/bin/loomctl/auto-hdr.glsl`). The shader decodes
the PQ capture to linear light, expands luminance with a reference-white-anchored gain, and re-encodes; the
`reference` stored in `auto-hdr.json` (baked into the shader) is the target SDR
white. It is launcher-independent because it matches the window, not the command
line.

Use it with an always-HDR output (`hdr mode="on"`) so the shader always has PQ
input and the monitor never re-syncs. It is a heuristic inverse tone map, not
Windows Auto HDR's trained model. Remove an application with
`jq 'del(."APP_ID")' ~/.local/state/loom/auto-hdr.json` and rerun the picker for
another app (the KDL include is regenerated from that state).

## SDR-to-HDR (Windows Auto HDR equivalent)

Loom does not synthesize HDR from SDR windows. The tested implementation for games is
gamescope's inverse tone mapping, nested under Loom:

```sh
# Built-in helper: loomctl auto-hdr COMMAND [ARGS...]
loomctl auto-hdr %command%
```

Equivalent explicit invocation:

```sh
gamescope --hdr-enabled --hdr-itm-enabled \
  --hdr-itm-sdr-nits 100 --hdr-itm-target-nits 1000 -- %command%
```

It needs the host output in HDR (`hybrid` or `on`) and a gamescope WSI-aware client. This is a
heuristic inverse tone map, not Windows Auto HDR's trained model; it is opt-in per game and
disables direct scanout. A native-app equivalent would need a window shader and an explicit
per-app rule; it is not part of this HDR path.

## Compared with COSMIC's HDR fork

The experimental COSMIC fork (`Liquidmasl/cosmic-comp`, branch `hdr`) was read
as a second implementation. The useful parity points:

| Area | COSMIC | loom-niri |
| --- | --- | --- |
| Output policy | HDR enabled by config/env; desktop stays HDR | `auto` follows fullscreen HDR; `hybrid` follows any visible HDR window; `on` keeps the desktop HDR |
| Surface descriptions | PQ + scRGB | broader: wide-gamut SDR, HLG, ext-linear, BT.2100 |
| Composition | SDR intermediate + full-frame HDR postprocess | per-draw blend-space composition, preserving scanout classification |
| Cursor | composited through the HDR postprocess | CPU PQ transform and post-blend cursor transform |
| KMS | PQ/BT.2020 metadata, max-bpc rule | PQ/BT.2020 metadata, 10-bit gate, EDID peak handling |
| Tests | shader/CPU parity vectors | blend transform, scanout gating, protocol and Vulkan render tests |

Two parity fixes came out of the comparison: the output image description now
carries the sink's mastering luminance and BT.2020 mastering primaries, and an
output whose `max bpc` range cannot reach 10 is kept in SDR instead of forcing a
PQ signal through an 8-bit link.

## Layer surfaces and wallpapers

A layer surface is an ordinary `wl_surface` in the render path: if it attaches
a `wp_color_management_surface_v1` description, the compositor classifies it
like any other surface. Without a description it is SDR, and on an HDR output
the compositor encodes it into the PQ/BT.2020 blend space. This is correct SDR
handling, not HDR scanout of the wallpaper's source pixels.

A true HDR wallpaper therefore needs two things on the client side:

1. a 10-bit buffer (`Xrgb2101010` over `wl_shm`, or a DMA-BUF), and
2. a PQ/BT.2020 image description attached to the layer surface.

The compositor now advertises the 10-bit shm formats and the color-management
global. The native wallpaper backend keeps images in SDR; HDR video is decoded
to 10-bit PQ/BT.2020 and gets the matching image description when the output is
HDR-active, colour management is available and 10-bit shm is accepted, and is
tone-mapped to SDR otherwise. A true HDR wallpaper image still needs a client
that attaches a PQ/BT.2020 description. COSMIC's own `cosmic-bg` still has
`hdr_layer = false` in its draw path, so it is not a completed reference for
this either.

## Remaining hardware checks

- NVIDIA KMS: post-blend encode, HDR cursor plane, frame fences, suspend/resume.
- A real HDR sink: mixed SDR/HDR windows, rotated outputs, direct scanout
  transitions.
- A live Spectacle/Plasma UI call for the KDE ScreenShot2 interface.

The DP-1 HDR signalling run, colour-managed HDR capture and the KDE ScreenShot2
D-Bus call are recorded under `docs/validation/` and `validation/reports/`;
unit, protocol and RADV rendering tests cover the rest. The checks above are
what still needs hardware.
