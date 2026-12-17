# Wallpaper scene editor

**Date:** 2026-12-11
**Status:** Design (user opted out of the question loop; calls are mine)

## Intent

The Wallpaper page in `loom-settings` has several independent scene selectors, a flat
editor that applies each field immediately, index-based entry rows for playlists
and time rules, and a single-file picker. The `loom-wallpaper` store resolves
images by workspace only, so a playlist or image per monitor is impossible.
This design gives the page one scene selection, an explicit draft with
Save/Revert, list-based editing, multi-image picking, and per-workspace and
per-monitor targets in the store.

## Goals

- One scene selector shared by every group on the page; explicit scene actions
  (New, Duplicate, Rename, Delete).
- The editor works on a draft: Save writes through the owning CLI, Revert
  reloads. Nothing is written per keystroke.
- Playlist images and time rules are lists with add/remove/move buttons.
- The image picker accepts several files: one image sets the target image,
  several become that target's playlist.
- Targets: per workspace, per monitor, or a single shared value. Two toggles
  ("same for every workspace", "same for every monitor") decide which target
  level is written and hide the selectors that no longer apply.
- `loom-wallpaper` resolves an image or playlist per target.

## Non-goals

- A new wallpaper backend or HDR changes.
- Editing scene fields the CLI does not expose.
- Rewriting `loom-sidepanels`.

## Constraints

- The tool owns its config: the GUI writes only through `loom-wallpaper` CLI/JSON.
- Existing scene files keep working (bare workspace keys, the scene-level playlist).
- The GUI keeps its byte-preserving/safe-action model for other apps' configs.

## Store model (loom-wallpaper)

`Scene` keeps `wallpapers: BTreeMap<String, String>` and the legacy
`playlist: Option<Playlist>`, and gains
`playlists: BTreeMap<String, Playlist>` (serde default, skipped when empty).

Target keys, shared by both maps:

- `workspace:<name>` - one workspace.
- `output:<connector>` - one monitor.
- `output:<connector>/workspace:<name>` - one workspace on one monitor.
- `default` - everything.
- A bare key (no prefix) means `workspace:<key>` for backward compatibility.

Resolution in `resolve_at` (extended with the output name):

1. time rule;
2. image: combined key > workspace key > output key > `default`;
3. playlist: the most specific key present in `playlists` with the same priority,
   then the legacy scene `playlist`;
4. random image;
5. scene `default`.

## GUI design (loom-settings Wallpaper page)

- Header: one `AdwComboRow` "Scene" + a menu button with New / Duplicate / Rename /
  Delete. Every group below reads that selection.
- "Assignment" group: two `AdwSwitchRow`s (Same for every workspace, Same for
  every monitor), then either one image/playlist row (both on), one row per
  workspace (monitors shared), one row per monitor (workspaces shared), or one
  row per workspace/monitor pair. Each row has a thumbnail/name, a Pick button
  (multi-select) and a Clear button.
- "Playlist" group for the selected target: a list of images with add/remove/move
  and interval/shuffle rows.
- "Time rules" group: a list of start/end/image rows with add/remove.
- "Appearance" group: fit, backdrop, transition, easing, random.
- Footer: Save (applies the draft through the CLI) and Revert, with a toast
  summary and a per-step error list.

## CLI additions (loom-wallpaper)

- `scene playlist <scene> [--for <target>] add|remove|list|interval|shuffle`
  (without `--for` it edits the legacy scene playlist).
- `scene show <scene>` includes `wallpapers` and `playlists` keyed by target.

## Testing

- Store: resolution priority for every target combination, legacy keys and
  playlist fallback, serde round-trip with and without the new map.
- CLI: `--for` on each playlist verb, JSON output.
- Settings: integration tests with captured JSON fixtures; a widget test for
  the shared selector and the toggles hiding rows.
- Manual parity check against the user's real scene file.
