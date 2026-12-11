# Sticky windows in the overviews

**Date:** 2026-12-11
**Status:** Design for approval

## Intent

Sticky windows currently render above the workspaces with their raw floating
size and position, and they are absent from the grid overview. Both overviews
should present them deliberately: a normalized, scrollable strip by default in
the overview, an optional strip in the grid overview (cells otherwise), and a
reorderable order that the user can drive from the keyboard/pointer and from
config. All options are mirrored in KDL, IPC where they are dynamic, and the
settings GUI.

## Goals

- Grid overview counts sticky windows as cells by default (Mission
  Control-like), with a config override to show the strip instead.
- Normal overview shows sticky windows in a top strip: common row height
  (percent or px), aspect ratio preserved, horizontal scroll when they do not
  fit, deterministic order.
- Order modes: `recent` (last used first, default), `newest-first`,
  `oldest-first`, `custom`.
- `custom` starts from `custom-order` in config and can be reordered by
  dragging; a drag in another mode switches to `custom` at runtime (kept until
  restart, never written back to config).
- With the strip disabled in the normal overview, sticky windows keep the
  current floating behaviour, but can be dragged only inside the focus
  rectangle: no workspace up/down moves.
- Every option exists in `niri-config`, `niri-ipc` where it is dynamic, and
  `loom-settings`.

## Non-goals

- Animations of the strip (deferred).
- A vertical strip or per-monitor strip configuration.
- Making better-nsticky/sticky matching part of the compositor: only the
  ordering patterns reuse its syntax.

## Constraints

- The strip is per monitor; sticky windows belong to the monitor, not a
  workspace (`Monitor.sticky`, `src/layout/monitor.rs:76`).
- Grid cells are built per workspace (`src/layout/grid_overview.rs`); sticky
  windows need a deliberate insertion point.
- Config merge rules: repeated `animations`-style blocks merge; a `match`
  child is repeatable and ordered.
- Pattern fields mirror better-nsticky: `app-id` (one or a list), `title`
  (regex), `exclude-title`, `floating`, `output`.

## Design

### Config

```kdl
overview {
    sticky-strip {
        // off           // disable the strip (the normal overview enables it by default)
        height "15%"      // percentage of the working area, or px
        placement "reserve" // reserve | overlay (default reserve)
        order "recent"    // recent | newest-first | oldest-first | custom
        custom-order {
            match app-id="zen" title="(?i)picture-in-picture"
            match app-id="mpv" floating=true
            match app-id="gnome-calculator,qalculate-gtk"
        }
    }
}

grid-overview {
    sticky-strip {
        // on            // enable the strip (the grid overview disables it by default)
        height "15%"
        placement "overlay" // default overlay
        order "recent"
        custom-order { }
    }
}
```

- `off` disables a strip and `on` enables it; both default to off, so each
  block keeps its own default (normal overview enabled, grid overview
  disabled).
- `height` accepts `"15%"` or `"120"` (logical px); out of range is a config
  error.
- `app-id` accepts one app id or a comma-separated list (KDL has no list
  literal).
- `title` and `exclude-title` are regexes, validated when the config is
  parsed.
- `custom-order` entries are positional: the first matching entry wins, the
  windows in a group keep the default order, unmatched windows go last.
- Unknown pattern fields are config errors (knuffel).

### Overview behaviour

- Strip enabled (normal overview default): one row at the top of the working
  area. Every tile has the configured height, width = height * window aspect,
  a fixed gap; the row is clipped and scrolls horizontally with the pointer
  wheel over it. Tiles are focusable and clickable like today.
- Strip disabled (normal overview): today's floating space, but a sticky drag
  is clamped to the focus rectangle; workspace switch gestures still move the
  view, never the sticky window.
- Grid overview with the strip disabled: sticky windows become grid cells in
  the focused workspace's grid, appended after its windows, using the standard
  cell size (not their floating size). They participate in focus and click.
  (Call: showing them once, in the focused workspace, avoids duplicating the
  same window in every workspace row.)
- Grid overview with the strip enabled: the same strip as the normal overview.

### Dragging and order

- In the strip, dragging a tile reorders it. The move switches the order to
  `custom` for the session, seeded with the order currently displayed.
- The runtime order is not persisted; a restart returns to the configured one.
- In `custom`, config order applies first, then manual moves.

### IPC and GUI

- IPC actions (runtime overrides): `toggle-sticky-strip` and
  `cycle-sticky-strip-order` in `niri-ipc`, handled like the HDR runtime
  override.
- `loom-settings`: catalog rows for `enable`, `height`, `order` in both blocks,
  plus a list editor for `custom-order` entries (app-id, title, exclude-title,
  floating, output).

## Testing

- Unit tests in `niri-config` for parsing/merging both blocks and `%`/px heights.
- Layout tests: strip geometry (height, aspect, gap, clipping, scroll), order
  modes, drag → custom, grid cells when disabled, drag clamp when the strip is
  off.
- IPC round-trip tests for the two actions.
- Settings catalog and coverage tests for the new rows.

## Builder-check resolutions (my calls)

- **IPC scope:** two bindable actions, `toggle-sticky-strip` (normal overview)
  and `toggle-grid-sticky-strip` (grid overview), acting on the focused
  monitor. The runtime override is transient like the HDR one: it survives
  until a config reload and is reported by the overview state if that state
  exists.
- **Multiple monitors:** each monitor's sticky windows belong to its own grid,
  appended to that monitor's active workspace grid, and each monitor's strip
  shows only its own windows.
- **Runtime `custom`:** the first drag snapshots the displayed order into a
  concrete per-monitor window-id list. Later windows append in the default
  order, closed ids are dropped, and a restart or config reload resets it.
- **Focus rectangle:** the focused workspace's render rectangle on the
  monitor. The tile rectangle is clamped inside it (an oversized tile keeps
  its top-left inside), and a sticky window never leaves its monitor.
- **Height:** default `15%`; percentage is of the monitor's working-area
  height (not the grid's padded area); valid range 5-50% or 32-1024 px.
- **Order sources:** record a monotonic `sticky_since` when a window becomes
  sticky and its last focus time. `recent` = last focused first, `newest-first`
  = higher `sticky_since` first, `oldest-first` = the reverse. A never-focused
  window sorts by `sticky_since`.
- **Minimized / ignore-grid-overview:** minimized sticky windows appear in both
  the strip and the grid cells (the grid is the restore surface);
  `ignore-grid-overview` excludes them from the grid cells only.
- **Keyboard reordering:** pointer drag only in v1; no new bindable reorder
  actions.
- **`floating` pattern:** accepted for parity with better-nsticky and
  documented as always true for sticky windows.
- **`custom-order` merge:** repeated blocks append their `match` entries in
  order; an empty block is a no-op.
- **Strip constants:** 8 px gap, 8 px outer padding, scroll step of 60 px per
  wheel notch.

- **Placement:** `placement "reserve" | "overlay"` in both blocks. Default
  `reserve` for the normal overview and `overlay` for the grid overview.
  `reserve` shrinks and recentres the workspace/grid area; `overlay` draws the
  strip above it.

## What is left to the builder

- Where `custom-order` matching lives (a shared matcher with the window-rule
  code if it fits).
- The GUI list-editor widget details.
