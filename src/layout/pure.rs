//! Pure layout helpers split out of [`super`] so formal verification can reach them without
//! the compositor dependency graph.

use niri_config::{Border, CornerRadius, Struts, TabIndicator, TabIndicatorPosition};
use smithay::utils::{Logical, Point, Rectangle, Size};

pub(crate) fn compute_new_view_offset(
    cur_x: f64,
    view_width: f64,
    new_col_x: f64,
    new_col_width: f64,
    gaps: f64,
) -> f64 {
    // If the column is wider than the view, always left-align it.
    if view_width <= new_col_width {
        return 0.;
    }

    // Compute the padding in case it needs to be smaller due to large tile width.
    let padding = ((view_width - new_col_width) / 2.).clamp(0., gaps);

    // Compute the desired new X with padding.
    let new_x = new_col_x - padding;
    let new_right_x = new_col_x + new_col_width + padding;

    // If the column is already fully visible, leave the view as is.
    if cur_x <= new_x && new_right_x <= cur_x + view_width {
        return -(new_col_x - cur_x);
    }

    // Otherwise, prefer the alignment that results in less motion from the current position.
    let dist_to_left = (cur_x - new_x).abs();
    let dist_to_right = ((cur_x + view_width) - new_right_x).abs();
    if dist_to_left <= dist_to_right {
        -padding
    } else {
        -(view_width - padding - new_col_width)
    }
}

pub(crate) fn compute_overview_zoom(target_zoom: f64, overview_progress: Option<f64>) -> f64 {
    // Clamp to some sane values.
    let zoom = target_zoom.clamp(0.0001, 0.75);

    if let Some(p) = overview_progress {
        (1. - p * (1. - zoom)).max(0.0001)
    } else {
        1.
    }
}

pub(crate) fn compute_working_area(
    parent_area: Rectangle<f64, Logical>,
    scale: f64,
    struts: Struts,
) -> Rectangle<f64, Logical> {
    let mut working_area = parent_area;

    // Add struts.
    working_area.size.w = f64::max(0., working_area.size.w - struts.left.0 - struts.right.0);
    working_area.loc.x += struts.left.0;

    working_area.size.h = f64::max(0., working_area.size.h - struts.top.0 - struts.bottom.0);
    working_area.loc.y += struts.top.0;

    // Round location to start at a physical pixel.
    let loc = working_area
        .loc
        .to_physical_precise_ceil(scale)
        .to_logical(scale);

    let mut size_diff = (loc - working_area.loc).to_size();
    size_diff.w = f64::min(working_area.size.w, size_diff.w);
    size_diff.h = f64::min(working_area.size.h, size_diff.h);

    working_area.size -= size_diff;
    working_area.loc = loc;

    working_area
}

pub(crate) fn compute_toplevel_bounds(
    border_config: Border,
    working_area_size: Size<f64, Logical>,
) -> Size<i32, Logical> {
    let mut border = 0.;
    if !border_config.off {
        border = border_config.width * 2.;
    }

    Size::from((
        f64::max(working_area_size.w - border, 1.),
        f64::max(working_area_size.h - border, 1.),
    ))
    .to_i32_floor()
}

pub(crate) fn bisect(
    mut yes: f64,
    mut no: f64,
    steps: u32,
    fits: impl Fn(f64) -> bool,
) -> (f64, f64) {
    for _ in 0..steps {
        let mid = (yes + no) / 2.;
        if fits(mid) {
            yes = mid;
        } else {
            no = mid;
        }
    }
    (yes, no)
}

/// Moves each edge of `from` toward `to`, the edges in front in the direction of motion with the
/// `lead` progress and the ones behind with the `trail` progress.
pub(crate) fn stretch_rect(
    from: Rectangle<f64, Logical>,
    to: Rectangle<f64, Logical>,
    lead: f64,
    trail: f64,
) -> Rectangle<f64, Logical> {
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let moves_right = to.loc.x + to.size.w / 2. >= from.loc.x + from.size.w / 2.;
    let moves_down = to.loc.y + to.size.h / 2. >= from.loc.y + from.size.h / 2.;
    let (left_t, right_t) = if moves_right {
        (trail, lead)
    } else {
        (lead, trail)
    };
    let (top_t, bottom_t) = if moves_down {
        (trail, lead)
    } else {
        (lead, trail)
    };

    let left = lerp(from.loc.x, to.loc.x, left_t);
    let right = lerp(from.loc.x + from.size.w, to.loc.x + to.size.w, right_t);
    let top = lerp(from.loc.y, to.loc.y, top_t);
    let bottom = lerp(from.loc.y + from.size.h, to.loc.y + to.size.h, bottom_t);
    Rectangle::new(
        Point::from((left, top)),
        Size::from(((right - left).max(0.), (bottom - top).max(0.))),
    )
}

pub(crate) fn lerp_radius(from: CornerRadius, to: CornerRadius, t: f32) -> CornerRadius {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    CornerRadius {
        top_left: lerp(from.top_left, to.top_left),
        top_right: lerp(from.top_right, to.top_right),
        bottom_right: lerp(from.bottom_right, to.bottom_right),
        bottom_left: lerp(from.bottom_left, to.bottom_left),
    }
}

