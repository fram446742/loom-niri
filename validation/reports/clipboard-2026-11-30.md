# Clipboard: X11 bridge root cause, agent-seat fallout, manager inventory — 2026-11-30, Machine A

Scope: the broken Wayland↔X11 clipboard bridge, the clipboard history managers, and
the session-start clipboard plumbing. Everything below ran against the live session
(`wayland-1`, compositor pid 7069, built at `1dcdc4a4`); no compositor restart was
performed and nothing was committed.

| Surface | Before | After |
|---|---|---|
| Wayland↔X11 clipboard + primary | dead both directions | works both directions |
| `xwayland-satellite` | one process, bound both seats | one process, sees `seat0` only |
| Clipboard history capture | blind to real app copies | captures them |
| `noctalia msg clipboard-copy` | offer unreadable by seat0 clients | readable |
| `wl-paste … cliphist store` autostart | 2 failing spawns per session | removed |

## Root cause

`xwayland-satellite` 0.8.3 (and current upstream `master`, verified 2026-11-30) keeps a
**single** data device per selection, not one per seat:

```rust
// src/server/selection.rs
struct SelectionState<S, T> { manager: T::Manager, device: Option<T::DataDevice>, .. }

pub fn seat_created(&mut self, qh: &QueueHandle<MyWorld>, seat: &WlSeat) {
    if let Some(c) = &mut self.clipboard { c.device = Some(c.manager.get_data_device(qh, seat)); }
    if let Some(d) = &mut self.primary   { d.device = Some(d.manager.get_selection_device(qh, seat)); }
}
...
T::set_selection(inner, state.device.as_ref().unwrap(), serial);
```

Every `wl_seat` overwrites the same slot, so the **last seat created** wins. Loom
creates the user seat from libseat (`seat0`) and then the agent seat (`niri-agent`,
`src/agent/mod.rs` `SEAT_NAME`), and `seat0` sorts first in the registry, so the
satellite's clipboard and primary devices were the **agent seat's**:

- X11→Wayland: its `set_selection` published on `niri-agent`, where no user app listens.
- Wayland→X11: it watched `niri-agent` for offers, so it never saw user copies.
- Same-backend paths were unaffected, and the satellite's own X11 clients kept working.

Evidence:

1. Registry enumeration (C client, `wl_registry` + per-seat `wl_seat.name`):
   `2 wl_seat globals` — `seat0` and `niri-agent`, both caps keyboard+pointer, one
   `wl_data_device_manager` v3.
2. `WAYLAND_DEBUG=1 /usr/bin/xwayland-satellite :9` trace of a fresh instance:
   ```
   -> wl_data_device_manager@11.get_data_device(wl_data_device@25, wl_seat@24)
   -> wl_data_device_manager@11.get_data_device(wl_data_device@32, wl_seat@31)
   <- wl_seat@24.name, (Some("seat0"))
   <- wl_seat@31.name, (Some("niri-agent"))
   ```
   one device per seat, the second (agent) device is the stored one.
3. Control: the same binary with the agent seat hidden binds one seat only
   (`<- wl_seat@24.name, (Some("seat0"))`, one `get_data_device`) and the bridge works.
4. Negative control: the old two-seat `:0` satellite failed Wayland→X11
   (`Format text/plain not supported`) and X11→Wayland
   (`No compatible transfer format found`) at the same moment the fixed instance on
   `:10` passed.

## Same class of bug in the clipboard managers

Both history managers are data-control clients with the same single-slot latch, so they
were tracking the agent seat instead of the user's:

- `vicinae-data-control-server` (`/usr/libexec/vicinae/vicinae-data-control-server`,
  spawned by `vicinae-server`): history stopped seeing real copies. Before the fix,
  3 rows in the last 3 days, all of them copies initiated *by Noctalia*; after hiding
  the agent seat and restarting the helper, a plain GTK copy was recorded immediately
  (row 2381 and the content file for the test string).
