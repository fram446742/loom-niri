# loom-wallpaper

> Part of [Loom](https://github.com/fram446742/loom).

Per-workspace and per-monitor wallpaper scenes for niri. It is its own Cargo
workspace with its own lockfile and build.

## Features

- Named **scenes** mapping targets (a workspace, a monitor, a workspace on a
  monitor, or everything) to an image or playlist, plus an optional scene
  `default` image or video, with free-form `metadata` and JSON import/export.
- **Video wallpapers** on the native backend: `.mp4`, `.mkv`, `.webm`, `.mov`,
  `.m4v` and `.avi` are decoded by `ffmpeg` at the output's buffer size and
  committed through the same shm path as images. HDR sources play as PQ/BT.2020
  on an HDR-active output when the compositor offers `wp_color_manager_v1`;
  otherwise they are tone-mapped to SDR (zscale + Hable).
- Optional **playlists** per target (ordered or deterministically shuffled,
  with an interval), **time rules** (`HH:MM` day/night ranges, including ranges
  that wrap midnight) and **random** scene selection.
- A configurable CPU **cross-fade** on the native backend (`transition`:
  duration and easing), driven by a frame timer only while an animation runs.
- Per-scene **fit** (`cover`, `contain`, `stretch`, `tile`) and a **backdrop**
  colour (`#RRGGBB`/`#RRGGBBAA`) behind letterboxed images and empty outputs.
- **Per-session scenes**: `scene session <name> <scene>` binds a session, read
  from `LOOM_WALLPAPER_SESSION`, `LOOM_SESSION_CONTEXT` (loom-session's
  hook variable), `LOOM_WALLPAPER_SESSION_FILE` or `--session`.
- Two backends:
  - **native** — one built-in `zwlr_layer_shell_v1` background surface per
    output, drawn with `wl_shm`. No `swaybg`/`swww` needed. Supports PNG and
    JPEG, per-output images, HiDPI scale and output rotation, and reloads an
    image when its file changes.
  - **command** — the original behaviour: an external command template per
    output (`swaybg`/`ssww` style) with `{image}`, `{workspace}` and `{output}`
    placeholders.
- `auto` (the default) prefers the native backend and degrades to the command
  template when the compositor cannot host layer-shell backgrounds.
- `apply` applies once: with the native backend it starts one background
  renderer (replacing a previous one) and returns; with the command backend it
  runs the template and exits. `stop` ends the background native renderer, and
  `watch` follows niri's event stream and re-applies on focus changes.
- JSON state under `$XDG_STATE_HOME/loom-wallpaper/scenes.json` (override with
  `LOOM_WALLPAPER_STATE`).

## Usage

```sh
export NIRI_SOCKET=...        # normally set inside niri

loom-wallpaper scene set work main ~/Pictures/main.png
loom-wallpaper scene set work default ~/Pictures/default.png
loom-wallpaper scene set work workspace:chat ~/Pictures/chat.png
loom-wallpaper scene set work output:DP-1 ~/Pictures/dp1.png
loom-wallpaper scene set work output:DP-1/workspace:chat ~/Pictures/chat-dp1.png
loom-wallpaper scene unset work default   # remove one image again
loom-wallpaper scene unset work output:DP-1
loom-wallpaper scene use work
loom-wallpaper scene disable              # no active scene: native paints the fallback colour
loom-wallpaper scene session work office    # per-session scene
loom-wallpaper scene fit work contain        # cover (default), contain, stretch, tile
loom-wallpaper scene backdrop work '#101014' # behind letterboxed images/empty outputs
loom-wallpaper scene color work space display-p3   # srgb (default), display-p3, bt2020
loom-wallpaper scene color work transfer pq        # srgb (default), extended-srgb, pq, hlg, linear
loom-wallpaper scene color work depth 10           # 8 (default) or 10 bits per channel
loom-wallpaper scene color work alpha true         # Argb buffers instead of Xrgb
loom-wallpaper scene icc work ~/profiles/camera.icc # source profile; `none` clears it
loom-wallpaper scene playlist work add ~/Pictures/a.png
loom-wallpaper scene playlist work interval 300
loom-wallpaper scene playlist work shuffle on
loom-wallpaper scene playlist work --for output:DP-1 add ~/Pictures/dp1-a.png
loom-wallpaper scene playlist work --for output:DP-1 move 2 1   # 1-based positions
loom-wallpaper scene playlist work --for output:DP-1 clear       # drop that target's playlist
loom-wallpaper scene rule work add 07:00 19:00 ~/Pictures/day.png
loom-wallpaper scene rule work list
loom-wallpaper scene transition work 600 in-out
loom-wallpaper scene random work on
loom-wallpaper disable                       # suspend: release surfaces, keep scenes
loom-wallpaper enable                        # paint the active scene again
loom-wallpaper fallback '#101014'            # colour for outputs with no image
loom-wallpaper scene export work ~/work-scene.json
loom-wallpaper scene import ~/work-scene.json copy
loom-wallpaper status
loom-wallpaper apply --dry-run
loom-wallpaper apply        # native: start/replace the background renderer, then return
loom-wallpaper stop         # stop the background native renderer
loom-wallpaper watch --dry-run
loom-wallpaper watch        # keep running, e.g. from niri's spawn-at-startup
```

Backends are selected with `--backend=auto|native|command` on `apply`/`watch`,
or with `$LOOM_WALLPAPER_BACKEND`:

```sh
# Native renderer on every output, failing loudly if unavailable.
loom-wallpaper watch --backend=native

# External commands (the pre-native behaviour).
loom-wallpaper watch --backend=command

# Equivalent to the default: native when supported, command otherwise.
export LOOM_WALLPAPER_BACKEND=auto
loom-wallpaper watch
```

Example with `swww` (command backend):

```sh
export LOOM_WALLPAPER_COMMAND='swww img {image} --outputs {output}'
loom-wallpaper watch --backend=command
```

Transitions belong to the native backend; the command backend is an external
program, so its own flags implement them. Playlists, time rules and random
selection are resolved by `loom-wallpaper` for both backends. For example:

```sh
# swww: built-in transition types/durations
export LOOM_WALLPAPER_COMMAND='swww img {image} --outputs {output} --transition-type wipe --transition-duration 1'
# swaybg: no transitions; it swaps immediately
export LOOM_WALLPAPER_COMMAND='swaybg -i {image} -o {output}'
```

`loom-wallpaper` does not add a transition flag to the template; use the
backend's native option so the renderer stays in charge of its own animation
loop.

### Targets

`wallpapers` and `playlists` are keyed by target:

- `workspace:<name>` - one workspace.
- `output:<connector>` - one monitor.
- `output:<connector>/workspace:<name>` - one workspace on one monitor.
- `default` - everything.
- A bare key (no prefix) is a legacy workspace key: it is tried just after
  `workspace:<key>`.

`scene set <scene> <target> <image>` and `scene unset <scene> <target>` edit
`wallpapers`; `default` edits the scene-wide `default` image instead. The
playlist verbs take `--for <target>` (`add`, `remove`, `move`, `list`,
`interval`, `shuffle`, `clear`); `--for` must come before the verb, and without
it they edit the legacy scene playlist. `move` uses 1-based positions.
`scene show <scene>` prints both maps keyed by target.

Resolution for an output and its active workspace, most specific first:

1. the first matching time rule;
2. an image: combined target, `workspace:<name>`, a bare workspace key,
   `output:<connector>`, `default`;
3. a playlist with the same target priority, then the legacy scene playlist;
4. a random scene image (when `random` is on);
5. the scene `default`.

### Scene extras

```json
{
  "default": "/wallpapers/default.png",
  "wallpapers": {
    "main": "/wallpapers/main.png",
    "output:DP-1": "/wallpapers/dp1.png",
    "output:DP-1/workspace:chat": "/wallpapers/chat-dp1.png"
  },
  "fit": "contain",
  "backdrop": "#101014",
  "color": { "space": "display-p3", "transfer": "pq", "depth": 10, "alpha": false },
  "icc": "/home/me/profiles/camera.icc",
  "transition": { "duration_ms": 600, "easing": "in-out" },
  "playlist": {
    "images": ["/wallpapers/a.png", "/wallpapers/b.png"],
    "interval_secs": 300,
    "shuffle": true
  },
  "playlists": {
    "output:DP-1": {
      "images": ["/wallpapers/dp1-a.png", "/wallpapers/dp1-b.png"],
      "interval_secs": 60,
      "shuffle": false
    }
  },
  "time_rules": [
    { "start": "07:00", "end": "19:00", "image": "/wallpapers/day.png" },
    { "start": "19:00", "end": "07:00", "image": "/wallpapers/night.png" }
  ],
  "random": false,
  "metadata": { "author": "me", "source": "unsplash" }
}
```

Resolution order: the first matching `time_rules` range, the most specific
image target, the same priority for a target playlist, the legacy scene
playlist, random scene image, then the scene `default` (see
[Targets](#targets)). Time ranges wrap around
midnight when `end` is before `start`. `random` changes at most once per
five-minute slot, so redraws do not flicker. `easing` is `linear`, `in`, `out`
or `in-out`. `fit` defaults to `cover` and is omitted from saved scenes while it
keeps that value; `contain` letterboxes, `stretch` fills without preserving the
aspect ratio and `tile` repeats the image at its native pixel size. `backdrop`
accepts `#RRGGBB` or `#RRGGBBAA` (the alpha channel is stored but the native
backend's buffers are opaque). A scene `backdrop` wins; when it is unset, the
store-wide `fallback` colour (`loom-wallpaper fallback '#RRGGBB[AA]'`, cleared
with `none`; native backend) applies, then the built-in dark fallback. `disable` suspends the
daemon entirely: `apply`/`watch` release every layer surface and spawn no
command, keeping the scenes and the process alive; `enable` repaints without a
restart. `scene disable` is different: it clears the active scene; the command
backend then spawns nothing, while the native backend keeps its surfaces and
paints the `backdrop`/`fallback` colour (use top-level `disable` to release the
surfaces, and `stop` to end a background renderer). `fit` and `backdrop` are
native-backend settings;
`playlist`, `time_rules` and `random` also drive the command backend's image
choice, while transitions belong to the native renderer.

`color` controls how the native backend encodes still images and the backdrop
(the HDR video path is unchanged). The default — sRGB primaries with the sRGB
transfer, 8 bits and no alpha — produces `Xrgb8888` with no image description,
exactly like earlier versions. Non-default combinations select `Argb8888`,
`Xrgb2101010` or `Argb2101010` from the compositor's `wl_shm` formats and attach
a parametric `wp_color_manager_v1` description with the matching named primaries
and transfer function; 10-bit falls back to 8-bit with a warning when the
compositor does not advertise the format. Unknown combinations are described
with 8-bit sRGB for that draw when the compositor advertises no matching
primaries/transfer, and the watch keeps running. `depth: 10` is only useful
with `wp_color_manager_v1`; `alpha: true` leaves the image's alpha channel in
the buffer (the background layer still shows through to whatever is behind it).

`icc` names a source profile for the image pixels (ICC version 2 or 4, RGB
input/display/output). It is validated when set with `scene icc` and again on
every render; an invalid or missing profile logs a warning and keeps the
previous image instead of stopping `watch`. Without a profile, image pixels are
assumed to be sRGB.

### Per-session scenes

```json
{
  "active": "default",
  "session_scenes": { "work": "office", "game": "dark" }
}
```

bind sessions with `scene session work office` or edit the state file. The
session name comes from `--session`, `LOOM_WALLPAPER_SESSION`,
`LOOM_SESSION_CONTEXT` (set by loom-session restore hooks) or the first line
of `LOOM_WALLPAPER_SESSION_FILE`. Unknown sessions use the active scene. Both
backends re-read the state file every second while `watch` runs, so scene,
image, session and `enable`/`disable` changes apply without a restart.

`--socket PATH` overrides `$NIRI_SOCKET`. `--dry-run` queries niri and prints
the image resolved for each output without creating surfaces or spawning
anything (`apply --dry-run` with `--backend=command` keeps printing the
single-workspace result).

## Native backend

Each output gets one layer-shell surface on the **background** layer, anchored
to all four edges with an exclusive zone of `0`, so it covers the output without
reserving space for windows. The configured image is fitted with the scene's
`fit` mode — **cover** by default (aspect-fill: no letterboxing, edges
cropped), `contain` (letterboxed against `backdrop`), `stretch` or `tile` — and
the scene `backdrop` fills whatever the image does not cover. The buffer is
allocated at `logical size × output scale` and advertised with
`wl_surface.set_buffer_scale`, and the compositor applies output rotation.

Requirements: a Wayland session whose compositor implements
`zwlr_layer_shell_v1` (niri does), plus `wl_compositor` and `wl_shm`; ICC
profiles are decoded through the system `liblcms2`. `probe` checks the
protocol globals before anything is drawn; `status` reports the result:

```console
$ loom-wallpaper status
{
  "backend": {
    "requested": "auto",
    "native_available": true,
    "native_error": null
  },
  ...
}
```

Behaviour:

| Situation | Result |
| --- | --- |
| `--backend=native` but no layer-shell | error explaining why, suggests `--backend=command` |
| `--backend=auto` but no layer-shell | warning, command backend is used |
| New output / monitor plugged in | background surface created for it |
| Output mode or scale change | buffer is re-rendered at the new geometry |
| Output HDR mode toggles (video playing) | decoder restarts within a second in 10-bit PQ or SDR |
| Scene asks for an unsupported colour/transfer | warning once, draws that scene as sRGB 8-bit |
| 10-bit requested but no 10-bit `wl_shm` format | warning once, falls back to 8-bit |
| Output removed | surface is dropped; the process keeps running |
| Focused workspace changes (`watch`) | each output re-resolves its workspace image |
| Output has no named workspace | the output target is used, then `default`, then the target/legacy playlists and finally the scene `default` |
| Bars reserve an exclusive zone | wallpaper still covers the full output behind them |
| Image file modified | re-decoded and re-rendered within a second (mtime+size) |
| Image switches (workspace/playlist/time rule) | cross-fades when `transition` is set; immediate swap otherwise |
| niri IPC drops or restarts | event watcher reconnects every second |
| Compositor disconnects | session is rebuilt every second until it is back |
| Image missing or undecodable | `backdrop` colour, else the store `fallback`, else the dark fallback; retried when the file changes |
| Scenes file edited or `scene disable` | native `watch` re-reads it every second and redraws |
| `disable` / `enable` | state is re-read every second: surfaces are released, then recreated, without a restart |
| No active scene | `backdrop` colour, else the store `fallback`, else the dark fallback; `apply` keeps running without images |

The native backend commits 8-bit `Xrgb8888` for images and SDR video. HDR video
gets a 10-bit `Xrgb2101010` surface with a parametric PQ/BT.2020 image
description (BT.2408 203-nit reference white) attached through
`wp_color_management_surface_v1`, but only when niri reports the output as
HDR-active, the compositor advertises the global, and the compositor accepts
10-bit shm buffers. Any of those missing keeps the SDR path: HDR video is
tone-mapped to SDR and the compositor treats the surface like any other SDR
client. Images always stay SDR, which the compositor encodes into its blend
space itself.

`apply` with the native backend renders every output, **starts one background
renderer and returns**; the renderer keeps the surfaces mapped (like `swaybg`).
A subsequent `apply` stops the previous renderer (verified pid, `SIGTERM`) and
waits for it to record its pid, so only one background `apply` renderer runs per
niri socket; `loom-wallpaper stop` ends it outright. Do not run `apply` and
`watch` at the same time: both map surfaces, and `watch` is not part of the
single-instance lock. The lock, pid and log files live under
`$XDG_RUNTIME_DIR/loom-wallpaper/` (the state directory when `XDG_RUNTIME_DIR`
is unset); renderer stderr goes to `apply.log` there. `watch` remains the
foreground alternative and also follows workspace focus. Set
`LOOM_WALLPAPER_DEBUG=1` to log surface creation, configure sizes and buffer
commits.

Limitations (native backend):

- Transitions cross-fade only between two decoded images of the same geometry;
  a resize or output mode change swaps immediately. Frames are CPU-blended and
  the frame timer only runs while a transition is active (no idle redraw loop).
- Images are decoded and scaled on the CPU when they change, which can take a
  moment for large photos on very high-resolution outputs; steady-state CPU use
  is idle (no frame callbacks, one maintenance tick per second).
- Playlists rotate on the one-second maintenance tick; the first image after a
  restart depends on the wall clock slot. Time rules use local time.
- Both backends re-read the state file every second while they run. The native
  `watch` also notices an edited image (mtime+size); the command backend only
  re-runs its command when the resolved image path changes, so an in-place
  image edit with the same path needs a restart or a different path.
- Per-output overrides live in the scene (`output:<connector>` or
  `output:<connector>/workspace:<name>`); there is no separate override file.
- HDR video plays as PQ/BT.2020 only on an HDR-active output with colour
  management; everything else stays SDR and is tone-mapped. A video is decoded
  at most once per output, so toggling HDR restarts its decoder.
- Video wallpapers need `ffmpeg` (and `ffprobe` for HDR detection) in `PATH` or
  `LOOM_WALLPAPER_FFMPEG`/`LOOM_WALLPAPER_FFPROBE`. Decoding is CPU-side at
  30 fps; a 4K video costs more than a static image.
- Wayland only. Under X11 or a compositor without layer-shell, use
  `--backend=command`.

## Resolution

For an output whose active workspace is named `main`: the first matching time
rule, the most specific image target (`output:<connector>/workspace:main`,
`workspace:main`, `main`, `output:<connector>`, `default`), the same priority
for a target playlist, then the legacy scene playlist, a random pick, else the
scene `default`, else nothing (the native backend paints a dark fallback).
Unnamed workspaces skip the workspace keys but still use monitor and `default`
targets, time rules and playlists. The command backend resolves for the
globally focused workspace; the native backend resolves per output and
re-evaluates playlists each maintenance tick.

## Test

```sh
cargo test
cargo fmt --check
cargo clippy --all-targets
```

The unit tests cover scene resolution (including time rules, playlists, random
selection and session mappings), scene import/export and metadata, JSON parsing
(old and new scene schemas), fit geometry and colour parsing, rotation/scale,
image reload stamps, rendering to XRGB8888 in every fit mode, cross-fade/easing
math, backend selection and degradation, the CLI scene-extras commands, and the
command watcher/`watch` IPC loop against a fake niri socket. No test needs a
running compositor: Wayland is only probed by `status`, and the native session
is exercised manually.
