//! Coverage harness for the maximal reference config.
//!
//! `fixtures/niri-maximal.kdl` collects real niri KDL for every domain. Each
//! domain task extends it with that module's fields and fills the catalog until
//! this test is green again, so a setting the parser accepts cannot silently
//! stay unreachable from `loom-settings`.
//!
//! Coverage runs in both directions: every reference path must resolve in the
//! catalog, and every catalog row the reference does not exercise must be
//! documented and probed against niri's own parser (see [`REFERENCE_EXCEPTIONS`]).

use loom_settings::{Edit, Kind, catalog_for, current, patch};

/// Every key path the reference config contains, in file order. The exact list
/// keeps the coverage assertion from passing vacuously when the scanner stops
/// seeing the fixture's keys.
const EXPECTED_PATHS: &[&str] = &[
    "layout.gaps",
    "layout.main-axis",
    "layout.center-focused-column",
    "layout.always-center-single-column",
    "layout.empty-workspace-above-first",
    "layout.focused-window-above-floating",
    "layout.default-column-display",
    "layout.background-color",
    "layout.fullscreen-backdrop-color",
    "layout.default-column-width",
    "layout.preset-window-heights",
    "layout.focus-ring.off",
    "layout.focus-ring.on",
    "layout.focus-ring.width",
    "layout.focus-ring.active-color",
    "layout.focus-ring.inactive-color",
    "layout.focus-ring.urgent-color",
    "layout.focus-ring.active-gradient",
    "layout.focus-ring.inactive-gradient",
    "layout.focus-ring.urgent-gradient",
    "layout.focus-ring.rainbow-ripple",
    "layout.focus-ring.shader.path",
    "layout.focus-ring.shader.enable",
    "layout.focus-ring.shader.animated",
    "layout.focus-ring.shader.speed",
    "layout.focus-ring.shader.padding",
    "layout.focus-ring.shader.draw-inside",
    "layout.focus-ring.shader.light",
    "layout.border.off",
    "layout.border.on",
    "layout.border.width",
    "layout.border.active-color",
    "layout.border.inactive-color",
    "layout.border.urgent-color",
    "layout.border.active-gradient",
    "layout.border.inactive-gradient",
    "layout.border.urgent-gradient",
    "layout.border.rainbow-ripple",
    "layout.border.shader.source",
    "layout.border.shader.enable",
    "layout.border.shader.animated",
    "layout.border.shader.speed",
    "layout.border.shader.padding",
    "layout.border.shader.draw-inside",
    "layout.border.shader.light",
    "layout.shadow.off",
    "layout.shadow.on",
    "layout.shadow.softness",
    "layout.shadow.spread",
    "layout.shadow.offset",
    "layout.shadow.draw-behind-window",
    "layout.shadow.color",
    "layout.shadow.inactive-color",
    "layout.tab-indicator.off",
    "layout.tab-indicator.on",
    "layout.tab-indicator.hide-when-single-tab",
    "layout.tab-indicator.place-within-column",
    "layout.tab-indicator.hide-titles",
    "layout.tab-indicator.title-font-size",
    "layout.tab-indicator.gap",
    "layout.tab-indicator.width",
    "layout.tab-indicator.length",
    "layout.tab-indicator.position",
    "layout.tab-indicator.gaps-between-tabs",
    "layout.tab-indicator.corner-radius",
    "layout.tab-indicator.active-color",
    "layout.tab-indicator.inactive-color",
    "layout.tab-indicator.urgent-color",
    "layout.tab-indicator.active-gradient",
    "layout.tab-indicator.inactive-gradient",
    "layout.tab-indicator.urgent-gradient",
    "layout.insert-hint.off",
    "layout.insert-hint.on",
    "layout.insert-hint.color",
    "layout.insert-hint.gradient",
    "layout.struts.left",
    "layout.struts.right",
    "layout.struts.top",
    "layout.struts.bottom",
    r#"input.keyboard "Device Name".xkb.rules"#,
    r#"input.keyboard "Device Name".xkb.model"#,
    r#"input.keyboard "Device Name".xkb.layout"#,
    r#"input.keyboard "Device Name".xkb.variant"#,
    r#"input.keyboard "Device Name".xkb.options"#,
    r#"input.keyboard "Device Name".xkb.file"#,
    r#"input.keyboard "Device Name".repeat-delay"#,
    r#"input.keyboard "Device Name".repeat-rate"#,
    r#"input.keyboard "Device Name".track-layout"#,
    r#"input.keyboard "Device Name".numlock"#,
    "input.keyboard.xkb.rules",
    "input.keyboard.xkb.model",
    "input.keyboard.xkb.layout",
    "input.keyboard.xkb.variant",
    "input.keyboard.xkb.options",
    "input.keyboard.xkb.file",
    "input.keyboard.repeat-delay",
    "input.keyboard.repeat-rate",
    "input.keyboard.track-layout",
    "input.keyboard.numlock",
    "input.touchpad.off",
    "input.touchpad.tap",
    "input.touchpad.dwt",
    "input.touchpad.dwtp",
    "input.touchpad.drag",
    "input.touchpad.drag-lock",
    "input.touchpad.natural-scroll",
    "input.touchpad.click-method",
    "input.touchpad.accel-speed",
    "input.touchpad.accel-profile",
    "input.touchpad.scroll-method",
    "input.touchpad.scroll-button",
    "input.touchpad.scroll-button-lock",
    "input.touchpad.tap-button-map",
    "input.touchpad.left-handed",
    "input.touchpad.disabled-on-external-mouse",
    "input.touchpad.middle-emulation",
    "input.touchpad.scroll-factor",
    "input.touchpad.pinch-sensitivity",
    "input.mouse.off",
    "input.mouse.natural-scroll",
    "input.mouse.accel-speed",
    "input.mouse.accel-profile",
    "input.mouse.scroll-method",
    "input.mouse.scroll-button",
    "input.mouse.scroll-button-lock",
    "input.mouse.left-handed",
    "input.mouse.middle-emulation",
    "input.mouse.scroll-factor",
    "input.trackpoint.off",
    "input.trackpoint.natural-scroll",
    "input.trackpoint.accel-speed",
    "input.trackpoint.accel-profile",
    "input.trackpoint.scroll-method",
    "input.trackpoint.scroll-button",
    "input.trackpoint.scroll-button-lock",
    "input.trackpoint.left-handed",
    "input.trackpoint.middle-emulation",
    "input.trackball.off",
    "input.trackball.natural-scroll",
    "input.trackball.accel-speed",
    "input.trackball.accel-profile",
    "input.trackball.scroll-method",
    "input.trackball.scroll-button",
    "input.trackball.scroll-button-lock",
    "input.trackball.left-handed",
    "input.trackball.middle-emulation",
    "input.tablet.off",
    "input.tablet.calibration-matrix",
    "input.tablet.map-to-output",
    "input.tablet.map-to-focused-output",
    "input.tablet.map-to-focused-window",
    "input.tablet.left-handed",
    "input.touch.off",
    "input.touch.calibration-matrix",
    "input.touch.map-to-output",
    "input.disable-power-key-handling",
    "input.warp-mouse-to-focus",
    "input.focus-follows-mouse",
    "input.confine-mouse-to-fullscreen",
    "input.workspace-auto-back-and-forth",
    "input.mod-key",
    "input.mod-key-nested",
    "gestures.dnd-edge-view-scroll.trigger-width",
    "gestures.dnd-edge-view-scroll.delay-ms",
    "gestures.dnd-edge-view-scroll.max-speed",
    "gestures.dnd-edge-workspace-switch.trigger-height",
    "gestures.dnd-edge-workspace-switch.delay-ms",
    "gestures.dnd-edge-workspace-switch.max-speed",
    "gestures.hot-corners.off",
    "gestures.hot-corners.top-left",
    "gestures.hot-corners.top-right",
    "gestures.hot-corners.bottom-left",
    "gestures.hot-corners.bottom-right",
    "animations.off",
    "animations.on",
    "animations.slowdown",
    "animations.workspace-switch.off",
    "animations.workspace-switch.spring",
    "animations.layer-open.off",
    "animations.layer-open.duration-ms",
    "animations.layer-open.curve",
    "animations.layer-close.off",
    "animations.layer-close.duration-ms",
    "animations.layer-close.curve",
    "animations.window-open.off",
    "animations.window-open.duration-ms",
    "animations.window-open.curve",
    "animations.window-open.custom-shader",
    "animations.window-close.off",
    "animations.window-close.duration-ms",
    "animations.window-close.curve",
    "animations.window-close.custom-shader",
    "animations.horizontal-view-movement.off",
    "animations.horizontal-view-movement.spring",
    "animations.window-movement.off",
    "animations.window-movement.spring",
    "animations.window-movement.drag-physics.enable",
    "animations.window-movement.drag-physics.stiffness",
    "animations.window-movement.drag-physics.coupling",
    "animations.window-movement.drag-physics.damping",
    "animations.window-movement.drag-physics.pointer-response",
    "animations.window-movement.drag-physics.stiffness-gradient",
    "animations.window-movement.drag-physics.lag-gradient",
    "animations.window-movement.drag-physics.downward-pull",
    "animations.window-movement.drag-physics.motion-gain",
    "animations.window-movement.drag-physics.decay",
    "animations.window-resize.off",
    "animations.window-resize.duration-ms",
    "animations.window-resize.curve",
    "animations.window-resize.custom-shader",
    "animations.config-notification-open-close.off",
    "animations.config-notification-open-close.spring",
    "animations.exit-confirmation-open-close.off",
    "animations.exit-confirmation-open-close.spring",
    "animations.screenshot-ui-open.off",
    "animations.screenshot-ui-open.duration-ms",
    "animations.screenshot-ui-open.curve",
    "animations.screen-cast-picker-open-close.off",
    "animations.screen-cast-picker-open-close.duration-ms",
    "animations.screen-cast-picker-open-close.curve",
    "animations.overview-open-close.off",
    "animations.overview-open-close.spring",
    "animations.overview-window-resize.off",
    "animations.overview-window-resize.spring",
    "animations.grid-overview-open-close.off",
    "animations.grid-overview-open-close.spring",
    "animations.focus-ring.off",
    "animations.focus-ring.duration-ms",
    "animations.focus-ring.curve",
    "animations.magnifier.off",
    "animations.magnifier.spring",
    "animations.overview-zoom.off",
    "animations.overview-zoom.spring",
    "animations.recent-windows-close.off",
    "animations.recent-windows-close.spring",
    "animations.cursor-enlarge.off",
    "animations.cursor-enlarge.spring",
    "overview.zoom",
    "overview.backdrop-color",
    "overview.workspace-shadow.off",
    "overview.workspace-shadow.on",
    "overview.workspace-shadow.offset",
    "overview.workspace-shadow.softness",
    "overview.workspace-shadow.spread",
    "overview.workspace-shadow.color",
    "overview.focus-ring.off",
    "overview.focus-ring.on",
    "overview.focus-ring.width",
    "overview.focus-ring.active-color",
    "overview.focus-ring.inactive-color",
    "overview.focus-ring.urgent-color",
    "overview.focus-ring.active-gradient",
    "overview.focus-ring.inactive-gradient",
    "overview.focus-ring.urgent-gradient",
    "overview.focus-ring.rainbow-ripple",
    "overview.shadow.off",
    "overview.shadow.on",
    "overview.shadow.offset",
    "overview.shadow.softness",
    "overview.shadow.spread",
    "overview.shadow.draw-behind-window",
    "overview.shadow.color",
    "overview.shadow.inactive-color",
    "overview.zoom-presets",
    "overview.consolidated-carousel.reveal-zoom",
    "overview.consolidated-carousel.assembled-zoom",
    "overview.sticky-strip.off",
    "overview.sticky-strip.on",
    "overview.sticky-strip.height",
    "overview.sticky-strip.placement",
    "overview.sticky-strip.order",
    "overview.sticky-strip.custom-order.match",
    "overview.sticky-follow",
    "grid-overview.gap",
    "grid-overview.padding",
    "grid-overview.min-scale",
    "grid-overview.focus-ring-width",
    "grid-overview.focus-ring-transition",
    "grid-overview.focus-follows-mouse",
    "grid-overview.grid-all-monitors",
    "grid-overview.default-mod-action",
    "grid-overview.minimized-highlight.off",
    "grid-overview.minimized-highlight.on",
    "grid-overview.minimized-highlight.color",
    "grid-overview.minimized-highlight.urgent-color",
    "grid-overview.minimized-highlight.padding",
    "grid-overview.minimized-highlight.corner-radius",
    "grid-overview.minimized-highlight.dim",
    "grid-overview.sticky-strip.off",
    "grid-overview.sticky-strip.on",
    "grid-overview.sticky-strip.height",
    "grid-overview.sticky-strip.placement",
    "grid-overview.sticky-strip.order",
    "grid-overview.sticky-strip.custom-order.match",
    "cursor.xcursor-theme",
    "cursor.xcursor-size",
    "cursor.hide-when-typing",
    "cursor.hide-after-inactive-ms",
    "cursor.shake-to-enlarge.off",
    "cursor.shake-to-enlarge.on",
    "cursor.shake-to-enlarge.zoom-factor",
    "cursor.shake-to-enlarge.hold-duration-ms",
    "cursor.shake-to-enlarge.threshold",
    "cursor.shake-to-enlarge.grow",
    "cursor.shake-to-enlarge.grow-speed",
    "clipboard.disable-primary",
    "magnifier.off",
    "magnifier.on",
    "magnifier.zoom-factor",
    "magnifier.track-cursor",
    "magnifier.scale-cursor",
    "magnifier.move-step",
    "recent-windows.on",
    "recent-windows.off",
    "recent-windows.debounce-ms",
    "recent-windows.open-delay-ms",
    "recent-windows.highlight.active-color",
    "recent-windows.highlight.urgent-color",
    "recent-windows.highlight.padding",
    "recent-windows.highlight.corner-radius",
    "recent-windows.previews.max-height",
    "recent-windows.previews.max-scale",
    "screen-cast-picker.background-color",
    "screen-cast-picker.accent-color",
    "screen-cast-picker.text-color",
    "screen-cast-picker.accent-text-color",
    "screen-cast-picker.corner-radius",
    "debug.renderer",
    "debug.preview-render",
    "debug.dbus-interfaces-in-non-session-instances",
    "debug.wait-for-frame-completion-before-queueing",
    "debug.enable-overlay-planes",
    "debug.disable-cursor-plane",
    "debug.disable-cursor-plane-on-hdr",
    "debug.scanout-post-blend-encode",
    "debug.disable-direct-scanout",
    "debug.restrict-primary-scanout-to-matching-format",
    "debug.force-disable-connectors-on-resume",
    "debug.render-drm-device",
    "debug.ignore-drm-device",
    "debug.force-pipewire-invalid-modifier",
    "debug.disable-pipewire-dmabuf",
    "debug.emulate-zero-presentation-time",
    "debug.disable-resize-throttling",
    "debug.disable-transactions",
    "debug.keep-laptop-panel-on-when-lid-is-closed",
    "debug.disable-monitor-names",
    "debug.strict-new-window-focus-policy",
    "debug.honor-xdg-activation-with-invalid-serial",
    "debug.deactivate-unfocused-windows",
    "debug.skip-cursor-only-updates-during-vrr",
    "debug.disable-10bit-output",
    "debug.nested-show-host-cursor",
    "debug.force-tearing",
    "xwayland-satellite.off",
    "xwayland-satellite.on",
    "xwayland-satellite.path",
    "agent.off",
    "agent.on",
    "agent.hide-seat-from",
    "hotkey-overlay.skip-at-startup",
    "hotkey-overlay.hide-not-bound",
    "config-notification.disable-failed",
    "prefer-no-csd",
    "screenshot-path",
    r#"output "eDP-1".off"#,
    r#"output "eDP-1".create-virtual"#,
    r#"output "eDP-1".mode"#,
    r#"output "eDP-1".modeline"#,
    r#"output "eDP-1".position"#,
    r#"output "eDP-1".transform"#,
    r#"output "eDP-1".scale"#,
    r#"output "eDP-1".max-bpc"#,
    r#"output "eDP-1".variable-refresh-rate"#,
    r#"output "eDP-1".allow-tearing"#,
    r#"output "eDP-1".hdr.reference-luminance"#,
    r#"output "eDP-1".hdr.peak-luminance"#,
    r#"output "eDP-1".drm-lease"#,
    r#"output "eDP-1".focus-at-startup"#,
    r#"output "eDP-1".isolated"#,
    r#"output "eDP-1".background-color"#,
    r#"output "eDP-1".backdrop-color"#,
    r#"output "eDP-1".hot-corners.off"#,
    r#"output "eDP-1".hot-corners.top-left"#,
    r#"output "eDP-1".hot-corners.top-right"#,
    r#"output "eDP-1".hot-corners.bottom-left"#,
    r#"output "eDP-1".hot-corners.bottom-right"#,
    r#"output "eDP-1".layout.gaps"#,
    r#"output "eDP-1".layout.main-axis"#,
    r#"output "eDP-1".layout.center-focused-column"#,
    r#"output "eDP-1".layout.always-center-single-column"#,
    r#"output "eDP-1".layout.empty-workspace-above-first"#,
    r#"output "eDP-1".layout.focused-window-above-floating"#,
    r#"output "eDP-1".layout.default-column-display"#,
    r#"output "eDP-1".layout.background-color"#,
    r#"output "eDP-1".layout.fullscreen-backdrop-color"#,
    r#"output "eDP-1".layout.default-column-width"#,
    r#"output "eDP-1".layout.preset-column-widths"#,
    r#"output "eDP-1".layout.preset-window-heights"#,
    r#"output "eDP-1".layout.focus-ring.off"#,
    r#"output "eDP-1".layout.focus-ring.on"#,
    r#"output "eDP-1".layout.focus-ring.width"#,
    r#"output "eDP-1".layout.focus-ring.active-color"#,
    r#"output "eDP-1".layout.focus-ring.inactive-color"#,
    r#"output "eDP-1".layout.focus-ring.urgent-color"#,
    r#"output "eDP-1".layout.focus-ring.active-gradient"#,
    r#"output "eDP-1".layout.focus-ring.inactive-gradient"#,
    r#"output "eDP-1".layout.focus-ring.urgent-gradient"#,
    r#"output "eDP-1".layout.focus-ring.rainbow-ripple"#,
    r#"output "eDP-1".layout.border.off"#,
    r#"output "eDP-1".layout.border.on"#,
    r#"output "eDP-1".layout.border.width"#,
    r#"output "eDP-1".layout.border.active-color"#,
    r#"output "eDP-1".layout.border.inactive-color"#,
    r#"output "eDP-1".layout.border.urgent-color"#,
    r#"output "eDP-1".layout.border.active-gradient"#,
    r#"output "eDP-1".layout.border.inactive-gradient"#,
    r#"output "eDP-1".layout.border.urgent-gradient"#,
    r#"output "eDP-1".layout.border.rainbow-ripple"#,
    r#"output "eDP-1".layout.shadow.off"#,
    r#"output "eDP-1".layout.shadow.on"#,
    r#"output "eDP-1".layout.shadow.softness"#,
    r#"output "eDP-1".layout.shadow.spread"#,
    r#"output "eDP-1".layout.shadow.offset"#,
    r#"output "eDP-1".layout.shadow.draw-behind-window"#,
    r#"output "eDP-1".layout.shadow.color"#,
    r#"output "eDP-1".layout.shadow.inactive-color"#,
    r#"output "eDP-1".layout.tab-indicator.off"#,
    r#"output "eDP-1".layout.tab-indicator.on"#,
    r#"output "eDP-1".layout.tab-indicator.hide-when-single-tab"#,
    r#"output "eDP-1".layout.tab-indicator.place-within-column"#,
    r#"output "eDP-1".layout.tab-indicator.hide-titles"#,
    r#"output "eDP-1".layout.tab-indicator.title-font-size"#,
    r#"output "eDP-1".layout.tab-indicator.gap"#,
    r#"output "eDP-1".layout.tab-indicator.width"#,
    r#"output "eDP-1".layout.tab-indicator.length"#,
    r#"output "eDP-1".layout.tab-indicator.position"#,
    r#"output "eDP-1".layout.tab-indicator.gaps-between-tabs"#,
    r#"output "eDP-1".layout.tab-indicator.corner-radius"#,
    r#"output "eDP-1".layout.tab-indicator.active-color"#,
    r#"output "eDP-1".layout.tab-indicator.inactive-color"#,
    r#"output "eDP-1".layout.tab-indicator.urgent-color"#,
    r#"output "eDP-1".layout.tab-indicator.active-gradient"#,
    r#"output "eDP-1".layout.tab-indicator.inactive-gradient"#,
    r#"output "eDP-1".layout.tab-indicator.urgent-gradient"#,
    r#"output "eDP-1".layout.insert-hint.off"#,
    r#"output "eDP-1".layout.insert-hint.on"#,
    r#"output "eDP-1".layout.insert-hint.color"#,
    r#"output "eDP-1".layout.insert-hint.gradient"#,
    r#"output "eDP-1".layout.struts.left"#,
    r#"output "eDP-1".layout.struts.right"#,
    r#"output "eDP-1".layout.struts.top"#,
    r#"output "eDP-1".layout.struts.bottom"#,
    r#"output "eDP-1".shader.source"#,
    r#"output "eDP-1".shader.path"#,
    r#"output "eDP-1".shader.mode"#,
    r#"output "eDP-1".shader.preset"#,
    r#"output "eDP-1".shader.pass-chain"#,
    r#"workspace "chat".open-on-output"#,
    r#"workspace "chat".hidden"#,
    r#"workspace "chat".layout.gaps"#,
    r#"workspace "chat".layout.main-axis"#,
    r#"workspace "chat".layout.center-focused-column"#,
    r#"workspace "chat".layout.always-center-single-column"#,
    r#"workspace "chat".layout.focused-window-above-floating"#,
    r#"workspace "chat".layout.default-column-display"#,
    r#"workspace "chat".layout.background-color"#,
    r#"workspace "chat".layout.default-column-width"#,
    r#"workspace "chat".layout.focus-ring.on"#,
    r#"workspace "chat".layout.focus-ring.width"#,
    r#"workspace "chat".layout.focus-ring.active-gradient"#,
    r#"workspace "chat".layout.focus-ring.rainbow-ripple"#,
    r#"workspace "chat".layout.border.on"#,
    r#"workspace "chat".layout.border.width"#,
    r#"workspace "chat".layout.border.off"#,
    r#"workspace "chat".layout.shadow.on"#,
    r#"workspace "chat".layout.shadow.softness"#,
    r#"workspace "chat".layout.shadow.inactive-color"#,
    r#"workspace "chat".layout.tab-indicator.on"#,
    r#"workspace "chat".layout.tab-indicator.hide-when-single-tab"#,
    r#"workspace "chat".layout.tab-indicator.position"#,
    r#"workspace "chat".layout.tab-indicator.length"#,
    r#"workspace "chat".layout.struts.left"#,
    r#"workspace "chat".layout.struts.right"#,
    r#"window-shaders.preset "video".source"#,
    r#"window-shaders.preset "video".path"#,
    r#"window-shaders.preset "video".mode"#,
    r#"window-shaders.preset "video".pass-chain"#,
    r#"output-shaders.preset "cinema".source"#,
    r#"output-shaders.preset "cinema".path"#,
    r#"output-shaders.preset "cinema".mode"#,
    r#"output-shaders.preset "cinema".preset"#,
    r#"output-shaders.preset "cinema".pass-chain"#,
    "global-shader.enable",
    "global-shader.source",
    "global-shader.path",
    "global-shader.mode",
    "global-shader.reads-cursor",
    "global-shader.cursor-radius",
    "global-shader.redraw",
    "global-shader.pass-chain",
    "region-shader.geometry",
    "region-shader.output",
    "region-shader.source",
    "region-shader.path",
    "region-shader.mode",
    "region-shader.pass-chain",
];

