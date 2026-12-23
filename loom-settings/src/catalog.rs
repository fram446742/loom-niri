//! The settings catalog: which niri keys the frontend and CLI know about.
//!
//! [CATALOG] holds global settings. [catalog_for] expands it with one copy
//! of each output-specific setting per output "<name>" block found in the
//! config, one copy of each keyboard setting per `keyboard "<device>"` block,
//! plus workspace and shader-preset settings for every named
//! `workspace`/`preset` block, so the GUI can edit the blocks that exist.

use crate::{PatchError, Segment, scan};

/// One entry in the settings catalog.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Float {
        min: f64,
        max: f64,
        /// niri's effective default when the key is absent. `None` keeps the
        /// control's minimum, for values whose default depends on the device
        /// or display.
        default: Option<f64>,
    },
    Int {
        min: i64,
        max: i64,
        /// niri's effective default when the key is absent. `None` keeps the
        /// control's minimum.
        default: Option<i64>,
    },
    Bool {
        /// niri's effective default when the key is absent: a switch for a
        /// default-true setting must show on, not off.
        default: bool,
    },
    /// A bare flag: present means enabled.
    Flag,
    Text,
    Choice(&'static [&'static str]),
    /// A raw KDL fragment, written without quoting (for example
    /// x=0 y=5 or proportion 0.5).
    Raw,
    /// A multi-line raw KDL fragment edited as one block, such as a shader
    /// pass chain. The GUI shows a text view; the CLI needs `--raw`.
    Multiline,
    /// An integer restricted to an explicit set of allowed values, such as
    /// `max-bpc` (6, 8, 10, 12, 14 and 16).
    OneOfInt(&'static [i64]),
    /// A key niri accepts more than once: one ordered list of values instead
    /// of a single row that would edit only the first occurrence.
    Repeatable,
}

