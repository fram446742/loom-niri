use std::collections::HashSet;

use knuffel::errors::DecodeError;

use crate::appearance::{
    BorderRule, Color, DEFAULT_BACKDROP_COLOR, ShadowRule, WorkspaceShadow, WorkspaceShadowPart,
};
use crate::utils::{Flag, MergeWith, expect_only_children, parse_arg_node};
use crate::{Action, Bind, BoundAction, FloatOrInt, Key, Trigger};

#[derive(knuffel::Decode, Debug, Clone, PartialEq, Eq)]
pub struct SpawnAtStartup {
    #[knuffel(arguments)]
    pub command: Vec<String>,
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq, Eq)]
pub struct SpawnShAtStartup {
    #[knuffel(argument)]
    pub command: String,
}

#[derive(Debug, PartialEq)]
pub struct Cursor {
    pub xcursor_theme: String,
    pub xcursor_size: u8,
    pub hide_when_typing: bool,
    pub hide_after_inactive_ms: Option<u32>,
    pub shake_to_enlarge: Option<ShakeToEnlarge>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShakeToEnlarge {
    pub off: bool,
    pub zoom_factor: f64,
    pub hold_duration_ms: u32,
    pub threshold: f64,
    pub grow: bool,
    pub grow_speed: f64,
}

impl Default for ShakeToEnlarge {
    fn default() -> Self {
        Self {
            off: false,
            zoom_factor: 5.0,
            hold_duration_ms: 1500,
            threshold: 2000.0,
            grow: false,
            grow_speed: 0.01,
        }
    }
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq)]
pub struct ShakeToEnlargePart {
    #[knuffel(child)]
    pub off: bool,
    #[knuffel(child)]
    pub on: bool,
    #[knuffel(child, unwrap(argument))]
    pub zoom_factor: Option<FloatOrInt<0, { i32::MAX }>>,
    #[knuffel(child, unwrap(argument))]
    pub hold_duration_ms: Option<u32>,
    #[knuffel(child, unwrap(argument))]
    pub threshold: Option<FloatOrInt<0, { i32::MAX }>>,
    #[knuffel(child)]
    pub grow: Option<Flag>,
    #[knuffel(child, unwrap(argument))]
    pub grow_speed: Option<FloatOrInt<0, { i32::MAX }>>,
}

impl MergeWith<ShakeToEnlargePart> for ShakeToEnlarge {
    fn merge_with(&mut self, part: &ShakeToEnlargePart) {
        self.off |= part.off;
        if part.on {
            self.off = false;
        }

        merge!((self, part), zoom_factor, threshold, grow_speed, grow);
        merge_clone!((self, part), hold_duration_ms);
    }
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            xcursor_theme: String::from("default"),
            xcursor_size: 24,
            hide_when_typing: false,
            hide_after_inactive_ms: None,
            shake_to_enlarge: Some(ShakeToEnlarge::default()),
        }
    }
}

#[derive(knuffel::Decode, Debug, PartialEq)]
pub struct CursorPart {
    #[knuffel(child, unwrap(argument))]
    pub xcursor_theme: Option<String>,
    #[knuffel(child, unwrap(argument))]
    pub xcursor_size: Option<u8>,
    #[knuffel(child)]
    pub hide_when_typing: Option<Flag>,
    #[knuffel(child, unwrap(argument))]
    pub hide_after_inactive_ms: Option<u32>,
    #[knuffel(child)]
    pub shake_to_enlarge: Option<ShakeToEnlargePart>,
}

