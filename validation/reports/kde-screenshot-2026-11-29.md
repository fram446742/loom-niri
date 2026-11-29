# KDE screenshot interfaces — live protocol check, 2026-11-29

Live Loom session (PID 6551, AUR `1ed3751a`). Read-only D-Bus calls; the only
side effects were a screenshot file and a temp fd, both removed after
inspection.

## Bus names

```
org.kde.KWin               loom-niri
org.kde.KWin.ScreenShot2   loom-niri
org.kde.kwin.ColorPicker   loom-niri
```

## `org.kde.KWin.Screenshot` (old API)

`busctl --user call org.kde.KWin /Screenshot org.kde.kwin.Screenshot
screenshotFullscreen b false` returned
`/home/franc/Pictures/Screenshots/Screenshot from 2026-11-29 21-06-41.png`.

The file was a valid PNG, **3840x2160, 8-bit RGBA, 725,671 bytes**, matching the
scale-1.5 logical output. Removed after verification.

## `org.kde.KWin.ScreenShot2` (fd API)

`gdbus call ... ScreenShot2.CaptureActiveScreen '{}' <fd>` wrote a raw image and
returned:

```json
{"type":"raw","screen":"DP-1","width":3840,"height":2160,
 "stride":15360,"scale":1.5,"format":17}
```

Final fd size **33,177,600 = 3840 × 4 × 2160** bytes (an early `ls` showed a
partial size while the write was still in flight). Temp directory removed.

## Status

Both KDE screenshot interfaces answer with correct geometry and a complete
frame on the live session. This is protocol-level A13 evidence without
Spectacle; the Spectacle UI flow (its own option dict and image decoding) remains
untested, and `org.kde.kwin.ColorPicker.pick()` is interactive (needs a click),
so it was only introspected.
