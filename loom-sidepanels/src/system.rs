//! Everything the panel modules touch outside the process.
//!
//! Modules never reach for the filesystem or a child process directly: they go
//! through [`Env`]. That keeps every formatter testable with synthetic inputs and
//! lets the Wayland daemon share one implementation.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// Side effects used by module evaluation and click actions.
pub trait Env {
    /// Runs `sh -c command` and returns its first output line, trimmed.
    fn command_line(&mut self, command: &str) -> Option<String>;

    /// Spawns `sh -c command` detached from the panel.
    fn spawn(&mut self, command: &str) -> Result<(), String>;

    /// Reads a UTF-8 file, e.g. a `/proc` or `/sys` entry.
    fn read_file(&mut self, path: &str) -> Option<String>;

    /// Lists directory entry names, e.g. `/sys/class/power_supply`.
    fn list_dir(&mut self, path: &str) -> Vec<String>;

    /// Sends one request to niri's IPC socket and returns the reply.
    fn niri(&mut self, request: &Value) -> Option<Value>;

    /// Seconds since the Unix epoch.
    fn unix_time(&mut self) -> i64;

    /// UTC offset in seconds that applies at `unix`.
    fn utc_offset_secs(&mut self, unix: i64) -> i64;
}

/// Environment backed by the real system.
#[derive(Debug, Default)]
pub struct RealEnv {
    /// Window the bar had focused before the pointer entered its layer
    /// surface, exported so stack commands can act on it.
    window: Option<u64>,
}

impl RealEnv {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_window(window: Option<u64>) -> Self {
        Self { window }
    }
}

/// Rows are refreshed on the Wayland event loop, so a helper command that
/// never exits would freeze the whole panel. Kill it after this long.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

/// Runs `sh -c command` and returns its first output line. The command runs
/// in its own process group so a hung helper (and anything it spawned) can be
/// killed without leaving the bar blocked on a pipe.
fn command_first_line(command: &str, timeout: Duration) -> Option<String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let pid = child.id() as i32;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = child.wait_with_output().ok()?;
                if !status.success() {
                    return None;
                }
                return String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .next()
                    .map(|line| line.trim().to_owned());
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                // Not reaped yet, so the pid is still our process group.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
                let _ = child.wait();
                return None;
            }
            Err(_) => {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
                let _ = child.wait();
                return None;
            }
        }
    }
}

impl Env for RealEnv {
    fn command_line(&mut self, command: &str) -> Option<String> {
        command_first_line(command, COMMAND_TIMEOUT)
    }

    fn spawn(&mut self, command: &str) -> Result<(), String> {
        let mut shell = Command::new("sh");
        shell
            .arg("-c")
            .arg(command)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Keep stderr: a failing row command (e.g. a disabled stack
            // panel) is otherwise invisible.
            .stderr(Stdio::inherit());
        if let Some(window) = self.window {
            shell.env("LOOM_SIDEPANELS_WINDOW", window.to_string());
        }
        let mut child = shell
            .spawn()
            .map_err(|err| format!("cannot run `{command}`: {err}"))?;
        // Reap the child from a thread: dropping the handle without waiting
        // leaves a zombie behind on every click.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    fn read_file(&mut self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn list_dir(&mut self, path: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(Path::new(path)) else {
            return Vec::new();
        };
        let mut entries: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        entries
    }

    fn niri(&mut self, request: &Value) -> Option<Value> {
        crate::niri::request(request)
    }

    fn unix_time(&mut self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0)
    }

    fn utc_offset_secs(&mut self, unix: i64) -> i64 {
        local_offset_secs(unix)
    }
}

#[cfg(unix)]
fn local_offset_secs(unix: i64) -> i64 {
    let time = unix as libc::time_t;
    // SAFETY: `localtime_r` writes into a valid `tm` we own and does not retain
    // the pointer. The result is only used immediately.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&time, &mut tm).is_null() {
            0
        } else {
            tm.tm_gmtoff as i64
        }
    }
}

