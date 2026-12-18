//! Named scratchpads: one window per slot, toggled from a keybinding.
//!
//! Unlike nsticky's LIFO scratchpad stack, loom-companion scratchpads are
//! named slots. Every slot holds at most one window; assigning a window that is
//! already in another slot moves it, and assigning over an occupied slot is
//! rejected unless `"replace": true` is passed.
//!
//! Hiding a scratchpad window minimizes it (the same parking primitive
//! `parker.*` uses). Showing it moves the window to the focused workspace,
//! unminimizes it and focuses it. Assignments live in the `scratchpad` lot of
//! `parking.json`, so they survive a daemon restart; [`Scratchpad::call`]'s
//! `reconcile` action drops slots whose window no longer exists.
//!
//! The optional `scratchpads` companion config section maps a slot name to
//! `{ "spawn": [...], "app_id": "...", "float": true }`. Toggling an empty
//! configured slot adopts an open window with that app id, or spawns the
//! command and tracks the window it opens by the same app id.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use companion_core::{ActionInfo, Context, ParamInfo, process};
use companion_parking::Parking;
use niri_ipc::{Action, WorkspaceReferenceArg};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Compositor, ops};

/// Parking lot used for scratchpad slot assignments.
pub const SCRATCHPAD_LOT: &str = "scratchpad";

/// How long a spawned window may take to appear before the toggle returns.
const SPAWN_MATCH_TIMEOUT: Duration = Duration::from_millis(500);

/// Poll interval while waiting for a spawned window.
const SPAWN_MATCH_INTERVAL: Duration = Duration::from_millis(20);

/// One entry of the `scratchpads` config section.
///
/// `app_id` identifies the window that belongs to the slot: an already open
/// window with that app id is adopted instead of spawning a duplicate.
/// `spawn` is the command (program and arguments) started when no window
/// matches, and `float` moves an adopted window to the floating layout.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScratchpadConfig {
    /// Command started when no window matches, as program plus arguments.
    #[serde(default)]
    pub spawn: Vec<String>,
    /// Window app id that identifies this scratchpad.
    #[serde(default)]
    pub app_id: Option<String>,
    /// Move the matched window to the floating layout.
    #[serde(default)]
    pub float: bool,
}

impl ScratchpadConfig {
    /// The configured app id, ignoring an empty value.
    pub fn app_id(&self) -> Option<&str> {
        self.app_id
            .as_deref()
            .map(str::trim)
            .filter(|app_id| !app_id.is_empty())
    }

    /// Checks one entry of the `scratchpads` section.
    pub fn validate(&self) -> Result<(), String> {
        if self.app_id().is_none() {
            return Err("needs a non-empty `app_id` to match its window".to_owned());
        }
        if let Some(program) = self.spawn.first()
            && program.trim().is_empty()
        {
            return Err("`spawn` program must not be empty".to_owned());
        }
        if self.spawn.iter().any(|argument| argument.contains('\0')) {
            return Err("`spawn` arguments must not contain NUL bytes".to_owned());
        }
        Ok(())
    }
}

type Spawner = Arc<dyn Fn(&[String]) -> Result<(), String> + Send + Sync>;

/// Marks one slot as spawning until it is dropped.
///
/// The guard lives in the caller's frame across the spawn and the wait for the
/// window, so a concurrent toggle of the same slot sees it and never starts a
/// second process. Dropping it (including on an error path) clears the slot.
struct SpawnGuard {
    slot: String,
    spawning: Arc<Mutex<BTreeSet<String>>>,
}

impl Drop for SpawnGuard {
    fn drop(&mut self) {
        if let Ok(mut spawning) = self.spawning.lock() {
            spawning.remove(&self.slot);
        }
    }
}

/// Named scratchpad slots layered on the parking lot.
#[derive(Clone)]
pub struct Scratchpad {
    parking: Parking,
    compositor: Compositor,
    /// The `scratchpads` config section, replaced on config reload.
    scratchpads: Arc<Mutex<BTreeMap<String, ScratchpadConfig>>>,
    /// Slots with a spawn in flight.
    spawning: Arc<Mutex<BTreeSet<String>>>,
    spawner: Spawner,
}

impl Scratchpad {
    pub fn new(parking: Parking, compositor: Compositor) -> Self {
        Self::with_spawner(parking, compositor, |command| {
            let Some((program, args)) = command.split_first() else {
                return Err("spawn command is empty".to_owned());
            };
            process::spawn_program(program, args).map(|_pid| ())
        })
    }

