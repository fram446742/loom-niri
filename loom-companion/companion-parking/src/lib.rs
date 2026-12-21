//! Parking lots: named buckets of parked items with a JSON value each.
//!
//! This is the bounded context shared by the window workflows: `parker.*` parks
//! a window or workspace, `stage.*` records staged windows, `scratchpad.*`
//! records named slots and `swallow.*` records terminal/child pairs. The daemon
//! only stores the state; the compositor-side contexts decide what parking means
//! for a window (minimizing it today) and perform the niri actions.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use companion_core::{ActionInfo, Context, ParamInfo, load_json, save_json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

type Lot = BTreeMap<String, Value>;
type Lots = BTreeMap<String, Lot>;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    lots: Lots,
}

#[derive(Clone)]
pub struct Parking {
    path: Arc<PathBuf>,
    state: Arc<Mutex<State>>,
    /// Serialises writers so an older snapshot cannot overwrite a newer one.
    ///
    /// Held across the disk write, but never while `state` is held: readers
    /// (`lot`) keep working while a slow filesystem is saving.
    write: Arc<Mutex<()>>,
}

impl Parking {
    /// Loads (or starts) the parking store at `path`.
    pub fn load(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let path = path.into();
        let state: State = load_json(&path)?;
        Ok(Self {
            path: Arc::new(path),
            state: Arc::new(Mutex::new(state)),
            write: Arc::new(Mutex::new(())),
        })
    }

    /// Convenience constructor using `$XDG_STATE_HOME/loom-companion/parking.json`.
    pub fn from_state_dir() -> std::io::Result<Self> {
        Self::load(companion_core::state_dir().join("parking.json"))
    }

    fn save(&self, state: &State) -> Result<(), String> {
        save_json(self.path.as_path(), state)
            .map_err(|err| format!("cannot save parking state: {err}"))
    }

    /// Applies a mutation under the state lock, then saves a snapshot after
    /// releasing it.
    ///
    /// Writers are serialised by the separate `write` lock so the disk still
    /// sees mutations in order; readers only ever wait for the short
    /// in-memory mutation, never for the filesystem.
    fn update<R>(&self, mutate: impl FnOnce(&mut State) -> Result<R, String>) -> Result<R, String> {
        let _write = self
            .write
            .lock()
            .map_err(|_| "parking write lock poisoned".to_owned())?;
        let (result, snapshot) = {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "parking state lock poisoned".to_owned())?;
            let result = mutate(&mut state)?;
            (result, state.clone())
        };
        self.save(&snapshot)?;
        Ok(result)
    }

    /// Replaces one lot with `entries`, removing the lot when empty.
    pub fn replace_lot(&self, lot: &str, entries: Lot) -> Result<(), String> {
        self.update(|state| {
            if entries.is_empty() {
                state.lots.remove(lot);
            } else {
                state.lots.insert(lot.to_owned(), entries);
            }
            Ok(())
        })
    }

    /// Returns a copy of one lot.
    pub fn lot(&self, lot: &str) -> Lot {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.lots.get(lot).cloned())
            .unwrap_or_default()
    }

    /// Atomically removes and returns `id` from `lot`.
    ///
    /// Unlike `unpark`, a missing entry is `Ok(None)`, which lets callers make
    /// restore operations idempotent under concurrent requests.
    pub fn take(&self, lot: &str, id: &str) -> Result<Option<Value>, String> {
        self.update(|state| {
            let Some(value) = state
                .lots
                .get_mut(lot)
                .and_then(|entries| entries.remove(id))
            else {
                return Ok(None);
            };
            if state.lots.get(lot).is_some_and(Lot::is_empty) {
                state.lots.remove(lot);
            }
            Ok(Some(value))
        })
    }

    /// Removes `key` from every lot, returning the lots that held it.
    ///
    /// Workflow records live in several lots at once (a staged window can also
    /// be a scratchpad slot), so a caller that knows an item is no longer
    /// parked must clean it everywhere instead of only in the lot it restored.
    /// Empty lots are removed; a key that is not parked anywhere is `Ok(vec![])`.
    pub fn take_everywhere(&self, key: &str) -> Result<Vec<String>, String> {
        self.update(|state| {
            let mut removed = Vec::new();
            for (lot, entries) in &mut state.lots {
                if entries.remove(key).is_some() {
                    removed.push(lot.clone());
                }
            }
            state.lots.retain(|_, entries| !entries.is_empty());
            Ok(removed)
        })
    }

    /// Removes every entry of `lot` whose value matches `predicate`, returning
    /// the removed keys.
    ///
    /// Matching and removal happen under one state lock, so a concurrent writer
    /// cannot slip a matching entry in between a read and a remove. An unknown
    /// lot is a clean `Ok(vec![])`.
    pub fn take_matching(
        &self,
        lot: &str,
        predicate: impl Fn(&Value) -> bool,
    ) -> Result<Vec<String>, String> {
        self.update(|state| {
            let Some(entries) = state.lots.get_mut(lot) else {
                return Ok(Vec::new());
            };
            let removed: Vec<String> = entries
                .iter()
                .filter(|(_, value)| predicate(value))
                .map(|(key, _)| key.clone())
                .collect();
            for key in &removed {
                entries.remove(key);
            }
            if entries.is_empty() {
                state.lots.remove(lot);
            }
            Ok(removed)
        })
    }

    fn lot_name(params: &Value) -> String {
        params
            .get("lot")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned()
    }
}