#[cfg(not(unix))]
fn local_offset_secs(_unix: i64) -> i64 {
    0
}

/// Reads one newline-terminated JSON reply from an already connected stream.
pub(crate) fn read_reply(stream: impl std::io::Read) -> std::io::Result<Value> {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    serde_json::from_str(&line).map_err(std::io::Error::other)
}

/// Writes one JSON request line.
pub(crate) fn write_request(mut stream: impl Write, request: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(request).map_err(std::io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

#[cfg(test)]
pub(crate) mod mock {
    //! Deterministic environment for model tests.

    use std::cell::RefCell;
    use std::collections::{BTreeMap, VecDeque};

    use serde_json::Value;

    use super::Env;

    #[derive(Debug, Default)]
    pub struct MockEnv {
        pub commands: BTreeMap<String, String>,
        pub files: BTreeMap<String, String>,
        pub dirs: BTreeMap<String, Vec<String>>,
        pub replies: BTreeMap<String, Value>,
        pub spawned: RefCell<Vec<String>>,
        pub niri_requests: RefCell<Vec<Value>>,
        pub unix: i64,
        pub offset: i64,
        pub command_queue: RefCell<VecDeque<Option<String>>>,
    }

    impl MockEnv {
        pub fn new(unix: i64) -> Self {
            Self {
                unix,
                ..Self::default()
            }
        }

        pub fn file(mut self, path: &str, contents: &str) -> Self {
            self.files.insert(path.to_owned(), contents.to_owned());
            self
        }

        pub fn dir(mut self, path: &str, entries: &[&str]) -> Self {
            self.dirs.insert(
                path.to_owned(),
                entries.iter().map(|entry| (*entry).to_owned()).collect(),
            );
            self
        }

        pub fn command(mut self, command: &str, output: &str) -> Self {
            self.commands.insert(command.to_owned(), output.to_owned());
            self
        }

        pub fn reply(mut self, request: &str, reply: Value) -> Self {
            self.replies.insert(request.to_owned(), reply);
            self
        }

        pub fn spawned(&self) -> Vec<String> {
            self.spawned.borrow().clone()
        }

        pub fn niri_requests(&self) -> Vec<Value> {
            self.niri_requests.borrow().clone()
        }
    }

    impl Env for MockEnv {
        fn command_line(&mut self, command: &str) -> Option<String> {
            if let Some(next) = self.command_queue.borrow_mut().pop_front() {
                return next;
            }
            self.commands.get(command).cloned()
        }

        fn spawn(&mut self, command: &str) -> Result<(), String> {
            self.spawned.borrow_mut().push(command.to_owned());
            Ok(())
        }

        fn read_file(&mut self, path: &str) -> Option<String> {
            self.files.get(path).cloned()
        }

        fn list_dir(&mut self, path: &str) -> Vec<String> {
            self.dirs.get(path).cloned().unwrap_or_default()
        }

        fn niri(&mut self, request: &Value) -> Option<Value> {
            self.niri_requests.borrow_mut().push(request.clone());
            let key = match request {
                Value::String(name) => name.clone(),
                other => other.to_string(),
            };
            self.replies.get(&key).cloned().or_else(|| {
                // Actions and unconfigured reads succeed by default.
                Some(serde_json::json!({ "Ok": "Handled" }))
            })
        }

        fn unix_time(&mut self) -> i64 {
            self.unix
        }

        fn utc_offset_secs(&mut self, _unix: i64) -> i64 {
            self.offset
        }
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn returns_the_first_line_of_short_commands() {
        assert_eq!(
            command_first_line("printf 'hello\\nworld\\n'", Duration::from_secs(1)),
            Some("hello".to_owned())
        );
        assert_eq!(command_first_line("exit 3", Duration::from_secs(1)), None);
    }

    #[test]
    fn kills_a_hung_command_instead_of_blocking_the_panel() {
        let start = Instant::now();
        let result = command_first_line("sleep 60", Duration::from_millis(150));
        assert_eq!(result, None);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "timed-out command took {:?}",
            start.elapsed()
        );
    }
}