/// Tabs inside a tile are laid out horizontally: a vertical bar next to the window would take
/// width the column doesn't reserve.
pub(crate) fn normalize_tab_indicator_config(mut config: TabIndicator) -> TabIndicator {
    config.position = match config.position {
        TabIndicatorPosition::Left | TabIndicatorPosition::Top => TabIndicatorPosition::Top,
        TabIndicatorPosition::Right | TabIndicatorPosition::Bottom => TabIndicatorPosition::Bottom,
    };
    config
}

/// Formal verification harness, run with Kani (`cargo kani`), not by `cargo test`.
/// See `docs/TESTING.md` for how to run it.
#[cfg(kani)]
mod verification {
    use super::*;

    fn any_progress() -> f64 {
        let quarters: u8 = kani::any();
        kani::assume(quarters <= 4);
        quarters as f64 / 4.
    }

    #[kani::proof]
    fn overview_zoom_is_bounded_monotone_and_exact_at_the_ends() {
        let target: i8 = kani::any();
        kani::assume((-2..=2).contains(&target));
        let target = target as f64 * 0.25;
        let clamped = target.clamp(0.0001, 0.75);

        let progress = any_progress();
        let zoom = compute_overview_zoom(target, Some(progress));

        assert!((0.0001..=1.).contains(&zoom));
        assert_eq!(compute_overview_zoom(target, Some(0.)), 1.);
        assert_eq!(compute_overview_zoom(target, Some(1.)), clamped);
        assert_eq!(compute_overview_zoom(target, None), 1.);

        // Zoom is monotone non-increasing in progress.
        let later = any_progress();
        kani::assume(later >= progress);
        assert!(compute_overview_zoom(target, Some(later)) <= zoom);
    }

    #[kani::proof]
    fn new_view_offset_contains_the_column_and_stays_within_one_view() {
        let cur_x: i8 = kani::any();
        kani::assume((-8..=8).contains(&cur_x));
        let cur_x = cur_x as f64;
        let new_col_x: i8 = kani::any();
        kani::assume((-8..=8).contains(&new_col_x));
        let new_col_x = new_col_x as f64;

        let view_width: i8 = kani::any();
        kani::assume((0..=8).contains(&view_width));
        let view_width = view_width as f64;
        let new_col_width: i8 = kani::any();
        kani::assume((0..=8).contains(&new_col_width));
        let new_col_width = new_col_width as f64;
        let gaps: i8 = kani::any();
        kani::assume((0..=8).contains(&gaps));
        let gaps = gaps as f64;

        kani::assume(view_width >= new_col_width);

        let offset = compute_new_view_offset(cur_x, view_width, new_col_x, new_col_width, gaps);

        // The offset is relative to the new column: the view is
        // [new_col_x + offset, new_col_x + offset + view_width].
        assert!(offset.abs() <= view_width);
        let view_left = new_col_x + offset;
        assert!(view_left <= new_col_x);
        assert!(new_col_x + new_col_width <= view_left + view_width);
    }

    fn any_extent() -> f64 {
        let v: i8 = kani::any();
        kani::assume((0..=8).contains(&v));
        v as f64
    }

    fn any_position() -> f64 {
        let v: i8 = kani::any();
        kani::assume((-2..=2).contains(&v));
        v as f64
    }

    fn any_rect() -> Rectangle<f64, Logical> {
        Rectangle::new(
            (any_position(), any_position()).into(),
            (any_extent(), any_extent()).into(),
        )
    }

    fn any_strut() -> niri_config::FloatOrInt<-65535, 65535> {
        let v: u8 = kani::any();
        kani::assume(v <= 4);
        niri_config::FloatOrInt(v as f64)
    }

    #[kani::proof]
    fn working_area_is_inside_the_parent_and_reserves_the_struts() {
        let parent = any_rect();
        let scale = if kani::any::<bool>() { 1. } else { 2. };
        let struts = Struts {
            left: any_strut(),
            right: any_strut(),
            top: any_strut(),
            bottom: any_strut(),
        };

        let area = compute_working_area(parent, scale, struts);

        assert!(area.size.w >= 0. && area.size.h >= 0.);
        assert!(area.loc.x >= parent.loc.x + struts.left.0);
        assert!(area.loc.y >= parent.loc.y + struts.top.0);

        if struts.left.0 + struts.right.0 <= parent.size.w
            && struts.top.0 + struts.bottom.0 <= parent.size.h
        {
            assert!(area.loc.x + area.size.w <= parent.loc.x + parent.size.w);
            assert!(area.loc.y + area.size.h <= parent.loc.y + parent.size.h);
        }

        if struts.left.0 == 0.
            && struts.right.0 == 0.
            && struts.top.0 == 0.
            && struts.bottom.0 == 0.
            && scale == 1.
        {
            assert_eq!(area, parent);
        }
    }

