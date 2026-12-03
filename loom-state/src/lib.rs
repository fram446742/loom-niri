//! Event-driven cache of niri state for the Loom tools.
//!
//! One background thread owns the niri event stream and one request socket.
//! Callers get a snapshot and a coalesced change signal; window and workspace
//! state is event-driven, while outputs are refreshed on connect and by
//! [`StateClient::refresh_outputs`] (niri has no output event).
//! Reconnection is automatic, with the same backoff used by the other tools.

use std::collections::BTreeMap;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};
use std::{fs, thread};

use niri_ipc::socket::Socket;
use niri_ipc::{Event, Output, Request, Response, Window, Workspace};

const RETRY: Duration = Duration::from_secs(1);

/// A snapshot of the compositor state the tools need.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub outputs: BTreeMap<String, Output>,
    pub workspaces: Vec<Workspace>,
    pub windows: Vec<Window>,
}

impl State {
    /// The focused workspace, if any.
    pub fn focused_workspace(&self) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|workspace| workspace.is_focused)
    }

    /// The focused window, if any.
    pub fn focused_window(&self) -> Option<&Window> {
        self.windows.iter().find(|window| window.is_focused)
    }

    /// Windows on one workspace, in numeric id order.
    pub fn windows_on(&self, workspace_id: u64) -> Vec<&Window> {
        let mut windows: Vec<_> = self
            .windows
            .iter()
            .filter(|window| window.workspace_id == Some(workspace_id))
            .collect();
        windows.sort_by_key(|window| window.id);
        windows
    }

    /// Workspaces on one output, in niri index order.
    pub fn workspaces_on(&self, output: &str) -> Vec<&Workspace> {
        let mut workspaces: Vec<_> = self
            .workspaces
            .iter()
            .filter(|workspace| workspace.output.as_deref() == Some(output))
            .collect();
        workspaces.sort_by_key(|workspace| workspace.idx);
        workspaces
    }
}

/// A live view of niri state.
pub struct StateClient {
    state: Arc<RwLock<State>>,
    changes: Receiver<()>,
    notify: SyncSender<()>,
    connected: Arc<AtomicBool>,
    path: PathBuf,
}

/// The compositor socket selected by the environment, or the newest live
/// `loom-niri.wayland-*.<pid>.sock` / `niri.wayland-*.<pid>.sock`.
///
/// TUI and CLI tools are often launched from a shell that did not inherit
/// `NIRI_SOCKET`; discovering the socket makes them work without manual setup.
/// `WAYLAND_DISPLAY` selects the matching session when several are running.
pub fn default_socket_path() -> Option<PathBuf> {
    for variable in [
        niri_ipc::socket::SOCKET_PATH_ENV,
        niri_ipc::socket::LOOM_SOCKET_PATH_ENV,
    ] {
        if let Some(path) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
            return Some(PathBuf::from(path));
        }
    }

    let display = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|display| !display.is_empty());
    select_socket(&runtime_dir()?, display.as_deref())
}

fn runtime_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    // No libc dependency: /proc/self is owned by the current user on Linux.
    let uid = fs::metadata("/proc/self").ok()?.uid();
    Some(PathBuf::from(format!("/run/user/{uid}")))
}

/// Picks the newest live socket, preferring the one for `WAYLAND_DISPLAY`.
fn select_socket(dir: &Path, display: Option<&str>) -> Option<PathBuf> {
    let mut matching: Option<(SystemTime, PathBuf)> = None;
    let mut any: Option<(SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(socket_display) = socket_display(name) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.file_type().is_socket() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let path = entry.path();
        // A leftover socket file from a crashed session is not live.
        if UnixStream::connect(&path).is_err() {
            continue;
        }
        if any.as_ref().is_none_or(|(time, _)| modified > *time) {
            any = Some((modified, path.clone()));
        }
        if Some(socket_display) == display
            && matching.as_ref().is_none_or(|(time, _)| modified > *time)
        {
            matching = Some((modified, path));
        }
    }
    matching.or(any).map(|(_, path)| path)
}