    /// Builds a scratchpad with a custom spawner (tests, or a caller that
    /// launches windows differently).
    pub fn with_spawner(
        parking: Parking,
        compositor: Compositor,
        spawner: impl Fn(&[String]) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            parking,
            compositor,
            scratchpads: Arc::new(Mutex::new(BTreeMap::new())),
            spawning: Arc::new(Mutex::new(BTreeSet::new())),
            spawner: Arc::new(spawner),
        }
    }

    /// Replaces the configured slots (the `scratchpads` config section).
    pub fn apply_config(
        &self,
        scratchpads: &BTreeMap<String, ScratchpadConfig>,
    ) -> Result<usize, String> {
        for (name, scratchpad) in scratchpads {
            if name.trim().is_empty() {
                return Err("scratchpad name must not be empty".to_owned());
            }
            scratchpad
                .validate()
                .map_err(|error| format!("scratchpad `{name}`: {error}"))?;
        }
        let mut configs = self
            .scratchpads
            .lock()
            .map_err(|_| "the scratchpad config lock is poisoned".to_owned())?;
        configs.clone_from(scratchpads);
        Ok(configs.len())
    }

    fn config(&self, slot: &str) -> Result<Option<ScratchpadConfig>, String> {
        let configs = self
            .scratchpads
            .lock()
            .map_err(|_| "the scratchpad config lock is poisoned".to_owned())?;
        Ok(configs.get(slot).cloned())
    }

    /// Claims the spawn for `slot` until the returned guard is dropped.
    ///
    /// `None` means another toggle already holds the slot: it has spawned and
    /// is waiting for the window, so this caller must not spawn again.
    fn begin_spawn(&self, slot: &str) -> Result<Option<SpawnGuard>, String> {
        let mut spawning = self
            .spawning
            .lock()
            .map_err(|_| "the scratchpad spawn lock is poisoned".to_owned())?;
        if !spawning.insert(slot.to_owned()) {
            return Ok(None);
        }
        Ok(Some(SpawnGuard {
            slot: slot.to_owned(),
            spawning: self.spawning.clone(),
        }))
    }

    fn lot(&self) -> BTreeMap<String, Value> {
        self.parking.lot(SCRATCHPAD_LOT)
    }

    fn store(&self, slot: &str, value: Value) -> Result<(), String> {
        self.parking.call(
            "park",
            &json!({ "lot": SCRATCHPAD_LOT, "id": slot, "value": value }),
        )?;
        Ok(())
    }

    fn entry_window(entry: &Value) -> Option<u64> {
        entry.get("window").and_then(Value::as_u64)
    }

    fn hidden(entry: &Value) -> bool {
        entry.get("hidden").and_then(Value::as_bool) == Some(true)
    }

    fn assign(&self, params: &Value) -> Result<Value, String> {
        let slot = ops::slot_name(params)?;
        let id = match ops::param_window(params) {
            Some(id) => id,
            None => ops::focused_window_id(&self.parking, &self.compositor)?,
        };
        let snapshot = ops::window_snapshot(&self.parking, &self.compositor, id)?;

        let lot = self.lot();
        let mut replaced = Value::Null;
        if let Some(existing) = lot.get(&slot)
            && let Some(existing_id) = Self::entry_window(existing)
            && existing_id != id
        {
            if params.get("replace").and_then(Value::as_bool) != Some(true) {
                return Err(format!(
                    "scratchpad slot `{slot}` already holds window {existing_id}; \
                     pass \"replace\":true or remove it first"
                ));
            }
            if Self::hidden(existing) {
                ops::send_action(
                    &self.compositor,
                    Action::UnminimizeWindow {
                        id: Some(existing_id),
                    },
                )?;
            }
            replaced = json!({ "window": existing_id, "slot": slot });
        }

        // One window lives in one slot: rebinding a window removes its old
        // assignment rather than leaving two names for the same window.
        let mut moved_from = Value::Null;
        for (other, entry) in &lot {
            if other != &slot && Self::entry_window(entry) == Some(id) {
                self.parking.take(SCRATCHPAD_LOT, other)?;
                moved_from = json!(other);
            }
        }

        ops::send_action(&self.compositor, Action::MinimizeWindow { id: Some(id) })?;
        self.store(
            &slot,
            json!({
                "window": id,
                "hidden": true,
                "snapshot": snapshot,
            }),
        )?;
        Ok(json!({
            "action": "assigned",
            "slot": slot,
            "window": id,
            "hidden": true,
            "replaced": replaced,
            "moved_from": moved_from,
        }))
    }

    fn hide(&self, params: &Value) -> Result<Value, String> {
        let slot = ops::slot_name(params)?;
        let Some(entry) = self.lot().get(&slot).cloned() else {
            return Err(format!("scratchpad slot `{slot}` is empty"));
        };
        let id = Self::entry_window(&entry)
            .ok_or_else(|| format!("scratchpad slot `{slot}` has no window"))?;
        if Self::hidden(&entry) {
            return Ok(json!({
                "action": "hidden",
                "slot": slot,
                "window": id,
                "hidden": true,
                "changed": false,
            }));
        }
        let snapshot = ops::window_snapshot(&self.parking, &self.compositor, id)?;
        ops::send_action(&self.compositor, Action::MinimizeWindow { id: Some(id) })?;
        self.store(
            &slot,
            json!({ "window": id, "hidden": true, "snapshot": snapshot }),
        )?;
        Ok(json!({
            "action": "hidden",
            "slot": slot,
            "window": id,
            "hidden": true,
            "changed": true,
        }))
    }

    fn show(&self, params: &Value) -> Result<Value, String> {
        let slot = ops::slot_name(params)?;
        let Some(entry) = self.lot().get(&slot).cloned() else {
            return Err(format!("scratchpad slot `{slot}` is empty"));
        };
        let id = Self::entry_window(&entry)
            .ok_or_else(|| format!("scratchpad slot `{slot}` has no window"))?;
        let was_hidden = Self::hidden(&entry);
        let target = ops::focused_workspace_id(&self.parking, &self.compositor)?;
        let current = ops::auto_windows(&self.parking)
            .get(&id.to_string())
            .and_then(|window| window.get("workspace_id"))
            .and_then(Value::as_u64)
            .or_else(|| {
                entry
                    .get("snapshot")
                    .and_then(|snapshot| snapshot.get("workspace_id"))
                    .and_then(Value::as_u64)
            });
        if current != Some(target) {
            ops::send_action(
                &self.compositor,
                Action::MoveWindowToWorkspace {
                    window_id: Some(id),
                    reference: WorkspaceReferenceArg::Id(target),
                    focus: false,
                },
            )?;
        }
        ops::send_action(&self.compositor, Action::UnminimizeWindow { id: Some(id) })?;
        let focus = params.get("focus").and_then(Value::as_bool).unwrap_or(true);
        if focus {
            ops::send_action(&self.compositor, Action::FocusWindow { id })?;
        }

        let mut snapshot = entry
            .get("snapshot")
            .cloned()
            .unwrap_or_else(|| json!({ "id": id }));
        if let Some(object) = snapshot.as_object_mut() {
            object.insert("workspace_id".to_owned(), json!(target));
            object.insert("is_minimized".to_owned(), json!(false));
        }
        self.store(
            &slot,
            json!({ "window": id, "hidden": false, "snapshot": snapshot }),
        )?;
        Ok(json!({
            "action": "shown",
            "slot": slot,
            "window": id,
            "hidden": false,
            "changed": was_hidden,
            "workspace": target,
            "focused": focus,
        }))
    }

    /// Newest auto-tracked window with `app_id`, without touching niri.
    fn window_in_auto(&self, app_id: &str) -> Option<u64> {
        ops::auto_windows(&self.parking)
            .into_iter()
            .filter(|(_, window)| window.get("app_id").and_then(Value::as_str) == Some(app_id))
            .filter_map(|(id, _)| id.parse::<u64>().ok())
            .max()
    }

    /// Open window with `app_id`: the tracker's view, else one live query.
    ///
    /// A populated auto lot is the tracker's complete window set, so querying
    /// niri would only repeat it. An empty lot means no tracker is running
    /// (`--no-track`), and only then is the compositor asked directly.
    fn match_window(&self, app_id: &str) -> Result<Option<u64>, String> {
        // One read of the auto lot: the tracker can update it between reads,
        // and a torn view could both miss the window and conclude a tracker
        // is running.
        let auto = ops::auto_windows(&self.parking);
        if let Some(id) = auto
            .iter()
            .filter(|(_, window)| window.get("app_id").and_then(Value::as_str) == Some(app_id))
            .filter_map(|(id, _)| id.parse::<u64>().ok())
            .max()
        {
            return Ok(Some(id));
        }
        if !auto.is_empty() {
            return Ok(None);
        }
        Ok(ops::window_query(&self.compositor)?
            .into_iter()
            .find(|window| window.app_id.as_deref() == Some(app_id))
            .map(|window| window.id))
    }

    /// Records `id` in `slot`, applying the configured floating layout, and
    /// reports whether the window is minimized.
    fn track(&self, slot: &str, id: u64, config: &ScratchpadConfig) -> Result<bool, String> {
        let snapshot = ops::window_snapshot(&self.parking, &self.compositor, id)?;
        let minimized = snapshot
            .get("is_minimized")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let floating = snapshot
            .get("is_floating")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // One window lives in one slot.
        for (other, entry) in self.lot() {
            if other != slot && Self::entry_window(&entry) == Some(id) {
                self.parking.take(SCRATCHPAD_LOT, &other)?;
            }
        }
        self.store(
            slot,
            json!({
                "window": id,
                "hidden": minimized,
                "app_id": config.app_id(),
                "snapshot": snapshot,
            }),
        )?;
        if config.float && !floating {
            ops::send_action(
                &self.compositor,
                Action::MoveWindowToFloating { id: Some(id) },
            )?;
        }
        Ok(minimized)
    }

    /// Waits briefly for a spawned window to show up in the tracker's lot.
    fn wait_for_window(&self, app_id: &str) -> Result<Option<u64>, String> {
        let deadline = Instant::now() + SPAWN_MATCH_TIMEOUT;
        loop {
            if let Some(id) = self.window_in_auto(app_id) {
                return Ok(Some(id));
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(SPAWN_MATCH_INTERVAL);
        }
        if ops::auto_windows(&self.parking).is_empty() {
            return Ok(ops::window_query(&self.compositor)?
                .into_iter()
                .find(|window| window.app_id.as_deref() == Some(app_id))
                .map(|window| window.id));
        }
        Ok(None)
    }

    /// Toggle for a slot that has a `scratchpads` config entry.
    ///
    /// Adopts an open window with the configured app id, otherwise spawns the
    /// configured command once; the next toggle finds the spawned window by
    /// the same app id.
    fn toggle_configured(
        &self,
        slot: &str,
        config: &ScratchpadConfig,
        params: &Value,
    ) -> Result<Value, String> {
        if let Some(app_id) = config.app_id()
            && let Some(id) = self.match_window(app_id)?
        {
            let hidden = self.track(slot, id, config)?;
            return if hidden {
                self.show(params)
            } else {
                self.hide(params)
            };
        }
        if config.spawn.is_empty() {
            return self.assign(params);
        }
        let Some(spawn_guard) = self.begin_spawn(slot)? else {
            // Another toggle already spawned this slot and is waiting for its
            // window: adopt the window if it appeared, but never spawn twice.
            let matched = match config.app_id() {
                Some(app_id) => self.match_window(app_id)?,
                None => None,
            };
            if let Some(id) = matched {
                let hidden = self.track(slot, id, config)?;
                return if hidden {
                    self.show(params)
                } else {
                    self.hide(params)
                };
            }
            return Ok(json!({
                "action": "spawning",
                "slot": slot,
                "app_id": config.app_id(),
                "window": Value::Null,
            }));
        };
        (self.spawner)(&config.spawn)?;
        let window = match config.app_id() {
            Some(app_id) => self.wait_for_window(app_id)?,
            None => None,
        };
        if let Some(id) = window {
            self.track(slot, id, config)?;
        }
        drop(spawn_guard);
        Ok(json!({
            "action": "spawned",
            "slot": slot,
            "app_id": config.app_id(),
            "window": window,
            "command": config.spawn,
        }))
    }

    fn toggle(&self, params: &Value) -> Result<Value, String> {
        let slot = ops::slot_name(params)?;
        let entry = match self.lot().get(&slot).cloned() {
            Some(entry) if Self::entry_window(&entry).is_some() => Some(entry),
            Some(_) => {
                self.parking.take(SCRATCHPAD_LOT, &slot)?;
                None
            }
            None => None,
        };
        if let Some(entry) = entry {
            return if Self::hidden(&entry) {
                self.show(params)
            } else {
                self.hide(params)
            };
        }
        // An explicit window keeps the old assign behavior; otherwise a
        // configured slot matches its app id or spawns its command.
        if ops::param_window(params).is_none()
            && let Some(config) = self.config(&slot)?
        {
            return self.toggle_configured(&slot, &config, params);
        }
        self.assign(params)
    }

    fn list(&self) -> Value {
        let slots: Vec<Value> = self
            .lot()
            .into_iter()
            .map(|(slot, entry)| {
                json!({
                    "slot": slot,
                    "window": entry.get("window"),
                    "hidden": Self::hidden(&entry),
                    "snapshot": entry.get("snapshot"),
                })
            })
            .collect();
        json!({
            "lot": SCRATCHPAD_LOT,
            "scratchpads": slots,
            "count": slots.len(),
        })
    }

    fn remove(&self, params: &Value) -> Result<Value, String> {
        let slot = ops::slot_name(params)?;
        let Some(entry) = self
            .parking
            .take(SCRATCHPAD_LOT, &slot)
            .map_err(|err| format!("cannot remove scratchpad slot `{slot}`: {err}"))?
        else {
            return Ok(json!({
                "action": "removed",
                "slot": slot,
                "window": Value::Null,
                "removed": false,
                "restored": false,
            }));
        };
        let Some(id) = Self::entry_window(&entry) else {
            return Ok(json!({
                "action": "removed",
                "slot": slot,
                "window": Value::Null,
                "removed": true,
                "restored": false,
            }));
        };
        let hidden = Self::hidden(&entry);
        if hidden
            && let Err(err) =
                ops::send_action(&self.compositor, Action::UnminimizeWindow { id: Some(id) })
        {
            // Keep the assignment when the compositor refuses the restore so a
            // transient niri failure does not silently orphan a hidden window.
            self.store(&slot, entry)?;
            return Err(err);
        }
        Ok(json!({
            "action": "removed",
            "slot": slot,
            "window": id,
            "removed": true,
            "restored": hidden,
        }))
    }

    fn reconcile(&self) -> Result<Value, String> {
        let live: BTreeSet<u64> = ops::window_query(&self.compositor)?
            .into_iter()
            .map(|window| window.id)
            .collect();
        let mut removed = Vec::new();
        for (slot, entry) in self.lot() {
            if let Some(id) = Self::entry_window(&entry)
                && !live.contains(&id)
            {
                self.parking.take(SCRATCHPAD_LOT, &slot)?;
                removed.push(json!({ "slot": slot, "window": id }));
            }
        }
        Ok(json!({
            "lot": SCRATCHPAD_LOT,
            "removed": removed,
            "count": removed.len(),
        }))
    }
}

