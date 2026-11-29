# Live runtime evidence: renderer, explicit sync, hotplug recovery — 2026-11-29

Machine A live Loom session (`PID 6551`, AUR `1ed3751a`), read from its journal
with `journalctl --user -t loom-niri`. No display state was changed.

## Renderer and explicit sync (startup, 17:38:49)

```
INFO  niri::render_helpers::vulkan: Vulkan renderer available on 2 device(s):
      AMD Radeon RX 9070 XT (RADV GFX1201),
      AMD Ryzen 9 9950X3D 16-Core Processor (RADV RAPHAEL_MENDOCINO)
DEBUG niri::render_helpers::vulkan: renderer plan: preference=auto,
      path=EglGles, render-tree-vulkan=true
DEBUG niri::niri: explicit sync enabled for primary gpu
```

So the live path is GLES scanout with the Vulkan render tree enabled, and the
compositor reports explicit sync enabled on the primary GPU. This is
configuration/activation evidence (A4/A6), not presentation evidence.

## Hotplug recovery observed in the live session

Two full DP-1 disconnect/reconnect cycles occurred without any operator action:

| Cycle | Disconnect | Reconnect | Recovery |
|---|---|---|---|
| 17:23:28 | `disconnecting connector: "DP-1"` | 17:23:29.69 | mode 3840x2160@160 picked, HDR caps + 10-bit formats retained, DRM compositor recreated, output placed, `updated HDR signalling … hdr=true` |
| 19:53:19 | same | 19:53:20.82 | same |

A third cycle appears on 2026-11-28 at 14:55. The compositor PID never changed,
no client reconnect was needed, and HDR stayed signalled after each recovery.

During the teardown of both cycles the journal logs one
`ERROR niri::backend::tty: missing surface in vblank callback for crtc` — the
upstream race guard for a vblank arriving after the CRTC surface was dropped.
It is transient, the backend returns immediately, and the session recovered; it
is recorded here as log noise, not a functional failure.

Trigger unknown: the drops happened while the session was idle from the agent's
side; they were not produced by a controlled cable action. Controlled unplug and
suspend/resume therefore remain in the unverified register.

## Limits

- No KMS plane/format details were captured (no DRM master access).
- No presentation timing, tearing or physical PQ evidence.
