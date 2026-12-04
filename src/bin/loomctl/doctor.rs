//! `loomctl doctor`: basic and full health checks for a running Loom desktop.
//!
//! Exit 0 when nothing failed, 1 when a check failed, and 2 when the command
//! itself is misused. Warnings do not fail the run.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value};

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
    if args.len() > 1 {
        eprintln!("usage: loomctl doctor [--basic|--all]");
        return 2;
    }
    let all = match order(args.first().map(String::as_str)) {
        Order::Help => {
            println!("usage: loomctl doctor [--basic|--all]");
            return 0;
        }
        Order::Invalid => {
            eprintln!("usage: loomctl doctor [--basic|--all]");
            return 2;
        }
        Order::Basic => false,
        Order::All => true,
    };

    // The doctor is often run from an interactive shell that did not inherit the
    // compositor's socket. Use the shared discovery the other tools use.
    crate::client::ensure_socket_env();

    let loom_bin = std::env::var("LOOM_BIN")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "loomctl".to_owned());
    checks(all, &loom_bin)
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
    let (compositor_unit, project) = compositor_identity();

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
            report.fail("config validation failed (run: loomctl settingsctl validate)");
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
        report.fail("loomctl entrypoint is not on PATH");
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
        if status("pgrep", &["-x", "loom-companion-daemon"]) {
            report.ok("loom-companion-daemon process is running");
        } else {
            report.warn("loom-companion-daemon process is not running");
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
                if reports_hdr_state(&outputs) {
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
    if portal_config_present(project) {
        report.ok("portal configuration is present");
    } else {
        report.warn("no portal configuration found");
    }

    section("Loom helpers");
    if have(loom_bin) {
        let listing = stdout(loom_bin, &["--list"]);
        let names: Vec<&str> = listing.lines().map(str::trim).collect();
        for helper in ["brightness", "auto-hdr-pick", "auto-hdr"] {
            if names.contains(&helper) {
                report.ok(&format!("loomctl {helper} is available"));
            } else {
                report.warn(&format!(
                    "loomctl {helper} is not listed by `loomctl --list`"
                ));
            }
        }
    } else {
        report.warn("loomctl entrypoint is not on PATH; built-in helpers cannot be checked");
    }
    if auto_hdr_rules_configured(project) {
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
                    compositor_unit,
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
                report.ok(&format!("no {project} errors in the last hour"));
            } else {
                report.warn(&format!("recent {project} errors:"));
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

fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|value| {
            value
                .split(':')
                .map(|desktop| desktop.trim().to_ascii_lowercase())
                .filter(|desktop| !desktop.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn compositor_identity() -> (&'static str, &'static str) {
    identity_for(&current_desktops(), have("loom-niri"))
}

fn identity_for(desktops: &[String], loom_installed: bool) -> (&'static str, &'static str) {
    if desktops.iter().any(|desktop| desktop == "loom-niri") {
        ("loom-niri.service", "loom-niri")
    } else if desktops.iter().any(|desktop| desktop == "niri") {
        ("niri.service", "niri")
    } else if loom_installed {
        ("loom-niri.service", "loom-niri")
    } else {
        ("niri.service", "niri")
    }
}

fn config_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".config"))
}

fn portal_config_present(project: &str) -> bool {
    let mut names: Vec<String> = current_desktops()
        .into_iter()
        .map(|desktop| format!("{desktop}-portals.conf"))
        .collect();
    names.push(format!("{project}-portals.conf"));
    names.push("portals.conf".to_owned());

    let system = Path::new("/usr/share/xdg-desktop-portal");
    let user = config_home().map(|home| home.join("xdg-desktop-portal"));
    names.iter().any(|name| {
        system.join(name).is_file() || user.as_ref().is_some_and(|dir| dir.join(name).is_file())
    })
}

fn reports_hdr_state(outputs: &Map<String, Value>) -> bool {
    outputs.values().any(|output| {
        output
            .as_object()
            .is_some_and(|fields| fields.contains_key("hdr_mode"))
    })
}

fn auto_hdr_rules_configured(project: &str) -> bool {
    let Some(path) = config_home().map(|home| home.join(project).join("cfg/auto-hdr.kdl")) else {
        return false;
    };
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
    fn extra_arguments_are_rejected() {
        assert_eq!(run(&["--all".to_owned(), "junk".to_owned()]), 2);
    }

    #[test]
    fn identity_follows_the_desktop_and_the_installed_binary() {
        let niri = vec!["niri".to_owned()];
        assert_eq!(identity_for(&niri, true), ("niri.service", "niri"));
        let loom = vec!["loom-niri".to_owned()];
        assert_eq!(
            identity_for(&loom, false),
            ("loom-niri.service", "loom-niri")
        );
        assert_eq!(identity_for(&[], true), ("loom-niri.service", "loom-niri"));
        assert_eq!(identity_for(&[], false), ("niri.service", "niri"));
    }

    #[test]
    fn hdr_state_requires_the_hdr_mode_key() {
        let parse = |json: &str| {
            let Value::Object(outputs) = serde_json::from_str(json).unwrap() else {
                panic!("expected an object");
            };
            outputs
        };
        assert!(!reports_hdr_state(&parse(
            r#"{"DP-1":{"hdr_active":null}}"#
        )));
        assert!(reports_hdr_state(&parse(
            r#"{"DP-1":{"hdr_active":false,"hdr_mode":"auto"}}"#
        )));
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
