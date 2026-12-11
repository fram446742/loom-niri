//! One place for finding and following the Loom compositor socket.
//!
//! The socket path carries the compositor pid (`loom-niri.wayland-1.<pid>.sock`),
//! so it changes whenever the compositor restarts. Tools that cache it must
//! re-resolve it, and tools that only need to talk to "the compositor" should
//! discover it here instead of hardcoding a path.
//!
//! [`SocketWatch`] is the shared piece: give it the socket you are connected
//! to, poll it cheaply, and it tells you once when the live socket moved so you
//! can reconnect immediately instead of waiting for a read timeout.

use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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

/// Follows the live compositor socket so a daemon notices a compositor
/// restart without waiting for a read timeout on the old connection.
///
/// Poll it on a short timer: a `stat`/readdir costs no round trip, and
/// [`SocketWatch::poll`] returns the new path exactly once when it moves.
#[derive(Debug, Clone)]
pub struct SocketWatch {
    current: PathBuf,
    runtime_dir: PathBuf,
    display: Option<String>,
}

impl SocketWatch {
    /// Watches `current` in the session's runtime directory.
    pub fn new(current: impl Into<PathBuf>) -> Option<Self> {
        Some(Self {
            current: current.into(),
            runtime_dir: runtime_dir()?,
            display: std::env::var("WAYLAND_DISPLAY")
                .ok()
                .filter(|display| !display.is_empty()),
        })
    }

    /// Explicit variant for tests and callers that already know the directory.
    pub fn with_dir(
        current: impl Into<PathBuf>,
        runtime_dir: impl Into<PathBuf>,
        display: Option<String>,
    ) -> Self {
        Self {
            current: current.into(),
            runtime_dir: runtime_dir.into(),
            display,
        }
    }

    /// The socket path currently being followed.
    pub fn current(&self) -> &Path {
        &self.current
    }

    /// Re-resolves the live socket. Returns the new path once when it moved.
    pub fn poll(&mut self) -> Option<PathBuf> {
        let live = select_socket(&self.runtime_dir, self.display.as_deref())?;
        if live == self.current {
            return None;
        }
        self.current = live.clone();
        Some(live)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-niri-connection-{tag}-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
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

    #[test]
    fn socket_watch_reports_a_moved_socket_once() {
        let dir = temp_dir("watch");
        let first = dir.join("loom-niri.wayland-1.10.sock");
        let _first = UnixListener::bind(&first).unwrap();
        let mut watch = SocketWatch::with_dir(&first, &dir, Some("wayland-1".to_owned()));
        assert_eq!(watch.poll(), None, "the socket has not moved");

        std::thread::sleep(Duration::from_millis(5));
        let second = dir.join("loom-niri.wayland-1.11.sock");
        let _second = UnixListener::bind(&second).unwrap();

        assert_eq!(watch.poll(), Some(second.clone()));
        assert_eq!(watch.current(), second);
        assert_eq!(watch.poll(), None, "reported once");
        fs::remove_dir_all(&dir).ok();
    }
}
