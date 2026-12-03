//! Persisted runtime panel state ("session integration").
//!
//! The config file describes what the panels *can* show; this state records
//! which named layout/profile was active and which auto-hidden panels were
//! revealed. It lives under `$XDG_STATE_HOME/loom-sidepanels/state.json` so
//! a session restart (or a `spawn-at-startup` run after a logout) restores the
//! same layout instead of resetting to the config default.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Side;

/// Mutable state saved across daemon runs.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionState {
    /// Named panel layout/profile selected at runtime.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Auto-hide state keyed by `"<output>:<side>"`: `true` means that panel
    /// was left visible. A legacy `"<output>"` key is still read as a fallback
    /// and is dropped on the next write.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub visible: BTreeMap<String, bool>,
}

impl SessionState {
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|err| format!("cannot parse {}: {err}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(format!("cannot read {}: {err}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|err| format!("cannot serialize state: {err}"))?;
        std::fs::write(path, bytes).map_err(|err| format!("cannot write {}: {err}", path.display()))
    }

    fn visibility_key(output: &str, side: Side) -> String {
        format!("{output}:{}", side.as_str())
    }

    /// Whether the auto-hide panel on `side`/`output` should start visible.
    pub fn is_visible(&self, output: &str, side: Side) -> bool {
        self.visible
            .get(&Self::visibility_key(output, side))
            .or_else(|| self.visible.get(output))
            .copied()
            .unwrap_or(false)
    }

    pub fn set_visible(&mut self, output: impl Into<String>, side: Side, visible: bool) -> bool {
        let output = output.into();
        let previous = self.is_visible(&output, side);
        // Migrate away from the old per-output key, which cannot distinguish
        // two auto-hide panels on the same output.
        self.visible.remove(&output);
        let key = Self::visibility_key(&output, side);
        if visible {
            self.visible.insert(key, true);
        } else {
            self.visible.remove(&key);
        }
        previous != visible
    }
}

pub fn state_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .unwrap_or_default();
    base.join("loom-sidepanels/state.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-sidepanels-session-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn session_state_round_trips_and_tracks_visibility() {
        let dir = temp_dir("round-trip");
        let path = dir.join("nested/state.json");
        let mut state = SessionState {
            profile: Some("work".to_owned()),
            ..SessionState::default()
        };
        assert!(!state.is_visible("DP-1", Side::Left));
        assert!(state.set_visible("DP-1", Side::Left, true));
        assert!(state.is_visible("DP-1", Side::Left));
        assert!(!state.is_visible("DP-1", Side::Right));
        assert!(!state.set_visible("DP-1", Side::Left, true));
        assert!(state.set_visible("DP-1", Side::Left, false));
        assert!(!state.is_visible("DP-1", Side::Left));

        state.set_visible("HDMI-A-1", Side::Right, true);
        state.save(&path).unwrap();
        let loaded = SessionState::load(&path).unwrap();
        assert_eq!(loaded, state);
        assert_eq!(loaded.profile.as_deref(), Some("work"));
        assert!(loaded.is_visible("HDMI-A-1", Side::Right));
        assert!(!loaded.is_visible("HDMI-A-1", Side::Left));
    }

    #[test]
    fn missing_state_is_empty_and_malformed_state_is_reported() {
        let dir = temp_dir("errors");
        let missing = SessionState::load(&dir.join("missing.json")).unwrap();
        assert_eq!(missing, SessionState::default());

        let path = dir.join("bad.json");
        std::fs::write(&path, b"{not json").unwrap();
        assert!(
            SessionState::load(&path)
                .unwrap_err()
                .contains("cannot parse")
        );
        std::fs::write(&path, br#"{"profile": 7}"#).unwrap();
        assert!(SessionState::load(&path).is_err());
    }

    #[test]
    fn legacy_output_visibility_is_read_then_migrated() {
        let mut state: SessionState = serde_json::from_str(r#"{"visible":{"DP-1":true}}"#).unwrap();
        assert!(state.is_visible("DP-1", Side::Left));
        assert!(state.is_visible("DP-1", Side::Right));

        // The first write drops the ambiguous per-output key.
        assert!(!state.set_visible("DP-1", Side::Right, true));
        assert!(state.is_visible("DP-1", Side::Right));
        assert!(!state.is_visible("DP-1", Side::Left));
    }

    #[test]
    fn unknown_fields_are_ignored_and_defaults_applied() {
        let state: SessionState = serde_json::from_str(r#"{"profile":"media"}"#).unwrap();
        assert_eq!(state.profile.as_deref(), Some("media"));
        assert!(state.visible.is_empty());
        assert!(serde_json::from_str::<SessionState>(r#"{"other":1}"#).is_err());
    }
}
