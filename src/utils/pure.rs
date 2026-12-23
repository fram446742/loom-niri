//! Pure geometry helpers split out of [`super`] so formal verification can reach them
//! without the compositor dependency graph.

use smithay::utils::{Logical, Point, Rectangle, Size};

pub fn ensure_min_max_size(mut x: i32, min_size: i32, max_size: i32) -> i32 {
    if max_size > 0 {
        x = x.min(max_size);
    }
    if min_size > 0 {
        x = x.max(min_size);
    }
    x
}

pub fn ensure_min_max_size_maybe_zero(x: i32, min_size: i32, max_size: i32) -> i32 {
    if x != 0 {
        ensure_min_max_size(x, min_size, max_size)
    } else if min_size > 0 && min_size == max_size {
        min_size
    } else {
        0
    }
}

pub fn clamp_preferring_top_left_in_area(
    area: Rectangle<f64, Logical>,
    rect: &mut Rectangle<f64, Logical>,
) {
    rect.loc.x = f64::min(rect.loc.x, area.loc.x + area.size.w - rect.size.w);
    rect.loc.y = f64::min(rect.loc.y, area.loc.y + area.size.h - rect.size.h);

    // Clamp by top and left last so it takes precedence.
    rect.loc.x = f64::max(rect.loc.x, area.loc.x);
    rect.loc.y = f64::max(rect.loc.y, area.loc.y);
}

pub fn center_preferring_top_left_in_area(
    area: Rectangle<f64, Logical>,
    size: Size<f64, Logical>,
) -> Point<f64, Logical> {
    let area_size = area.size.to_point();
    let size = size.to_point();
    let mut offset = (area_size - size).downscale(2.);
    offset.x = f64::max(offset.x, 0.);
    offset.y = f64::max(offset.y, 0.);
    area.loc + offset
}

/// Formal verification harnesses, run with Kani (`cargo kani`), not by `cargo test`.
/// See `docs/TESTING.md` for how to run them.
#[cfg(kani)]
mod verification {
    use super::*;

    fn any_coord() -> f64 {
        let v: i8 = kani::any();
        kani::assume((-4..=4).contains(&v));
        v as f64
    }

    fn any_extent() -> f64 {
        let v: i8 = kani::any();
        kani::assume((0..=8).contains(&v));
        v as f64
    }

    fn any_area() -> Rectangle<f64, Logical> {
        Rectangle::new(
            (any_coord(), any_coord()).into(),
            (any_extent(), any_extent()).into(),
        )
    }

    #[kani::proof]
    fn clamp_preferring_top_left_keeps_the_rect_inside_and_is_idempotent() {
        let area = any_area();
        let mut rect = any_area();

        clamp_preferring_top_left_in_area(area, &mut rect);

        // A rect that fits is pulled inside; a larger one keeps its top-left corner.
        if rect.size.w <= area.size.w {
            assert!(rect.loc.x >= area.loc.x);
            assert!(rect.loc.x + rect.size.w <= area.loc.x + area.size.w);
        } else {
            assert_eq!(rect.loc.x, area.loc.x);
        }
        if rect.size.h <= area.size.h {
            assert!(rect.loc.y >= area.loc.y);
            assert!(rect.loc.y + rect.size.h <= area.loc.y + area.size.h);
        } else {
            assert_eq!(rect.loc.y, area.loc.y);
        }

        let once = rect;
        clamp_preferring_top_left_in_area(area, &mut rect);
        assert_eq!(rect, once);
    }

    #[kani::proof]
    fn center_preferring_top_left_is_centered_or_top_left() {
        let area = any_area();
        let size = Size::<f64, Logical>::from((any_extent(), any_extent()));

        let loc = center_preferring_top_left_in_area(area, size);

        assert!(loc.x >= area.loc.x && loc.y >= area.loc.y);
        if size.w <= area.size.w {
            assert_eq!(loc.x, area.loc.x + (area.size.w - size.w) / 2.);
        } else {
            assert_eq!(loc.x, area.loc.x);
        }
        if size.h <= area.size.h {
            assert_eq!(loc.y, area.loc.y + (area.size.h - size.h) / 2.);
        } else {
            assert_eq!(loc.y, area.loc.y);
        }
    }

    #[kani::proof]
    fn ensure_min_max_size_clamps_and_is_idempotent() {
        let x: i32 = kani::any();
        let min_size: i32 = kani::any();
        let max_size: i32 = kani::any();

        let y = ensure_min_max_size(x, min_size, max_size);

        assert_eq!(ensure_min_max_size(y, min_size, max_size), y);

        if max_size > 0 && min_size <= max_size {
            assert!(y <= max_size);
            if min_size > 0 {
                assert!(y >= min_size);
            }
        }
        if max_size <= 0 && min_size <= 0 {
            assert_eq!(y, x);
        }

        // Zero is special-cased only by the maybe-zero variant.
        assert_eq!(ensure_min_max_size_maybe_zero(0, min_size, max_size), {
            if min_size > 0 && min_size == max_size {
                min_size
            } else {
                0
            }
        });
        if x != 0 {
            assert_eq!(
                ensure_min_max_size_maybe_zero(x, min_size, max_size),
                ensure_min_max_size(x, min_size, max_size)
            );
        }
    }
}
