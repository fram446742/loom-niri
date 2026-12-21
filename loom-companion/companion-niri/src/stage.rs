//! Staged windows: park a window out of the way and bring it back later.
//!
//! `stage.*` sits on top of the existing parking lot and [`Parker`]: staging a
//! window minimizes it and records its snapshot in the `stage` lot, activating
//! it unminimizes the window and drops the record. Nothing here talks to niri
//! directly, so there is one compositor bridge and one parking store.
//!
//! Stage state persists in `parking.json` (the `stage` lot), which means a
//! daemon restart keeps the same staged windows. Ordering is by numeric window
//! id, never by insertion or niri's listing order.
//!
//! `stage.pick` (or `stage.restore` with `pick: true`) runs the configured
//! `menu` command over the staged windows and restores the selection. The
//! command is bounded by `timeout_ms`, and an empty stage lot returns before
//! any menu process is started. Without a menu command the picker falls back
//! to a numbered prompt on stdin; the daemon has no terminal, so stdin is empty
//! and that prompt behaves as a cancel - configure `menu` for headless use.
//! The bounded menu helpers are shared with `windows.pick-minimized` and the
//! unified `windows.pick-hidden`, which list different sets of windows.

use std::io::Write;
use std::time::Duration;

use companion_core::{ActionInfo, Context, ParamInfo, process};
use companion_parking::Parking;
use serde_json::{Value, json};

use crate::{Compositor, Parker, ops};

/// Parking lot used for staged windows.
pub const STAGE_LOT: &str = "stage";

/// Default bound for one menu invocation of `stage.pick`.
pub const MENU_TIMEOUT_MS: u64 = 120_000;

/// A staged-window workflow layered on the parking lot.
#[derive(Clone)]
pub struct Stage {
    parking: Parking,
    compositor: Compositor,
}

impl Stage {
    pub fn new(parking: Parking, compositor: Compositor) -> Self {
        Self {
            parking,
            compositor,
        }
    }

    fn parker(&self) -> Parker {
        Parker::new(self.parking.clone(), self.compositor.clone())
    }

    fn window_id(&self, params: &Value) -> Result<u64, String> {
        match ops::param_window(params) {
            Some(id) => Ok(id),
            None => ops::focused_window_id(&self.parking, &self.compositor),
        }
    }