impl Context for Parking {
    fn namespace(&self) -> &'static str {
        "parking"
    }

    fn actions(&self) -> Vec<ActionInfo> {
        vec![
            ActionInfo::new("park", "Park `value` under `id` in `lot`").with_params([
                ParamInfo::string("id", true, "entry key"),
                ParamInfo::object("value", false, "JSON value to store (defaults to null)"),
                ParamInfo::string("lot", false, "lot name (defaults to `default`)"),
            ]),
            ActionInfo::new("unpark", "Remove and return `id` from `lot`").with_params([
                ParamInfo::string("id", true, "entry key"),
                ParamInfo::string("lot", false, "lot name (defaults to `default`)"),
            ]),
            ActionInfo::new("list", "List parked entries, optionally for one `lot`")
                .with_params([ParamInfo::string("lot", false, "filter by lot name")]),
            ActionInfo::new("lots", "List lot names"),
            ActionInfo::new("clear", "Clear one `lot`, or every lot when absent").with_params([
                ParamInfo::string("lot", false, "lot to clear; all when absent"),
            ]),
        ]
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        match action {
            "park" => {
                let lot_name = Self::lot_name(params);
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "parking.park needs a string `id`".to_owned())?
                    .to_owned();
                let value = params.get("value").cloned().unwrap_or(Value::Null);
                self.update(|state| {
                    state
                        .lots
                        .entry(lot_name.clone())
                        .or_default()
                        .insert(id.clone(), value);
                    Ok(json!({ "lot": lot_name, "id": id, "parked": true }))
                })
            }
            "unpark" => {
                let lot_name = Self::lot_name(params);
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "parking.unpark needs a string `id`".to_owned())?;
                self.update(|state| {
                    let value = state
                        .lots
                        .get_mut(&lot_name)
                        .and_then(|lot| lot.remove(id))
                        .ok_or_else(|| format!("`{id}` is not parked in `{lot_name}`"))?;
                    if state.lots.get(&lot_name).is_some_and(Lot::is_empty) {
                        state.lots.remove(&lot_name);
                    }
                    Ok(json!({ "lot": lot_name, "id": id, "value": value }))
                })
            }
            "list" => {
                let state = self
                    .state
                    .lock()
                    .map_err(|_| "parking state lock poisoned".to_owned())?;
                let filtered: Lots = match params.get("lot").and_then(Value::as_str) {
                    Some(lot) => state
                        .lots
                        .get(lot)
                        .map(|entries| BTreeMap::from([(lot.to_owned(), entries.clone())]))
                        .unwrap_or_default(),
                    None => state.lots.clone(),
                };
                Ok(json!({ "entries": filtered }))
            }
            "lots" => {
                let state = self
                    .state
                    .lock()
                    .map_err(|_| "parking state lock poisoned".to_owned())?;
                Ok(json!({ "lots": state.lots.keys().collect::<Vec<_>>() }))
            }
            "clear" => self.update(|state| {
                let cleared = match params.get("lot").and_then(Value::as_str) {
                    Some(lot) => usize::from(state.lots.remove(lot).is_some()),
                    None => {
                        let count = state.lots.len();
                        state.lots.clear();
                        count
                    }
                };
                Ok(json!({ "cleared": cleared }))
            }),
            other => Err(format!("unknown action `parking.{other}`")),
        }
    }
}

/// Default store path helper.
pub fn default_path() -> PathBuf {
    companion_core::state_dir().join("parking.json")
}

