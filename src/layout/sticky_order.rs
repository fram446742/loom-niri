//! Ordering of sticky windows in the overview strip.

use std::cell::RefCell;
use std::str::FromStr;

use niri_config::utils::RegexEq;
use niri_config::{StickyOrderMatch, StickyStripOrder};

/// Everything the ordering needs to know about one sticky window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickyFacts {
    pub app_id: String,
    pub title: String,
    pub floating: bool,
    pub output: String,
}

/// Compiled regexes for a strip's custom order, cached across frames.
///
/// The matches are compared by value: a config reload that changes them recompiles once, and
/// every frame in between reuses the compiled regexes. Each strip owns its own cache, so
/// switching between the overview and the grid does not thrash it.
#[derive(Debug, Default)]
pub struct CompiledOrder {
    cache: RefCell<CompiledOrderCache>,
}

#[derive(Debug, Default)]
struct CompiledOrderCache {
    /// The matches the groups were compiled from.
    source: Vec<StickyOrderMatch>,
    /// One entry per match group: `None` when one of its regexes is invalid.
    groups: Vec<Option<CompiledRegex>>,
}

impl CompiledOrder {
    /// Orders sticky windows for the strip.
    ///
    /// `entries` is `(key, facts, sticky_since, last_focused)` in the default workspace order.
    ///
    /// Every mode is a stable sort over that default order, so windows with equal keys keep their
    /// workspace order. `custom` first groups windows by the configured matches (earlier groups
    /// win), then lets the runtime order reorder the windows it names.
    pub fn order_sticky<K: Copy + Eq + Ord>(
        &self,
        entries: &[(K, StickyFacts, u64, u64)],
        order: StickyStripOrder,
        custom: &[K],
        matches: &[StickyOrderMatch],
    ) -> Vec<K> {
        let mut keys: Vec<K> = entries.iter().map(|entry| entry.0).collect();

        match order {
            StickyStripOrder::Recent => {
                // Last focused first. A never-focused window has last_focused 0, so it sorts
                // after focused ones and is then ordered by how recently it became sticky.
                keys.sort_by(|a, b| {
                    let (_, _, since_a, focused_a) = entry(entries, a);
                    let (_, _, since_b, focused_b) = entry(entries, b);
                    focused_b.cmp(focused_a).then_with(|| since_b.cmp(since_a))
                });
            }
            StickyStripOrder::NewestFirst => {
                keys.sort_by_key(|a| std::cmp::Reverse(entry(entries, a).2));
            }
            StickyStripOrder::OldestFirst => {
                keys.sort_by_key(|a| entry(entries, a).2);
            }
            StickyStripOrder::Custom => {
                keys = self.custom_order(entries, custom, matches);
            }
        }

        keys
    }

    /// Compiles the regexes of `matches` unless they are already cached.
    ///
    /// Returns whether it compiled: `false` is a cache hit.
    fn prepare(&self, matches: &[StickyOrderMatch]) -> bool {
        let mut cache = self.cache.borrow_mut();
        if cache.source == matches {
            return false;
        }
        cache.source = matches.to_vec();
        cache.groups = matches.iter().map(CompiledRegex::new).collect();
        true
    }

    /// Config order first, then the runtime order among the windows it names.
    fn custom_order<K: Copy + Eq + Ord>(
        &self,
        entries: &[(K, StickyFacts, u64, u64)],
        custom: &[K],
        matches: &[StickyOrderMatch],
    ) -> Vec<K> {
        self.prepare(matches);
        let cache = self.cache.borrow();

        // Group order: each match group in config order, then the unmatched windows in default
        // order. A window placed by an earlier group is consumed, so it can never move to a
        // later one.
        let mut placed = vec![false; entries.len()];
        let mut result = Vec::with_capacity(entries.len());
        for (m, regex) in cache.source.iter().zip(&cache.groups) {
            // An invalid regex makes its group never match.
            let Some(regex) = regex else { continue };
            let compiled = CompiledMatch::new(m, regex);
            for (idx, entry) in entries.iter().enumerate() {
                if !placed[idx] && compiled.matches(&entry.1) {
                    placed[idx] = true;
                    result.push(entry.0);
                }
            }
        }
        for (idx, entry) in entries.iter().enumerate() {
            if !placed[idx] {
                result.push(entry.0);
            }
        }

        // The runtime order is a snapshot of the displayed order. Enforce it only among the
        // windows it names: they keep the slots they occupy, so a partial list can't move a
        // window past a window it doesn't name, and a full snapshot reproduces the runtime order
        // exactly.
        let mut runtime: Vec<K> = Vec::new();
        for &key in custom {
            if !runtime.contains(&key) && result.contains(&key) {
                runtime.push(key);
            }
        }
        if !runtime.is_empty() {
            let slots: Vec<usize> = result
                .iter()
                .enumerate()
                .filter(|(_, key)| runtime.contains(key))
                .map(|(idx, _)| idx)
                .collect();
            for (slot, key) in slots.into_iter().zip(runtime) {
                result[slot] = key;
            }
        }

        result
    }
}

