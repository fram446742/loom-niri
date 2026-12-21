//! Window-oriented actions: run-or-raise, singleton, placement and the
//! hidden-window pickers.
//!
//! Matches live niri window state (falling back to nothing rather than stale
//! cached data), raises an existing match, or spawns the configured command.
//! Placement actions resolve workspace targets by stable id, name or index and
//! move windows to a named output. The minimized picker lists the tracker's
//! window cache (or one live query) through the same bounded menu as
//! `stage.pick`; `pick-hidden` unifies staged and minimized windows in one
//! menu, and `restore-last-minimized` pops the stack the niri event tracker
//! fills.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use companion_core::{ActionInfo, Context, ParamInfo};
use companion_parking::Parking;
use niri_ipc::{Action, Event, Request, Response, Window, Workspace, WorkspaceReferenceArg};
use serde_json::{Value, json};

use crate::layout::{self, WorkspaceTarget};
use crate::marks::Marks;
use crate::{Compositor, ops, stage};

/// Where `pick-hidden` found a hidden window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HiddenSource {
    Stage,
    Minimized,
}

impl HiddenSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Minimized => "minimized",
        }
    }
}

#[derive(Clone)]
pub struct Windows {
    compositor: Compositor,
    marks: Option<Marks>,
    /// The tracker's window cache; an empty or missing lot falls back to one
    /// live niri query.
    parking: Option<Parking>,
    /// Shared last-minimized stack, fed by the daemon's niri event tracking.
    minimized: Option<Minimized>,
}

impl Windows {
    pub fn new(compositor: Compositor) -> Self {
        Self {
            compositor,
            marks: None,
            parking: None,
            minimized: None,
        }
    }

    /// Shares the persistent mark store so `find`/`run-or-raise` can match a
    /// mark and results report it.
    pub fn with_marks(mut self, marks: Marks) -> Self {
        self.marks = Some(marks);
        self
    }

    /// Shares the tracker's window cache so `pick-minimized` lists minimized
    /// windows without another compositor round trip.
    pub fn with_parking(mut self, parking: Parking) -> Self {
        self.parking = Some(parking);
        self
    }

    /// Shares the last-minimized stack the daemon's event tracker feeds.
    pub fn with_minimized(mut self, minimized: Minimized) -> Self {
        self.minimized = Some(minimized);
        self
    }

    /// Whether the shared compositor connection is configured.
    pub fn is_available(&self) -> bool {
        self.compositor.is_available()
    }

    /// Whether the compositor reports the native sticky capability.
    ///
    /// A stock niri (or a reduced build) does not know
    /// `ToggleWindowSticky`, so the sticky verbs must not be advertised.
    pub fn supports_sticky(&self) -> bool {
        self.compositor
            .capabilities()
            .map(|capabilities| capabilities.sticky)
            .unwrap_or(false)
    }

    fn windows(&self) -> Result<Vec<Window>, String> {
        match self.compositor.send(Request::Windows)? {
            Response::Windows(windows) => Ok(windows),
            other => Err(format!("unexpected niri response: {other:?}")),
        }
    }

    fn matches(
        window: &Window,
        params: &Value,
        output_workspaces: Option<&BTreeSet<u64>>,
        marks: Option<&Marks>,
    ) -> bool {
        if let Some(mark) = params.get("mark").and_then(Value::as_str)
            && marks.and_then(|marks| marks.mark_of(window.id)).as_deref() != Some(mark)
        {
            return false;
        }
        if let Some(app_id) = params.get("app_id").and_then(Value::as_str)
            && !window
                .app_id
                .as_deref()
                .is_some_and(|value| value.to_lowercase().contains(&app_id.to_lowercase()))
        {
            return false;
        }
        if let Some(title) = params.get("title").and_then(Value::as_str)
            && !window
                .title
                .as_deref()
                .is_some_and(|value| value.to_lowercase().contains(&title.to_lowercase()))
        {
            return false;
        }
        if let Some(workspace) = params.get("workspace").and_then(Value::as_u64)
            && window.workspace_id != Some(workspace)
        {
            return false;
        }
        if let Some(allowed) = output_workspaces
            && !window
                .workspace_id
                .is_some_and(|workspace| allowed.contains(&workspace))
        {
            return false;
        }
        true
    }

    fn apply_action(&self, action: Action) -> Result<(), String> {
        match self.compositor.send(Request::Action(action))? {
            Response::Handled => Ok(()),
            other => Err(format!("unexpected niri response: {other:?}")),
        }
    }

