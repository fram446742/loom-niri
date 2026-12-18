### Overview

<sup>Since: 26.04</sup>

You can apply background effects to windows and layer-shell surfaces.
These include blur, xray, saturation, and noise.
They can be enabled in the `background-effect {}` section of [window](./Configuration:-Window-Rules.md#background-effect) or [layer](./Configuration:-Layer-Rules.md#background-effect) rules.

![Screenshot with blur](./img/blur.png)

The window needs to be semitransparent for you to see the background effect (otherwise it's fully covered by the opaque window).
Focus ring and border can also cover the background effect, see [this FAQ entry](./FAQ.md) for how to change this.

### Blur

Windows and layer surfaces can request their background to be blurred via the [`ext-background-effect` protocol](https://wayland.app/protocols/ext-background-effect-v1).
In this case, the application will usually offer some "background blur" setting that you'll need to enable in its configuration.

You can also enable blur on the niri side with the `blur true` background effect window rule:

```kdl
// Enable blur behind the Alacritty terminal.
window-rule {
    match app-id="^Alacritty$"

    background-effect {
        blur true
    }
}

// Enable blur behind the fuzzel launcher.
layer-rule {
    match namespace="^launcher$"

    background-effect {
        blur true
    }
}
```

Blur enabled via the window rule will follow the window corner radius set via [`geometry-corner-radius`](./Configuration:-Window-Rules.md#geometry-corner-radius).
On the other hand, blur enabled through `ext-background-effect` will exactly follow the shape requested by the window.
If the window or layer has clientside rounded corners or other complex shape, it should set a corresponding blur shape through `ext-background-effect`, then it will get correctly shaped background blur without any manual niri configuration.

Windows can also blur their pop-up menus using `ext-background-effect`.
On the niri side, you can do it with a `popups` block inside [`window-rule`](./Configuration:-Window-Rules.md#popups) and [`layer-rule`](./Configuration:-Layer-Rules.md#popups).
See those wiki pages for examples and limitations.

Global blur settings are configured in the [`blur {}` config section](./Configuration:-Miscellaneous.md#blur) and apply to all background blur.

#### Alpha masking

By default the blur covers the surface's whole shape.
Use `background-effect { ignore-opacity 0.45 }` to clip the blurred backdrop wherever the surface's own pixels have alpha at or below that threshold (a number from `0.0` to `1.0`, or `true` for fully transparent pixels only).
This is useful for clients that draw irregular shapes but do not request a precise `ext-background-effect` region.

#### Throttling non-xray blur

Non-xray blur is normally recaptured whenever content below the surface is damaged.
`background-effect { draw-interval 150 }` (or globally [`blur { draw-interval 150 }`](./Configuration:-Miscellaneous.md#draw-interval)) limits redraws to at most once per interval and reuses the previous blurred backdrop in between.
It has no effect on xray blur, whose buffer is baked when its sources change.

### Xray

Xray makes the window background "see through" to your wallpaper, ignoring any other windows below.
You can enable it with `xray true` background effect [window](./Configuration:-Window-Rules.md#background-effect) or [layer](./Configuration:-Layer-Rules.md#background-effect) rule.

Xray is automatically enabled by default if any other background effect (like blur) is active.
This is because it's much more efficient: with xray active, niri only needs to blur the background once, and then can reuse this blurred version with no extra work (since the wallpaper changes very rarely).

If you have an animated wallpaper, xray will still have to recompute blur every frame, but that happens once and shared among all windows, rather than recomputed separately for each window.

#### Non-xray effects (experimental)

You can disable xray with `xray false` background effect window rule.
This gives you the normal kind of blur where everything below a window is blurred.
Keep in mind that non-xray blur and other non-xray effects are more expensive as niri has to recompute them any time you move the window, or the contents underneath change.

> [!WARNING]
> Non-xray effects are currently experimental because they have some known limitations.
>
> - They disappear during window open/close animations and while dragging a tiled window.
> Fixing this requires a refactor to the niri rendering code to defer offscreen rendering, and possibly other refactors.

### Liquid glass

Liquid glass is an optional background-effect style that refracts and lights the backdrop like a curved glass sheet.
Add a `liquid-glass {}` block inside `background-effect` in a [window](./Configuration:-Window-Rules.md#background-effect) or [layer](./Configuration:-Layer-Rules.md#background-effect) rule:

```kdl
window-rule {
    match app-id="^Alacritty$"

    background-effect {
        liquid-glass {
            refraction-strength 1.0
            lens-distortion 0.5
        }
    }
}
```

Every field is optional; omitted ones keep their defaults.
The block accepts `refraction-strength`, `power-factor`, `refraction-a`, `refraction-b`, `refraction-c`, `refraction-d`, `refraction-power`, `glow-weight`, `glow-bias`, `glow-edge0`, `glow-edge1`, `edge-lighting`, `fringing`, `refraction-dilute`, `dilute-strength`, `dilute-fringing`, `physical-refraction`, `lens-distortion`, `brightness`, `contrast`, `saturation`, `vibrancy`, `adaptive-dim`, `adaptive-boost`, `edge-thickness` and `edge-padding`.

### Wallpaper scenes

The `loom-wallpaper` companion stores a scene's images and playlists per target: `workspace:<name>`, `output:<connector>`, `output:<connector>/workspace:<name>`, or `default` (a bare key is a legacy workspace key).
An output's active workspace resolves the first matching time rule, then the most specific image target, the same priority for a target playlist, the legacy scene playlist, a random scene image, and finally the scene `default`.

`loom-wallpaper scene set <scene> <target> <image>` and `scene unset <scene> <target>` edit target images; `scene playlist <scene> [--for <target>] add|remove|move|list|interval|shuffle|clear` edits playlists (`--for` comes before the verb; without it the legacy playlist is edited).

In `loom-settings`, the Wallpaper page's Assignment group has "Same for every workspace" and "Same for every monitor" switches: both on edits one shared target, one on edits per workspace or per monitor, both off edits each workspace/monitor pair.
Picking one image sets the target image; picking several fills its playlist.
Every edit stays in a draft until **Save draft**; **Revert** reloads the scene and discards it.

### Implementation notes

The `ext-background-effect` protocol supports any wl_surface.
We currently implement it only for toplevels, layer surfaces, and pop-ups, which should cover the vast majority of what's actually used by applications.

For pop-ups, effects default to *non-xray* because pop-ups generally appear on top of windows.

In particular, the following surface types don't support `ext-background-effect`.
They can be implemented as the need arises.

- Subsurfaces. Would require implementing `clip-to-geometry` support for background effects.
- Lock surfaces. Not useful as it would just show our red locked session background.
- Cursor and drag-and-drop icon.
The main challenge here will be screencasts where the cursor is rendered separately.
This is problematic because non-xray effects require rendering the whole scene in one go rather than separately.
