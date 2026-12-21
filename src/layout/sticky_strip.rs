//! Geometry of the sticky-window strip shown by an overview.
//!
//! The strip is one row at the top of the working area. Every tile is as tall as the row, keeps
//! the window's aspect ratio, and the row scrolls horizontally when the tiles do not fit.
//!
//! The layout exposes two sets of rectangles: [`StripLayout::tiles`] are the full tile rects (draw
//! them clipped to [`StripLayout::strip`]), and [`StripLayout::visible`] are the same rects
//! intersected with the strip (hit-test those). A tile that is scrolled fully outside the strip
//! has no entry in `visible`.

use niri_config::StickyStripHeight;
use smithay::utils::{Logical, Point, Rectangle, Size};

/// Padding between the strip edges and the tiles.
const PADDING: f64 = 8.;
/// Gap between two tiles.
const GAP: f64 = 8.;
/// Distance the strip scrolls per wheel notch.
const SCROLL_STEP: f64 = 60.;

/// The laid-out strip.
#[derive(Debug, Clone, PartialEq)]
pub struct StripLayout {
    /// The strip row, spanning the whole area width.
    pub strip: Rectangle<f64, Logical>,
    /// Tile rectangles by window id, in the given order.
    ///
    /// These are the full layout rects: render them clipped to [`Self::strip`].
    pub tiles: Vec<(u64, Rectangle<f64, Logical>)>,
    /// Tile rectangles by window id, clipped to [`Self::strip`], for hit-testing.
    ///
    /// Tiles that are fully outside the strip are omitted.
    pub visible: Vec<(u64, Rectangle<f64, Logical>)>,
    /// Width taken by all the tiles, including the padding and gaps.
    pub content_width: f64,
    /// Largest useful scroll offset; scrolling past it shows nothing new.
    pub max_scroll: f64,
}

/// Resolves a configured strip height against the working-area height.
fn resolve_height(area_height: f64, height: StickyStripHeight) -> f64 {
    let height = match height {
        StickyStripHeight::Percent(percent) => area_height * percent / 100.,
        StickyStripHeight::Px(px) => px,
    };
    let height = if height.is_finite() { height } else { 0. };
    height.clamp(0., area_height.max(0.))
}

/// Replaces a non-finite value with `fallback`.
///
/// The inputs normally come from the working area and the config, but a programmatic caller
/// can pass a NaN or an infinity, and those would otherwise poison every rectangle.
fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

/// Lays out the sticky strip and its tiles.
///
/// `area` is the working area the strip sits at the top of, `sizes` is `(window id, aspect)`
/// where aspect is width / height, and `scroll` is the requested horizontal offset, saturated to
/// `0..=max_scroll`.
pub fn layout_strip(
    area: Rectangle<f64, Logical>,
    height: StickyStripHeight,
    sizes: &[(u64, f64)],
    scroll: f64,
) -> StripLayout {
    let area_width = finite_or(area.size.w, 0.).max(0.);
    let strip_height = resolve_height(finite_or(area.size.h, 0.), height);
    let strip = Rectangle::new(area.loc, Size::new(area_width, strip_height));

    // Tiles are laid out inside the horizontal padding, so an extreme aspect can never poke out
    // of the strip.
    let usable_width = (area_width - 2. * PADDING).max(0.);
    let widths: Vec<f64> = sizes
        .iter()
        .map(|&(_, aspect)| (strip_height * finite_or(aspect, 0.).max(0.)).min(usable_width))
        .collect();

    let content_width = if sizes.is_empty() {
        0.
    } else {
        let tiles_width: f64 = widths.iter().sum();
        2. * PADDING + tiles_width + GAP * (sizes.len() - 1) as f64
    };
    let max_scroll = (content_width - area_width).max(0.);
    let scroll = finite_or(scroll, 0.).clamp(0., max_scroll);

    let mut x = area.loc.x + PADDING - scroll;
    let tiles: Vec<(u64, Rectangle<f64, Logical>)> = sizes
        .iter()
        .zip(widths)
        .map(|(&(id, _), width)| {
            let tile = Rectangle::new(Point::new(x, area.loc.y), Size::new(width, strip_height));
            x += width + GAP;
            (id, tile)
        })
        .collect();

    let visible = tiles
        .iter()
        .filter_map(|(id, tile)| strip.intersection(*tile).map(|tile| (*id, tile)))
        .collect();

    StripLayout {
        strip,
        tiles,
        visible,
        content_width,
        max_scroll,
    }
}