    /// Resolves `window`/`id` or the focused window against a live window list.
    fn resolve_window<'a>(windows: &'a [Window], params: &Value) -> Result<&'a Window, String> {
        if let Some(id) = params
            .get("window")
            .or_else(|| params.get("id"))
            .and_then(Value::as_u64)
        {
            return windows
                .iter()
                .find(|window| window.id == id)
                .ok_or_else(|| format!("window {id} is not open"));
        }
        windows
            .iter()
            .find(|window| window.is_focused)
            .ok_or_else(|| "no focused window".to_owned())
    }

    /// `sticky` (required) for `set-sticky`.
    fn sticky_flag(params: &Value) -> Result<bool, String> {
        params
            .get("sticky")
            .and_then(Value::as_bool)
            .ok_or_else(|| "windows.set-sticky needs a boolean `sticky`".to_owned())
    }

    fn toggle_sticky(&self, params: &Value) -> Result<Value, String> {
        let windows = self.windows()?;
        let window = Self::resolve_window(&windows, params)?;
        self.apply_action(Action::ToggleWindowSticky {
            id: Some(window.id),
        })?;
        Ok(json!({
            "action": "toggled",
            "window": window.id,
            "sticky": !window.is_sticky,
            "previous": window.is_sticky,
        }))
    }

    fn set_sticky(&self, params: &Value) -> Result<Value, String> {
        let sticky = Self::sticky_flag(params)?;
        let windows = self.windows()?;
        let window = Self::resolve_window(&windows, params)?;
        let changed = window.is_sticky != sticky;
        if changed {
            self.apply_action(Action::ToggleWindowSticky {
                id: Some(window.id),
            })?;
        }
        Ok(json!({
            "action": "set",
            "window": window.id,
            "sticky": sticky,
            "changed": changed,
        }))
    }

    fn list_sticky(&self) -> Result<Value, String> {
        let mut matched: Vec<Window> = self
            .windows()?
            .into_iter()
            .filter(|window| window.is_sticky)
            .collect();
        matched.sort_by_key(|window| window.id);
        let count = matched.len();
        let windows: Vec<Value> = matched
            .into_iter()
            .map(|window| {
                json!({
                    "id": window.id,
                    "title": window.title,
                    "app_id": window.app_id,
                    "workspace_id": window.workspace_id,
                    "is_focused": window.is_focused,
                    "mark": self.marks.as_ref().and_then(|marks| marks.mark_of(window.id)),
                })
            })
            .collect();
        Ok(json!({ "windows": windows, "count": count }))
    }

    fn spawn(&self, params: &Value) -> Result<Value, String> {
        if let Some(command) = params.get("spawn_sh").and_then(Value::as_str) {
            self.apply_action(Action::SpawnSh {
                command: command.to_owned(),
            })?;
            return Ok(json!({
                "action": "spawned",
                "spawned": true,
                "shell": command,
                "matches": 0,
                "candidate_ids": [],
            }));
        }
        if let Some(command) = params.get("spawn").and_then(Value::as_array) {
            let command: Vec<String> = command
                .iter()
                .map(|part| {
                    part.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "spawn entries must be strings".to_owned())
                })
                .collect::<Result<_, _>>()?;
            if command.is_empty() {
                return Err("spawn must not be empty".to_owned());
            }
            self.apply_action(Action::Spawn {
                command: command.clone(),
            })?;
            return Ok(json!({
                "action": "spawned",
                "spawned": true,
                "command": command,
                "matches": 0,
                "candidate_ids": [],
            }));
        }
        Err("run-or-raise needs `spawn` (array) or `spawn_sh` (string)".to_owned())
    }

    /// Resolves workspace-name/index and output filters into a numeric
    /// workspace id plus the set of workspace ids on the requested output.
    fn match_params(&self, params: &Value) -> Result<(Value, Option<BTreeSet<u64>>), String> {
        let mut resolved = params.clone();
        let output_workspaces = match params.get("output").and_then(Value::as_str) {
            Some(output) => Some(layout::workspace_ids_on_output(&self.compositor, output)?),
            None => None,
        };
        if let Some(target) = WorkspaceTarget::from_params(params)? {
            let workspace = layout::resolve_live_workspace(&self.compositor, &target)?;
            let object = resolved
                .as_object_mut()
                .ok_or_else(|| "matching parameters must be an object".to_owned())?;
            object.insert("workspace".to_owned(), json!(workspace.id));
        }
        Ok((resolved, output_workspaces))
    }

    /// All matches sorted by window id. Raising prefers the lowest-id focused
    /// match, then the lowest id, so multiple matches behave deterministically
    /// regardless of niri's listing order.
    fn matches_sorted(&self, params: &Value) -> Result<Vec<Window>, String> {
        let (params, output_workspaces) = self.match_params(params)?;
        let mut matched: Vec<Window> = self
            .windows()?
            .into_iter()
            .filter(|window| {
                Self::matches(
                    window,
                    &params,
                    output_workspaces.as_ref(),
                    self.marks.as_ref(),
                )
            })
            .collect();
        matched.sort_by_key(|window| window.id);
        Ok(matched)
    }

    fn find(&self, params: &Value) -> Result<(Option<Window>, Vec<u64>), String> {
        let matched = self.matches_sorted(params)?;
        let candidate_ids: Vec<u64> = matched.iter().map(|window| window.id).collect();
        let chosen = matched
            .iter()
            .find(|window| window.is_focused)
            .cloned()
            .or_else(|| matched.first().cloned());
        Ok((chosen, candidate_ids))
    }

    fn window_id(&self, params: &Value) -> Result<u64, String> {
        if let Some(id) = params
            .get("window")
            .or_else(|| params.get("id"))
            .and_then(Value::as_u64)
        {
            return Ok(id);
        }
        match self.compositor.send(Request::FocusedWindow)? {
            Response::FocusedWindow(Some(window)) => Ok(window.id),
            Response::FocusedWindow(None) => Err("no focused window".to_owned()),
            other => Err(format!("unexpected niri response: {other:?}")),
        }
    }

    /// Resolves the placement target. A plain id needs no query; name/index
    /// targets resolve to a stable id so indices on another output cannot
    /// silently win.
    fn workspace_reference(
        &self,
        target: &WorkspaceTarget,
    ) -> Result<(u64, Option<Workspace>), String> {
        if let Some(id) = target.id
            && target.name.is_none()
            && target.index.is_none()
            && target.output.is_none()
        {
            return Ok((id, None));
        }
        let workspace = layout::resolve_live_workspace(&self.compositor, target)?;
        Ok((workspace.id, Some(workspace)))
    }

    fn move_to_workspace(&self, params: &Value, follow: bool) -> Result<Value, String> {
        let target = WorkspaceTarget::from_params(params)?
            .ok_or_else(|| "needs `workspace`, `workspace_name` or `workspace_idx`".to_owned())?;
        let window = self.window_id(params)?;
        let (workspace_id, workspace) = self.workspace_reference(&target)?;
        let focus = follow || params.get("focus").and_then(Value::as_bool).unwrap_or(true);
        self.apply_action(Action::MoveWindowToWorkspace {
            window_id: Some(window),
            reference: WorkspaceReferenceArg::Id(workspace_id),
            focus,
        })?;
        Ok(json!({
            "action": "moved",
            "window": window,
            "workspace": workspace_id,
            "workspace_name": workspace
                .as_ref()
                .and_then(|workspace| workspace.name.clone()),
            "output": workspace
                .as_ref()
                .and_then(|workspace| workspace.output.clone()),
            "followed": focus,
        }))
    }

    fn move_to_output(&self, params: &Value) -> Result<Value, String> {
        let output = params
            .get("output")
            .and_then(Value::as_str)
            .ok_or_else(|| "windows.move-to-output needs an `output` name".to_owned())?;
        let output = layout::canonical_output(&self.compositor, output)?;
        let window = self.window_id(params)?;
        self.apply_action(Action::MoveWindowToMonitor {
            id: Some(window),
            output: output.clone(),
        })?;
        Ok(json!({ "action": "moved", "window": window, "output": output }))
    }

    /// Minimized windows from the tracker cache, or one live query when the
    /// cache is empty (no tracker running).
    ///
    /// Sorted by numeric id so the menu is stable regardless of niri's listing
    /// order or string sorting of the cache keys.
    fn minimized_windows(&self) -> Result<Vec<(u64, Value)>, String> {
        let cached = self
            .parking
            .as_ref()
            .map(ops::auto_windows)
            .unwrap_or_default();
        let mut windows: Vec<(u64, Value)> = if cached.is_empty() {
            ops::window_query(&self.compositor)?
                .into_iter()
                .filter(|window| window.is_minimized)
                .map(|window| {
                    let id = window.id;
                    let snapshot = serde_json::to_value(window)
                        .map_err(|err| format!("encode window: {err}"))?;
                    Ok((id, snapshot))
                })
                .collect::<Result<_, String>>()?
        } else {
            cached
                .into_iter()
                .filter(|(_, window)| {
                    window.get("is_minimized").and_then(Value::as_bool) == Some(true)
                })
                .filter_map(|(id, window)| id.parse::<u64>().ok().map(|id| (id, window)))
                .collect()
        };
        windows.sort_by_key(|(id, _)| *id);
        Ok(windows)
    }

    fn minimized_items(&self) -> Result<Vec<(u64, String)>, String> {
        Ok(self
            .minimized_windows()?
            .into_iter()
            .map(|(id, snapshot)| (id, stage::menu_line(id, Some(&snapshot))))
            .collect())
    }

    fn pick_minimized(&self, params: &Value) -> Result<Value, String> {
        let items = self.minimized_items()?;
        if items.is_empty() {
            // Nothing minimized: never start a menu process.
            return Ok(json!({
                "window": Value::Null,
                "picked": Value::Null,
                "restored": false,
                "cancelled": false,
                "count": 0,
            }));
        }
        let count = items.len();
        let Some(id) = stage::menu_pick(params, "Minimized windows", &items)? else {
            return Ok(json!({
                "window": Value::Null,
                "picked": Value::Null,
                "restored": false,
                "cancelled": true,
                "count": count,
            }));
        };
        if !items.iter().any(|(candidate, _)| *candidate == id) {
            return Err(format!("menu selected window {id}, which is not minimized"));
        }
        // Unminimize rather than toggle: a stale cache entry must never
        // minimize an already-visible window.
        self.apply_action(Action::UnminimizeWindow { id: Some(id) })?;
        if let Some(minimized) = &self.minimized {
            minimized.remove(id);
        }
        self.prune_restored_records(id);
        Ok(json!({
            "window": id,
            "picked": id,
            "restored": true,
            "cancelled": false,
            "count": count,
        }))
    }

    /// The stage context when a parking lot is shared.
    fn stage_context(&self) -> Option<stage::Stage> {
        self.parking
            .as_ref()
            .map(|parking| stage::Stage::new(parking.clone(), self.compositor.clone()))
    }

    /// One entry per hidden window, sorted by id and deduplicated.
    ///
    /// Staged windows win over minimized ones: staging minimizes the window,
    /// so it usually shows up in both sources, and only the stage lot knows how
    /// to restore it without leaking its record.
    fn hidden_entries(&self) -> Result<Vec<(u64, HiddenSource, String)>, String> {
        let stage = self.stage_context();
        let mut entries: BTreeMap<u64, (HiddenSource, String)> = BTreeMap::new();
        if let (Some(parking), Some(stage)) = (&self.parking, &stage) {
            let lot = parking.lot(stage::STAGE_LOT);
            for id in stage.staged_ids() {
                let snapshot = lot.get(&format!("window:{id}"));
                entries.insert(
                    id,
                    (
                        HiddenSource::Stage,
                        stage::menu_line_prefixed(id, "stage", snapshot),
                    ),
                );
            }
        }
        for (id, snapshot) in self.minimized_windows()? {
            entries.entry(id).or_insert_with(|| {
                (
                    HiddenSource::Minimized,
                    stage::menu_line_prefixed(id, "min", Some(&snapshot)),
                )
            });
        }
        Ok(entries
            .into_iter()
            .map(|(id, (source, line))| (id, source, line))
            .collect())
    }

    /// Unified picker over staged and minimized windows.
    fn pick_hidden(&self, params: &Value) -> Result<Value, String> {
        let entries = self.hidden_entries()?;
        if entries.is_empty() {
            // Nothing hidden: never start a menu process.
            return Ok(json!({ "restored": false, "entries": 0 }));
        }
        let count = entries.len();
        let items: Vec<(u64, String)> = entries
            .iter()
            .map(|(id, _, line)| (*id, line.clone()))
            .collect();
        let Some(id) = stage::menu_pick(params, "Hidden windows", &items)? else {
            return Ok(json!({
                "restored": false,
                "entries": count,
                "cancelled": true,
                "window": Value::Null,
                "picked": Value::Null,
            }));
        };
        let Some((_, source, _)) = entries.iter().find(|entry| entry.0 == id) else {
            return Err(format!("menu selected window {id}, which is not hidden"));
        };
        let restored = match source {
            HiddenSource::Stage => {
                let stage = self
                    .stage_context()
                    .ok_or_else(|| format!("cannot restore staged window {id}: no stage lot"))?;
                let value = stage.activate(&json!({ "window": id }))?;
                value["activated"].as_bool().unwrap_or(false)
            }
            HiddenSource::Minimized => {
                // Unminimize rather than toggle: a stale cache entry must
                // never minimize an already-visible window.
                self.apply_action(Action::UnminimizeWindow { id: Some(id) })?;
                true
            }
        };
        if restored {
            if let Some(minimized) = &self.minimized {
                minimized.remove(id);
            }
            self.prune_restored_records(id);
        }
        Ok(json!({
            "restored": restored,
            "entries": count,
            "cancelled": false,
            "window": id,
            "picked": id,
            "source": source.as_str(),
        }))
    }

    fn restore_last_minimized(&self) -> Result<Value, String> {
        let Some(minimized) = &self.minimized else {
            return Ok(json!({ "window": Value::Null, "restored": false, "remaining": 0 }));
        };
        let Some(id) = minimized.last() else {
            // An empty stack is a clean no-op, not an error.
            return Ok(json!({ "window": Value::Null, "restored": false, "remaining": 0 }));
        };
        // Keep the entry until niri accepted the restore: a failed request
        // must not silently lose the window from the stack.
        //
        // Unminimize rather than toggle: a stale entry must never minimize an
        // already-restored window.
        self.apply_action(Action::UnminimizeWindow { id: Some(id) })
            .map_err(|err| format!("cannot restore window {id}: {err}"))?;
        minimized.remove(id);
        self.prune_restored_records(id);
        Ok(json!({ "window": id, "restored": true, "remaining": minimized.len() }))
    }

    /// Drops parking records that still point at a window that was restored.
    ///
    /// One window can be recorded in several lots at once (staged, a
    /// scratchpad slot, parked); restoring it through the minimized stack
    /// leaves the other records listing it as parked. Cleanup failures are
    /// logged, never turned into a failed restore.
    fn prune_restored_records(&self, id: u64) {
        let Some(parking) = &self.parking else { return };
        if let Err(error) = crate::prune_window_records(parking, id) {
            eprintln!("loom-companion: cannot prune records of restored window {id}: {error}");
        }
    }
}