/// True when `line` opens and closes a block on itself, outside strings and
/// comments. The scanner treats such a block as opaque, so its children would
/// silently escape the coverage check.
fn has_one_line_block(line: &str) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut opened = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '/' if !quoted && chars.peek() == Some(&'/') => break,
            '{' if !quoted => {
                depth += 1;
                opened = true;
            }
            '}' if !quoted => {
                depth = depth.saturating_sub(1);
                if opened && depth == 0 {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[test]
fn the_reference_config_has_no_one_line_blocks() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    for (index, line) in text.lines().enumerate() {
        assert!(
            !has_one_line_block(line),
            "line {} is a one-line block; the scanner cannot see inside it: {line}",
            index + 1
        );
    }
}

#[test]
fn the_reference_config_parses_and_is_fully_catalogued() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    niri_config::Config::parse_mem(text).expect("the reference config must be valid niri KDL");
    let paths = loom_settings::catalog::config_paths(text).unwrap();
    assert_eq!(paths, EXPECTED_PATHS, "the reference config's key paths");
    let missing = loom_settings::catalog::uncatalogued_paths(text).unwrap();
    assert!(missing.is_empty(), "uncatalogued paths: {missing:#?}");
}

#[test]
fn the_reference_config_round_trips_through_the_catalog() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    let report = loom_settings::validate(text);
    assert!(report.ok(), "{report}");
}

