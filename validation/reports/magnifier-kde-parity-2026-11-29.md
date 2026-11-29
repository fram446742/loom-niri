# Magnifier cursor parity with KDE (2026-11-29)

Source: KWin `Plasma/6.6` `src/plugins/zoom/zoom.cpp`, `zoom.h`, `zoom.kcfg`.

## KDE behaviour

| Config | Value | Implementation |
|---|---|---|
| `MousePointer` | `0` Scale (default) | Hides the real cursor, inserts a `CursorItem` into the overlay at `cursorPos * zoom + translation`, and sets `QTransform::fromScale(zoom, zoom)` on it. |
| | `1` Keep | Same transformed position, no transform: native cursor size. |
| | `2` Hide | No cursor item. |
| `MouseTracking` | `0` Proportional (default) | Zoom area follows the pointer. |
| | `1` Centered | Pointer centered except near screen edges. |
| | `2` Centered strict | Pointer always centered. |
| | `3` Push | Zoom area moves when the pointer pushes an edge. |
| | `4` Disabled | Zoom area does not follow the pointer. |

## Loom behaviour

- `magnifier.scale-cursor true` (default): wraps the pointer in
  `RescaleRenderElement` around the magnifier pivot. Geometry maps the hotspot
  to `pivot + (pointer - pivot) * zoom`, the same result as KDE Scale.
- `magnifier.scale-cursor false`: pre-transforms the pointer position and draws
  it at native size. Equivalent to KDE Keep.
- `magnifier.track-cursor true` (default): lens pivot is the pointer, equivalent
  to KDE Proportional (without the edge clamping of Centered/Push).
- `magnifier.track-cursor false`: fixed lens with manual move actions, equivalent
  to KDE Disabled.
- Not implemented: Hide, Centered, Centered strict and Push tracking.

## Conclusion

The "large cursor" is KDE's default (`MousePointer=Scale`) and Loom already
matches it. A user who wants KDE's Keep sets `scale-cursor false`; who wants
KDE's default tracking keeps `track-cursor true`. The user configuration in the
live session used `track-cursor false` + `scale-cursor true`, i.e. KDE Disabled
tracking with Scale cursor, which is not KDE's default and explains the
uncomfortable fixed lens with a large pointer.
