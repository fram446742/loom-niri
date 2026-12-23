//! Kani harnesses for Loom's pure layout helpers.
//!
//! `cargo kani` cannot compile the whole `niri` crate: Kani's bundled toolchain hits an internal
//! compiler error on an intrinsic somewhere in the dependency graph. This crate instead includes
//! the real source files and verifies the `#[cfg(kani)]` harnesses they contain, so the proofs
//! still run against the shipped code rather than a copy.
//!
//! Run from this directory (see `docs/TESTING.md` for the full invocation):
//!
//! ```sh
//! cargo kani -Z stubbing --no-assertion-reach-checks \
//!     --harness order_modes_permute_the_input
//! cargo kani --no-assertion-reach-checks \
//!     --harness layout_strip_keeps_tiles_inside_and_in_order
//! cargo kani --no-assertion-reach-checks \
//!     --harness layout_strip_visible_is_the_clipped_tiles
//! ```

#![allow(dead_code)]
// `kani` is injected by the Kani toolchain and is unknown to a plain rustc build.
#![allow(unexpected_cfgs)]

/// Minimal stand-in for the parts of `crate::utils` that the included sources use.
mod utils {
    bitflags::bitflags! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct ResizeEdge: u32 {
            const TOP    = 0b0001;
            const BOTTOM = 0b0010;
            const LEFT   = 0b0100;
            const RIGHT  = 0b1000;
        }
    }
}

#[path = "../../../src/layout/axis.rs"]
mod axis;

#[path = "../../../src/layout/carousel.rs"]
mod carousel;

#[path = "../../../src/layout/sticky_order.rs"]
mod sticky_order;

#[path = "../../../src/layout/sticky_strip.rs"]
mod sticky_strip;

#[path = "../../../src/utils/commit_timing.rs"]
mod commit_timing;

#[path = "../../../src/layout/pure.rs"]
mod layout_pure;

#[path = "../../../src/utils/pure.rs"]
mod pure;

#[path = "../../../src/utils/region.rs"]
mod region;