/// A repeated key is an ordered list, not one row over the first entry: the
/// reference carries two of each, and editing one entry keeps the other.
#[test]
fn repeated_keys_in_the_reference_are_ordered_lists() {
    use loom_settings::nodes::{
        add_repeated_value, move_repeated_value, remove_repeated_value, repeated_values,
        set_repeated_value,
    };
    let text = include_str!("fixtures/niri-maximal.kdl");

    let drm = "debug.ignore-drm-device";
    assert_eq!(
        repeated_values(text, drm).unwrap(),
        ["/dev/dri/card1", "/dev/dri/card2"]
    );
    let workspace = r#"workspace "chat".open-on-output"#;
    assert_eq!(repeated_values(text, workspace).unwrap(), ["eDP-1", "DP-1"]);

    // Editing the second entry keeps the first; removing the first keeps the
    // second.
    let edited = set_repeated_value(text, drm, 1, "/dev/dri/card9").unwrap();
    assert_eq!(
        repeated_values(&edited, drm).unwrap(),
        ["/dev/dri/card1", "/dev/dri/card9"]
    );
    let removed = remove_repeated_value(&edited, drm, 0).unwrap();
    assert_eq!(repeated_values(&removed, drm).unwrap(), ["/dev/dri/card9"]);

    // Adding appends and moving reorders.
    let added = add_repeated_value(&removed, drm, "/dev/dri/card3").unwrap();
    let moved = move_repeated_value(&added, drm, 1, 0).unwrap();
    assert_eq!(
        repeated_values(&moved, drm).unwrap(),
        ["/dev/dri/card3", "/dev/dri/card9"]
    );

    // The edited reference is still valid niri KDL.
    niri_config::Config::parse_mem(&moved).expect("the edited reference parses");
}