impl MergeWith<CursorPart> for Cursor {
    fn merge_with(&mut self, part: &CursorPart) {
        merge_clone!((self, part), xcursor_theme, xcursor_size);
        merge!((self, part), hide_when_typing);
        merge_clone_opt!((self, part), hide_after_inactive_ms);
        if let Some(x) = &part.shake_to_enlarge {
            if let Some(s) = &mut self.shake_to_enlarge {
                s.merge_with(x);
            } else {
                self.shake_to_enlarge = Some(ShakeToEnlarge::from_part(x));
            }
        }
    }
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq)]
pub struct ScreenshotPath(#[knuffel(argument)] pub Option<String>);

impl Default for ScreenshotPath {
    fn default() -> Self {
        Self(Some(String::from(
            "~/Pictures/Screenshots/Screenshot from %Y-%m-%d %H-%M-%S.png",
        )))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyOverlay {
    pub skip_at_startup: bool,
    pub hide_not_bound: bool,
}

#[derive(knuffel::Decode, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyOverlayPart {
    #[knuffel(child)]
    pub skip_at_startup: Option<Flag>,
    #[knuffel(child)]
    pub hide_not_bound: Option<Flag>,
}

impl MergeWith<HotkeyOverlayPart> for HotkeyOverlay {
    fn merge_with(&mut self, part: &HotkeyOverlayPart) {
        merge!((self, part), skip_at_startup, hide_not_bound);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigNotification {
    pub disable_failed: bool,
}

#[derive(knuffel::Decode, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigNotificationPart {
    #[knuffel(child)]
    pub disable_failed: Option<Flag>,
}

impl MergeWith<ConfigNotificationPart> for ConfigNotification {
    fn merge_with(&mut self, part: &ConfigNotificationPart) {
        merge!((self, part), disable_failed);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Clipboard {
    pub disable_primary: bool,
}

#[derive(knuffel::Decode, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ClipboardPart {
    #[knuffel(child)]
    pub disable_primary: Option<Flag>,
}

impl MergeWith<ClipboardPart> for Clipboard {
    fn merge_with(&mut self, part: &ClipboardPart) {
        merge!((self, part), disable_primary);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Magnifier {
    pub off: bool,
    pub zoom_factor: f64,
    pub track_cursor: bool,
    pub scale_cursor: bool,
    /// Fraction of the visible area that one move-magnifier step moves the view by.
    pub move_step: f64,
    /// Binds that take precedence over the regular binds while the magnifier is on.
    pub binds: Vec<Bind>,
}

impl Default for Magnifier {
    fn default() -> Self {
        Self {
            off: false,
            zoom_factor: 2.0,
            track_cursor: true,
            scale_cursor: true,
            move_step: 0.05,
            binds: Vec::new(),
        }
    }
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq)]
pub struct MagnifierPart {
    #[knuffel(child)]
    pub off: bool,
    #[knuffel(child)]
    pub on: bool,
    #[knuffel(child, unwrap(argument))]
    pub zoom_factor: Option<FloatOrInt<0, { i32::MAX }>>,
    #[knuffel(child)]
    pub track_cursor: Option<Flag>,
    #[knuffel(child)]
    pub scale_cursor: Option<Flag>,
    #[knuffel(child, unwrap(argument))]
    pub move_step: Option<FloatOrInt<0, 1>>,
    #[knuffel(child)]
    pub binds: Option<MagnifierBinds>,
}

impl MergeWith<MagnifierPart> for Magnifier {
    fn merge_with(&mut self, part: &MagnifierPart) {
        self.off |= part.off;
        if part.on {
            self.off = false;
        }
        merge!(
            (self, part),
            zoom_factor,
            track_cursor,
            scale_cursor,
            move_step
        );

        if let Some(part) = &part.binds {
            // Remove existing binds matching any new bind.
            self.binds
                .retain(|bind| !part.0.iter().any(|new| new.key == bind.key));
            // Add all new binds.
            self.binds.extend(part.0.iter().cloned().map(Bind::from));
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MagnifierBind {
    pub key: Key,
    pub action: MagnifierAction,
    /// Explicit `repeat`; the default depends on the action.
    pub repeat: Option<bool>,
    pub allow_inhibiting: bool,
}

impl From<MagnifierBind> for Bind {
    fn from(x: MagnifierBind) -> Self {
        Self {
            key: x.key,
            action: BoundAction::Press(vec![Action::from(x.action)]),
            // Key repeat replays the bind, so a repeating toggle would turn the magnifier back on.
            repeat: x
                .repeat
                .unwrap_or(x.action != MagnifierAction::ToggleMagnifier),
            pass_through: None,
            cooldown: None,
            allow_when_locked: false,
            allow_inhibiting: x.allow_inhibiting,
            hotkey_overlay_title: None,
        }
    }
}

/// Actions allowed in the magnifier binds.
#[derive(knuffel::Decode, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MagnifierAction {
    MoveMagnifierLeft,
    MoveMagnifierRight,
    MoveMagnifierUp,
    MoveMagnifierDown,
    ToggleMagnifier,
}

impl From<MagnifierAction> for Action {
    fn from(x: MagnifierAction) -> Self {
        match x {
            MagnifierAction::MoveMagnifierLeft => Self::MoveMagnifierLeft,
            MagnifierAction::MoveMagnifierRight => Self::MoveMagnifierRight,
            MagnifierAction::MoveMagnifierUp => Self::MoveMagnifierUp,
            MagnifierAction::MoveMagnifierDown => Self::MoveMagnifierDown,
            MagnifierAction::ToggleMagnifier => Self::ToggleMagnifier,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct MagnifierBinds(pub Vec<MagnifierBind>);

impl<S> knuffel::Decode<S> for MagnifierBinds
where
    S: knuffel::traits::ErrorSpan,
{
    fn decode_node(
        node: &knuffel::ast::SpannedNode<S>,
        ctx: &mut knuffel::decode::Context<S>,
    ) -> Result<Self, DecodeError<S>> {
        expect_only_children(node, ctx);

        let mut seen_keys = HashSet::new();

        let mut binds = Vec::new();

        for child in node.children() {
            match MagnifierBind::decode_node(child, ctx) {
                Ok(bind) => {
                    if !seen_keys.insert(bind.key) {
                        ctx.emit_error(DecodeError::unexpected(
                            &child.node_name,
                            "keybind",
                            "duplicate keybind",
                        ));
                        continue;
                    }

                    binds.push(bind);
                }
                Err(e) => {
                    ctx.emit_error(e);
                }
            }
        }

        Ok(Self(binds))
    }
}

impl<S> knuffel::Decode<S> for MagnifierBind
where
    S: knuffel::traits::ErrorSpan,
{
    fn decode_node(
        node: &knuffel::ast::SpannedNode<S>,
        ctx: &mut knuffel::decode::Context<S>,
    ) -> Result<Self, DecodeError<S>> {
        if let Some(type_name) = &node.type_name {
            ctx.emit_error(DecodeError::unexpected(
                type_name,
                "type name",
                "no type name expected for this node",
            ));
        }

        for val in node.arguments.iter() {
            ctx.emit_error(DecodeError::unexpected(
                &val.literal,
                "argument",
                "no arguments expected for this node",
            ));
        }

        let key = node
            .node_name
            .parse::<Key>()
            .map_err(|e| DecodeError::conversion(&node.node_name, e.wrap_err("invalid keybind")))?;

        // FIXME: To support this, all the mods_with_mouse_binds()/mods_with_wheel_binds()/etc.
        // will need to learn about magnifier bindings.
        if !matches!(key.trigger, Trigger::Keysym(_)) {
            ctx.emit_error(DecodeError::unexpected(
                &node.node_name,
                "key",
                "key must be a keyboard key (others are unsupported here for now)",
            ));
        }

        let mut repeat = None;
        let mut allow_inhibiting = true;
        for (name, val) in &node.properties {
            match &***name {
                "repeat" => {
                    repeat = Some(knuffel::traits::DecodeScalar::decode(val, ctx)?);
                }
                "allow-inhibiting" => {
                    allow_inhibiting = knuffel::traits::DecodeScalar::decode(val, ctx)?;
                }
                name_str => {
                    ctx.emit_error(DecodeError::unexpected(
                        name,
                        "property",
                        format!("unexpected property `{}`", name_str.escape_default()),
                    ));
                }
            }
        }

        let mut children = node.children();

        // If the action is invalid but the key is fine, we still want to return something.
        // That way, the parent can handle the existence of duplicate keybinds,
        // even if their contents are not valid.
        let dummy = Self {
            key,
            action: MagnifierAction::ToggleMagnifier,
            repeat: None,
            allow_inhibiting: true,
        };

        if let Some(child) = children.next() {
            for unwanted_child in children {
                ctx.emit_error(DecodeError::unexpected(
                    unwanted_child,
                    "node",
                    "only one action is allowed per keybind",
                ));
            }
            match MagnifierAction::decode_node(child, ctx) {
                Ok(action) => Ok(Self {
                    key,
                    action,
                    repeat,
                    allow_inhibiting,
                }),
                Err(e) => {
                    ctx.emit_error(e);
                    Ok(dummy)
                }
            }
        } else {
            ctx.emit_error(DecodeError::missing(
                node,
                "expected an action for this keybind",
            ));
            Ok(dummy)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Overview {
    pub zoom: f64,
    pub backdrop_color: Color,
    pub workspace_shadow: WorkspaceShadow,
    /// Focus-ring overrides used while the overview is open, merged on top of the layout ring.
    pub focus_ring: BorderRule,
    /// Window-shadow overrides used while the overview is open.
    pub shadow: ShadowRule,
    /// Optional zoom presets for cycling. If None/empty, zoom cycling is disabled.
    pub zoom_presets: Option<Vec<f64>>,
    /// When Some, the consolidated carousel mode is enabled: the overview
    /// applies to the focused output only, and zooming past `reveal_zoom`
    /// reveals sibling outputs as a carousel.
    pub consolidated_carousel: Option<ConsolidatedCarousel>,
    pub sticky_strip: StickyStrip,
    /// Where sticky windows live when focus moves to another output.
    pub sticky_follow: StickyFollow,
}

impl Default for Overview {
    fn default() -> Self {
        Self {
            zoom: 0.5,
            backdrop_color: DEFAULT_BACKDROP_COLOR,
            workspace_shadow: WorkspaceShadow::default(),
            focus_ring: BorderRule::default(),
            shadow: ShadowRule::default(),
            zoom_presets: None,
            consolidated_carousel: None,
            sticky_strip: StickyStrip::default(),
            sticky_follow: StickyFollow::default(),
        }
    }
}

/// Wrapper for parsing zoom presets from KDL arguments.
/// Usage: `zoom-presets 0.5 0.25 0.1`
#[derive(knuffel::Decode, Debug, Clone, PartialEq)]
pub struct ZoomPresets(#[knuffel(arguments)] pub Vec<f64>);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConsolidatedCarousel {
    pub reveal_zoom: f64,
    pub assembled_zoom: f64,
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq)]
pub struct ConsolidatedCarouselPart {
    #[knuffel(child, unwrap(argument))]
    pub reveal_zoom: Option<FloatOrInt<0, 1>>,
    #[knuffel(child, unwrap(argument))]
    pub assembled_zoom: Option<FloatOrInt<0, 1>>,
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq)]
pub struct OverviewPart {
    #[knuffel(child, unwrap(argument))]
    pub zoom: Option<FloatOrInt<0, 1>>,
    #[knuffel(child)]
    pub backdrop_color: Option<Color>,
    #[knuffel(child)]
    pub workspace_shadow: Option<WorkspaceShadowPart>,
    #[knuffel(child)]
    pub focus_ring: Option<BorderRule>,
    #[knuffel(child)]
    pub shadow: Option<ShadowRule>,
    #[knuffel(child)]
    pub zoom_presets: Option<ZoomPresets>,
    #[knuffel(child)]
    pub consolidated_carousel: Option<ConsolidatedCarouselPart>,
    #[knuffel(child)]
    pub sticky_strip: Option<StickyStripPart>,
    #[knuffel(child, unwrap(argument))]
    pub sticky_follow: Option<StickyFollow>,
}

impl MergeWith<OverviewPart> for Overview {
    fn merge_with(&mut self, part: &OverviewPart) {
        merge!(
            (self, part),
            zoom,
            workspace_shadow,
            focus_ring,
            shadow,
            sticky_strip
        );
        merge_clone!((self, part), sticky_follow);
        merge_clone!((self, part), backdrop_color);
        if let Some(presets) = &part.zoom_presets {
            self.zoom_presets = Some(presets.0.clone());
        }
        if let Some(cc) = &part.consolidated_carousel {
            let reveal = cc.reveal_zoom.map_or(0.48, |v| v.0);
            let assembled = cc.assembled_zoom.map_or(0.22, |v| v.0);
            let (reveal_zoom, assembled_zoom) = if assembled > 0.
                && assembled < reveal
                && reveal < 1.
            {
                (reveal, assembled)
            } else {
                warn!(
                    "overview.consolidated-carousel requires 0 < assembled-zoom < reveal-zoom < 1 \
                         (got assembled={assembled}, reveal={reveal}); using defaults 0.22 / 0.48"
                );
                (0.48, 0.22)
            };
            self.consolidated_carousel = Some(ConsolidatedCarousel {
                reveal_zoom,
                assembled_zoom,
            });
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GridOverview {
    pub gap: f64,
    pub padding: GridOverviewPadding,
    /// The smallest scale the grid shows windows at; below it, they overlap instead.
    pub min_scale: f64,
    /// On-screen width of the focus ring around the focused cell, in logical pixels.
    ///
    /// `None` keeps the width of the window's own focus ring. Either way, the width doesn't shrink
    /// with the cells.
    pub focus_ring_width: Option<f64>,
    pub focus_ring_transition: GridFocusRingTransition,
    pub focus_follows_mouse: Option<GridFocusFollowsMouse>,
    pub grid_all_monitors: bool,
    pub default_mod_action: bool,
    pub minimized_highlight: GridMinimizedHighlight,
    pub sticky_strip: StickyStrip,
}

/// How the focus ring goes from one grid cell to another.
///
/// Timing comes from `animations { focus-ring }`.
#[derive(knuffel::DecodeScalar, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GridFocusRingTransition {
    /// The ring appears on the new cell right away.
    None,
    /// The new cell's ring grows out from its edge while the old one shrinks back and fades.
    #[default]
    Grow,
    /// One ring slides from the old cell to the new one.
    Slide,
}

/// Moving the mouse moves the grid focus to the cell under the pointer.
#[derive(knuffel::Decode, Debug, Clone, Copy, PartialEq)]
pub struct GridFocusFollowsMouse {
    /// How far the pointer has to move after the focus was last set some other way, in logical
    /// pixels, before the focus follows it.
    #[knuffel(property)]
    pub min_distance: Option<FloatOrInt<0, 65535>>,
}

impl GridFocusFollowsMouse {
    pub fn min_distance(&self) -> f64 {
        self.min_distance.map_or(8., |d| d.0)
    }
}

/// Highlight drawn behind the grid cell of a minimized window.
///
/// Minimized windows only exist in the Grid Overview, where they otherwise look exactly like
/// normal windows. The highlight extends past the cell on every side, so it reads as a colored
/// frame around the thumbnail without touching the window's own opacity.
///
/// Mirrors the recent-windows [`MruHighlight`](crate::recent_windows::MruHighlight), values
/// included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridMinimizedHighlight {
    pub off: bool,
    pub color: Color,
    pub urgent_color: Color,
    /// How far the highlight extends past the cell, in logical pixels.
    pub padding: f64,
    /// Corner radius of the frame.
    ///
    /// `None` keeps the frame concentric with the window's rounded corners, like the focus ring.
    pub corner_radius: Option<f64>,
    /// Opacity of the dark layer over minimized thumbnails, from 0 (none) to 1.
    ///
    /// Unlike the frame, it sits on the thumbnail itself, so it stays visible under the focus
    /// ring, and it doesn't make the window see-through, which background effects like blur
    /// couldn't follow.
    pub dim: f64,
}

impl Default for GridMinimizedHighlight {
    fn default() -> Self {
        Self {
            off: false,
            // Recent-windows' grey, at 70% alpha so the frame blends into the backdrop.
            color: Color::from_rgba8_unpremul(153, 153, 153, 179),
            urgent_color: Color::new_unpremul(1., 0.6, 0.6, 1.),
            // Recent-windows uses 30, which is sized for full-screen previews. Grid cells sit a
            // `gap` apart (16 by default), so the frame has to stay inside half of that.
            padding: 6.,
            corner_radius: None,
            dim: 0.4,
        }
    }
}

#[derive(knuffel::Decode, Debug, Default, Clone, Copy, PartialEq)]
pub struct GridMinimizedHighlightPart {
    #[knuffel(child)]
    pub off: bool,
    #[knuffel(child)]
    pub on: bool,
    #[knuffel(child)]
    pub color: Option<Color>,
    #[knuffel(child)]
    pub urgent_color: Option<Color>,
    #[knuffel(child, unwrap(argument))]
    pub padding: Option<FloatOrInt<0, 65535>>,
    #[knuffel(child, unwrap(argument))]
    pub corner_radius: Option<FloatOrInt<0, 65535>>,
    #[knuffel(child, unwrap(argument))]
    pub dim: Option<FloatOrInt<0, 1>>,
}

impl MergeWith<GridMinimizedHighlightPart> for GridMinimizedHighlight {
    fn merge_with(&mut self, part: &GridMinimizedHighlightPart) {
        self.off |= part.off;
        if part.on {
            self.off = false;
        }
        merge_clone!((self, part), color, urgent_color);
        merge!((self, part), padding, dim);
        if let Some(corner_radius) = part.corner_radius {
            self.corner_radius = Some(corner_radius.0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridOverviewPadding {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

impl GridOverviewPadding {
    pub fn uniform(value: f64) -> Self {
        Self {
            left: value,
            right: value,
            top: value,
            bottom: value,
        }
    }
}

impl Default for GridOverviewPadding {
    fn default() -> Self {
        Self::uniform(80.)
    }
}

impl Default for GridOverview {
    fn default() -> Self {
        Self {
            gap: 16.,
            padding: GridOverviewPadding::default(),
            min_scale: 0.08,
            // The focus ring marks the focused cell; scaling it up would misrepresent the window's
            // size next to the others.
            focus_ring_width: None,
            focus_ring_transition: GridFocusRingTransition::default(),
            focus_follows_mouse: None,
            grid_all_monitors: true,
            default_mod_action: true,
            minimized_highlight: GridMinimizedHighlight::default(),
            sticky_strip: StickyStrip {
                enable: false,
                placement: StickyStripPlacement::Overlay,
                ..StickyStrip::default()
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridOverviewPaddingPart {
    Uniform(f64),
    Sides {
        left: Option<f64>,
        right: Option<f64>,
        top: Option<f64>,
        bottom: Option<f64>,
    },
}

impl GridOverviewPaddingPart {
    fn merge_into(&self, padding: &mut GridOverviewPadding) {
        match *self {
            Self::Uniform(value) => *padding = GridOverviewPadding::uniform(value),
            Self::Sides {
                left,
                right,
                top,
                bottom,
            } => {
                if let Some(left) = left {
                    padding.left = left;
                }
                if let Some(right) = right {
                    padding.right = right;
                }
                if let Some(top) = top {
                    padding.top = top;
                }
                if let Some(bottom) = bottom {
                    padding.bottom = bottom;
                }
            }
        }
    }
}

impl<S: knuffel::traits::ErrorSpan> knuffel::Decode<S> for GridOverviewPaddingPart {
    fn decode_node(
        node: &knuffel::ast::SpannedNode<S>,
        ctx: &mut knuffel::decode::Context<S>,
    ) -> Result<Self, knuffel::errors::DecodeError<S>> {
        let mut iter_args = node.arguments.iter();
        if let Some(val) = iter_args.next() {
            let value: FloatOrInt<0, { i32::MAX }> =
                knuffel::traits::DecodeScalar::decode(val, ctx)?;

            if let Some(val) = iter_args.next() {
                ctx.emit_error(knuffel::errors::DecodeError::unexpected(
                    &val.literal,
                    "argument",
                    "unexpected argument",
                ));
            }
            for child in node.children() {
                ctx.emit_error(knuffel::errors::DecodeError::unexpected(
                    child,
                    "node",
                    "no child nodes expected for `padding` with an argument",
                ));
            }
            for name in node.properties.keys() {
                ctx.emit_error(knuffel::errors::DecodeError::unexpected(
                    name,
                    "property",
                    "no properties expected for this node",
                ));
            }

            return Ok(Self::Uniform(value.0));
        }

        let mut left = None;
        let mut right = None;
        let mut top = None;
        let mut bottom = None;

        for child in node.children() {
            let value: FloatOrInt<0, { i32::MAX }> = match &**child.node_name {
                "left" | "right" | "top" | "bottom" => {
                    parse_arg_node(&child.node_name, child, ctx)?
                }
                name => {
                    ctx.emit_error(knuffel::errors::DecodeError::unexpected(
                        child,
                        "node",
                        format!("unknown padding property `{name}`"),
                    ));
                    continue;
                }
            };

            match &**child.node_name {
                "left" => left = Some(value.0),
                "right" => right = Some(value.0),
                "top" => top = Some(value.0),
                "bottom" => bottom = Some(value.0),
                _ => unreachable!(),
            }
        }

        for name in node.properties.keys() {
            ctx.emit_error(knuffel::errors::DecodeError::unexpected(
                name,
                "property",
                "no properties expected for this node",
            ));
        }

        Ok(Self::Sides {
            left,
            right,
            top,
            bottom,
        })
    }
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq)]
pub struct GridOverviewPart {
    #[knuffel(child, unwrap(argument))]
    pub gap: Option<FloatOrInt<0, { i32::MAX }>>,
    #[knuffel(child)]
    pub padding: Option<GridOverviewPaddingPart>,
    #[knuffel(child, unwrap(argument))]
    pub min_scale: Option<FloatOrInt<0, 1>>,
    #[knuffel(child, unwrap(argument))]
    pub focus_ring_width: Option<FloatOrInt<0, 65535>>,
    #[knuffel(child, unwrap(argument))]
    pub focus_ring_transition: Option<GridFocusRingTransition>,
    #[knuffel(child)]
    pub focus_follows_mouse: Option<GridFocusFollowsMouse>,
    #[knuffel(child, unwrap(argument))]
    pub grid_all_monitors: Option<bool>,
    #[knuffel(child, unwrap(argument))]
    pub default_mod_action: Option<bool>,
    #[knuffel(child)]
    pub minimized_highlight: Option<GridMinimizedHighlightPart>,
    #[knuffel(child)]
    pub sticky_strip: Option<StickyStripPart>,
}

impl MergeWith<GridOverviewPart> for GridOverview {
    fn merge_with(&mut self, part: &GridOverviewPart) {
        if let Some(gap) = &part.gap {
            self.gap = gap.0;
        }
        if let Some(padding) = &part.padding {
            padding.merge_into(&mut self.padding);
        }
        if let Some(min_scale) = &part.min_scale {
            self.min_scale = min_scale.0;
        }
        if let Some(focus_ring_width) = &part.focus_ring_width {
            self.focus_ring_width = Some(focus_ring_width.0);
        }
        if let Some(focus_ring_transition) = part.focus_ring_transition {
            self.focus_ring_transition = focus_ring_transition;
        }
        if let Some(focus_follows_mouse) = part.focus_follows_mouse {
            self.focus_follows_mouse = Some(focus_follows_mouse);
        }
        if let Some(grid_all_monitors) = part.grid_all_monitors {
            self.grid_all_monitors = grid_all_monitors;
        }
        if let Some(default_mod_action) = part.default_mod_action {
            self.default_mod_action = default_mod_action;
        }
        merge!((self, part), minimized_highlight, sticky_strip);
    }
}

/// Where sticky windows live when focus moves to another output.
#[derive(knuffel::DecodeScalar, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StickyFollow {
    /// Follow the focused workspace, moving to its output.
    Focused,
    /// Stay on the output the window was made sticky on.
    #[default]
    OwnOutput,
}

/// Options for the sticky-window strip shown by an overview.
#[derive(Debug, Clone, PartialEq)]
pub struct StickyStrip {
    pub enable: bool,
    pub height: StickyStripHeight,
    pub placement: StickyStripPlacement,
    pub order: StickyStripOrder,
    pub custom_order: Vec<StickyOrderMatch>,
}

impl Default for StickyStrip {
    fn default() -> Self {
        Self {
            enable: true,
            height: StickyStripHeight::default(),
            placement: StickyStripPlacement::default(),
            order: StickyStripOrder::default(),
            custom_order: Vec::new(),
        }
    }
}

/// Height of the sticky strip: a percentage of the working area, or logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StickyStripHeight {
    Percent(f64),
    Px(f64),
}

impl StickyStripHeight {
    pub const MIN_PERCENT: f64 = 5.;
    pub const MAX_PERCENT: f64 = 50.;
    pub const MIN_PX: f64 = 32.;
    pub const MAX_PX: f64 = 1024.;

    fn is_valid(self) -> bool {
        match self {
            Self::Percent(value) => (Self::MIN_PERCENT..=Self::MAX_PERCENT).contains(&value),
            Self::Px(value) => (Self::MIN_PX..=Self::MAX_PX).contains(&value),
        }
    }
}

impl Default for StickyStripHeight {
    fn default() -> Self {
        Self::Percent(15.)
    }
}

impl<S: knuffel::traits::ErrorSpan> knuffel::DecodeScalar<S> for StickyStripHeight {
    fn type_check(
        type_name: &Option<knuffel::span::Spanned<knuffel::ast::TypeName, S>>,
        ctx: &mut knuffel::decode::Context<S>,
    ) {
        if let Some(type_name) = type_name {
            ctx.emit_error(DecodeError::unexpected(
                type_name,
                "type name",
                "no type name expected for this node",
            ));
        }
    }

    fn raw_decode(
        val: &knuffel::span::Spanned<knuffel::ast::Literal, S>,
        ctx: &mut knuffel::decode::Context<S>,
    ) -> Result<Self, DecodeError<S>> {
        let height = match &**val {
            knuffel::ast::Literal::String(value) => {
                if let Some(percent) = value.strip_suffix('%') {
                    match percent.trim().parse::<f64>() {
                        Ok(percent) => Self::Percent(percent),
                        Err(e) => {
                            ctx.emit_error(DecodeError::conversion(val, e));
                            return Ok(Self::default());
                        }
                    }
                } else {
                    match value.trim().parse::<f64>() {
                        Ok(px) => Self::Px(px),
                        Err(e) => {
                            ctx.emit_error(DecodeError::conversion(val, e));
                            return Ok(Self::default());
                        }
                    }
                }
            }
            knuffel::ast::Literal::Int(value) => match i64::try_from(value) {
                Ok(px) => Self::Px(px as f64),
                Err(e) => {
                    ctx.emit_error(DecodeError::conversion(val, e));
                    return Ok(Self::default());
                }
            },
            knuffel::ast::Literal::Decimal(value) => match f64::try_from(value) {
                Ok(px) => Self::Px(px),
                Err(e) => {
                    ctx.emit_error(DecodeError::conversion(val, e));
                    return Ok(Self::default());
                }
            },
            _ => {
                ctx.emit_error(DecodeError::unsupported(
                    val,
                    "expected a percentage string or a pixel height",
                ));
                return Ok(Self::default());
            }
        };

        if !height.is_valid() {
            ctx.emit_error(DecodeError::conversion(
                val,
                format!(
                    "height must be between {}% and {}%, or between {} and {} px",
                    Self::MIN_PERCENT,
                    Self::MAX_PERCENT,
                    Self::MIN_PX,
                    Self::MAX_PX
                ),
            ));
            return Ok(Self::default());
        }

        Ok(height)
    }
}

/// Whether the strip reserves space (shrinking the overview area) or overlays it.
#[derive(knuffel::DecodeScalar, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StickyStripPlacement {
    #[default]
    Reserve,
    Overlay,
}

/// Order of the sticky windows in the strip.
#[derive(knuffel::DecodeScalar, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StickyStripOrder {
    #[default]
    Recent,
    NewestFirst,
    OldestFirst,
    Custom,
}

/// One `match` entry of a sticky strip's `custom-order`.
///
/// Every property is optional and an absent property is a wildcard, so an
/// empty `match` (no properties) matches every window. That is the natural
/// match-all and is kept as documented behaviour. Entries are positional with
/// the first match winning, so an empty entry placed first takes every window
/// and later entries get nothing.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StickyOrderMatch {
    pub app_id: Vec<String>,
    pub title: Option<String>,
    pub exclude_title: Option<String>,
    pub floating: Option<bool>,
    pub output: Option<String>,
}

impl<S: knuffel::traits::ErrorSpan> knuffel::Decode<S> for StickyOrderMatch {
    fn decode_node(
        node: &knuffel::ast::SpannedNode<S>,
        ctx: &mut knuffel::decode::Context<S>,
    ) -> Result<Self, DecodeError<S>> {
        if let Some(type_name) = &node.type_name {
            ctx.emit_error(DecodeError::unexpected(
                type_name,
                "type name",
                "no type name expected for this node",
            ));
        }

        for val in node.arguments.iter() {
            ctx.emit_error(DecodeError::unexpected(
                &val.literal,
                "argument",
                "no arguments expected for `match`",
            ));
        }

        for child in node.children() {
            ctx.emit_error(DecodeError::unexpected(
                child,
                "node",
                format!("unexpected node `{}`", child.node_name.escape_default()),
            ));
        }

        let mut result = Self::default();
        for (name, val) in &node.properties {
            match &***name {
                "app-id" => {
                    let app_id: String = knuffel::traits::DecodeScalar::decode(val, ctx)?;
                    // KDL has no list literal, so one property holds a comma-separated list.
                    // A repeated property would be dropped by the KDL parser, so it does not
                    // append.
                    result.app_id.extend(
                        app_id
                            .split(',')
                            .map(str::trim)
                            .filter(|app_id| !app_id.is_empty())
                            .map(String::from),
                    );
                }
                "title" => {
                    let title: String = knuffel::traits::DecodeScalar::decode(val, ctx)?;
                    check_regex(&val.literal, &title, ctx);
                    result.title = Some(title);
                }
                "exclude-title" => {
                    let exclude_title: String = knuffel::traits::DecodeScalar::decode(val, ctx)?;
                    check_regex(&val.literal, &exclude_title, ctx);
                    result.exclude_title = Some(exclude_title);
                }
                "floating" => {
                    result.floating = Some(knuffel::traits::DecodeScalar::decode(val, ctx)?)
                }
                "output" => result.output = Some(knuffel::traits::DecodeScalar::decode(val, ctx)?),
                name_str => {
                    ctx.emit_error(DecodeError::unexpected(
                        name,
                        "property",
                        format!("unexpected property `{}`", name_str.escape_default()),
                    ));
                }
            }
        }

        Ok(result)
    }
}

fn check_regex<S: knuffel::traits::ErrorSpan>(
    val: &knuffel::span::Spanned<knuffel::ast::Literal, S>,
    pattern: &str,
    ctx: &mut knuffel::decode::Context<S>,
) {
    if let Err(e) = regex::Regex::new(pattern) {
        ctx.emit_error(DecodeError::conversion(val, e));
    }
}

#[derive(knuffel::Decode, Debug, Default, Clone, PartialEq)]
pub struct StickyOrderPart {
    #[knuffel(children(name = "match"))]
    pub matches: Vec<StickyOrderMatch>,
}

#[derive(knuffel::Decode, Debug, Default, Clone, PartialEq)]
pub struct StickyStripPart {
    #[knuffel(child)]
    pub off: bool,
    #[knuffel(child)]
    pub on: bool,
    #[knuffel(child, unwrap(argument))]
    pub height: Option<StickyStripHeight>,
    #[knuffel(child, unwrap(argument))]
    pub placement: Option<StickyStripPlacement>,
    #[knuffel(child, unwrap(argument))]
    pub order: Option<StickyStripOrder>,
    #[knuffel(child)]
    pub custom_order: Option<StickyOrderPart>,
}

impl MergeWith<StickyStripPart> for StickyStrip {
    fn merge_with(&mut self, part: &StickyStripPart) {
        if part.off {
            self.enable = false;
        }
        if part.on {
            self.enable = true;
        }
        if let Some(height) = part.height {
            self.height = height;
        }
        if let Some(placement) = part.placement {
            self.placement = placement;
        }
        if let Some(order) = part.order {
            self.order = order;
        }
        if let Some(custom_order) = &part.custom_order {
            self.custom_order
                .extend(custom_order.matches.iter().cloned());
        }
    }
}

#[derive(knuffel::Decode, Debug, Default, Clone, PartialEq, Eq)]
pub struct Environment(#[knuffel(children)] pub Vec<EnvironmentVariable>);

#[derive(knuffel::Decode, Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentVariable {
    #[knuffel(node_name)]
    pub name: String,
    #[knuffel(argument)]
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XwaylandSatellite {
    pub off: bool,
    pub path: String,
}

impl Default for XwaylandSatellite {
    fn default() -> Self {
        Self {
            off: false,
            path: String::from("xwayland-satellite"),
        }
    }
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq, Eq)]
pub struct XwaylandSatellitePart {
    #[knuffel(child)]
    pub off: bool,
    #[knuffel(child)]
    pub on: bool,
    #[knuffel(child, unwrap(argument))]
    pub path: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Agent {
    pub off: bool,
    /// Deprecated and ignored: the agent seat is only visible to clients connected through the
    /// agent socket. Kept so existing configs still parse.
    pub hide_seat_from: Vec<String>,
}

#[derive(knuffel::Decode, Debug, Clone, PartialEq, Eq)]
pub struct AgentPart {
    #[knuffel(child)]
    pub off: bool,
    #[knuffel(child)]
    pub on: bool,
    #[knuffel(child, unwrap(arguments))]
    pub hide_seat_from: Option<Vec<String>>,
}

impl MergeWith<AgentPart> for Agent {
    fn merge_with(&mut self, part: &AgentPart) {
        self.off |= part.off;
        if part.on {
            self.off = false;
        }

        if let Some(names) = &part.hide_seat_from {
            self.hide_seat_from.extend(names.iter().cloned());
        }
    }
}

impl MergeWith<XwaylandSatellitePart> for XwaylandSatellite {
    fn merge_with(&mut self, part: &XwaylandSatellitePart) {
        self.off |= part.off;
        if part.on {
            self.off = false;
        }

        merge_clone!((self, part), path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    #[test]
    fn parses_both_sticky_strip_blocks() {
        let config = Config::parse_mem(
            r#"
        overview {
            sticky-strip {
                on
                height "20%"
                placement "overlay"
                order "newest-first"
                custom-order {
                    match app-id="zen" title="(?i)picture-in-picture"
                    match app-id="mpv,celluloid" floating=true
                }
            }
        }
        grid-overview {
            sticky-strip {
                height 120
                order "custom"
            }
        }
    "#,
        )
        .unwrap();
        let overview = &config.overview.sticky_strip;
        assert!(overview.enable);
        assert_eq!(overview.height, StickyStripHeight::Percent(20.0));
        assert_eq!(overview.placement, StickyStripPlacement::Overlay);
        assert_eq!(overview.order, StickyStripOrder::NewestFirst);
        assert_eq!(overview.custom_order.len(), 2);
        assert_eq!(overview.custom_order[0].app_id, vec!["zen"]);
        assert_eq!(overview.custom_order[1].floating, Some(true));
        assert_eq!(
            config.grid_overview.sticky_strip.height,
            StickyStripHeight::Px(120.0)
        );
    }

    #[test]
    fn custom_order_blocks_extend_in_merge_order() {
        // `custom-order` extends instead of replacing, so a second block (from
        // the same file or an include) is appended after the first.
        let entry = |app_id: &str| StickyOrderMatch {
            app_id: vec![app_id.to_owned()],
            ..StickyOrderMatch::default()
        };
        let mut strip = StickyStrip::default();
        strip.merge_with(&StickyStripPart {
            custom_order: Some(StickyOrderPart {
                matches: vec![entry("first")],
            }),
            ..StickyStripPart::default()
        });
        strip.merge_with(&StickyStripPart {
            custom_order: Some(StickyOrderPart {
                matches: vec![entry("second"), entry("third")],
            }),
            ..StickyStripPart::default()
        });
        let app_ids: Vec<_> = strip
            .custom_order
            .iter()
            .map(|entry| entry.app_id.clone())
            .collect();
        assert_eq!(
            app_ids,
            vec![
                vec!["first".to_string()],
                vec!["second".to_string()],
                vec!["third".to_string()],
            ]
        );
    }

    #[test]
    fn sticky_follow_parses_and_defaults_to_own_output() {
        let config = Config::default();
        assert_eq!(config.overview.sticky_follow, StickyFollow::OwnOutput);

        let config = Config::parse_mem(r#"overview { sticky-follow "focused"; }"#).unwrap();
        assert_eq!(config.overview.sticky_follow, StickyFollow::Focused);

        let config = Config::parse_mem(r#"overview { sticky-follow "own-output"; }"#).unwrap();
        assert_eq!(config.overview.sticky_follow, StickyFollow::OwnOutput);

        // The nsticky `on-hide` mode is not implemented.
        assert!(Config::parse_mem(r#"overview { sticky-follow "on-hide"; }"#).is_err());
    }

    #[test]
    fn sticky_strip_defaults_differ_per_block() {
        let config = Config::default();
        assert!(config.overview.sticky_strip.enable);
        assert_eq!(
            config.overview.sticky_strip.placement,
            StickyStripPlacement::Reserve
        );
        assert!(!config.grid_overview.sticky_strip.enable);
        assert_eq!(
            config.grid_overview.sticky_strip.placement,
            StickyStripPlacement::Overlay
        );
    }

    #[test]
    fn sticky_strip_enable_flags_parse_and_merge() {
        let config = Config::parse_mem("overview { sticky-strip { off; }; }").unwrap();
        assert!(!config.overview.sticky_strip.enable);

        let config = Config::parse_mem("grid-overview { sticky-strip { on; }; }").unwrap();
        assert!(config.grid_overview.sticky_strip.enable);

        // `on` wins over `off` within a block.
        let config = Config::parse_mem("overview { sticky-strip { off; on; }; }").unwrap();
        assert!(config.overview.sticky_strip.enable);

        // Merging follows AgentPart/XwaylandSatellitePart: `off` sticks until `on` clears it.
        let mut strip = StickyStrip {
            enable: true,
            ..StickyStrip::default()
        };
        strip.merge_with(&StickyStripPart {
            off: true,
            ..StickyStripPart::default()
        });
        assert!(!strip.enable);
        strip.merge_with(&StickyStripPart::default());
        assert!(!strip.enable);
        strip.merge_with(&StickyStripPart {
            on: true,
            ..StickyStripPart::default()
        });
        assert!(strip.enable);
    }

    #[test]
    fn rejects_out_of_range_height_and_unknown_pattern_fields() {
        assert!(Config::parse_mem(r#"overview { sticky-strip { height "2%"; }; }"#).is_err());
        assert!(Config::parse_mem(r#"overview { sticky-strip { height "5000"; }; }"#).is_err());
        assert!(
            Config::parse_mem(
                r#"overview { sticky-strip { custom-order { match bogus="x"; }; }; }"#
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_invalid_title_regexes() {
        assert!(
            Config::parse_mem(
                r#"overview { sticky-strip { custom-order { match title="(?i"; }; }; }"#
            )
            .is_err()
        );
        assert!(
            Config::parse_mem(
                r#"overview { sticky-strip { custom-order { match exclude-title="["; }; }; }"#
            )
            .is_err()
        );
        assert!(
            Config::parse_mem(
                r#"overview { sticky-strip { custom-order { match title="(?i)ok" exclude-title="^x$"; }; }; }"#
            )
            .is_ok()
        );
    }
}