fn entry<'a, K: Copy + Eq>(
    entries: &'a [(K, StickyFacts, u64, u64)],
    key: &K,
) -> &'a (K, StickyFacts, u64, u64) {
    entries
        .iter()
        .find(|entry| entry.0 == *key)
        .expect("order key comes from the entries")
}

/// A `StickyOrderMatch` with its regexes compiled.
struct CompiledMatch<'a> {
    app_id: &'a [String],
    title: Option<&'a RegexEq>,
    exclude_title: Option<&'a RegexEq>,
    floating: Option<bool>,
    output: Option<&'a str>,
}

impl<'a> CompiledMatch<'a> {
    fn new(m: &'a StickyOrderMatch, regex: &'a CompiledRegex) -> Self {
        Self {
            app_id: &m.app_id,
            title: regex.title.as_ref(),
            exclude_title: regex.exclude_title.as_ref(),
            floating: m.floating,
            output: m.output.as_deref(),
        }
    }

    fn matches(&self, facts: &StickyFacts) -> bool {
        if !self.app_id.is_empty() && !self.app_id.contains(&facts.app_id) {
            return false;
        }
        if let Some(title) = self.title
            && !title.0.is_match(&facts.title)
        {
            return false;
        }
        if let Some(exclude_title) = self.exclude_title
            && exclude_title.0.is_match(&facts.title)
        {
            return false;
        }
        if let Some(floating) = self.floating
            && floating != facts.floating
        {
            return false;
        }
        if let Some(output) = self.output
            && output != facts.output
        {
            return false;
        }
        true
    }
}

/// One match group's regexes, compiled once and reused.
#[derive(Debug)]
struct CompiledRegex {
    title: Option<RegexEq>,
    exclude_title: Option<RegexEq>,
}

impl CompiledRegex {
    /// Returns `None` when a regex fails to compile, so the group never matches.
    ///
    /// The config parser rejects invalid patterns, so this only guards programmatic callers.
    fn new(m: &StickyOrderMatch) -> Option<Self> {
        let title = match &m.title {
            Some(pattern) => Some(compile_regex(pattern)?),
            None => None,
        };
        let exclude_title = match &m.exclude_title {
            Some(pattern) => Some(compile_regex(pattern)?),
            None => None,
        };
        Some(Self {
            title,
            exclude_title,
        })
    }
}