/// One group of catalog rows the reference config does not exercise.
struct ReferenceException {
    reason: &'static str,
    paths: &'static [&'static str],
}

/// Catalog rows the maximal reference does not exercise, with the reason the
/// reference cannot carry them. Every path here is still parser-probed by
/// [`every_catalog_row_is_exercised_or_probed`], so an entry cannot hide a
/// bogus row: a wrong parent or a typo fails `niri_config::Config::parse_mem`.
///
/// The list is exact: a row that becomes exercised must be removed, and a new
/// unexercised row fails the test until it is either added to the reference or
/// documented here.
const REFERENCE_EXCEPTIONS: &[ReferenceException] = &[
    ReferenceException {
        reason: "block-valued row: current() reads the block's children, so an empty or absent block never reads back as a key",
        paths: &[
            "layout.default-column-width",
            "layout.preset-column-widths",
            r#"output "eDP-1".layout.default-column-width"#,
            r#"workspace "chat".layout.default-column-width"#,
            r#"workspace "chat".layout.preset-column-widths"#,
            r#"workspace "chat".layout.preset-window-heights"#,
        ],
    },
    ReferenceException {
        reason: "alternate custom-shader form: a block holds either inline source or a path reference, and the reference sets the other one",
        paths: &[
            "animations.window-close.custom-shader",
            "animations.window-open.custom-shader.path",
            "animations.window-resize.custom-shader.path",
        ],
    },
    ReferenceException {
        reason: "alternate animation form: the reference configures a different member of the same animation block (spring vs duration-ms/curve)",
        paths: &[
            "animations.workspace-switch.duration-ms",
            "animations.workspace-switch.curve",
            "animations.layer-open.spring",
            "animations.layer-close.spring",
            "animations.window-open.spring",
            "animations.window-close.spring",
            "animations.horizontal-view-movement.duration-ms",
            "animations.horizontal-view-movement.curve",
            "animations.window-movement.duration-ms",
            "animations.window-movement.curve",
            "animations.window-resize.spring",
            "animations.config-notification-open-close.duration-ms",
            "animations.config-notification-open-close.curve",
            "animations.exit-confirmation-open-close.duration-ms",
            "animations.exit-confirmation-open-close.curve",
            "animations.screenshot-ui-open.spring",
            "animations.screen-cast-picker-open-close.spring",
            "animations.overview-open-close.duration-ms",
            "animations.overview-open-close.curve",
            "animations.overview-window-resize.duration-ms",
            "animations.overview-window-resize.curve",
            "animations.grid-overview-open-close.duration-ms",
            "animations.grid-overview-open-close.curve",
            "animations.focus-ring.spring",
            "animations.magnifier.duration-ms",
            "animations.magnifier.curve",
            "animations.overview-zoom.duration-ms",
            "animations.overview-zoom.curve",
            "animations.recent-windows-close.duration-ms",
            "animations.recent-windows-close.curve",
            "animations.cursor-enlarge.duration-ms",
            "animations.cursor-enlarge.curve",
        ],
    },
    ReferenceException {
        reason: "shader row: a shader needs a source or path and niri rejects both, so the reference sets one; the probe seeds a path for the other children",
        paths: &[
            "layout.focus-ring.shader.source",
            "layout.border.shader.path",
            r#"output "eDP-1".layout.focus-ring.shader.source"#,
            r#"output "eDP-1".layout.focus-ring.shader.path"#,
            r#"output "eDP-1".layout.focus-ring.shader.enable"#,
            r#"output "eDP-1".layout.focus-ring.shader.animated"#,
            r#"output "eDP-1".layout.focus-ring.shader.speed"#,
            r#"output "eDP-1".layout.focus-ring.shader.padding"#,
            r#"output "eDP-1".layout.focus-ring.shader.draw-inside"#,
            r#"output "eDP-1".layout.focus-ring.shader.light"#,
            r#"output "eDP-1".layout.border.shader.source"#,
            r#"output "eDP-1".layout.border.shader.path"#,
            r#"output "eDP-1".layout.border.shader.enable"#,
            r#"output "eDP-1".layout.border.shader.animated"#,
            r#"output "eDP-1".layout.border.shader.speed"#,
            r#"output "eDP-1".layout.border.shader.padding"#,
            r#"output "eDP-1".layout.border.shader.draw-inside"#,
            r#"output "eDP-1".layout.border.shader.light"#,
            r#"workspace "chat".layout.focus-ring.shader.source"#,
            r#"workspace "chat".layout.focus-ring.shader.path"#,
            r#"workspace "chat".layout.focus-ring.shader.enable"#,
            r#"workspace "chat".layout.focus-ring.shader.animated"#,
            r#"workspace "chat".layout.focus-ring.shader.speed"#,
            r#"workspace "chat".layout.focus-ring.shader.padding"#,
            r#"workspace "chat".layout.focus-ring.shader.draw-inside"#,
            r#"workspace "chat".layout.focus-ring.shader.light"#,
            r#"workspace "chat".layout.border.shader.source"#,
            r#"workspace "chat".layout.border.shader.path"#,
            r#"workspace "chat".layout.border.shader.enable"#,
            r#"workspace "chat".layout.border.shader.animated"#,
            r#"workspace "chat".layout.border.shader.speed"#,
            r#"workspace "chat".layout.border.shader.padding"#,
            r#"workspace "chat".layout.border.shader.draw-inside"#,
            r#"workspace "chat".layout.border.shader.light"#,
        ],
    },
    ReferenceException {
        reason: "header property row: hdr.mode lives on the block header, and the reference's hdr block carries only luminance children",
        paths: &[r#"output "eDP-1".hdr.mode"#],
    },
    ReferenceException {
        reason: "derived workspace layout row: the reference workspace exercises only part of the LayoutPart it accepts",
        paths: &[
            r#"workspace "chat".layout.fullscreen-backdrop-color"#,
            r#"workspace "chat".layout.struts.top"#,
            r#"workspace "chat".layout.struts.bottom"#,
            r#"workspace "chat".layout.focus-ring.off"#,
            r#"workspace "chat".layout.focus-ring.active-color"#,
            r#"workspace "chat".layout.focus-ring.inactive-color"#,
            r#"workspace "chat".layout.focus-ring.urgent-color"#,
            r#"workspace "chat".layout.focus-ring.inactive-gradient"#,
            r#"workspace "chat".layout.focus-ring.urgent-gradient"#,
            r#"workspace "chat".layout.border.active-color"#,
            r#"workspace "chat".layout.border.inactive-color"#,
            r#"workspace "chat".layout.border.urgent-color"#,
            r#"workspace "chat".layout.border.active-gradient"#,
            r#"workspace "chat".layout.border.inactive-gradient"#,
            r#"workspace "chat".layout.border.urgent-gradient"#,
            r#"workspace "chat".layout.border.rainbow-ripple"#,
            r#"workspace "chat".layout.shadow.off"#,
            r#"workspace "chat".layout.shadow.spread"#,
            r#"workspace "chat".layout.shadow.offset"#,
            r#"workspace "chat".layout.shadow.color"#,
            r#"workspace "chat".layout.shadow.draw-behind-window"#,
            r#"workspace "chat".layout.tab-indicator.off"#,
            r#"workspace "chat".layout.tab-indicator.place-within-column"#,
            r#"workspace "chat".layout.tab-indicator.hide-titles"#,
            r#"workspace "chat".layout.tab-indicator.title-font-size"#,
            r#"workspace "chat".layout.tab-indicator.gap"#,
            r#"workspace "chat".layout.tab-indicator.width"#,
            r#"workspace "chat".layout.tab-indicator.gaps-between-tabs"#,
            r#"workspace "chat".layout.tab-indicator.corner-radius"#,
            r#"workspace "chat".layout.tab-indicator.active-color"#,
            r#"workspace "chat".layout.tab-indicator.inactive-color"#,
            r#"workspace "chat".layout.tab-indicator.urgent-color"#,
            r#"workspace "chat".layout.tab-indicator.active-gradient"#,
            r#"workspace "chat".layout.tab-indicator.inactive-gradient"#,
            r#"workspace "chat".layout.tab-indicator.urgent-gradient"#,
        ],
    },
];

/// A sample value that a real niri config can carry for this row.
fn sample(kind: Kind, path: &str) -> String {
    match kind {
        Kind::Float { min, .. } => format!("{}", min.max(0.5)),
        Kind::Int { min, .. } => format!("{}", min.max(10)),
        Kind::Bool { .. } | Kind::Flag => "true".to_owned(),
        // Colors are strings to the catalog but typed by niri's parser.
        Kind::Text if path.ends_with("color") => "#123456".to_owned(),
        Kind::Text if path.ends_with("custom-shader.path") => "/dev/null".to_owned(),
        Kind::Text => "sample value".to_owned(),
        Kind::Choice(choices) => choices[0].to_owned(),
        Kind::Raw if path.ends_with("default-column-width") => "proportion 0.5".to_owned(),
        Kind::Raw if path.ends_with("preset-column-widths") => {
            "proportion 0.5, fixed 640".to_owned()
        }
        Kind::Raw if path.ends_with("preset-window-heights") => {
            "proportion 0.5, fixed 720".to_owned()
        }
        Kind::Raw if path.ends_with("geometry") => "x=0 y=0 width=100 height=100".to_owned(),
        Kind::Raw if path.ends_with("light") => {
            "enable=true spread=80 intensity=1 threshold=0.5".to_owned()
        }
        Kind::Raw if path.ends_with("gradient") => {
            "from=\"#101010\" to=\"#202020\" angle=45".to_owned()
        }
        Kind::Raw if path.ends_with("rainbow-ripple") => {
            "enable=true speed=1.0 strength=0.75 brightness=1.0".to_owned()
        }
        Kind::Raw if path.ends_with("length") => "total-proportion=0.5".to_owned(),
        Kind::Raw if path.ends_with("spring") => {
            "damping-ratio=1.0 stiffness=800 epsilon=0.0001".to_owned()
        }
        Kind::Raw if path.ends_with("scroll-factor") => "vertical=1.0 horizontal=-2.0".to_owned(),
        Kind::Raw if path.ends_with("calibration-matrix") => "1.0 0.0 0.0 0.0 1.0 0.0".to_owned(),
        Kind::Raw if path.ends_with("modeline") => {
            "173.00 1920 2048 2248 2576 1080 1083 1088 1120 \"-hsync\" \"+vsync\"".to_owned()
        }
        Kind::Raw if path.ends_with(".mode") => "\"1920x1080@60.000\"".to_owned(),
        Kind::Raw if path.rsplit('.').next() == Some("preset") => {
            "\"saturation\" amount=0.5".to_owned()
        }
        Kind::Raw if path.ends_with("warp-mouse-to-focus") => "mode=\"center-xy\"".to_owned(),
        Kind::Raw if path == "input.focus-follows-mouse" => {
            "outputs-only=true max-scroll-amount=\"50%\"".to_owned()
        }
        Kind::Raw if path == "grid-overview.focus-follows-mouse" => "min-distance=8".to_owned(),
        Kind::Raw if path == "overview.zoom-presets" => "0.5 0.25 0.1".to_owned(),
        Kind::Raw if path == "grid-overview.padding" => "80".to_owned(),
        Kind::Raw if path == "agent.hide-seat-from" => "\"seat0\" \"seat1\"".to_owned(),
        Kind::Raw if path.ends_with("sticky-strip.custom-order.match") => {
            "app-id=\"sample\" title=\"^sample$\"".to_owned()
        }
        Kind::Raw => "x=0 y=5".to_owned(),
        Kind::Multiline => "pass {\n    path \"/tmp/pass.frag\"\n}".to_owned(),
        Kind::OneOfInt(allowed) => allowed.first().copied().unwrap_or_default().to_string(),
        Kind::Repeatable => "sample value".to_owned(),
    }
}

fn edit_for(kind: Kind, path: &str, value: &str) -> Edit {
    match kind {
        Kind::Flag => Edit::flag(path, value != "false"),
        Kind::Raw => Edit::raw(path, value),
        Kind::Multiline => Edit::raw(path, value),
        Kind::Repeatable => Edit::new(path, value),
        Kind::Text | Kind::Choice(_) => Edit::string(path, value),
        _ => Edit::new(path, value),
    }
}

/// Applies one catalog row to the smallest config that can carry it, then asks
/// niri's own parser to accept the result.
fn probe(path: &str, kind: Kind) -> Result<(), String> {
    let mut base = String::new();
    // A decoration shader needs a source or path before its other children
    // parse, so seed one when the probed row is a sibling.
    if path.contains(".shader.") {
        let leaf = path.rsplit('.').next().unwrap_or_default();
        if !matches!(leaf, "source" | "path" | "pass-chain") {
            let parent = path
                .rsplit_once('.')
                .map(|(parent, _)| parent)
                .unwrap_or_default();
            base = patch(
                &base,
                &Edit::string(format!("{parent}.path"), "/tmp/probe.frag"),
            )
            .map_err(|err| format!("seeding the shader path failed: {err}"))?;
        }
    }
    // `hdr.mode` is a property on the block header; the patcher cannot invent
    // the block from nothing, so start from a header that already carries it.
    if let Some(output) = path.strip_suffix(".hdr.mode") {
        base = format!("{output} {{\n    hdr mode=\"on\"\n}}\n");
    }
    let value = sample(kind, path);
    let edit = edit_for(kind, path, &value);
    let patched = patch(&base, &edit).map_err(|err| format!("patch failed: {err}"))?;
    niri_config::Config::parse_mem(&patched)
        .map(|_| ())
        .map_err(|err| format!("niri rejected the result: {err}\n{patched}"))
}

/// The reverse of `uncatalogued_paths`: no catalog row may be unaccounted for.
///
/// A row is either read back from the reference config, or it is listed in
/// [`REFERENCE_EXCEPTIONS`] and probed against niri's parser. Without the
/// probe, a row with a wrong parent or a typo beside the correct entry would
/// pass every other test, because the reference only proves reference ⊆
/// catalog.
#[test]
fn every_catalog_row_is_exercised_or_probed() {
    let text = include_str!("fixtures/niri-maximal.kdl");

    let mut exceptions = std::collections::BTreeMap::new();
    for exception in REFERENCE_EXCEPTIONS {
        for path in exception.paths {
            let previous = exceptions.insert(*path, exception.reason);
            assert!(previous.is_none(), "{path} is listed twice");
        }
    }

    let catalog = catalog_for(text);
    let unexercised: Vec<_> = catalog
        .iter()
        .filter(|spec| current(text, &spec.path).unwrap().is_none())
        .collect();

    let undocumented: Vec<_> = unexercised
        .iter()
        .filter(|spec| !exceptions.contains_key(spec.path.as_str()))
        .map(|spec| spec.path.as_str())
        .collect();
    assert!(
        undocumented.is_empty(),
        "catalog rows the reference does not exercise and no exception documents: {undocumented:#?}"
    );

    let stale: Vec<_> = exceptions
        .keys()
        .filter(|path| !unexercised.iter().any(|spec| spec.path == **path))
        .collect();
    assert!(
        stale.is_empty(),
        "exceptions the reference now exercises (remove them): {stale:#?}"
    );

    for spec in &unexercised {
        let reason = exceptions[spec.path.as_str()];
        probe(&spec.path, spec.kind).unwrap_or_else(|err| {
            panic!(
                "{} is not present in the reference and failed its parser probe \
                 (exception reason: {reason}):\n{err}",
                spec.path
            )
        });
    }
}
