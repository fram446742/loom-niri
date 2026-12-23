//! Kani harnesses for loom-settings' pure helpers.
//!
//! The crate includes the real source files so the `#[cfg(kani)]` harnesses next to the
//! shipped code are verified rather than a copy. Only the modules without GTK dependencies
//! can be included; run from this directory:
//!
//! ```sh
//! cargo kani --harness best_candidate_is_the_nearest_within_the_threshold
//! cargo kani --harness intersects_is_symmetric_and_means_positive_overlap
//! cargo kani --harness lcs_ops_covers_both_sides_in_order
//! cargo kani --harness coarse_ops_covers_both_sides_in_order
//! ```

#![allow(dead_code)]
// `kani` is injected by the Kani toolchain and is unknown to a plain rustc build.
#![allow(unexpected_cfgs)]

#[path = "../../../src/arrange.rs"]
mod arrange;

#[path = "../../../src/diff.rs"]
mod diff;

#[path = "../../../src/pure.rs"]
mod pure;
