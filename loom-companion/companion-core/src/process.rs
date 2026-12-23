//! Bounded, deadline-aware external command execution.
//!
//! Every helper spawns the command in its own process group, drains stdout and
//! stderr into capped buffers, and enforces a hard deadline. When a command is
//! killed (timeout, or after its leader exits) the whole group is signalled, so
//! background descendants that inherited the pipes cannot block the reader
//! threads forever.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Bytes captured per stream before the output is truncated.
pub const MAX_CAPTURE_BYTES: usize = 64 * 1024;

const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Outcome of one bounded command execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// The deadline passed while `kill_on_timeout` was false; the command is
    /// still running in the background and was not reaped.
    pub still_running: bool,
    pub duration_ms: u64,
}

impl CommandResult {
    fn spawn_error(message: String, elapsed: Duration) -> Self {
        Self {
            success: false,
            code: None,
            stdout: String::new(),
            stderr: message,
            timed_out: false,
            still_running: false,
            duration_ms: elapsed.as_millis() as u64,
        }
    }
}

/// Runs `command` through `sh -c` with `envs` set on top of the inherited
/// environment.
///
/// When `kill_on_timeout` is true, the process group is killed at the deadline.
/// When it is false (user-configured commands that may legitimately run for a
/// long time, such as a screen locker) the call returns `still_running` instead
/// and the command keeps running.
pub fn run_shell(
    command: &str,
    timeout: Duration,
    envs: &[(String, String)],
    kill_on_timeout: bool,
) -> CommandResult {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    run(cmd, timeout, envs, kill_on_timeout)
}

/// Runs `command` through `sh -c` with `input` written to its stdin and the
/// whole process group killed at the deadline.
///
/// This is [`run_shell`] plus stdin, for commands that read their arguments
/// from a pipe (a menu such as `dmenu` or `fzf`).
pub fn run_shell_with_input(
    command: &str,
    input: &[u8],
    timeout: Duration,
    envs: &[(String, String)],
) -> CommandResult {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    run_with_input(cmd, Some(input), timeout, envs, true)
}

/// Runs a program with arguments, killing it at the deadline.
pub fn run_program(program: &str, args: &[&str], timeout: Duration) -> CommandResult {
    let mut cmd = Command::new(program);
    cmd.args(args);
    run(cmd, timeout, &[], true)
}

/// Starts `program` with `args`, detached from the caller, and returns its pid.
///
/// Unlike [`run_program`] this never waits or kills: a scratchpad spawn is a
/// long-lived window (a terminal), so a deadline would close it. The child gets
/// its own process group and null stdio, so it outlives the daemon and never
/// holds the daemon's pipes; a reaper thread collects it when it exits.
pub fn spawn_program(program: &str, args: &[String]) -> Result<u32, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|err| format!("cannot spawn `{program}`: {err}"))?;
    let pid = child.id();
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

fn run(
    command: Command,
    timeout: Duration,
    envs: &[(String, String)],
    kill_on_timeout: bool,
) -> CommandResult {
    run_with_input(command, None, timeout, envs, kill_on_timeout)
}

