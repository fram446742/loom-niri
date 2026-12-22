### Overview

<sup>Since: 25.05</sup>

The Overview is a zoomed-out view of your workspaces and windows.
It lets you see what's going on at a glance, navigate, and drag windows around.

<video controls src="https://github.com/user-attachments/assets/379a5d1f-acdb-4c11-b36c-e85fd91f0995">

https://github.com/user-attachments/assets/379a5d1f-acdb-4c11-b36c-e85fd91f0995

</video>

Open it with the `toggle-overview` bind or via the top-left hot corner.
(In this fork, the touchpad four-finger swipe opens the [grid overview](./Grid-Overview.md) instead.)
The bottom-left hot corner opens the grid overview by default.
While in the overview, all keyboard shortcuts keep working, while pointing devices get easier:

- Mouse: left click and drag windows to move them, right click and drag to scroll windows along the main axis, scroll to switch workspaces or columns depending on the main axis (no holding Mod required; hold <kbd>Shift</kbd> to flip the default wheel behavior on devices without horizontal scrolling).
- Touchpad: two-finger scrolling that matches the normal three-finger gestures.
- Touchscreen: one-finger scrolling, or one-finger long press to move a window.

> [!TIP]
> The overview needs to draw a background under every workspace.
> So, layer-shell surfaces work this way: the *background* and *bottom* layers zoom out together with the workspaces, while the *top* and *overlay* layers remain on top of the overview.
>
> Put your bar on the *top* layer.

Drag-and-drop will scroll the workspaces along the overview strip, and will activate a workspace when holding it for a moment.
Combined with the hot corner, this lets you do a mouse-only DnD across workspaces.

<video controls src="https://github.com/user-attachments/assets/5f09c5b7-ff40-462b-8b9c-f1b8073a2cbb">

https://github.com/user-attachments/assets/5f09c5b7-ff40-462b-8b9c-f1b8073a2cbb

</video>

You can also drag-and-drop a window to a new workspace above, below, or between existing workspaces.

<video controls src="https://github.com/user-attachments/assets/b76d5349-aa20-4889-ab90-0a51554c789d">

https://github.com/user-attachments/assets/b76d5349-aa20-4889-ab90-0a51554c789d

</video>

### Sticky windows

[Sticky windows](./Floating-Windows.md) are floating windows that stay visible across every workspace on their monitor.
The overview shows them in a strip along the top of the working area, so you can see and reach them without switching workspaces.
The strip is on by default in the overview.

Every tile in the strip is as tall as the strip, keeps the window's aspect ratio, and the tiles are 8 logical pixels apart with 8 pixels of padding at the edges.
When the tiles don't fit, the row is clipped and scrolls horizontally with the pointer wheel over it (60 pixels per notch).
The tiles take focus and clicks like any other window in the overview.

The order of the tiles is set by `order`:

- `recent` (default): the last focused window first. A window that was never focused sorts after the focused ones, by when it became sticky, most recent first.
- `newest-first`: the most recently made sticky first.
- `oldest-first`: the least recently made sticky first.
- `custom`: the windows matched by `custom-order` first, in config order, then the rest in the default order; manual moves apply on top.

Drag a tile to reorder it.
The first drag switches the order to `custom` for the session, seeded with the order currently shown; later windows append in the default order, and closed ones are dropped.
The runtime order is never written to config: a restart or a config reload returns to the configured order.

With the strip disabled, sticky windows keep the floating presentation over the workspaces, but a drag is clamped to the focus rectangle, so a sticky window can't be moved to another workspace; workspace-switching gestures still move the view, never the window.

```kdl
overview {
    sticky-strip {
        // off           // hide the strip (it is on by default here)
        height "15%"      // percentage of the working area, or logical pixels
        placement "reserve" // reserve | overlay (default reserve)
        order "recent"    // recent | newest-first | oldest-first | custom
        custom-order {
            match app-id="zen" title="(?i)picture-in-picture"
            match app-id="mpv" floating=true
            match app-id="gnome-calculator,qalculate-gtk"
        }
    }
}
```

