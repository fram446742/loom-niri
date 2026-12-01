//! `loom doctor`: basic and full health checks for a running Loom desktop.
//!
//! Exit 0 when nothing failed, 1 when a check failed, and 2 when the command
//! itself is misused. Warnings do not fail the run.

use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use serde_json::Value;

use crate::have;

#[derive(Debug, PartialEq)]
enum Order {
    Basic,
    All,
    Help,
    Invalid,
}

fn order(argument: Option<&str>) -> Order {
    match argument {
        Some("--all" | "-a") => Order::All,
        Some("-h" | "--help") => Order::Help,
        Some("" | "--basic" | "-b") | None => Order::Basic,
        Some(_) => Order::Invalid,
    }
}

pub fn run(args: &[String]) -> i32 {
    let all = match order(args.first().map(String::as_str)) {
        Order::Help => {
            println!("usage: loom doctor [--basic|--all]");
            return 0;
        }
        Order::Invalid => {
            eprintln!("usage: loom doctor [--basic|--all]");
            return 2;
        }
        Order::Basic => false,
        Order::All => true,
    };

    // The doctor is often run from an interactive shell that did not inherit the
    // compositor's socket. Use the running Loom session socket when possible.
    discover_socket();

    let loom_bin = std::env::var("LOOM_BIN")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "loom".to_owned());
    checks(all, &loom_bin)
}

fn discover_socket() {
    if std::env::var_os("NIRI_SOCKET").is_some_and(|value| !value.is_empty()) {
        return;
    }
    let uid = unsafe { libc::getuid() };
    let Ok(entries) = fs::read_dir(format!("/run/user/{uid}")) else {
        return;
    };
    let candidates: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| is_loom_socket_name(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let path = entry.path();
            let metadata = fs::metadata(&path).ok()?;
            if !metadata.file_type().is_socket() {
                return None;
            }
            Some((metadata.modified().ok()?, path))
        })
        .collect();
    if let Some(path) = newest_socket(candidates) {
        // SAFETY: single-threaded startup; children inherit the discovered socket.
        unsafe { std::env::set_var("NIRI_SOCKET", path) };
    }
}

/// Session sockets are `loom-niri.wayland-<n>.<pid>.sock` (dash after `wayland`).
fn is_loom_socket_name(name: &str) -> bool {
    name.starts_with("loom-niri.wayland-") && name.ends_with(".sock")
}

/// Same choice as `loom-state`: the most recently touched socket.
fn newest_socket(mut candidates: Vec<(SystemTime, PathBuf)>) -> Option<PathBuf> {
    candidates.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    candidates.into_iter().next().map(|(_, path)| path)
}

struct Report {
    fails: u32,
    warns: u32,
}

impl Report {
    fn ok(&self, message: &str) {
        println!("  PASS  {message}");
    }

    fn warn(&mut self, message: &str) {
        println!("  WARN  {message}");
        self.warns += 1;
    }

    fn fail(&mut self, message: &str) {
        println!("  FAIL  {message}");
        self.fails += 1;
    }
}

fn info(message: &str) {
    print!("  INFO  {message}");
}

fn section(name: &str) {
    println!("\n== {name} ==");
}