/// Distance the strip scrolls per wheel notch.
pub fn scroll_step() -> f64 {
    SCROLL_STEP
}

#[cfg(test)]
mod tests {
    use niri_config::StickyStripHeight;
    use smithay::utils::{Point, Rectangle, Size};

    use super::*;

    #[test]
    fn tiles_share_the_row_height_and_keep_their_aspect() {
        let area = Rectangle::from_size(Size::new(1000., 600.));
        let layout = layout_strip(
            area,
            StickyStripHeight::Percent(15.),
            &[(1, 16. / 9.), (2, 1.)],
            0.,
        );
        assert_eq!(layout.strip.size.h, 90.);
        assert_eq!(layout.tiles[0].1.size.h, 90.);
        assert!((layout.tiles[0].1.size.w - 160.).abs() < 0.01);
        assert_eq!(layout.tiles[1].1.size.w, 90.);
        assert!(layout.content_width >= 160. + 90. + 8.);
    }

    #[test]
    fn height_is_clamped_to_the_area() {
        let area = Rectangle::from_size(Size::new(1000., 600.));
        let tall = layout_strip(area, StickyStripHeight::Px(5000.), &[], 0.);
        assert_eq!(tall.strip.size.h, 600.);
        let percent = layout_strip(area, StickyStripHeight::Percent(150.), &[], 0.);
        assert_eq!(percent.strip.size.h, 600.);
        let px = layout_strip(area, StickyStripHeight::Px(120.), &[], 0.);
        assert_eq!(px.strip.size.h, 120.);
    }

    #[test]
    fn extreme_aspect_stays_inside_the_strip() {
        let area = Rectangle::from_size(Size::new(100., 100.));
        let layout = layout_strip(area, StickyStripHeight::Px(100.), &[(7, 1000.)], 0.);
        let tile = layout.tiles[0].1;
        assert!(tile.size.w <= area.size.w);
        assert!(tile.loc.x >= area.loc.x);
        assert!(tile.loc.x + tile.size.w <= area.loc.x + area.size.w);
        assert!(tile.loc.y >= area.loc.y);
        assert!(tile.loc.y + tile.size.h <= area.loc.y + area.size.h);
    }

    #[test]
    fn scrolls_only_as_far_as_the_content() {
        let area = Rectangle::from_size(Size::new(100., 100.));
        let sizes = [(1, 1.), (2, 1.)];
        let layout = layout_strip(area, StickyStripHeight::Px(100.), &sizes, 0.);
        // Two 84 px tiles (clamped to the 84 px usable width), two paddings and one gap.
        assert_eq!(layout.content_width, 8. + 84. + 8. + 84. + 8.);
        assert_eq!(layout.max_scroll, layout.content_width - 100.);

        let scrolled = layout_strip(area, StickyStripHeight::Px(100.), &sizes, 1000.);
        let last = scrolled.tiles[1].1;
        assert_eq!(last.loc.x + last.size.w, 100. - 8.);

        // A negative scroll saturates to no scroll.
        assert_eq!(
            layout_strip(area, StickyStripHeight::Px(100.), &sizes, -50.),
            layout
        );
    }

    #[test]
    fn empty_strip_has_no_content() {
        let area = Rectangle::from_size(Size::new(1000., 600.));
        let layout = layout_strip(area, StickyStripHeight::Percent(15.), &[], 10.);
        assert!(layout.tiles.is_empty());
        assert!(layout.visible.is_empty());
        assert_eq!(layout.content_width, 0.);
        assert_eq!(layout.max_scroll, 0.);
        assert_eq!(layout.strip.size, Size::new(1000., 90.));
    }

    #[test]
    fn visible_tiles_are_clipped_to_the_strip() {
        let area = Rectangle::from_size(Size::new(100., 100.));
        let layout = layout_strip(area, StickyStripHeight::Px(100.), &[(1, 1.), (2, 1.)], 50.);
        // The full rects scroll out of the strip, the visible ones are cut to it.
        assert_eq!(
            layout.tiles[0].1,
            Rectangle::new(Point::new(-42., 0.), Size::new(84., 100.))
        );
        assert_eq!(
            layout.tiles[1].1,
            Rectangle::new(Point::new(50., 0.), Size::new(84., 100.))
        );
        assert_eq!(
            layout.visible[0].1,
            Rectangle::new(Point::new(0., 0.), Size::new(42., 100.))
        );
        assert_eq!(
            layout.visible[1].1,
            Rectangle::new(Point::new(50., 0.), Size::new(50., 100.))
        );
    }