- `noctalia` v5.6.0: `noctalia msg clipboard-copy X` set an offer that no `seat0`
  client could read (`No compatible transfer format found`), while Noctalia's own
  history and Vicinae both saw it — i.e. the value was published on the agent seat.
  After the restart with the seat hidden, the same command is readable from a normal
  Wayland client (`clipboard text: 'noct-copy-10895'`) and Noctalia records ordinary
  copies (index and entry updated at the copy's timestamp).

This is the same root cause, not a separate defect: any client that keeps one data
device for the last seat it sees picks `niri-agent`.

## Changes

Repository (`better-niri`, uncommitted, main agent to commit):

```diff
--- a/src/agent/mod.rs
+++ b/src/agent/mod.rs
@@ -99,6 +99,9 @@ const HIDE_SEAT_FROM: &[&str] = &[
     "fcitx5",
     "ibus-wayland",
+    // It keeps one data device for the last seat it sees (through 0.8.3), so it would own and
+    // watch the clipboard on the agent seat, leaving Wayland <-> X11 copy/paste dead both ways.
+    "xwayland-satellite",
 ];
```

Entry at `src/agent/mod.rs:104`; file sha256
`f60e4647523d1d799891998a919d3c406bb944cb5ab73d7bb4e4574c0fdbbd40`. This default needs a
compositor rebuild + restart to take effect (installed `loom-niri-git r4029.g3ace3fc-1`
predates it).

Live config `~/.config/loom-niri/cfg/misc.kdl` (hot-reloads; applies to clients that
connect after the change):

```kdl
agent {
    // xwayland-satellite keeps only the last seat it sees (0.8.3), so it uses the agent
    // seat's clipboard and the Wayland<->X11 bridge breaks. Hide the agent seat from it.
    hide-seat-from "xwayland-satellite" "vicinae-server" "vicinae-data-control-server" "noctalia"
}
```

Key syntax: root-level `agent { hide-seat-from "name" ... }` (`AgentPart` in
`niri-config/src/misc.rs`, `#[knuffel(child, unwrap(arguments))]`), matched against the
basename of `/proc/<pid>/exe` and merged onto the built-in `HIDE_SEAT_FROM` list.

Hashes:

| File | sha256 |
|---|---|
| `~/.config/loom-niri/cfg/misc.kdl` (final) | `3418b37e9325815623440495af89ef5af615f4ce9012aa0b99a56c59da37f381` |
| `~/.config/loom-niri/cfg/misc.kdl.bak-20261130-181948` (original) | `f9d73c9d0b4338c015f92f43aebca21946176320d140b9367c8b95f5079c6cd6` |
| `~/.config/loom-niri/cfg/autostart.kdl` (final) | `9df6eb26997cf6f1fe12923769388095b7bac2e173d23da7b11be5bc4d01117a` |
| `~/.config/loom-niri/cfg/autostart.kdl.bak-20261130-182949` (original) | `b30d33335e164d6aac337ddfd5e411b8f4ce20346521c5d14e3c87ad057063df` |

Autostart `~/.config/loom-niri/cfg/autostart.kdl`, exactly two lines deleted (both
`wl-paste`/`cliphist`, neither installed; the `// Clipboard Management` comment and every
Vicinae/documentation line are untouched):

```diff
     // Clipboard Management
-    spawn-at-startup "wl-paste" "--type" "text" "--watch" "cliphist" "store"
-    spawn-at-startup "wl-paste" "--type" "image" "--watch" "cliphist" "store"
```

Systemd: `xwayland-satellite.service` disabled and stopped (its wants symlinks under
`niri.service.wants/` and `loom-niri.service.wants/` removed), and a stale orphan
instance (pid 7170, own Xwayland on `:1`) killed. niri owns the one X server:

```
606679 7069  xwayland-satellite :0 -listenfd 168 -listenfd 55
606680 606679 Xwayland :0 -listenfd 168 -listenfd 55 -rootless -force-xrandr-emulation -wm 8 -displayfd 9
```

The niri-spawned satellite was restarted by killing it; niri re-armed the X11 socket
watch (`src/utils/xwayland/satellite.rs:255`) and respawned on the next X11 connection,
so the config took effect without a compositor restart.

## Test matrix

Probe: `/tmp/loom-clip-probe4.py` (GTK4; `set` writes clipboard **and** primary,
`read` prints offered formats and text). Wayland side `WAYLAND_DISPLAY=wayland-1
GDK_BACKEND=wayland`, X11 side `DISPLAY=:0 GDK_BACKEND=x11`.

```
WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland python3 probe.py set VAL 20 &
DISPLAY=:0                 GDK_BACKEND=x11     python3 probe.py read
DISPLAY=:0                 GDK_BACKEND=x11     python3 probe.py set VAL 20 &
WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland python3 probe.py read
```

| Direction | Before fix | After fix (`:0`, pid 606679) |
|---|---|---|
| Wayland→X11 clipboard | `Format text/plain not supported` | `'wl2x11-634974'` |
| Wayland→X11 primary | `Format text/plain not supported` | `'wl2x11-634974'` |
| X11→Wayland clipboard | `No compatible transfer format found` | `'x112wl-634974'` |
| X11→Wayland primary | `No compatible transfer format found` | `'x112wl-634974'` |
| Wayland→Wayland (control) | worked | `'wl2wl-10895'` |
| X11→X11 `:0` (control) | worked | `'x2x-final-10895'` |

Isolated control instance (`:10`, seat hidden, same binary): both bridge directions
passed (`'wl2x11-580021'`, `'x112wl-580021'`) while `:0` still failed, which pins the
seat, not the satellite version or the X server.

## Persistence after the source exits

No `wl-clip-persist` equivalent runs (package absent; history managers only store).
Setter lived 4 s, exited, then a fresh process read:

```
set: 'persist-test-10895'
(setter exited)
clipboard formats:
clipboard text error: g-io-error-quark: No compatible transfer format found (15)
```

X11 side after the owner exit: empty formats, `clipboard text: ''`. Wayland semantics
are unchanged: the selection dies with its owner, and clipboard history (Mod+V → Vicinae)
is the recovery path. Note the history store only became a reliable fallback once the
managers stopped watching the agent seat (see above) — before that it was blind to
ordinary copies.

## Clipboard manager inventory

| Component | State | Role |
|---|---|---|
| Vicinae `vicinae-git` (server + `vicinae-data-control-server`) | running, `~/.local/share/vicinae/clipboard.db` 2381 rows, content under `clipboard-data/` | **the history owner**: `Mod+V` → `vicinae://launch/clipboard/history` (`cfg/keybinds.kdl:24`) |
| Noctalia v5.6.0 | `shell.clipboard_enabled = true`, `shell.clipboard_history_max_entries = 100`, encrypted store in `~/.local/state/noctalia/clipboard/` | records the same selections in parallel; no `clipboard` widget on any bar (`[bar.default]`/`[bar.alternative]` lists), only `[shell.panel] clipboard_placement = "attached"`; `noctalia msg clipboard-copy/clear/text` |
| cliphist + wl-clipboard | not installed | dead autostart spawns removed |

Recommendation: keep **Vicinae** as the single clipboard history (it is the only one
bound to a key and the one the user opens). Noctalia's copy of the history is passive —
its panel is not on any bar and has no bind — so it can be turned off without losing a
UI entry point:

```
noctalia msg config-set shell.clipboard_enabled false
```

Not applied: the user may still open Noctalia's clipboard panel some other way, so this
stays a documented switch. Keeping it also keeps `noctalia msg clipboard-copy`
functional for scripts.

## What needs a compositor rebuild/restart

- `src/agent/mod.rs` `HIDE_SEAT_FROM` default: rebuild and restart the session. Until
  then `~/.config/loom-niri/cfg/misc.kdl` carries the same hide list and is live now.
- Nothing else: the satellite restart, the manager restarts and the autostart edit are
  live.

## Limitations (explicit)

- Hiding the agent seat from `xwayland-satellite`, `vicinae-server`,
  `vicinae-data-control-server` and `noctalia` means Loom's agent automation cannot
  deliver agent-seat input to those clients' windows (X11 apps, the launcher, the shell
  bar). Clipboard correctness was preferred; the trade-off is per-client and removable
  per name.