/// Run a command, returning whether it spawned successfully.
fn status(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Run a command and return its stdout even when it exits nonzero.
fn stdout(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

fn checks(all: bool, loom_bin: &str) -> i32 {
    let mut report = Report { fails: 0, warns: 0 };

    // The Loom client reports the HDR output fields and Loom action names; the
    // upstream niri client omits them, so prefer Loom when installed.
    let niri_client = if have("loom-niri") {
        "loom-niri"
    } else {
        "niri"
    };

    section("compositor");
    if have(niri_client) {
        if status(niri_client, &["msg", "version"]) {
            let version = stdout(niri_client, &["msg", "version"]);
            let first = version.lines().next().unwrap_or_default();
            report.ok(&format!("{niri_client} IPC responds: {first}"));
        } else {
            report.fail(&format!(
                "{niri_client} IPC does not respond (session socket or NIRI_SOCKET)"
            ));
        }
    } else {
        report.fail(&format!("{niri_client} client is not on PATH"));
    }

    section("configuration");
    if have("loom-settingsctl") {
        if status("loom-settingsctl", &["validate"]) {
            report.ok("config validates with loom-settingsctl");
        } else {
            report.fail("config validation failed (run: loom settingsctl validate)");
        }
    } else {
        report.warn("loom-settingsctl is not installed; skipping config validation");
    }

    section("installed tools");
    if have(loom_bin) {
        let listing = stdout(loom_bin, &["--list", "--all"]);
        let missing: Vec<&str> = listing
            .lines()
            .filter(|line| line.contains("[not installed]"))
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        if missing.is_empty() {
            report.ok("all known Loom tools are installed");
        } else {
            report.warn(&format!("not installed: {}", missing.join(" ")));
        }
    } else {
        report.fail("loom entrypoint is not on PATH");
    }

    section("desktop services");
    if have("systemctl") {
        for unit in ["loom-companion.service", "xdg-desktop-portal.service"] {
            let state = stdout("systemctl", &["--user", "is-active", unit]);
            let state = state.trim();
            if state == "active" {
                report.ok(&format!("{unit} is active"));
            } else {
                report.warn(&format!("{unit} is {state}"));
            }
        }
    } else {
        report.warn("systemctl is unavailable");
    }
    if have("pgrep") {
        if status("pgrep", &["-x", "loom-companion"]) {
            report.ok("loom-companion process is running");
        } else {
            report.warn("loom-companion process is not running");
        }
    }

    section("display / HDR");
    if have(niri_client) {
        let outputs = stdout(niri_client, &["msg", "--json", "outputs"]);
        match serde_json::from_str::<Value>(&outputs) {
            Ok(Value::Object(outputs)) if outputs.is_empty() => {
                report.fail("no outputs are connected");
            }
            Ok(Value::Object(outputs)) => {
                report.ok("at least one output is connected");
                if outputs.values().any(|output| {
                    output
                        .as_object()
                        .is_some_and(|fields| fields.contains_key("hdr_active"))
                }) {
                    for (name, output) in &outputs {
                        info(&format!(
                            "out {name}: mode={} active={} ref={}nit\n",
                            display(output.get("hdr_mode")),
                            display(output.get("hdr_active")),
                            output
                                .get("hdr_reference_luminance")
                                .filter(|value| !value.is_null())
                                .map_or_else(|| "none".to_owned(), Value::to_string),
                        ));
                    }
                } else {
                    report.warn(&format!(
                        "{niri_client} does not report HDR state (install loom-niri)"
                    ));
                }
            }
            _ => report.warn("could not read output state (IPC failed or invalid JSON)"),
        }
    }
    if have("ddcutil") {
        if status("ddcutil", &["detect"]) {
            report.ok("DDC/CI monitor detected");
        } else {
            report.warn("ddcutil could not detect a DDC/CI display");
        }
    } else {
        report.warn("ddcutil is not installed; hardware brightness is unavailable");
    }

    section("audio / portal");
    if have("wpctl") {
        if status("wpctl", &["status"]) {
            report.ok("PipeWire responds to wpctl");
        } else {
            report.fail("PipeWire does not respond to wpctl");
        }
    } else {
        report.warn("wpctl is not installed");
    }
    let portals = Path::new("/usr/share/xdg-desktop-portal/portals.conf").is_file()
        || std::env::var_os("HOME").is_some_and(|home| {
            PathBuf::from(home)
                .join(".config/xdg-desktop-portal/portals.conf")
                .is_file()
        });
    if portals {
        report.ok("a portals.conf is present");
    } else {
        report.warn("no portals.conf found");
    }

    section("Loom helpers");
    if have(loom_bin) {
        let listing = stdout(loom_bin, &["--list"]);
        let names: Vec<&str> = listing.lines().map(str::trim).collect();
        for helper in ["brightness", "auto-hdr-pick", "auto-hdr"] {
            if names.contains(&helper) {
                report.ok(&format!("loom {helper} is available"));
            } else {
                report.warn(&format!("loom {helper} is not listed by `loom --list`"));
            }
        }
    } else {
        report.warn("loom entrypoint is not on PATH; built-in helpers cannot be checked");
    }
    if auto_hdr_rules_configured() {
        report.ok("per-application Auto HDR rules are configured");
    }

    if all {
        section("full checks");
        if have("systemctl") {
            let failed = stdout(
                "systemctl",
                &["--user", "--failed", "--no-legend", "--plain"],
            );
            let units: Vec<&str> = failed
                .lines()
                .filter_map(|line| line.split_whitespace().next())
                .collect();
            if units.is_empty() {
                report.ok("no failed user units");
            } else {
                report.warn(&format!("failed user units: {}", units.join(" ")));
            }
        }
        if have("journalctl") {
            let journal = stdout(
                "journalctl",
                &[
                    "--user",
                    "-u",
                    "loom-niri.service",
                    "-p",
                    "err",
                    "--since",
                    "-1 hour",
                    "--no-pager",
                ],
            );
            let lines: Vec<&str> = journal.lines().collect();
            let tail = &lines[lines.len().saturating_sub(5)..];
            let text = tail.join("\n");
            if text.trim().is_empty() || text.contains("No entries") {
                report.ok("no loom-niri errors in the last hour");
            } else {
                report.warn("recent loom-niri errors:");
                for line in tail {
                    println!("        {line}");
                }
            }
        }
        if have("loom-settingsctl") {
            if status("loom-settingsctl", &["integrations"]) {
                report.ok("loom-settingsctl integrations respond");
            } else {
                report.warn("loom-settingsctl integrations failed");
            }
        }
        if have(loom_bin) {
            println!("\nInstalled tools:");
            for line in stdout(loom_bin, &["--list", "--all"]).lines() {
                println!("  {line}");
            }
        }
    }

    println!(
        "\n{} failure(s), {} warning(s).",
        report.fails, report.warns
    );
    if report.fails == 0 { 0 } else { 1 }
}

fn display(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
        None => "null".to_owned(),
    }
}

fn auto_hdr_rules_configured() -> bool {
    let Some(home) = std::env::var_os("HOME") else {
        return false;
    };
    let path = PathBuf::from(home).join(".config/loom-niri/cfg/auto-hdr.kdl");
    fs::read_to_string(path).is_ok_and(|text| text.contains("window-rule"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_parsing_matches_the_shell_helper() {
        assert_eq!(order(None), Order::Basic);
        assert_eq!(order(Some("")), Order::Basic);
        assert_eq!(order(Some("--basic")), Order::Basic);
        assert_eq!(order(Some("-b")), Order::Basic);
        assert_eq!(order(Some("--all")), Order::All);
        assert_eq!(order(Some("-a")), Order::All);
        assert_eq!(order(Some("-h")), Order::Help);
        assert_eq!(order(Some("--help")), Order::Help);
        assert_eq!(order(Some("--wat")), Order::Invalid);
    }

    #[test]
    fn loom_socket_names_use_a_dash_after_wayland() {
        assert!(is_loom_socket_name("loom-niri.wayland-1.7191.sock"));
        assert!(!is_loom_socket_name("loom-niri.wayland.1.sock"));
        assert!(!is_loom_socket_name("niri.wayland-1.sock"));
        assert!(!is_loom_socket_name("loom-niri.wayland-1.sock.tmp"));
    }

    #[test]
    fn newest_socket_prefers_the_latest_mtime() {
        let older = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        let newer = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(20);
        let picked = newest_socket(vec![
            (older, PathBuf::from("old.sock")),
            (newer, PathBuf::from("new.sock")),
        ]);
        assert_eq!(picked, Some(PathBuf::from("new.sock")));
        assert_eq!(newest_socket(Vec::new()), None);
    }

    #[test]
    fn display_renders_json_scalars_like_jq() {
        let value: Value = serde_json::from_str(r#"{"a":null,"b":true,"c":"on"}"#).unwrap();
        assert_eq!(display(value.get("a")), "null");
        assert_eq!(display(value.get("b")), "true");
        assert_eq!(display(value.get("c")), "on");
        assert_eq!(display(value.get("missing")), "null");
    }
}