/// Loads a store from an explicit path.
pub fn load_at(path: &Path) -> std::io::Result<Parking> {
    Parking::load(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-companion-parking-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("parking.json")
    }

    #[test]
    fn park_unpark_and_persist() {
        let path = temp_path("roundtrip");
        let parking = Parking::load(&path).unwrap();

        parking
            .call(
                "park",
                &json!({ "lot": "main", "id": "win-1", "value": { "title": "editor" } }),
            )
            .unwrap();
        let listed = parking.call("list", &json!({ "lot": "main" })).unwrap();
        assert_eq!(listed["entries"]["main"]["win-1"]["title"], "editor");

        // A second instance sees the persisted entry.
        let reloaded = Parking::load(&path).unwrap();
        let value = reloaded
            .call("unpark", &json!({ "lot": "main", "id": "win-1" }))
            .unwrap();
        assert_eq!(value["value"]["title"], "editor");

        let missing = reloaded.call("unpark", &json!({ "lot": "main", "id": "win-1" }));
        assert!(missing.is_err());
    }

    #[test]
    fn take_removes_atomically_and_reports_missing() {
        let path = temp_path("take");
        let parking = Parking::load(&path).unwrap();
        parking
            .call("park", &json!({ "lot": "main", "id": "a", "value": 1 }))
            .unwrap();
        assert_eq!(parking.take("main", "a").unwrap(), Some(json!(1)));
        assert_eq!(parking.take("main", "a").unwrap(), None);
        assert!(parking.lot("main").is_empty());
    }

    /// A save to a FIFO blocks until a reader opens it. Reads of the lot must
    /// still succeed while that write is in progress, which only holds when the
    /// state mutex is released before `save_json`.
    #[test]
    fn reads_are_not_blocked_by_a_slow_save() {
        use std::process::Command;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        use std::{io, thread};

        let path = temp_path("write-outside-lock");
        let parking = Parking::load(&path).unwrap();
        let tmp = path.with_extension("json.tmp");
        assert!(
            Command::new("mkfifo").arg(&tmp).status().unwrap().success(),
            "mkfifo is required for this test"
        );

        let writer = {
            let parking = parking.clone();
            thread::spawn(move || {
                parking.call(
                    "park",
                    &json!({ "lot": "main", "id": "slow", "value": { "ok": true } }),
                )
            })
        };

        let (seen_tx, seen_rx) = mpsc::channel();
        let reader = {
            let parking = parking.clone();
            thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut seen = false;
                while Instant::now() < deadline {
                    if parking.lot("main").contains_key("slow") {
                        seen = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                seen_tx.send(seen).unwrap();
            })
        };

        let seen = seen_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or(false);
        // Unblock the FIFO write whether or not the read was blocked.
        let unblock = thread::spawn(move || {
            let mut fifo = std::fs::File::open(&tmp).unwrap();
            let mut sink = io::sink();
            io::copy(&mut fifo, &mut sink).unwrap();
        });
        assert!(seen, "a parking read blocked while a save was in progress");

        writer.join().unwrap().unwrap();
        unblock.join().unwrap();
        reader.join().unwrap();
    }

    #[test]
    fn take_everywhere_removes_one_key_from_every_lot() {
        let path = temp_path("take-everywhere");
        let parking = Parking::load(&path).unwrap();
        parking
            .call(
                "park",
                &json!({ "lot": "stage", "id": "window:10", "value": 1 }),
            )
            .unwrap();
        parking
            .call(
                "park",
                &json!({ "lot": "parker", "id": "window:10", "value": 2 }),
            )
            .unwrap();
        parking
            .call(
                "park",
                &json!({ "lot": "parker", "id": "window:11", "value": 3 }),
            )
            .unwrap();

        let removed = parking.take_everywhere("window:10").unwrap();
        assert_eq!(removed, vec!["parker".to_owned(), "stage".to_owned()]);
        assert!(parking.lot("stage").is_empty());
        assert_eq!(
            parking.lot("parker").keys().collect::<Vec<_>>(),
            ["window:11"]
        );
        // A second call is a no-op, not an error.
        assert!(parking.take_everywhere("window:10").unwrap().is_empty());
    }

    #[test]
    fn take_matching_removes_only_matching_entries() {
        let path = temp_path("take-matching");
        let parking = Parking::load(&path).unwrap();
        for (slot, window) in [("term", 10), ("editor", 11)] {
            parking
                .call(
                    "park",
                    &json!({ "lot": "scratchpad", "id": slot, "value": { "window": window } }),
                )
                .unwrap();
        }

        let removed = parking
            .take_matching("scratchpad", |value| {
                value.get("window").and_then(Value::as_u64) == Some(10)
            })
            .unwrap();
        assert_eq!(removed, vec!["term".to_owned()]);
        assert_eq!(
            parking.lot("scratchpad").keys().collect::<Vec<_>>(),
            ["editor"]
        );
        // An unknown lot is a clean no-op.
        assert!(
            parking
                .take_matching("missing", |_| true)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn clear_one_lot_and_every_lot() {
        let path = temp_path("clear");
        let parking = Parking::load(&path).unwrap();
        for (lot, id) in [("a", "1"), ("a", "2"), ("b", "3")] {
            parking
                .call("park", &json!({ "lot": lot, "id": id, "value": id }))
                .unwrap();
        }
        assert_eq!(
            parking.call("clear", &json!({ "lot": "a" })).unwrap()["cleared"],
            1
        );
        let lots = parking.call("lots", &Value::Null).unwrap();
        assert_eq!(lots["lots"], json!(["b"]));
        assert_eq!(parking.call("clear", &Value::Null).unwrap()["cleared"], 1);
    }
}