- The fix is a per-client workaround for a client-side bug: `xwayland-satellite` still
  stores one data device (`master` as of 2026-11-30), and other last-seat clients will
  need the same entry. The generic upstream fix is per-seat device storage.
- History capture was verified with GTK4 clients (Wayland and X11). Qt/Electron copy
  paths were not exercised; they use the same `wl_data_device`/data-control protocols.
- Noctalia was restarted twice during the session (once from a shell, then re-spawned
  under `app-niri-noctalia-790755.scope` so it lives in a proper scope); its bar is up
  and its `clipboard-text`/`clipboard-copy` respond.
- `loom-niri-git` was upgraded to `r4029.g3ace3fc-1` during the pass by an unrelated
  `paru` run; that build does not contain the uncommitted `HIDE_SEAT_FROM` change.

## Post-restart verification — 2026-12-01

The session was restarted at 08:12 on the rebuilt release binary, so the code default is
now the running one:

| Item | Observed |
|---|---|
| Compositor | pid 6583, `/var/tmp/loom-release-target/release/loom-niri --session`, `niri 26.4.0+loom.1 (50ebc67)`, sha256 `17d64aa2…` |
| Socket | `/run/user/1000/loom-niri.wayland-1.6583.sock` (single compositor, uptime 1:24 at check) |
| Xwayland satellite | one process, `xwayland-satellite` pid 6670; `xwayland-satellite.service` disabled |
| Sidepanels | `loom-sidepanels` pid 6675 and `loom-sidepanels-stack listen` pid 6688 running |

Clipboard re-verified after the restart with the same GTK4 probe (Wayland and
`GDK_BACKEND=x11` clients, text and primary):

```
Wayland -> X11: formats text/plain;charset=utf-8 + text/plain, text and primary match
X11 -> Wayland: formats include TIMESTAMP UTF8_STRING COMPOUND_TEXT TEXT STRING,
                text/plain;charset=utf-8, text/plain; text and primary match
```

History capture also survived the restart: Vicinae `clipboard.db` has the two test
copies at 08:14:37 and 08:14:45, and `noctalia msg clipboard-text` returns the latest
copy. The limitation above about the uncommitted default no longer applies; it is in
`50ebc672` and running.