fn compile_regex(pattern: &str) -> Option<RegexEq> {
    match RegexEq::from_str(pattern) {
        Ok(regex) => Some(regex),
        Err(err) => {
            tracing::error!(pattern, %err, "invalid regex in the sticky strip order");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use niri_config::StickyOrderMatch;

    use super::*;

    fn facts(app_id: &str, title: &str) -> StickyFacts {
        StickyFacts {
            app_id: app_id.to_owned(),
            title: title.to_owned(),
            floating: true,
            output: "DP-1".to_owned(),
        }
    }

    /// Orders through a fresh cache, like a caller that doesn't keep one around.
    fn order_sticky<K: Copy + Eq + Ord>(
        entries: &[(K, StickyFacts, u64, u64)],
        order: StickyStripOrder,
        custom: &[K],
        matches: &[StickyOrderMatch],
    ) -> Vec<K> {
        CompiledOrder::default().order_sticky(entries, order, custom, matches)
    }

    #[test]
    fn custom_order_regexes_are_compiled_once_per_config() {
        let matches = vec![StickyOrderMatch {
            title: Some("(?i)picture".into()),
            ..Default::default()
        }];
        let compiled = CompiledOrder::default();
        assert!(
            compiled.prepare(&matches),
            "the first use compiles the regexes"
        );
        assert!(
            !compiled.prepare(&matches),
            "the same config is a cache hit"
        );
        assert!(
            !compiled.prepare(&matches.clone()),
            "an equal config is still a cache hit"
        );

        let changed = vec![StickyOrderMatch {
            title: Some("video".into()),
            ..Default::default()
        }];
        assert!(
            compiled.prepare(&changed),
            "a changed config recompiles once"
        );
        assert!(!compiled.prepare(&changed));
    }

    #[test]
    fn cached_regexes_follow_a_config_change() {
        let entries = vec![
            (1, facts("zen", "Picture"), 10, 0),
            (2, facts("mpv", "video"), 20, 0),
        ];
        let compiled = CompiledOrder::default();
        let picture = vec![StickyOrderMatch {
            title: Some("Picture".into()),
            ..Default::default()
        }];
        assert_eq!(
            compiled.order_sticky(&entries, StickyStripOrder::Custom, &[], &picture),
            vec![1, 2]
        );

        let video = vec![StickyOrderMatch {
            title: Some("video".into()),
            ..Default::default()
        }];
        assert_eq!(
            compiled.order_sticky(&entries, StickyStripOrder::Custom, &[], &video),
            vec![2, 1],
            "the cache must not keep matching with a stale regex"
        );
    }

    #[test]
    fn order_modes_sort_by_the_right_key() {
        let entries = vec![
            (1, facts("zen", "Picture-in-Picture"), 10, 30),
            (2, facts("mpv", "video"), 20, 10),
            (3, facts("foot", "term"), 30, 20),
        ];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Recent, &[], &[]),
            vec![1, 3, 2]
        );
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::NewestFirst, &[], &[]),
            vec![3, 2, 1]
        );
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::OldestFirst, &[], &[]),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn custom_order_uses_match_entries_then_runtime_order() {
        let entries = vec![
            (1, facts("zen", "Picture-in-Picture"), 10, 30),
            (2, facts("mpv", "video"), 20, 10),
        ];
        let matches = vec![StickyOrderMatch {
            title: Some("(?i)picture".into()),
            ..Default::default()
        }];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[2], &matches),
            vec![1, 2]
        );
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[2, 1], &matches),
            vec![2, 1]
        );
    }

    #[test]
    fn a_window_created_after_the_runtime_order_was_seeded_is_not_dropped() {
        let mut entries = vec![(1, facts("a", "A"), 10, 0), (2, facts("b", "B"), 20, 0)];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[2, 1], &[]),
            vec![2, 1],
            "a full snapshot reproduces the runtime order"
        );

        // A window that appears after the snapshot keeps its default place
        // instead of being lost or jumping past the named windows.
        entries.push((3, facts("c", "C"), 30, 0));
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[2, 1], &[]),
            vec![2, 1, 3]
        );
    }

    #[test]
    fn match_fields_are_all_constraints() {
        let entries = vec![
            (
                1,
                StickyFacts {
                    app_id: "zen".into(),
                    title: "Picture".into(),
                    floating: false,
                    output: "eDP-1".into(),
                },
                10,
                0,
            ),
            (
                2,
                StickyFacts {
                    app_id: "mpv".into(),
                    title: "video".into(),
                    floating: true,
                    output: "DP-1".into(),
                },
                20,
                0,
            ),
            (
                3,
                StickyFacts {
                    app_id: "foot".into(),
                    title: "term".into(),
                    floating: true,
                    output: "DP-1".into(),
                },
                30,
                0,
            ),
        ];
        let matches = vec![StickyOrderMatch {
            app_id: vec!["mpv".into(), "foot".into()],
            title: Some(".*".into()),
            exclude_title: Some("term".into()),
            floating: Some(true),
            output: Some("DP-1".into()),
        }];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[], &matches),
            vec![2, 1, 3]
        );
    }

    #[test]
    fn recent_puts_never_focused_windows_after_focused_ones() {
        let entries = vec![
            // Never focused, but the most recently made sticky.
            (1, facts("a", "a"), 30, 0),
            // Focused long ago.
            (2, facts("b", "b"), 10, 5),
            // Focused most recently.
            (3, facts("c", "c"), 20, 9),
            // Never focused.
            (4, facts("d", "d"), 40, 0),
        ];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Recent, &[], &[]),
            vec![3, 2, 4, 1],
            "focused windows first by focus, then never-focused ones by when they became sticky"
        );
    }

    #[test]
    fn recent_ties_keep_the_default_order() {
        let entries = vec![(1, facts("a", "a"), 10, 7), (2, facts("b", "b"), 10, 7)];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Recent, &[], &[]),
            vec![1, 2]
        );
    }

    #[test]
    fn invalid_regex_group_never_matches() {
        let entries = vec![(1, facts("zen", "Picture"), 10, 0)];
        let matches = vec![
            StickyOrderMatch {
                title: Some("(".into()),
                ..Default::default()
            },
            StickyOrderMatch {
                app_id: vec!["zen".into()],
                ..Default::default()
            },
        ];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[], &matches),
            vec![1],
            "the broken group is skipped and the next one still applies"
        );
    }

    #[test]
    fn a_group_keeps_the_default_order_of_its_windows() {
        let entries = vec![
            (1, facts("zen", "one"), 10, 0),
            (2, facts("mpv", "two"), 20, 0),
            (3, facts("zen", "three"), 30, 0),
        ];
        let matches = vec![StickyOrderMatch {
            app_id: vec!["zen".into()],
            ..Default::default()
        }];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[], &matches),
            vec![1, 3, 2],
            "matched windows come first in their default order, unmatched ones after"
        );
    }

    #[test]
    fn an_empty_match_matches_every_window() {
        let entries = vec![(1, facts("zen", "a"), 10, 0), (2, facts("mpv", "b"), 20, 0)];
        let matches = vec![
            StickyOrderMatch::default(),
            StickyOrderMatch {
                app_id: vec!["mpv".into()],
                ..Default::default()
            },
        ];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[], &matches),
            vec![1, 2],
            "an unconstrained match takes every window, so later groups get nothing"
        );
    }

    #[test]
    fn earlier_match_group_wins() {
        let entries = vec![
            (1, facts("zen", "shared"), 10, 0),
            (2, facts("mpv", "shared"), 20, 0),
        ];
        let matches = vec![
            StickyOrderMatch {
                app_id: vec!["mpv".into()],
                ..Default::default()
            },
            StickyOrderMatch {
                app_id: vec!["zen".into()],
                ..Default::default()
            },
        ];
        assert_eq!(
            order_sticky(&entries, StickyStripOrder::Custom, &[], &matches),
            vec![2, 1]
        );
    }
}

