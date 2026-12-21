//! niri IPC bridge and event-driven parking tracker.
//!
//! `compositor.*` performs actions and queries. `windows.*` adds run-or-raise,
//! placement (workspace by id/name/index, output by name) and the native sticky
//! flag. `marks.*` persists one unique mark per window id, exposes it in
//! `windows.find`/`list-sticky`, and accepts marks as selectors.
//! `stage.*` and `scratchpad.*` absorb the nsticky staged-window workflow
//! on top of the parking store, and `nsticky.*` offers compatibility aliases for
//! the old CLI verbs. [`Tracker`] consumes the niri event stream and maintains
//! two auto-parking lots:
//!
//! - `auto:workspaces`: every workspace, keyed by its stable id.
//! - `auto:windows`: every open window, keyed by its stable id.
//!
//! Window closes remove entries; workspace/window focus and activation update
//! them. Each new event-stream connection starts from niri's full snapshot, and
//! the window cache is bounded, so a long-lived daemon cannot accumulate stale
//! state. Malformed event lines are skipped instead of ending the loop. The
//! lots are ordinary parking lots, so `parking.list` and `parking.unpark` work
//! on them too.
//!
//! Liveness is layered because niri's stream is legitimately silent on an idle
//! desktop. EOF/HUP reconnects instantly. A cheap socket watch (readdir/stat,
//! no round trip) notices that the pid-specific `NIRI_SOCKET` path was replaced
//! after a compositor restart. A request ping every [`TRACKER_PING_INTERVAL`]
//! is the backstop for a stream that stays open but stops delivering, and
//! [`TRACKER_SILENCE_BACKSTOP`] is the last resort for a server-side stuck
//! stream that still answers pings. A healthy idle stream is never reconnected.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub use companion_core::{AUTO_WINDOWS, AUTO_WORKSPACES};
use companion_core::{ActionInfo, Context, ParamInfo};
use companion_parking::Parking;
use niri_ipc::socket::{SOCKET_PATH_ENV, Socket};
use niri_ipc::{Action, Reply, Request, Response, Workspace};
pub use niri_ipc::{Event, Window};
use serde_json::{Value, json};

mod layout;
mod marks;
mod nsticky;
mod ops;
mod parker;
mod scratchpad;
mod screentime;
mod stage;
mod swallow;
mod windows;
pub use layout::{WorkspaceTarget, resolve_live_workspace};
pub use marks::Marks;
pub use nsticky::Nsticky;
pub use parker::{DEFAULT_LOT, Parker};
pub use scratchpad::{SCRATCHPAD_LOT, Scratchpad, ScratchpadConfig};
pub use screentime::ScreenTime;
pub use stage::{STAGE_LOT, Stage};
pub use swallow::{SWALLOW_LOT, Swallow, SwallowOutcome, SwallowRule, proc_age, proc_parent};
pub use windows::{Minimized, Windows};

/// The niri IPC client. Cheap to clone; clones share no mutable state.
#[derive(Clone)]
pub struct Compositor {
    socket: Option<PathBuf>,
}

impl Default for Compositor {
    fn default() -> Self {
        Self::from_env()
    }
}

impl Compositor {
    /// Uses `$NIRI_SOCKET` at call time.
    pub fn from_env() -> Self {
        Self { socket: None }
    }

    /// Uses an explicit socket path (useful for tests and nested sessions).
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            socket: Some(path.into()),
        }
    }

    /// Whether a niri IPC socket is currently reachable/configured.
    ///
    /// Action metadata uses this to mark compositor-dependent actions
    /// unavailable when the daemon was started outside a niri session. The
    /// check is cheap (no connection is opened).
    pub fn is_available(&self) -> bool {
        match &self.socket {
            Some(path) => path.exists(),
            None => socket_from_env().is_some_and(|path| path.exists()),
        }
    }

    fn connect(&self) -> Result<Socket, String> {
        match &self.socket {
            Some(path) => Socket::connect_to(path),
            None => Socket::connect(),
        }
        .map_err(|err| format!("cannot connect to niri IPC: {err}"))
    }

    fn send(&self, request: Request) -> Result<Response, String> {
        let reply: Reply = self
            .connect()?
            .send(request)
            .map_err(|err| format!("niri IPC error: {err}"))?;
        reply.map_err(|err| format!("niri returned an error: {err}"))
    }

    /// Sends one raw IPC request.
    ///
    /// Output configuration (`Request::Output`) is not an `Action`, so contexts
    /// such as `idle.*` and `rotate.*` need a request-level entry point instead
    /// of `compositor.action`.
    pub fn request(&self, request: Request) -> Result<Response, String> {
        self.send(request)
    }

    /// Queries the compositor's capability report.
    ///
    /// Returns an error on a niri build that predates `Request::Capabilities`; callers should
    /// treat that as "no optional features" rather than failing outright.
    pub fn capabilities(&self) -> Result<niri_ipc::Capabilities, String> {
        match self.send(Request::Capabilities)? {
            Response::Capabilities(capabilities) => Ok(capabilities),
            other => Err(format!("unexpected response to Capabilities: {other:?}")),
        }
    }

    fn to_value<T: serde::Serialize>(value: T) -> Result<Value, String> {
        serde_json::to_value(value).map_err(|err| format!("cannot encode niri response: {err}"))
    }
}

fn parse_action(params: &Value) -> Result<Action, String> {
    let action = params
        .get("action")
        .ok_or_else(|| "compositor.action needs an `action` object".to_owned())?;
    serde_json::from_value(action.clone()).map_err(|err| format!("invalid niri action JSON: {err}"))
}

impl Context for Compositor {
    fn namespace(&self) -> &'static str {
        "compositor"
    }

    fn actions(&self) -> Vec<ActionInfo> {
        vec![
            ActionInfo::new("action", "Perform a niri `Action` given as `action` JSON")
                .with_params([ParamInfo::object("action", true, "niri action JSON")])
                .with_permissions(&["niri"]),
            ActionInfo::new("outputs", "List connected outputs").with_permissions(&["niri"]),
            ActionInfo::new("workspaces", "List workspaces").with_permissions(&["niri"]),
            ActionInfo::new("windows", "List windows").with_permissions(&["niri"]),
            ActionInfo::new("focused-window", "Focused window, if any").with_permissions(&["niri"]),
            ActionInfo::new("version", "Running niri version").with_permissions(&["niri"]),
            ActionInfo::new(
                "capabilities",
                "Features the running compositor supports (sticky, outputs, shaders, HDR, ...)",
            )
            .with_permissions(&["niri"]),
        ]
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        match action {
            "action" => {
                let action = parse_action(params)?;
                match self.send(Request::Action(action))? {
                    Response::Handled => Ok(json!({ "handled": true })),
                    other => Self::to_value(other),
                }
            }
            "outputs" => match self.send(Request::Outputs)? {
                Response::Outputs(outputs) => Self::to_value(outputs),
                other => Self::to_value(other),
            },
            "workspaces" => match self.send(Request::Workspaces)? {
                Response::Workspaces(workspaces) => Self::to_value(workspaces),
                other => Self::to_value(other),
            },
            "windows" => match self.send(Request::Windows)? {
                Response::Windows(windows) => Self::to_value(windows),
                other => Self::to_value(other),
            },
            "focused-window" => match self.send(Request::FocusedWindow)? {
                Response::FocusedWindow(window) => Self::to_value(window),
                other => Self::to_value(other),
            },
            "version" => match self.send(Request::Version)? {
                Response::Version(version) => Ok(json!(version)),
                other => Self::to_value(other),
            },
            "capabilities" => match self.send(Request::Capabilities)? {
                Response::Capabilities(capabilities) => Self::to_value(capabilities),
                other => Self::to_value(other),
            },
            other => Err(format!("unknown action `compositor.{other}`")),
        }
    }
}

/// Upper bound on cached windows. A reconnect or a lost close event must not
/// let a long-lived daemon grow this map without bound.
pub const MAX_TRACKED_WINDOWS: usize = 4096;

/// What one niri event says about a window.
///
/// `Opened` is reported once per window id: the first event for an id after
/// the tracker learned about it. Later events for the same id are `Changed`,
/// so a rule triggered by `window-opened` runs once per window and not once
/// per title/focus update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEventKind {
    Opened,
    Changed,
}