    #[test]
    fn fully_offscreen_tile_has_no_visible_rect() {
        let area = Rectangle::from_size(Size::new(100., 100.));
        let layout = layout_strip(
            area,
            StickyStripHeight::Px(100.),
            &[(1, 1.), (2, 1.)],
            1000.,
        );
        // At max scroll the first tile ends exactly at the strip's left edge.
        let first = layout.tiles[0].1;
        assert!(first.loc.x + first.size.w <= layout.strip.loc.x);
        assert_eq!(layout.visible.len(), 1);
        assert_eq!(layout.visible[0].0, 2);
    }

    #[test]
    fn no_visible_rect_escapes_the_strip() {
        let area = Rectangle::from_size(Size::new(100., 100.));
        let sizes = [(1, 3.), (2, 1.), (3, 0.5)];
        for scroll in [0., 10., 50., 92., 1000.] {
            let layout = layout_strip(area, StickyStripHeight::Px(100.), &sizes, scroll);
            for (_, rect) in &layout.visible {
                assert!(rect.loc.x >= layout.strip.loc.x);
                assert!(rect.loc.y >= layout.strip.loc.y);
                assert!(rect.loc.x + rect.size.w <= layout.strip.loc.x + layout.strip.size.w);
                assert!(rect.loc.y + rect.size.h <= layout.strip.loc.y + layout.strip.size.h);
            }
        }
    }

    #[test]
    fn scroll_step_is_one_wheel_notch() {
        assert_eq!(scroll_step(), 60.);
    }

    #[test]
    fn non_finite_inputs_do_not_poison_the_layout() {
        let area = Rectangle::from_size(Size::new(100., 100.));
        let sizes = [(1, 1.)];
        let plain = layout_strip(area, StickyStripHeight::Px(100.), &sizes, 0.);
        assert_eq!(
            layout_strip(area, StickyStripHeight::Px(100.), &sizes, f64::NAN),
            plain,
            "a NaN scroll must behave like no scroll"
        );

        let nan_aspect = layout_strip(area, StickyStripHeight::Px(100.), &[(1, f64::NAN)], 0.);
        assert_eq!(
            nan_aspect.tiles[0].1,
            Rectangle::new(Point::new(8., 0.), Size::new(0., 100.)),
            "a NaN aspect must give an empty tile, not a NaN rectangle"
        );

        // `Size` constructors reject NaN, but the fields are public.
        let mut area = Rectangle::from_size(Size::new(100., 100.));
        area.size.w = f64::NAN;
        area.size.h = f64::NAN;
        let nan_area = layout_strip(area, StickyStripHeight::Px(100.), &sizes, f64::NAN);
        assert!(nan_area.strip.size.w.is_finite());
        assert!(nan_area.strip.size.h.is_finite());
        assert!(
            nan_area
                .tiles
                .iter()
                .all(|(_, tile)| tile.loc.x.is_finite() && tile.size.w.is_finite())
        );
    }
}

/// Formal verification harnesses, run with Kani (`cargo kani`), not by `cargo test`.
///
/// See `docs/TESTING.md` for how to run them.
#[cfg(kani)]
mod verification {
    use super::*;

    /// Small integer-valued inputs keep every intermediate f64 exactly representable, so the
    /// proofs are about the layout logic rather than floating-point rounding.
    fn any_area() -> Rectangle<f64, Logical> {
        let w: u8 = kani::any();
        let h: u8 = kani::any();
        let x: i8 = kani::any();
        let y: i8 = kani::any();
        kani::assume(w <= 8);
        kani::assume(h <= 8);
        kani::assume(x >= -2 && x <= 2);
        kani::assume(y >= -2 && y <= 2);
        Rectangle::new(
            Point::new(x as f64, y as f64),
            Size::new(w as f64, h as f64),
        )
    }

