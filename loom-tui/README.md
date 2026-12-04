# loom-tui

> Part of [Loom](https://github.com/fram446742/loom).

A terminal dashboard for the Loom desktop. It reads the shared
[`loom-state`](https://github.com/fram446742/loom-niri/tree/main/loom-state) event cache and
refreshes outputs on demand, so it does not poll niri for window or workspace state.

```sh
loomctl tui
# or
loom-tui
```

Tabs: **Overview**, **Windows**, **Outputs**. `Tab`/`Shift+Tab` switch tabs,
`j`/`k` move, `Enter` focuses the selected window, `x` closes it, `f` toggles
fullscreen, `q` quits. The footer shows whether the compositor connection is
live.

On the Outputs tab `h` cycles the HDR mode (auto → hybrid → on → off), `b`/`B`
raise or lower the software HDR reference luminance, and `r` reloads the config
from any tab. Brightness uses the same 5% step and sink-peak clamp as
`loomctl brightness`; both only act while the output is signalling HDR.

It is intentionally small: output profiles, sessions and audio remain in their
own CLIs.
