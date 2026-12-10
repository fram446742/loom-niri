# Example: HDR, brightness and per-app Auto HDR

This is a copy-paste starting point for a single HDR desktop display. It uses
the `loomctl` entrypoint and the split-config style used by the Loom session.

The example assumes an HDR-capable DisplayPort monitor on `DP-1` with a 4K
160 Hz mode. Change the connector and mode to match `loomctl monitor position` or
`niri msg outputs`.

## Output and HDR

```kdl
// ~/.config/loom-niri/cfg/display.kdl
output "DP-1" {
    mode "3840x2160@160.001"
    scale 1.5

    // "on" keeps the connector in BT.2020/PQ permanently: no SDR<->HDR
    // re-sync when a video or game starts. SDR windows are composited into
    // PQ at reference-luminance.
    hdr mode="on" {
        // SDR white and the anchor for software brightness. Raise/lower this
        // with the brightness keys; 203 is the BT.2408 default, 300 is a
        // comfortable desktop with this panel.
        reference-luminance 300

        // Cap for HDR tone mapping and the HDR metadata; the AOC U27G4XM EDID
        // reports ~1083 cd/m². Omit to use the EDID value.
        peak-luminance 1000
    }
}

// Optional: force the Vulkan renderer instead of the default GLES path.
// Vulkan is experimental for some effects; leave it out for the most
// conservative HDR configuration.
debug {
    renderer "vulkan"
}
```

Modes explained:

| Mode | Behaviour | Re-sync |
|---|---|---|
| `auto` | HDR only while a fullscreen HDR surface is active | on entry/exit |
| `hybrid` | HDR while any visible window has HDR content | on first/last HDR window |
| `on` | Always HDR; SDR is composited into PQ | never |
| `off` | Never signal HDR | never |

`on` plus software `reference-luminance` is the best fit when the monitor locks
DDC brightness in HDR and you want no mode switches.

## Brightness keys

`loomctl brightness` dispatches DDC in SDR and software reference
luminance in HDR. After installing the new CLI, bind the normal keys to the
global entrypoint:

```kdl
// ~/.config/loom-niri/cfg/keybinds.kdl
binds {
    XF86MonBrightnessUp allow-when-locked=true {
        spawn-sh "loomctl brightness up";
    }
    XF86MonBrightnessDown allow-when-locked=true {
        spawn-sh "loomctl brightness down";
    }
}
```

`loomctl brightness up|down [percent]` defaults to 5%: in HDR it scales the
reference luminance by that percent (truncated, clamped to 50 cd/m² up to the
sink's peak, or 1000 when the peak is unknown); in SDR
it forwards the same percent to Noctalia's daemon or a ddcutil write.

A one-off adjustment:

```sh
loomctl brightness up
loomctl brightness down
```

## Per-application Auto HDR

Auto HDR is inverse tone mapping of an SDR application into the HDR output. It
is intentionally per application: applying it to the whole desktop makes text
and flat UI uncomfortable.

Pick the window once:

```sh
loomctl auto-hdr-pick
# or set the target SDR white explicitly:
loomctl auto-hdr-pick --reference 400
```

The helper writes a rule to `cfg/auto-hdr.kdl` (generated from its state file):

```kdl
// ~/.config/loom-niri/cfg/auto-hdr.kdl
window-rule {
    match app-id="steam_app_1234"
    shader {
        path "/home/USER/.config/loom-niri/shaders/auto-hdr-<hash>.glsl"
    }
}
```

The per-app shader uses `reference` as its target SDR white and expands
highlights up to 1000 cd/m². It is launcher-independent: the rule matches the
window's `app-id`, so Steam, Heroic, Lutris or a script all reach it.

Include the generated file once:

```kdl
// ~/.config/loom-niri/config.kdl
include "./cfg/auto-hdr.kdl"
```

Manual runtime toggle for a focused window (using a generated shader as a
preset) is available through the existing window-shader machinery:

```kdl
window-shaders {
    preset "auto-hdr" {
        path "/home/USER/.config/loom-niri/shaders/auto-hdr-<hash>.glsl"
    }
}

binds {
    Mod+Shift+H { toggle-window-shader; }
}
```

Remove an application by deleting its entry from
`~/.local/state/loom/auto-hdr.json` and regenerating the rule with another
pick, or by removing its block from `cfg/auto-hdr.kdl` manually.

## Discover, complete and diagnose

```sh
loomctl --list              # available tools
loomctl --list --all        # include [not installed]
loomctl search hdr          # find commands by name or purpose
loomctl help auto-hdr-pick

# shell completions
loomctl completions fish > ~/.config/fish/completions/loomctl.fish
# or: eval "$(loomctl completions bash)"
# or: source <(loomctl completions zsh)

loomctl doctor              # basic checks
loomctl doctor --all        # services, journal, integrations, inventory
```

`loomctl doctor` checks the compositor IPC, config validity, installed tools,
user services, outputs/HDR state, DDC, PipeWire, portals and the Loom helpers.

## Notes

- `auto` is the recommended mode (and the default on HDR-capable outputs): it
  only switches for fullscreen HDR content.
- `hybrid` is not recommended for daily use: any HDR window - a video
  thumbnail, a launcher, a browser video - switches the whole output into HDR
  and back, every switch is a monitor re-sync, and SDR windows change their
  look while it is engaged. Keep it for testing mixed HDR/SDR content.
- `on` avoids all re-syncs and is the choice for a permanently HDR desktop;
  `off` disables HDR on the output.
- Per-region HDR requires the client to put HDR content on its own subsurface
  and attach an image description there. Inside one `wl_surface`, mixed SDR/HDR
  pixels are not representable by `wp_color_management_v1`.
- The Auto HDR shader is a heuristic inverse tone map, not Windows Auto HDR's
  trained model. Test text-heavy and HUD-heavy apps before keeping a rule.