impl Context for Scratchpad {
    fn namespace(&self) -> &'static str {
        "scratchpad"
    }

    fn actions(&self) -> Vec<ActionInfo> {
        let mut actions = vec![
            ActionInfo::new(
                "assign",
                "Assign `window` (or the focused window) to scratchpad `name` and hide it; alias `add`",
            )
            .with_params([
                ParamInfo::string("name", false, "slot name (default `default`)"),
                ParamInfo::integer("window", false, "window id, defaults to the focused window"),
                ParamInfo::boolean("replace", false, "replace an occupied slot (restores its window)"),
            ])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "toggle",
                "Hide or show scratchpad `name`; adopts a matching window or spawns the configured command when the slot is empty",
            )
            .with_params([
                ParamInfo::string("name", false, "slot name (default `default`)"),
                ParamInfo::integer("window", false, "window to assign when the slot is empty"),
            ])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "show",
                "Show scratchpad `name` on the focused workspace; alias `restore`",
            )
            .with_params([
                ParamInfo::string("name", false, "slot name (default `default`)"),
                ParamInfo::boolean("focus", false, "focus the shown window (default true)"),
            ])
            .with_permissions(&["niri"]),
            ActionInfo::new("hide", "Hide scratchpad `name`")
                .with_params([ParamInfo::string("name", false, "slot name (default `default`)")])
                .with_permissions(&["niri"]),
            ActionInfo::new("list", "List scratchpad slots ordered by name"),
            ActionInfo::new(
                "remove",
                "Drop scratchpad `name`, restoring its window when it was hidden",
            )
            .with_params([ParamInfo::string("name", false, "slot name (default `default`)")])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "reconcile",
                "Drop slots whose windows no longer exist, leaving state untouched if niri is unreachable",
            )
            .with_permissions(&["niri"]),
        ];
        if !self.compositor.is_available() {
            actions
                .iter_mut()
                .for_each(|action| action.available = false);
        }
        actions
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        match action {
            "assign" | "add" => self.assign(params),
            "toggle" => self.toggle(params),
            "show" | "restore" => self.show(params),
            "hide" => self.hide(params),
            "list" => Ok(self.list()),
            "remove" => self.remove(params),
            "reconcile" => self.reconcile(),
            other => Err(format!("unknown action `scratchpad.{other}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use companion_core::{AUTO_WINDOWS, AUTO_WORKSPACES};
    use niri_ipc::{Action, Request, WorkspaceReferenceArg};
    use serde_json::json;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-companion-scratchpad-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed(parking: &Parking) {
        parking
            .replace_lot(
                AUTO_WINDOWS,
                [
                    (
                        "10".to_owned(),
                        json!({
                            "id": 10,
                            "workspace_id": 3,
                            "is_focused": true,
                            "title": "terminal",
                            "app_id": "foot",
                        }),
                    ),
                    (
                        "11".to_owned(),
                        json!({
                            "id": 11,
                            "workspace_id": 3,
                            "is_focused": false,
                            "title": "notes",
                            "app_id": "editor",
                        }),
                    ),
                ]
                .into_iter()
                .collect(),
            )
            .unwrap();
        parking
            .replace_lot(
                AUTO_WORKSPACES,
                [(
                    "7".to_owned(),
                    json!({ "id": 7, "is_focused": true, "is_active": true, "name": "dev" }),
                )]
                .into_iter()
                .collect(),
            )
            .unwrap();
    }

    fn fake_sequence(
        path: &PathBuf,
        responses: Vec<Value>,
    ) -> std::thread::JoinHandle<Vec<Request>> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                requests.push(serde_json::from_str(line.trim()).unwrap());
                let mut stream = stream;
                stream
                    .write_all(serde_json::to_string(&response).unwrap().as_bytes())
                    .unwrap();
                stream.write_all(b"\n").unwrap();
                stream.flush().unwrap();
            }
            requests
        })
    }

    fn handled(count: usize) -> Vec<Value> {
        (0..count).map(|_| json!({ "Ok": "Handled" })).collect()
    }

    #[test]
    fn assign_hides_and_toggle_shows_on_the_focused_workspace() {
        let dir = temp_dir("toggle");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(4));
        let scratchpad = Scratchpad::new(parking.clone(), Compositor::at(&socket));

        let assigned = scratchpad
            .call("assign", &json!({ "name": "term", "window": 10 }))
            .unwrap();
        assert_eq!(assigned["slot"], "term");
        assert_eq!(assigned["window"], 10);
        assert_eq!(assigned["hidden"], true);

        let shown = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(shown["action"], "shown");
        assert_eq!(shown["window"], 10);
        assert_eq!(shown["hidden"], false);
        assert_eq!(shown["workspace"], 7);
        assert_eq!(shown["focused"], true);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::MoveWindowToWorkspace {
                window_id: Some(10),
                reference: WorkspaceReferenceArg::Id(7),
                focus: false,
            })
        ));
        assert!(matches!(
            requests[2],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[3],
            Request::Action(Action::FocusWindow { id: 10 })
        ));
    }

    #[test]
    fn show_focuses_the_window_and_a_second_toggle_hides_it() {
        let dir = temp_dir("show-hide");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                json!({ "Ok": "Handled" }),
                json!({ "Ok": "Handled" }),
                json!({ "Ok": "Handled" }),
                json!({ "Ok": "Handled" }),
                json!({ "Ok": "Handled" }),
            ],
        );
        let scratchpad = Scratchpad::new(parking.clone(), Compositor::at(&socket));

        scratchpad
            .call("assign", &json!({ "name": "term" }))
            .unwrap();
        let shown = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(shown["focused"], true);
        let hidden = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(hidden["action"], "hidden");
        assert_eq!(hidden["hidden"], true);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::MoveWindowToWorkspace { .. })
        ));
        assert!(matches!(
            requests[2],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[3],
            Request::Action(Action::FocusWindow { id: 10 })
        ));
    }

    #[test]
    fn multiple_slots_are_sorted_and_a_window_moves_between_them() {
        let dir = temp_dir("slots");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(3));
        let scratchpad = Scratchpad::new(parking.clone(), Compositor::at(&socket));

        scratchpad
            .call("assign", &json!({ "name": "term", "window": 10 }))
            .unwrap();
        scratchpad
            .call("assign", &json!({ "name": "notes", "window": 11 }))
            .unwrap();
        let listed = scratchpad.call("list", &Value::Null).unwrap();
        assert_eq!(listed["count"], 2);
        assert_eq!(listed["scratchpads"][0]["slot"], "notes");
        assert_eq!(listed["scratchpads"][1]["slot"], "term");

        // Rebinding window 10 to another slot removes its previous slot.
        let moved = scratchpad
            .call("assign", &json!({ "name": "aux", "window": 10 }))
            .unwrap();
        assert_eq!(moved["moved_from"], "term");
        let listed = scratchpad.call("list", &Value::Null).unwrap();
        let slots: Vec<&str> = listed["scratchpads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|slot| slot["slot"].as_str().unwrap())
            .collect();
        assert_eq!(slots, vec!["aux", "notes"]);
        server.join().unwrap();
    }

    #[test]
    fn an_occupied_slot_requires_replace_and_restores_the_old_window() {
        let dir = temp_dir("replace");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(3));
        let scratchpad = Scratchpad::new(parking.clone(), Compositor::at(&socket));

        scratchpad
            .call("assign", &json!({ "name": "term", "window": 10 }))
            .unwrap();
        let refused = scratchpad.call("assign", &json!({ "name": "term", "window": 11 }));
        assert!(refused.is_err());

        let replaced = scratchpad
            .call(
                "assign",
                &json!({ "name": "term", "window": 11, "replace": true }),
            )
            .unwrap();
        assert_eq!(replaced["replaced"]["window"], 10);
        let listed = scratchpad.call("list", &Value::Null).unwrap();
        assert_eq!(listed["scratchpads"][0]["window"], 11);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[2],
            Request::Action(Action::MinimizeWindow { id: Some(11) })
        ));
    }

    #[test]
    fn remove_restores_a_hidden_window_and_drops_the_slot() {
        let dir = temp_dir("remove");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(2));
        let scratchpad = Scratchpad::new(parking.clone(), Compositor::at(&socket));

        scratchpad
            .call("assign", &json!({ "name": "term", "window": 10 }))
            .unwrap();
        let removed = scratchpad
            .call("remove", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(removed["removed"], true);
        assert_eq!(removed["restored"], true);
        assert_eq!(removed["window"], 10);
        assert!(parking.lot(SCRATCHPAD_LOT).is_empty());

        let again = scratchpad
            .call("remove", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(again["removed"], false);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
    }

    #[test]
    fn assignments_survive_a_reload_and_reconcile_drops_missing_windows() {
        let dir = temp_dir("persist");
        let path = dir.join("parking.json");
        let parking = Parking::load(&path).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(1));
        Scratchpad::new(parking, Compositor::at(&socket))
            .call("assign", &json!({ "name": "term", "window": 10 }))
            .unwrap();
        server.join().unwrap();

        // Restart: a fresh store and context read the persisted assignment.
        let reloaded = Parking::load(&path).unwrap();
        reloaded
            .call(
                "park",
                &json!({
                    "lot": SCRATCHPAD_LOT,
                    "id": "gone",
                    "value": { "window": 99, "hidden": true, "snapshot": { "workspace_id": 3 } }
                }),
            )
            .unwrap();
        let socket = dir.join("niri2.sock");
        let server = fake_sequence(
            &socket,
            vec![json!({ "Ok": { "Windows": [
                { "id": 10, "title": "terminal", "app_id": "foot", "pid": 1,
                  "workspace_id": 3, "is_focused": false, "is_floating": false,
                  "is_sticky": false, "is_urgent": false, "is_minimized": true,
                  "layout": { "pos_in_scrolling_layout": [1, 1], "tile_size": [100.0, 100.0],
                    "window_size": [100, 100], "tile_pos_in_workspace_view": [0.0, 0.0],
                    "window_offset_in_tile": [0.0, 0.0] }, "focus_timestamp": null },
            ] } })],
        );
        let scratchpad = Scratchpad::new(reloaded.clone(), Compositor::at(&socket));
        let listed = scratchpad.call("list", &Value::Null).unwrap();
        assert_eq!(listed["count"], 2);
        let reconciled = scratchpad.call("reconcile", &Value::Null).unwrap();
        assert_eq!(reconciled["count"], 1);
        assert_eq!(reconciled["removed"][0]["slot"], "gone");
        assert!(matches!(server.join().unwrap()[0], Request::Windows));
        assert_eq!(reloaded.lot(SCRATCHPAD_LOT)["term"]["window"], 10);
    }

    #[test]
    fn persisted_assignment_toggles_after_a_restart() {
        let dir = temp_dir("restart-toggle");
        let path = dir.join("parking.json");
        let parking = Parking::load(&path).unwrap();
        seed(&parking);
        parking
            .call(
                "park",
                &json!({
                    "lot": SCRATCHPAD_LOT,
                    "id": "term",
                    "value": {
                        "window": 10,
                        "hidden": true,
                        "snapshot": { "id": 10, "workspace_id": 3, "title": "terminal" }
                    }
                }),
            )
            .unwrap();

        // A new daemon process loads the assignment and can show the window
        // without being told about the slot again.
        let reloaded = Parking::load(&path).unwrap();
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(3));
        let scratchpad = Scratchpad::new(reloaded, Compositor::at(&socket));
        let shown = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(shown["action"], "shown");
        assert_eq!(shown["window"], 10);
        assert_eq!(shown["hidden"], false);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MoveWindowToWorkspace {
                window_id: Some(10),
                reference: WorkspaceReferenceArg::Id(7),
                focus: false,
            })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[2],
            Request::Action(Action::FocusWindow { id: 10 })
        ));
    }

    #[test]
    fn show_with_focus_false_can_reuse_a_visible_window() {
        let dir = temp_dir("visible");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        // The tracked window is already on the focused workspace.
        parking
            .replace_lot(
                AUTO_WINDOWS,
                [(
                    "10".to_owned(),
                    json!({
                        "id": 10, "workspace_id": 7, "is_focused": true,
                        "title": "terminal", "app_id": "foot",
                    }),
                )]
                .into_iter()
                .collect(),
            )
            .unwrap();
        parking
            .call(
                "park",
                &json!({
                    "lot": SCRATCHPAD_LOT,
                    "id": "term",
                    "value": { "window": 10, "hidden": false, "snapshot": { "workspace_id": 7 } }
                }),
            )
            .unwrap();
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(1));
        let scratchpad = Scratchpad::new(parking.clone(), Compositor::at(&socket));

        let shown = scratchpad
            .call("show", &json!({ "name": "term", "focus": false }))
            .unwrap();
        assert_eq!(shown["changed"], false);
        assert_eq!(shown["focused"], false);
        assert_eq!(shown["hidden"], false);

        let requests = server.join().unwrap();
        // Already on the focused workspace, so only the unminimize is sent.
        assert_eq!(requests.len(), 1);
        assert!(matches!(
            requests[0],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
    }

    /// Spawner double: records every command and opens one window with
    /// `app_id` in the auto lot, as the compositor eventually would.
    fn scripted_spawner(
        parking: Parking,
        app_id: &'static str,
        commands: Arc<Mutex<Vec<Vec<String>>>>,
    ) -> impl Fn(&[String]) -> Result<(), String> + Send + Sync + 'static {
        move |command: &[String]| {
            commands.lock().unwrap().push(command.to_vec());
            let mut windows = parking.lot(AUTO_WINDOWS);
            windows.insert(
                "20".to_owned(),
                json!({
                    "id": 20,
                    "workspace_id": 3,
                    "is_focused": false,
                    "is_floating": false,
                    "is_minimized": false,
                    "title": "dropdown",
                    "app_id": app_id,
                }),
            );
            parking.replace_lot(AUTO_WINDOWS, windows).unwrap();
            Ok(())
        }
    }

    fn term_config(app_id: &str) -> ScratchpadConfig {
        ScratchpadConfig {
            spawn: vec!["foot".to_owned(), "--app-id".to_owned(), app_id.to_owned()],
            app_id: Some(app_id.to_owned()),
            float: true,
        }
    }

    #[test]
    fn toggle_spawns_a_configured_window_once_and_the_next_toggle_hides_it() {
        let dir = temp_dir("spawn");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(2));
        let commands = Arc::new(Mutex::new(Vec::new()));
        let scratchpad = Scratchpad::with_spawner(
            parking.clone(),
            Compositor::at(&socket),
            scripted_spawner(parking.clone(), "dropdown-terminal", commands.clone()),
        );
        scratchpad
            .apply_config(&BTreeMap::from([(
                "term".to_owned(),
                term_config("dropdown-terminal"),
            )]))
            .unwrap();

        let spawned = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(spawned["action"], "spawned");
        assert_eq!(spawned["window"], 20);
        assert_eq!(spawned["app_id"], "dropdown-terminal");
        assert_eq!(commands.lock().unwrap().len(), 1);

        let hidden = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(hidden["action"], "hidden");
        assert_eq!(hidden["window"], 20);
        assert_eq!(hidden["hidden"], true);
        assert_eq!(commands.lock().unwrap().len(), 1);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MoveWindowToFloating { id: Some(20) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::MinimizeWindow { id: Some(20) })
        ));
    }

    #[test]
    fn a_second_toggle_during_a_spawn_does_not_spawn_again() {
        let dir = temp_dir("spawn-guard");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let commands = Arc::new(Mutex::new(Vec::new()));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let spawner_commands = commands.clone();
        let scratchpad = Scratchpad::with_spawner(
            parking.clone(),
            // No IPC is expected: a missing socket fails any request.
            Compositor::at(dir.join("absent.sock")),
            move |command: &[String]| {
                spawner_commands.lock().unwrap().push(command.to_vec());
                started_tx.send(()).unwrap();
                // The window never appears, so the first toggle stays in its
                // bounded wait while the second one runs.
                Ok(())
            },
        );
        scratchpad
            .apply_config(&BTreeMap::from([(
                "term".to_owned(),
                term_config("dropdown-terminal"),
            )]))
            .unwrap();

        let first = {
            let scratchpad = scratchpad.clone();
            std::thread::spawn(move || scratchpad.call("toggle", &json!({ "name": "term" })))
        };
        started_rx.recv().unwrap();
        let second = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(second["action"], "spawning");
        assert_eq!(second["window"], Value::Null);
        assert_eq!(commands.lock().unwrap().len(), 1);

        let first = first.join().unwrap().unwrap();
        assert_eq!(first["action"], "spawned");
        assert_eq!(first["window"], Value::Null);
        assert_eq!(commands.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_configured_slot_matches_an_open_window_before_spawning() {
        let dir = temp_dir("match");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(1));
        let commands = Arc::new(Mutex::new(Vec::new()));
        let scratchpad = Scratchpad::with_spawner(
            parking.clone(),
            Compositor::at(&socket),
            scripted_spawner(parking.clone(), "dropdown-terminal", commands.clone()),
        );
        scratchpad
            .apply_config(&BTreeMap::from([(
                "term".to_owned(),
                ScratchpadConfig {
                    spawn: Vec::new(),
                    app_id: Some("editor".to_owned()),
                    float: false,
                },
            )]))
            .unwrap();

        let hidden = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(hidden["action"], "hidden");
        assert_eq!(hidden["window"], 11);
        assert!(commands.lock().unwrap().is_empty());

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(11) })
        ));
    }

    #[test]
    fn toggle_without_the_section_still_assigns_the_focused_window() {
        let dir = temp_dir("no-section");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, handled(1));
        let commands = Arc::new(Mutex::new(Vec::new()));
        let scratchpad = Scratchpad::with_spawner(
            parking.clone(),
            Compositor::at(&socket),
            scripted_spawner(parking.clone(), "dropdown-terminal", commands.clone()),
        );

        let assigned = scratchpad
            .call("toggle", &json!({ "name": "term" }))
            .unwrap();
        assert_eq!(assigned["action"], "assigned");
        assert_eq!(assigned["window"], 10);
        assert!(commands.lock().unwrap().is_empty());
        server.join().unwrap();
    }
}