/// `loom-niri.wayland-1.123.sock` -> `wayland-1`.
fn socket_display(name: &str) -> Option<&str> {
    let rest = name.strip_suffix(".sock")?;
    let rest = rest
        .strip_prefix("loom-niri.")
        .or_else(|| rest.strip_prefix("niri."))?;
    let (display, pid) = rest.rsplit_once('.')?;
    pid.parse::<u32>().ok()?;
    Some(display)
}

impl StateClient {
    /// Connects to the socket selected by `NIRI_SOCKET` / `LOOM_NIRI_SOCKET`.
    pub fn connect() -> Result<Self, String> {
        let socket = default_socket_path().ok_or_else(|| {
            "no niri socket found (NIRI_SOCKET or /run/user/*/loom-niri.wayland-*.sock)".to_owned()
        })?;
        Ok(Self::connect_to(socket))
    }

    /// Connects to an explicit socket path and starts the reader thread.
    pub fn connect_to(path: PathBuf) -> Self {
        let state = Arc::new(RwLock::new(State::default()));
        let (sender, changes) = sync_channel(1);
        let connected = Arc::new(AtomicBool::new(false));
        let thread_state = Arc::clone(&state);
        let thread_connected = Arc::clone(&connected);
        let name = path.clone();
        let thread_path = path.clone();
        let thread_sender = sender.clone();
        thread::Builder::new()
            .name("loom-state".to_owned())
            .spawn(move || run(thread_path, thread_state, thread_connected, thread_sender))
            .unwrap_or_else(|err| panic!("cannot start loom-state reader for {name:?}: {err}"));
        Self {
            state,
            changes,
            notify: sender,
            connected,
            path,
        }
    }

    /// Current snapshot.
    pub fn snapshot(&self) -> State {
        self.state
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Re-queries outputs and updates the snapshot. Returns false when the
    /// compositor cannot be reached. Call after changing HDR/brightness state:
    /// niri emits no output event, so the cache cannot learn about it otherwise.
    pub fn refresh_outputs(&self) -> bool {
        let Ok(mut socket) = Socket::connect_to(&self.path) else {
            return false;
        };
        let Some(outputs) = request_outputs(&mut socket) else {
            return false;
        };
        self.state
            .write()
            .unwrap_or_else(|err| err.into_inner())
            .outputs = outputs;
        let _ = self.notify.try_send(());
        true
    }

    /// Coalesced, non-blocking change signal. A closed channel means the client is gone.
    pub fn try_recv(&self) -> Option<()> {
        self.changes.try_recv().ok()
    }

    /// Whether the reader currently has a live compositor connection.
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }
}

fn run(
    path: PathBuf,
    state: Arc<RwLock<State>>,
    connected: Arc<AtomicBool>,
    sender: SyncSender<()>,
) {
    loop {
        if session(&path, &state, &connected, &sender).is_ok() {
            return;
        }
        connected.store(false, Ordering::Relaxed);
        let _ = sender.try_send(());
        thread::sleep(RETRY);
    }
}

fn session(
    path: &Path,
    state: &Arc<RwLock<State>>,
    connected: &AtomicBool,
    sender: &SyncSender<()>,
) -> Result<(), String> {
    let mut query = Socket::connect_to(path).map_err(|err| format!("{err}"))?;

    if let Some(outputs) = request_outputs(&mut query) {
        state.write().unwrap_or_else(|err| err.into_inner()).outputs = outputs;
    }
    if let Some(workspaces) = request_workspaces(&mut query) {
        state
            .write()
            .unwrap_or_else(|err| err.into_inner())
            .workspaces = workspaces;
    }
    if let Some(windows) = request_windows(&mut query) {
        state.write().unwrap_or_else(|err| err.into_inner()).windows = windows;
    }

    let mut events = Socket::connect_to(path).map_err(|err| format!("{err}"))?;
    match events.send(Request::EventStream) {
        Ok(Ok(Response::Handled)) => {}
        Ok(Ok(other)) => return Err(format!("unexpected EventStream response: {other:?}")),
        Ok(Err(message)) => return Err(message),
        Err(err) => return Err(format!("{err}")),
    }

    connected.store(true, Ordering::Relaxed);
    let _ = sender.try_send(());
    let mut read = events.read_events();
    loop {
        let event = read().map_err(|err| format!("{err}"))?;
        let mut guard = state.write().unwrap_or_else(|err| err.into_inner());
        apply_event(&mut guard, event);
        drop(guard);
        let _ = sender.try_send(());
    }
}