impl WindowEventKind {
    /// Trigger name used by companion rules.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "window-opened",
            Self::Changed => "window-changed",
        }
    }
}

type WindowObserver = Box<dyn FnMut(WindowEventKind, &Window) + Send>;

/// Cached compositor state maintained from the event stream.
#[derive(Default)]
pub struct Tracker {
    workspaces: BTreeMap<u64, Workspace>,
    windows: BTreeMap<u64, Window>,
    swallow: Option<Swallow>,
    window_observer: Option<WindowObserver>,
    /// The first `WindowsChanged` after a (re)connect is the full snapshot:
    /// it seeds state without reporting every existing window as opened.
    primed: bool,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_swallow(swallow: Swallow) -> Self {
        Self {
            swallow: Some(swallow),
            ..Self::default()
        }
    }

    /// Installs the observer that receives opened/changed windows.
    ///
    /// The niri bridge uses this to dispatch window-triggered rules without
    /// making this crate depend on the rule engine.
    pub fn with_window_observer(
        mut self,
        observer: impl FnMut(WindowEventKind, &Window) + Send + 'static,
    ) -> Self {
        self.window_observer = Some(Box::new(observer));
        self
    }

    /// Clears cached state when a new event-stream connection is established.
    ///
    /// niri sends a complete `WorkspacesChanged`/`WindowsChanged` snapshot on
    /// subscribe, so dropping the previous connection's cache prevents windows
    /// that vanished while disconnected from accumulating forever.
    pub fn begin_stream(&mut self, parking: &Parking) -> Result<(), String> {
        self.workspaces.clear();
        self.windows.clear();
        self.primed = false;
        self.snapshot(parking)
    }

    /// Applies one event and rewrites the auto-parking lots.
    pub fn apply_event(&mut self, parking: &Parking, event: &Event) -> Result<(), String> {
        let previous: BTreeSet<u64> = self.windows.keys().copied().collect();
        // Windows to report once the lots reflect the event.
        let mut observed: Vec<(WindowEventKind, Window)> = Vec::new();

        // Windows that were not known before this event. Swallowing only runs
        // for these, so title/focus/minimize updates cannot re-trigger it.
        // `WindowsChanged` is authoritative; duplicate ids in a malformed or
        // replayed snapshot collapse to one entry.
        let opened: Vec<Window> = match event {
            Event::WindowsChanged { windows } => {
                let mut unique: BTreeMap<u64, Window> = BTreeMap::new();
                for window in windows {
                    unique.insert(window.id, window.clone());
                }
                let opened: Vec<Window> = unique
                    .into_values()
                    .filter(|window| !previous.contains(&window.id))
                    .collect();
                // A snapshot replays every open window. Only the first one
                // after connecting is fully silent; later snapshots report
                // genuinely new ids, never a "changed" per existing window.
                let was_primed = self.primed;
                self.primed = true;
                if was_primed {
                    observed.extend(
                        opened
                            .iter()
                            .cloned()
                            .map(|window| (WindowEventKind::Opened, window)),
                    );
                }
                opened
            }
            Event::WindowOpenedOrChanged { window } => {
                let kind = if previous.contains(&window.id) {
                    WindowEventKind::Changed
                } else {
                    WindowEventKind::Opened
                };
                observed.push((kind, window.clone()));
                (!previous.contains(&window.id))
                    .then(|| window.clone())
                    .into_iter()
                    .collect()
            }
            _ => Vec::new(),
        };

        match event {
            Event::WorkspacesChanged { workspaces } => {
                self.workspaces = workspaces.iter().map(|ws| (ws.id, ws.clone())).collect();
            }
            Event::WorkspaceActivated { id, focused } => {
                let output = self.workspaces.get(id).and_then(|ws| ws.output.clone());
                for ws in self.workspaces.values_mut() {
                    if ws.id == *id {
                        ws.is_active = true;
                        ws.is_focused = *focused;
                    } else {
                        if *focused {
                            ws.is_focused = false;
                        }
                        if ws.output == output {
                            ws.is_active = false;
                        }
                    }
                }
            }
            Event::WorkspaceActiveWindowChanged {
                workspace_id,
                active_window_id,
            } => {
                if let Some(ws) = self.workspaces.get_mut(workspace_id) {
                    ws.active_window_id = *active_window_id;
                }
            }
            Event::WorkspaceUrgencyChanged { id, urgent } => {
                if let Some(ws) = self.workspaces.get_mut(id) {
                    ws.is_urgent = *urgent;
                }
            }
            Event::WindowsChanged { windows } => {
                let mut unique: BTreeMap<u64, Window> = BTreeMap::new();
                for window in windows {
                    unique.insert(window.id, window.clone());
                }
                self.windows = unique;
                self.enforce_window_limit(MAX_TRACKED_WINDOWS);
            }
            Event::WindowOpenedOrChanged { window } => {
                if window.is_focused {
                    for other in self.windows.values_mut() {
                        other.is_focused = false;
                    }
                }
                self.windows.insert(window.id, window.clone());
                self.enforce_window_limit(MAX_TRACKED_WINDOWS);
            }
            Event::WindowClosed { id } => {
                self.windows.remove(id);
                for ws in self.workspaces.values_mut() {
                    if ws.active_window_id == Some(*id) {
                        ws.active_window_id = None;
                    }
                }
            }
            Event::WindowFocusChanged { id: Some(id) } => {
                for win in self.windows.values_mut() {
                    win.is_focused = win.id == *id;
                }
            }
            Event::WindowFocusChanged { id: None } => {
                for win in self.windows.values_mut() {
                    win.is_focused = false;
                }
            }
            Event::WindowUrgencyChanged { id, urgent } => {
                if let Some(win) = self.windows.get_mut(id) {
                    win.is_urgent = *urgent;
                }
            }
            Event::WindowMinimizedChanged { id, is_minimized } => {
                if let Some(win) = self.windows.get_mut(id) {
                    win.is_minimized = *is_minimized;
                }
            }
            _ => return Ok(()),
        }

        self.snapshot(parking)?;

        if let Event::WindowClosed { id } = event {
            // Stage, parker and scratchpad lots would otherwise keep dead ids
            // forever when a close event is the only notification (there is no
            // automatic reconcile for `stage`).
            prune_window_records(parking, *id)?;
        }

        if let Some(swallow) = &self.swallow {
            let result = (|| -> Result<(), String> {
                match event {
                    Event::WindowClosed { id } => {
                        // Closing the child restores the terminal; closing the
                        // terminal drops any pairs that pointed at it.
                        swallow.on_window_closed(*id)?;
                        swallow.on_parent_closed(*id)?;
                    }
                    Event::WindowsChanged { .. } => {
                        for window in &opened {
                            swallow.maybe_swallow(window)?;
                        }
                        // Pairs persisted before a daemon restart converge with
                        // the compositor's current window set.
                        swallow.reconcile()?;
                    }
                    Event::WindowOpenedOrChanged { window } => {
                        // Keep pair metadata in sync when the child or the
                        // (minimized) terminal moves to another workspace or
                        // output while the pair is live.
                        swallow.track_window(window)?;
                        for window in &opened {
                            swallow.maybe_swallow(window)?;
                        }
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(err) = result {
                eprintln!("loom-companion: swallow error: {err}");
            }
        }

        // The lots and the swallow bookkeeping are up to date before rules see
        // the window. Dispatch is per window, so a batch of events can only run
        // a rule once per opened id.
        if let Some(observer) = &mut self.window_observer {
            for (kind, window) in &observed {
                observer(*kind, window);
            }
        }

        Ok(())
    }

    fn snapshot(&self, parking: &Parking) -> Result<(), String> {
        let workspaces = self
            .workspaces
            .iter()
            .map(|(id, ws)| Ok((id.to_string(), serde_json::to_value(ws).map_err(encode)?)))
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        let windows = self
            .windows
            .iter()
            .map(|(id, win)| Ok((id.to_string(), serde_json::to_value(win).map_err(encode)?)))
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        parking.replace_lot(AUTO_WORKSPACES, workspaces)?;
        parking.replace_lot(AUTO_WINDOWS, windows)
    }

    /// Evicts the lowest window ids when the cache exceeds `limit`.
    ///
    /// niri ids grow monotonically in practice, so the lowest ids are the
    /// oldest entries. Kept separate from insertion for a deterministic test
    /// with a tiny limit.
    fn enforce_window_limit(&mut self, limit: usize) {
        while self.windows.len() > limit {
            let Some(oldest) = self.windows.keys().next().copied() else {
                break;
            };
            self.windows.remove(&oldest);
        }
    }
}

/// Drops every workflow record that still points at window `id`.
///
/// Used when the window closes and when it is restored: stage, parker and
/// scratchpad records left behind would list a window that is visible again
/// (or gone) as parked. Matching is done inside the parking store, so a
/// concurrent writer cannot re-add an entry between a read and a remove.
pub(crate) fn prune_window_records(parking: &Parking, id: u64) -> Result<(), String> {
    parking.take_everywhere(&format!("window:{id}"))?;
    parking.take_matching(SCRATCHPAD_LOT, |value| {
        value.get("window").and_then(Value::as_u64) == Some(id)
    })?;
    Ok(())
}

fn encode(err: serde_json::Error) -> String {
    format!("cannot encode niri state: {err}")
}

/// `$NIRI_SOCKET`, if the daemon is running inside a niri session.
pub fn socket_from_env() -> Option<PathBuf> {
    std::env::var_os(SOCKET_PATH_ENV).map(PathBuf::from)
}

/// Whether `name` looks like a compositor IPC socket:
/// `loom-niri.wayland-1.123.sock` or `niri.wayland-1.123.sock`.
fn is_compositor_socket_name(name: &str) -> bool {
    let Some(rest) = name.strip_suffix(".sock") else {
        return false;
    };
    let Some(rest) = rest
        .strip_prefix("loom-niri.")
        .or_else(|| rest.strip_prefix("niri."))
    else {
        return false;
    };
    let Some((display, pid)) = rest.rsplit_once('.') else {
        return false;
    };
    !display.is_empty() && pid.parse::<u32>().is_ok()
}

/// Newest live compositor socket in `dir`.
///
/// A compositor restart creates a new pid-specific socket and removes the old
/// one. The daemon's `NIRI_SOCKET` is captured at startup and cannot change, so
/// after a failed connection it re-resolves the live socket from the same
/// directory instead of retrying a dead path forever.
fn newest_live_socket(dir: &Path) -> Option<PathBuf> {
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !is_compositor_socket_name(name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.file_type().is_socket() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let path = entry.path();
        // A leftover socket file from a crashed compositor is not live.
        if UnixStream::connect(&path).is_err() {
            continue;
        }
        if newest.as_ref().is_none_or(|(time, _)| modified > *time) {
            newest = Some((modified, path));
        }
    }
    newest.map(|(_, path)| path)
}

/// Newest compositor socket file in `dir`, using only readdir/stat.
///
/// Unlike [`newest_live_socket`] this never connects: the socket watch runs
/// every few seconds and must stay a cheap filesystem check.
fn newest_socket_path(dir: &Path) -> Option<PathBuf> {
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !is_compositor_socket_name(name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.file_type().is_socket() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let path = entry.path();
        let better = newest.as_ref().is_none_or(|(time, current)| {
            modified > *time || (modified == *time && path > *current)
        });
        if better {
            newest = Some((modified, path));
        }
    }
    newest.map(|(_, path)| path)
}

/// Whether the pid-specific compositor socket was replaced or removed.
///
/// Paths that do not use the compositor naming scheme (tests, nested setups)
/// are left to EOF/HUP handling.
fn socket_path_changed(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !is_compositor_socket_name(name) {
        return false;
    }
    match path.parent().and_then(newest_socket_path) {
        Some(newest) => newest != path,
        None => true,
    }
}

/// A reusable request connection used only to check that the compositor still
/// answers while the event stream is silent.
struct Liveness {
    path: PathBuf,
    request: Option<BufReader<UnixStream>>,
}

impl Liveness {
    fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            request: None,
        }
    }

    /// Sends one `Version` request, reusing the connection when it is healthy.
    fn ping(&mut self, timeout: Duration) -> io::Result<()> {
        let result = self.ping_inner(timeout);
        if result.is_err() {
            // A timed-out reply may still arrive later; never reuse it.
            self.request = None;
        }
        result
    }

    fn ping_inner(&mut self, timeout: Duration) -> io::Result<()> {
        if self.request.is_none() {
            let stream = UnixStream::connect(&self.path)?;
            stream.set_read_timeout(Some(timeout))?;
            stream.set_write_timeout(Some(timeout))?;
            self.request = Some(BufReader::new(stream));
        }
        let reader = self
            .request
            .as_mut()
            .ok_or_else(|| io::Error::other("ping connection missing"))?;
        let mut request = serde_json::to_string(&Request::Version)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        request.push('\n');
        reader.get_mut().write_all(request.as_bytes())?;
        reader.get_mut().flush()?;

        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "niri ping connection closed",
            ));
        }
        let reply: Reply = serde_json::from_str(line.trim())
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        match reply {
            Ok(Response::Version(_)) => Ok(()),
            Ok(other) => Err(io::Error::other(format!(
                "unexpected ping response: {other:?}"
            ))),
            Err(message) => Err(io::Error::other(message)),
        }
    }
}