    /// Percent values that keep the resolved height exact in binary floating point.
    fn any_height() -> StickyStripHeight {
        let percent: u8 = kani::any();
        kani::assume(percent == 0 || percent == 25 || percent == 50 || percent == 100);
        StickyStripHeight::Percent(percent as f64)
    }

    fn any_sizes() -> Vec<(u64, f64)> {
        let a0: u8 = kani::any();
        let a1: u8 = kani::any();
        kani::assume(a0 <= 2);
        kani::assume(a1 <= 2);
        vec![(0, a0 as f64), (1, a1 as f64)]
    }

    fn any_layout() -> StripLayout {
        let area = any_area();
        let height = any_height();
        let sizes = any_sizes();
        let scroll: i8 = kani::any();
        kani::assume(scroll >= -8 && scroll <= 8);
        layout_strip(area, height, &sizes, scroll as f64)
    }

    fn assert_inside(outer: Rectangle<f64, Logical>, inner: Rectangle<f64, Logical>) {
        kani::assert(inner.loc.x >= outer.loc.x, "left edge inside");
        kani::assert(inner.loc.y >= outer.loc.y, "top edge inside");
        kani::assert(
            inner.loc.x + inner.size.w <= outer.loc.x + outer.size.w,
            "right edge inside",
        );
        kani::assert(
            inner.loc.y + inner.size.h <= outer.loc.y + outer.size.h,
            "bottom edge inside",
        );
    }

    /// The strip is the top row of the area, and the tiles stay inside it in order.
    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(5)]
    fn layout_strip_keeps_tiles_inside_and_in_order() {
        let area = any_area();
        let height = any_height();
        let sizes = any_sizes();
        let scroll: i8 = kani::any();
        kani::assume(scroll >= -8 && scroll <= 8);
        let layout = layout_strip(area, height, &sizes, scroll as f64);
        let strip = layout.strip;

        kani::assert(strip.loc == area.loc, "strip starts at the area origin");
        kani::assert(strip.size.w == area.size.w, "strip spans the area width");
        kani::assert(
            strip.size.h >= 0. && strip.size.h <= area.size.h,
            "strip height fits the area",
        );

        kani::assert(layout.tiles.len() == sizes.len(), "one tile per window");
        let usable = (area.size.w - 2. * PADDING).max(0.);
        for i in 0..layout.tiles.len() {
            let (id, tile) = layout.tiles[i];
            kani::assert(id == sizes[i].0, "tile ids keep their order");
            kani::assert(
                tile.size.h == strip.size.h,
                "tiles are as tall as the strip",
            );
            kani::assert(tile.size.w >= 0., "tile width is not negative");
            kani::assert(tile.size.w <= usable, "tile width fits the usable width");
            kani::assert(tile.loc.y == strip.loc.y, "tiles start at the strip top");
            if i + 1 < layout.tiles.len() {
                kani::assert(
                    tile.loc.x <= layout.tiles[i + 1].1.loc.x,
                    "tiles keep left-to-right order",
                );
            }
        }

        // Scroll is saturated: never negative, never past max_scroll.
        kani::assert(layout.max_scroll >= 0., "max scroll is not negative");
        if !layout.tiles.is_empty() {
            let first = layout.tiles[0].1.loc.x;
            kani::assert(first <= strip.loc.x + PADDING, "no negative scroll");
            kani::assert(
                first >= strip.loc.x + PADDING - layout.max_scroll,
                "no scroll past max",
            );
        }
    }

    /// Visible rects are exactly the tiles clipped to the strip.
    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(5)]
    fn layout_strip_visible_is_the_clipped_tiles() {
        let layout = any_layout();
        let strip = layout.strip;

        for (id, tile) in &layout.tiles {
            match strip.intersection(*tile) {
                Some(clipped) => {
                    let visible = layout.visible.iter().find(|(vid, _)| vid == id);
                    kani::assert(visible.is_some(), "every overlapping tile is visible");
                    if let Some((_, rect)) = visible {
                        kani::assert(*rect == clipped, "visible rect is the clipped tile");
                    }
                }
                None => {
                    kani::assert(
                        layout.visible.iter().all(|(vid, _)| vid != id),
                        "no visible rect for an offscreen tile",
                    );
                }
            }
        }
        for (_, rect) in &layout.visible {
            assert_inside(strip, *rect);
        }
    }
}