impl Windows {
    fn cwd(&self, params: &Value) -> Result<Value, String> {
        let id = params.get("window").and_then(Value::as_u64);
        let window = self
            .windows()?
            .into_iter()
            .find(|window| match id {
                Some(id) => window.id == id,
                None => window.is_focused,
            })
            .ok_or_else(|| match id {
                Some(id) => format!("window {id} is not mapped"),
                None => "no focused window".to_owned(),
            })?;
        let pid = window
            .pid
            .ok_or_else(|| format!("window {} has no known pid", window.id))?;
        let cwd = std::fs::read_link(format!("/proc/{pid}/cwd"))
            .map_err(|err| format!("cannot read the working directory of pid {pid}: {err}"))?;
        Ok(json!({
            "window": window.id,
            "pid": pid,
            "cwd": cwd.to_string_lossy(),
        }))
    }
}

/// Windows that entered the minimized state, most recent last.
///
/// The daemon's niri event tracker feeds it and
/// `windows.restore-last-minimized` pops it; clones share one stack, so events
/// and the action see the same order.
#[derive(Clone, Default)]
pub struct Minimized {
    ids: Arc<Mutex<Vec<u64>>>,
}

impl Minimized {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<u64>> {
        self.ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Applies one niri event to the stack.
    ///
    /// Entering the minimized state puts the window on top, leaving it or
    /// closing it removes it, and a reconnect snapshot prunes ids that are no
    /// longer open minimized windows.
    pub fn observe(&self, event: &Event) {
        match event {
            Event::WindowMinimizedChanged { id, is_minimized } => {
                if *is_minimized {
                    let mut ids = self.lock();
                    ids.retain(|known| known != id);
                    ids.push(*id);
                } else {
                    self.lock().retain(|known| known != id);
                }
            }
            Event::WindowClosed { id } => self.lock().retain(|known| known != id),
            Event::WindowsChanged { windows } => {
                let live: BTreeSet<u64> = windows
                    .iter()
                    .filter(|window| window.is_minimized)
                    .map(|window| window.id)
                    .collect();
                self.lock().retain(|id| live.contains(id));
            }
            _ => {}
        }
    }

    /// Ids from the oldest to the most recently minimized.
    pub fn ids(&self) -> Vec<u64> {
        self.lock().clone()
    }

    fn len(&self) -> usize {
        self.lock().len()
    }

    fn last(&self) -> Option<u64> {
        self.lock().last().copied()
    }

    fn remove(&self, id: u64) {
        self.lock().retain(|known| *known != id);
    }
}

impl Context for Windows {
    fn namespace(&self) -> &'static str {
        "windows"
    }