/// Subscribes to the event stream and applies events until the socket closes.
///
/// The tracker is kept across calls, so a daemon reconnecting after a niri
/// restart starts each connection from the full snapshot niri sends instead of
/// accumulating windows that disappeared while disconnected.
///
/// The event loop is deliberately tolerant: malformed JSON, unknown event
/// kinds and truncated final lines are logged and skipped rather than tearing
/// the connection down. Only transport errors end the loop.
pub fn track_stream(path: &Path, parking: &Parking, tracker: &mut Tracker) -> io::Result<usize> {
    track_stream_with(path, parking, tracker, |_| {})
}

/// Subscribes to the event stream and forwards every decoded event to
/// `on_event` after the tracker has applied it.
///
/// Adapters use this to observe the same connection the tracker consumes
/// instead of opening a rival subscription. A failing observer must not stop
/// tracking, so it runs after the snapshot update and its own errors are the
/// caller's responsibility.
pub fn track_stream_with<F>(
    path: &Path,
    parking: &Parking,
    tracker: &mut Tracker,
    on_event: F,
) -> io::Result<usize>
where
    F: FnMut(&Event),
{
    track_stream_with_timing(path, parking, tracker, TrackerTiming::default(), on_event)
}

/// How often the compositor socket path is checked with a cheap readdir/stat.
pub const TRACKER_SOCKET_WATCH_INTERVAL: Duration = Duration::from_secs(2);

/// How often a silent event stream is checked with a request ping.
pub const TRACKER_PING_INTERVAL: Duration = Duration::from_secs(10);

/// Bound on one ping request round trip.
pub const TRACKER_PING_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest event-stream silence tolerated even while pings answer.
///
/// This only catches a stream that is open but server-side stuck; the socket
/// watch and the ping are the primary detectors.
pub const TRACKER_SILENCE_BACKSTOP: Duration = Duration::from_secs(600);

/// Timing for the tracker's layered liveness checks.
#[derive(Clone, Copy, Debug)]
pub struct TrackerTiming {
    /// Cheap socket-path watch period.
    pub socket_watch_interval: Duration,
    /// Request-ping period while the stream is silent.
    pub ping_interval: Duration,
    /// Bound on one ping round trip.
    pub ping_timeout: Duration,
    /// Last-resort silence bound while pings still answer.
    pub silence_backstop: Duration,
}

impl Default for TrackerTiming {
    fn default() -> Self {
        Self {
            socket_watch_interval: TRACKER_SOCKET_WATCH_INTERVAL,
            ping_interval: TRACKER_PING_INTERVAL,
            ping_timeout: TRACKER_PING_TIMEOUT,
            silence_backstop: TRACKER_SILENCE_BACKSTOP,
        }
    }
}

impl TrackerTiming {
    /// Maps one timeout onto every layer (used by the timeout convenience API).
    fn uniform(timeout: Duration) -> Self {
        Self {
            socket_watch_interval: timeout,
            ping_interval: timeout,
            ping_timeout: timeout,
            silence_backstop: timeout,
        }
    }

    /// How often the event-stream read must wake to run a check.
    fn tick(&self) -> Duration {
        self.socket_watch_interval.min(self.ping_interval)
    }
}

