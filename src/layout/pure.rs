//! Pure layout helpers split out of [`super`] so formal verification can reach them without
//! the compositor dependency graph.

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
}