    fn actions(&self) -> Vec<ActionInfo> {
        let matchers = || {
            [
                ParamInfo::string("app_id", false, "case-insensitive app-id substring"),
                ParamInfo::string("title", false, "case-insensitive title substring"),
                ParamInfo::integer("workspace", false, "workspace id"),
                ParamInfo::string("workspace_name", false, "workspace name"),
                ParamInfo::integer("workspace_idx", false, "per-output workspace index"),
                ParamInfo::string("output", false, "output name"),
                ParamInfo::string("mark", false, "exact window mark"),
            ]
        };
        let mut run_or_raise = matchers().to_vec();
        run_or_raise.push(ParamInfo::array(
            "spawn",
            false,
            "command to spawn when no match",
        ));
        run_or_raise.push(ParamInfo::string(
            "spawn_sh",
            false,
            "shell command to spawn when no match",
        ));

        let mut find = matchers().to_vec();
        find.retain(|param| param.name != "workspace" && param.name != "output");
        find.push(ParamInfo::integer("workspace", false, "workspace id"));
        find.push(ParamInfo::string("output", false, "output name"));

        let mut move_to_workspace = vec![
            ParamInfo::integer("window", false, "window id, defaults to the focused window"),
            ParamInfo::string(
                "workspace",
                false,
                "workspace id as a number, name, or `name:INDEX`",
            ),
            ParamInfo::string("workspace_name", false, "workspace name"),
            ParamInfo::integer("workspace_idx", false, "per-output workspace index"),
        ];
        move_to_workspace.push(ParamInfo::boolean(
            "focus",
            false,
            "focus the target workspace (follow always does)",
        ));

        let target = || {
            [
                ParamInfo::integer("window", false, "window id, defaults to the focused window"),
                ParamInfo::string("output", true, "output name"),
            ]
        };

        let mut actions = vec![
            ActionInfo::new(
                "run-or-raise",
                "Focus a matching window or spawn `spawn`/`spawn_sh`",
            )
            .with_params(run_or_raise)
            .with_permissions(&["niri", "shell"]),
            ActionInfo::new(
                "singleton",
                "Alias of run-or-raise for single-instance apps",
            )
            .with_params(matchers())
            .with_permissions(&["niri", "shell"]),
            ActionInfo::new(
                "find",
                "Return matching windows without acting; supports `workspace_name`, \
                 `workspace_idx` and `output`",
            )
            .with_params(find)
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "move-to-workspace",
                "Move `window` (or the focused window) to a workspace id, name or index",
            )
            .with_params(move_to_workspace)
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "follow-to-workspace",
                "Move a window and focus its target workspace",
            )
            .with_params([
                ParamInfo::integer("window", false, "window id, defaults to the focused window"),
                ParamInfo::string("workspace", false, "workspace id, name or `name:INDEX`"),
                ParamInfo::string("workspace_name", false, "workspace name"),
                ParamInfo::integer("workspace_idx", false, "per-output workspace index"),
            ])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "move-to-output",
                "Move `window` (or the focused window) to output `output`",
            )
            .with_params(target())
            .with_permissions(&["niri"]),
            ActionInfo::new("focus-output", "Focus output `output`")
                .with_params([ParamInfo::string("output", true, "output name")])
                .with_permissions(&["niri"]),
            ActionInfo::new(
                "toggle-sticky",
                "Toggle niri's native sticky flag on `window` (or the focused window)",
            )
            .with_params([ParamInfo::integer(
                "window",
                false,
                "window id, defaults to the focused window",
            )])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "set-sticky",
                "Set the native sticky flag on a window to `sticky`; no action when unchanged",
            )
            .with_params([
                ParamInfo::integer("window", false, "window id, defaults to the focused window"),
                ParamInfo::boolean("sticky", true, "desired sticky state"),
            ])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "cwd",
                "Working directory of `window` (or the focused window), read from /proc",
            )
            .with_params([ParamInfo::integer(
                "window",
                false,
                "window id, defaults to the focused window",
            )])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "list-sticky",
                "List windows with the native sticky flag in numeric id order",
            )
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "pick-minimized",
                "Pick a minimized window from a menu and restore it",
            )
            .with_params([
                ParamInfo::string(
                    "menu",
                    false,
                    "menu command; defaults to `vicinae dmenu`, then `fzf`, then a numbered stdin prompt",
                ),
                ParamInfo::integer(
                    "timeout_ms",
                    false,
                    "bound for the menu command in milliseconds",
                ),
            ])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "pick-hidden",
                "Pick a hidden window (staged or minimized) from a menu and restore it",
            )
            .with_params([
                ParamInfo::string(
                    "menu",
                    false,
                    "menu command; defaults to `vicinae dmenu`, then `fzf`, then a numbered stdin prompt",
                ),
                ParamInfo::integer(
                    "timeout_ms",
                    false,
                    "bound for the menu command in milliseconds",
                ),
            ])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "restore-last-minimized",
                "Restore the most recently minimized window",
            )
            .with_permissions(&["niri"]),
        ];
        if !self.compositor.is_available() {
            actions
                .iter_mut()
                .for_each(|action| action.available = false);
        } else if !self.supports_sticky() {
            for action in &mut actions {
                if matches!(
                    action.name.as_str(),
                    "toggle-sticky" | "set-sticky" | "list-sticky"
                ) {
                    action.available = false;
                }
            }
        }
        actions
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        if matches!(action, "toggle-sticky" | "set-sticky" | "list-sticky")
            && !self.supports_sticky()
        {
            return Err("compositor does not support native sticky windows".to_owned());
        }
        match action {
            "find" => {
                let matched = self.matches_sorted(params)?;
                let count = matched.len();
                let matched: Vec<Value> = matched
                    .into_iter()
                    .map(|window| {
                        json!({
                            "id": window.id,
                            "title": window.title,
                            "app_id": window.app_id,
                            "workspace_id": window.workspace_id,
                            "is_focused": window.is_focused,
                            "is_sticky": window.is_sticky,
                            "mark": self.marks.as_ref().and_then(|marks| marks.mark_of(window.id)),
                        })
                    })
                    .collect();
                Ok(json!({ "windows": matched, "count": count }))
            }
            "run-or-raise" | "singleton" => {
                let (found, candidate_ids) = self.find(params)?;
                if let Some(window) = found {
                    let was_focused = window.is_focused;
                    // Raising an already-focused window is a no-op so repeated
                    // calls cannot spam niri with redundant FocusWindow actions.
                    if !was_focused {
                        self.apply_action(Action::FocusWindow { id: window.id })?;
                    }
                    return Ok(json!({
                        "action": "raised",
                        "raised": window.id,
                        "title": window.title,
                        "app_id": window.app_id,
                        "workspace_id": window.workspace_id,
                        "was_focused": was_focused,
                        "already_focused": was_focused,
                        "matches": candidate_ids.len(),
                        "candidate_ids": candidate_ids,
                    }));
                }
                self.spawn(params)
            }
            "move-to-workspace" => self.move_to_workspace(params, false),
            "follow-to-workspace" => self.move_to_workspace(params, true),
            "move-to-output" => self.move_to_output(params),
            "toggle-sticky" => self.toggle_sticky(params),
            "set-sticky" => self.set_sticky(params),
            "cwd" => self.cwd(params),
            "list-sticky" => self.list_sticky(),
            "pick-minimized" => self.pick_minimized(params),
            "pick-hidden" => self.pick_hidden(params),
            "restore-last-minimized" => self.restore_last_minimized(),
            "focus-output" => {
                let output = params
                    .get("output")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "windows.focus-output needs an `output` name".to_owned())?;
                let output = layout::canonical_output(&self.compositor, output)?;
                self.apply_action(Action::FocusMonitor {
                    output: output.clone(),
                })?;
                Ok(json!({ "action": "focused", "output": output }))
            }
            other => Err(format!("unknown action `windows.{other}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    use companion_core::AUTO_WINDOWS;
    use serde_json::json;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-companion-windows-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn window_json(id: u64, app_id: &str, focused: bool) -> serde_json::Value {
        json!({
            "id": id,
            "title": format!("{app_id} window"),
            "app_id": app_id,
            "pid": 1,
            "workspace_id": 1,
            "is_focused": focused,
            "is_floating": false,
            "is_sticky": false,
            "is_urgent": false,
            "is_minimized": false,
            "layout": {
                "pos_in_scrolling_layout": [1, 1],
                "tile_size": [100.0, 100.0],
                "window_size": [100, 100],
                "tile_pos_in_workspace_view": [0.0, 0.0],
                "window_offset_in_tile": [0.0, 0.0]
            },
            "focus_timestamp": null
        })
    }

    /// Accepts the `Windows` query plus `actions` one-request actions and
    /// records every request.
    fn fake_niri(
        path: &PathBuf,
        windows: Vec<serde_json::Value>,
        actions: usize,
    ) -> std::thread::JoinHandle<Vec<Request>> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let mut requests = Vec::new();
            for step in 0..=actions {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let request: Request = serde_json::from_str(line.trim()).unwrap();
                let response = if step == 0 {
                    json!({ "Ok": { "Windows": windows } })
                } else {
                    json!({ "Ok": "Handled" })
                };
                requests.push(request);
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

    #[test]
    fn raises_an_existing_window() {
        let dir = temp_dir("raise");
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, vec![window_json(10, "firefox", false)], 1);
        let windows = Windows::new(Compositor::at(&socket));
        let result = windows
            .call(
                "run-or-raise",
                &json!({ "app_id": "fire", "spawn": ["firefox"] }),
            )
            .unwrap();
        assert_eq!(result["raised"], 10);

        let requests = server.join().unwrap();
        assert!(matches!(requests[0], Request::Windows));
        assert!(matches!(
            requests[1],
            Request::Action(Action::FocusWindow { id: 10 })
        ));
    }

    #[test]
    fn spawns_when_no_window_matches() {
        let dir = temp_dir("spawn");
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, vec![], 1);
        let windows = Windows::new(Compositor::at(&socket));
        let result = windows
            .call(
                "singleton",
                &json!({ "app_id": "firefox", "spawn": ["firefox", "--new-window"] }),
            )
            .unwrap();
        assert_eq!(result["spawned"], true);
        assert_eq!(result["action"], "spawned");
        assert_eq!(result["matches"], 0);
        assert_eq!(result["candidate_ids"], json!([]));

        let requests = server.join().unwrap();
        assert!(matches!(
            &requests[1],
            Request::Action(Action::Spawn { command })
                if command.iter().map(String::as_str).eq(["firefox", "--new-window"])
        ));
    }

    #[test]
    fn find_returns_matches_without_acting() {
        let dir = temp_dir("find");
        let socket = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let response = json!({ "Ok": { "Windows": [window_json(10, "firefox", true)] } });
            let mut stream = stream;
            stream
                .write_all(serde_json::to_string(&response).unwrap().as_bytes())
                .unwrap();
            stream.write_all(b"\n").unwrap();
            stream.flush().unwrap();
        });
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows.call("find", &json!({ "title": "FIRE" })).unwrap();
        assert_eq!(value["windows"][0]["id"], 10);
        assert_eq!(value["count"], 1);
        server.join().unwrap();
    }

    #[test]
    fn multiple_matches_pick_the_focused_window_and_report_candidates() {
        let dir = temp_dir("multi-focused");
        let socket = dir.join("niri.sock");
        // Deliberately unordered niri output; 11 is focused but not the first.
        let server = fake_niri(
            &socket,
            vec![
                window_json(12, "firefox", false),
                window_json(10, "firefox", false),
                window_json(11, "firefox", true),
            ],
            0,
        );
        let windows = Windows::new(Compositor::at(&socket));
        let result = windows
            .call(
                "run-or-raise",
                &json!({ "app_id": "fire", "spawn": ["firefox"] }),
            )
            .unwrap();
        assert_eq!(result["action"], "raised");
        assert_eq!(result["raised"], 11);
        assert_eq!(result["was_focused"], true);
        assert_eq!(result["already_focused"], true);
        assert_eq!(result["matches"], 3);
        assert_eq!(result["candidate_ids"], json!([10, 11, 12]));

        // A focused match is not refocused: only the Windows query was sent.
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(matches!(requests[0], Request::Windows));
    }

    #[test]
    fn multiple_matches_without_focus_pick_the_lowest_id() {
        let dir = temp_dir("multi-unfocused");
        let socket = dir.join("niri.sock");
        let server = fake_niri(
            &socket,
            vec![
                window_json(12, "firefox", false),
                window_json(10, "firefox", false),
                window_json(11, "firefox", false),
            ],
            1,
        );
        let windows = Windows::new(Compositor::at(&socket));
        let result = windows
            .call(
                "singleton",
                &json!({ "app_id": "firefox", "spawn_sh": "firefox" }),
            )
            .unwrap();
        assert_eq!(result["raised"], 10);
        assert_eq!(result["was_focused"], false);
        assert_eq!(result["matches"], 3);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[1],
            Request::Action(Action::FocusWindow { id: 10 })
        ));
    }

    fn workspace_json(
        id: u64,
        idx: u8,
        name: &str,
        output: &str,
        focused: bool,
    ) -> serde_json::Value {
        json!({
            "id": id,
            "idx": idx,
            "name": name,
            "output": output,
            "is_urgent": false,
            "is_active": focused,
            "is_focused": focused,
            "active_window_id": null,
            "is_hidden": false
        })
    }

    fn output_json(name: &str) -> serde_json::Value {
        json!({
            "name": name,
            "make": "test",
            "model": "test",
            "serial": null,
            "physical_size": null,
            "modes": [],
            "current_mode": null,
            "is_custom_mode": false,
            "vrr_supported": false,
            "vrr_enabled": false,
            "logical": null,
            "max_bpc": null
        })
    }

    /// Accepts one connection per response, recording the request each time.
    fn fake_sequence(
        path: &PathBuf,
        responses: Vec<serde_json::Value>,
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

    #[test]
    fn moves_window_to_workspace_by_name_and_reports_metadata() {
        let dir = temp_dir("move-name");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                json!({ "Ok": { "Workspaces": [
                    workspace_json(1, 1, "dev", "eDP-1", true),
                    workspace_json(2, 2, "Web", "HDMI-1", false),
                ] } }),
                json!({ "Ok": "Handled" }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let result = windows
            .call(
                "move-to-workspace",
                &json!({ "window": 10, "workspace_name": "web" }),
            )
            .unwrap();
        assert_eq!(result["action"], "moved");
        assert_eq!(result["window"], 10);
        assert_eq!(result["workspace"], 2);
        assert_eq!(result["workspace_name"], "Web");
        assert_eq!(result["output"], "HDMI-1");
        assert_eq!(result["followed"], true);

        let requests = server.join().unwrap();
        assert!(matches!(requests[0], Request::Workspaces));
        assert!(matches!(
            requests[1],
            Request::Action(Action::MoveWindowToWorkspace {
                window_id: Some(10),
                reference: WorkspaceReferenceArg::Id(2),
                focus: true,
            })
        ));
    }

    #[test]
    fn follow_to_workspace_by_index_forces_focus() {
        let dir = temp_dir("follow-index");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                json!({ "Ok": { "Workspaces": [
                    workspace_json(1, 1, "dev", "eDP-1", true),
                    workspace_json(3, 2, "notes", "HDMI-1", false),
                ] } }),
                json!({ "Ok": "Handled" }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let result = windows
            .call(
                "follow-to-workspace",
                &json!({ "window": 10, "workspace_idx": 2, "focus": false }),
            )
            .unwrap();
        assert_eq!(result["workspace"], 3);
        assert_eq!(result["followed"], true);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[1],
            Request::Action(Action::MoveWindowToWorkspace {
                window_id: Some(10),
                reference: WorkspaceReferenceArg::Id(3),
                focus: true,
            })
        ));
    }

    #[test]
    fn moves_window_to_a_named_output() {
        let dir = temp_dir("move-output");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                json!({ "Ok": { "Outputs": {
                    "eDP-1": output_json("eDP-1"),
                    "HDMI-1": output_json("HDMI-1"),
                } } }),
                json!({ "Ok": "Handled" }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let result = windows
            .call(
                "move-to-output",
                &json!({ "window": 10, "output": "hdmi-1" }),
            )
            .unwrap();
        assert_eq!(result["output"], "HDMI-1");

        let requests = server.join().unwrap();
        assert!(matches!(requests[0], Request::Outputs));
        assert!(matches!(
            requests[1],
            Request::Action(Action::MoveWindowToMonitor {
                id: Some(10),
                ref output,
            }) if output == "HDMI-1"
        ));
    }

    #[test]
    fn find_matches_and_reports_window_marks() {
        let dir = temp_dir("find-mark");
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, vec![window_json(10, "firefox", false)], 0);
        let marks = crate::Marks::load(dir.join("marks.json"), Compositor::at(&socket)).unwrap();
        marks
            .call("set", &json!({ "window": 10, "mark": "browser" }))
            .unwrap();
        let windows = Windows::new(Compositor::at(&socket)).with_marks(marks);
        let found = windows.call("find", &json!({ "mark": "browser" })).unwrap();
        assert_eq!(found["count"], 1);
        assert_eq!(found["windows"][0]["mark"], "browser");
        server.join().unwrap();

        let dir = temp_dir("find-mark-miss");
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, vec![window_json(10, "firefox", false)], 0);
        let windows = Windows::new(Compositor::at(&socket));
        let found = windows.call("find", &json!({ "mark": "browser" })).unwrap();
        assert_eq!(found["count"], 0);
        server.join().unwrap();
    }

    #[test]
    fn find_matches_by_workspace_name() {
        let dir = temp_dir("find-workspace");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                json!({ "Ok": { "Workspaces": [
                    workspace_json(1, 1, "dev", "eDP-1", true),
                    workspace_json(2, 2, "Web", "HDMI-1", false),
                ] } }),
                json!({ "Ok": { "Windows": [
                    window_json(10, "firefox", false),
                    { "id": 11, "title": "web window", "app_id": "firefox", "pid": 1,
                      "workspace_id": 2, "is_focused": false, "is_floating": false,
                      "is_sticky": false, "is_urgent": false, "is_minimized": false,
                      "layout": { "pos_in_scrolling_layout": [1, 1], "tile_size": [100.0, 100.0],
                        "window_size": [100, 100], "tile_pos_in_workspace_view": [0.0, 0.0],
                        "window_offset_in_tile": [0.0, 0.0] }, "focus_timestamp": null },
                ] } }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows
            .call("find", &json!({ "workspace_name": "web" }))
            .unwrap();
        assert_eq!(value["count"], 1);
        assert_eq!(value["windows"][0]["id"], 11);
        server.join().unwrap();
    }

    #[test]
    fn find_filters_by_output() {
        let dir = temp_dir("find-output");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                json!({ "Ok": { "Workspaces": [
                    workspace_json(1, 1, "dev", "eDP-1", true),
                    workspace_json(2, 2, "Web", "HDMI-1", false),
                ] } }),
                json!({ "Ok": { "Windows": [
                    window_json(10, "firefox", false),
                    { "id": 11, "title": "web window", "app_id": "firefox", "pid": 1,
                      "workspace_id": 2, "is_focused": false, "is_floating": false,
                      "is_sticky": false, "is_urgent": false, "is_minimized": false,
                      "layout": { "pos_in_scrolling_layout": [1, 1], "tile_size": [100.0, 100.0],
                        "window_size": [100, 100], "tile_pos_in_workspace_view": [0.0, 0.0],
                        "window_offset_in_tile": [0.0, 0.0] }, "focus_timestamp": null },
                ] } }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows
            .call("find", &json!({ "output": "HDMI-1" }))
            .unwrap();
        assert_eq!(value["count"], 1);
        assert_eq!(value["windows"][0]["id"], 11);
        server.join().unwrap();
    }

    fn sticky_capabilities() -> serde_json::Value {
        json!({ "Ok": { "Capabilities": { "sticky": true } } })
    }

    fn sticky_window_json(id: u64, app_id: &str, focused: bool, sticky: bool) -> serde_json::Value {
        let mut window = window_json(id, app_id, focused);
        window["is_sticky"] = json!(sticky);
        window
    }

    #[test]
    fn toggles_the_native_sticky_flag_and_reports_the_new_state() {
        let dir = temp_dir("sticky-toggle");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                sticky_capabilities(),
                json!({ "Ok": { "Windows": [sticky_window_json(10, "firefox", true, false)] } }),
                json!({ "Ok": "Handled" }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows.call("toggle-sticky", &json!({})).unwrap();
        assert_eq!(value["window"], 10);
        assert_eq!(value["previous"], false);
        assert_eq!(value["sticky"], true);

        let requests = server.join().unwrap();
        assert!(matches!(requests[0], Request::Capabilities));
        assert!(matches!(requests[1], Request::Windows));
        assert!(matches!(
            requests[2],
            Request::Action(Action::ToggleWindowSticky { id: Some(10) })
        ));
    }

    #[test]
    fn set_sticky_skips_the_action_when_the_state_already_matches() {
        let dir = temp_dir("sticky-idempotent");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                sticky_capabilities(),
                json!({ "Ok": { "Windows": [sticky_window_json(10, "firefox", true, true)] } }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows
            .call("set-sticky", &json!({ "window": 10, "sticky": true }))
            .unwrap();
        assert_eq!(value["changed"], false);
        assert_eq!(value["sticky"], true);

        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(matches!(requests[1], Request::Windows));
    }

    #[test]
    fn set_sticky_toggles_only_when_the_target_differs() {
        let dir = temp_dir("sticky-set");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                sticky_capabilities(),
                json!({ "Ok": { "Windows": [sticky_window_json(10, "firefox", false, false)] } }),
                json!({ "Ok": "Handled" }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows
            .call("set-sticky", &json!({ "window": 10, "sticky": true }))
            .unwrap();
        assert_eq!(value["changed"], true);
        assert_eq!(value["sticky"], true);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[2],
            Request::Action(Action::ToggleWindowSticky { id: Some(10) })
        ));
    }

    #[test]
    fn reports_the_focused_window_working_directory() {
        let dir = temp_dir("cwd");
        let socket = dir.join("niri.sock");
        let pid = std::process::id() as i32;
        let server = fake_sequence(
            &socket,
            vec![json!({ "Ok": { "Windows": [{
                "id": 10,
                "title": "shell",
                "app_id": "Alacritty",
                "pid": pid,
                "workspace_id": 1,
                "is_focused": true,
                "is_floating": false,
                "is_sticky": false,
                "is_urgent": false,
                "is_minimized": false,
                "layout": {
                    "pos_in_scrolling_layout": [1, 1],
                    "tile_size": [100.0, 100.0],
                    "window_size": [100, 100],
                    "tile_pos_in_workspace_view": [0.0, 0.0],
                    "window_offset_in_tile": [0.0, 0.0]
                },
                "focus_timestamp": null
            }] } })],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows.call("cwd", &Value::Null).unwrap();
        assert_eq!(value["window"], 10);
        assert_eq!(value["pid"], pid);
        assert!(std::path::Path::new(value["cwd"].as_str().unwrap()).is_dir());
        server.join().unwrap();
    }

    #[test]
    fn lists_sticky_windows_in_id_order() {
        let dir = temp_dir("sticky-list");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                sticky_capabilities(),
                json!({ "Ok": { "Windows": [
                    sticky_window_json(12, "a", false, true),
                    sticky_window_json(10, "b", true, true),
                    sticky_window_json(11, "c", false, false),
                ] } }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let value = windows.call("list-sticky", &Value::Null).unwrap();
        assert_eq!(value["count"], 2);
        assert_eq!(value["windows"][0]["id"], 10);
        assert_eq!(value["windows"][1]["id"], 12);
        server.join().unwrap();
    }

    #[test]
    fn sticky_verbs_require_the_native_capability() {
        let dir = temp_dir("sticky-capability");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![json!({ "Ok": { "Capabilities": { "sticky": false } } })],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let err = windows
            .call("set-sticky", &json!({ "window": 10, "sticky": true }))
            .unwrap_err();
        assert!(err.contains("native sticky"), "{err}");
        server.join().unwrap();
    }

    fn cache_window(id: u64, app_id: &str, minimized: bool) -> serde_json::Value {
        let mut window = window_json(id, app_id, false);
        window["is_minimized"] = json!(minimized);
        window
    }

    fn seed_cache(parking: &Parking, windows: Vec<serde_json::Value>) {
        parking
            .replace_lot(
                AUTO_WINDOWS,
                windows
                    .into_iter()
                    .map(|window| (window["id"].as_u64().unwrap().to_string(), window))
                    .collect(),
            )
            .unwrap();
    }

    /// Records `id` in the lots a minimized window can be parked in: a stale
    /// stage entry and a scratchpad slot.
    fn seed_stale_records(parking: &Parking, id: u64) {
        parking
            .replace_lot(
                crate::STAGE_LOT,
                [(
                    format!("window:{id}"),
                    json!({ "title": "stale stage entry" }),
                )]
                .into_iter()
                .collect(),
            )
            .unwrap();
        parking
            .replace_lot(
                crate::SCRATCHPAD_LOT,
                [("term".to_owned(), json!({ "window": id }))]
                    .into_iter()
                    .collect(),
            )
            .unwrap();
    }

    #[test]
    fn pick_minimized_restores_the_window_selected_by_the_menu() {
        let dir = temp_dir("pick-minimized");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        // Deliberately out of numeric order: the picker sorts by id.
        seed_cache(
            &parking,
            vec![
                cache_window(12, "editor", true),
                cache_window(10, "firefox", false),
                cache_window(11, "foot", true),
            ],
        );
        seed_stale_records(&parking, 11);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, vec![json!({ "Ok": "Handled" })]);
        let windows = Windows::new(Compositor::at(&socket)).with_parking(parking.clone());

        let captured = dir.join("menu-input");
        // The scripted menu records its input and returns the first entry.
        let menu = format!("tee {} | sed -n 1p", captured.display());
        let picked = windows
            .call("pick-minimized", &json!({ "menu": menu }))
            .unwrap();

        assert_eq!(picked["picked"], 11);
        assert_eq!(picked["restored"], true);
        assert_eq!(picked["count"], 2);
        let input = std::fs::read_to_string(&captured).unwrap();
        assert!(input.contains("11\tfoot window [foot]"), "{input}");
        assert!(input.contains("12\teditor window [editor]"), "{input}");
        assert!(!input.contains("10\t"), "{input}");
        assert!(
            parking.lot(crate::STAGE_LOT).is_empty(),
            "a restored window must not stay staged"
        );
        assert!(parking.lot(crate::SCRATCHPAD_LOT).is_empty());

        let requests = server.join().unwrap();
        // Unminimize, never toggle: a stale cache entry must not minimize a
        // window that is already visible.
        assert!(matches!(
            requests[0],
            Request::Action(Action::UnminimizeWindow { id: Some(11) })
        ));
    }

    #[test]
    fn pick_minimized_with_no_minimized_windows_does_not_run_the_menu() {
        let dir = temp_dir("pick-minimized-empty");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed_cache(&parking, vec![cache_window(10, "firefox", false)]);
        let marker = dir.join("menu-ran");
        // No niri socket: the populated cache answers the whole list.
        let windows = Windows::new(Compositor::at(dir.join("unused.sock"))).with_parking(parking);
        let picked = windows
            .call(
                "pick-minimized",
                &json!({ "menu": format!("touch {}", marker.display()) }),
            )
            .unwrap();
        assert_eq!(picked["count"], 0);
        assert_eq!(picked["restored"], false);
        assert!(
            !marker.exists(),
            "the menu must not run with no minimized windows"
        );
    }

    #[test]
    fn pick_minimized_queries_niri_when_no_tracker_cache_exists() {
        let dir = temp_dir("pick-minimized-live");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![
                json!({ "Ok": { "Windows": [
                    cache_window(10, "firefox", false),
                    cache_window(11, "foot", true),
                ] } }),
                json!({ "Ok": "Handled" }),
            ],
        );
        let windows = Windows::new(Compositor::at(&socket));
        let picked = windows
            .call("pick-minimized", &json!({ "menu": "sed -n 1p" }))
            .unwrap();
        assert_eq!(picked["picked"], 11);

        let requests = server.join().unwrap();
        assert!(matches!(requests[0], Request::Windows));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(11) })
        ));
    }

    #[test]
    fn pick_hidden_activates_a_staged_entry_and_lists_it_once() {
        let dir = temp_dir("pick-hidden-stage");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        parking
            .replace_lot(
                crate::STAGE_LOT,
                [(
                    "window:11".to_owned(),
                    json!({ "id": 11, "title": "notes", "app_id": "editor" }),
                )]
                .into_iter()
                .collect(),
            )
            .unwrap();
        // 11 is staged and minimized at once: the picker must list it once, as
        // a stage entry.
        seed_cache(&parking, vec![cache_window(11, "editor", true)]);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, vec![json!({ "Ok": "Handled" })]);
        let windows = Windows::new(Compositor::at(&socket)).with_parking(parking.clone());

        let captured = dir.join("menu-input");
        let menu = format!("tee {} | sed -n 1p", captured.display());
        let picked = windows
            .call("pick-hidden", &json!({ "menu": menu }))
            .unwrap();

        assert_eq!(picked["window"], 11);
        assert_eq!(picked["picked"], 11);
        assert_eq!(picked["source"], "stage");
        assert_eq!(picked["restored"], true);
        assert_eq!(picked["entries"], 1);
        let input = std::fs::read_to_string(&captured).unwrap();
        assert_eq!(input.matches("11\t").count(), 1, "{input}");
        assert!(input.contains("stage: notes [editor]"), "{input}");
        assert!(!input.contains("min:"), "{input}");
        assert!(parking.lot(crate::STAGE_LOT).is_empty());

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::UnminimizeWindow { id: Some(11) })
        ));
    }

    #[test]
    fn pick_hidden_unminimizes_a_minimized_entry() {
        let dir = temp_dir("pick-hidden-minimized");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed_cache(
            &parking,
            vec![
                cache_window(10, "firefox", false),
                cache_window(12, "editor", true),
            ],
        );
        let minimized = Minimized::new();
        minimized.observe(&minimize(12));
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, vec![json!({ "Ok": "Handled" })]);
        let windows = Windows::new(Compositor::at(&socket))
            .with_parking(parking.clone())
            .with_minimized(minimized.clone());

        let captured = dir.join("menu-input");
        let menu = format!("tee {} | sed -n 1p", captured.display());
        let picked = windows
            .call("pick-hidden", &json!({ "menu": menu }))
            .unwrap();

        assert_eq!(picked["window"], 12);
        assert_eq!(picked["source"], "minimized");
        assert_eq!(picked["restored"], true);
        let input = std::fs::read_to_string(&captured).unwrap();
        assert!(input.contains("12\tmin: editor window [editor]"), "{input}");
        assert!(!input.contains("10\t"), "{input}");
        assert!(minimized.ids().is_empty());

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::UnminimizeWindow { id: Some(12) })
        ));
    }

    #[test]
    fn pick_hidden_with_no_hidden_windows_does_not_run_the_menu() {
        let dir = temp_dir("pick-hidden-empty");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        // A populated tracker cache avoids a live niri query; nothing in it is
        // hidden.
        seed_cache(&parking, vec![cache_window(10, "firefox", false)]);
        let marker = dir.join("menu-ran");
        let windows =
            Windows::new(Compositor::at(dir.join("unused.sock"))).with_parking(parking);
        let picked = windows
            .call(
                "pick-hidden",
                &json!({ "menu": format!("touch {}", marker.display()) }),
            )
            .unwrap();
        assert_eq!(picked["restored"], false);
        assert_eq!(picked["entries"], 0);
        assert!(
            !marker.exists(),
            "the menu must not run with no hidden windows"
        );
    }

    fn minimize(id: u64) -> Event {
        Event::WindowMinimizedChanged {
            id,
            is_minimized: true,
        }
    }

    fn unminimize(id: u64) -> Event {
        Event::WindowMinimizedChanged {
            id,
            is_minimized: false,
        }
    }

    #[test]
    fn restore_last_minimized_follows_the_minimize_order() {
        let dir = temp_dir("restore-last");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![json!({ "Ok": "Handled" }), json!({ "Ok": "Handled" })],
        );
        let minimized = Minimized::new();
        let windows = Windows::new(Compositor::at(&socket)).with_minimized(minimized.clone());

        minimized.observe(&minimize(10));
        minimized.observe(&minimize(11));
        minimized.observe(&minimize(12));
        // Restored by another path: it leaves the stack.
        minimized.observe(&unminimize(12));

        let first = windows
            .call("restore-last-minimized", &Value::Null)
            .unwrap();
        assert_eq!(first["window"], 11);
        assert_eq!(first["restored"], true);
        assert_eq!(first["remaining"], 1);

        // Minimizing again moves the window to the top of the stack.
        minimized.observe(&minimize(10));
        let second = windows
            .call("restore-last-minimized", &Value::Null)
            .unwrap();
        assert_eq!(second["window"], 10);
        assert_eq!(second["remaining"], 0);

        // An empty stack is a clean no-op without a niri request.
        let third = windows
            .call("restore-last-minimized", &Value::Null)
            .unwrap();
        assert_eq!(third["restored"], false);
        assert_eq!(third["window"], Value::Null);

        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(matches!(
            requests[0],
            Request::Action(Action::UnminimizeWindow { id: Some(11) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
    }

    #[test]
    fn a_failed_restore_keeps_the_window_on_the_stack() {
        let dir = temp_dir("restore-last-failure");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, vec![json!({ "Err": "compositor hiccup" })]);
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed_stale_records(&parking, 11);
        let minimized = Minimized::new();
        let windows = Windows::new(Compositor::at(&socket))
            .with_parking(parking.clone())
            .with_minimized(minimized.clone());

        minimized.observe(&minimize(10));
        minimized.observe(&minimize(11));

        let error = windows
            .call("restore-last-minimized", &Value::Null)
            .unwrap_err();
        assert!(error.contains("cannot restore window 11"), "{error}");
        // The failed request must not lose the entry: a later retry still
        // restores the same window.
        assert_eq!(minimized.ids(), vec![10, 11]);
        // Nor may it prune the records of a window that is still minimized.
        assert!(!parking.lot(crate::STAGE_LOT).is_empty());
        assert!(!parking.lot(crate::SCRATCHPAD_LOT).is_empty());

        server.join().unwrap();
    }

    #[test]
    fn restore_last_minimized_prunes_cross_lot_records() {
        let dir = temp_dir("restore-last-prune");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed_stale_records(&parking, 10);
        let socket = dir.join("niri.sock");
        let server = fake_sequence(&socket, vec![json!({ "Ok": "Handled" })]);
        let minimized = Minimized::new();
        let windows = Windows::new(Compositor::at(&socket))
            .with_parking(parking.clone())
            .with_minimized(minimized.clone());

        minimized.observe(&minimize(10));
        windows
            .call("restore-last-minimized", &Value::Null)
            .unwrap();
        assert!(
            parking.lot(crate::STAGE_LOT).is_empty(),
            "a restored window must not stay staged"
        );
        assert!(parking.lot(crate::SCRATCHPAD_LOT).is_empty());

        server.join().unwrap();
    }

    #[test]
    fn a_minimized_window_that_closes_is_dropped_from_the_stack() {
        let dir = temp_dir("restore-last-closed");
        let socket = dir.join("niri.sock");
        let server = fake_sequence(
            &socket,
            vec![json!({ "Ok": "Handled" }), json!({ "Ok": "Handled" })],
        );
        let minimized = Minimized::new();
        let windows = Windows::new(Compositor::at(&socket)).with_minimized(minimized.clone());

        minimized.observe(&minimize(10));
        minimized.observe(&minimize(11));
        minimized.observe(&minimize(12));
        // The middle window closes while minimized: the stack skips it.
        minimized.observe(&Event::WindowClosed { id: 11 });

        let first = windows
            .call("restore-last-minimized", &Value::Null)
            .unwrap();
        assert_eq!(first["window"], 12);
        let second = windows
            .call("restore-last-minimized", &Value::Null)
            .unwrap();
        assert_eq!(second["window"], 10);

        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
    }

    #[test]
    fn a_reconnect_snapshot_prunes_the_minimized_stack() {
        let minimized = Minimized::new();
        minimized.observe(&minimize(10));
        minimized.observe(&minimize(11));
        // After a compositor restart only 11 is still open and minimized.
        minimized.observe(&Event::WindowsChanged {
            windows: vec![
                serde_json::from_value(cache_window(11, "foot", true)).unwrap(),
                serde_json::from_value(cache_window(12, "editor", false)).unwrap(),
            ],
        });
        assert_eq!(minimized.ids(), vec![11]);
    }
}
