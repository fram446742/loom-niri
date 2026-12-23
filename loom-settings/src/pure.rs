//! Pure predicates shared by the settings frontends and the CLI.
//!
//! This module has no dependencies on the rest of the crate, so the Kani member can
//! include it on its own and verify the harnesses below against the shipped code.
// `kani` is injected by the Kani toolchain and unknown to a plain rustc build.
#![allow(unexpected_cfgs)]

/// The state of a paired on/off switch: `on` and `off` are the raw values of the
/// enabled and disabled keys, `default` is niri's default and `off_wins` says whether
/// the disabled key wins when both are present.
pub fn enabled_state(default: bool, on: Option<&str>, off: Option<&str>, off_wins: bool) -> bool {
    let on = on.is_some_and(|value| value != "false");
    let off = off.is_some_and(|value| value != "false");
    let mut state = default;
    if off_wins {
        if on {
            state = true;
        }
        if off {
            state = false;
        }
    } else {
        if off {
            state = false;
        }
        if on {
            state = true;
        }
    }
    state
}

/// The boolean spellings accepted in the config, canonicalized.
pub fn bool_from_raw(raw: &str) -> Option<bool> {
    match raw {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// Formal verification harnesses, run with Kani (`cargo kani`), not by `cargo test`.
/// See `docs/TESTING.md` for how to run them.
#[cfg(kani)]
mod verification {
    use super::*;

    /// Absent, the literal `"false"`, or anything else: the predicates only tell these apart.
    fn any_value() -> Option<&'static str> {
        if !kani::any::<bool>() {
            None
        } else if kani::any::<bool>() {
            Some("false")
        } else {
            Some("x")
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn enabled_state_prefers_the_configured_side() {
        let default: bool = kani::any();
        let on = any_value();
        let off = any_value();
        let off_wins: bool = kani::any();

        let on_enabled = on.is_some_and(|value| value != "false");
        let off_enabled = off.is_some_and(|value| value != "false");
        let expected = if off_wins {
            if off_enabled {
                false
            } else if on_enabled {
                true
            } else {
                default
            }
        } else if on_enabled {
            true
        } else if off_enabled {
            false
        } else {
            default
        };

        let state = enabled_state(default, on, off, off_wins);
        assert!(state == expected);
        // "false" is the same as absent, and both keys present is a tie the switch breaks.
        if !on_enabled && !off_enabled {
            assert!(state == default);
        }
        if on_enabled && off_enabled {
            assert!(state == !off_wins);
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn bool_from_raw_accepts_exactly_the_documented_words() {
        let bytes: [u8; 4] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        kani::assume(core::str::from_utf8(&bytes[..len]).is_ok());
        let raw = core::str::from_utf8(&bytes[..len]).unwrap();

        let is_true = raw == "true" || raw == "yes" || raw == "on" || raw == "1";
        let is_false = raw == "false" || raw == "no" || raw == "off" || raw == "0";
        match bool_from_raw(raw) {
            Some(value) => assert!(value == is_true),
            None => assert!(!is_true && !is_false),
        }
    }
}