    #[kani::proof]
    fn toplevel_bounds_reserves_the_border_and_stays_positive() {
        let mut border = Border::default();
        border.off = kani::any();
        let width: u8 = kani::any();
        kani::assume(width <= 4);
        border.width = width as f64;

        let w = any_extent();
        let h = any_extent();
        let bounds = compute_toplevel_bounds(border.clone(), Size::from((w, h)));

        assert!(bounds.w >= 1 && bounds.h >= 1);
        let reserved = if border.off { 0. } else { border.width * 2. };
        assert_eq!(bounds.w, f64::max(w - reserved, 1.).floor() as i32);
        assert_eq!(bounds.h, f64::max(h - reserved, 1.).floor() as i32);
    }

    /// A 3-bit symbolic integer in 0..=7: no `assume`, so the solver sees exactly 8 values.
    fn any_three_bit() -> f64 {
        let a: bool = kani::any();
        let b: bool = kani::any();
        let c: bool = kani::any();
        (a as u8 + 2 * (b as u8) + 4 * (c as u8)) as f64
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn bisect_halves_the_bracket_around_a_monotone_threshold() {
        let yes = any_three_bit();
        let no = any_three_bit();
        let threshold = any_three_bit();
        kani::assume(yes <= threshold && threshold < no);
        let s0: bool = kani::any();
        let s1: bool = kani::any();
        let steps = s0 as u32 + 2 * (s1 as u32);

        let (lo, hi) = bisect(yes, no, steps, |x| x <= threshold);

        assert!(lo <= threshold);
        assert!(threshold < hi);
        assert!(lo <= hi);

        let mut width = no - yes;
        for _ in 0..steps {
            width /= 2.;
        }
        assert_eq!(hi - lo, width);
    }

    #[kani::proof]
    fn stretch_rect_interpolates_between_the_ends() {
        let from = any_rect();
        let to = any_rect();
        let lead_q: u8 = kani::any();
        kani::assume(lead_q <= 2);
        let lead = lead_q as f64 / 2.;
        let trail_q: u8 = kani::any();
        kani::assume(trail_q <= 2);
        let trail = trail_q as f64 / 2.;

        assert_eq!(stretch_rect(from, to, 0., 0.), from);
        assert_eq!(stretch_rect(from, to, 1., 1.), to);

        let mid = stretch_rect(from, to, lead, trail);
        assert!(mid.size.w >= 0. && mid.size.h >= 0.);

        let lo_x = from.loc.x.min(to.loc.x);
        let hi_x = (from.loc.x + from.size.w).max(to.loc.x + to.size.w);
        let lo_y = from.loc.y.min(to.loc.y);
        let hi_y = (from.loc.y + from.size.h).max(to.loc.y + to.size.h);
        assert!(mid.loc.x >= lo_x && mid.loc.x <= hi_x);
        assert!(mid.loc.y >= lo_y && mid.loc.y <= hi_y);
        assert!(mid.loc.x + mid.size.w >= lo_x && mid.loc.x + mid.size.w <= hi_x);
        assert!(mid.loc.y + mid.size.h >= lo_y && mid.loc.y + mid.size.h <= hi_y);
    }

    fn any_corner_radius() -> CornerRadius {
        fn any() -> f32 {
            let v: u8 = kani::any();
            kani::assume(v <= 4);
            v as f32
        }
        CornerRadius {
            top_left: any(),
            top_right: any(),
            bottom_right: any(),
            bottom_left: any(),
        }
    }

    #[kani::proof]
    fn lerp_radius_reaches_both_ends_and_stays_between() {
        let from = any_corner_radius();
        let to = any_corner_radius();

        assert_eq!(lerp_radius(from, to, 0.), from);
        assert_eq!(lerp_radius(from, to, 1.), to);

        let halves: u8 = kani::any();
        kani::assume(halves <= 2);
        let t = halves as f32 / 2.;
        let mid = lerp_radius(from, to, t);
        for (m, a, b) in [
            (mid.top_left, from.top_left, to.top_left),
            (mid.top_right, from.top_right, to.top_right),
            (mid.bottom_right, from.bottom_right, to.bottom_right),
            (mid.bottom_left, from.bottom_left, to.bottom_left),
        ] {
            assert!(m >= a.min(b) && m <= a.max(b));
        }
    }

    #[kani::proof]
    fn tab_indicator_config_is_horizontalized_idempotently() {
        use niri_config::TabIndicatorPosition;

        let positions = [
            TabIndicatorPosition::Left,
            TabIndicatorPosition::Right,
            TabIndicatorPosition::Top,
            TabIndicatorPosition::Bottom,
        ];
        let which: u8 = kani::any();
        kani::assume(which < 4);
        let mut config = TabIndicator::default();
        config.position = positions[which as usize];

        let normalized = normalize_tab_indicator_config(config);

        let expected = match config.position {
            TabIndicatorPosition::Left | TabIndicatorPosition::Top => TabIndicatorPosition::Top,
            _ => TabIndicatorPosition::Bottom,
        };
        assert_eq!(normalized.position, expected);
        assert!(matches!(
            normalized.position,
            TabIndicatorPosition::Top | TabIndicatorPosition::Bottom
        ));
        assert_eq!(
            normalized,
            TabIndicator {
                position: expected,
                ..config
            }
        );
        assert_eq!(normalize_tab_indicator_config(normalized), normalized);
    }
}
