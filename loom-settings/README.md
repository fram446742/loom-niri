# loom-settings

> Part of [Loom](https://github.com/fram446742/loom).

A GTK4/libadwaita control center and a scriptable CLI for niri's KDL config.
It is its own Cargo workspace with its own lockfile and build.

## Why it edits text

Most config GUIs re-serialize the file, which drops comments, ordering and
hand-written structure. `loom-settings` scans the existing text, records where
each node lives, and rewrites only the bytes it changes. Comments, blank lines,
indentation, ordering, line endings (LF/CRLF) and unrelated settings stay
identical, so the config remains reviewable and versionable.

## Coverage

The catalog covers every configuration field the niri parser accepts, not a
hand-picked subset. Paths are shown relative to the config root; output,
workspace and shader-preset settings are generated once per
`output "<name>"`, `workspace "<name>"` or `preset "<name>"` block found in the
file. The checked-in reference config (`tests/fixtures/niri-maximal.kdl`)
exercises each module, and `tests/reference_coverage.rs` fails when any path in
it does not resolve to a catalog entry or does not round-trip.

The catalog pages are split into tabs (see [Pages](#pages)):

| Page | Tabs |
| --- | --- |
| Compositor | Layout, Input, Outputs, Animations, Misc |
| Shaders | Global, Region, Decoration, Outputs, Presets |
| Workspaces | Appearance, Bindings |

| Section | Keys |
| --- | --- |
| Layout | `gaps`, `main-axis`, `center-focused-column`, `always-center-single-column`, `empty-workspace-above-first`, `focused-window-above-floating`, `default-column-display`, `background-color`, `fullscreen-backdrop-color`, `default-column-width`, `preset-column-widths`, `preset-window-heights` |
| Layout / Struts | `struts.left/right/top/bottom` |
| Layout / Focus ring | `off`, `on`, `width`, `active-color`, `inactive-color`, `urgent-color`, `active-gradient`, `inactive-gradient`, `urgent-gradient`, `rainbow-ripple` |
| Layout / Border | `off`, `on`, `width`, `active-color`, `inactive-color`, `urgent-color`, `active-gradient`, `inactive-gradient`, `urgent-gradient`, `rainbow-ripple` |
| Layout / Shadow | `off`, `on`, `softness`, `spread`, `offset`, `color`, `inactive-color`, `draw-behind-window` |
| Layout / Insert hint | `off`, `on`, `color`, `gradient` |
| Layout / Tab indicator | `off`, `on`, `hide-when-single-tab`, `place-within-column`, `hide-titles`, `title-font-size`, `gap`, `width`, `length`, `position`, `gaps-between-tabs`, `corner-radius`, `active-color`, `inactive-color`, `urgent-color`, `active-gradient`, `inactive-gradient`, `urgent-gradient` |
| Input / Keyboard | `repeat-delay`, `repeat-rate`, `track-layout`, `numlock`, `xkb.layout/variant/options/model/rules/file`; every named `keyboard "<device>"` block gets its own row set, and the unnamed block is the global one |
| Input / Touchpad | `off`, `tap`, `dwt`, `dwtp`, `drag`, `drag-lock`, `natural-scroll`, `accel-speed`, `accel-profile`, `scroll-method`, `scroll-button`, `scroll-button-lock`, `tap-button-map`, `click-method`, `left-handed`, `disabled-on-external-mouse`, `middle-emulation`, `pinch-sensitivity`, `scroll-factor` |
| Input / Mouse | `off`, `natural-scroll`, `accel-speed`, `accel-profile`, `scroll-method`, `scroll-button`, `scroll-button-lock`, `left-handed`, `middle-emulation`, `scroll-factor` |
| Input / Trackpoint | `off`, `natural-scroll`, `accel-speed`, `accel-profile`, `scroll-method`, `scroll-button`, `scroll-button-lock`, `left-handed`, `middle-emulation` |
| Input / Trackball | `off`, `natural-scroll`, `accel-speed`, `accel-profile`, `scroll-method`, `scroll-button`, `scroll-button-lock`, `left-handed`, `middle-emulation` |
| Input / Touch | `off`, `calibration-matrix`, `map-to-output` |
| Input / Tablet | `off`, `map-to-output`, `map-to-focused-output`, `map-to-focused-window`, `left-handed`, `calibration-matrix` |
| Input / Global | `disable-power-key-handling`, `warp-mouse-to-focus`, `focus-follows-mouse`, `confine-mouse-to-fullscreen`, `workspace-auto-back-and-forth`, `mod-key`, `mod-key-nested` |
| Animations | `off`, `slowdown`, and for `window-open`, `window-close`, `window-resize`, `window-movement`, `workspace-switch`, `layer-open`, `layer-close`, `horizontal-view-movement`, `config-notification-open-close`, `exit-confirmation-open-close`, `screenshot-ui-open`, `screen-cast-picker-open-close`, `overview-open-close`, `overview-window-resize`, `grid-overview-open-close`, `focus-ring`, `magnifier`, `overview-zoom`, `recent-windows-close`, `cursor-enlarge`: `off`, `spring`, `duration-ms`, `curve`; `window-open`, `window-close` and `window-resize` also have `custom-shader.path` |
| Animations / Drag physics | `window-movement.drag-physics.enable/stiffness/coupling/damping/pointer-response/stiffness-gradient/lag-gradient/downward-pull/motion-gain/decay` |
| Gestures | `dnd-edge-view-scroll.trigger-width/delay-ms/max-speed`, `dnd-edge-workspace-switch.trigger-height/delay-ms/max-speed` |
| Gestures / Hot corners | `hot-corners.off/top-left/top-right/bottom-left/bottom-right` |
| Overview | `zoom`, `backdrop-color`, `workspace-shadow.*`, `focus-ring.*` (the same shape as the global focus ring), `shadow.*`, `zoom-presets`, `consolidated-carousel.reveal-zoom/assembled-zoom` |
| Grid overview | `gap`, `padding`, `min-scale`, `focus-ring-width`, `focus-ring-transition`, `focus-follows-mouse`, `grid-all-monitors`, `default-mod-action`, `minimized-highlight.off/on/color/urgent-color/padding/corner-radius/dim` |
| Cursor | `xcursor-theme`, `xcursor-size`, `hide-when-typing`, `hide-after-inactive-ms`, `shake-to-enlarge.off/on/zoom-factor/hold-duration-ms/threshold/grow/grow-speed` |
| Magnifier | `off`, `on`, `zoom-factor`, `track-cursor`, `scale-cursor`, `move-step` |
| Recent windows | `on`, `off`, `debounce-ms`, `open-delay-ms`, `highlight.active-color/urgent-color/padding/corner-radius`, `previews.max-height/max-scale` |
| Screen cast picker | `background-color`, `accent-color`, `text-color`, `accent-text-color`, `corner-radius` |
| Debug | `renderer`, `preview-render`, `dbus-interfaces-in-non-session-instances`, `wait-for-frame-completion-before-queueing`, `enable-overlay-planes`, `disable-cursor-plane`, `disable-cursor-plane-on-hdr`, `scanout-post-blend-encode`, `disable-direct-scanout`, `restrict-primary-scanout-to-matching-format`, `force-disable-connectors-on-resume`, `render-drm-device`, `ignore-drm-device`, `force-pipewire-invalid-modifier`, `disable-pipewire-dmabuf`, `emulate-zero-presentation-time`, `disable-resize-throttling`, `disable-transactions`, `keep-laptop-panel-on-when-lid-is-closed`, `disable-monitor-names`, `strict-new-window-focus-policy`, `honor-xdg-activation-with-invalid-serial`, `deactivate-unfocused-windows`, `skip-cursor-only-updates-during-vrr`, `disable-10bit-output`, `nested-show-host-cursor`, `force-tearing` |
| Xwayland satellite | `off`, `on`, `path` |
| Agent | `off`, `on`, `hide-seat-from` (deprecated, ignored) |
| Global shader | `global-shader.enable`, `source`, `path`, `mode`, `reads-cursor`, `cursor-radius`, `redraw`, pass chain |
| Region shader | `region-shader.geometry`, `output`, `source`, `path`, `mode`, pass chain |
| Decoration shader | `layout.focus-ring.shader.source/path/enable/animated/speed/padding/draw-inside/light` and the same keys for `layout.border.shader` |
| Outputs | `off`, `create-virtual`, `mode`, `modeline`, `scale`, `transform`, `position`, `variable-refresh-rate` (and `on-demand`), `allow-tearing`, `focus-at-startup`, `isolated`, `drm-lease`, `backdrop-color`, `background-color`, `max-bpc` (6/8/10/12/14/16), `hdr.mode`, `hdr.reference-luminance`, `hdr.peak-luminance` |
| Outputs / Hot corners | `hot-corners.off/top-left/top-right/bottom-left/bottom-right` |
| Outputs / Shader | per-output `shader.source`, `path`, `mode`, `preset`, pass chain |
| Outputs / Layout | every `Layout` key above under `output "<name>".layout.*`, including the focus-ring, border and shader settings |
| Workspaces | named `workspace "<name>"` blocks: `open-on-output`, `hidden`, plus add/remove of the block |
| Workspaces / Layout | every `Layout` key above except `insert-hint.*` and `empty-workspace-above-first`, under `workspace "<name>".layout.*` |
| Window shader presets | `window-shaders.preset "<name>".source/path/mode`, pass chain |
| Output shader presets | `output-shaders.preset "<name>".source/path/mode/preset`, pass chain |
| Clipboard | `disable-primary` |
| Miscellaneous | `prefer-no-csd`, `screenshot-path`, `hotkey-overlay.skip-at-startup`, `hotkey-overlay.hide-not-bound`, `config-notification.disable-failed` |

Values are checked against niri's own limits: `max-bpc` is a combo of 6, 8, 10,
12, 14 and 16, and border/focus-ring `width` accepts 0 to 65535 as a float or
an integer.

Lists and free-form blocks are edited outside the catalog:

| Editor | What it handles |
| --- | --- |
| Binds | list, add/replace, remove; multi-action binds and `repeat`, `cooldown-ms`, `allow-when-locked`, `allow-inhibiting`, `hotkey-overlay-title` |
| Window rules | list, add, remove (matches, excludes and raw property/nested-block lines) |
| Layer rules | list, add, remove |
| Startup | `spawn-at-startup` list (add/remove) |
| Environment | arbitrary `environment` variables, including `null` to unset |

Settings not modeled by the catalog can still be written with the CLI using
`--raw` (for a KDL fragment) or the default quoting rules.

## GUI

```sh
cargo build --features gui      # or just `cargo build` (gui is the default)
./target/debug/loom-settings
```

The window is a libadwaita control center: an `AdwApplicationWindow` with a
collapsible `AdwNavigationSplitView`, a `navigation-sidebar` page list, a header
bar with page-specific actions, toast feedback and a scrollable page per
section. Overview is a small dashboard (status cards plus grouped details);
Compositor and Displays use `AdwPreferencesPage` with grouped preference rows.
Light and dark follow the system through `AdwStyleManager`; the minimum window
is 760×540. `F1` opens About from any page, and the sidebar has a search field.
The version is shown at the bottom of the sidebar.

Preview and Save only appear on Compositor, Shaders, Workspaces and Displays,
the pages that edit the KDL file in place. Every other page has explicit
actions on the page itself, so the header never offers a save that would do
nothing.

No screenshots are checked in (the widget tree is built at run time from the
catalog, so a bitmap would go stale). The layout is:

```
┌─────────────────────────────────────────────────────────────────────┐
│ Loom Settings                          Preview  Reload  [ Save ] │
├──────────────────┬──────────────────────────────────────────────────┤
│ Search pages     │ Compositor                                       │
│ ◉ Overview       │ Layout                                           │
│   Compositor     │  Gaps                    12                      │
│   Shaders        │  Center focused column   never                   │
│   Displays       │ Input                                            │
│   Sessions       │  Tap                     (switch)                │
│   Workspaces     │ Outputs                                          │
│   Wallpaper      │  eDP-1: Scale            1.50                    │
│   Audio          │ Binds (42)                                       │
│   Side panels    │  Mod+Return · spawn "foot"                       │
│   Automation     │                                                  │
│   Services       │                                                  │
│   About          │                                                  │
└──────────────────┴──────────────────────────────────────────────────┘
```

### Pages

| Page | What it controls |
| --- | --- |
| Overview | compositor version and renderer capability, output/HDR counts, validation result, saved profile/context/scene counts, portal and companion status, config path; quick actions to validate, open and reload the config |
| Compositor | the complete catalog in five tabs: Layout (including column widths), Input (including Binds), Outputs, Animations and Misc (Cursor, gestures, overview, grid overview, magnifier, recent windows, screen cast picker, debug, Xwayland satellite, agent, clipboard and miscellaneous, plus window/layer rules, Startup, Environment, the config viewer and legacy switches); every tab is searchable and Preview shows the unified diff, Save patches only changed lines |
| Shaders | catalog shader groups in five tabs: Global, Region, Decoration, Outputs and Presets (named window/output presets with add/remove, and the built-in preset list with copy-to-config), with search; Preview shows the unified diff, Save patches only changed lines |
| Displays | loom-monitor profile selection with preview/apply/restore/confirm/cancel, the drag-and-snap arrangement editor, per-output mirroring through `loom-monitor mirror set|clear`, Auto HDR per-app rules with pick/remove (`loomctl auto-hdr-pick --remove APP_ID`), runtime HDR through `niri msg`, and permanent HDR mode/reference luminance in the catalog |
| Sessions | context list with Explain/Activate (preview first), capture-current-as-context with confirmation, and loom-session history |
| Workspaces | Appearance tab: named `workspace` blocks with their `hidden` and `open-on-output` settings and layout overrides, plus add/remove; Bindings tab: a read-only runtime workspace list from `niri msg --json workspaces` |
| Wallpaper | active scene and backend; one scene selector (New/Duplicate/Rename/Delete); the draft editor with sharing switches, target rows, multi-image picking, playlist and time-rule lists and appearance; session bindings; preview/apply |
| Audio | backend status, per-sink/source volume and mute with preview/apply, default sink, routing rules and stream apply/restore |
| Side panels | config summary, validation, config path and open action, enable/reserve switches, named layouts with a read-only `--check` preview, and the full config editor in five tabs (Panels, Rows, Outputs, Profiles, Rules) plus Window stack, Layouts and Advanced (raw JSON); see [Side panels editor](#side-panels-editor) |
| Automation | companion daemon/status and registry, the Plugins group (list with enable/disable/reload and refresh), rules explain/apply, idle and rotation policy status plus enable/disable, window marks, run history, and a custom dry-run/apply action |
| Services | installed companion CLIs and versions, loom-portal unit and `portals.conf` selection hint, Noctalia plugin source status, and a copyable diagnostics report |
| About | versions, docs links, the editing/safety model, F1 and colour-scheme notes |

Tabs remember their last selection. For screenshots and integration runs,
`LOOM_SETTINGS_PAGE` selects a sidebar page by name (`overview`, `compositor`,
`shaders`, `displays`, `sessions`, `workspaces`, `wallpaper`, `audio`,
`sidepanels`, `automation`, `services`, `about`) and `LOOM_SETTINGS_TAB`
selects a tab by name: `layout`, `input`, `outputs`, `animations` or `misc` on
Compositor; `global`, `region`, `decoration`, `outputs` or `presets` on
Shaders; `appearance` or `bindings` on Workspaces; `panels`, `rows`, `outputs`,
`profiles`, `rules`, `stack`, `layouts` or `advanced` on Side panels. Each
stack applies the name only when it has a tab with that name and ignores it
otherwise. The old
Compositor tab names (`appearance`, `rules`, `theme`, `advanced`) are gone;
`appearance` now names the Workspaces tab.

### Dependencies

The `gui` feature links GTK 4 and libadwaita. The crate is `libadwaita 0.9.2`
with the `v1_5` and `gtk_v4_10` features; it targets a system libadwaita 1.10
(`pkg-config --modversion libadwaita-1`). `cargo build --no-default-features`
builds the CLI only and needs neither GUI library.

Values present in the config are loaded; changing a row and pressing **Save**
patches only those lines. **Preview** shows the diff without writing. **Reload**
asks before discarding unsaved edits (catalog rows, the wallpaper draft, the
sidepanels editors, palette rows and Advanced JSON buffers), then re-reads the
file, rebuilds every page, and reports structural/round-trip validation
errors. Companion pages use the same explicit split: their own dry run where
the CLI supports one, otherwise a confirmation dialog. Structured
changes go through each app's own CLI, while the Advanced JSON editors edit the
owning tool's state file directly (sidepanels config and layouts, monitor
profiles/rules, audio rules, session contexts, wallpaper scenes and companion
config): a save validates the syntax, keeps a timestamped backup and replaces
the file atomically, and the owning tool still validates its schema. No companion
config is rewritten silently; see
[Other apps (integrations)](#other-apps-integrations).

Config path: `$LOOM_SETTINGS_CONFIG`, then `$LOOM_NIRI_CONFIG`, then
`$NIRI_CONFIG`, then the first existing of
`$XDG_CONFIG_HOME/loom-niri/config.kdl` and `$XDG_CONFIG_HOME/niri/config.kdl`
(the same under `~/.config`; when neither exists, the `loom-niri` path is used).

Every save copies the previous file to `<name>.bak-<epoch>` (with a numeric
suffix if the same second is saved twice), writes through a temporary file, and
refuses to save a config that fails validation.

The Auto HDR actions write two files (the JSON state and the KDL include
generated from it) as one pair: both are staged first, each existing file gets
one timestamped backup, and a failed second rename restores the first, so the
pair is old-or-new and never mixed.

State files resolve `$XDG_STATE_HOME` only when it is set and non-empty, else
`$HOME/.local/state`, through the shared `loom-state` resolver that
`loom-sidepanels` and `loomctl` also use.

## CLI

```sh
# Read
loom-settingsctl list
loom-settingsctl get layout.gaps
loom-settingsctl get 'output "eDP-1".scale'
loom-settingsctl get layout.preset-column-widths

# Single values (--dry-run prints a diff and writes nothing)
loom-settingsctl set layout.gaps 24
loom-settingsctl set 'output "eDP-1".transform' 90
loom-settingsctl set 'output "eDP-1".position' 'x=1280 y=0' --raw
loom-settingsctl set prefer-no-csd true
loom-settingsctl set prefer-no-csd false        # removes the flag line
loom-settingsctl set layout.default-column-width 'proportion 0.5'
loom-settingsctl set layout.preset-column-widths 'proportion 0.5, fixed 640'
loom-settingsctl unset layout.struts.left
loom-settingsctl set layout.gaps 24 --dry-run

# Binds (add is also replace when the key already exists)
loom-settingsctl add-bind Mod+Return --action 'spawn "foot"'
loom-settingsctl add-bind Mod+T --action 'spawn "alacritty"' \
    --repeat=false --cooldown-ms 500 --allow-when-locked
loom-settingsctl add-bind Mod+G \
    --action focus-column-right --action consume-or-expel-window-left
loom-settingsctl remove-bind Mod+Return

# Rules (zero-based index for removal, in file order)
loom-settingsctl add-window-rule --match 'app-id="Alacritty"' \
    --property 'open-floating true'
loom-settingsctl add-window-rule --match 'title="Picture-in-Picture"' \
    --exclude 'app-id="keepassxc"' --property 'open-floating true'
loom-settingsctl remove-window-rule 0
loom-settingsctl add-layer-rule --match 'namespace="waybar"' \
    --property 'opacity 0.9'

# Startup and presets
loom-settingsctl add-startup waybar
loom-settingsctl remove-startup 0
loom-settingsctl add-preset-width 'proportion 0.25'
loom-settingsctl remove-preset-width 0

# Checks and snapshots
loom-settingsctl validate
loom-settingsctl diff          # print the config with catalog values re-applied
loom-settingsctl export > niri-model.json
loom-settingsctl import niri-model.json --dry-run
loom-settingsctl import niri-model.json
```

Every command accepts `--config PATH`, `--dry-run` and `--raw`. Mutations print
deterministic JSON containing `changed`, `dry_run`, the patched `text`, the
backup path (or `null`) and a unified `diff`.

Bash, fish and zsh completions for `loom-settingsctl` are generated from
`packaging/completions/specs/loom-settingsctl.json`; add a command or option
there and regenerate with `--bin loom-settingsctl` (see
[Shell completions](../docs/PACKAGING.md#shell-completions)).

`validate` exits non-zero when the KDL is malformed (unclosed block, unexpected
`}`, unterminated string or block comment) or when a catalog value would not
round-trip byte-for-byte.

## JSON model (`export`/`import`)

`export` prints a snapshot; `import` applies it and replaces the managed lists
(binds, window rules, layer rules, startup commands) with the model's lists.
Settings are applied through the text-preserving patcher, and environment
entries are set one by one.

```json
{
  "version": 1,
  "settings": [
    { "path": "layout.gaps", "value": "16", "flag": false, "raw": false },
    { "path": "prefer-no-csd", "value": "true", "flag": true, "raw": false },
    { "path": "output \"eDP-1\".position", "value": "x=1280 y=0", "flag": false, "raw": true }
  ],
  "binds": [
    {
      "key": "Mod+Return",
      "actions": ["spawn \"foot\""],
      "repeat": false,
      "cooldown_ms": 500
    }
  ],
  "window_rules": [
    { "lines": ["match app-id=\"Alacritty\"", "open-floating true"] }
  ],
  "layer_rules": [
    { "lines": ["match namespace=\"waybar\"", "opacity 0.9"] }
  ],
  "spawn_at_startup": [["waybar"]],
  "environment": { "QT_QPA_PLATFORM": "wayland", "DISPLAY": null }
}
```

`version` must be `1` (or lower). `import -` reads the model from stdin.
`--dry-run` previews the diff without writing anything. A flag with properties
(for example `variable-refresh-rate on-demand=true`) is stored with `flag` and
`raw` both true and its property text as `value`, so import preserves it.

## Other apps (integrations)

`loom-settings` is also the unified frontend for the companion apps, but it
never owns their data. It reads each app's JSON output or config file, shows it
in the GTK window, and shells out to the app's own CLI for changes (except
`loom-sidepanels`, whose own JSON config the Side panels page edits in place).
No companion settings are copied into niri's config.

| App | Read | Safe actions |
| --- | --- | --- |
| `niri` | `msg --json version`, `capabilities`, `outputs` | runtime HDR mode; reload config |
| `loom-monitor` | `list`/`show` profiles, `position` geometry | dry-run preview, apply, restore, confirm/cancel a pending apply; mirror set/clear; drag/reposition the arrangement editor and apply it |
| `loom-session` | `list`/`show` contexts (workspaces, windows, outputs), `history list` | `explain` preview, restore/activate, explicit capture |
| `loom-wallpaper` | `status` (active scene, scenes, backend), `scene list` and `scene show` (target images/playlists) | use a scene; edit a target's image or playlist from the Wallpaper draft; dry-run and real apply |
| `loom-audio` | `status`, `sinks`, `sources`, `rules` | set the default sink; mixer volume/mute with preview/apply; dry-run and real apply/restore |
| `loom-sidepanels` | `config.json` (`--config`, `$XDG_CONFIG_HOME`), named layouts, session state | `--validate`, read-only `--check --profile <layout>`, open in `$VISUAL`/`$EDITOR`, and edit the config in the [Panels, Rows, Outputs, Profiles and Rules tabs](#side-panels-editor) (atomic, backed up) |
| `loom-companion` | `loom-companion describe`/`status`/`list`/`history`, `explain rules|windows`, `call idle|rotate status`, `call marks list`, `call plugins list` | dry-run an action with `--dry-run`; rules run, idle/rotate enable/disable and real calls require confirmation/`--apply`; plugin enable/disable/reload from the Plugins group |
| `loom-portal` | `systemctl --user is-active/is-enabled loom-portal`, `portals.conf` selection hint | none (read-only) |
| Noctalia plugins | plugin source directory and manifests (or `--version`) | none (read-only) |
| all | tool discovery | lists which CLIs are installed; missing tools render a note instead of failing |

```sh
loom-settingsctl integrations                 # installed CLIs and versions
loom-settingsctl overview                     # aggregate status JSON
loom-settingsctl compositor status            # niri version, renderer capability, HDR
loom-settingsctl compositor reload --apply
loom-settingsctl displays list
loom-settingsctl displays preview desk        # always a dry run
loom-settingsctl displays apply desk          # preview only
loom-settingsctl displays apply desk --apply  # explicit mutation
loom-settingsctl displays positions
loom-settingsctl displays arrange '{"eDP-1":[0,0],"DP-1":[1920,0]}' --apply
loom-settingsctl displays restore --apply
loom-settingsctl displays confirm --apply
loom-settingsctl sessions list
loom-settingsctl sessions history
loom-settingsctl sessions explain work
loom-settingsctl sessions capture work --apply
loom-settingsctl sessions activate work --apply
loom-settingsctl wallpaper status
loom-settingsctl wallpaper use night --apply
loom-settingsctl wallpaper apply --apply
loom-settingsctl audio status
loom-settingsctl audio default alsa_output.speakers --apply
loom-settingsctl audio volume sink alsa_output.speakers 0.5 --apply
loom-settingsctl audio mute source alsa_input.usb-mic on --apply
loom-settingsctl audio apply --apply
loom-settingsctl sidepanels status
loom-settingsctl sidepanels layouts
loom-settingsctl sidepanels check work
loom-settingsctl sidepanels validate --config ~/.config/loom-sidepanels/config.json
loom-settingsctl sidepanels open
loom-settingsctl companion describe
loom-settingsctl companion history 20
loom-settingsctl companion explain rules
loom-settingsctl companion rules --apply
loom-settingsctl companion idle status
loom-settingsctl companion idle enable --apply
loom-settingsctl companion rotate status
loom-settingsctl companion marks
loom-settingsctl companion run parking park              # dry run
loom-settingsctl companion run parking park --apply      # real call
loom-settingsctl portal status
loom-settingsctl noctalia status
```

Mutating commands print the tool's own preview and refuse to act without
`--apply`. The GTK window has the same split: read-only groups plus explicit
buttons, with previews shown in a scrollable report dialog. Header **Preview**
shows the config diff, **Reload** re-reads everything and **Save** patches only
changed rows. Sidebar pages are the CLI sections; the CLI covers the read,
preview and apply actions documented above, while the window also exposes each
tool's store-management controls (rename/delete/export, profile editing, and so
on).

Mirroring and Auto HDR removal are also scriptable outside the window:
`loomctl monitor mirror set --profile P --output O --mirror-of S` (or
`mirror clear`) and `loomctl auto-hdr-pick --remove APP_ID`.

Tool paths can be redirected for wrappers or tests:
`LOOM_SETTINGS_LOOM_MONITOR`, `LOOM_SETTINGS_LOOM_SESSION`,
`LOOM_SETTINGS_LOOM_WALLPAPER`, `LOOM_SETTINGS_LOOM_AUDIO`,
`LOOM_SETTINGS_LOOM_SIDEPANELS` and `LOOM_SETTINGS_COMPANION`. The
sidepanels path follows `LOOM_SIDEPANELS_CONFIG` and `--config`; `niri` can be
redirected with `LOOM_SETTINGS_NIRI`, the portal selection file with
`LOOM_SETTINGS_PORTALS_CONF`, and the Noctalia plugin source with
`LOOM_SETTINGS_NOCTALIA_PLUGINS`.

### Displays arrangement editor

The Displays page reads `loom-monitor position` and draws every enabled
output as a rectangle proportional to its logical size. Drag a rectangle to
move it; the editor snaps its edges/centre to other outputs and then to a 10 px
grid, and shows the candidate logical coordinates. The X/Y spin buttons edit
the selected output directly.

`Preview arrangement` validates the model and runs
`loom-monitor arrange --plan <json> --dry-run`; `Apply arrangement` refuses
overlaps or an empty/disabled layout before sending anything, previews, then
applies. `Reset` re-reads the live positions. The plan is
`{"outputs": {"<output>": [x, y]}}`, exactly what loom-monitor accepts.

### Wallpaper editor

The Wallpaper page edits one scene at a time, chosen with the **Scene** combo row
and its menu (New, Duplicate, Rename, Delete); every group below reads that
selection.

The **Assignment** group has two switches, both on by default. They choose which
target the editor, picker and playlist act on:

| Same for every workspace | Same for every monitor | Target edited |
| --- | --- | --- |
| on | on | one shared row, `default` |
| on | off | one row per monitor, `output:<connector>` |
| off | on | one row per workspace, `workspace:<name>` |
| off | off | one row per workspace/monitor pair, `output:<connector>/workspace:<name>` |

The rows list the targets already stored on the scene plus the live workspaces
and outputs, and summarise each one's image or playlist. Selecting a row makes it
the draft's target (unsaved edits ask first). The picker accepts several files:
one image sets that target's image and clears its playlist; several images fill
the target's playlist and clear its image. Clear empties both in the draft.

Target keys go through one parser for both rows and writes: `default`,
`workspace:<name>`, `output:<connector>`, `output:<connector>/workspace:<name>`,
and a legacy bare key (shown as a workspace but written back bare). A malformed
stored key (`output:`, `workspace:`, an unknown prefix, …) stays visible as a
read-only error row with its reason and is never written. At the per-workspace
level a workspace name that exists on several outputs gets one combined row per
output instead of collapsing into one. **Refresh targets** re-reads the live
workspaces and outputs in place, without rebuilding the page.

Everything below edits a **draft**: appearance (fit, backdrop, transition,
easing, random), the playlist list (Up/Down/Remove, interval and shuffle) and the
time rules (add/remove). Nothing is written until **Save draft**, which applies
the changed fields through `loom-wallpaper` in order and reports each failed
step. A failed save keeps the draft and the last saved baseline, so the next
Save retries exactly what still differs, and a partial save records the steps
that succeeded. The playlist clear runs before the interval/shuffle edits, and
a reorder of the shared legacy playlist keeps interval/shuffle on that same
playlist. **Revert draft** asks first, then reloads the scene and discards the
draft. When the
`default` target has no playlist of its own, the editor shows the scene-wide
legacy playlist as "shared" and reorders it in place; clearing it asks for
confirmation because it affects every target without a playlist. Other target
rows only show their own stored playlist.

### Audio mixer

The Audio page lists sinks and sources with their current volume and mute
state. Sliders and mute switches only change local state until `Apply mixer`
is pressed; `Preview mixer` sends the same changes with `--dry-run`. Every
change is a `loom-audio volume|mute <kind> <device> <value>` command, and the
page shows the active backend. If `loom-audio` is missing, the page renders a
note and no controls.

### Side panels editor

The Side panels page edits `loom-sidepanels`' own JSON config (v2, or a v1 bare
panel object read as one panel) in place. The app still owns the file: a save
patches only the keys that changed, keeps unknown fields, writes through a
temporary file after a timestamped backup, and checks every value before the
first write, so a bad value writes nothing. `loom-sidepanels --validate` is
available from the page, and `Open` hands the file to `$VISUAL`/`$EDITOR`.

| Tab | What it edits |
| --- | --- |
| Panels | `enabled` (Bar enabled) and `floating` on the top-level panels (Bar reserve), the panel list with a side/title/output/size summary, and one form per selected panel: `side`, `width`, `margin`, `padding`, `row_height`, `height`, `title`, `auto_hide`, `reveal`, `floating`, `output`, with Add/Remove/Move up/Move down and Save |
| Rows | a panel selector and that panel's rows (label/module summary), Add/Remove/Move up/Move down, and per row `label`, `icon`, `command`, `separator`, `workspaces`, `apps` plus the JSON fields `module`, `click`, `scroll_up`, `scroll_down` |
| Outputs | one form per `outputs` entry: `side`, `width`, `margin`, `padding`, `row_height`, `title`, `theme` (JSON), and remove |
| Profiles | the `profiles` (or `layouts`) entries: select, rename, activate (writes `active_profile`), delete, and create from the default panels |
| Rules | the rule list with Add/Remove and per rule `app`, `workspace`, `show`, `hide`, `order` (comma-separated names or a JSON array; empty removes the key) |
| Window stack | the floating stack's actions (`toggle-window`, `send`, `flip`, `focus`, `reorder`, `close`, `toggle-visibility`) |
| Layouts | preview a named layout with the read-only `--check`, apply it to the running daemon, and clear the remembered profile |
| Advanced | the raw config and session-state JSON editors, tray diagnostics, and the config/state paths |

Panel `theme` is not a scalar field: edit it in the Advanced JSON editor, like
any value the structured tabs do not show. An unknown `side` is shown as
`<value> (unknown)` and kept until another side is picked. A new panel starts
from the shared `loom_state::PANEL_DEFAULTS`, the same constant
`loom-sidepanels` uses, and Init default config and an Advanced JSON save
rebuild the page so the editors show the file that was just written. The
panels, rows, rules and profiles editors ask before a selection or row action
discards unsaved edits.

### Automation plugins

The Automation page's Daemon tab has a **Plugins** group for the plugins
registered with `loom-companion`'s plugin manager. Each row is one plugin: the
id as the title, `runtime: <runtime>` as the subtitle (or `runtime unknown`),
and a state chip (`Loaded`, `Disabled` or `Failed: <message>`). **Enable**,
**Disable** and **Reload** call
`loom-companion call plugins <action> '{"id":"<id>"}'`; **Refresh** re-reads
the list, and a successful action refreshes it too.

The group only shows state and runs those actions; it never edits the
companion's plugin configuration. Adding, removing or configuring a plugin
happens in `loom-companion`'s own config, because the companion owns it. If the
companion cannot be reached, the group shows a **Plugins unavailable** error
row instead of an empty list.

## Supported syntax

- Blocks and nested blocks: `input { keyboard { … } }`.
- Block arguments: `output "eDP-1" { … }`, named `keyboard "…"` blocks.
- Multi-argument values: `position x=1280 y=0`, `scroll-factor vertical=1.0
  horizontal=-2.0`, `mode custom=true "…"`.
- Bare flags: `tap`, `natural-scroll`, `prefer-no-csd`; setting them to `false`
  removes the line. `true` on an existing flag with properties (for example
  `variable-refresh-rate on-demand=true`) is a no-op rather than a rewrite.
- Inline blocks are parsed for binds and for the block-valued layout settings
  (`default-column-width { proportion 0.5; }`), and are expanded to a multi-line
  block only when their value actually changes.
- `//` and `/* … */` comments are never treated as settings and are preserved.
- Quoted strings are opaque: a `{` or `}` inside a value (for example an inline
  GLSL shader source) is content, not a block delimiter.
- Missing keys are inserted into their block; missing blocks are created outer
  before inner, at the end of the file or inside the deepest existing parent.

## Safety

- Only the target line/node span is rewritten; unrelated bytes stay identical,
  including CRLF line endings and a missing final newline.
- Writes go through a temporary file plus rename, after copying the old file to
  `<name>.bak-<epoch>[-N]`.
- `--dry-run` never creates a backup and never writes.
- The GUI validates before saving and shows parse/round-trip errors; the CLI
  `validate` command does the same and exits non-zero on failure.

## Test

```sh
cargo test                     # model, CLI, integrations, widget and reference-coverage tests
cargo test --no-default-features   # CLI only, no GTK/libadwaita
cargo fmt --check
cargo clippy --all-targets
xvfb-run -a cargo test         # runs the headless GTK construction test
```

Integration tests use JSON fixtures captured from the real CLIs
(`tests/fixtures/`) and an in-memory `ScriptedRunner`, so they need neither the
apps installed nor a compositor. The widget test builds the whole libadwaita
window (all twelve pages, sidebar and catalog rows) when a display is available;
without `DISPLAY`/`WAYLAND_DISPLAY` it skips itself and the model/integration
tests still cover the data path.