fn request_outputs(socket: &mut Socket) -> Option<BTreeMap<String, Output>> {
    match socket.send(Request::Outputs) {
        Ok(Ok(Response::Outputs(outputs))) => Some(outputs.into_iter().collect()),
        _ => None,
    }
}

fn request_workspaces(socket: &mut Socket) -> Option<Vec<Workspace>> {
    match socket.send(Request::Workspaces) {
        Ok(Ok(Response::Workspaces(workspaces))) => Some(workspaces),
        _ => None,
    }
}

fn request_windows(socket: &mut Socket) -> Option<Vec<Window>> {
    match socket.send(Request::Windows) {
        Ok(Ok(Response::Windows(windows))) => Some(windows),
        _ => None,
    }
}

/// Applies one event to a snapshot. Public so tools and tests can reuse the
/// reducer without opening a socket.
pub fn apply_event(state: &mut State, event: Event) {
    match event {
        Event::WorkspacesChanged { workspaces } => state.workspaces = workspaces,
        Event::WindowsChanged { windows } => state.windows = windows,
        Event::WorkspaceActivated { id, focused } => {
            let output = state
                .workspaces
                .iter()
                .find(|workspace| workspace.id == id)
                .and_then(|workspace| workspace.output.clone());
            for workspace in &mut state.workspaces {
                if workspace.id == id {
                    workspace.is_active = true;
                    if focused {
                        workspace.is_focused = true;
                    }
                } else if focused {
                    workspace.is_active = false;
                    workspace.is_focused = false;
                } else if workspace.output == output {
                    workspace.is_active = false;
                }
            }
        }
        Event::WorkspaceActiveWindowChanged {
            workspace_id,
            active_window_id,
        } => {
            if let Some(workspace) = state
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == workspace_id)
            {
                workspace.active_window_id = active_window_id;
            }
        }
        Event::WindowOpenedOrChanged { window } => {
            if let Some(existing) = state.windows.iter_mut().find(|item| item.id == window.id) {
                *existing = window;
            } else {
                state.windows.push(window);
            }
        }
        Event::WindowClosed { id } => state.windows.retain(|window| window.id != id),
        Event::WindowFocusChanged { id } => {
            for window in &mut state.windows {
                window.is_focused = Some(window.id) == id;
            }
        }
        Event::WindowFocusTimestampChanged {
            id,
            focus_timestamp,
        } => {
            if let Some(window) = state.windows.iter_mut().find(|window| window.id == id) {
                window.focus_timestamp = focus_timestamp;
            }
        }
        Event::WindowUrgencyChanged { id, urgent } => {
            if let Some(window) = state.windows.iter_mut().find(|window| window.id == id) {
                window.is_urgent = urgent;
            }
        }
        Event::WindowMinimizedChanged { id, is_minimized } => {
            if let Some(window) = state.windows.iter_mut().find(|window| window.id == id) {
                window.is_minimized = is_minimized;
            }
        }
        Event::WindowLayoutsChanged { changes } => {
            for (id, layout) in changes {
                if let Some(window) = state.windows.iter_mut().find(|window| window.id == id) {
                    window.layout = layout;
                }
            }
        }
        Event::WorkspaceUrgencyChanged { id, urgent } => {
            if let Some(workspace) = state.workspaces.iter_mut().find(|w| w.id == id) {
                workspace.is_urgent = urgent;
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use niri_ipc::{Event, WindowLayout};

    use super::*;

    fn workspace(id: u64, output: &str, focused: bool) -> Workspace {
        Workspace {
            id,
            idx: id as u8,
            name: None,
            output: Some(output.to_owned()),
            is_active: focused,
            is_focused: focused,
            is_urgent: false,
            active_window_id: None,
            is_hidden: false,
        }
    }

    fn window(id: u64) -> Window {
        Window {
            id,
            title: Some("test".into()),
            app_id: Some("app".into()),
            pid: None,
            workspace_id: Some(1),
            is_focused: true,
            is_floating: false,
            is_sticky: false,
            is_urgent: false,
            is_minimized: false,
            is_agent: false,
            content_type: None,
            tearing_allowed: false,
            layout: WindowLayout {
                pos_in_scrolling_layout: None,
                tile_size: (0., 0.),
                window_size: (0, 0),
                tile_pos_in_workspace_view: None,
                window_offset_in_tile: (0., 0.),
            },
            focus_timestamp: None,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-state-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn replacing_workspaces_and_windows_keeps_the_snapshot_consistent() {
        let mut state = State::default();
        apply_event(
            &mut state,
            Event::WorkspacesChanged {
                workspaces: vec![workspace(1, "eDP-1", true), workspace(2, "HDMI-1", false)],
            },
        );
        assert_eq!(state.focused_workspace().unwrap().id, 1);

        apply_event(
            &mut state,
            Event::WorkspaceActivated {
                id: 2,
                focused: true,
            },
        );
        assert_eq!(state.focused_workspace().unwrap().id, 2);
        assert!(!state.workspaces[0].is_focused);
    }

    #[test]
    fn window_events_upsert_and_remove() {
        let mut state = State::default();
        let window = window(7);
        apply_event(
            &mut state,
            Event::WindowOpenedOrChanged {
                window: window.clone(),
            },
        );
        assert_eq!(state.windows.len(), 1);
        let mut changed = window;
        changed.title = Some("changed".into());
        apply_event(&mut state, Event::WindowOpenedOrChanged { window: changed });
        assert_eq!(state.windows.len(), 1);
        assert_eq!(state.windows[0].title.as_deref(), Some("changed"));
        apply_event(&mut state, Event::WindowClosed { id: 7 });
        assert!(state.windows.is_empty());
    }

    #[test]
    fn layout_and_minimize_events_update_existing_windows() {
        let mut state = State::default();
        state.windows.push(window(7));

        let layout = WindowLayout {
            pos_in_scrolling_layout: Some((2, 3)),
            tile_size: (800., 600.),
            window_size: (780, 580),
            tile_pos_in_workspace_view: Some((10., 20.)),
            window_offset_in_tile: (10., 10.),
        };
        apply_event(
            &mut state,
            Event::WindowLayoutsChanged {
                changes: vec![(7, layout.clone())],
            },
        );
        assert_eq!(state.windows[0].layout, layout);

        apply_event(
            &mut state,
            Event::WindowMinimizedChanged {
                id: 7,
                is_minimized: true,
            },
        );
        assert!(state.windows[0].is_minimized);
        apply_event(
            &mut state,
            Event::WindowMinimizedChanged {
                id: 7,
                is_minimized: false,
            },
        );
        assert!(!state.windows[0].is_minimized);

        // Events for windows that disappeared in the meantime are ignored.
        apply_event(
            &mut state,
            Event::WindowLayoutsChanged {
                changes: vec![(99, layout)],
            },
        );
    }

    #[test]
    fn socket_names_expose_the_wayland_display() {
        assert_eq!(
            socket_display("loom-niri.wayland-1.7191.sock"),
            Some("wayland-1")
        );
        assert_eq!(socket_display("niri.wayland-2.42.sock"), Some("wayland-2"));
        assert_eq!(socket_display("other.wayland-1.2.sock"), None);
        assert_eq!(socket_display("loom-niri.wayland-1.7191.notsock"), None);
    }

    #[test]
    fn select_socket_requires_a_listener_and_prefers_the_display() {
        let dir = temp_dir("select");
        let target = dir.join("loom-niri.wayland-1.10.sock");
        let _target = UnixListener::bind(&target).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let other = dir.join("niri.wayland-2.11.sock");
        let _other = UnixListener::bind(&other).unwrap();
        // A stale socket file from a crashed session has no listener.
        let dead = dir.join("loom-niri.wayland-1.12.sock");
        fs::write(&dead, b"").unwrap();

        assert_eq!(select_socket(&dir, Some("wayland-1")), Some(target));
        let fallback = select_socket(&dir, Some("wayland-9")).unwrap();
        assert_eq!(fallback, other);
        fs::remove_dir_all(&dir).ok();
    }
}