fn run_with_input(
    mut command: Command,
    input: Option<&[u8]>,
    timeout: Duration,
    envs: &[(String, String)],
    kill_on_timeout: bool,
) -> CommandResult {
    let started = Instant::now();
    command
        .envs(envs.iter().map(|(key, value)| (key, value)))
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Own process group so a timeout can kill the whole tree. `sh -c
        // 'sleep 10'` may fork the sleep instead of exec'ing it, and killing
        // only the shell leaves the sleep holding the pipes open.
        .process_group(0);

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return CommandResult::spawn_error(
                format!("cannot spawn command: {err}"),
                started.elapsed(),
            );
        }
    };

    // The writer drops stdin when it finishes, so the child sees EOF even when
    // it exits before consuming the whole input (the write then fails, ignored).
    let stdin_writer = input.map(|input| {
        let mut stdin = child
            .stdin
            .take()
            .expect("stdin is piped when input is set");
        let input = input.to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    });
    // The readers publish into shared slots so a timed-out call can take what
    // arrived without joining a thread a stray pipe holder keeps blocked.
    let stdout = Arc::new(Mutex::new(String::new()));
    let stderr = Arc::new(Mutex::new(String::new()));
    let stdout_reader = {
        let slot = Arc::clone(&stdout);
        let pipe = child.stdout.take();
        thread::spawn(move || *slot.lock().unwrap() = read_capped(pipe))
    };
    let stderr_reader = {
        let slot = Arc::clone(&stderr);
        let pipe = child.stderr.take();
        thread::spawn(move || *slot.lock().unwrap() = read_capped(pipe))
    };

    let timeout = timeout.max(Duration::from_millis(1));
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // The leader is gone. Kill anything it left behind that still
                // holds the pipe ends, otherwise the reader joins below can
                // block for the lifetime of a stray background process.
                kill_group(child.id());
                break Some(status);
            }
            Ok(None) if started.elapsed() >= timeout => {
                timed_out = true;
                if kill_on_timeout {
                    kill_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                }
                break None;
            }
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(_) => {
                kill_group(child.id());
                let _ = child.kill();
                break child.wait().ok();
            }
        }
    };

    if timed_out && !kill_on_timeout {
        // Return without waiting for the command or its pipes. A detached
        // reaper prevents a zombie when it eventually exits; the reader
        // threads stop once the process closes the pipes.
        drop(stdin_writer);
        thread::spawn(move || {
            let _ = child.wait();
        });
        return CommandResult {
            success: false,
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            timed_out: true,
            still_running: true,
            duration_ms: started.elapsed().as_millis() as u64,
        };
    }

    if let Some(writer) = stdin_writer {
        if timed_out {
            // The command may have left a descendant outside the killed group
            // that still holds the stdin pipe open (a menu that forked a
            // helper). Joining would block past the deadline, so detach: the
            // writer stops when the last reader closes the pipe.
            drop(writer);
        } else {
            let _ = writer.join();
        }
    }
    // A timed-out command may have left a descendant outside the killed group
    // holding the pipes open (same as the stdin writer above), so joining
    // would block past the deadline: detach and keep what was read so far.
    if !timed_out {
        let _ = stdout_reader.join();
        let _ = stderr_reader.join();
    }
    let stdout = std::mem::take(&mut *stdout.lock().unwrap());
    let stderr = std::mem::take(&mut *stderr.lock().unwrap());
    CommandResult {
        success: status.is_some_and(|status| status.success()) && !timed_out,
        code: status.and_then(|status| status.code()),
        stdout,
        stderr,
        timed_out,
        still_running: false,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

/// Kills `pid`'s process group. The leader is always the group leader because
/// it was spawned with `process_group(0)`.
fn kill_group(pid: u32) {
    // SAFETY: `kill` is async-signal-safe; a negative pid targets the process
    // group led by `pid`.
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

/// Drains a stream, keeping at most [`MAX_CAPTURE_BYTES`] and marking the rest
/// as truncated. Draining continues past the cap so the child never blocks on
/// a full pipe.
fn read_capped(pipe: Option<impl Read>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut stored = Vec::with_capacity(8 * 1024);
    let mut buffer = [0u8; 8 * 1024];
    let mut truncated = false;
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let room = MAX_CAPTURE_BYTES.saturating_sub(stored.len());
                if room > 0 {
                    stored.extend_from_slice(&buffer[..read.min(room)]);
                }
                if read > room {
                    truncated = true;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let mut text = String::from_utf8_lossy(&stored).into_owned();
    if truncated {
        text.push_str("\n…[output truncated]");
    }
    text
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn captures_output_and_exit_status() {
        let result = run_shell(
            "printf out; printf err >&2; exit 3",
            Duration::from_secs(5),
            &[],
            true,
        );
        assert_eq!(result.stdout, "out");
        assert_eq!(result.stderr, "err");
        assert_eq!(result.code, Some(3));
        assert!(!result.success);
        assert!(!result.timed_out);
    }

    #[test]
    fn feeds_input_to_the_command() {
        let result = run_shell_with_input("cat", b"hello\nworld\n", Duration::from_secs(5), &[]);
        assert!(result.success, "{result:?}");
        assert_eq!(result.stdout, "hello\nworld\n");
    }

    #[test]
    fn kills_a_long_command_at_the_deadline() {
        let started = Instant::now();
        let result = run_shell("sleep 10", Duration::from_millis(50), &[], true);
        assert!(result.timed_out);
        assert!(!result.success);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn kills_background_pipe_holders_after_the_leader_exits() {
        let started = Instant::now();
        let result = run_shell("sleep 10 & printf done", Duration::from_secs(5), &[], true);
        assert!(!result.timed_out, "{result:?}");
        assert_eq!(result.stdout, "done");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "reader waited for the background child: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn caps_captured_output() {
        let result = run_shell(
            "head -c 200000 /dev/zero | tr '\\0' a",
            Duration::from_secs(5),
            &[],
            true,
        );
        assert!(result.success);
        assert!(result.stdout.len() <= MAX_CAPTURE_BYTES + 32);
        assert!(result.stdout.contains("[output truncated]"));
    }

    #[test]
    fn returns_still_running_without_killing_when_requested() {
        let result = run_shell("sleep 1", Duration::from_millis(10), &[], false);
        assert!(result.still_running);
        assert!(result.timed_out);
        assert!(!result.success);
    }

    #[test]
    fn stdin_writer_does_not_outlive_the_deadline() {
        // The `setsid` descendant leaves the command's process group but keeps
        // the stdin pipe open, so killing the group never unblocks the writer.
        let started = Instant::now();
        let input = vec![b'x'; 1024 * 1024];
        let result = run_shell_with_input(
            "setsid sleep 5 >/dev/null 2>&1; sleep 10",
            &input,
            Duration::from_millis(100),
            &[],
        );
        assert!(result.timed_out, "{result:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "stdin writer outlived the deadline: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn pipe_readers_do_not_outlive_the_deadline() {
        // The `setsid` descendant leaves the command's process group but keeps
        // stdout and stderr open, so killing the group never unblocks the
        // reader threads.
        let started = Instant::now();
        let result = run_shell(
            "setsid sleep 5; sleep 10",
            Duration::from_millis(100),
            &[],
            true,
        );
        assert!(result.timed_out, "{result:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "pipe readers outlived the deadline: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn spawn_program_returns_without_waiting_for_the_child() {
        let started = Instant::now();
        let pid = spawn_program("sh", &["-c".to_owned(), "sleep 2".to_owned()]).unwrap();
        assert!(pid > 0);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "spawn waited: {:?}",
            started.elapsed()
        );
    }
}