/// [`track_stream_with`] with an explicit socket timeout.
///
/// A read that times out is reported as `TimedOut`, which the reconnecting
/// loops treat like a closed stream. The same bound covers the handshake, so a
/// compositor that accepts but never answers cannot wedge the tracker.
pub fn track_stream_with_timeout<F>(
    path: &Path,
    parking: &Parking,
    tracker: &mut Tracker,
    timeout: Duration,
    on_event: F,
) -> io::Result<usize>
where
    F: FnMut(&Event),
{
    track_stream_with_timing(
        path,
        parking,
        tracker,
        TrackerTiming::uniform(timeout),
        on_event,
    )
}

/// [`track_stream_with`] with explicit liveness timing.
pub fn track_stream_with_timing<F>(
    path: &Path,
    parking: &Parking,
    tracker: &mut Tracker,
    timing: TrackerTiming,
    mut on_event: F,
) -> io::Result<usize>
where
    F: FnMut(&Event),
{
    let tick = timing.tick();
    let stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(tick))?;
    stream.set_write_timeout(Some(tick))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let mut request = serde_json::to_string(&Request::EventStream)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    request.push('\n');
    writer.write_all(request.as_bytes())?;
    writer.flush()?;

    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "event-stream handshake closed",
            ));
        }
        Ok(_) => {}
        Err(err) if is_timeout(&err) => return Err(silent_error(tick)),
        Err(err) => return Err(err),
    }
    let reply: Reply = serde_json::from_str(line.trim())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    match reply {
        Ok(Response::Handled) => (),
        Ok(other) => {
            return Err(io::Error::other(format!(
                "unexpected event-stream response: {other:?}"
            )));
        }
        Err(message) => return Err(io::Error::other(message)),
    }
    let _ = writer.shutdown(Shutdown::Write);

    tracker.begin_stream(parking).map_err(io::Error::other)?;

    let mut applied = 0;
    let mut liveness = Liveness::new(path);
    let mut last_event = Instant::now();
    let mut last_ping = last_event;
    let mut last_watch = last_event;
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return Ok(applied),
            Ok(_) => {
                // Any bytes at all prove the stream is alive.
                last_event = Instant::now();
                last_ping = last_event;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if is_timeout(&err) => {
                let now = Instant::now();
                // Primary detector: the compositor socket is pid-specific, so
                // a restart shows up as a changed/removed path. This is a
                // readdir/stat, not an IPC round trip.
                if now.duration_since(last_watch) >= timing.socket_watch_interval {
                    last_watch = now;
                    if socket_path_changed(path) {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "compositor socket changed; reconnecting",
                        ));
                    }
                }
                // Backstop: the stream is open but may be stuck server-side.
                if now.duration_since(last_ping) >= timing.ping_interval {
                    last_ping = now;
                    if let Err(err) = liveness.ping(timing.ping_timeout) {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!("niri liveness ping failed: {err}"),
                        ));
                    }
                }
                // Last resort: even answered pings cannot explain a stream
                // that has delivered nothing for this long.
                if now.duration_since(last_event) >= timing.silence_backstop {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "event stream silent past the backstop",
                    ));
                }
                continue;
            }
            Err(err)
                if err.kind() == io::ErrorKind::UnexpectedEof
                    || err.kind() == io::ErrorKind::ConnectionReset =>
            {
                return Ok(applied);
            }
            Err(err) => return Err(err),
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let event = match serde_json::from_str::<Event>(trimmed) {
            Ok(event) => event,
            Err(err) => {
                eprintln!("loom-companion: skipping malformed event: {err}");
                continue;
            }
        };
        match tracker.apply_event(parking, &event) {
            Ok(()) => applied += 1,
            Err(message) => eprintln!("loom-companion: event tracking error: {message}"),
        }
        on_event(&event);
    }
}

fn is_timeout(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn silent_error(timeout: Duration) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("niri IPC was silent for {}s", timeout.as_secs_f64()),
    )
}

/// Reconnecting loop used by the daemon.
pub fn run_tracker(path: PathBuf, parking: Parking, swallow: Swallow) {
    run_tracker_with(path, parking, swallow, || {}, |_| {});
}

/// Reconnecting loop with per-connection reset and event observation.
///
/// `on_connect` runs before each subscription attempt (for example to reset an
/// event mapper, because niri replays a full snapshot) and `on_event` receives
/// every decoded event after the tracker applied it.
pub fn run_tracker_with<F, C>(
    path: PathBuf,
    parking: Parking,
    swallow: Swallow,
    on_connect: C,
    on_event: F,
) where
    F: FnMut(&Event),
    C: FnMut(),
{
    run_tracker_loop(
        path,
        parking,
        swallow,
        on_connect,
        on_event,
        |_, _| {},
        TrackerTiming::default(),
        Duration::from_secs(1),
        None,
    );
}

/// [`run_tracker_with`] plus a per-window observer.
///
/// `on_window` runs after the tracker applied the event, exactly once per
/// opened window id and once per later change of that id. The daemon uses it
/// to dispatch window-triggered rules through the registry.
pub fn run_tracker_with_observer<F, C, W>(
    path: PathBuf,
    parking: Parking,
    swallow: Swallow,
    on_connect: C,
    on_event: F,
    on_window: W,
) where
    F: FnMut(&Event),
    C: FnMut(),
    W: FnMut(WindowEventKind, &Window) + Send + 'static,
{
    run_tracker_loop(
        path,
        parking,
        swallow,
        on_connect,
        on_event,
        on_window,
        TrackerTiming::default(),
        Duration::from_secs(1),
        None,
    );
}

