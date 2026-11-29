# Tool audit: niri-name assumptions under the Loom identity — 2026-11-29

A sweep of every `loom-*` workspace for paths, buses and sockets that assumed
the upstream `niri` identity. Four real defects were found and fixed; the rest
of the hits were internal permission names (`"niri"` action permission) or test
fixtures.

| Tool | Wrong assumption | Impact | Fix / test |
|---|---|---|---|
| `loom-shot` | config candidates only `NIRI_CONFIG` / `~/.config/niri`; no `include` expansion | capture metadata reported `configured:false`, `reference_luminance:null` on a Loom session; HDR decisions keyed off it | Loom paths first, niri fallback; literal includes spliced. 133 tests |
| `loom-settings` | `config_path()` only `NIRI_CONFIG` / `~/.config/niri` | GUI/CLI would have written settings into the **upstream niri config** | Loom config preferred, niri fallback. 99 tests |
| `loom-portal` | screencast proxies hard-coded `org.freedesktop.impl.portal.desktop.niri` | picker `SetSelection`/`ClearSelection`, close forwarding and session-end watch targeted an unowned bus (`desktop.niri`); the compositor publishes `desktop.loom-niri` | resolve Loom bus at call time, niri fallback. 43 tests |
| `loom-sidepanels/stack` | `locate_niri_config()` always `~/.config/niri/config.kdl` | managed `layout { struts }` would have been written into the **upstream niri config** | Loom config preferred, niri fallback. 105 tests |

Live evidence for the portal case (Machine A session):

```
org.freedesktop.impl.portal.desktop.loom        loom-portal
org.freedesktop.impl.portal.desktop.loom-niri   loom-niri
(desktop.niri absent)
```

Each fix has its own report (`hdr-capture-2026-11-29.md`,
`loom-settings-path-2026-11-29.md`, `loom-portal-bus-2026-11-29.md`,
`loom-sidepanels-struts-2026-11-29.md`) and a regression test for the Loom name
plus the retained niri fallback.

## Not changed

- `companion-*`: the IPC socket resolution already falls back to
  `$LOOM_NIRI_SOCKET`; the `"niri"` strings are action permission names.
- `loom-settings` portal selection already names
  `org.freedesktop.impl.portal.desktop.loom` (the frontend), which is correct.
- No tool spawns the `niri` CLI or references `niri.service`.

## Remaining

The installed `/usr/bin` builds predate these fixes; repackaging is tracked in
`unverified-2026-11-28.md`.