`height` is a percentage of the working area or a logical pixel value; it defaults to `15%` and must be between 5% and 50%, or between 32 and 1024 pixels.
`placement` picks whether the strip reserves space (`reserve`, the default in the overview: the workspaces shrink and recenter below it) or draws over them (`overlay`).
`off` and `on` toggle the strip; without either, the block keeps its default.

Each `match` entry in `custom-order` takes `app-id` (one app id or a comma-separated list), `title` and `exclude-title` (regular expressions), `floating`, and `output`.
A `match` with no properties matches every window: each absent property is a wildcard, so an empty `match` is the natural match-all and is kept as documented behaviour.
Entries are positional: the first matching entry wins, windows in a group keep their default order, and unmatched windows go last.
Because the first match wins, an empty `match` placed first takes every window and the entries after it get nothing.
`floating` is accepted for parity with better-nsticky, but a sticky window always is floating.
Invalid regexes and unknown match fields are config errors.

The [grid overview](./Grid-Overview.md) has its own `grid-overview { sticky-strip { ... } }` block with different defaults: the strip is off there, and its placement defaults to `overlay`.

The strip can also be driven at runtime: `toggle-sticky-strip` toggles the overview's strip, `toggle-grid-sticky-strip` toggles the grid overview's, and `cycle-sticky-strip-order` cycles `recent` → `newest-first` → `oldest-first` → `custom` → `recent`.
Runtime changes last until a config reload.

### Configuration

See the full documentation for the `overview {}` section [here](./Configuration:-Miscellaneous.md#overview).

You can set the zoom-out level like this:

```kdl
// Make workspaces four times smaller than normal in the overview.
overview {
    zoom 0.25
}
```

### Dynamic Zoom

You can dynamically adjust the zoom level while in the overview by cycling through preset values.
This lets you zoom in to focus on specific workspaces, or zoom out to get a broader view.

The zoom actions can also automatically open and close the overview:
`overview-zoom-out` and `overview-zoom-cycle` will auto-open the overview if it is closed, and `overview-zoom-in` will auto-close the overview when zoomed in past the highest preset.
This means you only need two binds (zoom-in and zoom-out) to fully control overview and zoom.

Zoom changes are animated smoothly and reset to the config default when the overview closes.
You can configure the animation in the [`animations` section](./Configuration:-Animations.md#overview-zoom).

```kdl
overview {
    zoom 0.5

    // Optional: preset levels for cycling
    zoom-presets 0.5 0.25 0.1
}

binds {
    // Scroll to zoom in/out — also opens/closes the overview
    Mod+WheelScrollUp   cooldown-ms=150 { overview-zoom-in; }
    Mod+WheelScrollDown cooldown-ms=150 { overview-zoom-out; }
}
```

To change the color behind the workspaces, use the `backdrop-color` setting:

```kdl
// Make the backdrop light.
overview {
    backdrop-color "#777777"
}
```

You can also disable the hot corner:

```kdl
// Disable the hot corners.
gestures {
    hot-corners {
        off
    }
}
```

### Backdrop customization

Apart from setting a custom backdrop color like described above, you can also put a layer-shell wallpaper into the backdrop with a [layer rule](./Configuration:-Layer-Rules.md#place-within-backdrop), for example:

```kdl
// Put swaybg inside the overview backdrop.
layer-rule {
    match namespace="^wallpaper$"
    place-within-backdrop true
}
```

This will only work for *background* layer surfaces that ignore exclusive zones (typical for wallpaper tools).

You can run two different wallpaper tools (like swaybg and awww), one for the backdrop and one for the normal workspace background.
This way you could set the backdrop one to a blurred version of the wallpaper for a nice effect.

You can also combine this with a transparent background color if you don't like the wallpaper moving together with workspaces:

```kdl
// Make the wallpaper stationary, rather than moving with workspaces.
layer-rule {
    // This is for swaybg; change for other wallpaper tools.
    // Find the right namespace by running niri msg layers.
    match namespace="^wallpaper$"
    place-within-backdrop true
}

// Set transparent workspace background color.
layout {
    background-color "transparent"
}

// Optionally, disable the workspace shadows in the overview.
overview {
    workspace-shadow {
        off
    }
}
```
