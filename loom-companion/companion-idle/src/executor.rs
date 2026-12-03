//! System actions used by idle timeouts.
//!
//! Lock and suspend go through logind. When the `busctl` shell-out is
//! unavailable or fails, the executor falls back to `loginctl lock-sessions`
//! and `systemctl suspend`. This keeps the crate free of a D-Bus dependency
//! (the cached `dbus` crate needs libdbus at build time). DPMS uses niri's
//! `PowerOffMonitors`/`PowerOnMonitors` actions, so an idle timeout never
//! depends on a display power tool being installed.
//!
//! Every action is explicit: the default policy is disabled and has no
//! timeouts, and no command runs unless a timeout or override names it.

use std::time::Duration;

use companion_core::process;
use companion_niri::Compositor;
use niri_ipc::{Action, Request, Response};

/// Pluggable executor, replaced by a recorder in tests.
pub trait IdleExecutor: Send + Sync {
    /// Locks all sessions. `Some` overrides the built-in logind call.
    fn lock(&self, command: Option<&str>) -> Result<String, String>;

    /// Suspends the machine. `Some` overrides the built-in logind call.
    fn suspend(&self, command: Option<&str>) -> Result<String, String>;

    /// Powers monitors off (`on = false`) or on through niri.
    fn dpms(&self, on: bool) -> Result<String, String>;

    /// Runs one explicitly configured shell command.
    fn shell(&self, command: &str) -> Result<String, String>;
}

/// Host executor: shell-outs to logind tools and niri IPC.
pub struct HostExecutor {
    compositor: Compositor,
}

impl Default for HostExecutor {
    fn default() -> Self {
        Self::from_env()
    }
}

impl HostExecutor {
    pub fn from_env() -> Self {
        Self {
            compositor: Compositor::from_env(),
        }
    }

    pub fn with_compositor(compositor: Compositor) -> Self {
        Self { compositor }
    }
}

impl IdleExecutor for HostExecutor {
    fn lock(&self, command: Option<&str>) -> Result<String, String> {
        if let Some(command) = command {
            return self
                .shell(command)
                .map(|detail| format!("lock command: {detail}"));
        }
        run_with_fallback(
            &[
                (
                    "busctl",
                    &[
                        "call",
                        "org.freedesktop.login1",
                        "/org/freedesktop/login1",
                        "org.freedesktop.login1.Manager",
                        "LockSessions",
                    ],
                ),
                ("loginctl", &["lock-sessions"]),
            ],
            "lock sessions",
        )
    }

    fn suspend(&self, command: Option<&str>) -> Result<String, String> {
        if let Some(command) = command {
            return self
                .shell(command)
                .map(|detail| format!("suspend command: {detail}"));
        }
        run_with_fallback(
            &[
                (
                    "busctl",
                    &[
                        "call",
                        "org.freedesktop.login1",
                        "/org/freedesktop/login1",
                        "org.freedesktop.login1.Manager",
                        "Suspend",
                        "b",
                        "false",
                    ],
                ),
                ("systemctl", &["suspend"]),
            ],
            "suspend",
        )
    }

    fn dpms(&self, on: bool) -> Result<String, String> {
        let (action, description) = if on {
            (Action::PowerOnMonitors {}, "PowerOnMonitors")
        } else {
            (
                Action::PowerOffMonitors {
                    skip_isolated: false,
                },
                "PowerOffMonitors",
            )
        };
        match self.compositor.request(Request::Action(action))? {
            Response::Handled => Ok(format!("niri {description}")),
            other => Err(format!("unexpected niri response: {other:?}")),
        }
    }

    fn shell(&self, command: &str) -> Result<String, String> {
        run_shell(command)
    }
}

/// User-configured commands may legitimately keep running (a screen locker
/// waits for unlock), so they are not killed at the deadline.
const SHELL_TIMEOUT: Duration = Duration::from_secs(60);
/// Built-in logind calls should answer promptly and are killed at the deadline.
const LOGIND_TIMEOUT: Duration = Duration::from_secs(30);

fn run_shell(command: &str) -> Result<String, String> {
    let result = process::run_shell(command, SHELL_TIMEOUT, &[], false);
    if result.still_running {
        return Ok(format!(
            "command still running after {}s",
            SHELL_TIMEOUT.as_secs()
        ));
    }
    let status = status_text(result.code);
    if result.success {
        Ok(format!("command exited with {status}"))
    } else {
        let stderr = result.stderr.trim();
        let suffix = if stderr.is_empty() {
            String::new()
        } else {
            format!(": {stderr}")
        };
        Err(format!("command failed with {status}{suffix}"))
    }
}

fn status_text(code: Option<i32>) -> String {
    match code {
        Some(code) => format!("exit status: {code}"),
        None => "a signal".to_owned(),
    }
}

fn run_with_fallback(candidates: &[(&str, &[&str])], description: &str) -> Result<String, String> {
    let mut errors = Vec::new();
    for (program, args) in candidates {
        let result = process::run_program(program, args, LOGIND_TIMEOUT);
        if result.success {
            return Ok(format!("{description} via {program}"));
        }
        let detail = if result.timed_out {
            format!("timed out after {}s", LOGIND_TIMEOUT.as_secs())
        } else {
            let status = status_text(result.code);
            let stderr = result.stderr.trim();
            if stderr.is_empty() {
                status
            } else {
                format!("{status}: {stderr}")
            }
        };
        errors.push(format!("{program} {detail}"));
    }
    Err(format!(
        "{description} failed; tried {}: {}",
        candidates
            .iter()
            .map(|(program, _)| *program)
            .collect::<Vec<_>>()
            .join(", "),
        errors.join("; ")
    ))
}

/// Convenience descriptions for documentation and status limitations.
pub fn executor_notes() -> &'static [&'static str] {
    &[
        "lock and suspend shell out to busctl, then loginctl/systemctl",
        "DPMS uses niri PowerOffMonitors/PowerOnMonitors",
        "configure lock_command/suspend_command to replace the logind calls",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_reports_success_and_failure() {
        let executor = HostExecutor::from_env();
        assert!(executor.shell("printf ok").is_ok());
        let error = executor.shell("exit 3").unwrap_err();
        assert!(error.contains("command failed"));
    }

    #[test]
    fn explicit_overrides_run_instead_of_logind() {
        let executor = HostExecutor::from_env();
        let detail = executor.lock(Some("printf lock-override")).unwrap();
        assert!(detail.contains("lock command"));
        let detail = executor.suspend(Some("printf suspend-override")).unwrap();
        assert!(detail.contains("suspend command"));
    }

    #[test]
    fn dpms_without_a_compositor_is_an_error_not_a_panic() {
        let executor = HostExecutor::from_env();
        // $NIRI_SOCKET points nowhere in the test environment.
        assert!(executor.dpms(false).is_err());
    }
}