/// Testable body of [`run_tracker_with`].
///
/// `max_connections` bounds the loop in tests; the daemon passes `None` and
/// reconnects forever.
#[allow(clippy::too_many_arguments)]
fn run_tracker_loop<F, C, W>(
    path: PathBuf,
    parking: Parking,
    swallow: Swallow,
    mut on_connect: C,
    mut on_event: F,
    on_window: W,
    timing: TrackerTiming,
    reconnect_delay: Duration,
    max_connections: Option<usize>,
) where
    F: FnMut(&Event),
    C: FnMut(),
    W: FnMut(WindowEventKind, &Window) + Send + 'static,
{
    let mut tracker = Tracker::with_swallow(swallow).with_window_observer(on_window);
    let mut current = path;
    let mut connections = 0;
    loop {
        if max_connections.is_some_and(|max| connections >= max) {
            return;
        }
        connections += 1;
        on_connect();
        if let Err(err) =
            track_stream_with_timing(&current, &parking, &mut tracker, timing, &mut on_event)
        {
            eprintln!("loom-companion: event stream {}: {err}", current.display());
            // A restart replaces the pid-specific socket. Follow the newest
            // live one in the same directory instead of retrying a dead path.
            if let Some(next) = current.parent().and_then(newest_live_socket)
                && next != current
            {
                eprintln!(
                    "loom-companion: following compositor socket {}",
                    next.display()
                );
                current = next;
            }
        }
        sleep(reconnect_delay);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::mpsc;

    use serde_json::json;

    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-companion-tracker-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn workspace(id: u64, output: &str, active: bool, focused: bool) -> Workspace {
        serde_json::from_value(json!({
            "id": id,
            "idx": id,
            "name": format!("ws-{id}"),
            "output": output,
            "is_urgent": false,
            "is_active": active,
            "is_focused": focused,
            "active_window_id": null,
            "is_hidden": false
        }))
        .unwrap()
    }

    fn window(id: u64, workspace_id: u64, focused: bool) -> Window {
        serde_json::from_value(json!({
            "id": id,
            "title": format!("win-{id}"),
            "app_id": "test",
            "pid": 1,
            "workspace_id": workspace_id,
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
        }))
        .unwrap()
    }

    fn window_full(
        id: u64,
        workspace_id: u64,
        focused: bool,
        pid: i32,
        app_id: &str,
        minimized: bool,
    ) -> Window {
        serde_json::from_value(json!({
            "id": id,
            "title": format!("win-{id}"),
            "app_id": app_id,
            "pid": pid,
            "workspace_id": workspace_id,
            "is_focused": focused,
            "is_floating": false,
            "is_sticky": false,
            "is_urgent": false,
            "is_minimized": minimized,
            "layout": {
                "pos_in_scrolling_layout": [1, 1],
                "tile_size": [100.0, 100.0],
                "window_size": [100, 100],
                "tile_pos_in_workspace_view": [0.0, 0.0],
                "window_offset_in_tile": [0.0, 0.0]
            },
            "focus_timestamp": null
        }))
        .unwrap()
    }

    /// Accepts `expected` one-request connections and records the requests.
    fn fake_actions(path: &PathBuf, expected: usize) -> std::thread::JoinHandle<Vec<Request>> {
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

    fn parking(name: &str) -> Parking {
        Parking::load(temp_path(name).join("parking.json")).unwrap()
    }

    #[test]
    fn tracks_workspaces_windows_focus_and_closes() {
        let parking = parking("events");
        let mut tracker = Tracker::new();

        tracker
            .apply_event(
                &parking,
                &Event::WorkspacesChanged {
                    workspaces: vec![
                        workspace(1, "eDP-1", true, true),
                        workspace(2, "eDP-1", false, false),
                    ],
                },
            )
            .unwrap();
        tracker
            .apply_event(
                &parking,
                &Event::WindowOpenedOrChanged {
                    window: window(10, 1, true),
                },
            )
            .unwrap();

        let workspaces = parking.lot(AUTO_WORKSPACES);
        assert_eq!(workspaces.len(), 2);
        assert_eq!(workspaces["1"]["output"], "eDP-1");
        let windows = parking.lot(AUTO_WINDOWS);
        assert_eq!(windows["10"]["title"], "win-10");
        assert_eq!(windows["10"]["is_focused"], true);

        // Activating workspace 2 focuses it and clears the other focus.
        tracker
            .apply_event(
                &parking,
                &Event::WorkspaceActivated {
                    id: 2,
                    focused: true,
                },
            )
            .unwrap();
        let workspaces = parking.lot(AUTO_WORKSPACES);
        assert_eq!(workspaces["2"]["is_active"], true);
        assert_eq!(workspaces["2"]["is_focused"], true);
        assert_eq!(workspaces["1"]["is_focused"], false);

        // Moving focus to window 11 clears window 10's focus.
        tracker
            .apply_event(
                &parking,
                &Event::WindowOpenedOrChanged {
                    window: window(11, 2, false),
                },
            )
            .unwrap();
        tracker
            .apply_event(&parking, &Event::WindowFocusChanged { id: Some(11) })
            .unwrap();
        let windows = parking.lot(AUTO_WINDOWS);
        assert_eq!(windows["10"]["is_focused"], false);
        assert_eq!(windows["11"]["is_focused"], true);

        // Closing window 10 removes it and clears workspace active_window_id.
        tracker
            .apply_event(&parking, &Event::WindowClosed { id: 10 })
            .unwrap();
        let windows = parking.lot(AUTO_WINDOWS);
        assert!(!windows.contains_key("10"));
        assert!(windows.contains_key("11"));
    }

    #[test]
    fn closing_a_window_prunes_stage_scratchpad_and_parker_records() {
        let parking = parking("prune");
        parking
            .replace_lot(
                STAGE_LOT,
                [(
                    "window:10".to_owned(),
                    json!({ "id": 10, "title": "staged" }),
                )]
                .into_iter()
                .collect(),
            )
            .unwrap();
        parking
            .replace_lot(
                SCRATCHPAD_LOT,
                [("term".to_owned(), json!({ "window": 10, "hidden": true }))]
                    .into_iter()
                    .collect(),
            )
            .unwrap();
        parking
            .replace_lot(
                DEFAULT_LOT,
                [("window:10".to_owned(), json!({ "id": 10 }))]
                    .into_iter()
                    .collect(),
            )
            .unwrap();

        let mut tracker = Tracker::new();
        tracker
            .apply_event(&parking, &Event::WindowClosed { id: 10 })
            .unwrap();

        assert!(parking.lot(STAGE_LOT).is_empty());
        assert!(parking.lot(SCRATCHPAD_LOT).is_empty());
        assert!(parking.lot(DEFAULT_LOT).is_empty());
    }

    #[test]
    fn rejects_nothing_and_ignores_unknown_events() {
        let parking = parking("ignore");
        let mut tracker = Tracker::new();
        tracker
            .apply_event(&parking, &Event::WindowClosed { id: 999 })
            .unwrap();
        assert!(parking.lot(AUTO_WINDOWS).is_empty());
    }

    #[test]
    fn streams_events_from_a_socket() {
        let dir = temp_path("stream");
        let socket_path = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();

        let server = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(request, Request::EventStream));

            let mut stream = stream;
            stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            stream
                .write_all(
                    serde_json::to_string(&Event::WorkspacesChanged {
                        workspaces: vec![workspace(7, "HDMI-1", true, true)],
                    })
                    .unwrap()
                    .as_bytes(),
                )
                .unwrap();
            stream.write_all(b"\n").unwrap();
            stream
                .write_all(
                    serde_json::to_string(&Event::WindowOpenedOrChanged {
                        window: window(70, 7, true),
                    })
                    .unwrap()
                    .as_bytes(),
                )
                .unwrap();
            stream.write_all(b"\n").unwrap();
            stream.flush().unwrap();
        });

        ready_rx.recv().unwrap();
        let parking = parking("stream-parking");
        let mut tracker = Tracker::new();
        let applied = track_stream(&socket_path, &parking, &mut tracker).unwrap();
        assert_eq!(applied, 2);
        server.join().unwrap();

        assert_eq!(parking.lot(AUTO_WORKSPACES)["7"]["output"], "HDMI-1");
        assert_eq!(parking.lot(AUTO_WINDOWS)["70"]["id"], 70);
    }

    #[test]
    fn parses_action_json() {
        let action = parse_action(&json!({ "action": { "FocusColumnRight": {} } })).unwrap();
        assert!(matches!(action, Action::FocusColumnRight {}));
        assert!(parse_action(&json!({})).is_err());
        assert!(parse_action(&json!({ "action": "nope" })).is_err());
    }

    #[test]
    fn compositor_queries_the_socket() {
        let dir = temp_path("version");
        let socket_path = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(request, Request::Version));
            let mut stream = stream;
            stream
                .write_all(b"{\"Ok\":{\"Version\":\"26.4-test\"}}\n")
                .unwrap();
            stream.flush().unwrap();
        });
        let compositor = Compositor::at(&socket_path);
        let value = compositor.call("version", &Value::Null).unwrap();
        assert_eq!(value, json!("26.4-test"));
        server.join().unwrap();
    }

    #[test]
    fn compositor_performs_actions() {
        let dir = temp_path("action");
        let socket_path = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(
                request,
                Request::Action(Action::FocusColumnRight {})
            ));
            let mut stream = stream;
            stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            stream.flush().unwrap();
        });
        let compositor = Compositor::at(&socket_path);
        let value = compositor
            .call("action", &json!({ "action": { "FocusColumnRight": {} } }))
            .unwrap();
        assert_eq!(value["handled"], true);
        server.join().unwrap();
    }

    #[test]
    fn swallowed_terminal_is_minimized_and_restored() {
        use std::sync::Arc;

        let dir = temp_path("swallow");
        let socket = dir.join("niri.sock");
        let server = fake_actions(&socket, 2);
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        let parent: Arc<dyn Fn(i32) -> Option<i32> + Send + Sync> = Arc::new(|pid| match pid {
            200 => Some(100),
            100 => Some(1),
            _ => None,
        });
        let swallow = Swallow::load_with_parent(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(&socket),
            parent,
        )
        .unwrap();
        swallow.call("enable", &serde_json::Value::Null).unwrap();

        let mut tracker = Tracker::with_swallow(swallow);
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![window_full(1, 1, false, 100, "alacritty", false)],
                },
            )
            .unwrap();
        tracker
            .apply_event(
                &parking,
                &Event::WindowOpenedOrChanged {
                    window: window_full(2, 1, false, 200, "myapp", false),
                },
            )
            .unwrap();

        let entries = parking.lot(super::SWALLOW_LOT);
        assert_eq!(entries["child:2"]["parent"], 1);

        tracker
            .apply_event(&parking, &Event::WindowClosed { id: 2 })
            .unwrap();
        assert!(parking.lot(super::SWALLOW_LOT).is_empty());

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(1) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(1) })
        ));
    }

    #[test]
    fn swallows_windows_from_the_initial_snapshot() {
        use std::sync::Arc;

        let dir = temp_path("swallow-initial");
        let socket = dir.join("niri.sock");
        let server = fake_actions(&socket, 2);
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        let parent: Arc<dyn Fn(i32) -> Option<i32> + Send + Sync> = Arc::new(|pid| match pid {
            200 => Some(100),
            100 => Some(1),
            _ => None,
        });
        let swallow = Swallow::load_with_parent(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(&socket),
            parent,
        )
        .unwrap();
        swallow.call("enable", &serde_json::Value::Null).unwrap();
        let mut tracker = Tracker::with_swallow(swallow);

        // The daemon can start after the terminal and its child already exist.
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![
                        window_full(1, 1, false, 100, "alacritty", false),
                        window_full(2, 1, false, 200, "myapp", false),
                    ],
                },
            )
            .unwrap();
        assert_eq!(parking.lot(super::SWALLOW_LOT)["child:2"]["parent"], 1);

        tracker
            .apply_event(&parking, &Event::WindowClosed { id: 2 })
            .unwrap();
        assert!(parking.lot(super::SWALLOW_LOT).is_empty());

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(1) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(1) })
        ));
    }

    #[test]
    fn initial_snapshot_reconciles_pairs_whose_child_is_gone() {
        use std::sync::Arc;

        let dir = temp_path("swallow-reconcile");
        let socket = dir.join("niri.sock");
        let server = fake_actions(&socket, 1);
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        parking
            .call(
                "park",
                &serde_json::json!({
                    "lot": super::SWALLOW_LOT,
                    "id": "child:2",
                    "value": { "child": 2, "parent": 1, "restore_on_exit": true }
                }),
            )
            .unwrap();
        let parent: Arc<dyn Fn(i32) -> Option<i32> + Send + Sync> = Arc::new(|_| Some(1));
        let swallow = Swallow::load_with_parent(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(&socket),
            parent,
        )
        .unwrap();
        let mut tracker = Tracker::with_swallow(swallow);

        // Only the minimized terminal survived the restart.
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![window_full(1, 1, false, 100, "alacritty", true)],
                },
            )
            .unwrap();
        assert!(parking.lot(super::SWALLOW_LOT).is_empty());

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::UnminimizeWindow { id: Some(1) })
        ));
    }

    #[test]
    fn swallow_pairs_survive_cross_workspace_child_and_parent_move() {
        use std::sync::Arc;

        let dir = temp_path("swallow-cross-workspace");
        let socket = dir.join("niri.sock");
        let server = fake_actions(&socket, 2);
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        let parent: Arc<dyn Fn(i32) -> Option<i32> + Send + Sync> = Arc::new(|pid| match pid {
            200 => Some(100),
            100 => Some(1),
            _ => None,
        });
        let swallow = Swallow::load_with_parent(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(&socket),
            parent,
        )
        .unwrap();
        swallow.call("enable", &serde_json::Value::Null).unwrap();
        let mut tracker = Tracker::with_swallow(swallow);

        tracker
            .apply_event(
                &parking,
                &Event::WorkspacesChanged {
                    workspaces: vec![
                        workspace(1, "eDP-1", true, true),
                        workspace(2, "HDMI-1", false, false),
                        workspace(3, "HDMI-1", false, false),
                    ],
                },
            )
            .unwrap();
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![window_full(1, 1, false, 100, "alacritty", false)],
                },
            )
            .unwrap();
        // The child opens on a different workspace and output.
        tracker
            .apply_event(
                &parking,
                &Event::WindowOpenedOrChanged {
                    window: window_full(2, 2, false, 200, "editor", false),
                },
            )
            .unwrap();
        let entry = &parking.lot(super::SWALLOW_LOT)["child:2"];
        assert_eq!(entry["child_output"], "HDMI-1");
        assert_eq!(entry["parent_output"], "eDP-1");

        // The minimized terminal moves; the pair follows its new context.
        tracker
            .apply_event(
                &parking,
                &Event::WindowOpenedOrChanged {
                    window: window_full(1, 3, false, 100, "alacritty", true),
                },
            )
            .unwrap();
        let entry = &parking.lot(super::SWALLOW_LOT)["child:2"];
        assert_eq!(entry["parent_workspace_id"], 3);
        assert_eq!(entry["parent_output"], "HDMI-1");

        tracker
            .apply_event(&parking, &Event::WindowClosed { id: 2 })
            .unwrap();
        assert!(parking.lot(super::SWALLOW_LOT).is_empty());

        let requests = server.join().unwrap();
        assert!(matches!(
            requests[0],
            Request::Action(Action::MinimizeWindow { id: Some(1) })
        ));
        assert!(matches!(
            requests[1],
            Request::Action(Action::UnminimizeWindow { id: Some(1) })
        ));
    }

    #[test]
    fn duplicate_window_ids_in_a_snapshot_swallow_once() {
        use std::sync::Arc;

        let dir = temp_path("swallow-duplicates");
        let socket = dir.join("niri.sock");
        let server = fake_actions(&socket, 1);
        let parking = Parking::load(dir.join("parking.json")).unwrap();
        let parent: Arc<dyn Fn(i32) -> Option<i32> + Send + Sync> = Arc::new(|pid| match pid {
            200 => Some(100),
            100 => Some(1),
            _ => None,
        });
        let swallow = Swallow::load_with_parent(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(&socket),
            parent,
        )
        .unwrap();
        swallow.call("enable", &serde_json::Value::Null).unwrap();
        let mut tracker = Tracker::with_swallow(swallow);

        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![
                        window_full(1, 1, false, 100, "alacritty", false),
                        window_full(1, 1, false, 100, "alacritty", false),
                        window_full(2, 1, false, 200, "editor", false),
                        window_full(2, 1, false, 200, "editor", false),
                    ],
                },
            )
            .unwrap();
        assert_eq!(parking.lot(super::SWALLOW_LOT).len(), 1);
        // One minimize for the one terminal, despite the duplicate ids.
        assert_eq!(server.join().unwrap().len(), 1);
    }

    #[test]
    fn window_cache_limit_evicts_oldest_ids() {
        let parking = parking("limit");
        let mut tracker = Tracker::new();
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![
                        window(10, 1, false),
                        window(20, 1, false),
                        window(30, 1, false),
                    ],
                },
            )
            .unwrap();
        tracker.enforce_window_limit(2);
        tracker.snapshot(&parking).unwrap();
        let windows = parking.lot(AUTO_WINDOWS);
        assert_eq!(
            windows.keys().cloned().collect::<Vec<_>>(),
            vec!["20", "30"]
        );
    }

    #[test]
    fn begin_stream_drops_state_from_the_previous_connection() {
        let parking = parking("begin-stream");
        let mut tracker = Tracker::new();
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![window(10, 1, false)],
                },
            )
            .unwrap();
        assert!(parking.lot(AUTO_WINDOWS).contains_key("10"));

        tracker.begin_stream(&parking).unwrap();
        assert!(parking.lot(AUTO_WINDOWS).is_empty());
        assert!(parking.lot(AUTO_WORKSPACES).is_empty());
    }

    /// A server that completes the event-stream handshake and then writes
    /// `body` verbatim before closing the connection.
    fn fake_event_stream(path: &PathBuf, body: String) -> std::thread::JoinHandle<()> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(request, Request::EventStream));
            let mut stream = stream;
            stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            stream.write_all(body.as_bytes()).unwrap();
            stream.flush().unwrap();
        })
    }

    #[test]
    fn event_stream_skips_malformed_and_unknown_lines() {
        let dir = temp_path("stream-malformed");
        let socket_path = dir.join("niri.sock");
        let event = serde_json::to_string(&Event::WorkspacesChanged {
            workspaces: vec![workspace(7, "HDMI-1", true, true)],
        })
        .unwrap();
        let body = format!("this is not json\n{{\"NoSuchEvent\":{{}}}}\n{event}\n");
        let server = fake_event_stream(&socket_path, body);
        let parking = parking("stream-malformed-parking");
        let mut tracker = Tracker::new();
        let applied = track_stream(&socket_path, &parking, &mut tracker).unwrap();
        assert_eq!(applied, 1);
        server.join().unwrap();
        assert_eq!(parking.lot(AUTO_WORKSPACES)["7"]["output"], "HDMI-1");
    }

    #[test]
    fn event_stream_handles_a_truncated_final_line() {
        let dir = temp_path("stream-truncated");
        let socket_path = dir.join("niri.sock");
        let event = serde_json::to_string(&Event::WindowOpenedOrChanged {
            window: window(70, 7, true),
        })
        .unwrap();
        let body = format!("{event}\n{{\"WindowClosed\":");
        let server = fake_event_stream(&socket_path, body);
        let parking = parking("stream-truncated-parking");
        let mut tracker = Tracker::new();
        let applied = track_stream(&socket_path, &parking, &mut tracker).unwrap();
        // The complete event is applied; the truncated line is skipped and the
        // connection still ends cleanly.
        assert_eq!(applied, 1);
        server.join().unwrap();
        assert!(parking.lot(AUTO_WINDOWS).contains_key("70"));
    }

    #[test]
    fn a_silent_event_stream_times_out() {
        let dir = temp_path("stream-silent");
        let socket_path = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut stream = stream;
            stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            stream.flush().unwrap();
            // Keep the connection open but silent until the client gives up.
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
        });

        let parking = parking("stream-silent-parking");
        let mut tracker = Tracker::new();
        let err = track_stream_with_timeout(
            &socket_path,
            &parking,
            &mut tracker,
            Duration::from_millis(100),
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);

        done_tx.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn a_silent_handshake_times_out() {
        let dir = temp_path("handshake-silent");
        let socket_path = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
            drop(stream);
        });

        let parking = parking("handshake-silent-parking");
        let mut tracker = Tracker::new();
        let err = track_stream_with_timeout(
            &socket_path,
            &parking,
            &mut tracker,
            Duration::from_millis(100),
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);

        done_tx.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn a_silent_compositor_triggers_reconnects() {
        let dir = temp_path("stream-reconnect");
        let socket_path = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = std::thread::spawn(move || {
            let mut held = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut stream = stream;
                stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
                stream.flush().unwrap();
                held.push(stream);
            }
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });

        let parking = parking("stream-reconnect-parking");
        let swallow = Swallow::load(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(dir.join("unused.sock")),
        )
        .unwrap();
        let mut connects = 0;
        run_tracker_loop(
            socket_path,
            parking,
            swallow,
            || connects += 1,
            |_| {},
            |_, _| {},
            TrackerTiming {
                socket_watch_interval: Duration::from_millis(50),
                ping_interval: Duration::from_millis(50),
                ping_timeout: Duration::from_millis(50),
                silence_backstop: Duration::from_secs(10),
            },
            Duration::from_millis(1),
            Some(2),
        );
        assert_eq!(connects, 2);
        server.join().unwrap();
    }

    #[test]
    fn idle_stream_with_an_unchanged_socket_stays_connected_across_pings() {
        let dir = temp_path("idle-ping");
        let socket_path = dir.join("loom-niri.wayland-1.100.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = std::thread::spawn(move || {
            let (event_stream, _) = listener.accept().unwrap();
            let mut event_reader = BufReader::new(event_stream.try_clone().unwrap());
            let mut line = String::new();
            event_reader.read_line(&mut line).unwrap();
            assert!(matches!(
                serde_json::from_str::<Request>(line.trim()).unwrap(),
                Request::EventStream
            ));
            let mut event_stream = event_stream;
            event_stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            event_stream.flush().unwrap();

            // One request connection serves every ping.
            let (ping_stream, _) = listener.accept().unwrap();
            let mut ping_reader = BufReader::new(ping_stream.try_clone().unwrap());
            let mut ping_writer = ping_stream;
            for _ in 0..3 {
                line.clear();
                ping_reader.read_line(&mut line).unwrap();
                assert!(matches!(
                    serde_json::from_str::<Request>(line.trim()).unwrap(),
                    Request::Version
                ));
                ping_writer
                    .write_all(b"{\"Ok\":{\"Version\":\"test\"}}\n")
                    .unwrap();
                ping_writer.flush().unwrap();
            }
            // Three answered pings later, let the tracker see EOF.
            drop(event_stream);
        });

        let parking = parking("idle-ping-parking");
        let mut tracker = Tracker::new();
        let timing = TrackerTiming {
            socket_watch_interval: Duration::from_millis(10),
            ping_interval: Duration::from_millis(20),
            ping_timeout: Duration::from_millis(100),
            silence_backstop: Duration::from_secs(10),
        };
        // If the watch reconnected on an unchanged path, or a ping failed,
        // this would return an error instead of EOF.
        let applied =
            track_stream_with_timing(&socket_path, &parking, &mut tracker, timing, |_| {}).unwrap();
        assert_eq!(applied, 0);
        server.join().unwrap();
    }

    #[test]
    fn failed_ping_reconnects_within_one_interval() {
        let dir = temp_path("failed-ping");
        let socket_path = dir.join("loom-niri.wayland-1.100.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (second_ping_tx, second_ping_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            // First event stream: handshake, then stay silent.
            let (event_stream, _) = listener.accept().unwrap();
            let mut event_reader = BufReader::new(event_stream.try_clone().unwrap());
            let mut line = String::new();
            event_reader.read_line(&mut line).unwrap();
            assert!(matches!(
                serde_json::from_str::<Request>(line.trim()).unwrap(),
                Request::EventStream
            ));
            let mut event_stream = event_stream;
            event_stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            event_stream.flush().unwrap();

            // Ping connection: answer once, read the next ping, then go mute.
            let (ping_stream, _) = listener.accept().unwrap();
            let worker = std::thread::spawn(move || {
                let mut reader = BufReader::new(ping_stream.try_clone().unwrap());
                let mut writer = ping_stream;
                for ping in 0.. {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        return;
                    }
                    assert!(matches!(
                        serde_json::from_str::<Request>(line.trim()).unwrap(),
                        Request::Version
                    ));
                    if ping == 0 {
                        writer
                            .write_all(b"{\"Ok\":{\"Version\":\"test\"}}\n")
                            .unwrap();
                        writer.flush().unwrap();
                    } else {
                        second_ping_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        return;
                    }
                }
            });

            // The tracker reconnects after the ping timeout. Answer that
            // event stream (and skip discovery probes) so the loop can exit.
            loop {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    continue;
                }
                assert!(matches!(
                    serde_json::from_str::<Request>(line.trim()).unwrap(),
                    Request::EventStream
                ));
                let mut stream = stream;
                stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
                stream.flush().unwrap();
                break;
            }
            worker.join().unwrap();
            drop(event_stream);
        });

        let parking = parking("failed-ping-parking");
        let swallow = Swallow::load(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(dir.join("unused.sock")),
        )
        .unwrap();
        let mut connects = 0;
        let start = Instant::now();
        run_tracker_loop(
            socket_path,
            parking,
            swallow,
            || connects += 1,
            |_| {},
            |_, _| {},
            TrackerTiming {
                socket_watch_interval: Duration::from_millis(10),
                ping_interval: Duration::from_millis(20),
                ping_timeout: Duration::from_millis(20),
                silence_backstop: Duration::from_secs(10),
            },
            Duration::from_millis(1),
            Some(2),
        );
        let elapsed = start.elapsed();
        assert_eq!(connects, 2);
        assert!(second_ping_rx.try_recv().is_ok());
        assert!(
            elapsed < Duration::from_secs(1),
            "ping failure took {elapsed:?}, not one interval"
        );
        release_tx.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn compositor_restart_changes_the_socket_path_and_reconnects() {
        let dir = temp_path("socket-watch");
        let first = dir.join("loom-niri.wayland-1.100.sock");
        let second = dir.join("loom-niri.wayland-1.200.sock");
        let listener = UnixListener::bind(&first).unwrap();
        let (second_done_tx, second_done_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (event_stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(event_stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(matches!(
                serde_json::from_str::<Request>(line.trim()).unwrap(),
                Request::EventStream
            ));
            let mut event_stream = event_stream;
            event_stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            event_stream.flush().unwrap();

            // A restarted compositor publishes a new pid-specific socket.
            let second_listener = UnixListener::bind(&second).unwrap();
            let second_server = std::thread::spawn(move || {
                loop {
                    let (stream, _) = second_listener.accept().unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        // Discovery's liveness probe.
                        continue;
                    }
                    assert!(matches!(
                        serde_json::from_str::<Request>(line.trim()).unwrap(),
                        Request::EventStream
                    ));
                    let mut stream = stream;
                    stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
                    stream.flush().unwrap();
                    second_done_tx.send(()).unwrap();
                    return;
                }
            });
            second_done_rx.recv().unwrap();
            second_server.join().unwrap();
            // Only now let the old stream die.
            drop(event_stream);
        });

        let parking = parking("socket-watch-parking");
        let swallow = Swallow::load(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(dir.join("unused.sock")),
        )
        .unwrap();
        let mut connects = 0;
        let start = Instant::now();
        run_tracker_loop(
            first,
            parking,
            swallow,
            || connects += 1,
            |_| {},
            |_, _| {},
            TrackerTiming {
                socket_watch_interval: Duration::from_millis(10),
                ping_interval: Duration::from_secs(10),
                ping_timeout: Duration::from_millis(50),
                silence_backstop: Duration::from_secs(10),
            },
            Duration::from_millis(1),
            Some(2),
        );
        let elapsed = start.elapsed();
        assert_eq!(connects, 2);
        assert!(
            elapsed < Duration::from_secs(1),
            "socket watch took {elapsed:?}"
        );
        server.join().unwrap();
    }

    #[test]
    fn stuck_stream_is_caught_by_the_ping_backstop() {
        let dir = temp_path("ping-backstop");
        let socket_path = dir.join("loom-niri.wayland-1.100.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = std::thread::spawn(move || {
            let (event_stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(event_stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut event_stream = event_stream;
            event_stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
            event_stream.flush().unwrap();

            // Keep answering pings on one request connection.
            let (ping_stream, _) = listener.accept().unwrap();
            let mut ping_reader = BufReader::new(ping_stream.try_clone().unwrap());
            let mut ping_writer = ping_stream;
            for _ in 0..50 {
                line.clear();
                if ping_reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                ping_writer
                    .write_all(b"{\"Ok\":{\"Version\":\"test\"}}\n")
                    .unwrap();
                ping_writer.flush().unwrap();
            }
            drop(event_stream);
        });

        let parking = parking("ping-backstop-parking");
        let mut tracker = Tracker::new();
        let timing = TrackerTiming {
            socket_watch_interval: Duration::from_millis(10),
            ping_interval: Duration::from_millis(20),
            ping_timeout: Duration::from_millis(100),
            silence_backstop: Duration::from_millis(100),
        };
        let start = Instant::now();
        let err = track_stream_with_timing(&socket_path, &parking, &mut tracker, timing, |_| {})
            .unwrap_err();
        let elapsed = start.elapsed();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(err.to_string().contains("backstop"), "{err}");
        assert!(
            elapsed < Duration::from_secs(1),
            "backstop took {elapsed:?}"
        );
        server.join().unwrap();
    }

    #[test]
    fn discovers_the_newest_live_compositor_socket() {
        let dir = temp_path("discover-socket");
        // A stale socket file from a crashed compositor is ignored.
        let stale = dir.join("loom-niri.wayland-1.111.sock");
        drop(UnixListener::bind(&stale).unwrap());
        // Unrelated sockets are ignored by name.
        let _other = UnixListener::bind(dir.join("loom-companion.sock")).unwrap();
        let live = dir.join("niri.wayland-1.222.sock");
        let _live = UnixListener::bind(&live).unwrap();

        assert_eq!(newest_live_socket(&dir), Some(live));
        assert!(newest_live_socket(&dir.join("missing")).is_none());
    }

    #[test]
    fn tracker_follows_a_replacement_socket_after_a_restart() {
        let dir = temp_path("follow-replacement");
        // The daemon was started against a socket that no longer exists.
        let stale_path = dir.join("loom-niri.wayland-1.100.sock");
        let live_path = dir.join("loom-niri.wayland-1.200.sock");
        let listener = UnixListener::bind(&live_path).unwrap();
        let server = std::thread::spawn(move || {
            loop {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    // Liveness probe from the socket scan; it sends no request.
                    continue;
                }
                let request: Request = serde_json::from_str(line.trim()).unwrap();
                assert!(matches!(request, Request::EventStream));
                let mut stream = stream;
                stream.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
                stream.flush().unwrap();
                return;
            }
        });

        let parking = parking("follow-replacement-parking");
        let swallow = Swallow::load(
            dir.join("swallow.json"),
            parking.clone(),
            Compositor::at(dir.join("unused.sock")),
        )
        .unwrap();
        let mut connects = 0;
        run_tracker_loop(
            stale_path,
            parking,
            swallow,
            || connects += 1,
            |_| {},
            |_, _| {},
            TrackerTiming {
                socket_watch_interval: Duration::from_millis(50),
                ping_interval: Duration::from_millis(50),
                ping_timeout: Duration::from_millis(50),
                silence_backstop: Duration::from_secs(10),
            },
            Duration::from_millis(1),
            Some(2),
        );
        assert_eq!(connects, 2);
        server.join().unwrap();
    }

    #[test]
    fn queries_and_reports_compositor_capabilities() {
        let dir = temp_path("capabilities");
        let socket_path = dir.join("niri.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                requests.push(serde_json::from_str::<Request>(line.trim()).unwrap());
                let response = json!({ "Ok": { "Capabilities": {
                    "sticky": true,
                    "virtual_outputs": true,
                    "isolated_outputs": true,
                    "hidden_workspaces": true,
                    "window_minimize": true,
                    "grid_overview": true,
                    "magnifier": true,
                    "carousel": true,
                    "vertical_axis": true,
                    "multi_action_binds": true,
                    "per_keyboard_config": true,
                    "float_above_fullscreen": true,
                    "svg_cursors": true,
                    "shake_to_enlarge": true,
                    "shaders": true,
                    "decoration_light": true,
                    "liquid_glass": true,
                    "hdr": true,
                    "vulkan": true,
                    "tearing": true,
                    "fifo": true,
                    "explicit_sync": true,
                    "pointer_warp": true,
                    "async_flips": true,
                    "screencopy": true,
                    "ext_image_copy_capture": true,
                    "screencast": true,
                    "screenshot": true,
                    "pick_color": true,
                    "agent_seat": false,
                    "kde_blur": true,
                    "kde_screenshot": true,
                    "kde_output_order": true,
                    "xdp_gnome_screencast": true,
                    "portal_screencast_selection": true
                } } });
                let mut stream = stream;
                stream
                    .write_all(serde_json::to_string(&response).unwrap().as_bytes())
                    .unwrap();
                stream.write_all(b"\n").unwrap();
                stream.flush().unwrap();
            }
            requests
        });

        let compositor = Compositor::at(&socket_path);
        let capabilities = compositor.capabilities().unwrap();
        assert!(capabilities.sticky);
        assert!(capabilities.vulkan);
        assert!(!capabilities.agent_seat);

        let value = Context::call(&compositor, "capabilities", &json!({})).unwrap();
        assert_eq!(value["hdr"], true);
        assert_eq!(value["agent_seat"], false);

        let requests = server.join().unwrap();
        assert!(matches!(requests[0], Request::Capabilities));
        assert!(matches!(requests[1], Request::Capabilities));
    }

    #[test]
    fn window_observer_reports_open_once_then_changes() {
        use std::sync::{Arc, Mutex};

        let parking = parking("window-observer");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorder = seen.clone();
        let mut tracker = Tracker::new().with_window_observer(move |kind, window| {
            recorder.lock().unwrap().push((kind, window.id));
        });

        // The first snapshot after connecting only seeds state.
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![window(1, 1, false)],
                },
            )
            .unwrap();
        assert!(seen.lock().unwrap().is_empty());

        // Later snapshots report genuinely new ids once, even when duplicated.
        tracker
            .apply_event(
                &parking,
                &Event::WindowsChanged {
                    windows: vec![
                        window(1, 1, false),
                        window(2, 1, false),
                        window(2, 1, false),
                    ],
                },
            )
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), [(WindowEventKind::Opened, 2)]);

        // A change to a known window is not a second open.
        let mut changed = window(2, 1, false);
        changed.title = Some("renamed".into());
        tracker
            .apply_event(&parking, &Event::WindowOpenedOrChanged { window: changed })
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [(WindowEventKind::Opened, 2), (WindowEventKind::Changed, 2)]
        );
    }
}