    /// Numeric ids currently recorded in the stage lot.
    pub(crate) fn staged_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .parking
            .lot(STAGE_LOT)
            .keys()
            .filter_map(|key| key.strip_prefix("window:"))
            .filter_map(|id| id.parse().ok())
            .collect();
        ids.sort_unstable();
        ids
    }

    fn is_staged(&self, id: u64) -> bool {
        self.parking
            .lot(STAGE_LOT)
            .contains_key(&format!("window:{id}"))
    }

    fn stage(&self, params: &Value) -> Result<Value, String> {
        let mut params = params.clone();
        if let Some(object) = params.as_object_mut() {
            object.insert("lot".to_owned(), json!(STAGE_LOT));
        } else {
            params = json!({ "lot": STAGE_LOT });
        }
        let result = self.parker().call("park", &params)?;
        Ok(json!({
            "lot": STAGE_LOT,
            "window": result["window"],
            "staged": true,
            "minimized": true,
        }))
    }

    pub(crate) fn activate(&self, params: &Value) -> Result<Value, String> {
        let id = ops::param_window(params)
            .ok_or_else(|| "stage.activate needs a `window` id".to_owned())?;
        let result = self
            .parker()
            .call("restore", &json!({ "lot": STAGE_LOT, "window": id }))?;
        Ok(json!({
            "lot": STAGE_LOT,
            "window": id,
            "staged": false,
            "activated": result["restored"],
        }))
    }

    fn toggle(&self, params: &Value) -> Result<Value, String> {
        let id = self.window_id(params)?;
        if self.is_staged(id) {
            let mut value = self.activate(&json!({ "window": id }))?;
            value["action"] = json!("activated");
            Ok(value)
        } else {
            let mut value = self.stage(&json!({ "window": id }))?;
            value["action"] = json!("staged");
            Ok(value)
        }
    }

    fn list(&self) -> Value {
        let entries = self.parking.lot(STAGE_LOT);
        let windows: Vec<Value> = self
            .staged_ids()
            .into_iter()
            .map(|id| {
                json!({
                    "window": id,
                    "snapshot": entries.get(&format!("window:{id}")).cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        json!({
            "lot": STAGE_LOT,
            "windows": windows,
            "count": windows.len(),
        })
    }

    /// One menu line per staged window: `"<id>\t<label>"`.
    fn menu_items(&self) -> Vec<(u64, String)> {
        let entries = self.parking.lot(STAGE_LOT);
        self.staged_ids()
            .into_iter()
            .map(|id| {
                let snapshot = entries.get(&format!("window:{id}"));
                (id, menu_line(id, snapshot))
            })
            .collect()
    }

    fn pick(&self, params: &Value) -> Result<Value, String> {
        let items = self.menu_items();
        if items.is_empty() {
            // Nothing staged: never start a menu process.
            return Ok(json!({
                "lot": STAGE_LOT,
                "window": Value::Null,
                "staged": Value::Null,
                "activated": false,
                "picked": Value::Null,
                "cancelled": false,
                "count": 0,
            }));
        }

        let Some(id) = menu_pick(params, "Staged windows", &items)? else {
            return Ok(json!({
                "lot": STAGE_LOT,
                "window": Value::Null,
                "staged": Value::Null,
                "activated": false,
                "picked": Value::Null,
                "cancelled": true,
                "count": items.len(),
            }));
        };
        if !items.iter().any(|(staged, _)| *staged == id) {
            return Err(format!("menu selected window {id}, which is not staged"));
        }
        let mut value = self.activate(&json!({ "window": id }))?;
        value["picked"] = json!(id);
        value["cancelled"] = json!(false);
        value["count"] = json!(items.len());
        Ok(value)
    }

    fn restore(&self, params: &Value) -> Result<Value, String> {
        if params.get("pick").and_then(Value::as_bool) == Some(true) {
            self.pick(params)
        } else {
            // A plain restore is id-based; silently ignoring picker options
            // would look like they were honoured.
            if params.get("menu").is_some() || params.get("timeout_ms").is_some() {
                return Err(
                    "`menu`/`timeout_ms` only apply to `stage.pick` or `restore` with \
                     `pick: true`"
                        .to_owned(),
                );
            }
            self.activate(params)
        }
    }
}

/// One menu line for `id`: `"<id>\t<label>"`.
///
/// The id stays first so the selection can be mapped back even when the menu
/// reorders or truncates the visible label.
pub(crate) fn menu_line(id: u64, snapshot: Option<&Value>) -> String {
    format!("{id}\t{}", label(snapshot))
}

/// One menu line for `id` tagged with where it was found:
/// `"<id>\t<prefix>: <label>"`.
///
/// The unified hidden-window picker uses it to tell staged (`stage`) and
/// minimized (`min`) entries apart while keeping the same id-first layout and
/// label sanitization as [`menu_line`].
pub(crate) fn menu_line_prefixed(id: u64, prefix: &str, snapshot: Option<&Value>) -> String {
    format!("{id}\t{prefix}: {}", label(snapshot))
}

fn label(snapshot: Option<&Value>) -> String {
    let field = |key: &str| {
        snapshot
            .and_then(|snapshot| snapshot.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            // A control character would split one entry into several menu
            // lines, so titles never reach the menu verbatim.
            .map(|text| {
                text.chars()
                    .map(|character| {
                        if character.is_control() {
                            ' '
                        } else {
                            character
                        }
                    })
                    .collect::<String>()
            })
    };
    match (field("title"), field("app_id")) {
        (Some(title), Some(app_id)) => format!("{title} [{app_id}]"),
        (Some(title), None) => title,
        (None, Some(app_id)) => app_id,
        (None, None) => "window".to_owned(),
    }
}

/// Runs the configured menu over `items` and returns the selected id.
///
/// `params` carries the optional `menu` command and `timeout_ms` bound; when no
/// menu program is available a numbered prompt is read from stdin. Callers
/// handle an empty `items` themselves so no menu is started for nothing.
pub(crate) fn menu_pick(
    params: &Value,
    heading: &str,
    items: &[(u64, String)],
) -> Result<Option<u64>, String> {
    let input = items
        .iter()
        .map(|(_, line)| line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    match menu(params) {
        Some(menu) => run_menu(&menu, &input, timeout_ms(params)),
        None => numbered_pick(heading, items),
    }
}

fn timeout_ms(params: &Value) -> u64 {
    params
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(MENU_TIMEOUT_MS)
        .max(1)
}

/// The `menu` parameter, else the first menu available on `PATH`.
///
/// `vicinae dmenu` is preferred, then `fzf`; with neither, the caller falls
/// back to a numbered prompt on stdin.
fn menu(params: &Value) -> Option<String> {
    let configured = params
        .get("menu")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|menu| !menu.is_empty());
    match configured {
        Some(menu) => Some(menu.to_owned()),
        None if command_present("vicinae") => Some("vicinae dmenu".to_owned()),
        None if command_present("fzf") => Some("fzf".to_owned()),
        None => None,
    }
}

fn run_menu(menu: &str, input: &str, timeout_ms: u64) -> Result<Option<u64>, String> {
    let mut lines = input.to_owned();
    lines.push('\n');
    let result = process::run_shell_with_input(
        menu,
        lines.as_bytes(),
        Duration::from_millis(timeout_ms),
        &[],
    );
    if result.timed_out {
        return Err(format!(
            "menu command `{menu}` timed out after {timeout_ms} ms"
        ));
    }
    let stdout = result.stdout.trim();
    if stdout.is_empty() {
        // dmenu/fzf cancel with a non-zero code and no output; a genuinely
        // broken command (127, 2, ...) must not look like a cancel.
        return match result.code {
            None | Some(0) | Some(1) | Some(130) => Ok(None),
            Some(code) => Err(format!(
                "menu command `{menu}` failed with exit code {code}: {}",
                result.stderr.trim()
            )),
        };
    }
    let line = stdout.lines().next().unwrap_or_default().trim();
    let id = line.split('\t').next().unwrap_or(line).trim();
    id.parse::<u64>()
        .map(Some)
        .map_err(|_| format!("menu returned an unrecognized selection `{line}`"))
}

/// Numbered prompt on stdin, used when no menu program is available.
fn numbered_pick(heading: &str, items: &[(u64, String)]) -> Result<Option<u64>, String> {
    let mut prompt = std::io::stderr();
    writeln!(prompt, "{heading}:").map_err(|err| format!("cannot write prompt: {err}"))?;
    for (index, (_, line)) in items.iter().enumerate() {
        let label = line
            .split_once('\t')
            .map(|(_, label)| label)
            .unwrap_or(line);
        writeln!(prompt, "  {:>2}. {label}", index + 1)
            .map_err(|err| format!("cannot write prompt: {err}"))?;
    }
    write!(
        prompt,
        "Restore which window [1-{}] (empty to cancel)? ",
        items.len()
    )
    .map_err(|err| format!("cannot write prompt: {err}"))?;
    prompt
        .flush()
        .map_err(|err| format!("cannot write prompt: {err}"))?;

    let mut input = String::new();
    std::io::stdin()
        .read_line(&mut input)
        .map_err(|err| format!("cannot read selection: {err}"))?;
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    let index: usize = input
        .parse()
        .map_err(|_| format!("invalid selection `{input}`"))?;
    let Some((id, _)) = index.checked_sub(1).and_then(|index| items.get(index)) else {
        return Err(format!("selection must be between 1 and {}", items.len()));
    };
    Ok(Some(*id))
}

/// Whether `program` is an executable file on `PATH`.
fn command_present(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        std::fs::metadata(dir.join(program))
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    })
}

impl Context for Stage {
    fn namespace(&self) -> &'static str {
        "stage"
    }

    fn actions(&self) -> Vec<ActionInfo> {
        let mut actions = vec![
            ActionInfo::new(
                "stage",
                "Stage `window` (or the focused window) by parking it; alias `add`",
            )
            .with_params([ParamInfo::integer(
                "window",
                false,
                "window id, defaults to the focused window",
            )])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "list",
                "List staged windows in numeric window-id order with their snapshots",
            ),
            ActionInfo::new(
                "activate",
                "Bring a staged `window` back; alias `unstage`. `restore` also accepts `pick: true`",
            )
            .with_params([ParamInfo::integer("window", true, "staged window id")])
            .with_permissions(&["niri"]),
            ActionInfo::new(
                "pick",
                "Pick a staged window from a menu and restore it; `restore` with `pick: true` does the same",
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
                "toggle",
                "Activate `window` when it is staged, otherwise stage it",
            )
            .with_params([ParamInfo::integer(
                "window",
                false,
                "window id, defaults to the focused window",
            )])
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
            "stage" | "add" => self.stage(params),
            "activate" | "unstage" => self.activate(params),
            "restore" => self.restore(params),
            "pick" => self.pick(params),
            "toggle" => self.toggle(params),
            "list" => Ok(self.list()),
            other => Err(format!("unknown action `stage.{other}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    use companion_core::AUTO_WINDOWS;
    use niri_ipc::{Action, Request};
    use serde_json::json;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-companion-stage-{}-{name}",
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
                        json!({ "id": 10, "workspace_id": 7, "is_focused": true, "title": "a" }),
                    ),
                    (
                        "11".to_owned(),
                        json!({ "id": 11, "workspace_id": 7, "is_focused": false, "title": "b" }),
                    ),
                ]
                .into_iter()
                .collect(),
            )
            .unwrap();
    }

    fn fake_niri(path: &PathBuf, expected: usize) -> std::thread::JoinHandle<Vec<Request>> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..expected {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                requests.push(serde_json::from_str(line.trim()).unwrap());
                let mut stream = stream;
                stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
                stream.flush().unwrap();
            }
            requests
        })
    }

    #[test]
    fn stages_focused_window_and_lists_in_id_order() {
        let dir = temp_dir("order");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, 2);
        let stage = Stage::new(parking.clone(), Compositor::at(&socket));

        let first = stage.call("stage", &json!({})).unwrap();
        assert_eq!(first["window"], 10);
        assert_eq!(first["staged"], true);
        let second = stage.call("add", &json!({ "window": 11 })).unwrap();
        assert_eq!(second["window"], 11);

        let listed = stage.call("list", &Value::Null).unwrap();
        assert_eq!(listed["count"], 2);
        assert_eq!(listed["windows"][0]["window"], 10);
        assert_eq!(listed["windows"][1]["window"], 11);
        assert_eq!(listed["windows"][0]["snapshot"]["title"], "a");

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::MinimizeWindow { id: Some(11) })
        ));
    }

    #[test]
    fn toggle_stages_then_activates_and_is_idempotent() {
        let dir = temp_dir("toggle");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, 2);
        let stage = Stage::new(parking.clone(), Compositor::at(&socket));

        let staged = stage.call("toggle", &json!({})).unwrap();
        assert_eq!(staged["action"], "staged");
        assert_eq!(staged["staged"], true);

        let activated = stage.call("toggle", &json!({ "window": 10 })).unwrap();
        assert_eq!(activated["action"], "activated");
        assert_eq!(activated["staged"], false);
        assert_eq!(activated["activated"], true);
        assert!(parking.lot(STAGE_LOT).is_empty());

        // A second activate reports that nothing was restored and sends no
        // extra niri action.
        let again = stage.call("activate", &json!({ "window": 10 })).unwrap();
        assert_eq!(again["activated"], false);

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(10) })
        ));
        assert_eq!(requests.len(), 2);
    }

    #[test]
    fn activate_and_remove_require_a_window_id() {
        let dir = temp_dir("missing-id");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        let stage = Stage::new(parking, Compositor::at(dir.join("unused.sock")));
        assert!(stage.call("activate", &json!({})).is_err());
        assert!(stage.call("unstage", &json!({})).is_err());
    }

    #[test]
    fn pick_restores_the_window_selected_by_the_menu() {
        let dir = temp_dir("pick");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        // Two stages (minimize) and one pick (unminimize).
        let server = fake_niri(&socket, 3);
        let stage = Stage::new(parking.clone(), Compositor::at(&socket));
        stage.call("stage", &json!({ "window": 10 })).unwrap();
        stage.call("stage", &json!({ "window": 11 })).unwrap();

        // The scripted menu records its input and returns the second entry.
        let captured = dir.join("menu-input");
        let menu = format!("tee {} | sed -n 2p", captured.display());
        let picked = stage.call("pick", &json!({ "menu": menu })).unwrap();

        assert_eq!(picked["window"], 11);
        assert_eq!(picked["activated"], true);
        assert_eq!(parking.lot(STAGE_LOT).len(), 1);
        assert!(
            parking.lot(STAGE_LOT).contains_key("window:10"),
            "the unpicked window stays staged"
        );

        let input = std::fs::read_to_string(&captured).unwrap();
        assert!(input.contains("10\ta"), "{input}");
        assert!(input.contains("11\tb"), "{input}");

        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::MinimizeWindow { id: Some(11) })
        ));
        assert!(matches!(
            requests[2],
            Request::Action(Action::UnminimizeWindow { id: Some(11) })
        ));
    }

    #[test]
    fn pick_with_an_empty_lot_does_not_run_the_menu() {
        let dir = temp_dir("pick-empty");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        let marker = dir.join("menu-ran");
        let stage = Stage::new(parking, Compositor::at(dir.join("unused.sock")));
        let picked = stage
            .call(
                "pick",
                &json!({ "menu": format!("touch {}", marker.display()) }),
            )
            .unwrap();
        assert_eq!(picked["count"], 0);
        assert_eq!(picked["activated"], false);
        assert!(
            !marker.exists(),
            "the menu must not run for an empty stage lot"
        );
    }

    #[test]
    fn pick_cancels_cleanly_when_the_menu_returns_nothing() {
        let dir = temp_dir("pick-cancel");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, 1);
        let stage = Stage::new(parking.clone(), Compositor::at(&socket));
        stage.call("stage", &json!({ "window": 10 })).unwrap();

        // `restore --pick` is the same picker; a menu that outputs nothing
        // (dmenu/fzf cancel) restores nothing and leaves the lot untouched.
        let picked = stage
            .call("restore", &json!({ "pick": true, "menu": "true" }))
            .unwrap();
        assert_eq!(picked["activated"], false);
        assert_eq!(picked["cancelled"], true);
        assert!(parking.lot(STAGE_LOT).contains_key("window:10"));

        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(10) })
        ));
    }

    #[test]
    fn menu_lines_never_contain_control_characters() {
        // A window title is attacker-controlled text: a newline or tab in it
        // must not split one entry into several menu entries.
        let snapshot = json!({ "title": "evil\n10\tinjected", "app_id": "app\tid" });
        let line = menu_line(7, Some(&snapshot));
        assert!(line.starts_with("7\t"), "{line:?}");
        assert!(!line.contains('\n'), "{line:?}");
        assert_eq!(line.matches('\t').count(), 1, "{line:?}");
        assert!(line.contains("evil 10 injected"), "{line:?}");
        assert!(line.contains("app id"), "{line:?}");
    }

    #[test]
    fn restore_rejects_picker_options_without_pick() {
        let dir = temp_dir("restore-menu");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        let stage = Stage::new(parking, Compositor::at(dir.join("unused.sock")));
        let error = stage
            .call("restore", &json!({ "window": 10, "menu": "true" }))
            .unwrap_err();
        assert!(error.contains("pick"), "{error}");
        let error = stage
            .call("restore", &json!({ "window": 10, "timeout_ms": 5 }))
            .unwrap_err();
        assert!(error.contains("pick"), "{error}");
    }

    #[test]
    fn pick_bounds_the_menu_command() {
        let dir = temp_dir("pick-timeout");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, 1);
        let stage = Stage::new(parking.clone(), Compositor::at(&socket));
        stage.call("stage", &json!({ "window": 10 })).unwrap();

        let started = std::time::Instant::now();
        let error = stage
            .call("pick", &json!({ "menu": "sleep 10", "timeout_ms": 100 }))
            .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(parking.lot(STAGE_LOT).contains_key("window:10"));
        server.join().unwrap();
    }

    #[test]
    fn pick_rejects_a_selection_that_is_not_staged() {
        let dir = temp_dir("pick-unknown");
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, 1);
        let stage = Stage::new(parking, Compositor::at(&socket));
        stage.call("stage", &json!({ "window": 10 })).unwrap();

        let error = stage
            .call("pick", &json!({ "menu": "echo 999" }))
            .unwrap_err();
        assert!(error.contains("999"), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn stage_state_survives_a_reload() {
        let dir = temp_dir("persist");
        let path = dir.join("parking.json");
        let parking = Parking::load(&path).unwrap();
        seed(&parking);
        let socket = dir.join("niri.sock");
        let server = fake_niri(&socket, 1);
        Stage::new(parking, Compositor::at(&socket))
            .call("stage", &json!({ "window": 10 }))
            .unwrap();
        server.join().unwrap();

        // A new daemon start loads the same store and sees the staged window
        // without needing to talk to niri.
        let reloaded = Parking::load(&path).unwrap();
        let stage = Stage::new(reloaded, Compositor::at(dir.join("offline.sock")));
        let listed = stage.call("list", &Value::Null).unwrap();
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["windows"][0]["window"], 10);
    }
}