impl Kind {
    /// The value niri uses when the key is absent, as KDL text.
    pub fn default_value(self) -> Option<String> {
        match self {
            Kind::Bool { default } => Some(default.to_string()),
            Kind::Int { default, .. } => default.map(|value| value.to_string()),
            Kind::Float { default, .. } => default.map(|value| format!("{value}")),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SettingSpec {
    pub path: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub section: &'static str,
}

/// A setting path resolved against a concrete config (output names filled in).
#[derive(Debug, Clone, PartialEq)]
pub struct OwnedSetting {
    pub path: String,
    pub label: String,
    pub help: &'static str,
    pub kind: Kind,
    pub section: &'static str,
}

/// Settings that are valid for any niri config, independent of outputs.
pub const CATALOG: &[SettingSpec] = &[
    // ---------------------------------------------------------------- layout
    SettingSpec {
        path: "layout.gaps",
        label: "Gaps",
        help: "Logical pixels between windows (fractional values allowed).",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(16.0),
        },
        section: "Layout",
    },
    SettingSpec {
        path: "layout.main-axis",
        label: "Main axis",
        help: "Direction columns are laid out and scrolled.",
        kind: Kind::Choice(&["horizontal", "vertical"]),
        section: "Layout",
    },
    SettingSpec {
        path: "layout.center-focused-column",
        label: "Center focused column",
        help: "Whether the focused column is centered.",
        kind: Kind::Choice(&["never", "always", "on-overflow"]),
        section: "Layout",
    },
    SettingSpec {
        path: "layout.always-center-single-column",
        label: "Always center single column",
        help: "Center a lone column regardless of center-focused-column.",
        kind: Kind::Flag,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.empty-workspace-above-first",
        label: "Empty workspace above first",
        help: "Start the workspace list with an empty workspace.",
        kind: Kind::Flag,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.focused-window-above-floating",
        label: "Focused window above floating",
        help: "Raise a focused tiled window above floating windows.",
        kind: Kind::Flag,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.default-column-display",
        label: "Default column display",
        help: "Display mode for new columns.",
        kind: Kind::Choice(&["normal", "tabbed"]),
        section: "Layout",
    },
    SettingSpec {
        path: "layout.background-color",
        label: "Background color",
        help: "Workspace background color, for example #003300.",
        kind: Kind::Text,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.fullscreen-backdrop-color",
        label: "Fullscreen backdrop color",
        help: "Backdrop color behind fullscreen windows.",
        kind: Kind::Text,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.default-column-width",
        label: "Default column width",
        help: "Raw size: proportion 0.5, fixed 640, or empty to let windows decide.",
        kind: Kind::Raw,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.preset-column-widths",
        label: "Preset column widths",
        help: "Comma-separated sizes, for example proportion 0.5, fixed 640.",
        kind: Kind::Raw,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.preset-window-heights",
        label: "Preset window heights",
        help: "Comma-separated heights, for example proportion 0.5, fixed 720.",
        kind: Kind::Raw,
        section: "Layout",
    },
    SettingSpec {
        path: "layout.struts.left",
        label: "Strut left",
        help: "Reserved space at the left edge; negative emulates outer gaps.",
        kind: Kind::Float {
            min: -65535.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Layout / Struts",
    },
    SettingSpec {
        path: "layout.struts.right",
        label: "Strut right",
        help: "Reserved space at the right edge.",
        kind: Kind::Float {
            min: -65535.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Layout / Struts",
    },
    SettingSpec {
        path: "layout.struts.top",
        label: "Strut top",
        help: "Reserved space at the top edge.",
        kind: Kind::Float {
            min: -65535.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Layout / Struts",
    },
    SettingSpec {
        path: "layout.struts.bottom",
        label: "Strut bottom",
        help: "Reserved space at the bottom edge.",
        kind: Kind::Float {
            min: -65535.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Layout / Struts",
    },
    SettingSpec {
        path: "layout.focus-ring.off",
        label: "Focus ring disabled",
        help: "Draw no focus ring; the legacy counterpart of `on`.",
        kind: Kind::Flag,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.on",
        label: "Focus ring enabled",
        help: "Draw the focus ring.",
        kind: Kind::Flag,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.width",
        label: "Focus ring width",
        help: "Thickness of the focus ring in logical pixels (fractional values allowed).",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(4.0),
        },
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.active-color",
        label: "Focus ring active color",
        help: "Color of the focused window's ring.",
        kind: Kind::Text,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.inactive-color",
        label: "Focus ring inactive color",
        help: "Color of unfocused windows' rings.",
        kind: Kind::Text,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.urgent-color",
        label: "Focus ring urgent color",
        help: "Color of urgent windows' rings.",
        kind: Kind::Text,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.active-gradient",
        label: "Focus ring active gradient",
        help: "Gradient properties, for example from=\"#80c8ff\" to=\"#bbddff\" angle=45.",
        kind: Kind::Raw,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.inactive-gradient",
        label: "Focus ring inactive gradient",
        help: "Gradient for unfocused windows' rings; takes precedence over the color.",
        kind: Kind::Raw,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.urgent-gradient",
        label: "Focus ring urgent gradient",
        help: "Gradient for urgent windows' rings; takes precedence over the color.",
        kind: Kind::Raw,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.focus-ring.rainbow-ripple",
        label: "Focus ring rainbow ripple",
        help: "Rainbow ripple properties, for example enable=true speed=1.0 strength=0.75 brightness=1.0.",
        kind: Kind::Raw,
        section: "Layout / Focus ring",
    },
    SettingSpec {
        path: "layout.border.off",
        label: "Border disabled",
        help: "Draw no border; the legacy counterpart of `on`.",
        kind: Kind::Flag,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.on",
        label: "Border enabled",
        help: "Draw borders around windows.",
        kind: Kind::Flag,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.width",
        label: "Border width",
        help: "Thickness of window borders in logical pixels (fractional values allowed).",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(4.0),
        },
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.active-color",
        label: "Border active color",
        help: "Color of the focused window's border.",
        kind: Kind::Text,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.inactive-color",
        label: "Border inactive color",
        help: "Color of unfocused windows' borders.",
        kind: Kind::Text,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.urgent-color",
        label: "Border urgent color",
        help: "Color of urgent windows' borders.",
        kind: Kind::Text,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.active-gradient",
        label: "Border active gradient",
        help: "Gradient properties, for example from=\"#ffbb66\" to=\"#ffc880\" angle=45.",
        kind: Kind::Raw,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.inactive-gradient",
        label: "Border inactive gradient",
        help: "Gradient for unfocused windows' borders; takes precedence over the color.",
        kind: Kind::Raw,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.urgent-gradient",
        label: "Border urgent gradient",
        help: "Gradient for urgent windows' borders; takes precedence over the color.",
        kind: Kind::Raw,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.border.rainbow-ripple",
        label: "Border rainbow ripple",
        help: "Rainbow ripple properties, for example enable=true speed=1.0 strength=0.75 brightness=1.0.",
        kind: Kind::Raw,
        section: "Layout / Border",
    },
    SettingSpec {
        path: "layout.shadow.off",
        label: "Shadow disabled",
        help: "Draw no window shadows; the legacy counterpart of `on`.",
        kind: Kind::Flag,
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.shadow.on",
        label: "Shadow enabled",
        help: "Draw window shadows.",
        kind: Kind::Flag,
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.shadow.softness",
        label: "Shadow softness",
        help: "Blur radius of the shadow.",
        kind: Kind::Float {
            min: 0.0,
            max: 1024.0,
            default: Some(30.0),
        },
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.shadow.spread",
        label: "Shadow spread",
        help: "Shadow size added around the window.",
        kind: Kind::Float {
            min: -1024.0,
            max: 1024.0,
            default: Some(5.0),
        },
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.shadow.offset",
        label: "Shadow offset",
        help: "Raw offset, for example x=0 y=5.",
        kind: Kind::Raw,
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.shadow.color",
        label: "Shadow color",
        help: "Shadow color, for example #00000070.",
        kind: Kind::Text,
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.shadow.inactive-color",
        label: "Shadow inactive color",
        help: "Shadow color for inactive windows; defaults to a more transparent `color`.",
        kind: Kind::Text,
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.shadow.draw-behind-window",
        label: "Shadow behind window",
        help: "Draw the shadow behind translucent windows.",
        kind: Kind::Bool { default: false },
        section: "Layout / Shadow",
    },
    SettingSpec {
        path: "layout.insert-hint.off",
        label: "Insert hint disabled",
        help: "Draw no column insert hint; the legacy counterpart of `on`.",
        kind: Kind::Flag,
        section: "Layout / Insert hint",
    },
    SettingSpec {
        path: "layout.insert-hint.on",
        label: "Insert hint enabled",
        help: "Show the column insert hint.",
        kind: Kind::Flag,
        section: "Layout / Insert hint",
    },
    SettingSpec {
        path: "layout.insert-hint.color",
        label: "Insert hint color",
        help: "Color of the insert hint, for example #ffc87f80.",
        kind: Kind::Text,
        section: "Layout / Insert hint",
    },
    SettingSpec {
        path: "layout.insert-hint.gradient",
        label: "Insert hint gradient",
        help: "Gradient properties, for example from=\"#ffbb6680\" to=\"#ffc88080\" angle=45.",
        kind: Kind::Raw,
        section: "Layout / Insert hint",
    },
    SettingSpec {
        path: "layout.tab-indicator.off",
        label: "Tab indicator disabled",
        help: "Hide the tab indicator; the legacy counterpart of `on`.",
        kind: Kind::Flag,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.on",
        label: "Tab indicator enabled",
        help: "Show the tab indicator next to tabbed columns.",
        kind: Kind::Flag,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.hide-when-single-tab",
        label: "Hide with a single tab",
        help: "Hide the indicator for tabbed columns with only one window.",
        kind: Kind::Flag,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.place-within-column",
        label: "Place within column",
        help: "Include the indicator in column sizing instead of overlaying neighbours.",
        kind: Kind::Flag,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.hide-titles",
        label: "Hide tab titles",
        help: "Hide the window titles drawn on grouped tabs.",
        kind: Kind::Flag,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.title-font-size",
        label: "Tab title font size",
        help: "Window title font size in logical pixels.",
        kind: Kind::Float {
            min: 1.0,
            max: 512.0,
            default: Some(12.0),
        },
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.gap",
        label: "Tab indicator gap",
        help: "Gap between the indicator and the window; may be negative.",
        kind: Kind::Float {
            min: -65535.0,
            max: 65535.0,
            default: Some(5.0),
        },
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.width",
        label: "Tab indicator width",
        help: "Thickness of the indicator in logical pixels.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(4.0),
        },
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.length",
        label: "Tab indicator length",
        help: "Length properties, for example total-proportion=0.5.",
        kind: Kind::Raw,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.position",
        label: "Tab indicator position",
        help: "Position of the indicator relative to the window.",
        kind: Kind::Choice(&["left", "right", "top", "bottom"]),
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.gaps-between-tabs",
        label: "Gaps between tabs",
        help: "Gap between individual tabs in logical pixels.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.corner-radius",
        label: "Tab corner radius",
        help: "Rounded corner radius for tabs in the indicator.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.active-color",
        label: "Tab active color",
        help: "Color override for the active tab.",
        kind: Kind::Text,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.inactive-color",
        label: "Tab inactive color",
        help: "Color override for inactive tabs.",
        kind: Kind::Text,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.urgent-color",
        label: "Tab urgent color",
        help: "Color override for urgent tabs.",
        kind: Kind::Text,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.active-gradient",
        label: "Tab active gradient",
        help: "Gradient properties for the active tab, for example from=\"#80c8ff\" to=\"#bbddff\".",
        kind: Kind::Raw,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.inactive-gradient",
        label: "Tab inactive gradient",
        help: "Gradient properties for inactive tabs.",
        kind: Kind::Raw,
        section: "Layout / Tab indicator",
    },
    SettingSpec {
        path: "layout.tab-indicator.urgent-gradient",
        label: "Tab urgent gradient",
        help: "Gradient properties for urgent tabs.",
        kind: Kind::Raw,
        section: "Layout / Tab indicator",
    },
    // ----------------------------------------------------------------- input
    SettingSpec {
        path: "input.keyboard.repeat-delay",
        label: "Keyboard repeat delay",
        help: "Milliseconds before key repeat starts.",
        kind: Kind::Int {
            min: 0,
            max: 2000,
            default: Some(600),
        },
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.repeat-rate",
        label: "Keyboard repeat rate",
        help: "Repeats per second.",
        kind: Kind::Int {
            min: 1,
            max: 500,
            default: Some(25),
        },
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.track-layout",
        label: "Track layout",
        help: "Whether the active layout follows the focused window.",
        kind: Kind::Choice(&["global", "window"]),
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.numlock",
        label: "Numlock",
        help: "Enable numlock on startup.",
        kind: Kind::Flag,
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.xkb.layout",
        label: "Keyboard layout",
        help: "XKB layout, for example us or us,de.",
        kind: Kind::Text,
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.xkb.variant",
        label: "Keyboard variant",
        help: "XKB variant, for example colemak_dh_ortho.",
        kind: Kind::Text,
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.xkb.options",
        label: "Keyboard options",
        help: "XKB options, for example compose:ralt,ctrl:nocaps.",
        kind: Kind::Text,
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.xkb.model",
        label: "Keyboard model",
        help: "XKB model (usually empty).",
        kind: Kind::Text,
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.xkb.rules",
        label: "Keyboard rules",
        help: "XKB rules file (usually empty).",
        kind: Kind::Text,
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.keyboard.xkb.file",
        label: "Keyboard keymap file",
        help: "Path to a complete .xkb keymap; overrides other xkb options.",
        kind: Kind::Text,
        section: "Input / Keyboard",
    },
    SettingSpec {
        path: "input.touchpad.off",
        label: "Touchpad disabled",
        help: "Disable the touchpad.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.tap",
        label: "Touchpad tap to click",
        help: "Enable tap-to-click.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.dwt",
        label: "Disable while typing",
        help: "Ignore touchpad input while typing.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.dwtp",
        label: "Disable while trackpointing",
        help: "Ignore touchpad input while using the trackpoint.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.drag",
        label: "Touchpad drag",
        help: "Enable drag with the touchpad.",
        kind: Kind::Bool { default: false },
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.drag-lock",
        label: "Touchpad drag lock",
        help: "Keep dragging after lifting the finger.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.natural-scroll",
        label: "Touchpad natural scroll",
        help: "Scroll direction follows finger movement.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.accel-speed",
        label: "Touchpad acceleration",
        help: "Acceleration speed from -1 to 1.",
        kind: Kind::Float {
            min: -1.0,
            max: 1.0,
            default: Some(0.0),
        },
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.accel-profile",
        label: "Touchpad acceleration profile",
        help: "Adaptive or flat acceleration.",
        kind: Kind::Choice(&["adaptive", "flat"]),
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.scroll-method",
        label: "Touchpad scroll method",
        help: "How the touchpad scrolls.",
        kind: Kind::Choice(&["no-scroll", "two-finger", "edge", "on-button-down"]),
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.scroll-button",
        label: "Touchpad scroll button",
        help: "Evdev button used for button scrolling.",
        kind: Kind::Int {
            min: 0,
            max: 0xffff,
            default: None,
        },
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.scroll-button-lock",
        label: "Touchpad scroll button lock",
        help: "Keep button scrolling active until pressed again.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.tap-button-map",
        label: "Touchpad tap button map",
        help: "Button order for tap-to-click.",
        kind: Kind::Choice(&["left-right-middle", "left-middle-right"]),
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.click-method",
        label: "Touchpad click method",
        help: "Clickfinger or button areas.",
        kind: Kind::Choice(&["clickfinger", "button-areas"]),
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.left-handed",
        label: "Touchpad left handed",
        help: "Swap primary and secondary buttons.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.disabled-on-external-mouse",
        label: "Disable touchpad with mouse",
        help: "Disable the touchpad while an external mouse is connected.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.middle-emulation",
        label: "Touchpad middle emulation",
        help: "Emulate the middle button with left+right clicks.",
        kind: Kind::Flag,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.pinch-sensitivity",
        label: "Touchpad pinch sensitivity",
        help: "Multiplier for pinch gestures.",
        kind: Kind::Float {
            min: 0.0,
            max: 100.0,
            default: Some(1.0),
        },
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.touchpad.scroll-factor",
        label: "Touchpad scroll factor",
        help: "Raw factor, for example vertical=1.0 horizontal=-2.0.",
        kind: Kind::Raw,
        section: "Input / Touchpad",
    },
    SettingSpec {
        path: "input.mouse.off",
        label: "Mouse disabled",
        help: "Disable all mice.",
        kind: Kind::Flag,
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.natural-scroll",
        label: "Mouse natural scroll",
        help: "Reverse the scroll direction.",
        kind: Kind::Flag,
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.accel-speed",
        label: "Mouse acceleration",
        help: "Acceleration speed from -1 to 1.",
        kind: Kind::Float {
            min: -1.0,
            max: 1.0,
            default: Some(0.0),
        },
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.accel-profile",
        label: "Mouse acceleration profile",
        help: "Adaptive or flat acceleration.",
        kind: Kind::Choice(&["adaptive", "flat"]),
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.scroll-method",
        label: "Mouse scroll method",
        help: "How the mouse scrolls.",
        kind: Kind::Choice(&["no-scroll", "two-finger", "edge", "on-button-down"]),
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.scroll-button",
        label: "Mouse scroll button",
        help: "Evdev button used for button scrolling.",
        kind: Kind::Int {
            min: 0,
            max: 0xffff,
            default: None,
        },
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.scroll-button-lock",
        label: "Mouse scroll button lock",
        help: "Keep button scrolling active until pressed again.",
        kind: Kind::Flag,
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.left-handed",
        label: "Mouse left handed",
        help: "Swap primary and secondary buttons.",
        kind: Kind::Flag,
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.middle-emulation",
        label: "Mouse middle emulation",
        help: "Emulate the middle button with left+right clicks.",
        kind: Kind::Flag,
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.mouse.scroll-factor",
        label: "Mouse scroll factor",
        help: "Raw factor, for example 1.5 or vertical=1.0 horizontal=-2.0.",
        kind: Kind::Raw,
        section: "Input / Mouse",
    },
    SettingSpec {
        path: "input.trackpoint.off",
        label: "Trackpoint disabled",
        help: "Disable the trackpoint.",
        kind: Kind::Flag,
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.natural-scroll",
        label: "Trackpoint natural scroll",
        help: "Reverse the scroll direction.",
        kind: Kind::Flag,
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.accel-speed",
        label: "Trackpoint acceleration",
        help: "Acceleration speed from -1 to 1.",
        kind: Kind::Float {
            min: -1.0,
            max: 1.0,
            default: Some(0.0),
        },
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.accel-profile",
        label: "Trackpoint acceleration profile",
        help: "Adaptive or flat acceleration.",
        kind: Kind::Choice(&["adaptive", "flat"]),
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.scroll-method",
        label: "Trackpoint scroll method",
        help: "How the trackpoint scrolls.",
        kind: Kind::Choice(&["no-scroll", "two-finger", "edge", "on-button-down"]),
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.scroll-button",
        label: "Trackpoint scroll button",
        help: "Evdev button used for button scrolling.",
        kind: Kind::Int {
            min: 0,
            max: 0xffff,
            default: None,
        },
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.scroll-button-lock",
        label: "Trackpoint scroll button lock",
        help: "Keep button scrolling active until pressed again.",
        kind: Kind::Flag,
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.left-handed",
        label: "Trackpoint left handed",
        help: "Swap primary and secondary buttons.",
        kind: Kind::Flag,
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackpoint.middle-emulation",
        label: "Trackpoint middle emulation",
        help: "Emulate the middle button with left+right clicks.",
        kind: Kind::Flag,
        section: "Input / Trackpoint",
    },
    SettingSpec {
        path: "input.trackball.off",
        label: "Trackball disabled",
        help: "Disable the trackball.",
        kind: Kind::Flag,
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.natural-scroll",
        label: "Trackball natural scroll",
        help: "Reverse the scroll direction.",
        kind: Kind::Flag,
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.accel-speed",
        label: "Trackball acceleration",
        help: "Acceleration speed from -1 to 1.",
        kind: Kind::Float {
            min: -1.0,
            max: 1.0,
            default: Some(0.0),
        },
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.accel-profile",
        label: "Trackball acceleration profile",
        help: "Adaptive or flat acceleration.",
        kind: Kind::Choice(&["adaptive", "flat"]),
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.scroll-method",
        label: "Trackball scroll method",
        help: "How the trackball scrolls.",
        kind: Kind::Choice(&["no-scroll", "two-finger", "edge", "on-button-down"]),
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.scroll-button",
        label: "Trackball scroll button",
        help: "Evdev button used for button scrolling.",
        kind: Kind::Int {
            min: 0,
            max: 0xffff,
            default: None,
        },
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.scroll-button-lock",
        label: "Trackball scroll button lock",
        help: "Keep button scrolling active until pressed again.",
        kind: Kind::Flag,
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.left-handed",
        label: "Trackball left handed",
        help: "Swap primary and secondary buttons.",
        kind: Kind::Flag,
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.trackball.middle-emulation",
        label: "Trackball middle emulation",
        help: "Emulate the middle button with left+right clicks.",
        kind: Kind::Flag,
        section: "Input / Trackball",
    },
    SettingSpec {
        path: "input.touch.off",
        label: "Touch disabled",
        help: "Disable touch input.",
        kind: Kind::Flag,
        section: "Input / Touch",
    },
    SettingSpec {
        path: "input.touch.calibration-matrix",
        label: "Touch calibration matrix",
        help: "Raw six-number calibration matrix.",
        kind: Kind::Raw,
        section: "Input / Touch",
    },
    SettingSpec {
        path: "input.touch.map-to-output",
        label: "Touch mapped to output",
        help: "Map touch input to one output, for example eDP-1.",
        kind: Kind::Text,
        section: "Input / Touch",
    },
    SettingSpec {
        path: "input.tablet.off",
        label: "Tablet disabled",
        help: "Disable tablet input.",
        kind: Kind::Flag,
        section: "Input / Tablet",
    },
    SettingSpec {
        path: "input.tablet.map-to-output",
        label: "Tablet mapped to output",
        help: "Map tablet input to one output.",
        kind: Kind::Text,
        section: "Input / Tablet",
    },
    SettingSpec {
        path: "input.tablet.map-to-focused-output",
        label: "Tablet map to focused output",
        help: "Map tablet input to the focused output.",
        kind: Kind::Flag,
        section: "Input / Tablet",
    },
    SettingSpec {
        path: "input.tablet.map-to-focused-window",
        label: "Tablet map to focused window",
        help: "Map tablet input to the focused window.",
        kind: Kind::Flag,
        section: "Input / Tablet",
    },
    SettingSpec {
        path: "input.tablet.left-handed",
        label: "Tablet left handed",
        help: "Swap tablet buttons or orientation.",
        kind: Kind::Flag,
        section: "Input / Tablet",
    },
    SettingSpec {
        path: "input.tablet.calibration-matrix",
        label: "Tablet calibration matrix",
        help: "Raw six-number calibration matrix.",
        kind: Kind::Raw,
        section: "Input / Tablet",
    },
    SettingSpec {
        path: "input.disable-power-key-handling",
        label: "Disable power key handling",
        help: "Let logind handle the power key.",
        kind: Kind::Flag,
        section: "Input / Global",
    },
    SettingSpec {
        path: "input.warp-mouse-to-focus",
        label: "Warp mouse to focus",
        help: "Move the cursor to the newly focused window; raw properties such as mode=\"center-xy\".",
        kind: Kind::Raw,
        section: "Input / Global",
    },
    SettingSpec {
        path: "input.focus-follows-mouse",
        label: "Focus follows mouse",
        help: "Focus windows under the cursor; raw properties such as outputs-only=true max-scroll-amount=\"50%\".",
        kind: Kind::Raw,
        section: "Input / Global",
    },
    SettingSpec {
        path: "input.confine-mouse-to-fullscreen",
        label: "Confine mouse to fullscreen",
        help: "Keep the cursor inside fullscreen windows.",
        kind: Kind::Flag,
        section: "Input / Global",
    },
    SettingSpec {
        path: "input.workspace-auto-back-and-forth",
        label: "Workspace auto back and forth",
        help: "Repeating a workspace switch returns to the previous workspace.",
        kind: Kind::Flag,
        section: "Input / Global",
    },
    SettingSpec {
        path: "input.mod-key",
        label: "Mod key",
        help: "Key used for the Mod modifier, for example Super.",
        kind: Kind::Text,
        section: "Input / Global",
    },
    SettingSpec {
        path: "input.mod-key-nested",
        label: "Mod key (nested)",
        help: "Key used for Mod when niri runs nested.",
        kind: Kind::Text,
        section: "Input / Global",
    },
    // ------------------------------------------------------------- animations
    SettingSpec {
        path: "animations.off",
        label: "Animations disabled",
        help: "Turn off all animations.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.slowdown",
        label: "Animation slowdown",
        help: "Multiplier for animation durations.",
        kind: Kind::Float {
            min: 0.1,
            max: 10.0,
            default: Some(1.0),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-open.duration-ms",
        label: "Window open duration",
        help: "Opening animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: Some(150),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-open.curve",
        label: "Window open curve",
        help: "Easing curve, for example ease-out-expo.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-close.duration-ms",
        label: "Window close duration",
        help: "Closing animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: Some(150),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-close.curve",
        label: "Window close curve",
        help: "Easing curve for closing windows.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.focus-ring.duration-ms",
        label: "Focus ring duration",
        help: "Focus ring animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: Some(300),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-movement.spring",
        label: "Window movement spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.enable",
        label: "Drag physics enabled",
        help: "Opt into the elastic drag sheet; without it, window movement is rigid.",
        kind: Kind::Bool { default: true },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.stiffness",
        label: "Drag physics stiffness",
        help: "Spring stiffness of the elastic sheet.",
        kind: Kind::Float {
            min: 1.0,
            max: 1000.0,
            default: Some(36.0),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.coupling",
        label: "Drag physics coupling",
        help: "How strongly neighbouring sheet points pull on each other.",
        kind: Kind::Float {
            min: 0.0,
            max: 500.0,
            default: Some(100.0),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.damping",
        label: "Drag physics damping",
        help: "How quickly the sheet settles.",
        kind: Kind::Float {
            min: 0.0,
            max: 60.0,
            default: Some(6.5),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.pointer-response",
        label: "Drag physics pointer response",
        help: "How much the sheet follows the pointer.",
        kind: Kind::Float {
            min: 0.0,
            max: 10.0,
            default: Some(2.0),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.stiffness-gradient",
        label: "Drag physics stiffness gradient",
        help: "Stiffness change across the sheet, from -1 to 1.",
        kind: Kind::Float {
            min: -1.0,
            max: 1.0,
            default: Some(0.0),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.lag-gradient",
        label: "Drag physics lag gradient",
        help: "Lag change across the sheet, from -1 to 4.",
        kind: Kind::Float {
            min: -1.0,
            max: 4.0,
            default: Some(0.0),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.downward-pull",
        label: "Drag physics downward pull",
        help: "Constant downward pull on the sheet.",
        kind: Kind::Float {
            min: 0.0,
            max: 50.0,
            default: Some(0.0),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.motion-gain",
        label: "Drag physics motion gain",
        help: "How much window motion feeds into the sheet.",
        kind: Kind::Float {
            min: 0.0,
            max: 32.0,
            default: Some(8.0),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.window-movement.drag-physics.decay",
        label: "Drag physics decay",
        help: "How fast the sheet's motion decays.",
        kind: Kind::Float {
            min: 0.0,
            max: 30.0,
            default: Some(2.8),
        },
        section: "Animations / Drag physics",
    },
    SettingSpec {
        path: "animations.overview-open-close.spring",
        label: "Overview open/close spring",
        help: "Spring parameters for the overview and working-area changes, when a bar shows or hides.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-window-resize.spring",
        label: "Overview/working-area resize spring",
        help: "Overrides the spring for workspace reflow when struts change, for example damping-ratio=1.0 stiffness=900 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.on",
        label: "Animations enabled",
        help: "Turn animations back on; overrides an earlier `off`.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.workspace-switch.off",
        label: "Workspace switch off",
        help: "Disable the workspace switch animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.workspace-switch.spring",
        label: "Workspace switch spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=1000 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-open.off",
        label: "Layer open off",
        help: "Disable the layer open animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-open.duration-ms",
        label: "Layer open duration",
        help: "Layer open animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: Some(0),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-open.curve",
        label: "Layer open curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-close.off",
        label: "Layer close off",
        help: "Disable the layer close animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-close.duration-ms",
        label: "Layer close duration",
        help: "Layer close animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: Some(0),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-close.curve",
        label: "Layer close curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-open.off",
        label: "Window open off",
        help: "Disable the window open animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-open.custom-shader",
        label: "Window open custom shader",
        help: "Inline GLSL for the window open animation, or a path property in the raw editor.",
        kind: Kind::Text,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-close.off",
        label: "Window close off",
        help: "Disable the window close animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-close.custom-shader",
        label: "Window close custom shader",
        help: "Inline GLSL for the window close animation, or a path property in the raw editor.",
        kind: Kind::Text,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.horizontal-view-movement.off",
        label: "Horizontal view movement off",
        help: "Disable the horizontal view movement animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.horizontal-view-movement.spring",
        label: "Horizontal view movement spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-movement.off",
        label: "Window movement off",
        help: "Disable the window movement animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-resize.off",
        label: "Window resize off",
        help: "Disable the window resize animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-resize.duration-ms",
        label: "Window resize duration",
        help: "Window resize animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-resize.curve",
        label: "Window resize curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-resize.custom-shader",
        label: "Window resize custom shader",
        help: "Inline GLSL for the window resize animation, or a path property in the raw editor.",
        kind: Kind::Text,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.config-notification-open-close.off",
        label: "Config notification off",
        help: "Disable the config notification animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.config-notification-open-close.spring",
        label: "Config notification spring",
        help: "Spring parameters, for example damping-ratio=0.6 stiffness=1000 epsilon=0.001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.exit-confirmation-open-close.off",
        label: "Exit confirmation off",
        help: "Disable the exit confirmation animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.exit-confirmation-open-close.spring",
        label: "Exit confirmation spring",
        help: "Spring parameters, for example damping-ratio=0.6 stiffness=500 epsilon=0.01.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screenshot-ui-open.off",
        label: "Screenshot UI off",
        help: "Disable the screenshot UI animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screenshot-ui-open.duration-ms",
        label: "Screenshot UI duration",
        help: "Screenshot UI animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: Some(200),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screenshot-ui-open.curve",
        label: "Screenshot UI curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screen-cast-picker-open-close.off",
        label: "Screen cast picker off",
        help: "Disable the screen cast picker animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screen-cast-picker-open-close.duration-ms",
        label: "Screen cast picker duration",
        help: "Screen cast picker animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: Some(200),
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screen-cast-picker-open-close.curve",
        label: "Screen cast picker curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-open-close.off",
        label: "Overview open/close off",
        help: "Disable the overview open/close animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-window-resize.off",
        label: "Overview/working-area resize off",
        help: "Disable the overview and working-area resize animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.grid-overview-open-close.off",
        label: "Grid overview open/close off",
        help: "Disable the grid overview open/close animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.grid-overview-open-close.spring",
        label: "Grid overview open/close spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.focus-ring.off",
        label: "Focus ring animation off",
        help: "Disable the focus ring animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.focus-ring.curve",
        label: "Focus ring curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.magnifier.off",
        label: "Magnifier animation off",
        help: "Disable the magnifier animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.magnifier.spring",
        label: "Magnifier spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-zoom.off",
        label: "Overview zoom off",
        help: "Disable the overview zoom animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-zoom.spring",
        label: "Overview zoom spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.recent-windows-close.off",
        label: "Recent windows close off",
        help: "Disable the recent windows close animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.recent-windows-close.spring",
        label: "Recent windows close spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.cursor-enlarge.off",
        label: "Cursor enlarge off",
        help: "Disable the cursor enlarge animation.",
        kind: Kind::Flag,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.cursor-enlarge.spring",
        label: "Cursor enlarge spring",
        help: "Spring parameters, for example damping-ratio=0.82 stiffness=400 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.workspace-switch.duration-ms",
        label: "Workspace switch duration",
        help: "Workspace switch animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.workspace-switch.curve",
        label: "Workspace switch curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-open.spring",
        label: "Layer open spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.layer-close.spring",
        label: "Layer close spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-open.spring",
        label: "Window open spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-open.custom-shader.path",
        label: "Window open custom shader path",
        help: "Path to a .frag file for the open animation; distinct from inline source.",
        kind: Kind::Text,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-close.spring",
        label: "Window close spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-close.custom-shader.path",
        label: "Window close custom shader path",
        help: "Path to a .frag file for the close animation; distinct from inline source.",
        kind: Kind::Text,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.horizontal-view-movement.duration-ms",
        label: "Horizontal view movement duration",
        help: "Horizontal view movement animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.horizontal-view-movement.curve",
        label: "Horizontal view movement curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-movement.duration-ms",
        label: "Window movement duration",
        help: "Window movement animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-movement.curve",
        label: "Window movement curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-resize.spring",
        label: "Window resize spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.window-resize.custom-shader.path",
        label: "Window resize custom shader path",
        help: "Path to a .frag file for the resize animation; distinct from inline source.",
        kind: Kind::Text,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.config-notification-open-close.duration-ms",
        label: "Config notification duration",
        help: "Config notification animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.config-notification-open-close.curve",
        label: "Config notification curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.exit-confirmation-open-close.duration-ms",
        label: "Exit confirmation duration",
        help: "Exit confirmation animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.exit-confirmation-open-close.curve",
        label: "Exit confirmation curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screenshot-ui-open.spring",
        label: "Screenshot UI spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.screen-cast-picker-open-close.spring",
        label: "Screen cast picker spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-open-close.duration-ms",
        label: "Overview open/close duration",
        help: "Overview open/close animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-open-close.curve",
        label: "Overview open/close curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-window-resize.duration-ms",
        label: "Overview/working-area resize duration",
        help: "Overview and working-area resize animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-window-resize.curve",
        label: "Overview/working-area resize curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.grid-overview-open-close.duration-ms",
        label: "Grid overview open/close duration",
        help: "Grid overview open/close animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.grid-overview-open-close.curve",
        label: "Grid overview open/close curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.focus-ring.spring",
        label: "Focus ring spring",
        help: "Spring parameters, for example damping-ratio=1.0 stiffness=800 epsilon=0.0001.",
        kind: Kind::Raw,
        section: "Animations",
    },
    SettingSpec {
        path: "animations.magnifier.duration-ms",
        label: "Magnifier duration",
        help: "Magnifier animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.magnifier.curve",
        label: "Magnifier curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-zoom.duration-ms",
        label: "Overview zoom duration",
        help: "Overview zoom animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.overview-zoom.curve",
        label: "Overview zoom curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.recent-windows-close.duration-ms",
        label: "Recent windows close duration",
        help: "Recent windows close animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.recent-windows-close.curve",
        label: "Recent windows close curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    SettingSpec {
        path: "animations.cursor-enlarge.duration-ms",
        label: "Cursor enlarge duration",
        help: "Cursor enlarge animation duration in milliseconds.",
        kind: Kind::Int {
            min: 0,
            max: 10_000,
            default: None,
        },
        section: "Animations",
    },
    SettingSpec {
        path: "animations.cursor-enlarge.curve",
        label: "Cursor enlarge curve",
        help: "Easing curve: linear, ease-out-quad, ease-out-cubic, ease-out-expo or cubic-bezier.",
        kind: Kind::Choice(&[
            "linear",
            "ease-out-quad",
            "ease-out-cubic",
            "ease-out-expo",
            "cubic-bezier",
        ]),
        section: "Animations",
    },
    // ---------------------------------------------------------------- gestures
    SettingSpec {
        path: "gestures.dnd-edge-view-scroll.trigger-width",
        label: "DnD edge scroll width",
        help: "Edge area that scrolls the view while dragging.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(30.0),
        },
        section: "Gestures",
    },
    SettingSpec {
        path: "gestures.dnd-edge-view-scroll.delay-ms",
        label: "DnD edge scroll delay",
        help: "Delay before edge scrolling starts.",
        kind: Kind::Int {
            min: 0,
            max: u16::MAX as i64,
            default: Some(100),
        },
        section: "Gestures",
    },
    SettingSpec {
        path: "gestures.dnd-edge-view-scroll.max-speed",
        label: "DnD edge scroll speed",
        help: "Maximum edge scroll speed in logical pixels per second.",
        kind: Kind::Float {
            min: 0.0,
            max: 1_000_000.0,
            default: Some(1500.0),
        },
        section: "Gestures",
    },
    SettingSpec {
        path: "gestures.dnd-edge-workspace-switch.trigger-height",
        label: "DnD workspace edge height",
        help: "Edge area that switches workspaces while dragging.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(50.0),
        },
        section: "Gestures",
    },
    SettingSpec {
        path: "gestures.dnd-edge-workspace-switch.delay-ms",
        label: "DnD workspace switch delay",
        help: "Delay before edge workspace switching starts.",
        kind: Kind::Int {
            min: 0,
            max: u16::MAX as i64,
            default: Some(100),
        },
        section: "Gestures",
    },
    SettingSpec {
        path: "gestures.dnd-edge-workspace-switch.max-speed",
        label: "DnD workspace switch speed",
        help: "Maximum workspace switch speed.",
        kind: Kind::Float {
            min: 0.0,
            max: 1_000_000.0,
            default: Some(1500.0),
        },
        section: "Gestures",
    },
    SettingSpec {
        path: "gestures.hot-corners.off",
        label: "Hot corners disabled",
        help: "Disable hot corners.",
        kind: Kind::Flag,
        section: "Gestures / Hot corners",
    },
    SettingSpec {
        path: "gestures.hot-corners.top-left",
        label: "Hot corner top left",
        help: "Action for the top-left hot corner: overview or grid-overview.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Gestures / Hot corners",
    },
    SettingSpec {
        path: "gestures.hot-corners.top-right",
        label: "Hot corner top right",
        help: "Action for the top-right hot corner: overview or grid-overview.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Gestures / Hot corners",
    },
    SettingSpec {
        path: "gestures.hot-corners.bottom-left",
        label: "Hot corner bottom left",
        help: "Action for the bottom-left hot corner: overview or grid-overview.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Gestures / Hot corners",
    },
    SettingSpec {
        path: "gestures.hot-corners.bottom-right",
        label: "Hot corner bottom right",
        help: "Action for the bottom-right hot corner: overview or grid-overview.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Gestures / Hot corners",
    },
    // ---------------------------------------------------------------- overview
    SettingSpec {
        path: "overview.zoom",
        label: "Overview zoom",
        help: "Zoom level of the overview.",
        kind: Kind::Float {
            min: 0.0,
            max: 1.0,
            default: Some(0.5),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.backdrop-color",
        label: "Overview backdrop color",
        help: "Backdrop color behind the overview.",
        kind: Kind::Text,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.workspace-shadow.off",
        label: "Overview shadow disabled",
        help: "Disable workspace shadows in the overview.",
        kind: Kind::Flag,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.workspace-shadow.softness",
        label: "Overview shadow softness",
        help: "Blur radius of workspace shadows.",
        kind: Kind::Float {
            min: 0.0,
            max: 1024.0,
            default: Some(40.0),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.workspace-shadow.spread",
        label: "Overview shadow spread",
        help: "Spread of workspace shadows.",
        kind: Kind::Float {
            min: -1024.0,
            max: 1024.0,
            default: Some(10.0),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.workspace-shadow.offset",
        label: "Overview shadow offset",
        help: "Raw offset, for example x=0 y=10.",
        kind: Kind::Raw,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.workspace-shadow.color",
        label: "Overview shadow color",
        help: "Workspace shadow color.",
        kind: Kind::Text,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.workspace-shadow.on",
        label: "Overview shadow enabled",
        help: "Draw shadows behind workspaces in the overview.",
        kind: Kind::Flag,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.off",
        label: "Overview focus ring disabled",
        help: "Draw no focus ring in the overview.",
        kind: Kind::Flag,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.on",
        label: "Overview focus ring enabled",
        help: "Draw the focus ring in the overview.",
        kind: Kind::Flag,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.width",
        label: "Overview focus ring width",
        help: "Thickness of the overview focus ring in logical pixels.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(4.0),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.active-color",
        label: "Overview focus ring active color",
        help: "Color of the focused window's overview ring.",
        kind: Kind::Text,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.inactive-color",
        label: "Overview focus ring inactive color",
        help: "Color of unfocused windows' overview rings.",
        kind: Kind::Text,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.urgent-color",
        label: "Overview focus ring urgent color",
        help: "Color of urgent windows' overview rings.",
        kind: Kind::Text,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.active-gradient",
        label: "Overview focus ring active gradient",
        help: "Gradient properties, for example from=\"#80c8ff\" to=\"#bbddff\" angle=45.",
        kind: Kind::Raw,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.inactive-gradient",
        label: "Overview focus ring inactive gradient",
        help: "Gradient for unfocused windows' overview rings; takes precedence over the color.",
        kind: Kind::Raw,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.urgent-gradient",
        label: "Overview focus ring urgent gradient",
        help: "Gradient for urgent windows' overview rings; takes precedence over the color.",
        kind: Kind::Raw,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.focus-ring.rainbow-ripple",
        label: "Overview focus ring rainbow ripple",
        help: "Rainbow ripple properties, for example enable=true speed=1.0 strength=0.75 brightness=1.0.",
        kind: Kind::Raw,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.off",
        label: "Overview window shadow disabled",
        help: "Draw no window shadows in the overview.",
        kind: Kind::Flag,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.on",
        label: "Overview window shadow enabled",
        help: "Draw window shadows in the overview.",
        kind: Kind::Flag,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.offset",
        label: "Overview window shadow offset",
        help: "Raw offset, for example x=0 y=10.",
        kind: Kind::Raw,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.softness",
        label: "Overview window shadow softness",
        help: "Blur radius of overview window shadows.",
        kind: Kind::Float {
            min: 0.0,
            max: 1024.0,
            default: Some(30.0),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.spread",
        label: "Overview window shadow spread",
        help: "Spread of overview window shadows.",
        kind: Kind::Float {
            min: -1024.0,
            max: 1024.0,
            default: Some(5.0),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.draw-behind-window",
        label: "Overview shadow behind window",
        help: "Draw the shadow behind translucent windows in the overview.",
        kind: Kind::Bool { default: false },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.color",
        label: "Overview window shadow color",
        help: "Window shadow color in the overview.",
        kind: Kind::Text,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.shadow.inactive-color",
        label: "Overview window shadow inactive color",
        help: "Shadow color for inactive windows in the overview.",
        kind: Kind::Text,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.zoom-presets",
        label: "Overview zoom presets",
        help: "Space-separated zoom levels to cycle through, for example 0.5 0.25 0.1.",
        kind: Kind::Raw,
        section: "Overview",
    },
    SettingSpec {
        path: "overview.consolidated-carousel.reveal-zoom",
        label: "Carousel reveal zoom",
        help: "Zoom past which sibling outputs are revealed as a carousel.",
        kind: Kind::Float {
            min: 0.0,
            max: 1.0,
            default: Some(0.48),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.consolidated-carousel.assembled-zoom",
        label: "Carousel assembled zoom",
        help: "Zoom at which the carousel outputs are fully assembled.",
        kind: Kind::Float {
            min: 0.0,
            max: 1.0,
            default: Some(0.22),
        },
        section: "Overview",
    },
    SettingSpec {
        path: "overview.sticky-strip.off",
        label: "Sticky strip disabled",
        help: "Hide the sticky-window strip in the overview; `on` enables it.",
        kind: Kind::Flag,
        section: "Overview / Sticky strip",
    },
    SettingSpec {
        path: "overview.sticky-strip.on",
        label: "Sticky strip enabled",
        help: "Show the sticky-window strip in the overview.",
        kind: Kind::Flag,
        section: "Overview / Sticky strip",
    },
    SettingSpec {
        path: "overview.sticky-strip.height",
        label: "Sticky strip height",
        help: "Strip height: a percentage of the working area like 15%, or pixels like 120.",
        kind: Kind::Text,
        section: "Overview / Sticky strip",
    },
    SettingSpec {
        path: "overview.sticky-strip.placement",
        label: "Sticky strip placement",
        help: "Reserve space above the workspaces or overlay them.",
        kind: Kind::Choice(&["reserve", "overlay"]),
        section: "Overview / Sticky strip",
    },
    SettingSpec {
        path: "overview.sticky-strip.order",
        label: "Sticky strip order",
        help: "Order of sticky windows: recent, newest-first, oldest-first or custom.",
        kind: Kind::Choice(&["recent", "newest-first", "oldest-first", "custom"]),
        section: "Overview / Sticky strip",
    },
    SettingSpec {
        path: "overview.sticky-strip.custom-order.match",
        label: "Sticky custom-order match",
        help: "Properties of the first match entry; the list editor manages every entry.",
        kind: Kind::Raw,
        section: "Overview / Sticky strip",
    },
    SettingSpec {
        path: "overview.sticky-follow",
        label: "Sticky windows follow",
        help: "`focused` makes sticky windows follow the focused output; `own-output` keeps them on the output they were made sticky on.",
        kind: Kind::Choice(&["focused", "own-output"]),
        section: "Overview",
    },
    // ----------------------------------------------------------- grid overview
    SettingSpec {
        path: "grid-overview.gap",
        label: "Grid overview gap",
        help: "Gap between grid cells in logical pixels.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(16.0),
        },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.padding",
        label: "Grid overview padding",
        help: "Raw padding: one value for all sides, or a block with left/right/top/bottom.",
        kind: Kind::Raw,
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.min-scale",
        label: "Grid overview minimum scale",
        help: "Smallest scale the grid shows windows at; below it they overlap.",
        kind: Kind::Float {
            min: 0.0,
            max: 1.0,
            default: Some(0.08),
        },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.focus-ring-width",
        label: "Grid focus ring width",
        help: "On-screen width of the focus ring around the focused cell in logical pixels.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(4.0),
        },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.focus-ring-transition",
        label: "Grid focus ring transition",
        help: "How the ring moves between cells: none, grow or slide.",
        kind: Kind::Choice(&["none", "grow", "slide"]),
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.focus-follows-mouse",
        label: "Grid focus follows mouse",
        help: "Move the grid focus to the cell under the pointer; properties such as min-distance=8.",
        kind: Kind::Raw,
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.grid-all-monitors",
        label: "Grid all monitors",
        help: "Show every monitor's windows in one grid (default true).",
        kind: Kind::Bool { default: true },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.default-mod-action",
        label: "Grid default Mod action",
        help: "Make Mod+key open the grid overview where it would open the regular overview.",
        kind: Kind::Bool { default: true },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.minimized-highlight.off",
        label: "Grid minimized highlight disabled",
        help: "Draw no highlight behind minimized windows.",
        kind: Kind::Flag,
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.minimized-highlight.on",
        label: "Grid minimized highlight enabled",
        help: "Draw the highlight behind minimized windows.",
        kind: Kind::Flag,
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.minimized-highlight.color",
        label: "Grid minimized highlight color",
        help: "Color of the highlight frame.",
        kind: Kind::Text,
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.minimized-highlight.urgent-color",
        label: "Grid minimized highlight urgent color",
        help: "Color of the highlight frame for urgent windows.",
        kind: Kind::Text,
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.minimized-highlight.padding",
        label: "Grid minimized highlight padding",
        help: "How far the highlight extends past the cell in logical pixels.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(6.0),
        },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.minimized-highlight.corner-radius",
        label: "Grid minimized highlight corner radius",
        help: "Corner radius of the frame; unset stays concentric with the window.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.minimized-highlight.dim",
        label: "Grid minimized dim",
        help: "Opacity of the dark layer over minimized thumbnails, from 0 to 1.",
        kind: Kind::Float {
            min: 0.0,
            max: 1.0,
            default: Some(0.4),
        },
        section: "Grid overview",
    },
    SettingSpec {
        path: "grid-overview.sticky-strip.off",
        label: "Grid sticky strip disabled",
        help: "Hide the sticky-window strip in the grid overview; `on` enables it.",
        kind: Kind::Flag,
        section: "Grid overview / Sticky strip",
    },
    SettingSpec {
        path: "grid-overview.sticky-strip.on",
        label: "Grid sticky strip enabled",
        help: "Show the sticky-window strip in the grid overview.",
        kind: Kind::Flag,
        section: "Grid overview / Sticky strip",
    },
    SettingSpec {
        path: "grid-overview.sticky-strip.height",
        label: "Grid sticky strip height",
        help: "Strip height: a percentage of the working area like 15%, or pixels like 120.",
        kind: Kind::Text,
        section: "Grid overview / Sticky strip",
    },
    SettingSpec {
        path: "grid-overview.sticky-strip.placement",
        label: "Grid sticky strip placement",
        help: "Reserve space above the grid or overlay it.",
        kind: Kind::Choice(&["reserve", "overlay"]),
        section: "Grid overview / Sticky strip",
    },
    SettingSpec {
        path: "grid-overview.sticky-strip.order",
        label: "Grid sticky strip order",
        help: "Order of sticky windows: recent, newest-first, oldest-first or custom.",
        kind: Kind::Choice(&["recent", "newest-first", "oldest-first", "custom"]),
        section: "Grid overview / Sticky strip",
    },
    SettingSpec {
        path: "grid-overview.sticky-strip.custom-order.match",
        label: "Grid sticky custom-order match",
        help: "Properties of the first match entry; the list editor manages every entry.",
        kind: Kind::Raw,
        section: "Grid overview / Sticky strip",
    },
    // ----------------------------------------------------------------- cursor
    SettingSpec {
        path: "cursor.xcursor-theme",
        label: "Cursor theme",
        help: "XCURSOR_THEME for niri and spawned clients.",
        kind: Kind::Text,
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.xcursor-size",
        label: "Cursor size",
        help: "XCURSOR_SIZE in pixels.",
        kind: Kind::Int {
            min: 1,
            max: 512,
            default: Some(24),
        },
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.hide-when-typing",
        label: "Hide cursor when typing",
        help: "Hide the cursor while typing.",
        kind: Kind::Flag,
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.hide-after-inactive-ms",
        label: "Hide cursor after",
        help: "Milliseconds of inactivity before hiding the cursor.",
        kind: Kind::Int {
            min: 0,
            max: 60_000,
            default: Some(0),
        },
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.shake-to-enlarge.off",
        label: "Shake to enlarge off",
        help: "Disable enlarging the cursor by shaking the mouse.",
        kind: Kind::Flag,
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.shake-to-enlarge.on",
        label: "Shake to enlarge on",
        help: "Enable enlarging the cursor by shaking the mouse.",
        kind: Kind::Flag,
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.shake-to-enlarge.zoom-factor",
        label: "Shake zoom factor",
        help: "How much the cursor is enlarged.",
        kind: Kind::Float {
            min: 0.0,
            max: 100.0,
            default: Some(5.0),
        },
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.shake-to-enlarge.hold-duration-ms",
        label: "Shake hold duration",
        help: "How long the enlarged cursor stays before shrinking back.",
        kind: Kind::Int {
            min: 0,
            max: 60_000,
            default: Some(1500),
        },
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.shake-to-enlarge.threshold",
        label: "Shake threshold",
        help: "How much movement counts as a shake.",
        kind: Kind::Float {
            min: 0.0,
            max: 100_000.0,
            default: Some(2000.0),
        },
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.shake-to-enlarge.grow",
        label: "Shake grows instead of shrinking",
        help: "Grow the cursor to the zoom factor instead of hiding it.",
        kind: Kind::Flag,
        section: "Cursor",
    },
    SettingSpec {
        path: "cursor.shake-to-enlarge.grow-speed",
        label: "Shake grow speed",
        help: "How fast the cursor grows or shrinks.",
        kind: Kind::Float {
            min: 0.0,
            max: 100.0,
            default: Some(0.01),
        },
        section: "Cursor",
    },
    // -------------------------------------------------------------- magnifier
    SettingSpec {
        path: "magnifier.off",
        label: "Magnifier disabled",
        help: "Turn the magnifier off.",
        kind: Kind::Flag,
        section: "Magnifier",
    },
    SettingSpec {
        path: "magnifier.on",
        label: "Magnifier enabled",
        help: "Turn the magnifier on.",
        kind: Kind::Flag,
        section: "Magnifier",
    },
    SettingSpec {
        path: "magnifier.zoom-factor",
        label: "Magnifier zoom factor",
        help: "How much the magnifier enlarges the view.",
        kind: Kind::Float {
            min: 0.0,
            max: 100.0,
            default: Some(2.0),
        },
        section: "Magnifier",
    },
    SettingSpec {
        path: "magnifier.track-cursor",
        label: "Magnifier tracks cursor",
        help: "Keep the magnified view centered on the cursor.",
        kind: Kind::Flag,
        section: "Magnifier",
    },
    SettingSpec {
        path: "magnifier.scale-cursor",
        label: "Magnifier scales cursor",
        help: "Scale the cursor together with the view.",
        kind: Kind::Flag,
        section: "Magnifier",
    },
    SettingSpec {
        path: "magnifier.move-step",
        label: "Magnifier move step",
        help: "Fraction of the visible area one move-magnifier step moves the view by.",
        kind: Kind::Float {
            min: 0.0,
            max: 1.0,
            default: Some(0.05),
        },
        section: "Magnifier",
    },
    // ---------------------------------------------------------- recent windows
    SettingSpec {
        path: "recent-windows.on",
        label: "Recent windows enabled",
        help: "Show the recent windows switcher.",
        kind: Kind::Flag,
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.off",
        label: "Recent windows disabled",
        help: "Hide the recent windows switcher.",
        kind: Kind::Flag,
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.debounce-ms",
        label: "Recent windows debounce",
        help: "Milliseconds before the switcher opens.",
        kind: Kind::Int {
            min: 0,
            max: 65535,
            default: Some(750),
        },
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.open-delay-ms",
        label: "Recent windows open delay",
        help: "Extra milliseconds before previews appear.",
        kind: Kind::Int {
            min: 0,
            max: 65535,
            default: Some(150),
        },
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.highlight.active-color",
        label: "Recent windows highlight color",
        help: "Frame color around the active preview.",
        kind: Kind::Text,
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.highlight.urgent-color",
        label: "Recent windows urgent color",
        help: "Frame color around urgent previews.",
        kind: Kind::Text,
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.highlight.padding",
        label: "Recent windows highlight padding",
        help: "How far the frame extends past the preview.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(30.0),
        },
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.highlight.corner-radius",
        label: "Recent windows highlight corner radius",
        help: "Corner radius of the highlight frame.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(0.0),
        },
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.previews.max-height",
        label: "Recent windows preview height",
        help: "Maximum preview height in logical pixels.",
        kind: Kind::Float {
            min: 1.0,
            max: 65535.0,
            default: Some(480.0),
        },
        section: "Recent windows",
    },
    SettingSpec {
        path: "recent-windows.previews.max-scale",
        label: "Recent windows preview scale",
        help: "Maximum preview scale.",
        kind: Kind::Float {
            min: 0.0,
            max: 1.0,
            default: Some(0.5),
        },
        section: "Recent windows",
    },
    // ------------------------------------------------------ screen cast picker
    SettingSpec {
        path: "screen-cast-picker.background-color",
        label: "Screen cast picker background",
        help: "Background color of the screen cast picker.",
        kind: Kind::Text,
        section: "Screen cast picker",
    },
    SettingSpec {
        path: "screen-cast-picker.accent-color",
        label: "Screen cast picker accent",
        help: "Accent color of the screen cast picker.",
        kind: Kind::Text,
        section: "Screen cast picker",
    },
    SettingSpec {
        path: "screen-cast-picker.text-color",
        label: "Screen cast picker text",
        help: "Text color of the screen cast picker.",
        kind: Kind::Text,
        section: "Screen cast picker",
    },
    SettingSpec {
        path: "screen-cast-picker.accent-text-color",
        label: "Screen cast picker accent text",
        help: "Text color drawn on the accent color.",
        kind: Kind::Text,
        section: "Screen cast picker",
    },
    SettingSpec {
        path: "screen-cast-picker.corner-radius",
        label: "Screen cast picker corner radius",
        help: "Corner radius of the picker window.",
        kind: Kind::Float {
            min: 0.0,
            max: 65535.0,
            default: Some(16.0),
        },
        section: "Screen cast picker",
    },
    // ------------------------------------------------------------------ debug
    SettingSpec {
        path: "debug.renderer",
        label: "Renderer",
        help: "Renderer preference for the TTY backend: auto, gles or vulkan.",
        kind: Kind::Choice(&["auto", "gles", "vulkan"]),
        section: "Debug",
    },
    SettingSpec {
        path: "debug.preview-render",
        label: "Preview render",
        help: "How window previews are rendered: screencast or screen-capture.",
        kind: Kind::Choice(&["screencast", "screen-capture"]),
        section: "Debug",
    },
    SettingSpec {
        path: "debug.dbus-interfaces-in-non-session-instances",
        label: "D-Bus interfaces in non-session instances",
        help: "Expose D-Bus interfaces from non-session niri instances.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.wait-for-frame-completion-before-queueing",
        label: "Wait for frame completion",
        help: "Wait for frame completion before queueing the next frame.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.enable-overlay-planes",
        label: "Enable overlay planes",
        help: "Use hardware overlay planes.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-cursor-plane",
        label: "Disable cursor plane",
        help: "Never use the hardware cursor plane.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-cursor-plane-on-hdr",
        label: "Disable cursor plane on HDR",
        help: "Never use the hardware cursor plane while HDR is active.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.scanout-post-blend-encode",
        label: "Scanout post-blend encode",
        help: "Enable post-blend encoding for direct scanout.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-direct-scanout",
        label: "Disable direct scanout",
        help: "Never scan out client buffers directly.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.restrict-primary-scanout-to-matching-format",
        label: "Restrict primary scanout format",
        help: "Only scan out on the primary plane when formats match exactly.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.force-disable-connectors-on-resume",
        label: "Force disable connectors on resume",
        help: "Disable all connectors when resuming from suspend.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.render-drm-device",
        label: "Render DRM device",
        help: "DRM device used for rendering, for example /dev/dri/renderD128.",
        kind: Kind::Text,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.ignore-drm-device",
        label: "Ignore DRM device",
        help: "DRM devices niri must not use, as one ordered list.",
        kind: Kind::Repeatable,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.force-pipewire-invalid-modifier",
        label: "Force invalid PipeWire modifier",
        help: "Pretend the PipeWire modifier is invalid.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-pipewire-dmabuf",
        label: "Disable PipeWire dmabuf",
        help: "Disable dmabuf-based screencasting through PipeWire.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.emulate-zero-presentation-time",
        label: "Emulate zero presentation time",
        help: "Report a presentation time of zero.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-resize-throttling",
        label: "Disable resize throttling",
        help: "Do not throttle window resize events.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-transactions",
        label: "Disable transactions",
        help: "Disable the transaction system.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.keep-laptop-panel-on-when-lid-is-closed",
        label: "Keep laptop panel on with lid closed",
        help: "Do not turn the built-in panel off when the lid closes.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-monitor-names",
        label: "Disable monitor names",
        help: "Do not read monitor model names from EDID.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.strict-new-window-focus-policy",
        label: "Strict new window focus policy",
        help: "Refuse focus requests from windows that were not just opened.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.honor-xdg-activation-with-invalid-serial",
        label: "Honor xdg-activation with invalid serial",
        help: "Accept xdg-activation tokens with an invalid serial.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.deactivate-unfocused-windows",
        label: "Deactivate unfocused windows",
        help: "Send deactivation to windows that lose focus.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.skip-cursor-only-updates-during-vrr",
        label: "Skip cursor-only updates during VRR",
        help: "Do not queue frames that only move the cursor while VRR is active.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.disable-10bit-output",
        label: "Disable 10-bit output",
        help: "Never use 10 bits per channel output.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.nested-show-host-cursor",
        label: "Nested show host cursor",
        help: "Show the host cursor while niri runs nested.",
        kind: Kind::Flag,
        section: "Debug",
    },
    SettingSpec {
        path: "debug.force-tearing",
        label: "Force tearing",
        help: "Always allow tearing.",
        kind: Kind::Flag,
        section: "Debug",
    },
    // ---------------------------------------------------- xwayland satellite
    SettingSpec {
        path: "xwayland-satellite.off",
        label: "Xwayland satellite disabled",
        help: "Do not start xwayland-satellite.",
        kind: Kind::Flag,
        section: "Xwayland satellite",
    },
    SettingSpec {
        path: "xwayland-satellite.on",
        label: "Xwayland satellite enabled",
        help: "Start xwayland-satellite.",
        kind: Kind::Flag,
        section: "Xwayland satellite",
    },
    SettingSpec {
        path: "xwayland-satellite.path",
        label: "Xwayland satellite path",
        help: "Path to the xwayland-satellite binary.",
        kind: Kind::Text,
        section: "Xwayland satellite",
    },
    // ------------------------------------------------------------------ agent
    SettingSpec {
        path: "agent.off",
        label: "Agent disabled",
        help: "Do not run the Loom agent seat.",
        kind: Kind::Flag,
        section: "Agent",
    },
    SettingSpec {
        path: "agent.on",
        label: "Agent enabled",
        help: "Run the Loom agent seat.",
        kind: Kind::Flag,
        section: "Agent",
    },
    SettingSpec {
        path: "agent.hide-seat-from",
        label: "Hide agent seat from",
        help: "Deprecated and ignored; kept so existing configs still parse.",
        kind: Kind::Raw,
        section: "Agent",
    },
    // ---------------------------------------------------------------- shaders
    SettingSpec {
        path: "global-shader.enable",
        label: "Enable global shader",
        help: "Turn on the whole-output shader.",
        kind: Kind::Flag,
        section: "Global shader",
    },
    SettingSpec {
        path: "global-shader.source",
        label: "Inline source",
        help: "GLSL written inline; prefer a path for anything long.",
        kind: Kind::Text,
        section: "Global shader",
    },
    SettingSpec {
        path: "global-shader.path",
        label: "Source path",
        help: "Path to a .frag file with the shader source.",
        kind: Kind::Text,
        section: "Global shader",
    },
    SettingSpec {
        path: "global-shader.mode",
        label: "Shader dialect",
        help: "GLSL dialect the source is written in.",
        kind: Kind::Choice(&["niri", "hyprland"]),
        section: "Global shader",
    },
    SettingSpec {
        path: "global-shader.reads-cursor",
        label: "Reads cursor",
        help: "Let the shader sample the cursor texture.",
        kind: Kind::Flag,
        section: "Global shader",
    },
    SettingSpec {
        path: "global-shader.cursor-radius",
        label: "Cursor radius",
        help: "Logical-pixel radius around the cursor that is redrawn; 0 is the whole output.",
        kind: Kind::Int {
            min: 0,
            max: u32::MAX as i64,
            default: Some(0),
        },
        section: "Global shader",
    },
    SettingSpec {
        path: "global-shader.redraw",
        label: "Redraw mode",
        help: "When to redraw: auto detects animation, on-damage only on changes, continuous every frame.",
        kind: Kind::Choice(&["auto", "on-damage", "continuous"]),
        section: "Global shader",
    },
    SettingSpec {
        path: "global-shader.pass-chain",
        label: "Pass chain",
        help: "Ordered pass blocks as one KDL fragment; any pass replaces source and path.",
        kind: Kind::Multiline,
        section: "Global shader",
    },
    SettingSpec {
        path: "region-shader.geometry",
        label: "Region geometry",
        help: "Rectangle properties, for example x=0 y=0 width=100 height=100.",
        kind: Kind::Raw,
        section: "Region shader",
    },
    SettingSpec {
        path: "region-shader.output",
        label: "Region output",
        help: "Restrict the region to one output name; empty applies it everywhere.",
        kind: Kind::Text,
        section: "Region shader",
    },
    SettingSpec {
        path: "region-shader.source",
        label: "Inline source",
        help: "GLSL written inline; prefer a path for anything long.",
        kind: Kind::Text,
        section: "Region shader",
    },
    SettingSpec {
        path: "region-shader.path",
        label: "Source path",
        help: "Path to a .frag file with the shader source.",
        kind: Kind::Text,
        section: "Region shader",
    },
    SettingSpec {
        path: "region-shader.mode",
        label: "Shader dialect",
        help: "GLSL dialect the source is written in.",
        kind: Kind::Choice(&["niri", "hyprland"]),
        section: "Region shader",
    },
    SettingSpec {
        path: "region-shader.pass-chain",
        label: "Region pass chain",
        help: "Pass blocks of all region-shader blocks; clearing removes the passes only, and a rewrite is refused when other settings sit between passes.",
        kind: Kind::Multiline,
        section: "Region shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.source",
        label: "Focus ring shader source",
        help: "Inline GLSL for the focus-ring shader; prefer a path.",
        kind: Kind::Text,
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.path",
        label: "Focus ring shader path",
        help: "Path to a .frag file for the focus-ring shader.",
        kind: Kind::Text,
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.enable",
        label: "Focus ring shader enabled",
        help: "Draw the focus ring with the shader (default on).",
        kind: Kind::Bool { default: true },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.animated",
        label: "Focus ring shader animated",
        help: "Pass animation time to the focus-ring shader (default on).",
        kind: Kind::Bool { default: true },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.speed",
        label: "Focus ring shader speed",
        help: "Animation speed multiplier.",
        kind: Kind::Float {
            min: 0.0,
            max: 10.0,
            default: Some(1.0),
        },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.padding",
        label: "Focus ring shader padding",
        help: "Extra pixels around the ring that the shader may draw into.",
        kind: Kind::Float {
            min: 0.0,
            max: 1024.0,
            default: Some(0.0),
        },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.draw-inside",
        label: "Focus ring shader draws inside",
        help: "Draw the shader inside the ring instead of outside.",
        kind: Kind::Bool { default: false },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.focus-ring.shader.light",
        label: "Focus ring shader light",
        help: "Light spill properties, for example enable=true spread=80 intensity=1 threshold=0.5.",
        kind: Kind::Raw,
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.source",
        label: "Border shader source",
        help: "Inline GLSL for the border shader; prefer a path.",
        kind: Kind::Text,
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.path",
        label: "Border shader path",
        help: "Path to a .frag file for the border shader.",
        kind: Kind::Text,
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.enable",
        label: "Border shader enabled",
        help: "Draw the border with the shader (default on).",
        kind: Kind::Bool { default: true },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.animated",
        label: "Border shader animated",
        help: "Pass animation time to the border shader (default on).",
        kind: Kind::Bool { default: true },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.speed",
        label: "Border shader speed",
        help: "Animation speed multiplier.",
        kind: Kind::Float {
            min: 0.0,
            max: 10.0,
            default: Some(1.0),
        },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.padding",
        label: "Border shader padding",
        help: "Extra pixels around the border that the shader may draw into.",
        kind: Kind::Float {
            min: 0.0,
            max: 1024.0,
            default: Some(0.0),
        },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.draw-inside",
        label: "Border shader draws inside",
        help: "Draw the shader inside the border instead of outside.",
        kind: Kind::Bool { default: false },
        section: "Decoration shader",
    },
    SettingSpec {
        path: "layout.border.shader.light",
        label: "Border shader light",
        help: "Light spill properties, for example enable=true spread=80 intensity=1 threshold=0.5.",
        kind: Kind::Raw,
        section: "Decoration shader",
    },
    // -------------------------------------------------------------- clipboard
    SettingSpec {
        path: "clipboard.disable-primary",
        label: "Disable primary clipboard",
        help: "Disable the primary selection clipboard.",
        kind: Kind::Flag,
        section: "Clipboard",
    },
    // ---------------------------------------------------------------- misc
    SettingSpec {
        path: "prefer-no-csd",
        label: "Prefer no client-side decorations",
        help: "Ask clients to use server-side decorations.",
        kind: Kind::Flag,
        section: "Miscellaneous",
    },
    SettingSpec {
        path: "screenshot-path",
        label: "Screenshot path",
        help: "Where screenshots are saved (supports ~ and strftime).",
        kind: Kind::Text,
        section: "Miscellaneous",
    },
    SettingSpec {
        path: "hotkey-overlay.skip-at-startup",
        label: "Skip hotkey overlay at startup",
        help: "Do not show the important-hotkeys popup on startup.",
        kind: Kind::Flag,
        section: "Miscellaneous",
    },
    SettingSpec {
        path: "hotkey-overlay.hide-not-bound",
        label: "Hide unbound hotkeys",
        help: "Only list bound keys in the hotkey overlay.",
        kind: Kind::Flag,
        section: "Miscellaneous",
    },
    SettingSpec {
        path: "config-notification.disable-failed",
        label: "Disable failed config notification",
        help: "Do not show a notification when the config fails to load.",
        kind: Kind::Flag,
        section: "Miscellaneous",
    },
];

/// Settings that are repeated per output "<name>" block.
#[derive(Debug, Clone, Copy)]
pub struct OutputTemplate {
    pub suffix: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub section: &'static str,
}

pub const OUTPUT_TEMPLATES: &[OutputTemplate] = &[
    OutputTemplate {
        suffix: "off",
        label: "Output off",
        help: "Turn this output off.",
        kind: Kind::Flag,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "create-virtual",
        label: "Create virtual output",
        help: "Create a headless output with this name if it is missing.",
        kind: Kind::Flag,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "mode",
        label: "Mode",
        help: "Raw mode header: \"1920x1080@120.030\", or custom=true \"1920x1080@100.000\".",
        kind: Kind::Raw,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "modeline",
        label: "Modeline",
        help: "Raw modeline: clock hdisplay hsync-start hsync-end htotal vdisplay vsync-start vsync-end vtotal \"-hsync\" \"+vsync\".",
        kind: Kind::Raw,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "scale",
        label: "Scale",
        help: "Output scale factor.",
        kind: Kind::Float {
            min: 0.0,
            max: 10.0,
            default: Some(1.0),
        },
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "transform",
        label: "Transform",
        help: "Rotation or flip applied to the output.",
        kind: Kind::Choice(&[
            "normal",
            "90",
            "180",
            "270",
            "flipped",
            "flipped-90",
            "flipped-180",
            "flipped-270",
        ]),
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "position",
        label: "Position",
        help: "Raw position, for example x=1280 y=0.",
        kind: Kind::Raw,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "variable-refresh-rate",
        label: "Variable refresh rate",
        help: "Enable VRR; keep the on-demand property with the row below.",
        kind: Kind::Flag,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "variable-refresh-rate.on-demand",
        label: "Variable refresh rate on demand",
        help: "Only enable VRR while a window matching the variable-refresh-rate rule is visible.",
        kind: Kind::Bool { default: false },
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "allow-tearing",
        label: "Allow tearing",
        help: "Which windows may tear on this output: true, false, or fullscreen (the default).",
        kind: Kind::Choice(&["true", "false", "fullscreen"]),
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "focus-at-startup",
        label: "Focus at startup",
        help: "Focus this output when niri starts.",
        kind: Kind::Flag,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "isolated",
        label: "Isolated output",
        help: "Isolate this output from the rest of the workspace set.",
        kind: Kind::Flag,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "drm-lease",
        label: "DRM lease",
        help: "Lease this output to another process.",
        kind: Kind::Flag,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "backdrop-color",
        label: "Backdrop color",
        help: "Color behind fullscreen windows on this output.",
        kind: Kind::Text,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "background-color",
        label: "Background color (deprecated)",
        help: "Deprecated per-output background color; use layout.background-color.",
        kind: Kind::Text,
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "max-bpc",
        label: "Maximum bits per channel",
        help: "Maximum bits per color channel: 6, 8, 10, 12, 14 or 16. Unset lets the compositor choose.",
        kind: Kind::OneOfInt(&[6, 8, 10, 12, 14, 16]),
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "hdr.mode",
        label: "HDR mode",
        help: "auto: HDR only with fullscreen HDR content; hybrid: while any visible HDR window; on: always HDR; off: never HDR.",
        kind: Kind::Choice(&["auto", "hybrid", "on", "off"]),
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "hdr.reference-luminance",
        label: "HDR reference luminance (nits)",
        help: "Luminance SDR white maps to while HDR is active (1-10000, default 203).",
        kind: Kind::Float {
            min: 1.0,
            max: 10000.0,
            default: Some(203.0),
        },
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "hdr.peak-luminance",
        label: "HDR peak luminance (nits)",
        help: "Peak luminance of the display, overriding EDID HDR metadata (1-10000).",
        kind: Kind::Float {
            min: 1.0,
            max: 10000.0,
            default: None,
        },
        section: "Outputs",
    },
    OutputTemplate {
        suffix: "hot-corners.off",
        label: "Hot corners disabled",
        help: "Disable hot corners on this output.",
        kind: Kind::Flag,
        section: "Outputs / Hot corners",
    },
    OutputTemplate {
        suffix: "hot-corners.top-left",
        label: "Hot corner top left",
        help: "Action for the top-left corner; unset uses the global hot corners.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Outputs / Hot corners",
    },
    OutputTemplate {
        suffix: "hot-corners.top-right",
        label: "Hot corner top right",
        help: "Action for the top-right corner; unset uses the global hot corners.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Outputs / Hot corners",
    },
    OutputTemplate {
        suffix: "hot-corners.bottom-left",
        label: "Hot corner bottom left",
        help: "Action for the bottom-left corner; unset uses the global hot corners.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Outputs / Hot corners",
    },
    OutputTemplate {
        suffix: "hot-corners.bottom-right",
        label: "Hot corner bottom right",
        help: "Action for the bottom-right corner; unset uses the global hot corners.",
        kind: Kind::Choice(&["overview", "grid-overview"]),
        section: "Outputs / Hot corners",
    },
    OutputTemplate {
        suffix: "shader.source",
        label: "Shader source",
        help: "Inline GLSL for this output's shader; prefer a path.",
        kind: Kind::Text,
        section: "Outputs / Shader",
    },
    OutputTemplate {
        suffix: "shader.path",
        label: "Shader path",
        help: "Path to a .frag file for this output's shader.",
        kind: Kind::Text,
        section: "Outputs / Shader",
    },
    OutputTemplate {
        suffix: "shader.mode",
        label: "Shader dialect",
        help: "GLSL dialect the source is written in.",
        kind: Kind::Choice(&["niri", "hyprland"]),
        section: "Outputs / Shader",
    },
    OutputTemplate {
        suffix: "shader.preset",
        label: "Shader preset",
        help: "Preset reference and properties, for example \"temperature\" kelvin=3200.",
        kind: Kind::Raw,
        section: "Outputs / Shader",
    },
    OutputTemplate {
        suffix: "shader.pass-chain",
        label: "Shader pass chain",
        help: "Ordered pass blocks as one KDL fragment; any pass replaces source and path.",
        kind: Kind::Multiline,
        section: "Outputs / Shader",
    },
];

/// Output names mentioned by output "<name>" blocks, in file order.
pub fn output_names(text: &str) -> Result<Vec<String>, PatchError> {
    let scan = scan(text)?;
    let mut names = Vec::new();
    for block in &scan.blocks {
        if block.path.len() == 1 && block.path[0].name == "output" && !block.path[0].args.is_empty()
        {
            let name = block.path[0].args.join(" ");
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

/// Device names declared by `input { keyboard "<device>" { … } }` blocks, in
/// file order and without duplicates.
///
/// The unnamed `keyboard { … }` block is the global fallback, not a device, so
/// it is not listed here and keeps the static `input.keyboard.*` rows.
///
/// Derived from [`scan`]'s blocks, like [`output_names`], so a same-line
/// `keyboard "<device>" { … }` block stays opaque and gets no rows: `patch`
/// cannot insert into it and would append a duplicate block that niri ignores.
pub fn keyboard_names(text: &str) -> Result<Vec<String>, PatchError> {
    let scan = scan(text)?;
    let mut names: Vec<String> = Vec::new();
    for block in &scan.blocks {
        if block.path.len() == 2
            && block.path[0].name == "input"
            && block.path[0].args.is_empty()
            && block.path[1].name == "keyboard"
            && block.path[1].args.len() == 1
            && !names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&block.path[1].args[0]))
        {
            names.push(block.path[1].args[0].clone());
        }
    }
    Ok(names)
}

/// Settings that are repeated per `workspace "<name>"` block.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceTemplate {
    pub suffix: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub section: &'static str,
}

pub const WORKSPACE_TEMPLATES: &[WorkspaceTemplate] = &[
    WorkspaceTemplate {
        suffix: "open-on-output",
        label: "Open on output",
        help: "Output connectors this workspace opens on, in order, for example eDP-1.",
        kind: Kind::Repeatable,
        section: "Workspaces",
    },
    WorkspaceTemplate {
        suffix: "hidden",
        label: "Hidden",
        help: "Hide this workspace from the workspace list.",
        kind: Kind::Bool { default: false },
        section: "Workspaces",
    },
];

/// Settings that are repeated per `preset "<name>"` block.
#[derive(Debug, Clone, Copy)]
pub struct PresetTemplate {
    pub suffix: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

const PRESET_SOURCE: PresetTemplate = PresetTemplate {
    suffix: "source",
    label: "Shader source",
    help: "Inline GLSL for this preset; prefer a path.",
    kind: Kind::Text,
};

const PRESET_PATH: PresetTemplate = PresetTemplate {
    suffix: "path",
    label: "Shader path",
    help: "Path to a .frag file for this preset.",
    kind: Kind::Text,
};

const PRESET_MODE: PresetTemplate = PresetTemplate {
    suffix: "mode",
    label: "Shader dialect",
    help: "GLSL dialect the source is written in.",
    kind: Kind::Choice(&["niri", "hyprland"]),
};

const PRESET_REFERENCE: PresetTemplate = PresetTemplate {
    suffix: "preset",
    label: "Preset reference",
    help: "Built-in preset reference and properties, for example saturation amount=1.5.",
    kind: Kind::Raw,
};

const PRESET_PASS_CHAIN: PresetTemplate = PresetTemplate {
    suffix: "pass-chain",
    label: "Pass chain",
    help: "Ordered pass blocks as one KDL fragment; any pass replaces source and path.",
    kind: Kind::Multiline,
};

/// `WindowShaderPreset` has no `preset` child, unlike `OutputShaderPreset`.
const WINDOW_PRESET_TEMPLATES: &[PresetTemplate] =
    &[PRESET_SOURCE, PRESET_PATH, PRESET_MODE, PRESET_PASS_CHAIN];

const OUTPUT_PRESET_TEMPLATES: &[PresetTemplate] = &[
    PRESET_SOURCE,
    PRESET_PATH,
    PRESET_MODE,
    PRESET_REFERENCE,
    PRESET_PASS_CHAIN,
];

/// One template list per `preset` parent block.
pub const PRESET_TEMPLATES: &[(&str, &[PresetTemplate])] = &[
    ("window-shaders", WINDOW_PRESET_TEMPLATES),
    ("output-shaders", OUTPUT_PRESET_TEMPLATES),
];

/// Workspace names declared by `workspace "<name>"` nodes, blocks or not.
pub fn workspace_names(text: &str) -> Result<Vec<String>, PatchError> {
    let mut names = Vec::new();
    for node in crate::nodes::nodes(text) {
        if node.depth == 0
            && node.name == "workspace"
            && node.args.len() == 1
            && !names.contains(&node.args[0])
        {
            names.push(node.args[0].clone());
        }
    }
    Ok(names)
}

/// Every `preset "<name>"` under `parent`, in file order, without deduping.
fn preset_name_list(text: &str, parent: &[Segment]) -> Vec<String> {
    let found = crate::nodes::nodes(text);
    let mut names = Vec::new();
    for index in 0..found.len() {
        let path = crate::nodes::node_path(&found, index);
        if path.len() != parent.len() + 1 || path[..parent.len()] != parent[..] {
            continue;
        }
        let segment = &path[parent.len()];
        if segment.name == "preset" && segment.args.len() == 1 {
            names.push(segment.args[0].clone());
        }
    }
    names
}

/// Preset names declared under `parent`, including inline preset blocks.
pub fn preset_names(text: &str, parent: &str) -> Result<Vec<String>, PatchError> {
    let parent = crate::parse_path(parent)?;
    let mut names = Vec::new();
    for name in preset_name_list(text, &parent) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// Preset names declared more than once under `parent`, in first-seen order.
///
/// niri resolves a repeated preset by first match, so an edit to one of the
/// duplicates is ambiguous: it could rewrite a block that is shadowed. The
/// callers report these names and refuse to edit them instead of collapsing
/// the blocks.
pub fn duplicate_preset_names(text: &str, parent: &str) -> Result<Vec<String>, PatchError> {
    let parent = crate::parse_path(parent)?;
    let all = preset_name_list(text, &parent);
    let mut duplicates = Vec::new();
    for name in &all {
        if all.iter().filter(|other| *other == name).count() > 1 && !duplicates.contains(name) {
            duplicates.push(name.clone());
        }
    }
    Ok(duplicates)
}

fn preset_section(parent: &str) -> &'static str {
    match parent {
        "window-shaders" => "Window shader presets",
        "output-shaders" => "Output shader presets",
        _ => "Shader presets",
    }
}

/// The static catalog plus one set of output settings per configured output.
pub fn catalog_for(text: &str) -> Vec<OwnedSetting> {
    let mut settings: Vec<OwnedSetting> = CATALOG
        .iter()
        .map(|spec| OwnedSetting {
            path: spec.path.to_owned(),
            label: spec.label.to_owned(),
            help: spec.help,
            kind: spec.kind,
            section: spec.section,
        })
        .collect();

    if let Ok(names) = output_names(text) {
        for name in names {
            let output = Segment::with_arg("output", name.as_str());
            let prefix = output.to_string();
            for template in OUTPUT_TEMPLATES {
                let path = format!("{prefix}.{}", template.suffix);
                if settings.iter().any(|setting| setting.path == path) {
                    continue;
                }
                settings.push(OwnedSetting {
                    path: path.clone(),
                    label: format!("{}: {}", name, template.label),
                    help: template.help,
                    kind: template.kind,
                    section: template.section,
                });
            }
            // An output's `layout` block accepts the whole `LayoutPart`, so
            // reuse the layout catalog instead of repeating every entry in
            // OUTPUT_TEMPLATES. Unlike a workspace, an output may also use
            // `insert-hint` and `empty-workspace-above-first`.
            for spec in CATALOG
                .iter()
                .filter(|spec| spec.path.starts_with("layout."))
            {
                let path = format!("{prefix}.{}", spec.path);
                if settings.iter().any(|setting| setting.path == path) {
                    continue;
                }
                settings.push(OwnedSetting {
                    path,
                    label: format!("{name}: {}", spec.label),
                    help: spec.help,
                    kind: spec.kind,
                    section: "Outputs / Layout",
                });
            }
        }
    }

    for name in keyboard_names(text).unwrap_or_default() {
        // `KeyboardPart` accepts every global keyboard child, so reuse the
        // keyboard catalog instead of repeating each entry in a template.
        let prefix = format!("input.{}", Segment::with_arg("keyboard", name.as_str()));
        for spec in CATALOG
            .iter()
            .filter(|spec| spec.path.starts_with("input.keyboard."))
        {
            let suffix = spec
                .path
                .strip_prefix("input.keyboard.")
                .unwrap_or_default();
            let path = format!("{prefix}.{suffix}");
            if settings.iter().any(|setting| setting.path == path) {
                continue;
            }
            settings.push(OwnedSetting {
                path,
                label: format!("{name}: {}", spec.label),
                help: spec.help,
                kind: spec.kind,
                section: spec.section,
            });
        }
    }

    for name in workspace_names(text).unwrap_or_default() {
        let prefix = Segment::with_arg("workspace", name.as_str()).to_string();
        for template in WORKSPACE_TEMPLATES {
            let path = format!("{prefix}.{}", template.suffix);
            if settings.iter().any(|setting| setting.path == path) {
                continue;
            }
            settings.push(OwnedSetting {
                path,
                label: format!("{name}: {}", template.label),
                help: template.help,
                kind: template.kind,
                section: template.section,
            });
        }
        // A workspace's `layout` block accepts the same settings as the global
        // one, except `insert-hint` and `empty-workspace-above-first` (niri
        // rejects those per workspace). Reuse the layout catalog instead of
        // repeating every entry in WORKSPACE_TEMPLATES.
        for spec in CATALOG.iter().filter(|spec| {
            spec.path.starts_with("layout.")
                && !spec.path.starts_with("layout.insert-hint.")
                && spec.path != "layout.empty-workspace-above-first"
        }) {
            let path = format!("{prefix}.{}", spec.path);
            if settings.iter().any(|setting| setting.path == path) {
                continue;
            }
            settings.push(OwnedSetting {
                path,
                label: format!("{name}: {}", spec.label),
                help: spec.help,
                kind: spec.kind,
                section: "Workspaces / Layout",
            });
        }
    }

    for &(parent, templates) in PRESET_TEMPLATES {
        let Ok(parent_path) = crate::parse_path(parent) else {
            continue;
        };
        // A preset name declared twice has no unambiguous row: the edit would
        // target one block while niri resolves the first. Validation and the
        // Shaders page report the duplicates instead.
        let duplicates = duplicate_preset_names(text, parent).unwrap_or_default();
        for name in preset_names(text, parent).unwrap_or_default() {
            if duplicates.contains(&name) {
                continue;
            }
            let mut segments = parent_path.clone();
            segments.push(Segment::with_arg("preset", name.as_str()));
            let prefix = segments
                .iter()
                .map(Segment::to_string)
                .collect::<Vec<_>>()
                .join(".");
            for template in templates {
                let path = format!("{prefix}.{}", template.suffix);
                if settings.iter().any(|setting| setting.path == path) {
                    continue;
                }
                settings.push(OwnedSetting {
                    path,
                    label: format!("{name}: {}", template.label),
                    help: template.help,
                    kind: template.kind,
                    section: preset_section(parent),
                });
            }
        }
    }
    settings
}

/// Finds a catalog entry by exact path.
pub fn find(text: &str, path: &str) -> Option<OwnedSetting> {
    catalog_for(text)
        .into_iter()
        .find(|setting| setting.path == path)
}

/// Block-valued settings whose children are the value, not separate keys.
const BLOCK_VALUED_SETTINGS: &[&str] = &[
    "default-column-width",
    "preset-column-widths",
    "preset-window-heights",
];

/// Every key path in `text`, in file order.
///
/// A key path is a leaf setting line, including a childless node whose header
/// carries properties (`geometry x=0 y=0 width=100 height=100` resolves to
/// `region-shader.geometry`). Pure container blocks are not included: their
/// settings appear with the block prefix (`layout.gaps`), and named blocks keep
/// their arguments (`output "eDP-1".scale`). A block-valued setting is one key
/// path: the children of `default-column-width`, `preset-column-widths` and
/// `preset-window-heights` are its value, so they collapse into the block's own
/// path. Shader `pass` children likewise collapse into the parent's
/// `pass-chain` row, because the whole pass chain is edited as one multi-line
/// value. Consecutive identical paths (a repeated key) are collapsed to one
/// entry: a repeated key is edited as one ordered list, so it is one path.
/// Paths are dotted `Segment` strings, exactly as the catalog writes them;
/// nothing is expanded.
pub fn config_paths(text: &str) -> Result<Vec<String>, PatchError> {
    let scan = scan(text)?;
    let mut paths: Vec<String> = Vec::new();
    for key in &scan.keys {
        let mut segments = key.path.clone();
        if let Some(index) = segments.iter().position(|segment| segment.name == "pass") {
            // Ordered pass blocks have no index in the path grammar; the
            // catalog edits them through one `pass-chain` multi-line row.
            segments.truncate(index);
            segments.push(Segment::new("pass-chain"));
        } else if let Some(index) = segments
            .iter()
            .position(|segment| BLOCK_VALUED_SETTINGS.contains(&segment.name.as_str()))
        {
            segments.truncate(index + 1);
        }
        let path = segments
            .iter()
            .map(Segment::to_string)
            .collect::<Vec<_>>()
            .join(".");
        if paths.last() != Some(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// The key paths of `text` that [`catalog_for`] does not resolve.
///
/// Matching is argument-tolerant, exactly like the editor's own path lookup
/// ([`crate::path_matches`]): template paths count only when their block
/// exists, because `catalog_for` expands output/workspace/preset/keyboard
/// settings from the text itself.
pub fn uncatalogued_paths(text: &str) -> Result<Vec<String>, PatchError> {
    let catalogued: Vec<Vec<Segment>> = catalog_for(text)
        .into_iter()
        .filter_map(|setting| crate::parse_path(&setting.path).ok())
        .collect();
    let mut missing = Vec::new();
    for path in config_paths(text)? {
        let resolved = crate::parse_path(&path).is_ok_and(|config_path| {
            catalogued
                .iter()
                .any(|catalog_path| crate::path_matches(catalog_path, &config_path))
        });
        if !resolved {
            missing.push(path);
        }
    }
    Ok(missing)
}

/// The catalog kind for a path even before the path exists in the text (for
/// example an output setting imported before its output "NAME" block).
pub fn kind_of(path: &str) -> Option<Kind> {
    let parsed = crate::parse_path(path).ok()?;
    let last = parsed.last()?.name.as_str();
    if last == "default-column-width"
        || last == "preset-column-widths"
        || last == "preset-window-heights"
    {
        return Some(Kind::Raw);
    }
    CATALOG
        .iter()
        .find(|spec| spec.path == path)
        .or_else(|| {
            CATALOG
                .iter()
                .find(|spec| spec.path.rsplit('.').next() == Some(last))
        })
        .map(|spec| spec.kind)
        .or_else(|| {
            OUTPUT_TEMPLATES
                .iter()
                .filter(|template| path.ends_with(&format!(".{}", template.suffix)))
                .max_by_key(|template| template.suffix.len())
                .map(|template| template.kind)
        })
        .or_else(|| {
            WORKSPACE_TEMPLATES
                .iter()
                .filter(|template| path.ends_with(&format!(".{}", template.suffix)))
                .max_by_key(|template| template.suffix.len())
                .map(|template| template.kind)
        })
        .or_else(|| {
            PRESET_TEMPLATES
                .iter()
                .flat_map(|(_, templates)| templates.iter())
                .filter(|template| path.ends_with(&format!(".{}", template.suffix)))
                .max_by_key(|template| template.suffix.len())
                .map(|template| template.kind)
        })
}

/// Whether `path` has `prefix` followed by the dotted `suffix`, by name.
///
/// Arguments are ignored, so a named block (`workspace "x"`) matches its
/// template, but the whole path must match: a bare key name does not.
fn path_has_shape(path: &[Segment], prefix: &[&str], suffix: &str) -> bool {
    let suffix: Vec<&str> = suffix.split('.').collect();
    path.len() == prefix.len() + suffix.len()
        && path
            .iter()
            .zip(prefix.iter().chain(suffix.iter()))
            .all(|(segment, name)| segment.name == *name)
}

/// Whether a key path names a setting niri accepts more than once.
///
/// Repeated keys are edited as one ordered list: reading joins every
/// occurrence in file order, and writing replaces the list. Matching is by
/// the full path (arguments ignored), so an unqualified key name cannot span
/// every block that happens to use it; a path still counts before its block
/// exists in the text.
pub fn is_repeatable(path: &[Segment]) -> bool {
    let is = |kind: Kind| kind == Kind::Repeatable;
    CATALOG.iter().any(|spec| {
        is(spec.kind) && {
            let names: Vec<&str> = spec.path.split('.').collect();
            path.len() == names.len()
                && path
                    .iter()
                    .zip(names)
                    .all(|(segment, name)| segment.name == name)
        }
    }) || OUTPUT_TEMPLATES
        .iter()
        .any(|template| is(template.kind) && path_has_shape(path, &["output"], template.suffix))
        || WORKSPACE_TEMPLATES.iter().any(|template| {
            is(template.kind) && path_has_shape(path, &["workspace"], template.suffix)
        })
        || PRESET_TEMPLATES.iter().any(|(parent, templates)| {
            templates.iter().any(|template| {
                is(template.kind)
                    && path_has_shape(path, &[parent, "preset"], template.suffix)
            })
        })
}

/// Validates a raw value against a setting kind, normalizing it for KDL.
pub fn normalize(kind: Kind, raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    match kind {
        Kind::Float { min, max, .. } => {
            let value: f64 = raw.parse().map_err(|_| format!("{raw} is not a number"))?;
            if !(min..=max).contains(&value) {
                return Err(format!("{value} is outside {min}..={max}"));
            }
            Ok(format!("{value}"))
        }
        Kind::Int { min, max, .. } => {
            let value: i64 = raw
                .parse()
                .map_err(|_| format!("{raw} is not an integer"))?;
            if !(min..=max).contains(&value) {
                return Err(format!("{value} is outside {min}..={max}"));
            }
            Ok(value.to_string())
        }
        Kind::OneOfInt(allowed) => {
            let value: i64 = raw
                .parse()
                .map_err(|_| format!("{raw} is not an integer"))?;
            if allowed.contains(&value) {
                Ok(value.to_string())
            } else {
                let allowed = allowed
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(format!("{value} must be one of {allowed}"))
            }
        }
        Kind::Flag | Kind::Bool { .. } => match raw {
            "true" | "yes" | "on" | "1" => Ok("true".to_owned()),
            "false" | "no" | "off" | "0" => Ok("false".to_owned()),
            other => Err(format!("{other} is not a boolean")),
        },
        Kind::Text => Ok(raw.to_owned()),
        Kind::Choice(choices) => {
            if choices.contains(&raw) {
                Ok(raw.to_owned())
            } else {
                Err(format!("{raw} must be one of {}", choices.join(", ")))
            }
        }
        Kind::Raw => Ok(raw.to_owned()),
        Kind::Multiline => Ok(raw.to_owned()),
        Kind::Repeatable => {
            if raw.contains('\n') {
                Err("a list entry cannot contain a newline".to_owned())
            } else {
                Ok(raw.to_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_path;

    #[test]
    fn catalog_paths_parse_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for spec in CATALOG {
            let path = parse_path(spec.path).unwrap();
            assert!(!path.is_empty());
            assert!(seen.insert(spec.path), "duplicate path {}", spec.path);
            assert!(!spec.label.is_empty(), "{} has no label", spec.path);
            assert!(!spec.section.is_empty(), "{} has no section", spec.path);
        }
    }

    #[test]
    fn catalog_bounds_accept_values_the_compositor_accepts() {
        let kind = |path: &str| CATALOG.iter().find(|spec| spec.path == path).unwrap().kind;

        // cursor-radius is a u32.
        let radius = u32::MAX.to_string();
        assert!(normalize(kind("global-shader.cursor-radius"), &radius).is_ok());
        let config = format!("global-shader {{\n    cursor-radius {radius}\n}}\n");
        niri_config::Config::parse_mem(&config).expect("niri accepts the largest cursor radius");

        // hdr luminances are FloatOrInt.
        let luminance = "203.5";
        for path in [
            "output.<output>.hdr.reference-luminance",
            "output.<output>.hdr.peak-luminance",
        ] {
            let spec = OUTPUT_TEMPLATES
                .iter()
                .find(|template| path.ends_with(template.suffix))
                .unwrap();
            assert!(normalize(spec.kind, luminance).is_ok(), "{path}");
        }
        let config = "output \"eDP-1\" {\n    hdr {\n        reference-luminance 203.5\n        peak-luminance 500.5\n    }\n}\n";
        niri_config::Config::parse_mem(config).expect("niri accepts fractional luminances");

        // Gesture lengths and speeds are FloatOrInt, delays are u16.
        for (path, value) in [
            ("gestures.dnd-edge-view-scroll.trigger-width", "65535"),
            ("gestures.dnd-edge-view-scroll.delay-ms", "65535"),
            ("gestures.dnd-edge-view-scroll.max-speed", "1000000"),
            ("gestures.dnd-edge-workspace-switch.trigger-height", "65535"),
            ("gestures.dnd-edge-workspace-switch.delay-ms", "65535"),
            ("gestures.dnd-edge-workspace-switch.max-speed", "1000000"),
        ] {
            assert!(
                normalize(kind(path), value).is_ok(),
                "{path} rejected {value}"
            );
        }
        let config = "gestures {\n    dnd-edge-view-scroll {\n        trigger-width 123.5\n        delay-ms 65535\n        max-speed 1000000\n    }\n    dnd-edge-workspace-switch {\n        trigger-height 123.5\n        delay-ms 65535\n        max-speed 1000000\n    }\n}\n";
        niri_config::Config::parse_mem(config).expect("niri accepts the widest gesture values");
    }

    #[test]
    fn every_requested_section_is_covered() {
        let sections: std::collections::BTreeSet<_> =
            CATALOG.iter().map(|spec| spec.section).collect();
        for wanted in [
            "Layout",
            "Input / Keyboard",
            "Input / Touchpad",
            "Input / Mouse",
            "Input / Trackpoint",
            "Input / Touch",
            "Animations",
            "Gestures",
            "Overview",
            "Cursor",
            "Clipboard",
            "Miscellaneous",
        ] {
            assert!(sections.contains(wanted), "missing section {wanted}");
        }
    }

    #[test]
    fn output_templates_expand_per_output() {
        let text = "output \"eDP-1\" {\n    scale 1.5\n}\noutput \"HDMI-A-1\" {\n}\n";
        let settings = catalog_for(text);
        assert!(
            settings
                .iter()
                .any(|setting| setting.path == "output \"eDP-1\".scale")
        );
        assert!(
            settings
                .iter()
                .any(|setting| setting.path == "output \"HDMI-A-1\".transform")
        );
        assert!(
            settings
                .iter()
                .any(|setting| setting.path == "output \"eDP-1\".layout.gaps")
        );
        assert_eq!(output_names(text).unwrap(), vec!["eDP-1", "HDMI-A-1"]);
    }

    #[test]
    fn named_templates_expand_per_block() {
        let text = r#"
workspace "chat" { hidden true }
workspace "media"
window-shaders {
    preset "video" { path "/tmp/v.frag" }
}
"#;
        let paths: Vec<String> = catalog_for(text).into_iter().map(|s| s.path).collect();
        assert!(paths.contains(&r#"workspace "chat".hidden"#.to_owned()));
        assert!(paths.contains(&r#"workspace "media".hidden"#.to_owned()));
        assert!(paths.contains(&r#"window-shaders.preset "video".path"#.to_owned()));
    }

    #[test]
    fn keyboard_rows_expand_per_device() {
        let text = "input {\n    keyboard \"first\" {\n        repeat-delay 100\n    }\n    keyboard \"second\" {\n        xkb {\n            layout \"de\"\n        }\n    }\n}\n";
        let settings = catalog_for(text);
        let row = |path: &str| settings.iter().find(|setting| setting.path == path);
        // Each named device owns its row set, labelled with the device name.
        let layout = row(r#"input.keyboard "second".xkb.layout"#)
            .unwrap_or_else(|| panic!("missing second device layout row"));
        assert_eq!(layout.label, "second: Keyboard layout");
        assert!(row(r#"input.keyboard "first".repeat-delay"#).is_some());
        // The unnamed block stays the global row set, emitted once.
        assert!(row("input.keyboard.repeat-delay").is_some());
        assert_eq!(
            settings
                .iter()
                .filter(|setting| setting.path == "input.keyboard.repeat-delay")
                .count(),
            1
        );
    }

    #[test]
    fn repeatable_matching_needs_the_full_path() {
        let path = |text| crate::parse_path(text).unwrap();
        assert!(is_repeatable(&path("debug.ignore-drm-device")));
        assert!(is_repeatable(&path(r#"workspace "x".open-on-output"#)));
        // A bare key name must not span every block that uses it.
        assert!(!is_repeatable(&path("ignore-drm-device")));
        assert!(!is_repeatable(&path("open-on-output")));
        assert!(!is_repeatable(&path(r#"output "eDP-1".open-on-output"#)));
    }

    #[test]
    fn keyboard_device_names_dedupe_case_insensitively() {
        // niri matches device names with `eq_ignore_ascii_case`, so two blocks
        // differing only in case are one device.
        let text = "input {\n    keyboard \"Dev\" {\n        repeat-delay 100\n    }\n    keyboard \"dev\" {\n        repeat-delay 200\n    }\n}\n";
        assert_eq!(keyboard_names(text).unwrap(), vec!["Dev".to_owned()]);
    }

    #[test]
    fn inline_keyboard_block_gets_no_dead_rows() {
        // A same-line block has no line of its own to insert a child into, so
        // the scanner keeps it opaque. Emitting rows for it would let a save
        // append a second `keyboard "dev"` block that niri ignores (the first
        // block wins), silently losing the edit.
        let text = "input {\n    keyboard \"dev\" { repeat-delay 100 }\n}\n";
        assert_eq!(keyboard_names(text).unwrap(), Vec::<String>::new());
        let settings = catalog_for(text);
        assert!(
            !settings
                .iter()
                .any(|setting| setting.path.starts_with(r#"input.keyboard "dev""#)),
            "inline keyboard block must not produce device rows"
        );
        // The global fallback rows remain available.
        assert!(
            settings
                .iter()
                .any(|setting| setting.path == "input.keyboard.repeat-delay")
        );
    }

    #[test]
    fn workspace_layout_expands_but_skips_what_niri_rejects() {
        let settings = catalog_for("workspace \"chat\" {\n}\n");
        assert!(
            settings
                .iter()
                .any(|setting| setting.path == r#"workspace "chat".layout.gaps"#)
        );
        assert!(
            settings
                .iter()
                .any(|setting| setting.path == r#"workspace "chat".layout.focus-ring.width"#)
        );
        // `insert-hint` and `empty-workspace-above-first` are not allowed in a
        // workspace's layout block, so they must not be offered for one.
        assert!(!settings.iter().any(|setting| {
            setting
                .path
                .starts_with(r#"workspace "chat".layout.insert-hint"#)
                || setting.path == r#"workspace "chat".layout.empty-workspace-above-first"#
        }));
        assert!(
            settings
                .iter()
                .filter(|setting| setting.path.starts_with(r#"workspace "chat".layout."#))
                .all(|setting| setting.section == "Workspaces / Layout")
        );
    }

    #[test]
    fn named_blocks_are_listed_once_in_file_order() {
        let text = r#"
workspace "b"
workspace "a" {
    hidden true
}
workspace "b" {
}
window-shaders {
    preset "two" { }
    preset "one" {
        path "/tmp/one.frag"
    }
}
output-shaders {
    preset "two" { }
}
"#;
        assert_eq!(workspace_names(text).unwrap(), vec!["b", "a"]);
        assert_eq!(
            preset_names(text, "window-shaders").unwrap(),
            vec!["two", "one"]
        );
        assert_eq!(preset_names(text, "output-shaders").unwrap(), vec!["two"]);
        assert_eq!(preset_names(text, "missing").unwrap(), Vec::<String>::new());
        let paths: Vec<String> = catalog_for(text).into_iter().map(|s| s.path).collect();
        assert!(paths.contains(&r#"output-shaders.preset "two".mode"#.to_owned()));
        assert!(paths.contains(&r#"workspace "a".hidden"#.to_owned()));
        // "b" appears twice in the file; the template is still emitted once.
        assert_eq!(
            paths
                .iter()
                .filter(|path| path.as_str() == r#"workspace "b".hidden"#)
                .count(),
            1
        );
    }

    #[test]
    fn duplicate_preset_names_are_reported_instead_of_collapsed() {
        let text = "\
window-shaders {
    preset \"video\" {
        path \"/tmp/a.frag\"
    }
    preset \"video\" {
        path \"/tmp/b.frag\"
    }
}
";
        assert_eq!(
            duplicate_preset_names(text, "window-shaders").unwrap(),
            vec!["video"]
        );
        assert_eq!(
            duplicate_preset_names(text, "output-shaders").unwrap(),
            Vec::<String>::new()
        );

        // The ambiguous preset gets no editable catalog rows, so a save cannot
        // rewrite one block and delete the other's fields.
        let paths: Vec<String> = catalog_for(text).into_iter().map(|s| s.path).collect();
        assert!(
            !paths
                .iter()
                .any(|path| path.starts_with(r#"window-shaders.preset "video""#)),
            "{paths:?}"
        );

        // Validation reports it as a warning.
        let report = crate::validate(text);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("duplicate") && warning.contains("video")),
            "{:?}",
            report.warnings
        );

        // Both patch and the save path refuse the edit rather than collapsing.
        let edit = crate::Edit::string(r#"window-shaders.preset "video".path"#, "/tmp/c.frag");
        assert!(crate::patch(text, &edit).is_err());
        let set =
            crate::ConfigSet::single(std::path::PathBuf::from("/tmp/dup.kdl"), text.to_owned());
        assert!(set.apply(&[edit]).is_err());
    }

    const NAMED_REFERENCE: &str = r#"
workspace "chat" {
    open-on-output "eDP-1"
    hidden true
}
window-shaders {
    preset "video" {
        source "tex2D_screen(c.xy)"
        path "/tmp/v.frag"
        mode "niri"
        pass {
            path "/tmp/v-pass.frag"
        }
    }
}
output-shaders {
    preset "video" {
        source "tex2D_screen(c.xy)"
        path "/tmp/v.frag"
        mode "niri"
        preset "saturation" amount=0.5
        pass {
            preset "grayscale"
        }
    }
}
"#;

    #[test]
    fn named_templates_resolve_on_a_reference_config() {
        // The reference is real niri KDL, not just text the scanner likes.
        niri_config::Config::parse_mem(NAMED_REFERENCE).expect("named reference parses");
        for template in WORKSPACE_TEMPLATES {
            let path = format!("workspace \"chat\".{}", template.suffix);
            assert!(
                crate::current(NAMED_REFERENCE, &path).unwrap().is_some(),
                "missing catalog path {path}"
            );
        }
        for &(parent, templates) in PRESET_TEMPLATES {
            for template in templates {
                let path = format!("{parent}.preset \"video\".{}", template.suffix);
                assert!(
                    crate::current(NAMED_REFERENCE, &path).unwrap().is_some(),
                    "missing catalog path {path}"
                );
            }
        }
    }

    #[test]
    fn preset_templates_write_kdl_that_niri_accepts() {
        for &(parent, templates) in PRESET_TEMPLATES {
            let mut text = format!("{parent} {{\n    preset \"video\" {{\n    }}\n}}\n");
            for template in templates {
                let path = format!("{parent}.preset \"video\".{}", template.suffix);
                let edit = match template.kind {
                    Kind::Text => crate::Edit::string(path, "/tmp/x.frag"),
                    Kind::Choice(choices) => crate::Edit::string(path, choices[0]),
                    Kind::Raw => crate::Edit::raw(path, r#""saturation" amount=0.5"#),
                    Kind::Multiline => {
                        crate::Edit::raw(path, "pass {\n    path \"/tmp/x.frag\"\n}")
                    }
                    _ => crate::Edit::new(path, "true"),
                };
                text = crate::patch(&text, &edit).unwrap();
            }
            niri_config::Config::parse_mem(&text)
                .unwrap_or_else(|err| panic!("{parent} preset fields are invalid: {err}\n{text}"));
        }
    }

    #[test]
    fn window_shader_presets_have_no_preset_reference_row() {
        let paths: Vec<String> = catalog_for(NAMED_REFERENCE)
            .into_iter()
            .map(|setting| setting.path)
            .collect();
        // `WindowShaderPreset` has no `preset` child; only output presets do.
        assert!(!paths.contains(&r#"window-shaders.preset "video".preset"#.to_owned()));
        assert!(paths.contains(&r#"output-shaders.preset "video".preset"#.to_owned()));

        // The output preset reference row writes KDL niri accepts.
        let patched = crate::patch(
            NAMED_REFERENCE,
            &crate::Edit::raw(
                r#"output-shaders.preset "video".preset"#,
                r#""temperature" kelvin=3200"#,
            ),
        )
        .unwrap();
        assert!(patched.contains(r#"preset "temperature" kelvin=3200"#));
        niri_config::Config::parse_mem(&patched).expect("output preset reference parses");
    }

    const SHADER_REFERENCE: &str = r#"
global-shader {
    enable
    path "/tmp/global.frag"
    mode "niri"
    reads-cursor
    cursor-radius 200
    redraw "auto"
    pass {
        path "/tmp/global-pass.frag"
    }
}
region-shader {
    geometry x=0 y=0 width=100 height=100
    output "eDP-1"
    mode "niri"
    path "/tmp/region.frag"
    pass {
        path "/tmp/region-pass.frag"
    }
}
output "eDP-1" {
    shader {
        path "/tmp/output.frag"
        mode "niri"
        pass {
            path "/tmp/output-pass.frag"
        }
    }
}
layout {
    focus-ring {
        shader {
            path "/tmp/ring.frag"
            enable true
            animated false
            speed 2
            padding 8
            draw-inside true
            light enable=true spread=120 intensity=1 threshold=0.5
        }
    }
    border {
        shader {
            path "/tmp/border.frag"
            enable false
            animated true
            speed 3
            padding 4
            draw-inside false
            light enable=false
        }
    }
}
"#;

    /// A second file for the `source` children: a decoration shader rejects
    /// `source` and `path` in the same block, and each parent appears once.
    const SHADER_SOURCE_REFERENCE: &str = r#"
global-shader {
    source "tex2D_screen(c.xy)"
}
region-shader {
    source "tex2D_screen(c.xy).bgra"
}
output "eDP-1" {
    shader {
        source "tex2D_screen(c.xy).grba"
    }
}
layout {
    focus-ring {
        shader {
            source "tex2D_screen(c.xy)"
        }
    }
    border {
        shader {
            source "tex2D_screen(c.xy).gbra"
        }
    }
}
"#;

    const SHADER_PRESET_REFERENCE: &str = r#"
output "eDP-1" {
    shader {
        preset "grayscale"
    }
}
"#;

    fn shader_references() -> [&'static str; 3] {
        [
            SHADER_REFERENCE,
            SHADER_SOURCE_REFERENCE,
            SHADER_PRESET_REFERENCE,
        ]
    }

    fn shader_specs() -> impl Iterator<Item = &'static SettingSpec> {
        CATALOG.iter().filter(|spec| {
            matches!(
                spec.section,
                "Global shader" | "Region shader" | "Decoration shader"
            )
        })
    }

    #[test]
    fn shader_settings_resolve_on_a_reference_config() {
        // The references are real niri KDL, not just text the scanner likes.
        for text in shader_references() {
            niri_config::Config::parse_mem(text).expect("reference config parses");
        }
        for spec in shader_specs() {
            assert!(
                shader_references()
                    .iter()
                    .any(|text| crate::current(text, spec.path).unwrap().is_some()),
                "missing catalog path {}",
                spec.path
            );
        }
        for template in OUTPUT_TEMPLATES
            .iter()
            .filter(|template| template.section == "Outputs / Shader")
        {
            let path = format!("output \"eDP-1\".{}", template.suffix);
            assert!(
                shader_references()
                    .iter()
                    .any(|text| crate::current(text, &path).unwrap().is_some()),
                "missing catalog path {path}"
            );
        }
    }

    #[test]
    fn shader_switches_write_kdl_that_niri_accepts() {
        let base = r#"
global-shader {
    source "tex2D_screen(c.xy)"
}
layout {
    focus-ring {
        shader {
            path "/tmp/ring.frag"
        }
    }
    border {
        shader {
            path "/tmp/border.frag"
        }
    }
}
"#;
        // `unwrap(argument)` booleans (draw-inside, enable, animated) need a
        // value; a bare flag is a decode error. Flag-typed children are fine
        // bare, so write each kind the way the catalog does and let niri decide.
        for spec in
            shader_specs().filter(|spec| matches!(spec.kind, Kind::Bool { .. } | Kind::Flag))
        {
            let edit = if spec.kind == Kind::Flag {
                crate::Edit::flag(spec.path, true)
            } else {
                crate::Edit::new(spec.path, "false")
            };
            let patched = crate::patch(base, &edit).unwrap();
            niri_config::Config::parse_mem(&patched)
                .unwrap_or_else(|err| panic!("{} wrote invalid KDL: {err}", spec.path));
        }
    }

    #[test]
    fn shader_reference_config_round_trips_through_the_patcher() {
        for text in shader_references() {
            let report = crate::validate(text);
            assert!(report.errors.is_empty(), "{text}: {:?}", report.errors);
        }
    }

    #[test]
    fn pass_chain_rows_are_multiline() {
        let text = "output \"eDP-1\" {\n}\n";
        for path in [
            "global-shader.pass-chain",
            "region-shader.pass-chain",
            "output \"eDP-1\".shader.pass-chain",
        ] {
            let spec = find(text, path).unwrap_or_else(|| panic!("missing {path}"));
            assert_eq!(spec.kind, Kind::Multiline, "{path}");
        }
    }

    #[test]
    fn normalize_handles_raw_and_choices() {
        assert_eq!(normalize(Kind::Raw, " x=0 y=5 ").unwrap(), "x=0 y=5");
        assert_eq!(
            normalize(Kind::Choice(&["normal", "tabbed"]), "tabbed").unwrap(),
            "tabbed"
        );
        assert!(normalize(Kind::Choice(&["normal", "tabbed"]), "other").is_err());
    }

    #[test]
    fn max_bpc_accepts_only_the_values_niri_accepts() {
        // The output row uses an explicit allowed-value set, not a plain
        // integer range.
        let spec = OUTPUT_TEMPLATES
            .iter()
            .find(|template| template.suffix == "max-bpc")
            .expect("max-bpc row");
        assert_eq!(spec.kind, Kind::OneOfInt(&[6, 8, 10, 12, 14, 16]));

        let mut accepted = Vec::new();
        for value in 0..=u8::MAX {
            let text = value.to_string();
            let accepted_here = normalize(spec.kind, &text).is_ok();
            assert_eq!(
                accepted_here,
                niri_ipc::MaxBpc::try_from(value).is_ok(),
                "max-bpc {value}"
            );
            if accepted_here {
                accepted.push(value);
            }
        }
        assert_eq!(accepted, vec![6, 8, 10, 12, 14, 16]);
        assert!(normalize(spec.kind, "7").is_err());
        assert!(normalize(spec.kind, "300").is_err());
    }

    #[test]
    fn border_width_accepts_float_or_int_up_to_65535() {
        for path in ["layout.focus-ring.width", "layout.border.width"] {
            let kind = CATALOG
                .iter()
                .find(|spec| spec.path == path)
                .unwrap_or_else(|| panic!("missing {path}"))
                .kind;
            assert!(matches!(kind, Kind::Float { .. }), "{path} is FloatOrInt");
            assert_eq!(normalize(kind, "96").unwrap(), "96");
            assert_eq!(normalize(kind, "100.5").unwrap(), "100.5");
            assert_eq!(normalize(kind, "65535").unwrap(), "65535");
            assert!(
                normalize(kind, "65536").is_err(),
                "{path} above the maximum"
            );
            assert!(normalize(kind, "-1").is_err(), "{path} below the minimum");
        }
        // The compositor's own parser accepts the widened values.
        let config = "layout {\n    focus-ring {\n        width 96\n    }\n    border {\n        width 100.5\n    }\n}\n";
        niri_config::Config::parse_mem(config).expect("niri accepts FloatOrInt border widths");
    }

    #[test]
    fn gaps_reject_negative_values() {
        let kind = CATALOG
            .iter()
            .find(|spec| spec.path == "layout.gaps")
            .expect("gaps row")
            .kind;
        assert_eq!(normalize(kind, "0").unwrap(), "0");
        assert_eq!(normalize(kind, "12.5").unwrap(), "12.5");
        assert!(normalize(kind, "-1").is_err(), "negative gaps");
        niri_config::Config::parse_mem("layout {\n    gaps -1\n}\n")
            .expect_err("niri rejects negative gaps");
    }

    #[test]
    fn bool_and_number_rows_carry_niri_defaults() {
        let default = |path: &str| {
            CATALOG
                .iter()
                .find(|spec| spec.path == path)
                .unwrap_or_else(|| panic!("missing {path}"))
                .kind
                .default_value()
        };
        // A Bool that niri enables by default must not read as off.
        assert_eq!(
            default("grid-overview.grid-all-monitors").as_deref(),
            Some("true")
        );
        assert_eq!(
            default("layout.shadow.draw-behind-window").as_deref(),
            Some("false")
        );
        // Numbers show the parser's default, not the control minimum.
        assert_eq!(default("layout.gaps").as_deref(), Some("16"));
        assert_eq!(
            default("input.keyboard.repeat-delay").as_deref(),
            Some("600")
        );
        assert_eq!(default("overview.zoom").as_deref(), Some("0.5"));
        // Kinds without a default keep the old fallback.
        assert_eq!(default("layout.main-axis"), None);
        assert_eq!(Kind::Flag.default_value(), None);
    }

    #[test]
    fn uncatalogued_paths_reports_unknown_keys() {
        let text = "layout {\n    gaps 12\n    made-up-option 1\n}\n";
        assert_eq!(
            uncatalogued_paths(text).unwrap(),
            vec!["layout.made-up-option"]
        );
    }

    #[test]
    fn uncatalogued_paths_matches_arg_bearing_blocks() {
        // A named device block keeps its argument in the path, while the static
        // catalog path is canonical and arg-less; matching must tolerate that.
        let text = "input {\n    keyboard \"logitech\" {\n        repeat-delay 200\n    }\n}\n";
        assert_eq!(
            config_paths(text).unwrap(),
            vec![r#"input.keyboard "logitech".repeat-delay"#]
        );
        assert_eq!(uncatalogued_paths(text).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn pass_children_collapse_into_the_pass_chain_row() {
        // A pass chain is one multi-line value: its children are not separate
        // catalog keys, and the whole chain resolves through `pass-chain`.
        let text = "\
global-shader {
    pass {
        source \"tex2D_screen(c.xy)\"
        mode \"niri\"
    }
    pass {
        path \"/tmp/a.frag\"
    }
}
window-shaders {
    preset \"video\" {
        pass {
            path \"/tmp/v.frag\"
        }
    }
}
";
        assert_eq!(
            config_paths(text).unwrap(),
            vec![
                "global-shader.pass-chain",
                r#"window-shaders.preset "video".pass-chain"#,
            ]
        );
        assert_eq!(uncatalogued_paths(text).unwrap(), Vec::<String>::new());
    }
}