/// Formal verification harnesses, run with Kani (`cargo kani -Z stubbing`), not by `cargo
/// test`. See `docs/TESTING.md` for how to run them.
#[cfg(kani)]
mod verification {
    use super::*;

    /// Three windows exercise every branch of the small-input sort paths and keep the proof
    /// bounded.
    const ENTRIES: usize = 3;

    fn any_facts() -> StickyFacts {
        StickyFacts {
            app_id: String::new(),
            title: String::new(),
            floating: false,
            output: String::new(),
        }
    }

    /// Entries with distinct concrete keys and symbolic timestamps.
    ///
    /// The order modes treat the key as an opaque identity: it is only compared for equality
    /// when looking an entry up. Fixing the keys to distinct values therefore loses no
    /// generality and keeps the symbolic search tractable.
    fn any_entries() -> Vec<(u8, StickyFacts, u64, u64)> {
        (0..ENTRIES)
            .map(|i| (i as u8, any_facts(), kani::any(), kani::any()))
            .collect()
    }

    fn assert_permutation(entries: &[(u8, StickyFacts, u64, u64)], ordered: &[u8]) {
        kani::assert(ordered.len() == entries.len(), "length is preserved");
        for entry in entries {
            let mut occurrences = 0;
            for key in ordered {
                if *key == entry.0 {
                    occurrences += 1;
                }
            }
            kani::assert(occurrences == 1, "every key appears exactly once");
        }
    }

    impl CompiledOrder {
        /// Stand-in for the regex-driven custom order.
        ///
        /// The harness below only uses the three non-custom modes, so the custom arm is dead
        /// code and this stub is never executed. It exists only because Kani cannot compile the
        /// `regex` crate. For an empty runtime order and no matches, the real `custom_order`
        /// also returns the entries in their default order.
        fn stub_custom_order<K: Copy + Eq + Ord>(
            &self,
            entries: &[(K, StickyFacts, u64, u64)],
            _custom: &[K],
            _matches: &[StickyOrderMatch],
        ) -> Vec<K> {
            entries.iter().map(|entry| entry.0).collect()
        }
    }

    /// The non-custom order modes only reorder: the output is a permutation of the input.
    #[kani::proof]
    #[kani::stub(CompiledOrder::custom_order, CompiledOrder::stub_custom_order)]
    #[kani::unwind(5)]
    fn order_modes_permute_the_input() {
        let entries = any_entries();
        let mode: u8 = kani::any();
        kani::assume(mode <= 2);
        let order = match mode {
            0 => StickyStripOrder::Recent,
            1 => StickyStripOrder::NewestFirst,
            _ => StickyStripOrder::OldestFirst,
        };

        let ordered = CompiledOrder::default().order_sticky(&entries, order, &[], &[]);

        assert_permutation(&entries, &ordered);
    }
}
