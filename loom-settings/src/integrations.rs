//! Read-only views and safe actions for the other Loom apps.
//!
//! `loom-settings` owns niri's KDL config, but the companion apps own their
//! own state: output profiles live in `loom-monitor`, contexts in
//! `loom-session`, scenes in `loom-wallpaper`, routing rules in
//! `loom-audio`, panels in `loom-sidepanels/config.json` and automation in
//! `loom-companion`. This module is deliberately thin: it shells out to each
//! app's CLI (or reads its JSON config), parses the JSON the tool already
//! prints, and only rewrites another app's file behind an explicit form
//! control, atomically and with a timestamped backup.
//!
//! Everything goes through [`CommandRunner`] so the whole module can be tested
//! without the tools installed and without a compositor. Mutating actions are
//! explicit (`--apply` on the CLI, a button in the GTK window) and default to
//! the tool's own `--dry-run` preview where one exists.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::arrange::Arrangement;

/// The companion apps this module integrates with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    Monitor,
    Session,
    Wallpaper,
    Audio,
    Sidepanels,
    Companion,
    Shot,
    Portal,
    Tui,
}

impl Tool {
    pub const ALL: [Tool; 9] = [
        Tool::Monitor,
        Tool::Session,
        Tool::Wallpaper,
        Tool::Audio,
        Tool::Sidepanels,
        Tool::Companion,
        Tool::Shot,
        Tool::Portal,
        Tool::Tui,
    ];

    /// Executable name in `$PATH`.
    pub fn program(self) -> &'static str {
        match self {
            Tool::Monitor => "loom-monitor",
            Tool::Session => "loom-session",
            Tool::Wallpaper => "loom-wallpaper",
            Tool::Audio => "loom-audio",
            Tool::Sidepanels => "loom-sidepanels",
            Tool::Companion => "loom-companion",
            Tool::Shot => "loom-shot",
            Tool::Portal => "loom-portal",
            Tool::Tui => "loom-tui",
        }
    }

    /// Environment variable that overrides the executable (useful for tests,
    /// wrappers and non-standard prefixes).
    pub fn override_env(self) -> &'static str {
        match self {
            Tool::Monitor => "LOOM_SETTINGS_LOOM_MONITOR",
            Tool::Session => "LOOM_SETTINGS_LOOM_SESSION",
            Tool::Wallpaper => "LOOM_SETTINGS_LOOM_WALLPAPER",
            Tool::Audio => "LOOM_SETTINGS_LOOM_AUDIO",
            Tool::Sidepanels => "LOOM_SETTINGS_LOOM_SIDEPANELS",
            Tool::Companion => "LOOM_SETTINGS_COMPANION",
            Tool::Shot => "LOOM_SETTINGS_LOOM_SHOT",
            Tool::Portal => "LOOM_SETTINGS_LOOM_PORTAL",
            Tool::Tui => "LOOM_SETTINGS_LOOM_TUI",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Monitor => "Displays (loom-monitor)",
            Tool::Session => "Sessions (loom-session)",
            Tool::Wallpaper => "Wallpaper (loom-wallpaper)",
            Tool::Audio => "Audio (loom-audio)",
            Tool::Sidepanels => "Side panels (loom-sidepanels)",
            Tool::Companion => "Automation (loom-companion)",
            Tool::Shot => "Screenshots (loom-shot)",
            Tool::Portal => "Portal (loom-portal)",
            Tool::Tui => "Terminal UI (loom-tui)",
        }
    }
}

/// Resolves the executable for a tool, honouring its override variable.
pub fn program_for(tool: Tool) -> String {
    std::env::var(tool.override_env())
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| tool.program().to_owned())
}

/// One command invocation, including a missing-executable result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub program: String,
    pub args: Vec<String>,
    /// `None` when the process could not be spawned (usually not installed).
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CommandResult {
    pub fn output(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
        status: i32,
        stdout: impl Into<String>,
        stderr: impl Into<String>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            status: Some(status),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    pub fn missing(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            status: None,
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    pub fn installed(&self) -> bool {
        self.status.is_some()
    }

    pub fn success(&self) -> bool {
        self.status == Some(0)
    }

    /// Short description used in status messages.
    pub fn describe(&self) -> String {
        format!("{} {}", self.program, self.args.join(" "))
            .trim()
            .to_owned()
    }
}

/// Runs one process. Tests use [`ScriptedRunner`]; the app uses
/// [`SystemRunner`].
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> CommandResult;
}

/// Spawns real processes with inherited environment and captured output.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRunner;

/// Companion probes are local socket/file reads; a wedged daemon must not
/// block the GTK main thread forever.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

fn spawn_with_timeout(
    program: &str,
    args: &[String],
) -> std::io::Result<(Option<i32>, String, String)> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });

    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break None,
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    let stderr = if status.is_none() && stderr.trim().is_empty() {
        format!("timed out after {}s", PROBE_TIMEOUT.as_secs())
    } else {
        stderr
    };
    Ok((
        Some(status.and_then(|status| status.code()).unwrap_or(-1)),
        String::from_utf8_lossy(&stdout).into_owned(),
        stderr,
    ))
}

impl CommandRunner for SystemRunner {
    fn run(&self, program: &str, args: &[&str]) -> CommandResult {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        match spawn_with_timeout(program, &args) {
            Ok((status, stdout, stderr)) => CommandResult {
                program: program.to_owned(),
                args,
                status,
                stdout,
                stderr,
            },
            Err(err) => CommandResult {
                program: program.to_owned(),
                args,
                status: None,
                stdout: String::new(),
                stderr: err.to_string(),
            },
        }
    }
}

/// In-memory runner for tests. Unmatched commands look like a missing tool, so
/// "not installed" degradation is the default.
#[derive(Default)]
pub struct ScriptedRunner {
    rules: Mutex<Vec<(String, Vec<String>, CommandResult)>>,
    prefixes: Mutex<Vec<(String, Vec<String>, CommandResult)>>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl ScriptedRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an exact `program` + `args` response.
    pub fn on(self, program: &str, args: &[&str], result: CommandResult) -> Self {
        self.rules.lock().expect("scripted runner lock").push((
            program.to_owned(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
            result,
        ));
        self
    }

    /// Registers a response for any args starting with this prefix, for
    /// commands whose later args are dynamic (a temporary file path).
    pub fn on_prefix(self, program: &str, args: &[&str], result: CommandResult) -> Self {
        self.prefixes.lock().expect("scripted runner lock").push((
            program.to_owned(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
            result,
        ));
        self
    }

    /// Registers a response for the rest of the test, replacing any earlier
    /// exact response for the same command. Lets a widget test change what a
    /// re-read returns after a write without rebuilding the app.
    pub fn script(&self, program: &str, args: &[&str], result: CommandResult) {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let mut rules = self.rules.lock().expect("scripted runner lock");
        rules.retain(|(rule_program, rule_args, _)| {
            !(rule_program == program && *rule_args == args)
        });
        rules.push((program.to_owned(), args, result));
    }

    /// Records and returns the commands that were run, in order.
    pub fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .expect("scripted runner lock")
            .iter()
            .map(|(program, args)| format!("{} {}", program, args.join(" ")).trim().to_owned())
            .collect()
    }
}

impl CommandRunner for ScriptedRunner {
    fn run(&self, program: &str, args: &[&str]) -> CommandResult {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        self.calls
            .lock()
            .expect("scripted runner lock")
            .push((program.to_owned(), args.clone()));
        for (rule_program, rule_args, result) in
            self.rules.lock().expect("scripted runner lock").iter()
        {
            if rule_program == program && *rule_args == args {
                return result.clone();
            }
        }
        for (rule_program, rule_args, result) in
            self.prefixes.lock().expect("scripted runner lock").iter()
        {
            if rule_program == program && args.starts_with(rule_args) {
                return result.clone();
            }
        }
        CommandResult::missing(program, args)
    }
}

/// A failed integration call. `tool` is the app that failed; missing tools are
/// reported as such so the GUI can degrade instead of failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationError {
    pub tool: &'static str,
    pub message: String,
}

impl IntegrationError {
    fn new(tool: Tool, message: impl Into<String>) -> Self {
        Self {
            tool: tool.program(),
            message: message.into(),
        }
    }

    fn missing(tool: Tool) -> Self {
        Self::new(
            tool,
            format!(
                "{} is not installed; install it from your package manager",
                tool.program()
            ),
        )
    }

    pub fn is_missing(&self) -> bool {
        self.message.contains("is not installed")
    }
}

impl fmt::Display for IntegrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.tool.is_empty() {
            write!(formatter, "{}", self.message)
        } else {
            write!(formatter, "{}: {}", self.tool, self.message)
        }
    }
}

impl std::error::Error for IntegrationError {}

fn run_tool(runner: &dyn CommandRunner, tool: Tool, args: &[&str]) -> CommandResult {
    let program = program_for(tool);
    runner.run(&program, args)
}

fn ensure_success(result: &CommandResult, tool: Tool) -> Result<(), IntegrationError> {
    if !result.installed() {
        return Err(IntegrationError::missing(tool));
    }
    if !result.success() {
        let detail = detail_of(result);
        let status = result
            .status
            .map(|code| code.to_string())
            .unwrap_or_default();
        return Err(IntegrationError::new(
            tool,
            format!("failed with exit status {status}: {detail}"),
        ));
    }
    Ok(())
}

/// The most useful text a failed command produced.
fn detail_of(result: &CommandResult) -> String {
    if result.stderr.trim().is_empty() {
        result.stdout.trim().to_owned()
    } else {
        result.stderr.trim().to_owned()
    }
}

fn tool_json(
    runner: &dyn CommandRunner,
    tool: Tool,
    args: &[&str],
) -> Result<Value, IntegrationError> {
    let result = run_tool(runner, tool, args);
    ensure_success(&result, tool)?;
    serde_json::from_str(&result.stdout).map_err(|err| {
        IntegrationError::new(tool, format!("cannot parse the output as JSON: {err}"))
    })
}

fn as_array<'a>(
    value: &'a Value,
    tool: Tool,
    what: &str,
) -> Result<&'a Vec<Value>, IntegrationError> {
    value
        .as_array()
        .ok_or_else(|| IntegrationError::new(tool, format!("expected a JSON array for {what}")))
}

fn as_object<'a>(
    value: &'a Value,
    tool: Tool,
    what: &str,
) -> Result<&'a serde_json::Map<String, Value>, IntegrationError> {
    value
        .as_object()
        .ok_or_else(|| IntegrationError::new(tool, format!("expected a JSON object for {what}")))
}

fn string_list(value: &Value, tool: Tool, what: &str) -> Result<Vec<String>, IntegrationError> {
    let mut out = Vec::new();
    for item in as_array(value, tool, what)? {
        let text = item.as_str().ok_or_else(|| {
            IntegrationError::new(tool, format!("{what} contains a non-string entry"))
        })?;
        out.push(text.to_owned());
    }
    Ok(out)
}

/// Unwraps loom-monitor's `{"command":..,"ok":..,"data":..}` envelope.
fn monitor_data<'a>(
    value: &'a Value,
    tool: Tool,
    command: &str,
) -> Result<&'a Value, IntegrationError> {
    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("command reported failure");
        return Err(IntegrationError::new(tool, message.to_owned()));
    }
    value
        .get("data")
        .ok_or_else(|| IntegrationError::new(tool, format!("`{command}` JSON has no `data` field")))
}

fn compact(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn compact_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().map(compact).collect())
        .unwrap_or_default()
}

fn option_string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

fn required_string(value: &Value, key: &str, tool: Tool) -> Result<String, IntegrationError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| IntegrationError::new(tool, format!("JSON is missing `{key}`")))
}

// ---------------------------------------------------------------------------
// Tool discovery
// ---------------------------------------------------------------------------

/// What `--version`/`--help` say about one tool.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolStatus {
    pub tool: Tool,
    pub program: String,
    pub installed: bool,
    pub version: Option<String>,
    /// Short detail when the tool is installed but not usable yet.
    pub detail: Option<String>,
}

/// Probes a tool without failing when it is absent.
pub fn tool_status(runner: &dyn CommandRunner, tool: Tool) -> ToolStatus {
    let program = program_for(tool);
    let version = runner.run(&program, &["--version"]);
    let (installed, version, detail) = if version.installed() {
        let parsed = if version.success() {
            first_line(&version.stdout).or_else(|| first_line(&version.stderr))
        } else {
            None
        };
        let detail = parsed
            .is_none()
            .then(|| "version unavailable (tool has no --version)".to_owned());
        (true, parsed, detail)
    } else {
        let help = runner.run(&program, &["--help"]);
        let installed = help.installed();
        (
            installed,
            None,
            installed.then(|| "installed but the version probe failed".to_owned()),
        )
    };
    ToolStatus {
        tool,
        program,
        installed,
        version,
        detail,
    }
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// Probes every companion CLI. Never fails.
pub fn tool_statuses(runner: &dyn CommandRunner) -> Vec<ToolStatus> {
    Tool::ALL
        .iter()
        .map(|tool| tool_status(runner, *tool))
        .collect()
}

// ---------------------------------------------------------------------------
// Compositor: niri
// ---------------------------------------------------------------------------

/// A never-failing summary of the running compositor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompositorStatus {
    /// Version reported by the compositor (`niri msg --json version`).
    pub compositor_version: Option<String>,
    /// Version of the `niri` CLI on `PATH`.
    pub cli_version: Option<String>,
    /// The build advertises Vulkan renderer support.
    pub vulkan: bool,
    /// The build advertises HDR output support.
    pub hdr: bool,
    /// Number of connected outputs (`niri msg --json outputs`).
    pub outputs: usize,
    /// Outputs that advertise HDR capability.
    pub hdr_outputs: usize,
    /// Outputs currently signalling HDR.
    pub hdr_active: usize,
    /// First error encountered while probing, if any.
    pub error: Option<String>,
}

impl CompositorStatus {
    /// Human-readable renderer line. `niri` does not expose the active
    /// renderer over IPC, so this reports the build capability the compositor
    /// advertises (`capabilities.vulkan`).
    pub fn renderer(&self) -> &'static str {
        if self.vulkan {
            "Vulkan capable"
        } else {
            "GLES (Vulkan not advertised)"
        }
    }
}

/// Probes version, capabilities and outputs. Never fails; a missing
/// compositor is reported in [`CompositorStatus::error`].
pub fn compositor_status(runner: &dyn CommandRunner) -> CompositorStatus {
    let program = niri_program();
    let mut status = CompositorStatus {
        compositor_version: None,
        cli_version: None,
        vulkan: false,
        hdr: false,
        outputs: 0,
        hdr_outputs: 0,
        hdr_active: 0,
        error: None,
    };

    let version = runner.run(&program, &["msg", "--json", "version"]);
    if !version.installed() {
        status.error = Some(format!(
            "{program} is not installed; the compositor status is unavailable"
        ));
        return status;
    }
    match version.success() {
        true => match serde_json::from_str::<Value>(&version.stdout) {
            Ok(value) => {
                status.compositor_version = option_string(value.get("compositor"));
                status.cli_version = option_string(value.get("cli"));
            }
            Err(err) => status.error = Some(format!("cannot parse niri version JSON: {err}")),
        },
        false => {
            status.error = Some(detail_of(&version));
        }
    }

    let capabilities = runner.run(&program, &["msg", "--json", "capabilities"]);
    if capabilities.success() {
        if let Ok(value) = serde_json::from_str::<Value>(&capabilities.stdout) {
            status.vulkan = value
                .get("vulkan")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            status.hdr = value.get("hdr").and_then(Value::as_bool).unwrap_or(false);
        }
    } else if status.error.is_none() && capabilities.installed() {
        status.error = Some(detail_of(&capabilities));
    }

    let outputs = runner.run(&program, &["msg", "--json", "outputs"]);
    if outputs.success() {
        if let Ok(value) = serde_json::from_str::<Value>(&outputs.stdout)
            && let Some(outputs) = value.as_object()
        {
            status.outputs = outputs.len();
            for output in outputs.values() {
                if output
                    .get("hdr_supported")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    status.hdr_outputs += 1;
                }
                if output
                    .get("hdr_active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    status.hdr_active += 1;
                }
            }
        }
    } else if status.error.is_none() && outputs.installed() {
        status.error = Some(detail_of(&outputs));
    }

    status
}

/// Reloads the compositor's config through `msg action load-config-file`
/// (the action is not called `reload-config`).
pub fn reload_config(runner: &dyn CommandRunner) -> Result<(), IntegrationError> {
    let program = niri_program();
    let result = runner.run(&program, &["msg", "action", "load-config-file"]);
    ensure_success(&result, Tool::Monitor)
}

// ---------------------------------------------------------------------------
// Displays: loom-monitor
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DisplayProfile {
    pub name: String,
    pub outputs: Vec<String>,
    /// Stored mirror source per output (`None` means the output is not
    /// mirrored).
    pub mirrors: std::collections::BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DisplayPlan {
    pub command: String,
    pub ok: bool,
    pub dry_run: bool,
    pub status: String,
    pub actions: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub resolved: Vec<(String, String)>,
}

pub fn display_profiles(runner: &dyn CommandRunner) -> Result<Vec<String>, IntegrationError> {
    let value = tool_json(runner, Tool::Monitor, &["--json", "list"])?;
    let data = monitor_data(&value, Tool::Monitor, "list")?;
    let profiles = data
        .get("profiles")
        .ok_or_else(|| IntegrationError::new(Tool::Monitor, "list JSON has no `profiles`"))?;
    string_list(profiles, Tool::Monitor, "profiles")
}

/// Reads one profile and the output names it manages.
pub fn display_profile(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<DisplayProfile, IntegrationError> {
    let value = tool_json(runner, Tool::Monitor, &["--json", "show", name])?;
    let data = monitor_data(&value, Tool::Monitor, "show")?;
    let profile = data
        .get("profile")
        .ok_or_else(|| IntegrationError::new(Tool::Monitor, "show JSON has no `profile`"))?;
    let mut outputs = Vec::new();
    let mut mirrors = std::collections::BTreeMap::new();
    if let Some(entries) = profile.get("outputs").and_then(Value::as_object) {
        for (output, entry) in entries {
            outputs.push(output.clone());
            mirrors.insert(
                output.clone(),
                entry
                    .get("mirror")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
        }
    }
    Ok(DisplayProfile {
        name: data
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(name)
            .to_owned(),
        outputs,
        mirrors,
    })
}

fn display_report(value: &Value, command: &str) -> Result<DisplayPlan, IntegrationError> {
    let data = monitor_data(value, Tool::Monitor, command)?;
    let status = required_string(data, "status", Tool::Monitor)?;
    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(true);
    Ok(display_plan_fields(data, command, ok, status))
}

/// Builds a plan from a bare `plan_profile` object, which has no status: an
/// empty error list means the plan is valid.
fn display_plan_summary(data: &Value, command: &str) -> Result<DisplayPlan, IntegrationError> {
    let errors = compact_list(data.get("errors"));
    let status = if errors.is_empty() {
        "planned"
    } else {
        "invalid"
    };
    Ok(display_plan_fields(
        data,
        command,
        errors.is_empty(),
        status.to_owned(),
    ))
}

fn display_plan_fields(data: &Value, command: &str, ok: bool, status: String) -> DisplayPlan {
    let actions = data
        .get("actions")
        .map(|actions| {
            actions
                .as_array()
                .map(|actions| {
                    actions
                        .iter()
                        .map(|action| {
                            let output =
                                action.get("output").and_then(Value::as_str).unwrap_or("?");
                            let kind = action
                                .get("action")
                                .map(compact)
                                .unwrap_or_else(|| "?".to_owned());
                            format!("{output}: {kind}")
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let resolved = data
        .get("resolved")
        .and_then(Value::as_object)
        .map(|resolved| {
            resolved
                .iter()
                .map(|(from, to)| (from.clone(), compact(to)))
                .collect()
        })
        .unwrap_or_default();
    DisplayPlan {
        command: command.to_owned(),
        ok,
        dry_run: data
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        status,
        actions,
        warnings: compact_list(data.get("warnings")),
        errors: compact_list(data.get("errors")),
        resolved,
    }
}

/// Runs `loom-monitor apply <name> --dry-run` and parses the report.
pub fn display_preview(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<DisplayPlan, IntegrationError> {
    let value = tool_json(
        runner,
        Tool::Monitor,
        &["--json", "apply", name, "--dry-run"],
    )?;
    display_report(&value, "apply")
}

/// Applies a profile. Only called from the explicit GTK button / `--apply`.
pub fn display_apply(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<DisplayPlan, IntegrationError> {
    let value = tool_json(runner, Tool::Monitor, &["--json", "apply", name])?;
    display_report(&value, "apply")
}

pub fn display_restore_preview(
    runner: &dyn CommandRunner,
) -> Result<DisplayPlan, IntegrationError> {
    let value = tool_json(runner, Tool::Monitor, &["--json", "restore", "--dry-run"])?;
    display_report(&value, "restore")
}

pub fn display_restore(runner: &dyn CommandRunner) -> Result<DisplayPlan, IntegrationError> {
    let value = tool_json(runner, Tool::Monitor, &["--json", "restore"])?;
    display_report(&value, "restore")
}

/// Confirms a pending safe-apply and removes the rollback timer.
pub fn display_confirm(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Monitor, &["--json", "confirm"])
}

/// Cancels a pending safe-apply and rolls the previous layout back.
pub fn display_cancel(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Monitor, &["--json", "cancel"])
}

/// Saves the current outputs as a profile (`loom-monitor save NAME`).
pub fn display_save(runner: &dyn CommandRunner, name: &str) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Monitor, &["--json", "save", name])
}

/// Deletes a saved display profile.
pub fn display_delete(runner: &dyn CommandRunner, name: &str) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Monitor, &["--json", "delete", name])
}

/// Rewrites the profile and rules stores in the current schema.
pub fn display_migrate(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Monitor, &["--json", "migrate"])
}

/// Runs a loom-monitor JSON command and returns its `data`.
///
/// `mirror` exits non-zero for validation errors but still prints the JSON
/// envelope, so the envelope's `error` text is surfaced instead of the exit
/// status.
fn monitor_data_value(
    runner: &dyn CommandRunner,
    args: &[&str],
    command: &str,
) -> Result<Value, IntegrationError> {
    let result = run_tool(runner, Tool::Monitor, args);
    if !result.installed() {
        return Err(IntegrationError::missing(Tool::Monitor));
    }
    let value: Value = serde_json::from_str(result.stdout.trim()).map_err(|err| {
        let detail = detail_of(&result);
        IntegrationError::new(
            Tool::Monitor,
            if detail.is_empty() {
                format!("cannot parse the output as JSON: {err}")
            } else {
                format!("cannot parse the output as JSON: {err}: {detail}")
            },
        )
    })?;
    monitor_data(&value, Tool::Monitor, command).cloned()
}

/// Stores that `output` mirrors `source` in a saved profile
/// (`loom-monitor mirror set`), then resyncs `wl-mirror`.
pub fn monitor_mirror_set(
    runner: &dyn CommandRunner,
    profile: &str,
    output: &str,
    source: &str,
) -> Result<Value, IntegrationError> {
    monitor_data_value(
        runner,
        &[
            "--json",
            "mirror",
            "set",
            "--profile",
            profile,
            "--output",
            output,
            "--mirror-of",
            source,
        ],
        "mirror set",
    )
}

/// Removes the stored mirror for `output` (`loom-monitor mirror clear`).
pub fn monitor_mirror_clear(
    runner: &dyn CommandRunner,
    profile: &str,
    output: &str,
) -> Result<Value, IntegrationError> {
    monitor_data_value(
        runner,
        &[
            "--json",
            "mirror",
            "clear",
            "--profile",
            profile,
            "--output",
            output,
        ],
        "mirror clear",
    )
}

/// Names of the output matching rules, in store order.
pub fn monitor_rules(runner: &dyn CommandRunner) -> Result<Vec<String>, IntegrationError> {
    let value = tool_json(runner, Tool::Monitor, &["--json", "rules", "list"])?;
    let data = monitor_data(&value, Tool::Monitor, "rules list")?;
    let rules = data
        .get("rules")
        .ok_or_else(|| IntegrationError::new(Tool::Monitor, "rules list JSON has no `rules`"))?;
    as_array(rules, Tool::Monitor, "rules")?
        .iter()
        .map(|rule| required_string(rule, "name", Tool::Monitor))
        .collect()
}

/// What `loom-monitor rules explain` decided for each connected output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RulesExplanation {
    pub decisions: Vec<String>,
    pub warnings: Vec<String>,
    pub plan: DisplayPlan,
}

pub fn monitor_rules_explain(
    runner: &dyn CommandRunner,
) -> Result<RulesExplanation, IntegrationError> {
    // `rules explain` exits 1 when the planned profile has errors but still
    // prints the full envelope, so the JSON is parsed regardless of status.
    let result = run_tool(runner, Tool::Monitor, &["--json", "rules", "explain"]);
    if !result.installed() {
        return Err(IntegrationError::missing(Tool::Monitor));
    }
    let value: Value = serde_json::from_str(&result.stdout).map_err(|err| {
        IntegrationError::new(
            Tool::Monitor,
            format!(
                "cannot parse the output as JSON: {err}: {}",
                detail_of(&result)
            ),
        )
    })?;
    let data = value.get("data").ok_or_else(|| {
        IntegrationError::new(Tool::Monitor, "`rules explain` JSON has no `data` field")
    })?;
    let decisions = data
        .get("decisions")
        .and_then(Value::as_array)
        .map(|decisions| {
            decisions
                .iter()
                .map(|decision| {
                    let output = decision
                        .get("output")
                        .and_then(Value::as_str)
                        .unwrap_or("?");
                    let rule = decision
                        .get("rule")
                        .and_then(Value::as_str)
                        .unwrap_or("no matching rule");
                    let reason = decision
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    format!("{output}: {rule} ({reason})")
                })
                .collect()
        })
        .unwrap_or_default();
    let plan = data
        .get("plan")
        .ok_or_else(|| IntegrationError::new(Tool::Monitor, "rules explain JSON has no `plan`"))?;
    Ok(RulesExplanation {
        decisions,
        warnings: compact_list(data.get("warnings")),
        plan: display_plan_summary(plan, "rules explain")?,
    })
}

/// Applies the winning rule for every output (`loom-monitor rules apply`).
pub fn monitor_rules_apply(
    runner: &dyn CommandRunner,
    dry_run: bool,
) -> Result<DisplayPlan, IntegrationError> {
    let mut args = vec!["--json", "rules", "apply"];
    if dry_run {
        args.push("--dry-run");
    }
    let value = tool_json(runner, Tool::Monitor, &args)?;
    let data = monitor_data(&value, Tool::Monitor, "rules apply")?;
    match data.get("report").filter(|report| report.is_object()) {
        Some(report) => Ok(display_plan_fields(
            report,
            "rules apply",
            value.get("ok").and_then(Value::as_bool).unwrap_or(true),
            report
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("applied")
                .to_owned(),
        )),
        None => Ok(DisplayPlan {
            command: "rules apply".to_owned(),
            ok: value.get("ok").and_then(Value::as_bool).unwrap_or(true),
            dry_run,
            status: "no matching rules".to_owned(),
            actions: Vec::new(),
            warnings: compact_list(data.get("warnings")),
            errors: Vec::new(),
            resolved: Vec::new(),
        }),
    }
}

/// Reads the current logical output geometry for the arrangement editor.
pub fn display_positions(runner: &dyn CommandRunner) -> Result<Arrangement, IntegrationError> {
    let value = tool_json(runner, Tool::Monitor, &["--json", "position"])?;
    Arrangement::from_monitor_json(&value).map_err(|err| IntegrationError::new(Tool::Monitor, err))
}

/// One output's HDR state, read from `niri msg --json outputs`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HdrOutput {
    pub name: String,
    pub supported: bool,
    pub enabled: bool,
    pub active: bool,
    /// Configured mode: `auto`, `hybrid`, `on` or `off`.
    pub mode: String,
    /// Effective SDR reference luminance while HDR is active, in cd/m².
    pub reference_luminance: Option<f64>,
}

/// Runs the global `loomctl doctor` entrypoint and returns its report.
pub fn doctor_report(runner: &dyn CommandRunner) -> Result<String, IntegrationError> {
    let result = runner.run("loomctl", &["doctor", "--all"]);
    ensure_success(&result, Tool::Monitor)?;
    Ok(format!("{}\n{}", result.stdout, result.stderr))
}

// ---------------------------------------------------------------------------
// Auto HDR: loomctl auto-hdr-pick
// ---------------------------------------------------------------------------

/// One per-application Auto HDR rule from `loomctl auto-hdr-pick`'s state.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutoHdrRule {
    pub app_id: String,
    /// Per-app shader copy the generated window rule points at.
    pub shader: Option<String>,
    /// Reference luminance baked into that shader, in cd/m².
    pub reference: Option<f64>,
}

/// `loomctl auto-hdr-pick`'s JSON state file (`$XDG_STATE_HOME/loom/auto-hdr.json`).
pub fn auto_hdr_state_path() -> PathBuf {
    std::env::var_os("LOOM_AUTO_HDR_STATE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| loom_state::state_home().join("loom/auto-hdr.json"))
}

/// Reads the Auto HDR state. A missing file means no app has a rule yet.
pub fn auto_hdr_rules() -> Result<Vec<AutoHdrRule>, IntegrationError> {
    read_auto_hdr_rules(&auto_hdr_state_path())
}

fn read_auto_hdr_rules(path: &Path) -> Result<Vec<AutoHdrRule>, IntegrationError> {
    let error = |message: String| IntegrationError {
        tool: "loomctl",
        message,
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(error(format!("cannot read {}: {err}", path.display()))),
    };
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|err| error(format!("cannot parse {}: {err}", path.display())))?;
    let object = value.as_object().ok_or_else(|| {
        error(format!(
            "{} must contain a JSON object keyed by app id",
            path.display()
        ))
    })?;
    let mut rules: Vec<AutoHdrRule> = object
        .iter()
        .map(|(app_id, entry)| AutoHdrRule {
            app_id: app_id.clone(),
            shader: entry.get("path").and_then(Value::as_str).map(str::to_owned),
            reference: entry.get("reference").and_then(Value::as_f64),
        })
        .collect();
    rules.sort_by(|a, b| a.app_id.cmp(&b.app_id));
    Ok(rules)
}

/// Removes one app through the owning CLI, which rewrites the JSON state and
/// the generated KDL include (`loomctl auto-hdr-pick --remove APP_ID`).
pub fn auto_hdr_remove(runner: &dyn CommandRunner, app_id: &str) -> Result<(), IntegrationError> {
    let result = runner.run("loomctl", &["auto-hdr-pick", "--remove", app_id]);
    if !result.installed() {
        return Err(IntegrationError {
            tool: "loomctl",
            message: "loomctl is not installed; install it from your package manager".to_owned(),
        });
    }
    if !result.success() {
        let status = result
            .status
            .map(|code| code.to_string())
            .unwrap_or_default();
        return Err(IntegrationError {
            tool: "loomctl",
            message: format!(
                "auto-hdr-pick --remove {app_id} failed with exit status {status}: {}",
                detail_of(&result)
            ),
        });
    }
    Ok(())
}

fn niri_program() -> String {
    let explicit = std::env::var("LOOM_SETTINGS_NIRI")
        .ok()
        .filter(|value| !value.is_empty());
    pick_niri_program(explicit.as_deref(), on_path)
}

/// The client used for IPC: the explicit override, otherwise the Loom client
/// when installed. The upstream `niri` client cannot read the HDR output
/// fields nor set HDR, so it must not win just because it is on PATH.
fn pick_niri_program(explicit: Option<&str>, exists: impl Fn(&str) -> bool) -> String {
    match explicit {
        Some(explicit) => explicit.to_owned(),
        None if exists("loom-niri") => "loom-niri".to_owned(),
        None => "niri".to_owned(),
    }
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

fn niri_json(runner: &dyn CommandRunner, args: &[&str]) -> Result<Value, IntegrationError> {
    let program = niri_program();
    let result = runner.run(&program, args);
    ensure_success(&result, Tool::Monitor)?;
    serde_json::from_str(&result.stdout).map_err(|err| {
        IntegrationError::new(
            Tool::Monitor,
            format!("cannot parse the output as JSON: {err}"),
        )
    })
}

/// One workspace reported by `niri msg --json workspaces`.
///
/// Only the fields the Workspaces page shows are kept; the rest of niri's
/// workspace object (for example `active_window_id`) is ignored.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct WorkspaceSummary {
    pub id: u64,
    pub idx: u8,
    pub name: Option<String>,
    pub output: Option<String>,
    pub is_active: bool,
    pub is_focused: bool,
}

/// Reads the runtime workspace list for the Workspaces page.
pub fn workspaces(runner: &dyn CommandRunner) -> Result<Vec<WorkspaceSummary>, IntegrationError> {
    let value = niri_json(runner, &["msg", "--json", "workspaces"])?;
    serde_json::from_value(value).map_err(|err| {
        IntegrationError::new(
            Tool::Monitor,
            format!("cannot parse niri workspaces JSON: {err}"),
        )
    })
}

/// Reads every output's HDR capability and current mode for the Displays section.
pub fn display_hdr_outputs(runner: &dyn CommandRunner) -> Result<Vec<HdrOutput>, IntegrationError> {
    let value = niri_json(runner, &["msg", "--json", "outputs"])?;
    let outputs = value.as_object().ok_or_else(|| {
        IntegrationError::new(Tool::Monitor, "niri outputs JSON is not an object")
    })?;
    let mut result = Vec::new();
    for (name, output) in outputs {
        result.push(HdrOutput {
            name: name.clone(),
            supported: output
                .get("hdr_supported")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            enabled: output
                .get("hdr_enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            active: output
                .get("hdr_active")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            mode: output
                .get("hdr_mode")
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .to_owned(),
            reference_luminance: output
                .get("hdr_reference_luminance")
                .and_then(Value::as_f64),
        });
    }
    result.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(result)
}

/// Applies a runtime HDR mode through `niri msg output <output> hdr <mode>`.
pub fn display_hdr_set(
    runner: &dyn CommandRunner,
    output: &str,
    mode: &str,
) -> Result<(), IntegrationError> {
    if !matches!(mode, "auto" | "hybrid" | "on" | "off") {
        return Err(IntegrationError::new(
            Tool::Monitor,
            format!("invalid HDR mode `{mode}`"),
        ));
    }
    let program = niri_program();
    let result = runner.run(&program, &["msg", "output", output, "hdr", mode]);
    ensure_success(&result, Tool::Monitor)
}

/// Changes the software HDR reference luminance for an output at runtime.
pub fn display_hdr_reference_set(
    runner: &dyn CommandRunner,
    output: &str,
    mode: &str,
    nits: f64,
) -> Result<(), IntegrationError> {
    let program = niri_program();
    let nits = format!("{nits:.1}");
    let result = runner.run(
        &program,
        &[
            "msg",
            "output",
            output,
            "hdr",
            mode,
            "--reference-luminance",
            &nits,
        ],
    );
    ensure_success(&result, Tool::Monitor)
}

fn display_arrange_plan(
    runner: &dyn CommandRunner,
    plan: &str,
    dry_run: bool,
) -> Result<DisplayPlan, IntegrationError> {
    let mut args = vec!["--json", "arrange", "--plan", plan];
    if dry_run {
        args.push("--dry-run");
    }
    let value = tool_json(runner, Tool::Monitor, &args)?;
    display_report(&value, "arrange")
}

/// Dry-runs an arrangement plan (`loom-monitor arrange --plan ... --dry-run`).
pub fn display_arrange_preview(
    runner: &dyn CommandRunner,
    plan: &str,
) -> Result<DisplayPlan, IntegrationError> {
    display_arrange_plan(runner, plan, true)
}

/// Applies an arrangement plan. Only called from an explicit Apply button.
pub fn display_arrange(
    runner: &dyn CommandRunner,
    plan: &str,
) -> Result<DisplayPlan, IntegrationError> {
    display_arrange_plan(runner, plan, false)
}

// ---------------------------------------------------------------------------
// Sessions: loom-session
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionContext {
    pub name: String,
    pub workspaces: usize,
    pub windows: usize,
    pub outputs: Vec<String>,
    pub commands: usize,
    pub profiles: usize,
    pub hooks: usize,
    pub template: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionOutcome {
    pub context: String,
    pub ok: bool,
    pub dry_run: bool,
    pub partial: bool,
    pub applied: usize,
    pub skipped: usize,
    pub unmatched: usize,
    pub profiles: usize,
    pub error: Option<String>,
}

pub fn session_contexts(runner: &dyn CommandRunner) -> Result<Vec<String>, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["list"])?;
    string_list(&value, Tool::Session, "contexts")
}

pub fn session_context(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<SessionContext, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["show", name])?;
    Ok(session_context_value(name, &value))
}

fn session_context_value(name: &str, value: &Value) -> SessionContext {
    let count = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0)
    };
    SessionContext {
        name: name.to_owned(),
        workspaces: count("workspaces"),
        windows: count("windows"),
        outputs: value
            .get("outputs")
            .and_then(Value::as_object)
            .map(|outputs| outputs.keys().cloned().collect())
            .unwrap_or_default(),
        commands: value
            .get("command_map")
            .and_then(Value::as_object)
            .map(|commands| commands.len())
            .unwrap_or(0),
        profiles: value
            .get("profiles")
            .and_then(Value::as_object)
            .map(|profiles| profiles.len())
            .unwrap_or(0),
        hooks: value
            .get("hooks")
            .and_then(Value::as_object)
            .map(|hooks| {
                hooks
                    .values()
                    .filter_map(Value::as_array)
                    .map(Vec::len)
                    .sum()
            })
            .unwrap_or(0),
        template: option_string(value.get("template")),
    }
}

/// Captures the current session as a context (`loom-session capture <name>`).
///
/// This is a mutation with no preview; callers must ask the user first.
pub fn session_capture(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<SessionContext, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["capture", name])?;
    Ok(session_context_value(name, &value))
}

/// One snapshot in `loom-session history list`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionHistoryEntry {
    pub id: String,
    pub name: String,
    pub created_at: u64,
    pub trigger: String,
    pub windows: usize,
    pub workspaces: usize,
}

pub fn session_history(
    runner: &dyn CommandRunner,
) -> Result<Vec<SessionHistoryEntry>, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["history", "list"])?;
    let entries = as_array(&value, Tool::Session, "history")?;
    entries
        .iter()
        .map(|entry| {
            Ok(SessionHistoryEntry {
                id: required_string(entry, "id", Tool::Session)?,
                name: entry
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                created_at: entry.get("created_at").and_then(Value::as_u64).unwrap_or(0),
                trigger: entry
                    .get("trigger")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                windows: entry.get("windows").and_then(Value::as_u64).unwrap_or(0) as usize,
                workspaces: entry.get("workspaces").and_then(Value::as_u64).unwrap_or(0) as usize,
            })
        })
        .collect()
}

fn session_outcome(value: &Value) -> Result<SessionOutcome, IntegrationError> {
    let count = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0)
    };
    Ok(SessionOutcome {
        context: required_string(value, "context", Tool::Session)?,
        ok: value.get("ok").and_then(Value::as_bool).unwrap_or(false),
        dry_run: value
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        partial: value
            .get("partial")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        applied: count("applied"),
        skipped: count("skipped"),
        unmatched: count("unmatched"),
        profiles: count("profiles"),
        error: option_string(value.get("error")),
    })
}

/// Plans a restore without changing anything (`loom-session explain`).
pub fn session_explain(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<SessionOutcome, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["explain", name])?;
    session_outcome(&value)
}

/// Restores a context. Only called from an explicit action.
pub fn session_activate(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<SessionOutcome, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["restore", name])?;
    session_outcome(&value)
}

/// Deletes a saved context (`loom-session delete NAME`).
pub fn session_delete(runner: &dyn CommandRunner, name: &str) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Session, &["delete", name])
}

/// Renames a context in place (`loom-session rename OLD NEW`).
pub fn session_rename(
    runner: &dyn CommandRunner,
    from: &str,
    to: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Session, &["rename", from, to])
}

/// One built-in context template.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionTemplate {
    pub name: String,
    pub description: String,
    pub placeholders: Vec<String>,
}

pub fn session_templates(
    runner: &dyn CommandRunner,
) -> Result<Vec<SessionTemplate>, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["template", "list"])?;
    as_array(&value, Tool::Session, "templates")?
        .iter()
        .map(|template| {
            Ok(SessionTemplate {
                name: required_string(template, "name", Tool::Session)?,
                description: template
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                placeholders: template
                    .get("placeholders")
                    .map(|placeholders| string_list(placeholders, Tool::Session, "placeholders"))
                    .transpose()?
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// Raw blueprint for one template (`loom-session template show NAME`).
pub fn session_template_show(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Session, &["template", "show", name])
}

/// Renders a template into a context. `force` replaces an existing context.
pub fn session_template_apply(
    runner: &dyn CommandRunner,
    template: &str,
    context: &str,
    values: &[(String, String)],
    force: bool,
) -> Result<SessionContext, IntegrationError> {
    let mut args = vec![
        "template".to_owned(),
        "apply".to_owned(),
        template.to_owned(),
        context.to_owned(),
    ];
    for (key, value) in values {
        args.push("--set".to_owned());
        args.push(format!("{key}={value}"));
    }
    if force {
        args.push("--force".to_owned());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let value = tool_json(runner, Tool::Session, &refs)?;
    Ok(session_context_value(context, &value))
}

/// Outcome of `loom-session deactivate`: hooks only, no compositor changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionDeactivate {
    pub context: String,
    pub dry_run: bool,
    pub ok: bool,
    pub profiles: usize,
    pub error: Option<String>,
}

pub fn session_deactivate(
    runner: &dyn CommandRunner,
    name: &str,
    dry_run: bool,
) -> Result<SessionDeactivate, IntegrationError> {
    let mut args = vec!["deactivate", name];
    if dry_run {
        args.push("--dry-run");
    }
    let value = tool_json(runner, Tool::Session, &args)?;
    Ok(SessionDeactivate {
        context: value
            .get("context")
            .and_then(Value::as_str)
            .unwrap_or(name)
            .to_owned(),
        dry_run: value
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(dry_run),
        ok: value.get("ok").and_then(Value::as_bool).unwrap_or(false),
        profiles: value
            .get("profiles")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0),
        error: option_string(value.get("error")),
    })
}

/// Writes one context (or the whole store when `name` is `None`) to `path`.
pub fn session_export(
    runner: &dyn CommandRunner,
    name: Option<&str>,
    path: &std::path::Path,
) -> Result<Value, IntegrationError> {
    let path = path.display().to_string();
    let mut args = vec!["export"];
    if let Some(name) = name {
        args.push(name);
    }
    args.push("--file");
    args.push(&path);
    tool_json(runner, Tool::Session, &args)
}

/// Imports a store or one context from `path` (merge unless `replace`).
pub fn session_import(
    runner: &dyn CommandRunner,
    path: &std::path::Path,
    replace: bool,
    name: Option<&str>,
) -> Result<Value, IntegrationError> {
    let path = path.display().to_string();
    let mut args = vec!["import", "--file", &path];
    if replace {
        args.push("--replace");
    }
    if let Some(name) = name {
        args.push("--name");
        args.push(name);
    }
    tool_json(runner, Tool::Session, &args)
}

// --- History -------------------------------------------------------------

pub fn session_history_show(
    runner: &dyn CommandRunner,
    key: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Session, &["history", "show", key])
}

pub fn session_history_restore(
    runner: &dyn CommandRunner,
    key: &str,
) -> Result<SessionOutcome, IntegrationError> {
    let value = tool_json(runner, Tool::Session, &["history", "restore", key])?;
    session_outcome(&value)
}

/// Prunes history to the newest `keep` entries (`None` keeps the CLI default).
pub fn session_history_prune(
    runner: &dyn CommandRunner,
    keep: Option<usize>,
) -> Result<Value, IntegrationError> {
    let keep = keep.map(|keep| keep.to_string());
    let mut args = vec!["history", "prune"];
    if let Some(keep) = &keep {
        args.push("--keep");
        args.push(keep);
    }
    tool_json(runner, Tool::Session, &args)
}

/// Records one manual history snapshot without changing any context.
pub fn session_snapshot(runner: &dyn CommandRunner, name: &str) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Session, &["snapshot", "--name", name])
}

// ---------------------------------------------------------------------------
// Wallpaper: loom-wallpaper
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WallpaperScene {
    pub name: String,
    pub default: Option<String>,
    pub workspaces: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WallpaperStatus {
    pub enabled: bool,
    pub fallback: Option<String>,
    pub active: Option<String>,
    pub scenes: Vec<WallpaperScene>,
    pub session_scenes: Vec<(String, String)>,
    pub backend: String,
    pub native_available: bool,
    pub native_error: Option<String>,
    pub template: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WallpaperPlan {
    pub dry_run: bool,
    pub backend: String,
    pub mode: Option<String>,
    pub images: Vec<(String, Option<String>)>,
    pub image: Option<String>,
    pub template: Option<String>,
}

/// A parsed wallpaper target key.
///
/// The store keeps target keys as strings: `default` is the shared target,
/// `workspace:<name>` and `output:<connector>` narrow it to one workspace or
/// monitor, `output:<connector>/workspace:<name>` to one workspace on one
/// monitor, and a bare key is the legacy form of `workspace:<name>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TargetKey {
    /// `default`: every workspace on every output.
    Shared,
    /// `workspace:<name>`.
    Workspace(String),
    /// `output:<connector>`.
    Output(String),
    /// `output:<connector>/workspace:<name>`.
    OutputWorkspace { output: String, workspace: String },
    /// A bare workspace name, written before target keys existed.
    LegacyWorkspace(String),
}

/// A stored target key that cannot be addressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetKeyError {
    /// The key as stored.
    pub key: String,
    /// What is wrong with it.
    pub reason: String,
}

impl fmt::Display for TargetKeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid target key `{}`: {}",
            self.key, self.reason
        )
    }
}

impl std::error::Error for TargetKeyError {}

impl TargetKey {
    /// Parses one stored key.
    ///
    /// `workspace:<name>`, `output:<connector>`,
    /// `output:<connector>/workspace:<name>` and `default` are the target
    /// forms; a bare key is the legacy `workspace:<name>`.
    pub fn parse(key: &str) -> Result<Self, TargetKeyError> {
        let invalid = |reason: &str| TargetKeyError {
            key: key.to_owned(),
            reason: reason.to_owned(),
        };
        if key.is_empty() {
            return Err(invalid("the key is empty"));
        }
        if key == "default" {
            return Ok(Self::Shared);
        }
        if let Some(rest) = key.strip_prefix("output:") {
            let (output, workspace) = match rest.split_once("/workspace:") {
                Some((output, workspace)) => (output, Some(workspace)),
                None => (rest, None),
            };
            if output.is_empty() {
                return Err(invalid("the output name is empty"));
            }
            if output.contains('/') {
                return Err(invalid(
                    "expected `output:<connector>` or `output:<connector>/workspace:<name>`",
                ));
            }
            if let Some(workspace) = workspace {
                if workspace.is_empty() {
                    return Err(invalid("the workspace name is empty"));
                }
                return Ok(Self::OutputWorkspace {
                    output: output.to_owned(),
                    workspace: workspace.to_owned(),
                });
            }
            return Ok(Self::Output(output.to_owned()));
        }
        if let Some(workspace) = key.strip_prefix("workspace:") {
            if workspace.is_empty() {
                return Err(invalid("the workspace name is empty"));
            }
            return Ok(Self::Workspace(workspace.to_owned()));
        }
        if key.contains(':') {
            return Err(invalid(
                "expected `workspace:<name>`, `output:<connector>`, \
                 `output:<connector>/workspace:<name>`, `default` or a bare workspace name",
            ));
        }
        Ok(Self::LegacyWorkspace(key.to_owned()))
    }

    /// The key with every target prefixed; a legacy bare key becomes
    /// `workspace:<name>` for display.
    pub fn canonical(&self) -> String {
        match self {
            Self::Shared => "default".to_owned(),
            Self::Workspace(name) => format!("workspace:{name}"),
            Self::Output(connector) => format!("output:{connector}"),
            Self::OutputWorkspace { output, workspace } => {
                format!("output:{output}/workspace:{workspace}")
            }
            Self::LegacyWorkspace(name) => format!("workspace:{name}"),
        }
    }

    /// The exact key to write: a legacy bare key stays bare so the write
    /// reaches the entry that already exists.
    pub fn store_key(&self) -> String {
        match self {
            Self::LegacyWorkspace(name) => name.clone(),
            other => other.canonical(),
        }
    }

    /// The workspace this target names, if any.
    pub fn workspace(&self) -> Option<&str> {
        match self {
            Self::Workspace(name) | Self::LegacyWorkspace(name) => Some(name),
            Self::OutputWorkspace { workspace, .. } => Some(workspace),
            Self::Shared | Self::Output(_) => None,
        }
    }

    /// The output this target names, if any.
    pub fn output(&self) -> Option<&str> {
        match self {
            Self::Output(connector) => Some(connector),
            Self::OutputWorkspace { output, .. } => Some(output),
            Self::Shared | Self::Workspace(_) | Self::LegacyWorkspace(_) => None,
        }
    }

    /// Whether this is the scene-wide `default` target.
    pub fn is_shared(&self) -> bool {
        matches!(self, Self::Shared)
    }
}

/// One rotation stored under a target key (`workspace:<name>`,
/// `output:<connector>`, `output:<connector>/workspace:<name>` or `default`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WallpaperPlaylist {
    pub images: Vec<String>,
    pub interval_secs: u64,
    pub shuffle: bool,
}

/// Everything assigned to one target key: its image and its playlist.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WallpaperTarget {
    pub key: String,
    pub image: Option<String>,
    pub playlist: Option<WallpaperPlaylist>,
    /// The playlist shown is the scene-wide fallback, not one stored under
    /// `key`; editing it must be explicit about affecting every target.
    pub playlist_shared: bool,
    /// Why `key` is not a valid target key; `None` for a valid one. An
    /// invalid key is still listed (with its stored image and playlist) so it
    /// is visible instead of silently ignored.
    pub problem: Option<String>,
}

pub fn wallpaper_status(runner: &dyn CommandRunner) -> Result<WallpaperStatus, IntegrationError> {
    let value = tool_json(runner, Tool::Wallpaper, &["status"])?;
    let scenes = value
        .get("scenes")
        .and_then(Value::as_object)
        .map(|scenes| {
            scenes
                .iter()
                .map(|(name, scene)| WallpaperScene {
                    name: name.clone(),
                    default: option_string(scene.get("default")),
                    workspaces: scene
                        .get("wallpapers")
                        .and_then(Value::as_object)
                        .map(|workspaces| workspaces.keys().cloned().collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let backend = value.get("backend");
    Ok(WallpaperStatus {
        enabled: value
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        fallback: option_string(value.get("fallback")),
        active: option_string(value.get("active")),
        scenes,
        session_scenes: value
            .get("session_scenes")
            .and_then(Value::as_object)
            .map(|sessions| {
                sessions
                    .iter()
                    .filter_map(|(session, scene)| {
                        Some((session.clone(), scene.as_str()?.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        backend: backend
            .and_then(|backend| backend.get("requested"))
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_owned(),
        native_available: backend
            .and_then(|backend| backend.get("native_available"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        native_error: backend.and_then(|backend| option_string(backend.get("native_error"))),
        template: option_string(value.get("template")),
    })
}

pub fn wallpaper_scenes(runner: &dyn CommandRunner) -> Result<Vec<String>, IntegrationError> {
    let value = tool_json(runner, Tool::Wallpaper, &["scene", "list"])?;
    string_list(&value, Tool::Wallpaper, "scenes")
}

pub fn wallpaper_use(runner: &dyn CommandRunner, name: &str) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["scene", "use", name])
}

/// Clears the active scene so `loom-wallpaper apply` renders nothing.
pub fn wallpaper_disable(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["scene", "disable"])
}

/// Creates an empty scene; an existing name is an error.
pub fn wallpaper_scene_create(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["scene", "create", name])
}

/// Renames a scene, keeping its content; the active scene and bindings follow.
pub fn wallpaper_scene_rename(
    runner: &dyn CommandRunner,
    old: &str,
    new: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["scene", "rename", old, new])
}

/// Copies a scene under a new name.
pub fn wallpaper_scene_duplicate(
    runner: &dyn CommandRunner,
    source: &str,
    destination: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "duplicate", source, destination],
    )
}

/// Removes one image (`default` or a workspace override) from a scene.
///
/// The key is passed exactly as stored and is not validated: removal is also
/// how an invalid stored key is cleaned up.
pub fn wallpaper_unset(
    runner: &dyn CommandRunner,
    scene: &str,
    workspace: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "unset", scene, workspace],
    )
}

/// Parses the target a write addresses. An invalid key is refused before the
/// CLI runs, so a typo cannot become another stored target.
fn writable_target(target: &str) -> Result<TargetKey, IntegrationError> {
    TargetKey::parse(target).map_err(|err| IntegrationError::new(Tool::Wallpaper, err.to_string()))
}

/// Creates a scene (when missing) or replaces one image: `default` or a
/// workspace key.
pub fn wallpaper_set(
    runner: &dyn CommandRunner,
    scene: &str,
    workspace: &str,
    image: &Path,
) -> Result<Value, IntegrationError> {
    let workspace = writable_target(workspace)?.store_key();
    let image = image.display().to_string();
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "set", scene, &workspace, &image],
    )
}

/// Prints one scene's images, rotation and metadata.
pub fn wallpaper_show(runner: &dyn CommandRunner, scene: &str) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["scene", "show", scene])
}

/// Every target configured on a scene, plus `default` (the shared target),
/// with the effective image and playlist for each key.
///
/// Keys come from the `wallpapers` and `playlists` maps of `scene show`;
/// `default` also carries the scene-level `default` image and falls back to the
/// legacy scene playlist, because that is what `resolve_at` uses when no
/// target-specific value exists. A key the target model cannot address is
/// still listed, with [`WallpaperTarget::problem`] set.
pub fn wallpaper_targets(
    runner: &dyn CommandRunner,
    scene: &str,
) -> Result<Vec<WallpaperTarget>, IntegrationError> {
    let value = wallpaper_show(runner, scene)?;
    let wallpapers = value
        .get("wallpapers")
        .map(|wallpapers| as_object(wallpapers, Tool::Wallpaper, "wallpapers"))
        .transpose()?;
    let playlists = value
        .get("playlists")
        .map(|playlists| as_object(playlists, Tool::Wallpaper, "playlists"))
        .transpose()?;
    let legacy_playlist = value
        .get("playlist")
        .map(parse_wallpaper_playlist)
        .transpose()?;
    let mut keys = BTreeSet::from(["default".to_owned()]);
    keys.extend(
        wallpapers
            .into_iter()
            .flat_map(|wallpapers| wallpapers.keys())
            .chain(playlists.into_iter().flat_map(|playlists| playlists.keys()))
            .cloned(),
    );
    keys.into_iter()
        .map(|key| {
            let image = wallpapers
                .and_then(|wallpapers| wallpapers.get(&key))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    if key == "default" {
                        option_string(value.get("default"))
                    } else {
                        None
                    }
                });
            let playlist = playlists
                .and_then(|playlists| playlists.get(&key))
                .map(parse_wallpaper_playlist)
                .transpose()?;
            let legacy = if key == "default" {
                legacy_playlist.clone()
            } else {
                None
            };
            let playlist_shared = playlist.is_none() && legacy.is_some();
            let problem = TargetKey::parse(&key).err().map(|err| err.to_string());
            Ok(WallpaperTarget {
                key,
                image,
                playlist: playlist.or(legacy),
                playlist_shared,
                problem,
            })
        })
        .collect()
}

fn parse_wallpaper_playlist(value: &Value) -> Result<WallpaperPlaylist, IntegrationError> {
    if !value.is_object() {
        return Err(IntegrationError::new(
            Tool::Wallpaper,
            "expected a JSON object for a playlist",
        ));
    }
    let images = match value.get("images") {
        Some(images) => string_list(images, Tool::Wallpaper, "playlist images")?,
        None => Vec::new(),
    };
    Ok(WallpaperPlaylist {
        images,
        interval_secs: value
            .get("interval_secs")
            .and_then(Value::as_u64)
            .unwrap_or(1),
        shuffle: value
            .get("shuffle")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Sets the image for one target key (`default`, `workspace:<name>`,
/// `output:<connector>` or `output:<connector>/workspace:<name>`).
pub fn wallpaper_set_target_image(
    runner: &dyn CommandRunner,
    scene: &str,
    target: &str,
    image: &str,
) -> Result<Value, IntegrationError> {
    let target = writable_target(target)?.store_key();
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "set", scene, &target, image],
    )
}

/// Removes the image for one target key.
pub fn wallpaper_clear_target(
    runner: &dyn CommandRunner,
    scene: &str,
    target: &str,
) -> Result<Value, IntegrationError> {
    let target = writable_target(target)?.store_key();
    tool_json(runner, Tool::Wallpaper, &["scene", "unset", scene, &target])
}

/// Edits the playlist stored under one target key: `add`, `remove`, `list`,
/// `interval` or `shuffle`, with the verb's argument when it needs one.
pub fn wallpaper_playlist(
    runner: &dyn CommandRunner,
    scene: &str,
    target: &str,
    verb: &str,
    arg: Option<&str>,
) -> Result<Value, IntegrationError> {
    let target = writable_target(target)?.store_key();
    let mut args = vec!["scene", "playlist", scene, "--for", &target, verb];
    if let Some(arg) = arg {
        args.push(arg);
    }
    tool_json(runner, Tool::Wallpaper, &args)
}

/// Moves one image inside a target's playlist; `from` and `to` are 1-based
/// positions, so the editor's Up/Down buttons persist without replacing the
/// whole playlist.
pub fn wallpaper_playlist_move(
    runner: &dyn CommandRunner,
    scene: &str,
    target: &str,
    from: usize,
    to: usize,
) -> Result<Value, IntegrationError> {
    let target = writable_target(target)?.store_key();
    let from = from.to_string();
    let to = to.to_string();
    tool_json(
        runner,
        Tool::Wallpaper,
        &[
            "scene", "playlist", scene, "--for", &target, "move", &from, &to,
        ],
    )
}

/// Moves one image inside the scene-wide legacy playlist (no `--for`), so a
/// reorder of the shared fallback edits it in place.
pub fn wallpaper_playlist_legacy_move(
    runner: &dyn CommandRunner,
    scene: &str,
    from: usize,
    to: usize,
) -> Result<Value, IntegrationError> {
    let from = from.to_string();
    let to = to.to_string();
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "playlist", scene, "move", &from, &to],
    )
}

/// Edits the scene-wide legacy playlist (the one used when no target has its
/// own).
pub fn wallpaper_playlist_legacy(
    runner: &dyn CommandRunner,
    scene: &str,
    verb: &str,
    arg: Option<&str>,
) -> Result<Value, IntegrationError> {
    let mut args = vec!["scene", "playlist", scene, verb];
    if let Some(arg) = arg {
        args.push(arg);
    }
    tool_json(runner, Tool::Wallpaper, &args)
}

/// Removes one playlist: the target's own when `target` is set, otherwise the
/// scene-wide legacy playlist.
pub fn wallpaper_playlist_clear(
    runner: &dyn CommandRunner,
    scene: &str,
    target: Option<&str>,
) -> Result<Value, IntegrationError> {
    let target = target
        .map(writable_target)
        .transpose()?
        .map(|target| target.store_key());
    let mut args = vec!["scene", "playlist", scene];
    if let Some(target) = &target {
        args.push("--for");
        args.push(target);
    }
    args.push("clear");
    tool_json(runner, Tool::Wallpaper, &args)
}

/// Deletes a scene and clears it from the active selection.
pub fn wallpaper_delete(
    runner: &dyn CommandRunner,
    scene: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["scene", "delete", scene])
}

/// Binds a scene to a session name (`--session` selects it).
pub fn wallpaper_session(
    runner: &dyn CommandRunner,
    session: &str,
    scene: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "session", session, scene],
    )
}

/// Removes a session -> scene binding.
pub fn wallpaper_unbind_session(
    runner: &dyn CommandRunner,
    session: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "session", session, "none"],
    )
}

/// Enables or disables painting without touching the configured scenes.
pub fn wallpaper_set_enabled(
    runner: &dyn CommandRunner,
    enabled: bool,
) -> Result<Value, IntegrationError> {
    let command = if enabled { "enable" } else { "disable" };
    tool_json(runner, Tool::Wallpaper, &[command])
}

/// Store-wide colour for outputs without an image (`none` restores the
/// built-in colour; a scene backdrop still wins over it).
pub fn wallpaper_fallback(
    runner: &dyn CommandRunner,
    colour: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["fallback", colour])
}

pub fn wallpaper_fit(
    runner: &dyn CommandRunner,
    scene: &str,
    fit: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["scene", "fit", scene, fit])
}

pub fn wallpaper_backdrop(
    runner: &dyn CommandRunner,
    scene: &str,
    colour: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "backdrop", scene, colour],
    )
}

pub fn wallpaper_random(
    runner: &dyn CommandRunner,
    scene: &str,
    on: bool,
) -> Result<Value, IntegrationError> {
    let toggle = if on { "on" } else { "off" };
    tool_json(runner, Tool::Wallpaper, &["scene", "random", scene, toggle])
}

/// Sets or clears (`none`) the native cross-fade for a scene.
pub fn wallpaper_transition(
    runner: &dyn CommandRunner,
    scene: &str,
    milliseconds: &str,
    easing: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "transition", scene, milliseconds, easing],
    )
}

pub fn wallpaper_playlist_add(
    runner: &dyn CommandRunner,
    scene: &str,
    image: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "playlist", scene, "add", image],
    )
}

pub fn wallpaper_playlist_remove(
    runner: &dyn CommandRunner,
    scene: &str,
    image: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "playlist", scene, "remove", image],
    )
}

pub fn wallpaper_playlist_interval(
    runner: &dyn CommandRunner,
    scene: &str,
    seconds: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "playlist", scene, "interval", seconds],
    )
}

pub fn wallpaper_playlist_shuffle(
    runner: &dyn CommandRunner,
    scene: &str,
    on: bool,
) -> Result<Value, IntegrationError> {
    let toggle = if on { "on" } else { "off" };
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "playlist", scene, "shuffle", toggle],
    )
}

pub fn wallpaper_rule_add(
    runner: &dyn CommandRunner,
    scene: &str,
    start: &str,
    end: &str,
    image: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "rule", scene, "add", start, end, image],
    )
}

pub fn wallpaper_rule_remove(
    runner: &dyn CommandRunner,
    scene: &str,
    index: &str,
) -> Result<Value, IntegrationError> {
    tool_json(
        runner,
        Tool::Wallpaper,
        &["scene", "rule", scene, "remove", index],
    )
}

/// Exports a scene. With a path the tool writes the file; without one the
/// scene JSON is printed and returned.
pub fn wallpaper_export(
    runner: &dyn CommandRunner,
    scene: &str,
    path: Option<&Path>,
) -> Result<String, IntegrationError> {
    let path_text = path.map(|path| path.display().to_string());
    let mut args = vec!["scene", "export", scene];
    if let Some(path) = &path_text {
        args.push(path);
    }
    let result = run_tool(runner, Tool::Wallpaper, &args);
    ensure_success(&result, Tool::Wallpaper)?;
    Ok(result.stdout.trim().to_owned())
}

/// Imports a scene JSON file, optionally under a new name.
pub fn wallpaper_import(
    runner: &dyn CommandRunner,
    path: &Path,
    name: Option<&str>,
) -> Result<Value, IntegrationError> {
    let path_text = path.display().to_string();
    let mut args = vec!["scene", "import", path_text.as_str()];
    if let Some(name) = name {
        args.push(name);
    }
    tool_json(runner, Tool::Wallpaper, &args)
}

/// Clears every scene (and the active/session selections).
///
/// This is distinct from `scene disable`, which keeps the scenes and only
/// clears the active selection: here the state file becomes an empty store.
pub fn wallpaper_clear_store(path: &Path) -> Result<String, IntegrationError> {
    let empty = serde_json::json!({ "scenes": {} });
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            IntegrationError::new(
                Tool::Wallpaper,
                format!("cannot create {}: {err}", parent.display()),
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(&empty).map_err(|err| {
        IntegrationError::new(Tool::Wallpaper, format!("cannot encode state: {err}"))
    })?;
    if path.exists() {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let backup = path.with_extension(format!("json.bak-{millis}"));
        std::fs::copy(path, &backup).map_err(|err| {
            IntegrationError::new(
                Tool::Wallpaper,
                format!("cannot back up to {}: {err}", backup.display()),
            )
        })?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|err| {
        IntegrationError::new(
            Tool::Wallpaper,
            format!("cannot write {}: {err}", tmp.display()),
        )
    })?;
    std::fs::rename(&tmp, path).map_err(|err| {
        IntegrationError::new(
            Tool::Wallpaper,
            format!("cannot replace {}: {err}", path.display()),
        )
    })?;
    Ok(format!("Cleared all scenes in {}", path.display()))
}

fn wallpaper_plan(value: Value) -> Result<WallpaperPlan, IntegrationError> {
    let images = value
        .get("images")
        .and_then(Value::as_object)
        .map(|images| {
            images
                .iter()
                .map(|(output, image)| (output.clone(), option_string(Some(image))))
                .collect()
        })
        .unwrap_or_default();
    Ok(WallpaperPlan {
        dry_run: value
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        backend: value
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_owned(),
        mode: option_string(value.get("mode")),
        images,
        image: option_string(value.get("image")),
        template: option_string(value.get("template")),
    })
}

pub fn wallpaper_preview(runner: &dyn CommandRunner) -> Result<WallpaperPlan, IntegrationError> {
    let value = tool_json(runner, Tool::Wallpaper, &["apply", "--dry-run"])?;
    wallpaper_plan(value)
}

pub fn wallpaper_apply(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Wallpaper, &["apply"])
}

/// Starts `loom-wallpaper apply` without waiting for it.
///
/// The native backend keeps running to stay on screen, so the GTK window must
/// not block on it. The command backend also detaches cleanly; its output is
/// not needed to refresh the status view.
pub fn wallpaper_apply_detached() -> Result<String, IntegrationError> {
    let program = program_for(Tool::Wallpaper);
    let mut child = std::process::Command::new(&program)
        .arg("apply")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|err| {
            IntegrationError::new(Tool::Wallpaper, format!("cannot run {program}: {err}"))
        })?;
    let pid = child.id();
    // The GUI is long-lived; reap the detached backend instead of leaving a
    // zombie for every Apply press.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(format!(
        "started {program} apply (pid {pid}); use loom-wallpaper watch to follow workspaces"
    ))
}

// ---------------------------------------------------------------------------
// Audio: loom-audio
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioStatus {
    pub requested_backend: String,
    pub active_backend: Option<String>,
    pub description: Option<String>,
    pub degraded: bool,
    pub reason: Option<String>,
    pub config: Option<String>,
    pub current_default: Option<String>,
    pub configured_default: Option<String>,
    pub rules: usize,
    pub restore_count: usize,
    pub attempts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioSink {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub volume: Option<f64>,
    pub mute: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioSource {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub volume: Option<f64>,
    pub mute: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioSinks {
    pub backend: String,
    pub default: Option<String>,
    pub sinks: Vec<AudioSink>,
}

/// The active backend plus every sink and source, with current volume/mute.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioDevices {
    pub backend: String,
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
    pub sinks: Vec<AudioSink>,
    pub sources: Vec<AudioSource>,
}

/// Which device list a mixer change addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioDeviceKind {
    Sink,
    Source,
}

impl AudioDeviceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sink => "sink",
            Self::Source => "source",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioRule {
    pub app: String,
    pub sink: String,
    pub priority: i32,
    pub volume: Option<f64>,
    pub mute: Option<bool>,
}

pub fn audio_status(runner: &dyn CommandRunner) -> Result<AudioStatus, IntegrationError> {
    let value = tool_json(runner, Tool::Audio, &["status"])?;
    Ok(AudioStatus {
        requested_backend: value
            .get("requested_backend")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_owned(),
        active_backend: option_string(value.get("active_backend")),
        description: option_string(value.get("active_backend_description")),
        degraded: value
            .get("degraded")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        reason: option_string(value.get("reason")),
        config: option_string(value.get("config")),
        current_default: option_string(value.get("current_default")),
        configured_default: option_string(value.get("configured_default")),
        rules: value
            .get("rules")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0),
        restore_count: value
            .get("restore_count")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        attempts: value
            .get("attempts")
            .and_then(Value::as_array)
            .map(|attempts| {
                attempts
                    .iter()
                    .map(|attempt| {
                        format!(
                            "{}: {}",
                            attempt
                                .get("backend")
                                .and_then(Value::as_str)
                                .unwrap_or("?"),
                            attempt.get("error").map(compact).unwrap_or_default()
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn parse_audio_sinks(value: &Value) -> Result<Vec<AudioSink>, IntegrationError> {
    let sinks = value
        .get("sinks")
        .map(|sinks| {
            as_array(sinks, Tool::Audio, "sinks").map(|sinks| {
                sinks
                    .iter()
                    .map(|sink| AudioSink {
                        id: sink.get("id").and_then(Value::as_u64).unwrap_or(0) as u32,
                        name: sink
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        description: sink
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        volume: sink.get("volume").and_then(Value::as_f64),
                        mute: sink.get("mute").and_then(Value::as_bool),
                    })
                    .collect()
            })
        })
        .transpose()?
        .unwrap_or_default();
    Ok(sinks)
}

fn parse_audio_sources(value: &Value) -> Result<Vec<AudioSource>, IntegrationError> {
    let sources = value
        .get("sources")
        .map(|sources| {
            as_array(sources, Tool::Audio, "sources").map(|sources| {
                sources
                    .iter()
                    .map(|source| AudioSource {
                        id: source.get("id").and_then(Value::as_u64).unwrap_or(0) as u32,
                        name: source
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        description: source
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        volume: source.get("volume").and_then(Value::as_f64),
                        mute: source.get("mute").and_then(Value::as_bool),
                    })
                    .collect()
            })
        })
        .transpose()?
        .unwrap_or_default();
    Ok(sources)
}

pub fn audio_sinks(runner: &dyn CommandRunner) -> Result<AudioSinks, IntegrationError> {
    let value = tool_json(runner, Tool::Audio, &["sinks"])?;
    Ok(AudioSinks {
        backend: value
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_owned(),
        default: option_string(value.get("default")),
        sinks: parse_audio_sinks(&value)?,
    })
}

/// Reads both device lists and their defaults. This is what the mixer UI uses.
pub fn audio_devices(runner: &dyn CommandRunner) -> Result<AudioDevices, IntegrationError> {
    let sinks = tool_json(runner, Tool::Audio, &["sinks"])?;
    let sources = tool_json(runner, Tool::Audio, &["sources"])?;
    Ok(AudioDevices {
        backend: sinks
            .get("backend")
            .and_then(Value::as_str)
            .or_else(|| sources.get("backend").and_then(Value::as_str))
            .unwrap_or("auto")
            .to_owned(),
        default_sink: option_string(sinks.get("default")),
        default_source: option_string(sources.get("default")),
        sinks: parse_audio_sinks(&sinks)?,
        sources: parse_audio_sources(&sources)?,
    })
}

fn volume_argument(volume: f64) -> String {
    let rounded = (volume.clamp(0.0, 1.0) * 1000.0).round() / 1000.0;
    format!("{rounded}")
}

/// Sets a sink/source volume. With `dry_run`, loom-audio's `--dry-run`
/// reports the change without writing.
pub fn audio_set_volume(
    runner: &dyn CommandRunner,
    kind: AudioDeviceKind,
    name: &str,
    volume: f64,
    dry_run: bool,
) -> Result<Value, IntegrationError> {
    let level = volume_argument(volume);
    let mut args = vec!["volume", kind.as_str(), name, level.as_str()];
    if dry_run {
        args.push("--dry-run");
    }
    tool_json(runner, Tool::Audio, &args)
}

/// Sets a sink/source mute flag, with the same preview rule.
pub fn audio_set_mute(
    runner: &dyn CommandRunner,
    kind: AudioDeviceKind,
    name: &str,
    mute: bool,
    dry_run: bool,
) -> Result<Value, IntegrationError> {
    let state = if mute { "on" } else { "off" };
    let mut args = vec!["mute", kind.as_str(), name, state];
    if dry_run {
        args.push("--dry-run");
    }
    tool_json(runner, Tool::Audio, &args)
}

pub fn audio_rules(runner: &dyn CommandRunner) -> Result<Vec<AudioRule>, IntegrationError> {
    let value = tool_json(runner, Tool::Audio, &["rules"])?;
    as_array(&value, Tool::Audio, "rules")?
        .iter()
        .map(|rule| {
            Ok(AudioRule {
                app: rule
                    .get("app")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                sink: rule
                    .get("sink")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                priority: rule.get("priority").and_then(Value::as_i64).unwrap_or(0) as i32,
                volume: rule.get("volume").and_then(Value::as_f64),
                mute: rule.get("mute").and_then(Value::as_bool),
            })
        })
        .collect()
}

pub fn audio_set_default(
    runner: &dyn CommandRunner,
    sink: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["default", sink])
}

/// Sets the configured default source.
pub fn audio_set_default_source(
    runner: &dyn CommandRunner,
    source: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["default-source", source])
}

/// Clears the configured default sink or source (`default[‑source] none`).
pub fn audio_clear_default(
    runner: &dyn CommandRunner,
    kind: AudioDeviceKind,
) -> Result<Value, IntegrationError> {
    let command = match kind {
        AudioDeviceKind::Sink => "default",
        AudioDeviceKind::Source => "default-source",
    };
    tool_json(runner, Tool::Audio, &[command, "none"])
}

/// Appends a routing rule; `None` options are left out so the CLI defaults
/// apply.
pub fn audio_rules_add(
    runner: &dyn CommandRunner,
    app: &str,
    sink: &str,
    priority: Option<i32>,
    volume: Option<f64>,
    mute: Option<bool>,
) -> Result<Value, IntegrationError> {
    let mut args = vec![
        "rules".to_owned(),
        "add".to_owned(),
        app.to_owned(),
        sink.to_owned(),
    ];
    if let Some(priority) = priority {
        args.push("--priority".to_owned());
        args.push(priority.to_string());
    }
    if let Some(volume) = volume {
        args.push("--volume".to_owned());
        args.push(volume_argument(volume));
    }
    if let Some(mute) = mute {
        args.push("--mute".to_owned());
        args.push(if mute { "on" } else { "off" }.to_owned());
    }
    let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
    tool_json(runner, Tool::Audio, &refs)
}

/// Removes the rule at `index` (the order `loom-audio rules` reports).
pub fn audio_rules_remove(
    runner: &dyn CommandRunner,
    index: usize,
) -> Result<Value, IntegrationError> {
    let index = index.to_string();
    tool_json(runner, Tool::Audio, &["rules", "remove", &index])
}

/// Named profile store keys, sorted for display.
pub fn audio_profiles(runner: &dyn CommandRunner) -> Result<Vec<String>, IntegrationError> {
    let value = tool_json(runner, Tool::Audio, &["profile", "list"])?;
    let mut names: Vec<String> = value
        .as_object()
        .map(|profiles| profiles.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    Ok(names)
}

pub fn audio_profile_show(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["profile", "show", name])
}

pub fn audio_profile_apply(
    runner: &dyn CommandRunner,
    name: &str,
) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["profile", "apply", name])
}

pub fn audio_profile_restore(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["profile", "restore"])
}

/// Backend/devices/links/rules diagnostic report.
pub fn audio_diagnose(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["diagnose"])
}

/// Playback streams and their current sink.
pub fn audio_streams(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["streams"])
}

/// PipeWire links (read-only diagnostics).
pub fn audio_links(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["links"])
}

pub fn audio_apply_preview(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["apply", "--dry-run"])
}

pub fn audio_apply(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["apply"])
}

pub fn audio_restore_preview(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["restore", "--dry-run"])
}

pub fn audio_restore(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    tool_json(runner, Tool::Audio, &["restore"])
}

// ---------------------------------------------------------------------------
// Side panels: loom-sidepanels/config.json
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SidepanelSummary {
    pub output: Option<String>,
    pub side: String,
    pub width: u32,
    pub title: String,
    pub rows: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SidepanelsConfig {
    pub path: String,
    pub exists: bool,
    pub version: u32,
    pub outputs: Vec<String>,
    /// Named layouts/profiles the daemon accepts with `--profile`/`--layout`.
    pub layouts: Vec<String>,
    pub panels: Vec<SidepanelSummary>,
}

fn xdg_config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".config")
        })
}

/// `loom-companion` optional config (`--config`).
pub fn companion_config_path() -> PathBuf {
    xdg_config_home().join("loom-companion/config.json")
}

/// `loom-audio` routing rules (`--config`).
pub fn audio_config_path() -> PathBuf {
    std::env::var_os("LOOM_AUDIO_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| xdg_config_home().join("loom-audio/rules.json"))
}

/// `loom-monitor` profile store.
pub fn monitor_profiles_path() -> PathBuf {
    loom_state::state_home().join("loom-monitor/profiles.json")
}

/// `loom-monitor` matching rules.
pub fn monitor_rules_path() -> PathBuf {
    loom_state::state_home().join("loom-monitor/rules.json")
}

/// `loom-session` saved contexts.
pub fn session_state_path() -> PathBuf {
    std::env::var_os("LOOM_SESSION_STATE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| loom_state::state_home().join("loom-session/contexts.json"))
}

/// `loom-wallpaper` scenes and workspace overrides.
pub fn wallpaper_state_path() -> PathBuf {
    std::env::var_os("LOOM_WALLPAPER_STATE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| loom_state::state_home().join("loom-wallpaper/scenes.json"))
}

/// Sidepanels runtime session (`profile` and auto-hide visibility).
pub fn sidepanels_state_path() -> PathBuf {
    std::env::var_os("LOOM_SIDEPANELS_STATE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| loom_state::state_home().join("loom-sidepanels/state.json"))
}

/// `loom-sidepanels-stack` TOML config (`enabled`, panels, strut bases).
pub fn stack_config_path() -> PathBuf {
    xdg_config_home().join("loom-sidepanels-stack/config.toml")
}

/// Live daemon PIDs, split by component. Empty when that daemon is not
/// running.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SidepanelsProcesses {
    pub bar: Vec<u32>,
    pub stack: Vec<u32>,
}

/// Discovers the daemons by full argv. `pgrep -x` cannot do this: the stack's
/// comm is truncated to `loom-sidepanels`, so an exact comm match conflates
/// the two processes.
pub fn sidepanels_processes() -> SidepanelsProcesses {
    discover_sidepanels_processes(Path::new("/proc"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Component {
    Bar,
    Stack,
}

impl Component {
    fn name(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Stack => "stack",
        }
    }
}

fn discover_sidepanels_processes(proc_root: &Path) -> SidepanelsProcesses {
    let mut found = SidepanelsProcesses::default();
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(bytes) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let argv: Vec<String> = bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect();
        match classify_sidepanels_argv(&argv) {
            Some(Component::Bar) => found.bar.push(pid),
            Some(Component::Stack) => found.stack.push(pid),
            None => {}
        }
    }
    found.bar.sort_unstable();
    found.stack.sort_unstable();
    found
}

fn classify_sidepanels_argv(argv: &[String]) -> Option<Component> {
    let program = Path::new(argv.first()?).file_name()?.to_str()?;
    match program {
        // One-shot modes (`--init`/`--check`/`--validate`, `tray-list`,
        // `--version`/`--help`) exit before installing the daemon's SIGHUP
        // handler; signalling one would kill it mid-write.
        "loom-sidepanels"
            if !argv[1..].iter().any(|arg| {
                matches!(
                    arg.as_str(),
                    "--init"
                        | "--check"
                        | "--validate"
                        | "--help"
                        | "-h"
                        | "--version"
                        | "-V"
                        | "tray-list"
                        | "tray-click"
                )
            }) =>
        {
            Some(Component::Bar)
        }
        // Only the daemon, never a one-shot `toggle-window`/`reorder` call.
        "loom-sidepanels-stack" if argv.get(1).map(String::as_str) == Some("listen") => {
            Some(Component::Stack)
        }
        _ => None,
    }
}

/// Resolves the sidepanels config path exactly like the app does.
pub fn sidepanels_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_owned();
    }
    if let Some(path) = std::env::var_os("LOOM_SIDEPANELS_CONFIG") {
        return PathBuf::from(path);
    }
    if let Some(base) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(base).join("loom-sidepanels/config.json");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".config/loom-sidepanels/config.json")
}

/// Reads and summarizes the JSON config without rewriting it.
pub fn read_sidepanels(path: &Path) -> Result<SidepanelsConfig, IntegrationError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SidepanelsConfig {
                path: path.display().to_string(),
                exists: false,
                version: 2,
                outputs: Vec::new(),
                layouts: Vec::new(),
                panels: Vec::new(),
            });
        }
        Err(err) => {
            return Err(IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot read {}: {err}", path.display()),
            ));
        }
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot parse {}: {err}", path.display()),
        )
    })?;
    parse_sidepanels(path, &value)
}

/// Parses a v2 (`panels`) or v1 (bare panel) config.
pub fn parse_sidepanels(path: &Path, value: &Value) -> Result<SidepanelsConfig, IntegrationError> {
    let layouts = ["layouts", "profiles"]
        .iter()
        .find_map(|field| value.get(*field).and_then(Value::as_object))
        .map(|layouts| layouts.keys().cloned().collect())
        .unwrap_or_default();
    let (version, outputs, panels) = if value.get("panels").is_some() {
        let panels = match value.get("panels") {
            Some(panels) => as_array(panels, Tool::Sidepanels, "panels")?.clone(),
            None => Vec::new(),
        };
        (
            value.get("version").and_then(Value::as_u64).unwrap_or(2) as u32,
            value
                .get("outputs")
                .and_then(Value::as_object)
                .map(|outputs| outputs.keys().cloned().collect())
                .unwrap_or_default(),
            panels,
        )
    } else {
        (1, Vec::new(), vec![value.clone()])
    };
    let panels = panels
        .iter()
        .map(|panel| {
            as_object(panel, Tool::Sidepanels, "panel")?;
            Ok(SidepanelSummary {
                output: panel
                    .get("output")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                side: panel
                    .get("side")
                    .and_then(Value::as_str)
                    .unwrap_or(loom_state::PANEL_DEFAULTS.side)
                    .to_owned(),
                width: panel
                    .get("width")
                    .and_then(Value::as_u64)
                    .unwrap_or(loom_state::PANEL_DEFAULTS.width.into())
                    as u32,
                title: panel
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                rows: panel
                    .get("rows")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0),
            })
        })
        .collect::<Result<Vec<_>, IntegrationError>>()?;
    Ok(SidepanelsConfig {
        path: path.display().to_string(),
        exists: true,
        version,
        outputs,
        layouts,
        panels,
    })
}

/// The version `loom-sidepanels` writes. Kept local so this crate does not
/// depend on the app.
const SIDEPANELS_CONFIG_VERSION: u32 = 2;

/// A typed, read-only view of `loom-sidepanels/config.json`.
///
/// It mirrors the app's schema for the fields the settings GUI shows, without
/// depending on the app. `theme` and `rows` stay raw JSON so unknown or future
/// fields survive a read unchanged; nothing here rewrites the file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SidepanelsConfigView {
    pub version: u32,
    pub enabled: bool,
    pub active_profile: Option<String>,
    pub outputs: BTreeMap<String, SidepanelsOverrides>,
    pub panels: Vec<SidepanelsPanel>,
    pub profiles: BTreeMap<String, Vec<SidepanelsPanel>>,
    pub rules: Vec<SidepanelsRule>,
}

impl Default for SidepanelsConfigView {
    /// An empty v2 view, used for the v1 wrapper and by callers that need a
    /// blank form. A missing file is `None`, not this: the app falls back to
    /// its own built-in sample layout, which this crate does not duplicate.
    fn default() -> Self {
        Self {
            version: SIDEPANELS_CONFIG_VERSION,
            enabled: true,
            active_profile: None,
            outputs: BTreeMap::new(),
            panels: Vec::new(),
            profiles: BTreeMap::new(),
            rules: Vec::new(),
        }
    }
}

/// One panel, with the app's defaults filled in for omitted fields.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SidepanelsPanel {
    pub output: Option<String>,
    pub side: String,
    pub width: u32,
    pub margin: u32,
    pub padding: u32,
    pub row_height: u32,
    pub title: String,
    pub height: Option<u32>,
    pub auto_hide: bool,
    pub reveal: u32,
    pub floating: bool,
    /// Raw JSON: unknown theme keys are preserved.
    pub theme: Value,
    /// Raw JSON rows: every row field is preserved.
    pub rows: Vec<Value>,
}

/// Per-output overrides (only the fields that were set are `Some`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SidepanelsOverrides {
    pub side: Option<String>,
    pub width: Option<u32>,
    pub margin: Option<u32>,
    pub padding: Option<u32>,
    pub row_height: Option<u32>,
    pub title: Option<String>,
    /// Raw JSON: unknown theme keys are preserved.
    pub theme: Value,
}

/// A context-aware show/hide/reorder rule for rows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SidepanelsRule {
    pub app: String,
    pub workspace: Option<String>,
    pub show: Vec<String>,
    pub hide: Vec<String>,
    pub order: Vec<String>,
}

/// Reads the full sidepanels config as a typed view.
///
/// `None` means the file does not exist yet; the page offers to create the
/// default config through `loom-sidepanels --init` instead of guessing it.
/// Malformed JSON, a wrong shape or a wrong-typed field is an
/// [`IntegrationError`]. A v1 file (a bare panel object) is wrapped in a
/// single-panel view with `version` 1, like the app does.
pub fn read_sidepanels_full(path: &Path) -> Result<Option<SidepanelsConfigView>, IntegrationError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot read {}: {err}", path.display()),
            ));
        }
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot parse {}: {err}", path.display()),
        )
    })?;
    parse_sidepanels_full(path, &value).map(Some)
}

fn parse_sidepanels_full(
    path: &Path,
    value: &Value,
) -> Result<SidepanelsConfigView, IntegrationError> {
    let object = value.as_object().ok_or_else(|| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("{} must contain a JSON object", path.display()),
        )
    })?;
    // Same v1/v2 split as the app's `Config::from_slice`.
    let v2 = [
        "panels",
        "profiles",
        "layouts",
        "version",
        "enabled",
        "outputs",
        "rules",
        "active_profile",
    ]
    .iter()
    .any(|key| object.contains_key(*key));
    if !v2 {
        return Ok(SidepanelsConfigView {
            version: 1,
            panels: vec![sidepanels_panel(value)?],
            ..SidepanelsConfigView::default()
        });
    }

    let outputs = match object.get("outputs") {
        Some(value) => as_object(value, Tool::Sidepanels, "outputs")?
            .iter()
            .map(|(output, overrides)| Ok((output.clone(), sidepanels_overrides(overrides)?)))
            .collect::<Result<BTreeMap<_, _>, IntegrationError>>()?,
        None => BTreeMap::new(),
    };
    let panels = match object.get("panels") {
        Some(value) => as_array(value, Tool::Sidepanels, "panels")?
            .iter()
            .map(sidepanels_panel)
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let profiles = match object.get("profiles").or_else(|| object.get("layouts")) {
        Some(value) => as_object(value, Tool::Sidepanels, "profiles")?
            .iter()
            .map(|(name, panels)| {
                let panels = as_array(panels, Tool::Sidepanels, "profile panels")?
                    .iter()
                    .map(sidepanels_panel)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((name.clone(), panels))
            })
            .collect::<Result<BTreeMap<_, _>, IntegrationError>>()?,
        None => BTreeMap::new(),
    };
    let rules = match object.get("rules") {
        Some(value) => as_array(value, Tool::Sidepanels, "rules")?
            .iter()
            .map(sidepanels_rule)
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    Ok(SidepanelsConfigView {
        version: sidepanels_u32_or(object, "version", SIDEPANELS_CONFIG_VERSION)?,
        enabled: sidepanels_bool_or(object, "enabled", true)?,
        active_profile: sidepanels_string(object, "active_profile")?,
        outputs,
        panels,
        profiles,
        rules,
    })
}

/// Reads an optional string field: absent or `null` is `None`, anything but a
/// string is an error (the app's serde rejects it too).
fn sidepanels_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, IntegrationError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or_else(|| sidepanels_type_error(key, "a string")),
    }
}

/// Reads a required string field with a default for an absent key. `null` is
/// an error because the app's field is not optional.
fn sidepanels_string_or(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: &str,
) -> Result<String, IntegrationError> {
    match object.get(key) {
        None => Ok(default.to_owned()),
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| sidepanels_type_error(key, "a string")),
    }
}

/// Reads one 32-bit unsigned integer. Negative, fractional, oversized numbers
/// and non-numbers are errors.
fn sidepanels_u32(key: &str, value: &Value) -> Result<u32, IntegrationError> {
    value
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .ok_or_else(|| sidepanels_type_error(key, "a 32-bit unsigned integer"))
}

fn sidepanels_u32_or(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: u32,
) -> Result<u32, IntegrationError> {
    match object.get(key) {
        None => Ok(default),
        Some(value) => sidepanels_u32(key, value),
    }
}

fn sidepanels_option_u32(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<u32>, IntegrationError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => sidepanels_u32(key, value).map(Some),
    }
}

fn sidepanels_bool_or(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, IntegrationError> {
    match object.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| sidepanels_type_error(key, "a boolean")),
    }
}

/// Rows stay raw JSON, but the list itself must be an array like the app's.
fn sidepanels_rows(
    object: &serde_json::Map<String, Value>,
) -> Result<Vec<Value>, IntegrationError> {
    match object.get("rows") {
        None => Ok(Vec::new()),
        Some(Value::Array(rows)) => Ok(rows.clone()),
        Some(_) => Err(sidepanels_type_error("rows", "an array")),
    }
}

fn sidepanels_string_list(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, IntegrationError> {
    match object.get(key) {
        None => Ok(Vec::new()),
        Some(value) => string_list(value, Tool::Sidepanels, key),
    }
}

fn sidepanels_type_error(key: &str, expected: &str) -> IntegrationError {
    IntegrationError::new(Tool::Sidepanels, format!("`{key}` must be {expected}"))
}

fn sidepanels_panel(value: &Value) -> Result<SidepanelsPanel, IntegrationError> {
    let object = value.as_object().ok_or_else(|| {
        IntegrationError::new(Tool::Sidepanels, "expected a JSON object for panel")
    })?;
    // Defaults come from `loom_state::PANEL_DEFAULTS`, the same definition the
    // app's `PanelConfig` uses; present fields must have the app's types or
    // the whole file is rejected.
    let defaults = loom_state::PANEL_DEFAULTS;
    Ok(SidepanelsPanel {
        output: sidepanels_string(object, "output")?,
        side: sidepanels_string_or(object, "side", defaults.side)?,
        width: sidepanels_u32_or(object, "width", defaults.width)?,
        margin: sidepanels_u32_or(object, "margin", defaults.margin)?,
        padding: sidepanels_u32_or(object, "padding", defaults.padding)?,
        row_height: sidepanels_u32_or(object, "row_height", defaults.row_height)?,
        title: sidepanels_string_or(object, "title", defaults.title)?,
        height: sidepanels_option_u32(object, "height")?,
        auto_hide: sidepanels_bool_or(object, "auto_hide", defaults.auto_hide)?,
        reveal: sidepanels_u32_or(object, "reveal", defaults.reveal)?,
        floating: sidepanels_bool_or(object, "floating", defaults.floating)?,
        theme: object.get("theme").cloned().unwrap_or(Value::Null),
        rows: sidepanels_rows(object)?,
    })
}

fn sidepanels_overrides(value: &Value) -> Result<SidepanelsOverrides, IntegrationError> {
    let object = value.as_object().ok_or_else(|| {
        IntegrationError::new(
            Tool::Sidepanels,
            "expected a JSON object for output overrides",
        )
    })?;
    Ok(SidepanelsOverrides {
        side: sidepanels_string(object, "side")?,
        width: sidepanels_option_u32(object, "width")?,
        margin: sidepanels_option_u32(object, "margin")?,
        padding: sidepanels_option_u32(object, "padding")?,
        row_height: sidepanels_option_u32(object, "row_height")?,
        title: sidepanels_string(object, "title")?,
        theme: object.get("theme").cloned().unwrap_or(Value::Null),
    })
}

fn sidepanels_rule(value: &Value) -> Result<SidepanelsRule, IntegrationError> {
    let object = value.as_object().ok_or_else(|| {
        IntegrationError::new(Tool::Sidepanels, "expected a JSON object for rule")
    })?;
    Ok(SidepanelsRule {
        app: sidepanels_string_or(object, "app", "")?,
        workspace: sidepanels_string(object, "workspace")?,
        show: sidepanels_string_list(object, "show")?,
        hide: sidepanels_string_list(object, "hide")?,
        order: sidepanels_string_list(object, "order")?,
    })
}

/// Runs `loom-sidepanels --check --profile <name>` to print what a named
/// layout would load without starting the daemon.
pub fn check_sidepanels_layout(
    runner: &dyn CommandRunner,
    path: &Path,
    layout: &str,
) -> Result<String, IntegrationError> {
    let path_text = path.display().to_string();
    let result = run_tool(
        runner,
        Tool::Sidepanels,
        &["--check", "--profile", layout, "--config", &path_text],
    );
    ensure_success(&result, Tool::Sidepanels)?;
    Ok(if result.stdout.trim().is_empty() {
        format!("{path_text}: {layout} is valid")
    } else {
        result.stdout.trim().to_owned()
    })
}

/// Runs the app's own validator (`loom-sidepanels --validate --config`).
pub fn validate_sidepanels(
    runner: &dyn CommandRunner,
    path: &Path,
) -> Result<String, IntegrationError> {
    let path_text = path.display().to_string();
    let result = run_tool(
        runner,
        Tool::Sidepanels,
        &["--validate", "--config", &path_text],
    );
    ensure_success(&result, Tool::Sidepanels)?;
    Ok(if result.stdout.trim().is_empty() {
        format!("{path_text}: ok")
    } else {
        result.stdout.trim().to_owned()
    })
}

/// Counts temporary validation files so concurrent checks cannot collide.
static VALIDATION_FILE: AtomicU64 = AtomicU64::new(0);

/// Validates a candidate sidepanels config document with the owning app.
///
/// The app is the authority on its schema (theme overrides, row and panel
/// fields, ...) and this crate only mirrors part of it. The document is
/// written to a temporary file and checked with `loom-sidepanels --validate`,
/// so a rejected document never touches the real config.
pub fn validate_sidepanels_value(
    runner: &dyn CommandRunner,
    value: &Value,
) -> Result<(), IntegrationError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|err| {
        IntegrationError::new(Tool::Sidepanels, format!("cannot encode config: {err}"))
    })?;
    let (path, mut file) = create_validation_file()?;
    let written = std::io::Write::write_all(&mut file, &bytes);
    drop(file);
    if let Err(err) = written {
        let _ = std::fs::remove_file(&path);
        return Err(IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot write {}: {err}", path.display()),
        ));
    }
    let result = validate_sidepanels(runner, &path);
    let _ = std::fs::remove_file(&path);
    result.map(|_| ())
}

/// Like [`validate_sidepanels_value`], for JSON editor text.
pub fn validate_sidepanels_text(
    runner: &dyn CommandRunner,
    text: &str,
) -> Result<(), IntegrationError> {
    let value: Value = if text.trim().is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(text).map_err(|err| {
            IntegrationError::new(Tool::Sidepanels, format!("invalid JSON: {err}"))
        })?
    };
    validate_sidepanels_value(runner, &value)
}

/// A fresh, uniquely named temporary file for a candidate config.
fn create_validation_file() -> Result<(PathBuf, std::fs::File), IntegrationError> {
    use std::os::unix::fs::OpenOptionsExt;
    for _ in 0..16 {
        let count = VALIDATION_FILE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-{}-{count}.json",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            // The candidate holds the user's config: never world-readable.
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(IntegrationError::new(
                    Tool::Sidepanels,
                    format!("cannot create {}: {err}", path.display()),
                ));
            }
        }
    }
    Err(IntegrationError::new(
        Tool::Sidepanels,
        "cannot create a temporary file for validation",
    ))
}

/// Writes the app's built-in default configuration (`--init`).
pub fn sidepanels_init(
    runner: &dyn CommandRunner,
    path: &Path,
) -> Result<String, IntegrationError> {
    let path_text = path.display().to_string();
    let result = run_tool(
        runner,
        Tool::Sidepanels,
        &["--init", "--config", &path_text],
    );
    ensure_success(&result, Tool::Sidepanels)?;
    Ok(if result.stdout.trim().is_empty() {
        format!("wrote {path_text}")
    } else {
        result.stdout.trim().to_owned()
    })
}

/// Reads the daemon session state (`profile`, per-output visibility).
pub fn read_sidepanels_state(path: &Path) -> Result<Value, IntegrationError> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|err| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot parse {}: {err}", path.display()),
            )
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(err) => Err(IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot read {}: {err}", path.display()),
        )),
    }
}

/// Removes the active layout profile from the session state.
fn clear_sidepanels_profile_at(path: &Path) -> Result<bool, IntegrationError> {
    let mut state = read_sidepanels_state(path)?;
    let object = state.as_object_mut().ok_or_else(|| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("{} must contain a JSON object", path.display()),
        )
    })?;
    let had_profile = object.remove("profile").is_some();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot create {}: {err}", parent.display()),
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(&state).map_err(|err| {
        IntegrationError::new(Tool::Sidepanels, format!("cannot encode state: {err}"))
    })?;
    write_config_atomic(path, &bytes, "json")?;
    Ok(had_profile)
}

/// Clears the remembered layout so the daemon falls back to the config
/// default, then reloads the bar.
pub fn clear_sidepanels_profile(runner: &dyn CommandRunner) -> Result<String, IntegrationError> {
    let path = sidepanels_state_path();
    clear_sidepanels_profile_at(&path)?;
    let reload = reload_sidepanels_with(runner, &sidepanels_processes())?;
    Ok(format!(
        "Layout profile cleared from {}. {reload}",
        path.display()
    ))
}

/// Sends SIGHUP to the running bar daemon only.
pub fn reload_bar(runner: &dyn CommandRunner) -> Result<String, IntegrationError> {
    reload_component(runner, Component::Bar, &sidepanels_processes().bar)
}

/// Sends SIGHUP to the running stack daemon only.
pub fn reload_stack(runner: &dyn CommandRunner) -> Result<String, IntegrationError> {
    reload_component(runner, Component::Stack, &sidepanels_processes().stack)
}

/// Reloads each running daemon, reporting them separately. Never uses
/// `pkill -x`: both binaries' comm is `loom-sidepanels`, so an exact comm
/// signal would hit the stack too.
pub fn sidepanels_reload(runner: &dyn CommandRunner) -> Result<String, IntegrationError> {
    reload_sidepanels_with(runner, &sidepanels_processes())
}

fn reload_sidepanels_with(
    runner: &dyn CommandRunner,
    processes: &SidepanelsProcesses,
) -> Result<String, IntegrationError> {
    let bar = reload_component(runner, Component::Bar, &processes.bar)?;
    let stack = reload_component(runner, Component::Stack, &processes.stack)?;
    Ok(format!("{bar}; {stack}"))
}

fn reload_component(
    runner: &dyn CommandRunner,
    component: Component,
    pids: &[u32],
) -> Result<String, IntegrationError> {
    if pids.is_empty() {
        return Ok(format!(
            "{}: not running (config applies on next start)",
            component.name()
        ));
    }
    for pid in pids {
        let pid_text = pid.to_string();
        let result = runner.run("kill", &["-HUP", &pid_text]);
        if !result.success() {
            return Err(IntegrationError::new(
                Tool::Sidepanels,
                format!(
                    "cannot send SIGHUP to {} (pid {pid}): {}",
                    component.name(),
                    result.stderr.trim()
                ),
            ));
        }
    }
    Ok(format!(
        "{}: reloaded (pid {})",
        component.name(),
        pids.iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// The command used to open the config in the user's editor. `$VISUAL` and
/// `$EDITOR` win; otherwise the desktop opener.
pub fn sidepanels_open_command(path: &Path) -> (String, Vec<String>) {
    let path_text = path.display().to_string();
    if let Some(editor) = std::env::var_os("VISUAL").or_else(|| std::env::var_os("EDITOR")) {
        let editor = editor.to_string_lossy().into_owned();
        let mut parts = editor.split_whitespace();
        if let Some(program) = parts.next() {
            let mut args: Vec<String> = parts.map(str::to_owned).collect();
            args.push(path_text);
            return (program.to_owned(), args);
        }
    }
    ("xdg-open".to_owned(), vec![path_text])
}

/// Switches the running sidepanels daemon to a named layout.
///
/// The daemon reads `profile` from its session state on SIGHUP, which also
/// works when it is not running yet: the next start picks the layout up.
pub fn apply_sidepanels_layout(
    runner: &dyn CommandRunner,
    config: &Path,
    layout: &str,
) -> Result<String, IntegrationError> {
    apply_sidepanels_layout_at(
        runner,
        config,
        layout,
        &sidepanels_state_path(),
        &sidepanels_processes(),
    )
}

fn apply_sidepanels_layout_at(
    runner: &dyn CommandRunner,
    config: &Path,
    layout: &str,
    path: &Path,
    processes: &SidepanelsProcesses,
) -> Result<String, IntegrationError> {
    check_sidepanels_layout(runner, config, layout)?;
    let mut state = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|err| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot parse {}: {err}", path.display()),
            )
        })?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(err) => {
            return Err(IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot read {}: {err}", path.display()),
            ));
        }
    };
    let object = state.as_object_mut().ok_or_else(|| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("{} must contain a JSON object", path.display()),
        )
    })?;
    object.insert("profile".to_owned(), Value::String(layout.to_owned()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot create {}: {err}", parent.display()),
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(&state).map_err(|err| {
        IntegrationError::new(Tool::Sidepanels, format!("cannot encode state: {err}"))
    })?;
    write_config_atomic(path, &bytes, "json")?;

    let report = reload_component(runner, Component::Bar, &processes.bar)?;
    if processes.bar.is_empty() {
        return Ok(format!(
            "Layout `{layout}` saved to {}; {report}.",
            path.display()
        ));
    }
    Ok(format!(
        "Layout `{layout}` applied; session state saved to {}. {report}.",
        path.display()
    ))
}

/// Current enable/reserve state of both panel components.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SidepanelsToggles {
    pub bar_enabled: bool,
    /// True when the bar reserves space (`floating` false on its panels).
    pub bar_reserve: bool,
    pub stack_enabled: bool,
    /// True when a stack panel has a `strut` base (layer-shell reservation).
    pub stack_reserve: bool,
}

pub fn read_sidepanels_toggles(
    bar: &Path,
    stack: &Path,
) -> Result<SidepanelsToggles, IntegrationError> {
    let bar_value = read_bar_json(bar)?;
    let bar_enabled = bar_value
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    // The default layout's panels decide the switch; named profiles are
    // edited with it but the active profile is session state.
    let bar_reserve = bar_value
        .get("panels")
        .and_then(Value::as_array)
        .is_none_or(|panels| {
            panels
                .iter()
                .all(|panel| panel.get("floating").and_then(Value::as_bool) != Some(true))
        });

    let (stack_enabled, stack_reserve) = match std::fs::read_to_string(stack) {
        Ok(text) => {
            let doc: toml_edit::DocumentMut = text.parse().map_err(|err| {
                IntegrationError::new(
                    Tool::Sidepanels,
                    format!("cannot parse {}: {err}", stack.display()),
                )
            })?;
            let enabled = doc
                .get("enabled")
                .and_then(toml_edit::Item::as_bool)
                .unwrap_or(true);
            let reserve = ["left", "right"].iter().any(|side| {
                doc.get(side)
                    .and_then(toml_edit::Item::as_table)
                    .and_then(|table| table.get("strut"))
                    .is_some()
            });
            (enabled, reserve)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (true, false),
        Err(err) => {
            return Err(IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot read {}: {err}", stack.display()),
            ));
        }
    };

    Ok(SidepanelsToggles {
        bar_enabled,
        bar_reserve,
        stack_enabled,
        stack_reserve,
    })
}

/// Turns the bar master switch on or off; callers reload it afterwards.
pub fn set_bar_enabled(path: &Path, enabled: bool) -> Result<(), IntegrationError> {
    let mut value = read_bar_json(path)?;
    ensure_bar_v2(&mut value);
    value["enabled"] = Value::Bool(enabled);
    write_bar_json(path, &value)
}

/// Reserve (`true`) or overlay (`false`): sets `floating` on the top-level
/// panels only. Named layouts keep their own floating intent.
pub fn set_bar_reserve(path: &Path, reserve: bool) -> Result<(), IntegrationError> {
    let mut value = read_bar_json(path)?;
    ensure_bar_v2(&mut value);
    if let Some(panels) = value.get_mut("panels").and_then(Value::as_array_mut) {
        set_floating(panels, !reserve);
    }
    write_bar_json(path, &value)
}

pub fn set_stack_enabled(path: &Path, enabled: bool) -> Result<(), IntegrationError> {
    let mut doc = read_stack_toml(path)?;
    doc.as_table_mut()
        .insert("enabled", toml_edit::value(enabled));
    write_stack_toml(path, &doc)
}

/// Reserve (`true`, strut base 0 if absent) or overlay (`false`, no strut).
pub fn set_stack_reserve(path: &Path, reserve: bool) -> Result<(), IntegrationError> {
    let mut doc = read_stack_toml(path)?;
    for side in ["left", "right"] {
        let Some(table) = doc.get_mut(side).and_then(toml_edit::Item::as_table_mut) else {
            continue;
        };
        if reserve {
            if table.get("strut").is_none() {
                table.insert("strut", toml_edit::value(0));
            }
        } else {
            table.remove("strut");
        }
    }
    write_stack_toml(path, &doc)
}

/// Edits one scalar field of panel `index` in `loom-sidepanels/config.json`,
/// keeping every other key and value (including unknown/future ones).
///
/// The value is encoded from the field's type. `output` and `height` are
/// optional: an empty value removes the key, which the app reads as "every
/// output" / automatic height. `theme` and `rows` are structured and edited
/// through their own editors.
pub fn set_panel_field(
    path: &Path,
    index: usize,
    field: &str,
    value: &str,
) -> Result<(), IntegrationError> {
    // Encode first: an invalid value must not touch the file or leave a backup.
    let encoded = encode_panel_field(field, value)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let panel = panel_mut(&mut config, index)?;
    match encoded {
        Some(encoded) => {
            panel.insert(field.to_owned(), encoded);
        }
        None => {
            panel.remove(field);
        }
    }
    write_bar_json(path, &config)
}

/// Applies several panel field edits in one read/patch/write.
///
/// Every value is encoded before the file is touched, so an invalid field
/// writes nothing and leaves no backup. The fields have the same meaning as in
/// [`set_panel_field`], and one call leaves exactly one backup.
pub fn apply_panel_fields(
    runner: &dyn CommandRunner,
    path: &Path,
    index: usize,
    fields: &[(&str, &str)],
) -> Result<(), IntegrationError> {
    let encoded = fields
        .iter()
        .map(|(field, value)| {
            encode_panel_field(field, value).map(|encoded| ((*field).to_owned(), encoded))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let panel = panel_mut(&mut config, index)?;
    apply_encoded(panel, encoded);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Appends a panel with the app's defaults and returns its index.
pub fn add_panel(runner: &dyn CommandRunner, path: &Path) -> Result<usize, IntegrationError> {
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let panels = panels_array_mut(&mut config)?;
    let index = panels.len();
    panels.push(default_panel());
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)?;
    Ok(index)
}

/// Removes panel `index`.
pub fn remove_panel(
    runner: &dyn CommandRunner,
    path: &Path,
    index: usize,
) -> Result<(), IntegrationError> {
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let panels = panels_array_mut(&mut config)?;
    let count = panels.len();
    if index >= count {
        return Err(panel_index_error(index, count));
    }
    panels.remove(index);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Moves panel `from` to position `to` (the other panels shift).
pub fn move_panel(
    runner: &dyn CommandRunner,
    path: &Path,
    from: usize,
    to: usize,
) -> Result<(), IntegrationError> {
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let panels = panels_array_mut(&mut config)?;
    let count = panels.len();
    if from >= count {
        return Err(panel_index_error(from, count));
    }
    if to >= count {
        return Err(panel_index_error(to, count));
    }
    if from == to {
        return Ok(());
    }
    let panel = panels.remove(from);
    panels.insert(to, panel);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Appends `row` to panel `panel` in `loom-sidepanels/config.json` and returns
/// its index.
///
/// `row` must be a JSON object; it is stored as given so unknown/future row
/// fields survive.
pub fn add_row(
    runner: &dyn CommandRunner,
    path: &Path,
    panel: usize,
    row: &Value,
) -> Result<usize, IntegrationError> {
    if !row.is_object() {
        return Err(IntegrationError::new(
            Tool::Sidepanels,
            "a row must be a JSON object",
        ));
    }
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let rows = rows_array_mut(&mut config, panel)?;
    let index = rows.len();
    rows.push(row.clone());
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)?;
    Ok(index)
}

/// Removes row `row` from panel `panel`.
pub fn remove_row(
    runner: &dyn CommandRunner,
    path: &Path,
    panel: usize,
    row: usize,
) -> Result<(), IntegrationError> {
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let rows = rows_array_mut(&mut config, panel)?;
    let count = rows.len();
    if row >= count {
        return Err(row_index_error(row, count));
    }
    rows.remove(row);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Moves row `from` to position `to` inside panel `panel` (the other rows
/// shift).
pub fn move_row(
    runner: &dyn CommandRunner,
    path: &Path,
    panel: usize,
    from: usize,
    to: usize,
) -> Result<(), IntegrationError> {
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let rows = rows_array_mut(&mut config, panel)?;
    let count = rows.len();
    if from >= count {
        return Err(row_index_error(from, count));
    }
    if to >= count {
        return Err(row_index_error(to, count));
    }
    if from == to {
        return Ok(());
    }
    let row = rows.remove(from);
    rows.insert(to, row);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Edits one scalar field of row `row` in panel `panel`, keeping every other
/// key and value (including `module`, actions and unknown/future fields).
///
/// `icon`, `command`, `workspaces` and `apps` are optional: an empty value
/// removes the key, which the app reads as "not set". `workspaces` and `apps`
/// accept a JSON array or a comma-separated list. `module`, `click`,
/// `scroll_up` and `scroll_down` are structured and edited with
/// [`set_row_raw`].
pub fn set_row_field(
    path: &Path,
    panel: usize,
    row: usize,
    field: &str,
    value: &str,
) -> Result<(), IntegrationError> {
    // Encode first: an invalid value must not touch the file or leave a backup.
    let encoded = encode_row_field(field, value)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let row_object = row_mut(&mut config, panel, row)?;
    match encoded {
        Some(encoded) => {
            row_object.insert(field.to_owned(), encoded);
        }
        None => {
            row_object.remove(field);
        }
    }
    write_bar_json(path, &config)
}

/// Sets `module`, `click`, `scroll_up` or `scroll_down` from raw JSON text.
///
/// The text must be valid JSON; it is stored as parsed so the GUI can edit the
/// app's structured fields without duplicating their schema here. Empty text
/// (or `null`) removes the key. `scroll-up`/`scroll-down` are accepted as
/// aliases for the file's `scroll_up`/`scroll_down` keys.
pub fn set_row_raw(
    path: &Path,
    panel: usize,
    row: usize,
    field: &str,
    json: &str,
) -> Result<(), IntegrationError> {
    let field = canonical_row_raw_field(field)?;
    let encoded = encode_row_raw(field, json)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let row_object = row_mut(&mut config, panel, row)?;
    match encoded {
        Some(encoded) => {
            row_object.insert(field.to_owned(), encoded);
        }
        None => {
            row_object.remove(field);
        }
    }
    write_bar_json(path, &config)
}

/// Applies several row edits in one read/patch/write.
///
/// Scalar fields are encoded like [`set_row_field`] and
/// `module`/`click`/`scroll_up`/`scroll_down` like [`set_row_raw`]. Every value
/// is encoded before the file is touched, so an invalid field writes nothing
/// and leaves no backup; one call leaves exactly one backup.
pub fn apply_row_fields(
    path: &Path,
    panel: usize,
    row: usize,
    fields: &[(&str, &str)],
) -> Result<(), IntegrationError> {
    let config = row_with_fields(path, panel, row, fields)?;
    write_bar_json(path, &config)
}

/// [`apply_row_fields`], but the owning app validates the patched document
/// first: raw `module`/`click`/`scroll` JSON that the app would reject is
/// never written.
pub fn apply_row_fields_checked(
    runner: &dyn CommandRunner,
    path: &Path,
    panel: usize,
    row: usize,
    fields: &[(&str, &str)],
) -> Result<(), IntegrationError> {
    let config = row_with_fields(path, panel, row, fields)?;
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// The config with one row's field edits applied, before any write.
fn row_with_fields(
    path: &Path,
    panel: usize,
    row: usize,
    fields: &[(&str, &str)],
) -> Result<Value, IntegrationError> {
    let encoded = fields
        .iter()
        .map(|(field, value)| encode_row_edit(field, value))
        .collect::<Result<Vec<_>, _>>()?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let row_object = row_mut(&mut config, panel, row)?;
    apply_encoded(row_object, encoded);
    Ok(config)
}

/// Encodes one row edit, whether it is a scalar or a structured field.
fn encode_row_edit(field: &str, text: &str) -> Result<(String, Option<Value>), IntegrationError> {
    match field {
        "module" | "click" | "scroll_up" | "scroll_down" | "scroll-up" | "scroll-down" => {
            let field = canonical_row_raw_field(field)?;
            Ok((field.to_owned(), encode_row_raw(field, text)?))
        }
        _ => Ok((field.to_owned(), encode_row_field(field, text)?)),
    }
}

/// Encodes raw row JSON text; empty or `null` means "remove the key".
fn encode_row_raw(field: &str, json: &str) -> Result<Option<Value>, IntegrationError> {
    let text = json.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(text).map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("`{field}` must be valid JSON: {err}"),
        )
    })?;
    Ok(if value.is_null() { None } else { Some(value) })
}

/// Encodes one editable scalar row field. `None` means "remove the key".
fn encode_row_field(field: &str, text: &str) -> Result<Option<Value>, IntegrationError> {
    let text = text.trim();
    let error = |message: String| IntegrationError::new(Tool::Sidepanels, message);
    let encoded = match field {
        // Optional fields: empty clears them.
        "icon" | "command" if text.is_empty() => return Ok(None),
        "icon" | "command" => Value::String(text.to_owned()),
        // `label` is a plain string with a default, so empty is a real value.
        "label" => Value::String(text.to_owned()),
        "separator" => match text {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => {
                return Err(error(format!(
                    "`separator` must be true or false, got `{text}`"
                )));
            }
        },
        "workspaces" | "apps" => {
            if text.is_empty() {
                return Ok(None);
            }
            let list = parse_row_string_list(field, text)?;
            if list.is_empty() {
                return Ok(None);
            }
            Value::Array(list)
        }
        "module" | "click" | "scroll_up" | "scroll_down" | "scroll-up" | "scroll-down" => {
            return Err(error(format!(
                "`{field}` is not a scalar row field; edit it as JSON with set_row_raw"
            )));
        }
        _ => {
            return Err(error(format!(
                "unknown row field `{field}`; expected label, icon, command, separator, workspaces or apps"
            )));
        }
    };
    Ok(Some(encoded))
}

/// Parses a `workspaces`/`apps` list: a JSON array of strings or a
/// comma-separated list.
fn parse_row_string_list(field: &str, text: &str) -> Result<Vec<Value>, IntegrationError> {
    let error = |message: String| IntegrationError::new(Tool::Sidepanels, message);
    if text.starts_with('[') {
        let value: Value = serde_json::from_str(text)
            .map_err(|err| error(format!("`{field}` must be a JSON array of strings: {err}")))?;
        let items = value
            .as_array()
            .ok_or_else(|| error(format!("`{field}` must be a JSON array of strings")))?;
        return items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(|item| Value::String(item.to_owned()))
                    .ok_or_else(|| error(format!("`{field}` must contain only strings")))
            })
            .collect();
    }
    Ok(text
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| Value::String(item.to_owned()))
        .collect())
}

fn canonical_row_raw_field(field: &str) -> Result<&'static str, IntegrationError> {
    match field {
        "module" => Ok("module"),
        "click" => Ok("click"),
        "scroll_up" | "scroll-up" => Ok("scroll_up"),
        "scroll_down" | "scroll-down" => Ok("scroll_down"),
        _ => Err(IntegrationError::new(
            Tool::Sidepanels,
            format!(
                "unknown structured row field `{field}`; expected module, click, scroll-up or scroll-down"
            ),
        )),
    }
}

fn row_index_error(index: usize, count: usize) -> IntegrationError {
    IntegrationError::new(
        Tool::Sidepanels,
        format!("row index {index} is out of range ({count} rows)"),
    )
}

/// The `rows` array of panel `panel`, created empty when the panel omits it.
fn rows_array_mut(config: &mut Value, panel: usize) -> Result<&mut Vec<Value>, IntegrationError> {
    let object = panel_mut(config, panel)?;
    object
        .entry("rows")
        .or_insert_with(|| Value::Array(Vec::new()));
    object
        .get_mut("rows")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("panel {panel} `rows` must be an array"),
            )
        })
}

fn row_mut(
    config: &mut Value,
    panel: usize,
    row: usize,
) -> Result<&mut serde_json::Map<String, Value>, IntegrationError> {
    let rows = rows_array_mut(config, panel)?;
    let count = rows.len();
    let value = rows
        .get_mut(row)
        .ok_or_else(|| row_index_error(row, count))?;
    value.as_object_mut().ok_or_else(|| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("row {row} must contain a JSON object"),
        )
    })
}

// --- Output overrides, profiles and rules ---------------------------------

/// A non-empty, trimmed connector or profile name.
fn config_name(kind: &str, name: &str) -> Result<String, IntegrationError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(IntegrationError::new(
            Tool::Sidepanels,
            format!("{kind} name must not be empty"),
        ));
    }
    Ok(name.to_owned())
}

/// Encodes one editable output-override field. `None` means "remove the key".
fn encode_output_override_field(
    field: &str,
    text: &str,
) -> Result<Option<Value>, IntegrationError> {
    let text = text.trim();
    let error = |message: String| IntegrationError::new(Tool::Sidepanels, message);
    let encoded = match field {
        "side" => {
            if !matches!(text, "left" | "right" | "top" | "bottom") {
                return Err(error(format!(
                    "`side` must be left, right, top or bottom, got `{text}`"
                )));
            }
            Value::String(text.to_owned())
        }
        "title" => {
            if text.is_empty() {
                return Ok(None);
            }
            Value::String(text.to_owned())
        }
        "width" | "margin" | "padding" | "row_height" => Value::from(parse_panel_u32(field, text)?),
        "theme" => {
            if text.is_empty() {
                return Ok(None);
            }
            let theme: Value = serde_json::from_str(text)
                .map_err(|err| error(format!("`theme` must be a JSON object: {err}")))?;
            if !theme.is_object() {
                return Err(error("`theme` must be a JSON object".to_owned()));
            }
            theme
        }
        _ => {
            return Err(error(format!(
                "unknown output override field `{field}`; expected side, width, margin, padding, row_height, title or theme"
            )));
        }
    };
    Ok(Some(encoded))
}

/// Edits one field of the per-output override for `output`.
///
/// `side` must be left/right/top/bottom, the size fields are 32-bit unsigned
/// integers, `title` is text and `theme` is a JSON object of theme overrides.
/// An empty `title` or `theme` removes that key. Unknown fields are rejected.
pub fn set_output_override(
    path: &Path,
    output: &str,
    field: &str,
    value: &str,
) -> Result<(), IntegrationError> {
    // Encode first: an invalid value must not touch the file or leave a backup.
    let encoded = encode_output_override_field(field, value)?;
    let output = config_name("output", output)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let overrides = output_override_mut(&mut config, &output)?;
    match encoded {
        Some(encoded) => {
            overrides.insert(field.to_owned(), encoded);
        }
        None => {
            overrides.remove(field);
        }
    }
    write_bar_json(path, &config)
}

/// Applies several override edits for `output` in one read/patch/write.
///
/// Every value is encoded before the file is touched, so an invalid field
/// writes nothing and leaves no backup; one call leaves exactly one backup.
pub fn apply_output_override_fields(
    path: &Path,
    output: &str,
    fields: &[(&str, &str)],
) -> Result<(), IntegrationError> {
    let config = output_override_with_fields(path, output, fields)?;
    write_bar_json(path, &config)
}

/// [`apply_output_override_fields`], but the owning app validates the patched
/// document first: an invalid `theme` object is never written.
pub fn apply_output_override_fields_checked(
    runner: &dyn CommandRunner,
    path: &Path,
    output: &str,
    fields: &[(&str, &str)],
) -> Result<(), IntegrationError> {
    let config = output_override_with_fields(path, output, fields)?;
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// The config with one output's override edits applied, before any write.
fn output_override_with_fields(
    path: &Path,
    output: &str,
    fields: &[(&str, &str)],
) -> Result<Value, IntegrationError> {
    let encoded = fields
        .iter()
        .map(|(field, value)| {
            encode_output_override_field(field, value).map(|encoded| ((*field).to_owned(), encoded))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let output = config_name("output", output)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let overrides = output_override_mut(&mut config, &output)?;
    apply_encoded(overrides, encoded);
    Ok(config)
}

/// Removes every override for `output`.
pub fn remove_output_override(path: &Path, output: &str) -> Result<(), IntegrationError> {
    let output = config_name("output", output)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let outputs = outputs_object_mut(&mut config)?;
    if outputs.remove(&output).is_none() {
        return Err(IntegrationError::new(
            Tool::Sidepanels,
            format!("output `{output}` has no overrides"),
        ));
    }
    write_bar_json(path, &config)
}

fn outputs_object_mut(
    config: &mut Value,
) -> Result<&mut serde_json::Map<String, Value>, IntegrationError> {
    let object = config.as_object_mut().ok_or_else(|| {
        IntegrationError::new(Tool::Sidepanels, "config must contain a JSON object")
    })?;
    object
        .entry("outputs")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    object
        .get_mut("outputs")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| IntegrationError::new(Tool::Sidepanels, "`outputs` must be a JSON object"))
}

fn output_override_mut<'a>(
    config: &'a mut Value,
    output: &str,
) -> Result<&'a mut serde_json::Map<String, Value>, IntegrationError> {
    let outputs = outputs_object_mut(config)?;
    outputs
        .entry(output.to_owned())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    outputs
        .get_mut(output)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("output `{output}` overrides must be a JSON object"),
            )
        })
}

/// The key a file already uses for profiles, so the `profiles`/`layouts`
/// alias pair (which the app rejects when both are present) is never
/// duplicated.
fn profiles_key(config: &Value) -> &'static str {
    if config.get("profiles").is_some() {
        "profiles"
    } else if config.get("layouts").is_some() {
        "layouts"
    } else {
        "profiles"
    }
}

fn profiles_object_mut(
    config: &mut Value,
) -> Result<&mut serde_json::Map<String, Value>, IntegrationError> {
    let key = profiles_key(config);
    let object = config.as_object_mut().ok_or_else(|| {
        IntegrationError::new(Tool::Sidepanels, "config must contain a JSON object")
    })?;
    object
        .entry(key)
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    object
        .get_mut(key)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            IntegrationError::new(Tool::Sidepanels, format!("`{key}` must be a JSON object"))
        })
}

fn profile_exists(name: &str) -> IntegrationError {
    IntegrationError::new(Tool::Sidepanels, format!("profile `{name}` already exists"))
}

fn profile_missing(name: &str) -> IntegrationError {
    IntegrationError::new(Tool::Sidepanels, format!("profile `{name}` does not exist"))
}

/// Creates a profile from the current default layout.
pub fn create_profile(
    runner: &dyn CommandRunner,
    path: &Path,
    name: &str,
) -> Result<(), IntegrationError> {
    let name = config_name("profile", name)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    // A profile is a panel list, so a malformed `panels` value must not be
    // copied into one: the app would then reject the whole config.
    let panels = match config.get("panels").cloned() {
        Some(panels) => {
            let array = panels.as_array().ok_or_else(|| {
                IntegrationError::new(Tool::Sidepanels, "`panels` must be an array")
            })?;
            if let Some(index) = array.iter().position(|panel| !panel.is_object()) {
                return Err(IntegrationError::new(
                    Tool::Sidepanels,
                    format!("panel {index} must contain a JSON object"),
                ));
            }
            panels
        }
        None => Value::Array(Vec::new()),
    };
    let profiles = profiles_object_mut(&mut config)?;
    if profiles.contains_key(&name) {
        return Err(profile_exists(&name));
    }
    profiles.insert(name, panels);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Renames a profile, keeping its panels and (when it was active) its
/// `active_profile` selection.
pub fn rename_profile(
    runner: &dyn CommandRunner,
    path: &Path,
    from: &str,
    to: &str,
) -> Result<(), IntegrationError> {
    let from = config_name("profile", from)?;
    let to = config_name("profile", to)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    {
        let profiles = profiles_object_mut(&mut config)?;
        if !profiles.contains_key(&from) {
            return Err(profile_missing(&from));
        }
        if from == to {
            return Ok(());
        }
        if profiles.contains_key(&to) {
            return Err(profile_exists(&to));
        }
        let panels = profiles
            .remove(&from)
            .unwrap_or_else(|| Value::Array(Vec::new()));
        profiles.insert(to.clone(), panels);
    }
    if config.get("active_profile").and_then(Value::as_str) == Some(from.as_str()) {
        config["active_profile"] = Value::String(to);
    }
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Deletes a profile and clears `active_profile` when it pointed at it.
pub fn delete_profile(
    runner: &dyn CommandRunner,
    path: &Path,
    name: &str,
) -> Result<(), IntegrationError> {
    let name = config_name("profile", name)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let removed = profiles_object_mut(&mut config)?.remove(&name).is_some();
    if !removed {
        return Err(profile_missing(&name));
    }
    if config.get("active_profile").and_then(Value::as_str) == Some(name.as_str())
        && let Some(object) = config.as_object_mut()
    {
        object.remove("active_profile");
    }
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Marks an existing profile as the config's default (`active_profile`).
pub fn activate_profile(
    runner: &dyn CommandRunner,
    path: &Path,
    name: &str,
) -> Result<(), IntegrationError> {
    let name = config_name("profile", name)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    if !profiles_object_mut(&mut config)?.contains_key(&name) {
        return Err(profile_missing(&name));
    }
    config["active_profile"] = Value::String(name);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

fn rules_array_mut(value: &mut Value) -> Result<&mut Vec<Value>, IntegrationError> {
    let object = value.as_object_mut().ok_or_else(|| {
        IntegrationError::new(Tool::Sidepanels, "config must contain a JSON object")
    })?;
    object
        .entry("rules")
        .or_insert_with(|| Value::Array(Vec::new()));
    object
        .get_mut("rules")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| IntegrationError::new(Tool::Sidepanels, "`rules` must be an array"))
}

fn rule_index_error(index: usize, count: usize) -> IntegrationError {
    IntegrationError::new(
        Tool::Sidepanels,
        format!("rule index {index} is out of range ({count} rules)"),
    )
}

fn rule_mut(
    config: &mut Value,
    index: usize,
) -> Result<&mut serde_json::Map<String, Value>, IntegrationError> {
    let rules = rules_array_mut(config)?;
    let count = rules.len();
    let rule = rules
        .get_mut(index)
        .ok_or_else(|| rule_index_error(index, count))?;
    rule.as_object_mut().ok_or_else(|| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("rule {index} must contain a JSON object"),
        )
    })
}

/// Appends an empty rule and returns its index.
pub fn add_rule(runner: &dyn CommandRunner, path: &Path) -> Result<usize, IntegrationError> {
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let rules = rules_array_mut(&mut config)?;
    let index = rules.len();
    rules.push(serde_json::json!({
        "app": "",
        "show": [],
        "hide": [],
        "order": [],
    }));
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)?;
    Ok(index)
}

/// Removes rule `index`.
pub fn remove_rule(
    runner: &dyn CommandRunner,
    path: &Path,
    index: usize,
) -> Result<(), IntegrationError> {
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let rules = rules_array_mut(&mut config)?;
    let count = rules.len();
    if index >= count {
        return Err(rule_index_error(index, count));
    }
    rules.remove(index);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Encodes one editable rule field. `None` means "remove the key".
fn encode_rule_field(field: &str, text: &str) -> Result<Option<Value>, IntegrationError> {
    let text = text.trim();
    let error = |message: String| IntegrationError::new(Tool::Sidepanels, message);
    let encoded = match field {
        // `app` is a plain string: empty matches every app.
        "app" => Value::String(text.to_owned()),
        "workspace" => {
            if text.is_empty() {
                return Ok(None);
            }
            Value::String(text.to_owned())
        }
        "show" | "hide" | "order" => {
            if text.is_empty() {
                return Ok(None);
            }
            let list = parse_row_string_list(field, text)?;
            if list.is_empty() {
                return Ok(None);
            }
            Value::Array(list)
        }
        _ => {
            return Err(error(format!(
                "unknown rule field `{field}`; expected app, workspace, show, hide or order"
            )));
        }
    };
    Ok(Some(encoded))
}

/// Edits one field of rule `index`. `show`, `hide` and `order` accept a JSON
/// string array or a comma-separated list.
pub fn set_rule_field(
    runner: &dyn CommandRunner,
    path: &Path,
    index: usize,
    field: &str,
    value: &str,
) -> Result<(), IntegrationError> {
    let encoded = encode_rule_field(field, value)?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let rule = rule_mut(&mut config, index)?;
    match encoded {
        Some(encoded) => {
            rule.insert(field.to_owned(), encoded);
        }
        None => {
            rule.remove(field);
        }
    }
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Applies several rule field edits in one read/patch/write.
///
/// Every value is encoded before the file is touched, so an invalid field
/// writes nothing and leaves no backup; one call leaves exactly one backup.
pub fn apply_rule_fields(
    runner: &dyn CommandRunner,
    path: &Path,
    index: usize,
    fields: &[(&str, &str)],
) -> Result<(), IntegrationError> {
    let encoded = fields
        .iter()
        .map(|(field, value)| {
            encode_rule_field(field, value).map(|encoded| ((*field).to_owned(), encoded))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut config = read_bar_json(path)?;
    ensure_bar_v2(&mut config);
    let rule = rule_mut(&mut config, index)?;
    apply_encoded(rule, encoded);
    validate_sidepanels_value(runner, &config)?;
    write_bar_json(path, &config)
}

/// Encodes one editable panel field. `None` means "remove the key".
fn encode_panel_field(field: &str, text: &str) -> Result<Option<Value>, IntegrationError> {
    let text = text.trim();
    let error = |message: String| IntegrationError::new(Tool::Sidepanels, message);
    let encoded = match field {
        // Optional fields: empty clears them.
        "output" | "height" if text.is_empty() => return Ok(None),
        "output" => Value::String(text.to_owned()),
        "height" => Value::from(parse_panel_u32(field, text)?),
        "side" => {
            if !matches!(text, "left" | "right" | "top" | "bottom") {
                return Err(error(format!(
                    "`side` must be left, right, top or bottom, got `{text}`"
                )));
            }
            Value::String(text.to_owned())
        }
        "title" => Value::String(text.to_owned()),
        "width" | "margin" | "padding" | "row_height" | "reveal" => {
            Value::from(parse_panel_u32(field, text)?)
        }
        "auto_hide" | "floating" => match text {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => {
                return Err(error(format!(
                    "`{field}` must be true or false, got `{text}`"
                )));
            }
        },
        "theme" | "rows" => {
            return Err(error(format!(
                "`{field}` is not a scalar panel field; edit it with its own editor"
            )));
        }
        _ => {
            return Err(error(format!(
                "unknown panel field `{field}`; expected output, side, width, margin, padding, row_height, title, height, auto_hide, reveal or floating"
            )));
        }
    };
    Ok(Some(encoded))
}

fn parse_panel_u32(field: &str, text: &str) -> Result<u32, IntegrationError> {
    text.parse::<u32>().map_err(|_| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("`{field}` must be a 32-bit unsigned integer, got `{text}`"),
        )
    })
}

fn panel_index_error(index: usize, count: usize) -> IntegrationError {
    IntegrationError::new(
        Tool::Sidepanels,
        format!("panel index {index} is out of range ({count} panels)"),
    )
}

/// The top-level panel array, created empty when a v2 file omits it.
fn panels_array_mut(value: &mut Value) -> Result<&mut Vec<Value>, IntegrationError> {
    let object = value.as_object_mut().ok_or_else(|| {
        IntegrationError::new(Tool::Sidepanels, "config must contain a JSON object")
    })?;
    object
        .entry("panels")
        .or_insert_with(|| Value::Array(Vec::new()));
    object
        .get_mut("panels")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| IntegrationError::new(Tool::Sidepanels, "`panels` must be an array"))
}

fn panel_mut(
    config: &mut Value,
    index: usize,
) -> Result<&mut serde_json::Map<String, Value>, IntegrationError> {
    let panels = panels_array_mut(config)?;
    let count = panels.len();
    let panel = panels
        .get_mut(index)
        .ok_or_else(|| panel_index_error(index, count))?;
    panel.as_object_mut().ok_or_else(|| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("panel {index} must contain a JSON object"),
        )
    })
}

/// A new panel with the app's `PanelConfig` defaults spelled out, so the file
/// stays readable without the GUI. The values come from
/// [`loom_state::PANEL_DEFAULTS`], the definition the app itself uses.
fn default_panel() -> Value {
    let defaults = loom_state::PANEL_DEFAULTS;
    serde_json::json!({
        "side": defaults.side,
        "width": defaults.width,
        "margin": defaults.margin,
        "padding": defaults.padding,
        "row_height": defaults.row_height,
        "title": defaults.title,
        "auto_hide": defaults.auto_hide,
        "reveal": defaults.reveal,
        "floating": defaults.floating,
        "rows": [],
    })
}

/// Wraps a v1 bare-panel file in the v2 shape before adding top-level keys;
/// otherwise serde would drop the panel fields when the file turns into a v2
/// config.
fn ensure_bar_v2(value: &mut Value) {
    let v1 = value.get("panels").is_none()
        && ["side", "rows", "title", "width"]
            .iter()
            .any(|key| value.get(*key).is_some());
    if v1 {
        let panel = std::mem::take(value);
        *value = serde_json::json!({ "version": 2, "panels": [panel] });
    }
}

fn set_floating(panels: &mut [Value], floating: bool) {
    for panel in panels {
        if let Some(map) = panel.as_object_mut() {
            map.insert("floating".to_owned(), Value::Bool(floating));
        }
    }
}

fn read_bar_json(path: &Path) -> Result<Value, IntegrationError> {
    let bytes = std::fs::read(path).map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            if err.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "{} does not exist; run `loom-sidepanels --init` first",
                    path.display()
                )
            } else {
                format!("cannot read {}: {err}", path.display())
            },
        )
    })?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot parse {}: {err}", path.display()),
        )
    })?;
    if !value.is_object() {
        return Err(IntegrationError::new(
            Tool::Sidepanels,
            format!("{} must contain a JSON object", path.display()),
        ));
    }
    Ok(value)
}

fn read_stack_toml(path: &Path) -> Result<toml_edit::DocumentMut, IntegrationError> {
    let text = std::fs::read_to_string(path).map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            if err.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "{} does not exist; run `loom-sidepanels-stack init` first",
                    path.display()
                )
            } else {
                format!("cannot read {}: {err}", path.display())
            },
        )
    })?;
    text.parse().map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot parse {}: {err}", path.display()),
        )
    })
}

/// Patches encoded field edits into one JSON object (`None` removes the key).
fn apply_encoded(
    object: &mut serde_json::Map<String, Value>,
    encoded: Vec<(String, Option<Value>)>,
) {
    for (field, value) in encoded {
        match value {
            Some(value) => {
                object.insert(field, value);
            }
            None => {
                object.remove(&field);
            }
        }
    }
}

fn write_bar_json(path: &Path, value: &Value) -> Result<(), IntegrationError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|err| {
        IntegrationError::new(Tool::Sidepanels, format!("cannot encode config: {err}"))
    })?;
    write_config_atomic(path, &bytes, "json")
}

fn write_stack_toml(path: &Path, doc: &toml_edit::DocumentMut) -> Result<(), IntegrationError> {
    write_config_atomic(path, doc.to_string().as_bytes(), "toml")
}

/// Backs up an existing file and replaces it atomically.
fn write_config_atomic(path: &Path, bytes: &[u8], kind: &str) -> Result<(), IntegrationError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot create {}: {err}", parent.display()),
            )
        })?;
    }
    if path.exists() {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let backup = path.with_extension(format!("{kind}.bak-{millis}"));
        std::fs::copy(path, &backup).map_err(|err| {
            IntegrationError::new(
                Tool::Sidepanels,
                format!("cannot back up to {}: {err}", backup.display()),
            )
        })?;
    }
    let tmp = path.with_extension(format!("{kind}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|err| {
        IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot write {}: {err}", tmp.display()),
        )
    })?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(IntegrationError::new(
            Tool::Sidepanels,
            format!("cannot replace {}: {err}", path.display()),
        ));
    }
    Ok(())
}

/// Opens the config for editing; never rewrites the file.
pub fn open_sidepanels(path: &Path) -> Result<String, IntegrationError> {
    let (program, args) = sidepanels_open_command(path);
    let result = std::process::Command::new(&program)
        .args(&args)
        .status()
        .map_err(|err| {
            IntegrationError::new(Tool::Sidepanels, format!("cannot run {program}: {err}"))
        })?;
    if !result.success() {
        return Err(IntegrationError::new(
            Tool::Sidepanels,
            format!("{program} exited with {result}"),
        ));
    }
    Ok(format!("opened {}", path.display()))
}

// ---------------------------------------------------------------------------
// Portal and Noctalia plugin source
// ---------------------------------------------------------------------------

/// Where loom-portal publishes its frontend selection.
pub fn portal_config_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_owned();
    }
    if let Some(path) = std::env::var_os("LOOM_SETTINGS_PORTALS_CONF") {
        return PathBuf::from(path);
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".config")
        });
    base.join("xdg-desktop-portal/portals.conf")
}

/// Portal backend/unit status. Read-only.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PortalStatus {
    pub unit: String,
    pub active: Option<String>,
    pub enabled: Option<String>,
    pub config: String,
    pub config_exists: bool,
    /// The frontend config names `org.freedesktop.impl.portal.desktop.loom`.
    pub selected: bool,
}

pub fn portal_status(runner: &dyn CommandRunner, config: &Path) -> PortalStatus {
    let unit = "loom-portal".to_owned();
    let probe = |verb: &str| {
        let result = runner.run("systemctl", &["--user", verb, &unit]);
        if result.installed() {
            first_line(&result.stdout)
        } else {
            None
        }
    };
    let config_text = std::fs::read_to_string(config).ok();
    let active = probe("is-active");
    let enabled = probe("is-enabled");
    PortalStatus {
        unit,
        active,
        enabled,
        config: config.display().to_string(),
        config_exists: config_text.is_some(),
        selected: config_text
            .as_deref()
            .map(|text| text.contains("org.freedesktop.impl.portal.desktop.loom"))
            .unwrap_or(false),
    }
}

/// Runs one `loom-sidepanels-stack` command and returns its output.
pub fn sidepanels_stack(
    runner: &dyn CommandRunner,
    args: &[&str],
) -> Result<String, IntegrationError> {
    let result = runner.run("loom-sidepanels-stack", args);
    if result.success() {
        Ok(result.stdout.trim().to_owned())
    } else {
        let detail = first_line(&result.stderr)
            .or_else(|| first_line(&result.stdout))
            .unwrap_or_else(|| format!("exit {:?}", result.status));
        Err(IntegrationError {
            tool: "loom-sidepanels-stack",
            message: format!("{}: {detail}", args.join(" ")),
        })
    }
}

/// Whether a systemd user unit is active. `None` means systemctl is missing.
pub fn service_active(runner: &dyn CommandRunner, unit: &str) -> Option<bool> {
    let result = runner.run("systemctl", &["--user", "is-active", unit]);
    if !result.installed() {
        return None;
    }
    Some(first_line(&result.stdout).as_deref() == Some("active"))
}

/// Starts or stops a systemd user unit.
pub fn service_set_active(
    runner: &dyn CommandRunner,
    unit: &str,
    active: bool,
) -> Result<String, IntegrationError> {
    let verb = if active { "start" } else { "stop" };
    let result = runner.run("systemctl", &["--user", verb, unit]);
    if result.success() {
        Ok(format!("{unit}: {verb} requested"))
    } else {
        let detail = first_line(&result.stderr)
            .or_else(|| first_line(&result.stdout))
            .unwrap_or_else(|| format!("exit {:?}", result.status));
        Err(IntegrationError {
            tool: "systemd",
            message: format!("{unit}: {verb} failed: {detail}"),
        })
    }
}

/// Resolves a Noctalia plugin source directory.
pub fn noctalia_source(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_owned();
    }
    if let Some(path) = std::env::var_os("LOOM_SETTINGS_NOCTALIA_PLUGINS") {
        return PathBuf::from(path);
    }
    PathBuf::from("/usr/share/loom/noctalia-plugins")
}

/// Read-only status of a Noctalia plugin source tree.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoctaliaSource {
    pub path: String,
    pub exists: bool,
    pub plugins: Vec<String>,
    pub verify_script: bool,
}

pub fn read_noctalia_source(path: &Path) -> NoctaliaSource {
    let mut plugins = Vec::new();
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let entry_path = entry.path();
            if entry_path.is_dir()
                && entry_path.join("plugin.toml").is_file()
                && let Some(name) = entry_path.file_name()
            {
                plugins.push(name.to_string_lossy().into_owned());
            }
        }
    }
    plugins.sort();
    NoctaliaSource {
        path: path.display().to_string(),
        exists: path.is_dir(),
        verify_script: path.join("verify.sh").is_file(),
        plugins,
    }
}

// ---------------------------------------------------------------------------
// Automation: loom-companion-daemon / loom-companion
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionAction {
    pub name: String,
    pub description: String,
    pub owner: String,
    pub available: bool,
    pub params: usize,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionNamespace {
    pub namespace: String,
    pub actions: Vec<CompanionAction>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionDescription {
    pub protocol: String,
    pub version: u64,
    pub namespaces: Vec<CompanionNamespace>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionStatus {
    pub version: String,
    pub pid: u64,
    pub uptime_secs: u64,
    pub socket: String,
    pub contexts: Vec<String>,
}

fn companion_namespaces(
    value: &Value,
    field: &str,
    tool: Tool,
) -> Result<Vec<CompanionNamespace>, IntegrationError> {
    let map = value
        .get(field)
        .ok_or_else(|| IntegrationError::new(tool, format!("JSON has no `{field}`")))?
        .as_object()
        .ok_or_else(|| IntegrationError::new(tool, format!("`{field}` is not an object")))?;
    map.iter()
        .map(|(namespace, actions)| {
            let actions = as_array(actions, tool, "actions")?
                .iter()
                .map(|action| {
                    Ok(CompanionAction {
                        name: action
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        description: action
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        owner: action
                            .get("owner")
                            .and_then(Value::as_str)
                            .unwrap_or(namespace)
                            .to_owned(),
                        available: action
                            .get("available")
                            .and_then(Value::as_bool)
                            .unwrap_or(true),
                        params: action
                            .get("params")
                            .and_then(Value::as_array)
                            .map(Vec::len)
                            .unwrap_or(0),
                        permissions: compact_list(action.get("permissions")),
                    })
                })
                .collect::<Result<Vec<_>, IntegrationError>>()?;
            Ok(CompanionNamespace {
                namespace: namespace.clone(),
                actions,
            })
        })
        .collect()
}

pub fn companion_describe(
    runner: &dyn CommandRunner,
) -> Result<CompanionDescription, IntegrationError> {
    let value = tool_json(runner, Tool::Companion, &["describe"])?;
    Ok(CompanionDescription {
        protocol: required_string(&value, "protocol", Tool::Companion)?,
        version: value.get("version").and_then(Value::as_u64).unwrap_or(0),
        namespaces: companion_namespaces(&value, "actions", Tool::Companion)?,
    })
}

pub fn companion_status(runner: &dyn CommandRunner) -> Result<CompanionStatus, IntegrationError> {
    let value = tool_json(runner, Tool::Companion, &["status"])?;
    Ok(CompanionStatus {
        version: required_string(&value, "version", Tool::Companion)?,
        pid: value.get("pid").and_then(Value::as_u64).unwrap_or(0),
        uptime_secs: value
            .get("uptime_secs")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        socket: required_string(&value, "socket", Tool::Companion)?,
        contexts: value
            .get("contexts")
            .map(|contexts| string_list(contexts, Tool::Companion, "contexts"))
            .transpose()?
            .unwrap_or_default(),
    })
}

pub fn companion_namespace_list(
    runner: &dyn CommandRunner,
) -> Result<Vec<CompanionNamespace>, IntegrationError> {
    let value = tool_json(runner, Tool::Companion, &["list"])?;
    companion_namespaces(&value, "contexts", Tool::Companion)
}

/// Calls an action. `dry_run` adds loom-companion's `--dry-run`; mutating calls
/// only happen when the caller explicitly asks for them.
///
/// The client prints the socket's `Response` envelope, so a successful call
/// is unwrapped from `{"kind":"value","value":X}` to `X` and an error response
/// forwards the daemon's `message` (the CLI also exits non-zero for it).
pub fn companion_run(
    runner: &dyn CommandRunner,
    namespace: &str,
    action: &str,
    params: Option<&str>,
    dry_run: bool,
) -> Result<Value, IntegrationError> {
    let mut args: Vec<&str> = Vec::new();
    if dry_run {
        args.push("--dry-run");
    }
    args.extend(["call", namespace, action]);
    if let Some(params) = params {
        args.push(params);
    }
    let result = run_tool(runner, Tool::Companion, &args);
    if !result.installed() {
        return Err(IntegrationError::missing(Tool::Companion));
    }
    let parsed = serde_json::from_str::<Value>(&result.stdout);
    if let Ok(value) = &parsed
        && value.get("kind").and_then(Value::as_str) == Some("error")
    {
        return Err(IntegrationError::new(
            Tool::Companion,
            value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("daemon returned an error"),
        ));
    }
    ensure_success(&result, Tool::Companion)?;
    let value = parsed.map_err(|err| {
        IntegrationError::new(
            Tool::Companion,
            format!("cannot parse the output as JSON: {err}"),
        )
    })?;
    if value.get("kind").and_then(Value::as_str) == Some("value") {
        return Ok(value.get("value").cloned().unwrap_or(Value::Null));
    }
    Ok(value)
}

/// One completed rule/automation run from `loom-companion history`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionHistoryEntry {
    pub timestamp_ms: u64,
    pub source: String,
    pub name: String,
    pub steps: usize,
    pub ok: bool,
    pub error: Option<String>,
}

/// Recent rule/automation runs, newest first.
pub fn companion_history(
    runner: &dyn CommandRunner,
    limit: u32,
) -> Result<Vec<CompanionHistoryEntry>, IntegrationError> {
    let limit = limit.to_string();
    let value = tool_json(runner, Tool::Companion, &["history", &limit])?;
    let records = as_array(
        value.get("records").ok_or_else(|| {
            IntegrationError::new(Tool::Companion, "history JSON has no `records`")
        })?,
        Tool::Companion,
        "records",
    )?;
    records
        .iter()
        .map(|record| {
            let result = record.get("result");
            Ok(CompanionHistoryEntry {
                timestamp_ms: record
                    .get("timestamp_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                source: record
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                name: record
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                steps: record
                    .get("steps")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0),
                ok: result
                    .and_then(|result| result.get("ok"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                error: result.and_then(|result| option_string(result.get("error"))),
            })
        })
        .collect()
}

/// `loom-companion explain <target>` for `rules`, `windows` or `adapters`.
/// Explanation is read-only; it never executes steps.
pub fn companion_explain(
    runner: &dyn CommandRunner,
    target: &str,
) -> Result<Value, IntegrationError> {
    if !matches!(target, "rules" | "windows" | "adapters") {
        return Err(IntegrationError::new(
            Tool::Companion,
            format!("unknown explain target `{target}`"),
        ));
    }
    tool_json(runner, Tool::Companion, &["explain", target])
}

/// Runs matching rules. The caller must confirm first; `dry_run` only explains.
pub fn companion_rules_apply(
    runner: &dyn CommandRunner,
    dry_run: bool,
) -> Result<Value, IntegrationError> {
    if dry_run {
        return companion_explain(runner, "rules");
    }
    tool_json(runner, Tool::Companion, &["call", "rules", "run"])
}

/// Idle or rotation policy state from `loom-companion call <ns> status`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionAdapterStatus {
    pub namespace: String,
    pub enabled: bool,
    pub lines: Vec<String>,
    pub value: Value,
}

fn companion_adapter_status(
    runner: &dyn CommandRunner,
    namespace: &str,
) -> Result<CompanionAdapterStatus, IntegrationError> {
    let value = companion_run(runner, namespace, "status", None, false)?;
    let enabled = value
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let lines = if namespace == "idle" {
        idle_lines(&value)
    } else {
        rotate_lines(&value)
    };
    Ok(CompanionAdapterStatus {
        namespace: namespace.to_owned(),
        enabled,
        lines,
        value,
    })
}

fn idle_lines(value: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(idle) = value.get("idle_secs").and_then(Value::as_u64) {
        lines.push(format!("idle for {idle}s"));
    }
    if let Some(source) = value.get("source").and_then(Value::as_str) {
        lines.push(format!("idle source: {source}"));
    }
    if let Some(inhibited) = value.get("inhibited").and_then(Value::as_bool) {
        lines.push(format!(
            "inhibited: {}",
            if inhibited { "yes" } else { "no" }
        ));
    }
    if let Some(due) = value.get("due").and_then(Value::as_array) {
        lines.push(format!("{} step(s) due", due.len()));
    }
    if let Some(next) = value.get("next").and_then(Value::as_object)
        && let Some(after) = next.get("after_secs").and_then(Value::as_u64)
    {
        lines.push(format!("next timeout at {after}s idle"));
    }
    if let Some(skipped) = value.get("skipped").and_then(Value::as_str) {
        lines.push(format!("skipped: {skipped}"));
    }
    lines
}

fn rotate_lines(value: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(output) = value.get("output").and_then(Value::as_str) {
        lines.push(format!("output: {output}"));
    }
    if let Some(source) = value.get("source") {
        lines.push(format!("source: {}", compact(source)));
    }
    if let Some(orientation) = value.get("last_orientation").and_then(Value::as_str) {
        lines.push(format!("last orientation: {orientation}"));
    }
    if let Some(transform) = value.get("last_transform").and_then(Value::as_str) {
        lines.push(format!("last transform: {transform}"));
    }
    if let Some(locked) = value.get("locked").and_then(Value::as_bool) {
        lines.push(format!("locked: {}", if locked { "yes" } else { "no" }));
    }
    if let Some(skipped) = value.get("skipped").and_then(Value::as_str) {
        lines.push(format!("skipped: {skipped}"));
    }
    lines
}

pub fn idle_status(runner: &dyn CommandRunner) -> Result<CompanionAdapterStatus, IntegrationError> {
    companion_adapter_status(runner, "idle")
}

pub fn rotate_status(
    runner: &dyn CommandRunner,
) -> Result<CompanionAdapterStatus, IntegrationError> {
    companion_adapter_status(runner, "rotate")
}

/// Enables or disables the idle or rotation policy (`idle.enable`,
/// `rotate.disable`, ...). Mutating; callers confirm first.
pub fn companion_adapter_set_enabled(
    runner: &dyn CommandRunner,
    namespace: &str,
    enabled: bool,
    dry_run: bool,
) -> Result<Value, IntegrationError> {
    if !matches!(namespace, "idle" | "rotate") {
        return Err(IntegrationError::new(
            Tool::Companion,
            format!("unknown adapter namespace `{namespace}`"),
        ));
    }
    let action = if enabled { "enable" } else { "disable" };
    companion_run(runner, namespace, action, None, dry_run)
}

/// One plugin registered with the companion's plugin manager.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionPlugin {
    pub id: String,
    pub state: String,
    pub runtime: String,
}

/// Flattens the state enum into display text: `Loaded`, `Disabled` or
/// `Failed: <message>`.
fn plugin_state_text(state: &Value) -> String {
    match state {
        Value::String(text) => text.clone(),
        Value::Object(entries) => entries
            .iter()
            .map(|(kind, detail)| format!("{kind}: {}", compact(detail)))
            .collect::<Vec<_>>()
            .join(", "),
        other => compact(other),
    }
}

/// Every plugin the companion knows about (`plugins.list`).
pub fn companion_plugins(
    runner: &dyn CommandRunner,
) -> Result<Vec<CompanionPlugin>, IntegrationError> {
    let value = companion_run(runner, "plugins", "list", None, false)?;
    let plugins = value.get("plugins").ok_or_else(|| {
        IntegrationError::new(Tool::Companion, "plugins list JSON has no `plugins`")
    })?;
    as_array(plugins, Tool::Companion, "plugins")?
        .iter()
        .map(|plugin| {
            Ok(CompanionPlugin {
                id: required_string(plugin, "id", Tool::Companion)?,
                state: plugin
                    .get("state")
                    .map(plugin_state_text)
                    .unwrap_or_default(),
                runtime: plugin.get("runtime").map(compact).unwrap_or_default(),
            })
        })
        .collect()
}

/// Enables, disables or reloads one plugin (`plugins.enable`, ...). Mutating;
/// callers confirm first.
pub fn companion_plugin_action(
    runner: &dyn CommandRunner,
    id: &str,
    action: &str,
) -> Result<Value, IntegrationError> {
    if !matches!(action, "enable" | "disable" | "reload") {
        return Err(IntegrationError::new(
            Tool::Companion,
            format!("unknown plugin action `{action}`"),
        ));
    }
    let params = serde_json::json!({ "id": id }).to_string();
    companion_run(runner, "plugins", action, Some(&params), false)
}

/// Window marks tracked by the companion (`marks.list`).
pub fn companion_marks(runner: &dyn CommandRunner) -> Result<Value, IntegrationError> {
    companion_run(runner, "marks", "list", None, false)
}

/// One window tracked by the companion's sticky, stage or scratchpad
/// workflows, merged by window id across the three lists.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompanionWindow {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub sticky: bool,
    pub staged: bool,
    pub scratchpad: Option<String>,
}

/// The first of `fields` that holds a JSON array. The companion names the same
/// list differently across commands (`windows`, `sticky`, `scratchpads`).
fn companion_window_list<'a>(
    value: &'a Value,
    fields: &[&str],
    tool: Tool,
) -> Result<&'a Vec<Value>, IntegrationError> {
    for field in fields {
        if let Some(list) = value.get(field) {
            return as_array(list, tool, field);
        }
    }
    Err(IntegrationError::new(
        tool,
        format!("JSON has no `{}` list", fields.join("` or `")),
    ))
}

/// Sticky and stage entries carry `id`/`title`/`app_id` directly; stage,
/// scratchpad and parker entries nest the niri window in `snapshot`.
fn companion_window_detail(entry: &Value) -> &Value {
    entry
        .get("snapshot")
        .filter(|snapshot| snapshot.is_object())
        .unwrap_or(entry)
}

fn merge_companion_window(
    windows: &mut BTreeMap<u64, CompanionWindow>,
    entry: &Value,
    sticky: bool,
    staged: bool,
    scratchpad: Option<String>,
) -> Result<(), IntegrationError> {
    let tool = Tool::Companion;
    let detail = companion_window_detail(entry);
    let id = entry
        .get("window")
        .and_then(Value::as_u64)
        .or_else(|| detail.get("id").and_then(Value::as_u64))
        .ok_or_else(|| IntegrationError::new(tool, "window entry has no numeric id"))?;
    let title = detail
        .get("title")
        .and_then(Value::as_str)
        .or_else(|| entry.get("title").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    let app_id = detail
        .get("app_id")
        .and_then(Value::as_str)
        .or_else(|| entry.get("app_id").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    let window = windows.entry(id).or_insert_with(|| CompanionWindow {
        id,
        title: String::new(),
        app_id: String::new(),
        sticky: false,
        staged: false,
        scratchpad: None,
    });
    if window.title.is_empty() {
        window.title = title;
    }
    if window.app_id.is_empty() {
        window.app_id = app_id;
    }
    window.sticky |= sticky;
    window.staged |= staged;
    if scratchpad.is_some() {
        window.scratchpad = scratchpad;
    }
    Ok(())
}

/// Sticky, staged and scratchpad windows, merged by id and sorted numerically.
///
/// Scratchpad assignments are supplementary metadata: a companion without the
/// namespace still returns its sticky and staged windows. A daemon error is
/// never swallowed.
pub fn companion_windows(
    runner: &dyn CommandRunner,
) -> Result<Vec<CompanionWindow>, IntegrationError> {
    let mut windows = BTreeMap::new();

    let sticky = companion_run(runner, "windows", "list-sticky", None, false)?;
    for entry in companion_window_list(&sticky, &["sticky", "windows"], Tool::Companion)? {
        let flag = entry.get("sticky").and_then(Value::as_bool).unwrap_or(true);
        merge_companion_window(&mut windows, entry, flag, false, None)?;
    }

    let staged = companion_run(runner, "stage", "list", None, false)?;
    for entry in companion_window_list(&staged, &["windows"], Tool::Companion)? {
        let flag = entry.get("staged").and_then(Value::as_bool).unwrap_or(true);
        merge_companion_window(&mut windows, entry, false, flag, None)?;
    }

    match companion_run(runner, "scratchpad", "list", None, false) {
        Ok(value) => {
            for entry in companion_window_list(&value, &["scratchpads", "slots"], Tool::Companion)?
            {
                let slot = entry
                    .get("slot")
                    .or_else(|| entry.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                merge_companion_window(&mut windows, entry, false, false, slot)?;
            }
        }
        Err(err) if err.is_missing() => {}
        Err(err) => return Err(err),
    }

    Ok(windows.into_values().collect())
}

// ---------------------------------------------------------------------------
// Combined views used by the GTK sections and the CLI
// ---------------------------------------------------------------------------

/// A display-ready section: a status line, detail lines and an optional error.
/// Building a view never fails because a tool is absent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IntegrationView {
    pub status: String,
    pub lines: Vec<String>,
    pub error: Option<String>,
}

impl IntegrationView {
    fn ready(status: impl Into<String>) -> Self {
        Self {
            status: status.into(),
            lines: Vec::new(),
            error: None,
        }
    }

    fn missing(tool: Tool) -> Self {
        Self {
            status: format!("not installed ({})", program_for(tool)),
            lines: Vec::new(),
            error: None,
        }
    }

    fn with_lines(mut self, lines: Vec<String>) -> Self {
        self.lines = lines;
        self
    }
}

fn guard<T>(
    tool: Tool,
    result: Result<T, IntegrationError>,
    describe: impl FnOnce(T) -> IntegrationView,
) -> IntegrationView {
    match result {
        Ok(value) => describe(value),
        Err(err) if err.is_missing() => IntegrationView::missing(tool),
        Err(err) => IntegrationView {
            status: "error".to_owned(),
            lines: Vec::new(),
            error: Some(err.to_string()),
        },
    }
}

/// Tools section: installed CLIs, versions and status notes.
pub fn tools_view(runner: &dyn CommandRunner) -> IntegrationView {
    let statuses = tool_statuses(runner);
    let installed = statuses.iter().filter(|status| status.installed).count();
    let lines = statuses
        .iter()
        .map(|status| {
            if status.installed {
                match (&status.version, &status.detail) {
                    (Some(version), _) => {
                        format!("{}: {} ({version})", status.tool.program(), status.program)
                    }
                    (None, Some(detail)) => {
                        format!("{}: {} ({detail})", status.tool.program(), status.program)
                    }
                    (None, None) => format!(
                        "{}: {} (version unknown)",
                        status.tool.program(),
                        status.program
                    ),
                }
            } else {
                format!("{}: not installed", status.tool.program())
            }
        })
        .collect();
    IntegrationView::ready(format!(
        "{installed}/{} companion CLIs installed",
        Tool::ALL.len()
    ))
    .with_lines(lines)
}

pub fn displays_view(runner: &dyn CommandRunner) -> IntegrationView {
    if !tool_status(runner, Tool::Monitor).installed {
        return IntegrationView::missing(Tool::Monitor);
    }
    guard(Tool::Monitor, display_profiles(runner), |profiles| {
        let mut lines = vec![if profiles.is_empty() {
            "no saved profiles".to_owned()
        } else {
            format!("profiles ({}): {}", profiles.len(), profiles.join(", "))
        }];
        for name in profiles.iter().take(8) {
            if let Ok(profile) = display_profile(runner, name) {
                lines.push(format!(
                    "{}: {}",
                    profile.name,
                    if profile.outputs.is_empty() {
                        "no outputs".to_owned()
                    } else {
                        profile.outputs.join(", ")
                    }
                ));
            }
        }
        IntegrationView::ready(format!("{} profile(s)", profiles.len())).with_lines(lines)
    })
}

pub fn sessions_view(runner: &dyn CommandRunner) -> IntegrationView {
    if !tool_status(runner, Tool::Session).installed {
        return IntegrationView::missing(Tool::Session);
    }
    guard(Tool::Session, session_contexts(runner), |contexts| {
        let lines = contexts
            .iter()
            .map(|name| match session_context(runner, name) {
                Ok(context) => format!(
                    "{name}: {} workspace(s), {} window(s), {} output(s){}",
                    context.workspaces,
                    context.windows,
                    context.outputs.len(),
                    context
                        .template
                        .as_deref()
                        .map(|template| format!(", template {template}"))
                        .unwrap_or_default()
                ),
                Err(err) => format!("{name}: {}", err.message),
            })
            .collect();
        IntegrationView::ready(format!("{} context(s)", contexts.len())).with_lines(lines)
    })
}

pub fn wallpaper_view(runner: &dyn CommandRunner) -> IntegrationView {
    if !tool_status(runner, Tool::Wallpaper).installed {
        return IntegrationView::missing(Tool::Wallpaper);
    }
    guard(Tool::Wallpaper, wallpaper_status(runner), |status| {
        let mut lines = vec![format!(
            "active scene: {}",
            status.active.as_deref().unwrap_or("(none)")
        )];
        lines.push(format!(
            "backend: {} (native {})",
            status.backend,
            if status.native_available {
                "available"
            } else {
                "unavailable"
            }
        ));
        if let Some(error) = &status.native_error {
            lines.push(format!("native backend: {error}"));
        }
        lines.push(if status.scenes.is_empty() {
            "no scenes".to_owned()
        } else {
            format!(
                "scenes ({}): {}",
                status.scenes.len(),
                status
                    .scenes
                    .iter()
                    .map(|scene| scene.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        });
        IntegrationView::ready(format!("{} scene(s)", status.scenes.len())).with_lines(lines)
    })
}

pub fn audio_view(runner: &dyn CommandRunner) -> IntegrationView {
    if !tool_status(runner, Tool::Audio).installed {
        return IntegrationView::missing(Tool::Audio);
    }
    guard(Tool::Audio, audio_status(runner), |status| {
        let mut lines = vec![format!(
            "backend: {} (requested {})",
            status.active_backend.as_deref().unwrap_or("unavailable"),
            status.requested_backend
        )];
        if status.degraded {
            lines.push(format!(
                "degraded: {}",
                status.reason.as_deref().unwrap_or("yes")
            ));
        }
        for attempt in &status.attempts {
            lines.push(format!("probe: {attempt}"));
        }
        lines.push(format!(
            "default sink: {}",
            status.current_default.as_deref().unwrap_or("(none)")
        ));
        lines.push(format!(
            "rules: {} (configured default: {})",
            status.rules,
            status.configured_default.as_deref().unwrap_or("(none)")
        ));
        IntegrationView::ready(format!("{} rule(s)", status.rules)).with_lines(lines)
    })
}

pub fn sidepanels_view(runner: &dyn CommandRunner, path: &Path) -> IntegrationView {
    let installed = tool_status(runner, Tool::Sidepanels).installed;
    let config = match read_sidepanels(path) {
        Ok(config) => config,
        Err(err) => {
            return IntegrationView {
                status: "error".to_owned(),
                lines: vec![format!("config: {}", path.display())],
                error: Some(err.to_string()),
            };
        }
    };
    let mut lines = vec![format!("config: {}", config.path)];
    if !config.exists {
        lines.push("no config file; the built-in default bar is used".to_owned());
    } else {
        lines.push(format!(
            "version {}: {} panel(s), {} output override(s)",
            config.version,
            config.panels.len(),
            config.outputs.len()
        ));
        for (index, panel) in config.panels.iter().enumerate() {
            lines.push(format!(
                "panel {index}: {} on {}, {} row(s){}",
                if panel.title.is_empty() {
                    "(untitled)"
                } else {
                    &panel.title
                },
                panel.output.as_deref().unwrap_or("*"),
                panel.rows,
                if panel.side.is_empty() {
                    String::new()
                } else {
                    format!(", {} edge", panel.side)
                }
            ));
        }
        if !config.layouts.is_empty() {
            lines.push(format!("layouts: {}", config.layouts.join(", ")));
        }
    }
    if !installed {
        lines.push(format!(
            "{} is not installed; validate/open still work",
            program_for(Tool::Sidepanels)
        ));
    }
    IntegrationView::ready(if installed {
        "installed".to_owned()
    } else {
        format!("file only ({})", program_for(Tool::Sidepanels))
    })
    .with_lines(lines)
}

pub fn companion_view(runner: &dyn CommandRunner) -> IntegrationView {
    if !tool_status(runner, Tool::Companion).installed {
        return IntegrationView::missing(Tool::Companion);
    }
    match companion_status(runner) {
        Ok(status) => {
            let mut lines = vec![format!(
                "daemon {} on {} (pid {}, up {}s)",
                status.version, status.socket, status.pid, status.uptime_secs
            )];
            lines.push(if status.contexts.is_empty() {
                "no action contexts".to_owned()
            } else {
                format!("contexts: {}", status.contexts.join(", "))
            });
            if let Ok(namespaces) = companion_namespace_list(runner) {
                for namespace in namespaces {
                    let actions = namespace
                        .actions
                        .iter()
                        .map(|action| {
                            if action.available {
                                action.name.clone()
                            } else {
                                format!("{} (unavailable)", action.name)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    lines.push(format!("{}: {actions}", namespace.namespace));
                }
            }
            IntegrationView::ready("daemon running").with_lines(lines)
        }
        Err(err) => {
            IntegrationView::ready("installed, daemon not reachable").with_lines(vec![err.message])
        }
    }
}

/// Portal daemon and frontend selection status.
pub fn portal_view(runner: &dyn CommandRunner, config: &Path) -> IntegrationView {
    let status = portal_status(runner, config);
    let mut lines = vec![
        format!(
            "unit: {} ({}, {})",
            status.unit,
            status.active.as_deref().unwrap_or("unknown"),
            status.enabled.as_deref().unwrap_or("unknown")
        ),
        format!("frontend config: {}", status.config),
    ];
    if !status.config_exists {
        lines.push("no portals.conf; the frontend picks a backend by itself".to_owned());
    } else if status.selected {
        lines.push(
            "selection: `org.freedesktop.impl.portal.desktop.loom` is named in portals.conf"
                .to_owned(),
        );
    } else {
        lines.push(
            "selection: portals.conf does not name `org.freedesktop.impl.portal.desktop.loom`"
                .to_owned(),
        );
    }
    lines.push("start with `systemctl --user enable --now loom-portal`".to_owned());
    IntegrationView::ready(if status.active.as_deref() == Some("active") {
        "running".to_owned()
    } else {
        status
            .active
            .as_deref()
            .unwrap_or("status unavailable")
            .to_owned()
    })
    .with_lines(lines)
}

/// Noctalia plugin source status.
pub fn noctalia_view(path: &Path) -> IntegrationView {
    let source = read_noctalia_source(path);
    if !source.exists {
        return IntegrationView::ready("plugin source not installed").with_lines(vec![
            format!("looked in: {}", source.path),
            "install the tree from loom-noctalia-plugins or set LOOM_SETTINGS_NOCTALIA_PLUGINS"
                .to_owned(),
        ]);
    }
    let mut lines = vec![
        format!("source: {}", source.path),
        if source.plugins.is_empty() {
            "no plugin manifests found".to_owned()
        } else {
            format!(
                "plugins ({}): {}",
                source.plugins.len(),
                source.plugins.join(", ")
            )
        },
    ];
    if source.verify_script {
        lines.push("verify.sh is available for manifest/syntax checks".to_owned());
    }
    IntegrationView::ready(format!("{} plugin(s)", source.plugins.len())).with_lines(lines)
}

/// The small, never-failing aggregate the Overview page renders.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OverviewStatus {
    pub compositor: CompositorStatus,
    pub tools: IntegrationView,
    pub portal: PortalStatus,
    pub companion: IntegrationView,
    pub profiles: usize,
    pub contexts: usize,
    pub scenes: usize,
    pub sessions_history: usize,
}

pub fn overview_status(runner: &dyn CommandRunner, portals_conf: &Path) -> OverviewStatus {
    let count =
        |result: Result<Vec<String>, IntegrationError>| result.map(|v| v.len()).unwrap_or(0);
    OverviewStatus {
        compositor: compositor_status(runner),
        tools: tools_view(runner),
        portal: portal_status(runner, portals_conf),
        companion: companion_view(runner),
        profiles: count(display_profiles(runner)),
        contexts: count(session_contexts(runner)),
        scenes: count(wallpaper_scenes(runner)),
        sessions_history: session_history(runner).map(|v| v.len()).unwrap_or(0),
    }
}

/// Every section, in the order the GTK window shows them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IntegrationOverview {
    pub tools: IntegrationView,
    pub displays: IntegrationView,
    pub sessions: IntegrationView,
    pub wallpaper: IntegrationView,
    pub audio: IntegrationView,
    pub sidepanels: IntegrationView,
    pub companion: IntegrationView,
}

pub fn overview(runner: &dyn CommandRunner, sidepanels: &Path) -> IntegrationOverview {
    IntegrationOverview {
        tools: tools_view(runner),
        displays: displays_view(runner),
        sessions: sessions_view(runner),
        wallpaper: wallpaper_view(runner),
        audio: audio_view(runner),
        sidepanels: sidepanels_view(runner, sidepanels),
        companion: companion_view(runner),
    }
}

impl IntegrationOverview {
    /// `(title, view)` pairs in display order.
    pub fn sections(&self) -> [(&'static str, &IntegrationView); 7] {
        [
            ("Integrations", &self.tools),
            (Tool::Monitor.label(), &self.displays),
            (Tool::Session.label(), &self.sessions),
            (Tool::Wallpaper.label(), &self.wallpaper),
            (Tool::Audio.label(), &self.audio),
            (Tool::Sidepanels.label(), &self.sidepanels),
            (Tool::Companion.label(), &self.companion),
        ]
    }
}

// ---------------------------------------------------------------------------
// CLI dispatch
// ---------------------------------------------------------------------------

pub fn usage() -> &'static str {
    "loom-settingsctl <command>\n\n\
     Companion app integrations (each app stays the authority for its own data):\n\
       integrations                      Which CLIs are installed and their versions\n\
       overview                          Aggregate compositor, tool, portal and saved-state JSON\n\
       compositor status                 niri version, renderer and HDR capability\n\
       compositor reload --apply         Reload the running compositor config\n\
       displays list                     List loom-monitor profiles\n\
       displays show <name>              Show one profile and its outputs\n\
       displays preview <name>           Dry-run an apply (no changes)\n\
       displays apply <name> [--apply]   Preview, then apply with --apply\n\
       displays restore [--apply]        Preview or restore the previous layout\n\
       displays positions                Current logical output geometry\n\
       displays arrange <json> [--apply] Preview or apply an arrangement plan\n\
       displays confirm --apply          Confirm a pending safe apply\n\
       displays cancel --apply           Cancel a pending safe apply\n\
       sessions list | show <name>       List contexts or show one\n\
       sessions history                  List recorded snapshots\n\
       sessions capture <name> --apply   Capture the current session explicitly\n\
       sessions explain <name>           Plan a restore without changing anything\n\
       sessions activate <name> --apply  Restore a context (requires --apply)\n\
       wallpaper status | scenes         Active scene, backend and scene names\n\
       wallpaper use <name> --apply      Activate a scene\n\
       wallpaper apply [--apply]         Preview, then apply\n\
       audio status | sinks | rules      Read audio state and routing rules\n\
       audio devices                     Sinks and sources with volume/mute\n\
       audio volume <kind> <dev> <0..1> [--apply]  Set a device volume\n\
       audio mute <kind> <dev> on|off [--apply]    Mute or unmute a device\n\
       audio default <sink> --apply      Set the configured default sink\n\
       audio apply|restore [--apply]     Preview, then route or restore streams\n\
       sidepanels status | validate      Read and validate the JSON config\n\
       sidepanels layouts | check <name> Named layouts and a read-only preview\n\
       sidepanels path                   Print the config path\n\
       sidepanels open                   Open the config in $VISUAL/$EDITOR\n\
       companion describe | status | list  Action registry and daemon status\n\
       companion history [limit]         Recent rule/automation runs\n\
       companion explain [rules|windows|adapters]\n\
                                    Explain matches without acting\n\
       companion rules --apply           Run matching rules (preview, then apply)\n\
       companion idle|rotate status      Idle and auto-rotation policy state\n\
       companion idle|rotate enable|disable --apply\n\
                                    Change an automation policy\n\
       companion marks                   Window marks tracked by the daemon\n\
       companion run <ns> <action> [json]  Dry-run an action; --apply calls it\n\
       portal status                     loom-portal unit and portals.conf hint\n\
       noctalia status                   Noctalia plugin source status\n\n\
     Mutating commands print a preview and refuse to run without --apply.\n\
     Integrations accept --apply, --help/-h and --version/-V; sidepanels also\n\
     accepts --config PATH.\n\
     Tools can be redirected with LOOM_SETTINGS_LOOM_MONITOR,\n\
     LOOM_SETTINGS_LOOM_SESSION, LOOM_SETTINGS_LOOM_WALLPAPER,\n\
     LOOM_SETTINGS_LOOM_AUDIO, LOOM_SETTINGS_LOOM_SIDEPANELS and\n\
     LOOM_SETTINGS_COMPANION."
}

fn json<T: Serialize>(value: &T) -> Result<String, IntegrationError> {
    serde_json::to_string_pretty(value)
        .map_err(|err| IntegrationError::new(Tool::Monitor, format!("cannot encode JSON: {err}")))
}

fn apply_flag(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--apply")
}

fn without_flags(args: &[String]) -> Vec<&str> {
    args.iter()
        .filter(|arg| !arg.starts_with("--"))
        .map(String::as_str)
        .collect()
}

fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
}

fn audio_kind(value: Option<&str>) -> Option<AudioDeviceKind> {
    match value?.to_ascii_lowercase().as_str() {
        "sink" | "sinks" => Some(AudioDeviceKind::Sink),
        "source" | "sources" => Some(AudioDeviceKind::Source),
        _ => None,
    }
}

/// Dispatches one `loom-settingsctl <integration>` invocation.
///
/// `args` starts with the section name (`displays`, `sessions`, ...).
fn reject_extra(rest: &[String], command: &str) -> Result<(), IntegrationError> {
    if rest.is_empty() {
        Ok(())
    } else {
        Err(IntegrationError {
            tool: "",
            message: format!("{command} takes no arguments (got {})", rest.join(" ")),
        })
    }
}

pub fn dispatch(runner: &dyn CommandRunner, args: &[String]) -> Result<String, IntegrationError> {
    let Some(section) = args.first().map(String::as_str) else {
        return Ok(usage().to_owned());
    };
    let rest = &args[1..];
    if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(usage().to_owned());
    }
    let positional = without_flags(rest);
    let sub = positional.first().copied();
    let apply = apply_flag(rest);

    match section {
        "integrations" => {
            reject_extra(rest, "integrations")?;
            Ok(json(&tool_statuses(runner))?)
        }
        "overview" => {
            reject_extra(rest, "overview")?;
            let conf = portal_config_path(None);
            Ok(json(&overview_status(runner, &conf))?)
        }
        "compositor" => match sub.unwrap_or("status") {
            "status" => Ok(json(&compositor_status(runner))?),
            "reload" => {
                if !apply {
                    return Err(IntegrationError::new(
                        Tool::Monitor,
                        "reload tells the compositor to reread its config; pass --apply",
                    ));
                }
                reload_config(runner)?;
                Ok(json(&serde_json::json!({ "reloaded": true }))?)
            }
            other => Err(IntegrationError::new(
                Tool::Monitor,
                format!("unknown compositor command `{other}`"),
            )),
        },
        "displays" => match sub.unwrap_or("list") {
            "list" => Ok(json(&display_profiles(runner)?)?),
            "show" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Monitor, "displays show needs a profile name")
                })?;
                Ok(json(&display_profile(runner, name)?)?)
            }
            "preview" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Monitor, "displays preview needs a profile name")
                })?;
                Ok(json(&display_preview(runner, name)?)?)
            }
            "apply" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Monitor, "displays apply needs a profile name")
                })?;
                if apply {
                    Ok(json(&display_apply(runner, name)?)?)
                } else {
                    let preview = display_preview(runner, name)?;
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": preview,
                        "hint": "re-run with --apply to apply this profile",
                    }))?)
                }
            }
            "restore" => {
                if apply {
                    Ok(json(&display_restore(runner)?)?)
                } else {
                    let preview = display_restore_preview(runner)?;
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": preview,
                        "hint": "re-run with --apply to restore the previous layout",
                    }))?)
                }
            }
            "positions" => Ok(json(&display_positions(runner)?)?),
            "arrange" => {
                let plan = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Monitor, "displays arrange needs a JSON plan")
                })?;
                if apply {
                    Ok(json(&display_arrange(runner, plan)?)?)
                } else {
                    let preview = display_arrange_preview(runner, plan)?;
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": preview,
                        "hint": "re-run with --apply to move the outputs",
                    }))?)
                }
            }
            "confirm" => {
                if !apply {
                    return Err(IntegrationError::new(
                        Tool::Monitor,
                        "confirm changes the compositor; pass --apply",
                    ));
                }
                Ok(json(&display_confirm(runner)?)?)
            }
            "cancel" => {
                if !apply {
                    return Err(IntegrationError::new(
                        Tool::Monitor,
                        "cancel rolls the previous layout back; pass --apply",
                    ));
                }
                Ok(json(&display_cancel(runner)?)?)
            }
            other => Err(IntegrationError::new(
                Tool::Monitor,
                format!("unknown displays command `{other}`"),
            )),
        },
        "sessions" => match sub.unwrap_or("list") {
            "list" => Ok(json(&session_contexts(runner)?)?),
            "show" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Session, "sessions show needs a context name")
                })?;
                Ok(json(&session_context(runner, name)?)?)
            }
            "explain" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Session, "sessions explain needs a context name")
                })?;
                Ok(json(&session_explain(runner, name)?)?)
            }
            "history" => Ok(json(&session_history(runner)?)?),
            "capture" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Session, "sessions capture needs a context name")
                })?;
                if !apply {
                    return Err(IntegrationError::new(
                        Tool::Session,
                        format!("capturing `{name}` overwrites a context; pass --apply"),
                    ));
                }
                Ok(json(&session_capture(runner, name)?)?)
            }
            "activate" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Session, "sessions activate needs a context name")
                })?;
                if apply {
                    Ok(json(&session_activate(runner, name)?)?)
                } else {
                    let preview = session_explain(runner, name)?;
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": preview,
                        "hint": "re-run with --apply to restore this context",
                    }))?)
                }
            }
            other => Err(IntegrationError::new(
                Tool::Session,
                format!("unknown sessions command `{other}`"),
            )),
        },
        "wallpaper" => match sub.unwrap_or("status") {
            "status" => Ok(json(&wallpaper_status(runner)?)?),
            "scenes" => Ok(json(&wallpaper_scenes(runner)?)?),
            "use" => {
                let name = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Wallpaper, "wallpaper use needs a scene name")
                })?;
                if !apply {
                    return Err(IntegrationError::new(
                        Tool::Wallpaper,
                        format!("activating `{name}` changes the active scene; pass --apply"),
                    ));
                }
                Ok(json(&wallpaper_use(runner, name)?)?)
            }
            "apply" => {
                if apply {
                    Ok(json(&wallpaper_apply(runner)?)?)
                } else {
                    let preview = wallpaper_preview(runner)?;
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": preview,
                        "hint": "re-run with --apply to apply the active scene",
                    }))?)
                }
            }
            other => Err(IntegrationError::new(
                Tool::Wallpaper,
                format!("unknown wallpaper command `{other}`"),
            )),
        },
        "audio" => match sub.unwrap_or("status") {
            "status" => Ok(json(&audio_status(runner)?)?),
            "sinks" => Ok(json(&audio_sinks(runner)?)?),
            "rules" => Ok(json(&audio_rules(runner)?)?),
            "devices" => Ok(json(&audio_devices(runner)?)?),
            "volume" => {
                let kind = audio_kind(positional.get(1).copied()).ok_or_else(|| {
                    IntegrationError::new(Tool::Audio, "audio volume needs sink or source")
                })?;
                let name = positional.get(2).ok_or_else(|| {
                    IntegrationError::new(Tool::Audio, "audio volume needs a device name")
                })?;
                let volume: f64 = positional
                    .get(3)
                    .ok_or_else(|| IntegrationError::new(Tool::Audio, "audio volume needs 0..1"))?
                    .parse()
                    .map_err(|_| {
                        IntegrationError::new(Tool::Audio, "audio volume needs a number in 0..1")
                    })?;
                if !(0.0..=1.0).contains(&volume) || !volume.is_finite() {
                    return Err(IntegrationError::new(
                        Tool::Audio,
                        format!("volume {volume} is outside 0..1"),
                    ));
                }
                let value = audio_set_volume(runner, kind, name, volume, !apply)?;
                if apply {
                    Ok(json(&value)?)
                } else {
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": value,
                        "hint": "re-run with --apply to set this volume",
                    }))?)
                }
            }
            "mute" => {
                let kind = audio_kind(positional.get(1).copied()).ok_or_else(|| {
                    IntegrationError::new(Tool::Audio, "audio mute needs sink or source")
                })?;
                let name = positional.get(2).ok_or_else(|| {
                    IntegrationError::new(Tool::Audio, "audio mute needs a device name")
                })?;
                let mute = match positional.get(3).map(|state| state.to_ascii_lowercase()) {
                    Some(state) if matches!(state.as_str(), "on" | "true" | "1") => true,
                    Some(state) if matches!(state.as_str(), "off" | "false" | "0") => false,
                    _ => {
                        return Err(IntegrationError::new(
                            Tool::Audio,
                            "audio mute needs on or off",
                        ));
                    }
                };
                let value = audio_set_mute(runner, kind, name, mute, !apply)?;
                if apply {
                    Ok(json(&value)?)
                } else {
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": value,
                        "hint": "re-run with --apply to change mute",
                    }))?)
                }
            }
            "default" => {
                let sink = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(Tool::Audio, "audio default needs a sink name or `none`")
                })?;
                if !apply {
                    return Err(IntegrationError::new(
                        Tool::Audio,
                        format!("setting the default sink to `{sink}` changes state; pass --apply"),
                    ));
                }
                Ok(json(&audio_set_default(runner, sink)?)?)
            }
            "apply" => {
                if apply {
                    Ok(json(&audio_apply(runner)?)?)
                } else {
                    let preview = audio_apply_preview(runner)?;
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": preview,
                        "hint": "re-run with --apply to route matching streams",
                    }))?)
                }
            }
            "restore" => {
                if apply {
                    Ok(json(&audio_restore(runner)?)?)
                } else {
                    let preview = audio_restore_preview(runner)?;
                    Ok(json(&serde_json::json!({
                        "dry_run": true,
                        "applied": false,
                        "preview": preview,
                        "hint": "re-run with --apply to move streams back",
                    }))?)
                }
            }
            other => Err(IntegrationError::new(
                Tool::Audio,
                format!("unknown audio command `{other}`"),
            )),
        },
        "sidepanels" => {
            let explicit = value_after(rest, "--config").map(PathBuf::from);
            let path = sidepanels_path(explicit.as_deref());
            match sub.unwrap_or("status") {
                "status" => Ok(json(&read_sidepanels(&path)?)?),
                "layouts" => Ok(json(&read_sidepanels(&path)?.layouts)?),
                "check" => {
                    let layout = positional.get(1).ok_or_else(|| {
                        IntegrationError::new(
                            Tool::Sidepanels,
                            "sidepanels check needs a layout name",
                        )
                    })?;
                    Ok(check_sidepanels_layout(runner, &path, layout)?)
                }
                "path" => Ok(path.display().to_string()),
                "validate" => Ok(validate_sidepanels(runner, &path)?),
                "open" => Ok(open_sidepanels(&path)?),
                other => Err(IntegrationError::new(
                    Tool::Sidepanels,
                    format!("unknown sidepanels command `{other}`"),
                )),
            }
        }
        "portal" => {
            match sub.unwrap_or("status") {
                "status" => {}
                other => {
                    return Err(IntegrationError {
                        tool: "",
                        message: format!("unknown portal command `{other}`"),
                    });
                }
            }
            let extra = if sub.is_some() { &rest[1..] } else { rest };
            reject_extra(extra, "portal status")?;
            let conf = portal_config_path(None);
            Ok(json(&portal_status(runner, &conf))?)
        }
        "noctalia" => {
            match sub.unwrap_or("status") {
                "status" => {}
                other => {
                    return Err(IntegrationError {
                        tool: "",
                        message: format!("unknown noctalia command `{other}`"),
                    });
                }
            }
            let extra = if sub.is_some() { &rest[1..] } else { rest };
            reject_extra(extra, "noctalia status")?;
            let path = noctalia_source(None);
            Ok(json(&read_noctalia_source(&path))?)
        }
        "companion" => match sub.unwrap_or("status") {
            "describe" => Ok(json(&companion_describe(runner)?)?),
            "status" => Ok(json(&companion_status(runner)?)?),
            "list" => Ok(json(&companion_namespace_list(runner)?)?),
            "history" => {
                let limit = positional
                    .get(1)
                    .map(|limit| {
                        limit.parse::<u32>().map_err(|_| {
                            IntegrationError::new(
                                Tool::Companion,
                                format!("history limit must be an integer, got `{limit}`"),
                            )
                        })
                    })
                    .transpose()?
                    .unwrap_or(20);
                Ok(json(&companion_history(runner, limit)?)?)
            }
            "explain" => {
                let target = positional.get(1).copied().unwrap_or("rules");
                Ok(json(&companion_explain(runner, target)?)?)
            }
            "rules" => Ok(json(&companion_rules_apply(runner, !apply)?)?),
            "idle" | "rotate" => {
                let namespace = sub.unwrap_or("idle");
                let action = positional.get(1).copied().unwrap_or("status");
                match action {
                    "status" => {
                        let status = if namespace == "idle" {
                            idle_status(runner)?
                        } else {
                            rotate_status(runner)?
                        };
                        Ok(json(&status)?)
                    }
                    "enable" | "disable" => {
                        if !apply {
                            return Err(IntegrationError::new(
                                Tool::Companion,
                                format!(
                                    "{namespace} {action} changes the policy; preview with `status` then pass --apply"
                                ),
                            ));
                        }
                        Ok(json(&companion_adapter_set_enabled(
                            runner,
                            namespace,
                            action == "enable",
                            false,
                        )?)?)
                    }
                    other => Err(IntegrationError::new(
                        Tool::Companion,
                        format!("unknown {namespace} command `{other}`"),
                    )),
                }
            }
            "marks" => Ok(json(&companion_marks(runner)?)?),
            "run" => {
                let namespace = positional.get(1).ok_or_else(|| {
                    IntegrationError::new(
                        Tool::Companion,
                        "companion run needs a namespace and an action",
                    )
                })?;
                let action = positional.get(2).ok_or_else(|| {
                    IntegrationError::new(Tool::Companion, "companion run needs an action")
                })?;
                let params = positional.get(3).copied();
                let dry_run = !apply;
                let value = companion_run(runner, namespace, action, params, dry_run)?;
                Ok(json(&serde_json::json!({
                    "dry_run": dry_run,
                    "applied": apply,
                    "response": value,
                }))?)
            }
            other => Err(IntegrationError::new(
                Tool::Companion,
                format!("unknown companion command `{other}`"),
            )),
        },
        other => Err(IntegrationError::new(
            Tool::Monitor,
            format!("unknown integration `{other}`\n\n{}", usage()),
        )),
    }
}

/// `true` when `args[0]` is an integration section handled by [`dispatch`].
pub fn is_section(name: &str) -> bool {
    matches!(
        name,
        "integrations"
            | "overview"
            | "compositor"
            | "displays"
            | "sessions"
            | "wallpaper"
            | "audio"
            | "sidepanels"
            | "portal"
            | "noctalia"
            | "companion"
    )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ARRANGE_PLAN: &str = r#"{"outputs":{"DP-1":[1280,0]}}"#;

    fn fixture(name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        serde_json::from_slice(&bytes).unwrap()
    }

    fn result(program: &str, args: &[&str], value: &Value) -> CommandResult {
        CommandResult::output(program, args.to_vec(), 0, value.to_string(), "")
    }

    fn ready(program: &str, args: &[&str]) -> CommandResult {
        CommandResult::output(program, args.to_vec(), 0, "", "")
    }

    /// A runner whose sidepanels validator accepts anything, for the mutators
    /// that validate the patched document before writing.
    fn validator() -> ScriptedRunner {
        ScriptedRunner::new().on_prefix(
            "loom-sidepanels",
            &["--validate", "--config"],
            CommandResult::output("loom-sidepanels", ["--validate", "--config"], 0, "", ""),
        )
    }

    fn reference_runner() -> ScriptedRunner {
        ScriptedRunner::new()
            .on(
                "loomctl",
                &["doctor", "--all"],
                CommandResult::output(
                    "loomctl",
                    ["doctor", "--all"],
                    0,
                    "reference doctor report\n",
                    "",
                ),
            )
            .on(
                "loom-monitor",
                &["--version"],
                ready("loom-monitor", &["--version"]),
            )
            .on(
                "loom-monitor",
                &["--json", "position"],
                result(
                    "loom-monitor",
                    &["--json", "position"],
                    &fixture("monitor-position.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "arrange", "--plan", ARRANGE_PLAN, "--dry-run"],
                result(
                    "loom-monitor",
                    &["--json", "arrange", "--plan", ARRANGE_PLAN, "--dry-run"],
                    &fixture("monitor-arrange-dry-run.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "arrange", "--plan", ARRANGE_PLAN],
                result(
                    "loom-monitor",
                    &["--json", "arrange", "--plan", ARRANGE_PLAN],
                    &fixture("monitor-arrange.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "list"],
                result(
                    "loom-monitor",
                    &["--json", "list"],
                    &fixture("monitor-list.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "show", "desk"],
                result(
                    "loom-monitor",
                    &["--json", "show", "desk"],
                    &fixture("monitor-show.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "apply", "desk", "--dry-run"],
                result(
                    "loom-monitor",
                    &["--json", "apply", "desk", "--dry-run"],
                    &fixture("monitor-apply-dry-run.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "apply", "desk"],
                result(
                    "loom-monitor",
                    &["--json", "apply", "desk"],
                    &fixture("monitor-apply.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "restore", "--dry-run"],
                result(
                    "loom-monitor",
                    &["--json", "restore", "--dry-run"],
                    &fixture("monitor-restore-dry-run.json"),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "confirm"],
                CommandResult::output(
                    "loom-monitor",
                    vec!["--json", "confirm"],
                    0,
                    r#"{"command":"confirm","ok":true,"data":{"confirmed":true}}"#,
                    "",
                ),
            )
            .on(
                "loom-session",
                &["--version"],
                ready("loom-session", &["--version"]),
            )
            .on(
                "loom-session",
                &["list"],
                result("loom-session", &["list"], &fixture("session-list.json")),
            )
            .on(
                "loom-session",
                &["show", "work"],
                result(
                    "loom-session",
                    &["show", "work"],
                    &fixture("session-show.json"),
                ),
            )
            .on(
                "loom-session",
                &["explain", "work"],
                result(
                    "loom-session",
                    &["explain", "work"],
                    &fixture("session-explain.json"),
                ),
            )
            .on(
                "loom-session",
                &["restore", "work"],
                result(
                    "loom-session",
                    &["restore", "work"],
                    &fixture("session-restore.json"),
                ),
            )
            .on(
                "loom-wallpaper",
                &["--version"],
                ready("loom-wallpaper", &["--version"]),
            )
            .on(
                "loom-wallpaper",
                &["status"],
                result(
                    "loom-wallpaper",
                    &["status"],
                    &fixture("wallpaper-status.json"),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "list"],
                result(
                    "loom-wallpaper",
                    &["scene", "list"],
                    &fixture("wallpaper-scene-list.json"),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "use", "night"],
                result(
                    "loom-wallpaper",
                    &["scene", "use", "night"],
                    &fixture("wallpaper-use.json"),
                ),
            )
            .on(
                "loom-wallpaper",
                &["apply", "--dry-run"],
                result(
                    "loom-wallpaper",
                    &["apply", "--dry-run"],
                    &fixture("wallpaper-apply-dry-run.json"),
                ),
            )
            .on(
                "loom-wallpaper",
                &["apply"],
                result(
                    "loom-wallpaper",
                    &["apply"],
                    &fixture("wallpaper-apply.json"),
                ),
            )
            .on(
                "loom-wallpaper",
                &["apply", "--backend=command", "--dry-run"],
                result(
                    "loom-wallpaper",
                    &["apply", "--backend=command", "--dry-run"],
                    &fixture("wallpaper-apply-command-dry-run.json"),
                ),
            )
            .on(
                "loom-audio",
                &["--version"],
                ready("loom-audio", &["--version"]),
            )
            .on(
                "loom-audio",
                &["status"],
                result("loom-audio", &["status"], &fixture("audio-status.json")),
            )
            .on(
                "loom-audio",
                &["sinks"],
                result("loom-audio", &["sinks"], &fixture("audio-sinks.json")),
            )
            .on(
                "loom-audio",
                &["sources"],
                result("loom-audio", &["sources"], &fixture("audio-sources.json")),
            )
            .on(
                "loom-audio",
                &["volume", "sink", "alsa_output.speakers", "0.5", "--dry-run"],
                result(
                    "loom-audio",
                    &["volume", "sink", "alsa_output.speakers", "0.5", "--dry-run"],
                    &fixture("audio-volume-dry-run.json"),
                ),
            )
            .on(
                "loom-audio",
                &["mute", "source", "alsa_input.usb-mic", "on", "--dry-run"],
                result(
                    "loom-audio",
                    &["mute", "source", "alsa_input.usb-mic", "on", "--dry-run"],
                    &fixture("audio-mute-dry-run.json"),
                ),
            )
            .on(
                "loom-audio",
                &["rules"],
                result("loom-audio", &["rules"], &fixture("audio-rules.json")),
            )
            .on(
                "loom-audio",
                &["default", "alsa_output.speakers"],
                result(
                    "loom-audio",
                    &["default", "alsa_output.speakers"],
                    &fixture("audio-default.json"),
                ),
            )
            .on(
                "loom-audio",
                &["apply", "--dry-run"],
                result(
                    "loom-audio",
                    &["apply", "--dry-run"],
                    &fixture("audio-apply-dry-run.json"),
                ),
            )
            .on(
                "loom-audio",
                &["apply"],
                result("loom-audio", &["apply"], &fixture("audio-apply.json")),
            )
            .on(
                "loom-sidepanels",
                &["--version"],
                ready("loom-sidepanels", &["--version"]),
            )
            .on(
                "loom-companion",
                &["--version"],
                ready("loom-companion", &["--version"]),
            )
            .on(
                "loom-shot",
                &["--version"],
                ready("loom-shot", &["--version"]),
            )
            .on(
                "loom-portal",
                &["--version"],
                ready("loom-portal", &["--version"]),
            )
            .on(
                "loom-tui",
                &["--version"],
                ready("loom-tui", &["--version"]),
            )
            .on(
                "loom-companion",
                &["status"],
                result(
                    "loom-companion",
                    &["status"],
                    &fixture("companion-status.json"),
                ),
            )
            .on(
                "loom-companion",
                &["describe"],
                result(
                    "loom-companion",
                    &["describe"],
                    &fixture("companion-describe.json"),
                ),
            )
            .on(
                "loom-companion",
                &["list"],
                result("loom-companion", &["list"], &fixture("companion-list.json")),
            )
            .on(
                "loom-companion",
                &["--dry-run", "call", "parking", "park"],
                result(
                    "loom-companion",
                    &["--dry-run", "call", "parking", "park"],
                    &fixture("companion-run-dry-run.json"),
                ),
            )
    }

    #[test]
    fn command_mapping_is_exact_and_dry_run_is_default() {
        let runner = reference_runner();
        assert_eq!(display_profiles(&runner).unwrap(), vec!["desk", "mobile"]);
        display_preview(&runner, "desk").unwrap();
        display_apply(&runner, "desk").unwrap();
        display_restore_preview(&runner).unwrap();
        display_confirm(&runner).unwrap();
        session_explain(&runner, "work").unwrap();
        session_activate(&runner, "work").unwrap();
        wallpaper_preview(&runner).unwrap();
        audio_apply_preview(&runner).unwrap();
        audio_set_default(&runner, "alsa_output.speakers").unwrap();
        companion_run(&runner, "parking", "park", None, true).unwrap();
        let calls = runner.calls();
        for expected in [
            "loom-monitor --json list",
            "loom-monitor --json apply desk --dry-run",
            "loom-monitor --json apply desk",
            "loom-monitor --json restore --dry-run",
            "loom-monitor --json confirm",
            "loom-session explain work",
            "loom-session restore work",
            "loom-wallpaper apply --dry-run",
            "loom-audio apply --dry-run",
            "loom-audio default alsa_output.speakers",
            "loom-companion --dry-run call parking park",
        ] {
            assert!(
                calls.iter().any(|call| call == expected),
                "missing {expected}"
            );
        }
    }

    #[test]
    fn parses_monitor_profiles_and_reports() {
        let runner = reference_runner();
        let profile = display_profile(&runner, "desk").unwrap();
        assert_eq!(profile.name, "desk");
        assert_eq!(profile.outputs, vec!["DP-1", "eDP-1"]);
        assert_eq!(profile.mirrors["eDP-1"].as_deref(), Some("DP-1"));
        assert_eq!(profile.mirrors["DP-1"], None);
        let preview = display_preview(&runner, "desk").unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.status, "planned");
        assert_eq!(preview.actions.len(), 2);
        assert!(preview.actions[0].starts_with("eDP-1: "));
        assert_eq!(preview.resolved.len(), 2);
        let applied = display_apply(&runner, "desk").unwrap();
        assert!(!applied.dry_run);
        assert_eq!(applied.status, "applied");
    }

    #[test]
    fn parses_session_contexts_and_outcomes() {
        let runner = reference_runner();
        assert_eq!(session_contexts(&runner).unwrap(), vec!["home", "work"]);
        let context = session_context(&runner, "work").unwrap();
        assert_eq!((context.workspaces, context.windows), (2, 1));
        assert_eq!(context.outputs, vec!["DP-1"]);
        assert_eq!(context.commands, 1);
        assert_eq!(context.profiles, 1);
        assert_eq!(context.hooks, 1);
        assert_eq!(context.template.as_deref(), Some("Development"));
        let outcome = session_explain(&runner, "work").unwrap();
        assert!(outcome.dry_run);
        assert!(outcome.ok);
        assert_eq!(outcome.applied, 2);
    }

    #[test]
    fn parses_wallpaper_status_and_plan() {
        let runner = reference_runner();
        let status = wallpaper_status(&runner).unwrap();
        assert!(status.enabled);
        assert_eq!(status.fallback.as_deref(), Some("#101014"));
        assert_eq!(
            status.session_scenes,
            vec![("game".to_owned(), "night".to_owned())]
        );
        assert_eq!(status.active.as_deref(), Some("night"));
        assert_eq!(status.backend, "auto");
        assert!(status.native_available);
        assert_eq!(status.scenes.len(), 2);
        let night = status
            .scenes
            .iter()
            .find(|scene| scene.name == "night")
            .unwrap();
        assert_eq!(night.workspaces, vec!["1"]);
        let plan = wallpaper_preview(&runner).unwrap();
        assert!(plan.dry_run);
        assert_eq!(plan.images.len(), 1);
        assert_eq!(plan.images[0].0, "eDP-1");
        let command = wallpaper_plan(fixture("wallpaper-apply-command-dry-run.json")).unwrap();
        assert_eq!(command.backend, "command");
        assert_eq!(
            command.image.as_deref(),
            Some("/home/user/Pictures/night.png")
        );
    }

    #[test]
    fn wallpaper_disable_and_unset_reach_the_cli() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &["scene", "disable"],
                result(
                    "loom-wallpaper",
                    &["scene", "disable"],
                    &serde_json::json!({ "active": null }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "unset", "night", "1"],
                result(
                    "loom-wallpaper",
                    &["scene", "unset", "night", "1"],
                    &serde_json::json!({ "scene": "night", "workspace": "1", "removed": true }),
                ),
            );
        assert!(
            wallpaper_disable(&runner)
                .unwrap()
                .get("active")
                .unwrap()
                .is_null()
        );
        assert_eq!(
            wallpaper_unset(&runner, "night", "1").unwrap()["removed"],
            true
        );
        assert_eq!(
            runner.calls(),
            vec![
                "loom-wallpaper scene disable",
                "loom-wallpaper scene unset night 1"
            ]
        );
    }

    #[test]
    fn wallpaper_editors_reach_the_cli() {
        let mut runner = ScriptedRunner::new();
        let commands: &[&[&str]] = &[
            &["enable"],
            &["disable"],
            &["fallback", "#101014"],
            &["scene", "fit", "night", "contain"],
            &["scene", "backdrop", "night", "#000000"],
            &["scene", "random", "night", "on"],
            &["scene", "transition", "night", "250", "out"],
            &["scene", "playlist", "night", "add", "/p.png"],
            &["scene", "playlist", "night", "remove", "/p.png"],
            &["scene", "playlist", "night", "interval", "60"],
            &["scene", "playlist", "night", "shuffle", "on"],
            &[
                "scene", "rule", "night", "add", "08:00", "17:00", "/day.png",
            ],
            &["scene", "rule", "night", "remove", "1"],
            &["scene", "session", "game", "none"],
        ];
        for args in commands {
            runner = runner.on(
                "loom-wallpaper",
                args,
                result("loom-wallpaper", args, &serde_json::json!({ "ok": true })),
            );
        }

        wallpaper_set_enabled(&runner, true).unwrap();
        wallpaper_set_enabled(&runner, false).unwrap();
        wallpaper_fallback(&runner, "#101014").unwrap();
        wallpaper_fit(&runner, "night", "contain").unwrap();
        wallpaper_backdrop(&runner, "night", "#000000").unwrap();
        wallpaper_random(&runner, "night", true).unwrap();
        wallpaper_transition(&runner, "night", "250", "out").unwrap();
        wallpaper_playlist_add(&runner, "night", "/p.png").unwrap();
        wallpaper_playlist_remove(&runner, "night", "/p.png").unwrap();
        wallpaper_playlist_interval(&runner, "night", "60").unwrap();
        wallpaper_playlist_shuffle(&runner, "night", true).unwrap();
        wallpaper_rule_add(&runner, "night", "08:00", "17:00", "/day.png").unwrap();
        wallpaper_rule_remove(&runner, "night", "1").unwrap();
        wallpaper_unbind_session(&runner, "game").unwrap();

        assert_eq!(
            runner.calls(),
            vec![
                "loom-wallpaper enable",
                "loom-wallpaper disable",
                "loom-wallpaper fallback #101014",
                "loom-wallpaper scene fit night contain",
                "loom-wallpaper scene backdrop night #000000",
                "loom-wallpaper scene random night on",
                "loom-wallpaper scene transition night 250 out",
                "loom-wallpaper scene playlist night add /p.png",
                "loom-wallpaper scene playlist night remove /p.png",
                "loom-wallpaper scene playlist night interval 60",
                "loom-wallpaper scene playlist night shuffle on",
                "loom-wallpaper scene rule night add 08:00 17:00 /day.png",
                "loom-wallpaper scene rule night remove 1",
                "loom-wallpaper scene session game none",
            ]
        );
    }

    #[test]
    fn wallpaper_targets_read_images_and_playlists_per_key() {
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &["scene", "show", "night"],
            result(
                "loom-wallpaper",
                &["scene", "show", "night"],
                &fixture("wallpaper-scene-show.json"),
            ),
        );

        let targets = wallpaper_targets(&runner, "night").unwrap();
        let keys: Vec<&str> = targets.iter().map(|target| target.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "default",
                "output:DP-1",
                "output:DP-1/workspace:2",
                "workspace:1"
            ]
        );
        let target = |key: &str| targets.iter().find(|target| target.key == key).unwrap();
        assert_eq!(
            target("default").image.as_deref(),
            Some("/home/user/Pictures/default.png")
        );
        assert_eq!(
            target("default").playlist,
            Some(WallpaperPlaylist {
                images: vec!["/home/user/Pictures/legacy.png".to_owned()],
                interval_secs: 1,
                shuffle: false,
            })
        );
        assert!(
            target("default").playlist_shared,
            "the legacy fallback must be marked shared"
        );
        assert!(
            !target("workspace:1").playlist_shared,
            "a stored playlist is not shared"
        );
        assert_eq!(
            target("workspace:1").image.as_deref(),
            Some("/home/user/Pictures/one.png")
        );
        assert_eq!(
            target("workspace:1").playlist,
            Some(WallpaperPlaylist {
                images: vec![
                    "/home/user/Pictures/a.png".to_owned(),
                    "/home/user/Pictures/b.png".to_owned(),
                ],
                interval_secs: 30,
                shuffle: true,
            })
        );
        assert_eq!(
            target("output:DP-1").playlist,
            Some(WallpaperPlaylist {
                images: vec!["/home/user/Pictures/c.png".to_owned()],
                interval_secs: 1,
                shuffle: false,
            })
        );
        assert_eq!(target("output:DP-1/workspace:2").playlist, None);
    }

    #[test]
    fn wallpaper_targets_reject_a_playlist_that_is_not_an_object() {
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &["scene", "show", "night"],
            result(
                "loom-wallpaper",
                &["scene", "show", "night"],
                &serde_json::json!({
                    "default": "/home/user/Pictures/default.png",
                    "playlists": { "workspace:1": "oops" },
                }),
            ),
        );

        let err = wallpaper_targets(&runner, "night").unwrap_err();
        assert!(err.to_string().contains("JSON object"), "{err}");
    }

    #[test]
    fn wallpaper_targets_prefer_the_default_playlist_over_the_legacy_one() {
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &["scene", "show", "night"],
            result(
                "loom-wallpaper",
                &["scene", "show", "night"],
                &serde_json::json!({
                    "default": "/home/user/Pictures/default.png",
                    "playlist": {
                        "images": ["/home/user/Pictures/legacy.png"],
                        "interval_secs": 5,
                        "shuffle": false,
                    },
                    "playlists": {
                        "default": {
                            "images": ["/home/user/Pictures/target.png"],
                            "interval_secs": 10,
                            "shuffle": true,
                        },
                    },
                }),
            ),
        );

        let targets = wallpaper_targets(&runner, "night").unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(
            targets[0].playlist,
            Some(WallpaperPlaylist {
                images: vec!["/home/user/Pictures/target.png".to_owned()],
                interval_secs: 10,
                shuffle: true,
            })
        );
        assert!(
            !targets[0].playlist_shared,
            "a stored playlist must win over the legacy one"
        );
    }

    #[test]
    fn wallpaper_target_editors_reach_the_cli() {
        let playlist = serde_json::json!({
            "scene": "night",
            "target": "workspace:1",
            "playlist": { "images": ["/p.png"], "interval_secs": 60, "shuffle": false },
        });
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &["scene", "set", "night", "workspace:1", "/p.png"],
                result(
                    "loom-wallpaper",
                    &["scene", "set", "night", "workspace:1", "/p.png"],
                    &serde_json::json!({
                        "scene": "night",
                        "workspace": "workspace:1",
                        "image": "/p.png",
                    }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "unset", "night", "workspace:1"],
                result(
                    "loom-wallpaper",
                    &["scene", "unset", "night", "workspace:1"],
                    &serde_json::json!({
                        "scene": "night",
                        "workspace": "workspace:1",
                        "removed": true,
                    }),
                ),
            )
            .on(
                "loom-wallpaper",
                &[
                    "scene",
                    "playlist",
                    "night",
                    "--for",
                    "workspace:1",
                    "add",
                    "/p.png",
                ],
                result(
                    "loom-wallpaper",
                    &[
                        "scene",
                        "playlist",
                        "night",
                        "--for",
                        "workspace:1",
                        "add",
                        "/p.png",
                    ],
                    &playlist,
                ),
            )
            .on(
                "loom-wallpaper",
                &[
                    "scene",
                    "playlist",
                    "night",
                    "--for",
                    "workspace:1",
                    "interval",
                    "60",
                ],
                result(
                    "loom-wallpaper",
                    &[
                        "scene",
                        "playlist",
                        "night",
                        "--for",
                        "workspace:1",
                        "interval",
                        "60",
                    ],
                    &playlist,
                ),
            )
            .on(
                "loom-wallpaper",
                &[
                    "scene",
                    "playlist",
                    "night",
                    "--for",
                    "workspace:1",
                    "move",
                    "2",
                    "1",
                ],
                result(
                    "loom-wallpaper",
                    &[
                        "scene",
                        "playlist",
                        "night",
                        "--for",
                        "workspace:1",
                        "move",
                        "2",
                        "1",
                    ],
                    &playlist,
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "playlist", "night", "--for", "workspace:1", "list"],
                result(
                    "loom-wallpaper",
                    &["scene", "playlist", "night", "--for", "workspace:1", "list"],
                    &serde_json::json!({
                        "scene": "night",
                        "target": "workspace:1",
                        "playlist": null,
                    }),
                ),
            )
            .on(
                "loom-wallpaper",
                &[
                    "scene",
                    "playlist",
                    "night",
                    "--for",
                    "workspace:1",
                    "clear",
                ],
                result(
                    "loom-wallpaper",
                    &[
                        "scene",
                        "playlist",
                        "night",
                        "--for",
                        "workspace:1",
                        "clear",
                    ],
                    &serde_json::json!({
                        "scene": "night",
                        "target": "workspace:1",
                        "cleared": true,
                    }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "playlist", "night", "clear"],
                result(
                    "loom-wallpaper",
                    &["scene", "playlist", "night", "clear"],
                    &serde_json::json!({
                        "scene": "night",
                        "target": null,
                        "cleared": true,
                    }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "playlist", "night", "move", "2", "1"],
                result(
                    "loom-wallpaper",
                    &["scene", "playlist", "night", "move", "2", "1"],
                    &playlist,
                ),
            );

        assert_eq!(
            wallpaper_set_target_image(&runner, "night", "workspace:1", "/p.png").unwrap()["image"],
            "/p.png"
        );
        assert_eq!(
            wallpaper_clear_target(&runner, "night", "workspace:1").unwrap()["removed"],
            true
        );
        assert_eq!(
            wallpaper_playlist(&runner, "night", "workspace:1", "add", Some("/p.png")).unwrap()["target"],
            "workspace:1"
        );
        assert_eq!(
            wallpaper_playlist(&runner, "night", "workspace:1", "interval", Some("60")).unwrap()["playlist"]
                ["interval_secs"],
            60
        );
        assert_eq!(
            wallpaper_playlist_move(&runner, "night", "workspace:1", 2, 1).unwrap()["target"],
            "workspace:1"
        );
        assert!(
            wallpaper_playlist(&runner, "night", "workspace:1", "list", None)
                .unwrap()
                .get("playlist")
                .unwrap()
                .is_null()
        );
        assert_eq!(
            wallpaper_playlist_clear(&runner, "night", Some("workspace:1")).unwrap()["cleared"],
            true
        );
        assert_eq!(
            wallpaper_playlist_clear(&runner, "night", None).unwrap()["cleared"],
            true
        );
        assert_eq!(
            wallpaper_playlist_legacy_move(&runner, "night", 2, 1).unwrap()["target"],
            "workspace:1"
        );
        assert_eq!(
            runner.calls(),
            vec![
                "loom-wallpaper scene set night workspace:1 /p.png",
                "loom-wallpaper scene unset night workspace:1",
                "loom-wallpaper scene playlist night --for workspace:1 add /p.png",
                "loom-wallpaper scene playlist night --for workspace:1 interval 60",
                "loom-wallpaper scene playlist night --for workspace:1 move 2 1",
                "loom-wallpaper scene playlist night --for workspace:1 list",
                "loom-wallpaper scene playlist night --for workspace:1 clear",
                "loom-wallpaper scene playlist night clear",
                "loom-wallpaper scene playlist night move 2 1",
            ]
        );
    }

    #[test]
    fn wallpaper_target_editors_report_cli_errors() {
        let args = ["scene", "set", "night", "workspace:1", "/p.png"];
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &args,
            CommandResult::output("loom-wallpaper", args, 1, "", "scene `night` is invalid"),
        );
        let err =
            wallpaper_set_target_image(&runner, "night", "workspace:1", "/p.png").unwrap_err();
        assert_eq!(err.tool, "loom-wallpaper");
        assert!(err.message.contains("scene `night` is invalid"));
    }

    #[test]
    fn target_keys_parse_classify_and_keep_legacy_keys() {
        let shared = TargetKey::parse("default").unwrap();
        assert_eq!(shared, TargetKey::Shared);
        assert_eq!(shared.canonical(), "default");
        assert_eq!(shared.store_key(), "default");
        assert_eq!((shared.workspace(), shared.output()), (None, None));

        let workspace = TargetKey::parse("workspace:1").unwrap();
        assert_eq!(workspace, TargetKey::Workspace("1".to_owned()));
        assert_eq!(workspace.canonical(), "workspace:1");
        assert_eq!(workspace.store_key(), "workspace:1");
        assert_eq!(
            (workspace.workspace(), workspace.output()),
            (Some("1"), None)
        );

        let output = TargetKey::parse("output:DP-1").unwrap();
        assert_eq!(output, TargetKey::Output("DP-1".to_owned()));
        assert_eq!((output.workspace(), output.output()), (None, Some("DP-1")));

        let combined = TargetKey::parse("output:DP-1/workspace:2").unwrap();
        assert_eq!(
            combined,
            TargetKey::OutputWorkspace {
                output: "DP-1".to_owned(),
                workspace: "2".to_owned(),
            }
        );
        assert_eq!(
            (combined.workspace(), combined.output()),
            (Some("2"), Some("DP-1"))
        );

        // A bare key is a legacy workspace key: it displays as a workspace
        // but writes the exact stored key.
        let legacy = TargetKey::parse("1").unwrap();
        assert_eq!(legacy, TargetKey::LegacyWorkspace("1".to_owned()));
        assert_eq!(legacy.canonical(), "workspace:1");
        assert_eq!(legacy.store_key(), "1");
        assert_eq!(legacy.workspace(), Some("1"));
    }

    #[test]
    fn malformed_target_keys_are_rejected() {
        for key in [
            "",
            "workspace:",
            "output:",
            "output:/workspace:2",
            "output:DP-1/workspace:",
            "output:DP-1/oops",
            "output:DP-1/",
            "foo:bar",
        ] {
            let err = TargetKey::parse(key).unwrap_err();
            assert_eq!(err.key, key);
            assert!(err.to_string().contains("invalid target key"), "{err}");
        }
        // A workspace name may contain the separator characters.
        assert_eq!(
            TargetKey::parse("workspace:a:b/c").unwrap(),
            TargetKey::Workspace("a:b/c".to_owned())
        );
    }

    #[test]
    fn wallpaper_targets_flag_malformed_stored_keys() {
        let args = ["scene", "show", "night"];
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &args,
            result(
                "loom-wallpaper",
                &args,
                &serde_json::json!({
                    "wallpapers": {
                        "output:": "/bad-output.png",
                        "output:DP-1/workspace:": "/bad-workspace.png",
                        "output:DP-1/workspace:2": "/good.png",
                    },
                }),
            ),
        );

        let targets = wallpaper_targets(&runner, "night").unwrap();
        let target = |key: &str| targets.iter().find(|target| target.key == key).unwrap();
        assert!(target("output:").problem.is_some());
        assert!(target("output:DP-1/workspace:").problem.is_some());
        assert_eq!(target("output:DP-1/workspace:2").problem, None);
        // The image stored under a malformed key is still shown.
        assert_eq!(target("output:").image.as_deref(), Some("/bad-output.png"));
    }

    #[test]
    fn malformed_targets_are_never_written() {
        let runner = ScriptedRunner::new();
        for err in [
            wallpaper_set(&runner, "night", "output:", Path::new("/p.png")).unwrap_err(),
            wallpaper_set_target_image(&runner, "night", "output:/workspace:1", "/p.png")
                .unwrap_err(),
            wallpaper_clear_target(&runner, "night", "workspace:").unwrap_err(),
            wallpaper_playlist(&runner, "night", "output:DP-1/oops", "list", None).unwrap_err(),
            wallpaper_playlist_move(&runner, "night", "foo:bar", 1, 2).unwrap_err(),
        ] {
            assert!(err.to_string().contains("invalid target key"), "{err}");
        }
        assert!(
            runner.calls().is_empty(),
            "an invalid key reached the CLI: {:?}",
            runner.calls()
        );
    }

    #[test]
    fn a_legacy_bare_target_still_writes_the_bare_key() {
        let args = ["scene", "set", "night", "1", "/p.png"];
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &args,
            result(
                "loom-wallpaper",
                &args,
                &serde_json::json!({ "scene": "night", "workspace": "1" }),
            ),
        );
        wallpaper_set_target_image(&runner, "night", "1", "/p.png").unwrap();
        assert_eq!(runner.calls(), ["loom-wallpaper scene set night 1 /p.png"]);
    }

    #[test]
    fn wallpaper_scene_actions_reach_the_cli() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &["scene", "create", "night"],
                result(
                    "loom-wallpaper",
                    &["scene", "create", "night"],
                    &serde_json::json!({ "created": "night" }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "rename", "night", "evening"],
                result(
                    "loom-wallpaper",
                    &["scene", "rename", "night", "evening"],
                    &serde_json::json!({ "renamed": { "from": "night", "to": "evening" } }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "duplicate", "evening", "copy"],
                result(
                    "loom-wallpaper",
                    &["scene", "duplicate", "evening", "copy"],
                    &serde_json::json!({ "duplicated": { "from": "evening", "to": "copy" } }),
                ),
            );

        assert_eq!(
            wallpaper_scene_create(&runner, "night").unwrap()["created"],
            "night"
        );
        assert_eq!(
            wallpaper_scene_rename(&runner, "night", "evening").unwrap()["renamed"]["to"],
            "evening"
        );
        assert_eq!(
            wallpaper_scene_duplicate(&runner, "evening", "copy").unwrap()["duplicated"]["to"],
            "copy"
        );
        assert_eq!(
            runner.calls(),
            vec![
                "loom-wallpaper scene create night",
                "loom-wallpaper scene rename night evening",
                "loom-wallpaper scene duplicate evening copy",
            ]
        );
    }

    #[test]
    fn wallpaper_scene_actions_report_cli_errors() {
        let args = ["scene", "rename", "night", "day"];
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &args,
            CommandResult::output("loom-wallpaper", args, 1, "", "scene `day` already exists"),
        );
        let err = wallpaper_scene_rename(&runner, "night", "day").unwrap_err();
        assert_eq!(err.tool, "loom-wallpaper");
        assert!(err.message.contains("scene `day` already exists"));
    }

    #[test]
    fn parses_audio_status_sinks_and_rules() {
        let runner = reference_runner();
        let status = audio_status(&runner).unwrap();
        assert_eq!(status.active_backend.as_deref(), Some("native"));
        assert!(!status.degraded);
        assert_eq!(status.rules, 1);
        let sinks = audio_sinks(&runner).unwrap();
        assert_eq!(sinks.default.as_deref(), Some("alsa_output.speakers"));
        assert_eq!(sinks.sinks.len(), 2);
        assert_eq!(sinks.sinks[0].volume, Some(1.0));
        assert_eq!(sinks.sinks[1].mute, Some(true));
        let rules = audio_rules(&runner).unwrap();
        assert_eq!(rules[0].app, "firefox");
        assert_eq!(rules[0].sink, "alsa_output.speakers");
    }

    #[test]
    fn reads_audio_devices_with_volume_and_mute() {
        let runner = reference_runner();
        let devices = audio_devices(&runner).unwrap();
        assert_eq!(devices.backend, "native");
        assert_eq!(
            devices.default_sink.as_deref(),
            Some("alsa_output.speakers")
        );
        assert_eq!(
            devices.default_source.as_deref(),
            Some("alsa_input.usb-mic")
        );
        assert_eq!(devices.sinks.len(), 2);
        assert_eq!(devices.sinks[1].volume, Some(0.5));
        assert_eq!(devices.sinks[1].mute, Some(true));
        assert_eq!(devices.sources.len(), 1);
        assert_eq!(devices.sources[0].volume, Some(0.5));
        assert_eq!(devices.sources[0].mute, Some(false));
    }

    #[test]
    fn mixer_commands_map_to_volume_and_mute_with_preview() {
        let runner = reference_runner();
        let volume = audio_set_volume(
            &runner,
            AudioDeviceKind::Sink,
            "alsa_output.speakers",
            0.5,
            true,
        )
        .unwrap();
        assert_eq!(volume["data"]["volume"], 0.5);
        assert_eq!(volume["data"]["kind"], "sink");

        let mute = audio_set_mute(
            &runner,
            AudioDeviceKind::Source,
            "alsa_input.usb-mic",
            true,
            true,
        )
        .unwrap();
        assert_eq!(mute["data"]["mute"], true);
        assert_eq!(mute["data"]["kind"], "source");

        let calls = runner.calls();
        assert!(
            calls
                .iter()
                .any(|call| call == "loom-audio volume sink alsa_output.speakers 0.5 --dry-run")
        );
        assert!(
            calls
                .iter()
                .any(|call| call == "loom-audio mute source alsa_input.usb-mic on --dry-run")
        );
    }

    #[test]
    fn audio_slider_values_map_to_rounded_command_arguments() {
        let runner = ScriptedRunner::new();
        let _ = audio_set_volume(&runner, AudioDeviceKind::Sink, "dev", 0.7564, true);
        let _ = audio_set_volume(&runner, AudioDeviceKind::Sink, "dev", 1.4, true);
        let calls = runner.calls();
        assert_eq!(calls[0], "loom-audio volume sink dev 0.756 --dry-run");
        assert_eq!(calls[1], "loom-audio volume sink dev 1 --dry-run");
    }

    #[test]
    fn reads_positions_and_maps_arrangement_commands() {
        let runner = reference_runner();
        let arrangement = display_positions(&runner).unwrap();
        assert_eq!(arrangement.displays.len(), 2);
        assert_eq!(arrangement.get("DP-1").unwrap().x, 2560);
        assert_eq!(arrangement.get("eDP-1").unwrap().width, 1280);

        let preview = display_arrange_preview(&runner, ARRANGE_PLAN).unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.status, "planned");
        let applied = display_arrange(&runner, ARRANGE_PLAN).unwrap();
        assert!(!applied.dry_run);
        assert_eq!(applied.status, "applied");

        let calls = runner.calls();
        assert!(
            calls.iter().any(|call| call
                == &format!("loom-monitor --json arrange --plan {ARRANGE_PLAN} --dry-run"))
        );
        assert!(
            calls
                .iter()
                .any(|call| call == &format!("loom-monitor --json arrange --plan {ARRANGE_PLAN}"))
        );
    }

    #[test]
    fn parses_sidepanels_config_v2_and_v1() {
        let path = Path::new("/tmp/panels.json");
        let v2 = parse_sidepanels(path, &fixture("sidepanels-config.json")).unwrap();
        assert_eq!(v2.version, 2);
        assert_eq!(v2.panels.len(), 2);
        assert_eq!(v2.outputs, vec!["DP-1"]);
        assert_eq!(v2.panels[0].side, "left");
        assert_eq!(v2.panels[0].rows, 2);
        let v1 =
            parse_sidepanels(path, &json!({"title": "OLD", "rows": [{"label": "Clock"}]})).unwrap();
        assert_eq!(v1.version, 1);
        assert_eq!(v1.panels[0].title, "OLD");
    }

    #[test]
    fn reads_sidepanels_full_config() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json");
        let Some(view) = read_sidepanels_full(&path).unwrap() else {
            panic!("fixture exists, so the view must be Some");
        };
        assert_eq!(view.version, 2);
        assert!(view.enabled);
        assert_eq!(view.active_profile.as_deref(), Some("compact"));

        assert_eq!(view.outputs.len(), 1);
        let overrides = view.outputs.get("DP-1").unwrap();
        assert_eq!(overrides.side.as_deref(), Some("right"));
        assert_eq!(overrides.width, Some(300));
        assert_eq!(overrides.margin, Some(4));
        assert_eq!(overrides.padding, Some(10));
        assert_eq!(overrides.row_height, Some(28));
        assert_eq!(overrides.title.as_deref(), Some("DP-1 PANEL"));
        assert_eq!(overrides.theme, json!({"fg": "#ff0000"}));

        assert_eq!(view.panels.len(), 2);
        let first = &view.panels[0];
        assert_eq!(first.output, None);
        assert_eq!(first.side, "left");
        assert_eq!(first.width, 260);
        assert_eq!(first.margin, 8);
        assert_eq!(first.padding, 12);
        assert_eq!(first.row_height, 34);
        assert_eq!(first.title, "LOOM");
        assert_eq!(first.height, None);
        assert!(!first.auto_hide);
        assert_eq!(first.reveal, 6);
        assert!(!first.floating);
        assert_eq!(first.theme, Value::Null);
        assert_eq!(
            first.rows,
            vec![json!({"label": "Workspaces"}), json!({"separator": true})]
        );

        let second = &view.panels[1];
        assert_eq!(second.output.as_deref(), Some("HDMI-1"));
        assert_eq!(second.side, "bottom");
        assert_eq!(second.width, 480);
        assert_eq!(second.margin, 0);
        assert_eq!(second.padding, 6);
        assert_eq!(second.row_height, 24);
        assert_eq!(second.title, "BAR");
        assert_eq!(second.height, Some(48));
        assert!(second.auto_hide);
        assert_eq!(second.reveal, 4);
        assert!(second.floating);
        assert_eq!(second.theme, json!({"bg": "#000000", "opacity": 0.8}));
        assert_eq!(
            second.rows,
            vec![json!({
                "label": "Clock",
                "module": {"kind": "datetime", "interval_secs": 1}
            })]
        );

        assert_eq!(view.profiles.len(), 1);
        let profile = &view.profiles["compact"];
        assert_eq!(profile.len(), 1);
        assert_eq!(profile[0].side, "right");
        assert_eq!(profile[0].width, 200);
        assert_eq!(profile[0].title, "COMPACT");
        assert_eq!(profile[0].rows, vec![json!({"label": "Volume"})]);

        assert_eq!(view.rules.len(), 1);
        let rule = &view.rules[0];
        assert_eq!(rule.app, "firefox*");
        assert_eq!(rule.workspace.as_deref(), Some("web"));
        assert_eq!(rule.show, vec!["Workspaces", "#2"]);
        assert_eq!(rule.hide, vec!["Clock"]);
        assert_eq!(rule.order, vec!["#2", "Workspaces"]);
    }

    #[test]
    fn sidepanels_full_missing_file_is_none() {
        let path = std::env::temp_dir().join(format!(
            "loom-settings-missing-sidepanels-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_sidepanels_full(&path).unwrap(), None);
    }

    #[test]
    fn sidepanels_full_rejects_wrong_typed_fields() {
        let dir = temp_dir("sidepanels-full-types");
        let path = dir.join("config.json");

        for (config, field) in [
            (r#"{"panels": [{"width": "wide"}]}"#, "width"),
            (r#"{"panels": [{"rows": {}}]}"#, "rows"),
            (r#"{"panels": [{"height": -1}]}"#, "height"),
            (r#"{"version": "2"}"#, "version"),
            (r#"{"enabled": "yes"}"#, "enabled"),
            (r#"{"outputs": {"DP-1": {"width": 1.5}}}"#, "width"),
            (r#"{"rules": [{"app": 7}]}"#, "app"),
        ] {
            std::fs::write(&path, config).unwrap();
            let error = read_sidepanels_full(&path).unwrap_err();
            assert_eq!(error.tool, "loom-sidepanels");
            assert!(
                error.message.contains(field),
                "{config}: expected `{field}` in {}",
                error.message
            );
        }
    }

    #[test]
    fn sidepanels_full_malformed_file_is_an_error() {
        let dir = temp_dir("sidepanels-full");
        let path = dir.join("config.json");

        std::fs::write(&path, b"{ not json").unwrap();
        let error = read_sidepanels_full(&path).unwrap_err();
        assert_eq!(error.tool, "loom-sidepanels");
        assert!(error.message.contains("cannot parse"));

        std::fs::write(&path, br#"{"panels": {"not": "an array"}}"#).unwrap();
        let error = read_sidepanels_full(&path).unwrap_err();
        assert!(error.message.contains("panels"));

        std::fs::write(&path, br#"{"panels": [42]}"#).unwrap();
        let error = read_sidepanels_full(&path).unwrap_err();
        assert!(error.message.contains("panel"));

        std::fs::write(&path, br#"[]"#).unwrap();
        let error = read_sidepanels_full(&path).unwrap_err();
        assert!(error.message.contains("JSON object"));
    }

    #[test]
    fn sidepanels_full_reads_v1_legacy_panel() {
        let dir = temp_dir("sidepanels-full-v1");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            br#"{"title": "OLD", "rows": [{"label": "Clock"}], "width": 200}"#,
        )
        .unwrap();
        let Some(view) = read_sidepanels_full(&path).unwrap() else {
            panic!("v1 file exists, so the view must be Some");
        };
        assert_eq!(view.version, 1);
        assert!(view.enabled);
        assert_eq!(view.panels.len(), 1);
        assert_eq!(view.panels[0].title, "OLD");
        assert_eq!(view.panels[0].width, 200);
        assert_eq!(view.panels[0].rows, vec![json!({"label": "Clock"})]);
        assert!(view.outputs.is_empty());
        assert!(view.profiles.is_empty());
        assert!(view.rules.is_empty());
    }

    #[test]
    fn sidepanels_panel_writer_edits_scalars_and_keeps_unknown_fields() {
        let dir = temp_dir("sidepanels-panel-writer");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{
  "version": 2,
  "enabled": true,
  "future_top": {"kept": true},
  "panels": [
    {
      "side": "left",
      "title": "LOOM",
      "future_panel": "kept",
      "rows": [{"label": "Clock", "module": {"kind": "datetime"}}]
    },
    {"side": "bottom", "width": 480}
  ]
}"#,
        )
        .unwrap();

        set_panel_field(&path, 0, "auto_hide", "true").unwrap();
        set_panel_field(&path, 0, "width", "320").unwrap();
        set_panel_field(&path, 0, "title", "BAR").unwrap();
        set_panel_field(&path, 0, "side", "right").unwrap();
        set_panel_field(&path, 0, "output", "HDMI-1").unwrap();
        set_panel_field(&path, 0, "height", "48").unwrap();

        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["future_top"]["kept"], true);
        let panel = &value["panels"][0];
        assert_eq!(panel["auto_hide"], true);
        assert_eq!(panel["width"], 320);
        assert_eq!(panel["title"], "BAR");
        assert_eq!(panel["side"], "right");
        assert_eq!(panel["output"], "HDMI-1");
        assert_eq!(panel["height"], 48);
        assert_eq!(panel["future_panel"], "kept");
        assert_eq!(panel["rows"][0]["module"]["kind"], "datetime");
        assert_eq!(value["panels"][1]["width"], 480);

        // Clearing an optional field removes the key, which the app reads as
        // `None` (every output / automatic height).
        set_panel_field(&path, 0, "output", "  ").unwrap();
        set_panel_field(&path, 0, "height", "").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["panels"][0].get("output").is_none());
        assert!(value["panels"][0].get("height").is_none());

        let view = read_sidepanels_full(&path).unwrap().unwrap();
        assert!(view.panels[0].auto_hide);
        assert_eq!(view.panels[0].width, 320);
        assert_eq!(view.panels[0].title, "BAR");
        assert_eq!(view.panels[0].side, "right");
        assert_eq!(view.panels[0].output, None);
        assert_eq!(view.panels[0].height, None);

        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .count();
        assert!(backups > 0, "edits must leave a timestamped backup");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_panel_writer_rejects_unknown_fields_and_invalid_values() {
        let dir = temp_dir("sidepanels-panel-writer-errors");
        let path = dir.join("config.json");
        let original = r#"{"version":2,"panels":[{"side":"left"}]}"#;
        std::fs::write(&path, original).unwrap();

        for (field, value) in [
            ("bogus", "1"),
            ("width", "wide"),
            ("auto_hide", "maybe"),
            ("side", "middle"),
        ] {
            let error = set_panel_field(&path, 0, field, value).unwrap_err();
            assert_eq!(error.tool, "loom-sidepanels");
            assert!(error.message.contains(field), "{field}: {}", error.message);
        }
        let error = set_panel_field(&path, 9, "width", "1").unwrap_err();
        assert!(error.message.contains("out of range"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // A missing file is reported like the other sidepanels writers.
        let missing = dir.join("missing.json");
        let error = set_panel_field(&missing, 0, "width", "1").unwrap_err();
        assert!(error.message.contains("--init"), "{}", error.message);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_panel_writer_adds_removes_and_moves_panels() {
        let dir = temp_dir("sidepanels-panel-writer-list");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"version":2,"future_top":1,"panels":[{"side":"left","title":"A"},{"side":"right","title":"B"}]}"#,
        )
        .unwrap();

        let index = add_panel(&validator(), &path).unwrap();
        assert_eq!(index, 2);
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["future_top"], 1);
        assert_eq!(value["panels"].as_array().unwrap().len(), 3);
        assert_eq!(value["panels"][2]["side"], "left");
        assert_eq!(value["panels"][2]["width"], 260);
        assert_eq!(value["panels"][2]["title"], "LOOM");

        remove_panel(&validator(), &path, 1).unwrap();
        move_panel(&validator(), &path, 1, 0).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["panels"].as_array().unwrap().len(), 2);
        assert_eq!(value["panels"][0]["title"], "LOOM");
        assert_eq!(value["panels"][1]["title"], "A");

        assert!(remove_panel(&validator(), &path, 5).is_err());
        assert!(move_panel(&validator(), &path, 0, 5).is_err());
        assert!(move_panel(&validator(), &path, 5, 0).is_err());

        // A v1 bare panel is wrapped before the list is edited.
        let v1 = dir.join("v1.json");
        std::fs::write(&v1, r#"{"side":"top","title":"OLD","rows":[]}"#).unwrap();
        assert_eq!(add_panel(&validator(), &v1).unwrap(), 1);
        let value: Value = serde_json::from_slice(&std::fs::read(&v1).unwrap()).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(value["panels"][0]["title"], "OLD");
        assert_eq!(value["panels"][0]["side"], "top");
        assert_eq!(value["panels"].as_array().unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn added_panel_uses_the_shared_panel_defaults() {
        let dir = temp_dir("sidepanels-shared-default");
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"version":2,"panels":[]}"#).unwrap();
        add_panel(&validator(), &path).unwrap();

        let shared = loom_state::PANEL_DEFAULTS;
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let panel = &value["panels"][0];
        assert_eq!(panel["side"].as_str(), Some(shared.side));
        assert_eq!(panel["width"].as_u64(), Some(shared.width.into()));
        assert_eq!(panel["margin"].as_u64(), Some(shared.margin.into()));
        assert_eq!(panel["padding"].as_u64(), Some(shared.padding.into()));
        assert_eq!(panel["row_height"].as_u64(), Some(shared.row_height.into()));
        assert_eq!(panel["title"].as_str(), Some(shared.title));
        assert_eq!(panel["auto_hide"].as_bool(), Some(shared.auto_hide));
        assert_eq!(panel["reveal"].as_u64(), Some(shared.reveal.into()));
        assert_eq!(panel["floating"].as_bool(), Some(shared.floating));

        // The app-shaped reader accepts the written panel with the same values.
        let view = read_sidepanels_full(&path).unwrap().unwrap();
        let read = &view.panels[0];
        assert_eq!(read.side, shared.side);
        assert_eq!(read.width, shared.width);
        assert_eq!(read.margin, shared.margin);
        assert_eq!(read.padding, shared.padding);
        assert_eq!(read.row_height, shared.row_height);
        assert_eq!(read.title, shared.title);
        assert_eq!(read.auto_hide, shared.auto_hide);
        assert_eq!(read.reveal, shared.reveal);
        assert_eq!(read.floating, shared.floating);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_row_writer_edits_scalars_and_keeps_structured_fields() {
        let dir = temp_dir("sidepanels-row-writer");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{
  "version": 2,
  "future_top": {"kept": true},
  "panels": [
    {
      "side": "left",
      "rows": [
        {
          "label": "Clock",
          "module": {"kind": "clock", "interval_secs": 1},
          "click": {"niri": "focus-workspace-down"},
          "future_row": "kept"
        },
        {"label": "Volume"}
      ]
    },
    {"side": "bottom", "rows": []}
  ]
}"#,
        )
        .unwrap();

        set_row_field(&path, 0, 0, "label", "Time").unwrap();
        set_row_field(&path, 0, 0, "icon", "clock").unwrap();
        set_row_field(&path, 0, 0, "command", "notify-send hi").unwrap();
        set_row_field(&path, 0, 0, "separator", "true").unwrap();
        set_row_field(&path, 0, 0, "workspaces", "web, code").unwrap();
        set_row_field(&path, 0, 0, "apps", r#"["firefox", "kitty*"]"#).unwrap();

        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["future_top"]["kept"], true);
        let row = &value["panels"][0]["rows"][0];
        assert_eq!(row["label"], "Time");
        assert_eq!(row["icon"], "clock");
        assert_eq!(row["command"], "notify-send hi");
        assert_eq!(row["separator"], true);
        assert_eq!(row["workspaces"], json!(["web", "code"]));
        assert_eq!(row["apps"], json!(["firefox", "kitty*"]));
        // Structured and unknown fields survive a scalar edit.
        assert_eq!(row["module"]["kind"], "clock");
        assert_eq!(row["click"]["niri"], "focus-workspace-down");
        assert_eq!(row["future_row"], "kept");
        assert_eq!(value["panels"][0]["rows"][1]["label"], "Volume");
        assert_eq!(value["panels"][1]["rows"], json!([]));

        // Optional scalar fields are removed by an empty value.
        set_row_field(&path, 0, 0, "icon", "  ").unwrap();
        set_row_field(&path, 0, 0, "command", "").unwrap();
        set_row_field(&path, 0, 0, "workspaces", " , ").unwrap();
        set_row_field(&path, 0, 0, "apps", "[]").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let row = &value["panels"][0]["rows"][0];
        assert!(row.get("icon").is_none());
        assert!(row.get("command").is_none());
        assert!(row.get("workspaces").is_none());
        assert!(row.get("apps").is_none());
        assert_eq!(row["module"]["kind"], "clock");

        // The typed view can still read the edited file.
        let view = read_sidepanels_full(&path).unwrap().unwrap();
        assert_eq!(view.panels[0].rows[0]["label"], "Time");
        assert_eq!(view.panels[0].rows[0]["module"]["kind"], "clock");

        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .count();
        assert!(backups > 0, "edits must leave a timestamped backup");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_row_writer_edits_structured_fields_as_raw_json() {
        let dir = temp_dir("sidepanels-row-raw");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"version":2,"panels":[{"rows":[{"label":"Clock"}]}]}"#,
        )
        .unwrap();

        set_row_raw(
            &path,
            0,
            0,
            "module",
            r#"{"kind":"clock","interval_secs":5}"#,
        )
        .unwrap();
        set_row_raw(&path, 0, 0, "click", r#"{"niri":"focus-workspace-down"}"#).unwrap();
        set_row_raw(&path, 0, 0, "scroll-up", r#"{"niri":"focus-workspace-up"}"#).unwrap();
        set_row_raw(&path, 0, 0, "scroll_down", r#""wpctl set-volume 5%-""#).unwrap();

        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let row = &value["panels"][0]["rows"][0];
        assert_eq!(row["label"], "Clock");
        assert_eq!(row["module"], json!({"kind": "clock", "interval_secs": 5}));
        assert_eq!(row["click"], json!({"niri": "focus-workspace-down"}));
        assert_eq!(row["scroll_up"], json!({"niri": "focus-workspace-up"}));
        assert_eq!(row["scroll_down"], "wpctl set-volume 5%-");

        // Empty JSON clears the key.
        set_row_raw(&path, 0, 0, "module", "  ").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["panels"][0]["rows"][0].get("module").is_none());

        // Invalid JSON leaves the file untouched.
        let original = std::fs::read_to_string(&path).unwrap();
        let error = set_row_raw(&path, 0, 0, "click", "{not json").unwrap_err();
        assert_eq!(error.tool, "loom-sidepanels");
        assert!(error.message.contains("click"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_row_writer_adds_removes_and_moves_rows() {
        let dir = temp_dir("sidepanels-row-writer-list");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"version":2,"future_top":1,"panels":[{"side":"left","rows":[{"label":"A"},{"label":"B"}]}]}"#,
        )
        .unwrap();

        let index = add_row(
            &validator(),
            &path,
            0,
            &json!({"label": "NEW", "module": {"kind": "clock"}}),
        )
        .unwrap();
        assert_eq!(index, 2);
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["future_top"], 1);
        assert_eq!(value["panels"][0]["rows"].as_array().unwrap().len(), 3);
        assert_eq!(value["panels"][0]["rows"][2]["label"], "NEW");
        assert_eq!(value["panels"][0]["rows"][2]["module"]["kind"], "clock");

        remove_row(&validator(), &path, 0, 1).unwrap();
        move_row(&validator(), &path, 0, 1, 0).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["panels"][0]["rows"].as_array().unwrap().len(), 2);
        assert_eq!(value["panels"][0]["rows"][0]["label"], "NEW");
        assert_eq!(value["panels"][0]["rows"][1]["label"], "A");

        assert!(remove_row(&validator(), &path, 0, 5).is_err());
        assert!(move_row(&validator(), &path, 0, 0, 5).is_err());
        assert!(move_row(&validator(), &path, 0, 5, 0).is_err());
        assert!(add_row(&validator(), &path, 5, &json!({})).is_err());

        // A panel without rows gets an empty list on first add.
        let bare = dir.join("bare.json");
        std::fs::write(&bare, r#"{"version":2,"panels":[{"side":"top"}]}"#).unwrap();
        assert_eq!(
            add_row(&validator(), &bare, 0, &json!({"label": "X"})).unwrap(),
            0
        );

        // A v1 bare panel is wrapped before its rows are edited.
        let v1 = dir.join("v1.json");
        std::fs::write(
            &v1,
            r#"{"side":"top","title":"OLD","rows":[{"label":"Clock"}]}"#,
        )
        .unwrap();
        set_row_field(&v1, 0, 0, "label", "Time").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&v1).unwrap()).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(value["panels"][0]["title"], "OLD");
        assert_eq!(value["panels"][0]["rows"][0]["label"], "Time");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_row_writer_rejects_unknown_fields_and_invalid_values() {
        let dir = temp_dir("sidepanels-row-writer-errors");
        let path = dir.join("config.json");
        let original = r#"{"version":2,"panels":[{"rows":[{"label":"A"}]}]}"#;
        std::fs::write(&path, original).unwrap();

        for (field, value) in [
            ("bogus", "1"),
            ("separator", "maybe"),
            ("workspaces", r#"["ok", 2]"#),
            ("apps", "[not json"),
        ] {
            let error = set_row_field(&path, 0, 0, field, value).unwrap_err();
            assert_eq!(error.tool, "loom-sidepanels");
            assert!(error.message.contains(field), "{field}: {}", error.message);
        }
        // Structured fields are edited as raw JSON, not as scalars.
        let error = set_row_field(&path, 0, 0, "module", "clock").unwrap_err();
        assert!(error.message.contains("set_row_raw"), "{}", error.message);
        let error = set_row_raw(&path, 0, 0, "label", r#""A""#).unwrap_err();
        assert!(error.message.contains("label"), "{}", error.message);
        let error = set_row_field(&path, 0, 9, "label", "A").unwrap_err();
        assert!(error.message.contains("out of range"), "{}", error.message);
        let error = set_row_field(&path, 9, 0, "label", "A").unwrap_err();
        assert!(error.message.contains("out of range"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // A row that is not an object is rejected by add_row before writing.
        let error = add_row(&validator(), &path, 0, &json!("not a row")).unwrap_err();
        assert!(error.message.contains("object"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // A missing file is reported like the other sidepanels writers.
        let missing = dir.join("missing.json");
        let error = set_row_field(&missing, 0, 0, "label", "A").unwrap_err();
        assert!(error.message.contains("--init"), "{}", error.message);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_output_writer_sets_and_removes_overrides() {
        let dir = temp_dir("sidepanels-output-writer");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{
  "version": 2,
  "enabled": true,
  "future_top": {"kept": true},
  "outputs": {
    "DP-1": {"width": 300, "future_override": "kept"},
    "HDMI-1": {"side": "right"}
  },
  "panels": [{"side": "left"}]
}"#,
        )
        .unwrap();

        set_output_override(&path, "DP-1", "side", "bottom").unwrap();
        set_output_override(&path, "DP-1", "width", "420").unwrap();
        set_output_override(&path, "DP-1", "margin", "4").unwrap();
        set_output_override(&path, "DP-1", "padding", "10").unwrap();
        set_output_override(&path, "DP-1", "row_height", "30").unwrap();
        set_output_override(&path, "DP-1", "title", "MAIN").unwrap();
        set_output_override(
            &path,
            "DP-1",
            "theme",
            r##"{"bg": "#000000", "opacity": 0.8}"##,
        )
        .unwrap();

        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["future_top"]["kept"], true);
        let overrides = &value["outputs"]["DP-1"];
        assert_eq!(overrides["side"], "bottom");
        assert_eq!(overrides["width"], 420);
        assert_eq!(overrides["margin"], 4);
        assert_eq!(overrides["padding"], 10);
        assert_eq!(overrides["row_height"], 30);
        assert_eq!(overrides["title"], "MAIN");
        assert_eq!(overrides["theme"], json!({"bg": "#000000", "opacity": 0.8}));
        // Unknown fields and the other outputs survive.
        assert_eq!(overrides["future_override"], "kept");
        assert_eq!(value["outputs"]["HDMI-1"]["side"], "right");

        // Optional fields are removed by an empty value.
        set_output_override(&path, "DP-1", "title", "  ").unwrap();
        set_output_override(&path, "DP-1", "theme", "").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["outputs"]["DP-1"].get("title").is_none());
        assert!(value["outputs"]["DP-1"].get("theme").is_none());

        // The typed view reads the edited file.
        let view = read_sidepanels_full(&path).unwrap().unwrap();
        let overrides = &view.outputs["DP-1"];
        assert_eq!(overrides.side.as_deref(), Some("bottom"));
        assert_eq!(overrides.width, Some(420));
        assert_eq!(overrides.margin, Some(4));
        assert_eq!(overrides.padding, Some(10));
        assert_eq!(overrides.row_height, Some(30));
        assert_eq!(overrides.title, None);

        remove_output_override(&path, "HDMI-1").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["outputs"].get("HDMI-1").is_none());
        assert!(value["outputs"].get("DP-1").is_some());

        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .count();
        assert!(backups > 0, "edits must leave a timestamped backup");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_profile_writer_creates_renames_activates_and_deletes() {
        let dir = temp_dir("sidepanels-profile-writer");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{
  "version": 2,
  "future_top": 1,
  "panels": [{"side": "left", "title": "DEFAULT"}],
  "profiles": {
    "compact": [{"side": "left", "title": "C"}],
    "bar": [{"side": "top", "title": "B"}]
  },
  "active_profile": "compact"
}"#,
        )
        .unwrap();

        create_profile(&validator(), &path, "wide").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["future_top"], 1);
        // The new profile starts from the current default layout.
        assert_eq!(
            value["profiles"]["wide"],
            json!([{"side": "left", "title": "DEFAULT"}])
        );

        // Duplicate names (and blank names) are rejected.
        let error = create_profile(&validator(), &path, "wide").unwrap_err();
        assert_eq!(error.tool, "loom-sidepanels");
        assert!(
            error.message.contains("already exists"),
            "{}",
            error.message
        );
        let error = create_profile(&validator(), &path, "compact").unwrap_err();
        assert!(
            error.message.contains("already exists"),
            "{}",
            error.message
        );
        let error = create_profile(&validator(), &path, "  ").unwrap_err();
        assert!(error.message.contains("name"), "{}", error.message);

        rename_profile(&validator(), &path, "wide", "ultrawide").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["profiles"].get("wide").is_none());
        assert_eq!(value["profiles"]["ultrawide"][0]["title"], "DEFAULT");

        // Renaming onto an existing name or from a missing one is an error.
        let error = rename_profile(&validator(), &path, "ultrawide", "compact").unwrap_err();
        assert!(
            error.message.contains("already exists"),
            "{}",
            error.message
        );
        let error = rename_profile(&validator(), &path, "missing", "other").unwrap_err();
        assert!(
            error.message.contains("does not exist"),
            "{}",
            error.message
        );

        // Renaming the active profile keeps it active under the new name.
        rename_profile(&validator(), &path, "compact", "small").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["active_profile"], "small");
        assert!(value["profiles"].get("compact").is_none());

        activate_profile(&validator(), &path, "bar").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["active_profile"], "bar");
        let error = activate_profile(&validator(), &path, "nope").unwrap_err();
        assert!(
            error.message.contains("does not exist"),
            "{}",
            error.message
        );

        delete_profile(&validator(), &path, "bar").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["profiles"].get("bar").is_none());
        // Deleting the active profile clears the default instead of dangling.
        assert!(value.get("active_profile").is_none());
        let error = delete_profile(&validator(), &path, "bar").unwrap_err();
        assert!(
            error.message.contains("does not exist"),
            "{}",
            error.message
        );

        // A file using the `layouts` alias keeps that key: the app rejects a
        // file that has both `profiles` and `layouts`.
        let alias = dir.join("alias.json");
        std::fs::write(
            &alias,
            r#"{"version":2,"layouts":{"a":[{"side":"left"}]},"panels":[]}"#,
        )
        .unwrap();
        create_profile(&validator(), &alias, "b").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&alias).unwrap()).unwrap();
        assert!(value.get("profiles").is_none());
        assert_eq!(value["layouts"]["b"], json!([]));
        let view = read_sidepanels_full(&alias).unwrap().unwrap();
        assert_eq!(view.profiles.len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_rule_writer_adds_removes_and_sets_fields() {
        let dir = temp_dir("sidepanels-rule-writer");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{
  "version": 2,
  "future_top": true,
  "rules": [
    {"app": "firefox*", "workspace": "web", "show": ["Workspaces"], "hide": [], "order": [], "future_rule": 1}
  ],
  "panels": []
}"#,
        )
        .unwrap();

        let index = add_rule(&validator(), &path).unwrap();
        assert_eq!(index, 1);
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["future_top"], true);
        assert_eq!(value["rules"][1]["app"], "");
        assert_eq!(value["rules"][1]["show"], json!([]));
        assert_eq!(value["rules"][1]["hide"], json!([]));
        assert_eq!(value["rules"][1]["order"], json!([]));

        set_rule_field(&validator(), &path, 1, "app", "kitty").unwrap();
        set_rule_field(&validator(), &path, 1, "workspace", "term").unwrap();
        set_rule_field(&validator(), &path, 1, "show", "Workspaces, #2").unwrap();
        set_rule_field(&validator(), &path, 1, "hide", r#"["Clock", "Volume"]"#).unwrap();
        set_rule_field(&validator(), &path, 1, "order", "Volume, Clock").unwrap();

        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let rule = &value["rules"][1];
        assert_eq!(rule["app"], "kitty");
        assert_eq!(rule["workspace"], "term");
        assert_eq!(rule["show"], json!(["Workspaces", "#2"]));
        assert_eq!(rule["hide"], json!(["Clock", "Volume"]));
        assert_eq!(rule["order"], json!(["Volume", "Clock"]));
        // The other rule and its unknown fields survive.
        assert_eq!(value["rules"][0]["future_rule"], 1);
        assert_eq!(value["rules"][0]["show"], json!(["Workspaces"]));

        // Empty list fields drop the key, which the app reads as empty.
        set_rule_field(&validator(), &path, 1, "workspace", " ").unwrap();
        set_rule_field(&validator(), &path, 1, "show", "").unwrap();
        set_rule_field(&validator(), &path, 1, "hide", "[]").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["rules"][1].get("workspace").is_none());
        assert!(value["rules"][1].get("show").is_none());
        assert!(value["rules"][1].get("hide").is_none());

        // The typed view still reads the edited file.
        let view = read_sidepanels_full(&path).unwrap().unwrap();
        assert_eq!(view.rules.len(), 2);
        assert_eq!(view.rules[1].app, "kitty");
        assert_eq!(view.rules[1].order, vec!["Volume", "Clock"]);

        remove_rule(&validator(), &path, 0).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["rules"].as_array().unwrap().len(), 1);
        assert_eq!(value["rules"][0]["app"], "kitty");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_batch_writers_patch_every_field_in_one_write() {
        let dir = temp_dir("sidepanels-batch-writers");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{
  "version": 2,
  "future_top": 1,
  "panels": [
    {
      "side": "left",
      "width": 260,
      "title": "OLD",
      "future_panel": "kept",
      "rows": [{"label": "Clock", "module": {"kind": "datetime"}, "future_row": true}]
    }
  ],
  "outputs": {"DP-1": {"width": 300, "future_override": 1}},
  "rules": [{"app": "firefox*", "future_rule": "kept"}]
}"#,
        )
        .unwrap();

        apply_panel_fields(
            &validator(),
            &path,
            0,
            &[("title", "BAR"), ("width", "320"), ("auto_hide", "true")],
        )
        .unwrap();
        apply_row_fields(
            &path,
            0,
            0,
            &[
                ("label", "Time"),
                ("module", r#"{"kind": "clock", "interval_secs": 5}"#),
                ("separator", "true"),
            ],
        )
        .unwrap();
        apply_output_override_fields(&path, "DP-1", &[("side", "right"), ("title", "MAIN")])
            .unwrap();
        apply_rule_fields(
            &validator(),
            &path,
            0,
            &[("workspace", "web"), ("show", "Clock,Volume")],
        )
        .unwrap();

        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["future_top"], 1);
        let panel = &value["panels"][0];
        assert_eq!(panel["title"], "BAR");
        assert_eq!(panel["width"], 320);
        assert_eq!(panel["auto_hide"], true);
        assert_eq!(panel["future_panel"], "kept");
        let row = &panel["rows"][0];
        assert_eq!(row["label"], "Time");
        assert_eq!(row["module"], json!({"kind": "clock", "interval_secs": 5}));
        assert_eq!(row["separator"], true);
        assert_eq!(row["future_row"], true);
        assert_eq!(value["outputs"]["DP-1"]["side"], "right");
        assert_eq!(value["outputs"]["DP-1"]["title"], "MAIN");
        assert_eq!(value["outputs"]["DP-1"]["width"], 300);
        assert_eq!(value["outputs"]["DP-1"]["future_override"], 1);
        assert_eq!(value["rules"][0]["app"], "firefox*");
        assert_eq!(value["rules"][0]["workspace"], "web");
        assert_eq!(value["rules"][0]["show"], json!(["Clock", "Volume"]));
        assert_eq!(value["rules"][0]["future_rule"], "kept");

        // The typed view reads the result.
        let view = read_sidepanels_full(&path).unwrap().unwrap();
        assert_eq!(view.panels[0].title, "BAR");
        assert_eq!(view.panels[0].rows[0]["module"]["kind"], "clock");
        assert_eq!(view.rules[0].show, vec!["Clock", "Volume"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_multi_field_save_keeps_the_pre_save_backup() {
        let dir = temp_dir("sidepanels-batch-backup");
        let path = dir.join("config.json");
        let original = r#"{"version":2,"panels":[{"side":"left","width":260,"title":"OLD"}]}"#;
        std::fs::write(&path, original).unwrap();

        apply_panel_fields(
            &validator(),
            &path,
            0,
            &[("title", "NEW"), ("width", "320"), ("auto_hide", "true")],
        )
        .unwrap();

        let backups = || -> Vec<std::path::PathBuf> {
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .is_some_and(|name| name.to_string_lossy().contains(".bak-"))
                })
                .collect()
        };
        let saved = backups();
        assert_eq!(
            saved.len(),
            1,
            "a three-field save must create exactly one backup"
        );
        assert_eq!(
            std::fs::read_to_string(&saved[0]).unwrap(),
            original,
            "the backup must be the file as it was before the save"
        );

        // An invalid field writes nothing and leaves the existing backup alone.
        let before = std::fs::read_to_string(&path).unwrap();
        let error = apply_panel_fields(
            &validator(),
            &path,
            0,
            &[("title", "OTHER"), ("width", "wide")],
        )
        .unwrap_err();
        assert!(error.message.contains("width"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(
            backups().len(),
            1,
            "a rejected save must not create a backup"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_config_writers_reject_invalid_input_and_keep_the_file() {
        let dir = temp_dir("sidepanels-config-writer-errors");
        let path = dir.join("config.json");
        let original = r#"{"version":2,"outputs":{"DP-1":{}},"profiles":{"a":[]},"rules":[{"app":"x"}],"panels":[]}"#;
        std::fs::write(&path, original).unwrap();

        for (field, value) in [("bogus", "1"), ("width", "wide"), ("side", "middle")] {
            let error = set_output_override(&path, "DP-1", field, value).unwrap_err();
            assert_eq!(error.tool, "loom-sidepanels");
            assert!(error.message.contains(field), "{field}: {}", error.message);
        }
        let error = set_output_override(&path, "DP-1", "theme", "[1]").unwrap_err();
        assert!(error.message.contains("theme"), "{}", error.message);
        let error = remove_output_override(&path, "missing").unwrap_err();
        assert!(error.message.contains("missing"), "{}", error.message);

        for (field, value) in [
            ("bogus", "1"),
            ("show", r#"["ok", 2]"#),
            ("hide", "[not json"),
        ] {
            let error = set_rule_field(&validator(), &path, 0, field, value).unwrap_err();
            assert_eq!(error.tool, "loom-sidepanels");
            assert!(error.message.contains(field), "{field}: {}", error.message);
        }
        let error = set_rule_field(&validator(), &path, 9, "app", "x").unwrap_err();
        assert!(error.message.contains("out of range"), "{}", error.message);
        let error = remove_rule(&validator(), &path, 9).unwrap_err();
        assert!(error.message.contains("out of range"), "{}", error.message);

        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // Wrong container types are reported, not silently replaced.
        for (config, tag) in [
            (r#"{"version":2,"outputs":[],"panels":[]}"#, "outputs"),
            (r#"{"version":2,"profiles":[],"panels":[]}"#, "profiles"),
            (r#"{"version":2,"rules":{},"panels":[]}"#, "rules"),
            (r#"{"version":2,"panels":"nope"}"#, "panels"),
            (r#"{"version":2,"panels":[1]}"#, "panel 0"),
        ] {
            std::fs::write(&path, config).unwrap();
            let error = match tag {
                "outputs" => set_output_override(&path, "DP-1", "width", "1").unwrap_err(),
                "profiles" | "panels" | "panel 0" => {
                    create_profile(&validator(), &path, "x").unwrap_err()
                }
                _ => add_rule(&validator(), &path).unwrap_err(),
            };
            assert!(error.message.contains(tag), "{tag}: {}", error.message);
        }

        // A missing file is reported like the other sidepanels writers.
        let missing = dir.join("missing.json");
        let error = create_profile(&validator(), &missing, "x").unwrap_err();
        assert!(error.message.contains("--init"), "{}", error.message);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidepanels_validate_uses_the_app_and_surfaces_errors() {
        let path = Path::new("/tmp/panels.json");
        let path_text = path.display().to_string();
        let good = ScriptedRunner::new().on(
            "loom-sidepanels",
            &["--validate", "--config", &path_text],
            CommandResult::output("loom-sidepanels", vec!["--validate"], 0, "ok\n", ""),
        );
        assert_eq!(validate_sidepanels(&good, path).unwrap(), "ok");

        let bad = ScriptedRunner::new().on(
            "loom-sidepanels",
            &["--validate", "--config", &path_text],
            CommandResult::output(
                "loom-sidepanels",
                vec!["--validate"],
                1,
                "",
                "panel 0: too narrow\n",
            ),
        );
        let error = validate_sidepanels(&bad, path).unwrap_err();
        assert!(error.message.contains("too narrow"));
    }

    #[test]
    fn checked_sidepanels_writers_validate_before_writing() {
        let dir = temp_dir("sidepanels-checked-writers");
        let path = dir.join("config.json");
        let original = r#"{"version":2,"panels":[{"side":"left","rows":[{"label":"Clock"}]}],"outputs":{"DP-1":{}}}"#;
        std::fs::write(&path, original).unwrap();

        let rejecting = ScriptedRunner::new().on_prefix(
            "loom-sidepanels",
            &["--validate", "--config"],
            CommandResult::output(
                "loom-sidepanels",
                vec!["--validate"],
                1,
                "",
                "theme `fg`: invalid color\n",
            ),
        );
        let error = apply_output_override_fields_checked(
            &rejecting,
            &path,
            "DP-1",
            &[("theme", r#"{"fg":"not-a-color"}"#)],
        )
        .unwrap_err();
        assert!(error.message.contains("invalid color"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .count();
        assert_eq!(backups, 0, "a rejected save must not create a backup");

        let error =
            apply_row_fields_checked(&rejecting, &path, 0, 0, &[("module", r#"{"kind":"nope"}"#)])
                .unwrap_err();
        assert!(error.message.contains("invalid color"), "{}", error.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // An accepted document is written, and the validator saw the candidate
        // (including the new value) through a temporary file that is removed.
        let accepting = ScriptedRunner::new().on_prefix(
            "loom-sidepanels",
            &["--validate", "--config"],
            CommandResult::output("loom-sidepanels", vec!["--validate"], 0, "ok\n", ""),
        );
        apply_output_override_fields_checked(
            &accepting,
            &path,
            "DP-1",
            &[("theme", r##"{"fg":"#ff0000"}"##)],
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["outputs"]["DP-1"]["theme"]["fg"], "#ff0000");
        let calls = accepting.calls();
        let temp = calls
            .last()
            .and_then(|call| call.rsplit(' ').next())
            .expect("the validator call carries the temporary path");
        assert!(
            !Path::new(temp).exists(),
            "the temporary validation file was left behind: {temp}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A runner that records the document each validation call actually reads.
    #[derive(Default)]
    struct CapturingValidator {
        seen: Mutex<Vec<String>>,
    }

    impl CommandRunner for CapturingValidator {
        fn run(&self, program: &str, args: &[&str]) -> CommandResult {
            if let Some(path) = args.last() {
                let text = std::fs::read_to_string(path).unwrap_or_default();
                self.seen.lock().expect("validator lock").push(text);
            }
            CommandResult::output(program, args.to_vec(), 0, "", "")
        }
    }

    #[test]
    fn validation_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let (path, file) = create_validation_file().unwrap();
        drop(file);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            mode & 0o777,
            0o600,
            "candidate config is readable by others"
        );
    }

    #[test]
    fn checked_sidepanels_writers_validate_the_patched_document() {
        let dir = temp_dir("sidepanels-checked-content");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"version":2,"panels":[{"rows":[{"label":"Clock"}]}],"outputs":{"DP-1":{}},"future_top":1}"#,
        )
        .unwrap();

        let runner = CapturingValidator::default();
        apply_row_fields_checked(&runner, &path, 0, 0, &[("label", "Time")]).unwrap();
        let seen = runner.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let candidate: Value = serde_json::from_str(&seen[0]).unwrap();
        assert_eq!(candidate["panels"][0]["rows"][0]["label"], "Time");
        assert_eq!(candidate["future_top"], 1, "unknown fields were dropped");
        drop(seen);

        // Invalid editor text is reported without running the tool at all.
        let quiet = ScriptedRunner::new();
        let error = validate_sidepanels_text(&quiet, "{not json").unwrap_err();
        assert!(error.message.contains("invalid JSON"), "{}", error.message);
        assert!(quiet.calls().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_companion_describe_status_and_list() {
        let runner = reference_runner();
        let description = companion_describe(&runner).unwrap();
        assert_eq!(description.protocol, "loom-companion");
        assert_eq!(description.version, 2);
        assert_eq!(description.namespaces.len(), 1);
        assert_eq!(description.namespaces[0].actions[0].name, "park");
        assert!(description.namespaces[0].actions[0].available);
        let status = companion_status(&runner).unwrap();
        assert_eq!(status.pid, 4242);
        assert_eq!(status.contexts, vec!["parking"]);
        let namespaces = companion_namespace_list(&runner).unwrap();
        assert_eq!(namespaces[0].namespace, "parking");
    }

    #[test]
    fn missing_tools_degrade_instead_of_failing() {
        let runner = ScriptedRunner::new();
        let statuses = tool_statuses(&runner);
        assert!(statuses.iter().all(|status| !status.installed));
        let view = tools_view(&runner);
        assert_eq!(view.status, "0/9 companion CLIs installed");
        assert!(view.error.is_none());
        let displays = displays_view(&runner);
        assert!(displays.status.contains("not installed"));
        assert!(displays.error.is_none());
        let missing =
            std::env::temp_dir().join(format!("loom-settings-missing-{}.json", std::process::id()));
        let overview = overview(&runner, &missing);
        assert!(
            overview
                .sections()
                .iter()
                .all(|(_, view)| view.error.is_none())
        );
        assert!(display_profiles(&runner).unwrap_err().is_missing());
        assert!(display_positions(&runner).unwrap_err().is_missing());
        assert!(audio_devices(&runner).unwrap_err().is_missing());
        assert!(
            audio_set_volume(
                &runner,
                AudioDeviceKind::Sink,
                "alsa_output.speakers",
                0.5,
                true
            )
            .unwrap_err()
            .is_missing()
        );
    }

    #[test]
    fn malformed_output_is_an_error_not_a_panic() {
        let runner = ScriptedRunner::new().on(
            "loom-monitor",
            &["--json", "list"],
            CommandResult::output("loom-monitor", vec!["--json", "list"], 0, "not json", ""),
        );
        let error = display_profiles(&runner).unwrap_err();
        assert!(error.message.contains("cannot parse"));
    }

    #[test]
    fn failed_commands_report_the_reason_without_the_command_line() {
        let result = CommandResult::output(
            "loom-audio",
            ["sinks", "--json"],
            1,
            "",
            "the audio backend is unavailable",
        );
        let error = ensure_success(&result, Tool::Audio).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("the audio backend is unavailable"), "{text}");
        assert!(!text.contains("sinks"), "{text}");
        assert!(!text.contains('`'), "{text}");
    }

    #[test]
    fn parses_hdr_outputs_and_maps_the_runtime_command() {
        let niri = niri_program();
        let runner = ScriptedRunner::new().on(
            &niri,
            &["msg", "--json", "outputs"],
            CommandResult::output(
                niri.as_str(),
                vec!["msg", "--json", "outputs"],
                0,
                r#"{"DP-1":{"hdr_supported":true,"hdr_enabled":true,"hdr_active":false,"hdr_mode":"auto"}}"#,
                "",
            ),
        );
        let outputs = display_hdr_outputs(&runner).unwrap();
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].name, "DP-1");
        assert!(outputs[0].supported);
        assert!(outputs[0].enabled);
        assert!(!outputs[0].active);
        assert_eq!(outputs[0].mode, "auto");

        let runner = ScriptedRunner::new().on(
            &niri,
            &["msg", "output", "DP-1", "hdr", "on"],
            CommandResult::output(
                niri.as_str(),
                vec!["msg", "output", "DP-1", "hdr", "on"],
                0,
                "{\"Ok\":\"Handled\"}",
                "",
            ),
        );
        display_hdr_set(&runner, "DP-1", "on").unwrap();
        assert!(display_hdr_set(&runner, "DP-1", "sometimes").is_err());
    }

    #[test]
    fn parses_niri_workspaces_json() {
        let niri = niri_program();
        let runner = ScriptedRunner::new().on(
            &niri,
            &["msg", "--json", "workspaces"],
            CommandResult::output(
                niri.as_str(),
                vec!["msg", "--json", "workspaces"],
                0,
                r#"[{"id":1,"idx":1,"name":"chat","output":"eDP-1","is_active":true,"is_focused":true,"active_window_id":null}]"#,
                "",
            ),
        );
        let list = workspaces(&runner).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name.as_deref(), Some("chat"));
        assert!(list[0].is_focused);
        assert_eq!((list[0].id, list[0].idx), (1, 1));
        assert_eq!(list[0].output.as_deref(), Some("eDP-1"));
        assert!(list[0].is_active);

        // A JSON document of the wrong shape is an error, not a panic.
        let runner = ScriptedRunner::new().on(
            &niri,
            &["msg", "--json", "workspaces"],
            CommandResult::output(
                niri.as_str(),
                vec!["msg", "--json", "workspaces"],
                0,
                r#"{"id":1}"#,
                "",
            ),
        );
        assert!(workspaces(&runner).is_err());
    }

    #[test]
    fn ipc_client_prefers_an_installed_loom() {
        assert_eq!(pick_niri_program(None, |_| true), "loom-niri");
        assert_eq!(pick_niri_program(None, |_| false), "niri");
        assert_eq!(pick_niri_program(Some("/opt/niri"), |_| true), "/opt/niri");
    }

    #[test]
    fn command_failures_include_stderr() {
        let runner = ScriptedRunner::new().on(
            "loom-monitor",
            &["--json", "list"],
            CommandResult::output(
                "loom-monitor",
                vec!["--json", "list"],
                1,
                "",
                "state is corrupt",
            ),
        );
        let error = display_profiles(&runner).unwrap_err();
        assert!(error.message.contains("state is corrupt"));
    }

    #[test]
    fn cli_previews_by_default_and_requires_apply_for_mutations() {
        let runner = reference_runner();
        let args = |rest: &[&str]| rest.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();

        let preview = dispatch(&runner, &args(&["displays", "apply", "desk"])).unwrap();
        let parsed: Value = serde_json::from_str(&preview).unwrap();
        assert_eq!(parsed["dry_run"], true);
        assert_eq!(parsed["applied"], false);
        assert_eq!(parsed["preview"]["status"], "planned");

        let applied = dispatch(&runner, &args(&["displays", "apply", "desk", "--apply"])).unwrap();
        let parsed: Value = serde_json::from_str(&applied).unwrap();
        assert_eq!(parsed["status"], "applied");

        let error = dispatch(&runner, &args(&["wallpaper", "use", "night"])).unwrap_err();
        assert!(error.message.contains("--apply"));
        let error = dispatch(&runner, &args(&["audio", "default", "none"])).unwrap_err();
        assert!(error.message.contains("--apply"));

        let session = dispatch(&runner, &args(&["sessions", "activate", "work"])).unwrap();
        let parsed: Value = serde_json::from_str(&session).unwrap();
        assert_eq!(parsed["dry_run"], true);
        assert_eq!(parsed["preview"]["context"], "work");

        let run = dispatch(&runner, &args(&["companion", "run", "parking", "park"])).unwrap();
        let parsed: Value = serde_json::from_str(&run).unwrap();
        assert_eq!(parsed["dry_run"], true);

        let wallpaper = dispatch(&runner, &args(&["wallpaper", "apply", "--apply"])).unwrap();
        let parsed: Value = serde_json::from_str(&wallpaper).unwrap();
        assert_eq!(parsed["dry_run"], false);
        assert_eq!(parsed["backend"], "command");

        let audio = dispatch(&runner, &args(&["audio", "apply", "--apply"])).unwrap();
        let parsed: Value = serde_json::from_str(&audio).unwrap();
        assert_eq!(parsed["dry_run"], false);
        assert_eq!(parsed["remembered"], 1);

        let positions = dispatch(&runner, &args(&["displays", "positions"])).unwrap();
        let parsed: Value = serde_json::from_str(&positions).unwrap();
        assert_eq!(parsed["displays"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["displays"][0]["output"], "DP-1");

        let arrange = dispatch(&runner, &args(&["displays", "arrange", ARRANGE_PLAN])).unwrap();
        let parsed: Value = serde_json::from_str(&arrange).unwrap();
        assert_eq!(parsed["dry_run"], true);
        assert_eq!(parsed["preview"]["status"], "planned");
        let applied = dispatch(
            &runner,
            &args(&["displays", "arrange", ARRANGE_PLAN, "--apply"]),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&applied).unwrap();
        assert_eq!(parsed["status"], "applied");

        let volume = dispatch(
            &runner,
            &args(&["audio", "volume", "sink", "alsa_output.speakers", "0.5"]),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&volume).unwrap();
        assert_eq!(parsed["dry_run"], true);
        assert_eq!(parsed["preview"]["data"]["volume"], 0.5);

        let mute = dispatch(
            &runner,
            &args(&["audio", "mute", "source", "alsa_input.usb-mic", "on"]),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&mute).unwrap();
        assert_eq!(parsed["preview"]["data"]["mute"], true);
    }

    #[test]
    fn zero_argument_sections_reject_extra_arguments() {
        for args in [
            &["integrations", "--bogus"][..],
            &["overview", "--bogus"][..],
            &["portal", "bogus"][..],
            &["portal", "status", "--bogus"][..],
            &["noctalia", "bogus"][..],
        ] {
            let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            assert!(
                dispatch(&ScriptedRunner::new(), &args).is_err(),
                "{args:?} unexpectedly succeeded"
            );
        }
    }

    #[test]
    fn status_section_never_fails() {
        let output = dispatch(&ScriptedRunner::new(), &["integrations".to_owned()]).unwrap();
        let parsed: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 9);
        assert!(
            parsed
                .as_array()
                .unwrap()
                .iter()
                .all(|tool| tool["installed"] == false)
        );
    }

    #[test]
    fn overview_contains_every_section() {
        let missing = std::env::temp_dir().join(format!(
            "loom-settings-overview-{}.json",
            std::process::id()
        ));
        let overview = overview(&reference_runner(), &missing);
        let titles = overview
            .sections()
            .iter()
            .map(|(title, _)| *title)
            .collect::<Vec<_>>();
        assert_eq!(titles.len(), 7);
        assert_eq!(overview.tools.status, "9/9 companion CLIs installed");
        assert!(overview.displays.lines[0].contains("profiles"));
        assert_eq!(overview.audio.status, "1 rule(s)");
        assert_eq!(overview.companion.status, "daemon running");
        assert!(
            overview
                .companion
                .lines
                .iter()
                .any(|line| line.contains("parking: park"))
        );
    }

    #[test]
    fn doctor_uses_the_dispatcher_binary() {
        let runner = ScriptedRunner::new().on(
            "loomctl",
            &["doctor", "--all"],
            CommandResult::output("loomctl", ["doctor", "--all"], 0, "ok\n", ""),
        );
        assert_eq!(doctor_report(&runner).unwrap().trim(), "ok");
        assert_eq!(runner.calls(), vec!["loomctl doctor --all"]);
    }

    #[test]
    fn auto_hdr_rules_read_the_state_file() {
        let dir = temp_dir("auto-hdr-rules");
        let path = dir.join("auto-hdr.json");
        assert!(read_auto_hdr_rules(&path).unwrap().is_empty());

        std::fs::write(
            &path,
            r#"{"steam_app_1":{"path":"/tmp/a.glsl","reference":300.0},"firefox":{"path":"/tmp/b.glsl","reference":203.0}}"#,
        )
        .unwrap();
        let rules = read_auto_hdr_rules(&path).unwrap();
        assert_eq!(
            rules
                .iter()
                .map(|rule| rule.app_id.as_str())
                .collect::<Vec<_>>(),
            vec!["firefox", "steam_app_1"]
        );
        assert_eq!(rules[0].reference, Some(203.0));
        assert_eq!(rules[1].shader.as_deref(), Some("/tmp/a.glsl"));

        std::fs::write(&path, "not json").unwrap();
        assert!(read_auto_hdr_rules(&path).is_err());
        std::fs::write(&path, "[]").unwrap();
        assert!(read_auto_hdr_rules(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_hdr_remove_reaches_loomctl_and_surfaces_errors() {
        let args = ["auto-hdr-pick", "--remove", "steam_app_1"];
        let runner = ScriptedRunner::new().on(
            "loomctl",
            &args,
            CommandResult::output("loomctl", args, 0, "Auto HDR: removed steam_app_1\n", ""),
        );
        auto_hdr_remove(&runner, "steam_app_1").unwrap();
        assert_eq!(
            runner.calls(),
            vec!["loomctl auto-hdr-pick --remove steam_app_1"]
        );

        let missing = auto_hdr_remove(&ScriptedRunner::new(), "steam_app_1").unwrap_err();
        assert!(missing.is_missing());

        let failing = ScriptedRunner::new().on(
            "loomctl",
            &args,
            CommandResult::output(
                "loomctl",
                args,
                1,
                "",
                "no Auto HDR rule for `steam_app_1`\n",
            ),
        );
        let error = auto_hdr_remove(&failing, "steam_app_1").unwrap_err();
        assert!(error.message.contains("no Auto HDR rule"), "{error}");
    }

    #[test]
    fn every_tool_exposes_an_override_variable() {
        for tool in Tool::ALL {
            assert!(tool.override_env().starts_with("LOOM_SETTINGS_"));
            assert_eq!(program_for(tool), tool.program());
        }
    }

    fn niri_runner() -> ScriptedRunner {
        let niri = niri_program();
        ScriptedRunner::new()
            .on(
                &niri,
                &["msg", "--json", "version"],
                result(
                    &niri,
                    &["msg", "--json", "version"],
                    &fixture("niri-version.json"),
                ),
            )
            .on(
                &niri,
                &["msg", "--json", "capabilities"],
                result(
                    &niri,
                    &["msg", "--json", "capabilities"],
                    &fixture("niri-capabilities.json"),
                ),
            )
            .on(
                &niri,
                &["msg", "--json", "outputs"],
                result(
                    &niri,
                    &["msg", "--json", "outputs"],
                    &fixture("niri-outputs.json"),
                ),
            )
            .on(
                &niri,
                &["msg", "action", "load-config-file"],
                CommandResult::output(
                    niri.as_str(),
                    ["msg", "action", "load-config-file"],
                    0,
                    "",
                    "",
                ),
            )
    }

    fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "loom-settings-test-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn compositor_status_reads_version_capabilities_and_outputs() {
        let runner = niri_runner();
        let status = compositor_status(&runner);
        assert_eq!(status.compositor_version.as_deref(), Some("loom-niri 26.1"));
        assert_eq!(status.cli_version.as_deref(), Some("loom-niri 26.1"));
        assert!(status.vulkan);
        assert!(status.hdr);
        assert_eq!(status.renderer(), "Vulkan capable");
        assert_eq!(status.outputs, 2);
        assert_eq!(status.hdr_outputs, 1);
        assert_eq!(status.hdr_active, 1);
        assert!(status.error.is_none());

        let missing = compositor_status(&ScriptedRunner::new());
        assert!(missing.error.as_ref().unwrap().contains("not installed"));
        assert_eq!(missing.renderer(), "GLES (Vulkan not advertised)");
    }

    #[test]
    fn reload_config_posts_the_compositor_action() {
        let niri = niri_program();
        let runner = ScriptedRunner::new().on(
            &niri,
            &["msg", "action", "load-config-file"],
            CommandResult::output(
                niri.as_str(),
                ["msg", "action", "load-config-file"],
                0,
                "",
                "",
            ),
        );
        reload_config(&runner).unwrap();
        assert!(
            runner
                .calls()
                .contains(&format!("{niri} msg action load-config-file"))
        );
        assert!(reload_config(&ScriptedRunner::new()).is_err());
    }

    #[test]
    fn session_history_and_capture_parse() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-session",
                &["history", "list"],
                result(
                    "loom-session",
                    &["history", "list"],
                    &fixture("session-history.json"),
                ),
            )
            .on(
                "loom-session",
                &["capture", "work"],
                result(
                    "loom-session",
                    &["capture", "work"],
                    &fixture("session-show.json"),
                ),
            );
        let history = session_history(&runner).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].name, "work");
        assert_eq!(history[0].windows, 7);
        assert_eq!(history[0].trigger, "manual");
        let captured = session_capture(&runner, "work").unwrap();
        assert_eq!(captured.name, "work");
        assert!(captured.workspaces > 0);
        assert!(
            runner
                .calls()
                .contains(&"loom-session capture work".to_owned())
        );
    }

    #[test]
    fn session_management_commands_reach_the_cli() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-session",
                &["delete", "work"],
                result(
                    "loom-session",
                    &["delete", "work"],
                    &serde_json::json!({ "deleted": "work" }),
                ),
            )
            .on(
                "loom-session",
                &["rename", "work", "day"],
                result(
                    "loom-session",
                    &["rename", "work", "day"],
                    &serde_json::json!({ "renamed": "work", "to": "day" }),
                ),
            )
            .on(
                "loom-session",
                &["deactivate", "work"],
                result(
                    "loom-session",
                    &["deactivate", "work"],
                    &serde_json::json!({
                        "context": "work",
                        "dry_run": false,
                        "ok": true,
                        "profiles": [{ "kind": "monitor" }],
                        "error": null,
                    }),
                ),
            )
            .on(
                "loom-session",
                &["export", "work", "--file", "/tmp/work.json"],
                result(
                    "loom-session",
                    &["export", "work", "--file", "/tmp/work.json"],
                    &serde_json::json!({ "exported": "/tmp/work.json" }),
                ),
            )
            .on(
                "loom-session",
                &["import", "--file", "/tmp/work.json"],
                result(
                    "loom-session",
                    &["import", "--file", "/tmp/work.json"],
                    &serde_json::json!({
                        "added": ["work"],
                        "updated": [],
                        "removed": [],
                        "replaced": false,
                    }),
                ),
            )
            .on(
                "loom-session",
                &["history", "show", "id1"],
                result(
                    "loom-session",
                    &["history", "show", "id1"],
                    &serde_json::json!({ "id": "id1", "name": "work" }),
                ),
            )
            .on(
                "loom-session",
                &["history", "restore", "id1"],
                result(
                    "loom-session",
                    &["history", "restore", "id1"],
                    &fixture("session-restore.json"),
                ),
            )
            .on(
                "loom-session",
                &["history", "prune", "--keep", "20"],
                result(
                    "loom-session",
                    &["history", "prune", "--keep", "20"],
                    &serde_json::json!({ "removed": 2, "keep": 20 }),
                ),
            )
            .on(
                "loom-session",
                &["snapshot", "--name", "manual"],
                result(
                    "loom-session",
                    &["snapshot", "--name", "manual"],
                    &serde_json::json!({ "id": "id2", "name": "manual" }),
                ),
            );

        assert_eq!(session_delete(&runner, "work").unwrap()["deleted"], "work");
        assert_eq!(session_rename(&runner, "work", "day").unwrap()["to"], "day");
        let deactivated = session_deactivate(&runner, "work", false).unwrap();
        assert!(deactivated.ok);
        assert_eq!(deactivated.profiles, 1);
        assert_eq!(
            session_export(
                &runner,
                Some("work"),
                std::path::Path::new("/tmp/work.json")
            )
            .unwrap()["exported"],
            "/tmp/work.json"
        );
        assert_eq!(
            session_import(&runner, std::path::Path::new("/tmp/work.json"), false, None).unwrap()["added"]
                [0],
            "work"
        );
        assert_eq!(session_history_show(&runner, "id1").unwrap()["id"], "id1");
        let restored = session_history_restore(&runner, "id1").unwrap();
        assert!(restored.ok);
        assert_eq!(restored.context, "work");
        assert_eq!(
            session_history_prune(&runner, Some(20)).unwrap()["removed"],
            2
        );
        assert_eq!(
            session_snapshot(&runner, "manual").unwrap()["name"],
            "manual"
        );
        assert_eq!(
            runner.calls(),
            vec![
                "loom-session delete work",
                "loom-session rename work day",
                "loom-session deactivate work",
                "loom-session export work --file /tmp/work.json",
                "loom-session import --file /tmp/work.json",
                "loom-session history show id1",
                "loom-session history restore id1",
                "loom-session history prune --keep 20",
                "loom-session snapshot --name manual",
            ]
        );
    }

    #[test]
    fn session_templates_parse_and_apply() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-session",
                &["template", "list"],
                result(
                    "loom-session",
                    &["template", "list"],
                    &serde_json::json!([{
                        "name": "development",
                        "description": "Code, web and terminal.",
                        "placeholders": ["code_app"],
                    }]),
                ),
            )
            .on(
                "loom-session",
                &["template", "show", "development"],
                result(
                    "loom-session",
                    &["template", "show", "development"],
                    &serde_json::json!({ "workspaces": [] }),
                ),
            )
            .on(
                "loom-session",
                &[
                    "template",
                    "apply",
                    "development",
                    "dev",
                    "--set",
                    "code_app=Code",
                    "--force",
                ],
                result(
                    "loom-session",
                    &[
                        "template",
                        "apply",
                        "development",
                        "dev",
                        "--set",
                        "code_app=Code",
                        "--force",
                    ],
                    &fixture("session-show.json"),
                ),
            );

        let templates = session_templates(&runner).unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].name, "development");
        assert_eq!(templates[0].placeholders, vec!["code_app"]);
        assert!(session_template_show(&runner, "development").is_ok());
        let context = session_template_apply(
            &runner,
            "development",
            "dev",
            &[("code_app".to_owned(), "Code".to_owned())],
            true,
        )
        .unwrap();
        assert_eq!(context.name, "dev");
        assert_eq!(
            runner.calls(),
            vec![
                "loom-session template list",
                "loom-session template show development",
                "loom-session template apply development dev --set code_app=Code --force",
            ]
        );
    }

    #[test]
    fn monitor_mirror_commands_reach_the_cli() {
        let set_args = [
            "--json",
            "mirror",
            "set",
            "--profile",
            "desk",
            "--output",
            "HDMI-1",
            "--mirror-of",
            "eDP-1",
        ];
        let clear_args = [
            "--json",
            "mirror",
            "clear",
            "--profile",
            "desk",
            "--output",
            "HDMI-1",
        ];
        let runner = ScriptedRunner::new()
            .on(
                "loom-monitor",
                &set_args,
                result(
                    "loom-monitor",
                    &set_args,
                    &serde_json::json!({
                        "command": "mirror set",
                        "ok": true,
                        "data": {
                            "profile": "desk",
                            "output": "HDMI-1",
                            "mirror": "eDP-1",
                            "dry_run": false,
                            "saved": true,
                            "steps": [],
                        },
                    }),
                ),
            )
            .on(
                "loom-monitor",
                &clear_args,
                result(
                    "loom-monitor",
                    &clear_args,
                    &serde_json::json!({
                        "command": "mirror clear",
                        "ok": true,
                        "data": {
                            "profile": "desk",
                            "output": "HDMI-1",
                            "mirror": null,
                            "dry_run": false,
                            "saved": true,
                            "steps": [],
                        },
                    }),
                ),
            );

        let set = monitor_mirror_set(&runner, "desk", "HDMI-1", "eDP-1").unwrap();
        assert_eq!(set["mirror"], "eDP-1");
        let clear = monitor_mirror_clear(&runner, "desk", "HDMI-1").unwrap();
        assert!(clear["mirror"].is_null());
        assert_eq!(
            runner.calls(),
            vec![
                format!("loom-monitor {}", set_args.join(" ")),
                format!("loom-monitor {}", clear_args.join(" ")),
            ]
        );
    }

    #[test]
    fn monitor_mirror_errors_surface_the_cli_message() {
        let args = [
            "--json",
            "mirror",
            "set",
            "--profile",
            "desk",
            "--output",
            "HDMI-1",
            "--mirror-of",
            "HDMI-1",
        ];
        let runner = ScriptedRunner::new().on(
            "loom-monitor",
            &args,
            CommandResult::output(
                "loom-monitor",
                args,
                1,
                serde_json::json!({
                    "command": "mirror set",
                    "ok": false,
                    "error": "output `HDMI-1` cannot mirror itself",
                })
                .to_string(),
                "",
            ),
        );
        let error = monitor_mirror_set(&runner, "desk", "HDMI-1", "HDMI-1").unwrap_err();
        assert!(error.message.contains("cannot mirror itself"), "{error}");

        let missing =
            monitor_mirror_set(&ScriptedRunner::new(), "desk", "HDMI-1", "eDP-1").unwrap_err();
        assert!(missing.is_missing());
    }

    #[test]
    fn monitor_profile_and_rules_commands_reach_the_cli() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-monitor",
                &["--json", "save", "desk"],
                result(
                    "loom-monitor",
                    &["--json", "save", "desk"],
                    &serde_json::json!({ "command": "save", "ok": true, "data": { "name": "desk" } }),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "delete", "desk"],
                result(
                    "loom-monitor",
                    &["--json", "delete", "desk"],
                    &serde_json::json!({
                        "command": "delete",
                        "ok": true,
                        "data": { "deleted": "desk" },
                    }),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "migrate"],
                result(
                    "loom-monitor",
                    &["--json", "migrate"],
                    &serde_json::json!({
                        "command": "migrate",
                        "ok": true,
                        "data": { "version": 2 },
                    }),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "rules", "list"],
                result(
                    "loom-monitor",
                    &["--json", "rules", "list"],
                    &serde_json::json!({
                        "command": "rules list",
                        "ok": true,
                        "data": { "version": 2, "rules": [{ "name": "docked", "profile": "desk" }] },
                    }),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "rules", "explain"],
                result(
                    "loom-monitor",
                    &["--json", "rules", "explain"],
                    &serde_json::json!({
                        "command": "rules explain",
                        "ok": true,
                        "data": {
                            "decisions": [{
                                "output": "DP-1",
                                "rule": "docked",
                                "profile": "desk",
                                "reason": "matched",
                            }],
                            "warnings": ["one"],
                            "profile": { "outputs": {} },
                            "plan": { "actions": [], "errors": [], "warnings": [], "resolved": {} },
                        },
                    }),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "rules", "apply", "--dry-run"],
                result(
                    "loom-monitor",
                    &["--json", "rules", "apply", "--dry-run"],
                    &serde_json::json!({
                        "command": "rules apply",
                        "ok": true,
                        "data": { "report": {
                            "status": "planned",
                            "dry_run": true,
                            "resolved": {},
                            "actions": [],
                            "warnings": [],
                            "errors": [],
                        } },
                    }),
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "rules", "apply"],
                result(
                    "loom-monitor",
                    &["--json", "rules", "apply"],
                    &serde_json::json!({
                        "command": "rules apply",
                        "ok": true,
                        "data": { "report": {
                            "status": "applied",
                            "dry_run": false,
                            "resolved": { "DP-1": "DP-1" },
                            "actions": [{ "output": "DP-1", "action": "On" }],
                            "warnings": [],
                            "errors": [],
                        } },
                    }),
                ),
            );

        assert_eq!(
            display_save(&runner, "desk").unwrap()["data"]["name"],
            "desk"
        );
        assert_eq!(
            display_delete(&runner, "desk").unwrap()["data"]["deleted"],
            "desk"
        );
        assert_eq!(display_migrate(&runner).unwrap()["data"]["version"], 2);
        assert_eq!(monitor_rules(&runner).unwrap(), vec!["docked"]);
        let explanation = monitor_rules_explain(&runner).unwrap();
        assert_eq!(explanation.decisions, vec!["DP-1: docked (matched)"]);
        assert_eq!(explanation.warnings, vec!["one"]);
        assert!(explanation.plan.errors.is_empty());
        let preview = monitor_rules_apply(&runner, true).unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.status, "planned");
        let applied = monitor_rules_apply(&runner, false).unwrap();
        assert_eq!(applied.status, "applied");
        assert_eq!(applied.actions, vec!["DP-1: On"]);
        assert_eq!(
            runner.calls(),
            vec![
                "loom-monitor --json save desk",
                "loom-monitor --json delete desk",
                "loom-monitor --json migrate",
                "loom-monitor --json rules list",
                "loom-monitor --json rules explain",
                "loom-monitor --json rules apply --dry-run",
                "loom-monitor --json rules apply",
            ]
        );
    }

    #[test]
    fn monitor_rules_explain_parses_invalid_plan_exit_1() {
        let runner = ScriptedRunner::new().on(
            "loom-monitor",
            &["--json", "rules", "explain"],
            CommandResult::output(
                "loom-monitor",
                ["--json", "rules", "explain"],
                1,
                serde_json::json!({
                    "command": "rules explain",
                    "ok": false,
                    "data": {
                        "decisions": [{
                            "output": "DP-1",
                            "rule": "docked",
                            "profile": "desk",
                            "reason": "matched",
                        }],
                        "warnings": [],
                        "profile": { "outputs": {} },
                        "plan": {
                            "actions": [],
                            "errors": ["unknown output `DP-9`"],
                            "warnings": [],
                            "resolved": {},
                        },
                    },
                })
                .to_string(),
                "",
            ),
        );
        let explanation = monitor_rules_explain(&runner).unwrap();
        assert_eq!(explanation.decisions, vec!["DP-1: docked (matched)"]);
        assert_eq!(explanation.plan.status, "invalid");
        assert!(!explanation.plan.ok);
        assert_eq!(explanation.plan.errors, vec!["unknown output `DP-9`"]);
    }

    fn companion_automation_runner() -> ScriptedRunner {
        ScriptedRunner::new()
            .on(
                "loom-companion",
                &["history", "20"],
                result(
                    "loom-companion",
                    &["history", "20"],
                    &fixture("companion-history.json"),
                ),
            )
            .on(
                "loom-companion",
                &["explain", "rules"],
                result(
                    "loom-companion",
                    &["explain", "rules"],
                    &fixture("companion-explanation.json"),
                ),
            )
            .on(
                "loom-companion",
                &["call", "rules", "run"],
                result(
                    "loom-companion",
                    &["call", "rules", "run"],
                    &fixture("companion-explanation.json"),
                ),
            )
            .on(
                "loom-companion",
                &["call", "idle", "status"],
                result(
                    "loom-companion",
                    &["call", "idle", "status"],
                    &fixture("companion-idle-status.json"),
                ),
            )
            .on(
                "loom-companion",
                &["call", "rotate", "status"],
                result(
                    "loom-companion",
                    &["call", "rotate", "status"],
                    &fixture("companion-rotate-status.json"),
                ),
            )
            .on(
                "loom-companion",
                &["call", "idle", "enable"],
                result(
                    "loom-companion",
                    &["call", "idle", "enable"],
                    &json!({"enabled": true}),
                ),
            )
            .on(
                "loom-companion",
                &["call", "marks", "list"],
                result(
                    "loom-companion",
                    &["call", "marks", "list"],
                    &fixture("companion-marks.json"),
                ),
            )
    }

    #[test]
    fn companion_automation_reads_history_idle_rotate_and_marks() {
        let runner = companion_automation_runner();
        let history = companion_history(&runner, 20).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].name, "browser-on-dp1");
        assert_eq!(history[0].steps, 1);
        assert!(history[0].ok);
        assert!(!history[1].ok);
        assert_eq!(
            history[1].error.as_deref(),
            Some("rotate: sensor unavailable")
        );

        let idle = idle_status(&runner).unwrap();
        assert!(idle.enabled);
        assert_eq!(idle.namespace, "idle");
        assert!(idle.lines.iter().any(|line| line.contains("idle for 120s")));
        assert!(idle.lines.iter().any(|line| line.contains("next timeout")));

        let rotate = rotate_status(&runner).unwrap();
        assert!(rotate.enabled);
        assert!(rotate.lines.iter().any(|line| line.contains("eDP-1")));
        assert!(rotate.lines.iter().any(|line| line.contains("locked: no")));

        let explanation = companion_explain(&runner, "rules").unwrap();
        assert_eq!(explanation["count"], 1);
        assert!(companion_explain(&runner, "nope").is_err());
        let applied = companion_rules_apply(&runner, false).unwrap();
        assert_eq!(applied["count"], 1);
        assert!(
            runner
                .calls()
                .contains(&"loom-companion call rules run".to_owned())
        );

        let marks = companion_marks(&runner).unwrap();
        assert_eq!(marks["count"], 2);
    }

    #[test]
    fn companion_adapter_enable_is_explicit() {
        let runner = companion_automation_runner();
        let value = companion_adapter_set_enabled(&runner, "idle", true, false).unwrap();
        assert_eq!(value["enabled"], true);
        assert!(
            runner
                .calls()
                .contains(&"loom-companion call idle enable".to_owned())
        );
        assert!(companion_adapter_set_enabled(&runner, "nope", true, false).is_err());
    }

    #[test]
    fn parses_the_plugins_context() {
        let runner = ScriptedRunner::new().on(
            "loom-companion",
            &["call", "plugins", "list"],
            CommandResult::output(
                "loom-companion",
                vec!["call", "plugins", "list"],
                0,
                r#"{"kind":"value","value":{"count":2,"plugins":[{"id":"echo","state":"Loaded","runtime":"Service"},{"id":"boom","state":{"Failed":"timeout"},"runtime":"Compiled"}]}}"#,
                "",
            ),
        );
        let plugins = companion_plugins(&runner).unwrap();
        assert_eq!(plugins.len(), 2);
        assert_eq!(plugins[0].id, "echo");
        assert_eq!(plugins[1].state, "Failed: timeout");
    }

    #[test]
    fn plugins_actions_send_the_id_as_params() {
        let runner = ScriptedRunner::new().on(
            "loom-companion",
            &["call", "plugins", "enable", r#"{"id":"echo"}"#],
            CommandResult::output(
                "loom-companion",
                vec!["call", "plugins", "enable", r#"{"id":"echo"}"#],
                0,
                r#"{"kind":"value","value":{"id":"echo","enabled":true}}"#,
                "",
            ),
        );
        let value = companion_plugin_action(&runner, "echo", "enable").unwrap();
        assert_eq!(value["enabled"], true);
        assert!(companion_plugin_action(&runner, "echo", "explode").is_err());
    }

    #[test]
    fn plugin_helpers_only_talk_to_the_companion_cli() {
        // The GUI must never write loom-companion/config.json itself: the only
        // side channel of the plugin helpers is the companion CLI.
        let list = ["call", "plugins", "list"];
        let enable = ["call", "plugins", "enable", r#"{"id":"echo"}"#];
        let runner = ScriptedRunner::new()
            .on(
                "loom-companion",
                &list,
                CommandResult::output(
                    "loom-companion",
                    list.to_vec(),
                    0,
                    r#"{"kind":"value","value":{"count":1,"plugins":[{"id":"echo","state":"Loaded","runtime":"service"}]}}"#,
                    "",
                ),
            )
            .on(
                "loom-companion",
                &enable,
                CommandResult::output(
                    "loom-companion",
                    enable.to_vec(),
                    0,
                    r#"{"kind":"value","value":{"id":"echo","enabled":true}}"#,
                    "",
                ),
            );
        companion_plugins(&runner).unwrap();
        companion_plugin_action(&runner, "echo", "enable").unwrap();
        assert_eq!(
            runner.calls(),
            vec![
                "loom-companion call plugins list".to_owned(),
                r#"loom-companion call plugins enable {"id":"echo"}"#.to_owned(),
            ]
        );
    }

    #[test]
    fn companion_errors_forward_the_daemon_message() {
        // The CLI exits non-zero for an error response; the daemon's message
        // must still be surfaced instead of the raw pretty JSON.
        let args = ["call", "plugins", "enable", r#"{"id":"nope"}"#];
        let runner = ScriptedRunner::new().on(
            "loom-companion",
            &args,
            CommandResult::output(
                "loom-companion",
                args,
                1,
                "{\n  \"kind\": \"error\",\n  \"message\": \"cannot enable plugin `nope`: unknown plugin `nope`\"\n}",
                "",
            ),
        );
        let err = companion_plugin_action(&runner, "nope", "enable").unwrap_err();
        assert_eq!(err.tool, "loom-companion");
        assert_eq!(
            err.message,
            "cannot enable plugin `nope`: unknown plugin `nope`"
        );
    }

    #[test]
    fn lists_sticky_and_staged_windows() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-companion",
                &["call", "windows", "list-sticky"],
                CommandResult::output(
                    "loom-companion",
                    vec!["call", "windows", "list-sticky"],
                    0,
                    r#"{"kind":"value","value":{"sticky":[{"id":7,"title":"Term","app_id":"foot","sticky":true}]}}"#,
                    "",
                ),
            )
            .on(
                "loom-companion",
                &["call", "stage", "list"],
                CommandResult::output(
                    "loom-companion",
                    vec!["call", "stage", "list"],
                    0,
                    r#"{"kind":"value","value":{"windows":[{"id":8,"title":"Chat","app_id":"fractal","staged":true}]}}"#,
                    "",
                ),
            );
        let windows = companion_windows(&runner).unwrap();
        assert_eq!(windows.len(), 2);
        assert!(windows[0].sticky);
        assert!(windows[1].staged);
    }

    #[test]
    fn companion_windows_merges_scratchpads_and_surfaces_errors() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-companion",
                &["call", "windows", "list-sticky"],
                CommandResult::output(
                    "loom-companion",
                    ["call", "windows", "list-sticky"],
                    0,
                    r#"{"windows":[{"id":7,"title":"Term","app_id":"foot"}],"count":1}"#,
                    "",
                ),
            )
            .on(
                "loom-companion",
                &["call", "stage", "list"],
                CommandResult::output(
                    "loom-companion",
                    ["call", "stage", "list"],
                    0,
                    r#"{"lot":"stage","windows":[{"window":8,"snapshot":{"id":8,"title":"Chat","app_id":"fractal"}}],"count":1}"#,
                    "",
                ),
            )
            .on(
                "loom-companion",
                &["call", "scratchpad", "list"],
                CommandResult::output(
                    "loom-companion",
                    ["call", "scratchpad", "list"],
                    0,
                    r#"{"lot":"scratchpad","scratchpads":[{"slot":"term","window":7,"hidden":true,"snapshot":{"id":7,"title":"Term","app_id":"foot"}}],"count":1}"#,
                    "",
                ),
            );
        let windows = companion_windows(&runner).unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].id, 7);
        assert!(windows[0].sticky);
        assert_eq!(windows[0].scratchpad.as_deref(), Some("term"));
        assert_eq!(windows[1].id, 8);
        assert!(windows[1].staged);
        assert_eq!(windows[1].title, "Chat");
        assert_eq!(windows[1].app_id, "fractal");

        let failing = ScriptedRunner::new().on(
            "loom-companion",
            &["call", "windows", "list-sticky"],
            CommandResult::output(
                "loom-companion",
                ["call", "windows", "list-sticky"],
                0,
                r#"{"kind":"error","message":"niri is unreachable"}"#,
                "",
            ),
        );
        let err = companion_windows(&failing).unwrap_err();
        assert_eq!(err.tool, "loom-companion");
        assert!(err.message.contains("niri is unreachable"));
    }

    #[test]
    fn sidepanels_layouts_and_check() {
        let path = Path::new("/tmp/panels.json");
        let config = parse_sidepanels(
            path,
            &json!({
                "version": 2,
                "panels": [],
                "layouts": {"work": {"panels": []}, "media": {"panels": []}}
            }),
        )
        .unwrap();
        assert_eq!(config.layouts, vec!["media", "work"]);

        let path_text = path.display().to_string();
        let runner = ScriptedRunner::new().on(
            "loom-sidepanels",
            &["--check", "--profile", "work", "--config", &path_text],
            CommandResult::output(
                "loom-sidepanels",
                ["--check", "--profile", "work"],
                0,
                "layout work: 2 panels\n",
                "",
            ),
        );
        let text = check_sidepanels_layout(&runner, path, "work").unwrap();
        assert!(text.contains("2 panels"));
    }

    #[test]
    fn sidepanels_apply_persists_profile_and_keeps_visibility() {
        let dir = temp_dir("sidepanels-apply");
        let config = dir.join("config.json");
        let state = dir.join("state.json");
        std::fs::write(&state, r#"{"visible":{"DP-1":true}}"#).unwrap();
        let path_text = config.display().to_string();
        let runner = ScriptedRunner::new().on(
            "loom-sidepanels",
            &["--check", "--profile", "media", "--config", &path_text],
            CommandResult::output(
                "loom-sidepanels",
                ["--check", "--profile", "media"],
                0,
                "layout media: 1 panel\n",
                "",
            ),
        );
        let text = apply_sidepanels_layout_at(
            &runner,
            &config,
            "media",
            &state,
            &SidepanelsProcesses::default(),
        )
        .unwrap();
        assert!(text.contains("not running"));
        let saved: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
        assert_eq!(saved["profile"], "media");
        assert_eq!(saved["visible"]["DP-1"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn portal_status_reads_unit_and_selection() {
        let dir = temp_dir("portal");
        let conf = dir.join("portals.conf");
        std::fs::write(
            &conf,
            "[preferred]\ndefault=gnome;gtk;\nscreenshot=org.freedesktop.impl.portal.desktop.loom\n",
        )
        .unwrap();
        let runner = ScriptedRunner::new()
            .on(
                "systemctl",
                &["--user", "is-active", "loom-portal"],
                CommandResult::output(
                    "systemctl",
                    ["--user", "is-active", "loom-portal"],
                    0,
                    "active\n",
                    "",
                ),
            )
            .on(
                "systemctl",
                &["--user", "is-enabled", "loom-portal"],
                CommandResult::output(
                    "systemctl",
                    ["--user", "is-enabled", "loom-portal"],
                    0,
                    "enabled\n",
                    "",
                ),
            );
        let status = portal_status(&runner, &conf);
        assert_eq!(status.active.as_deref(), Some("active"));
        assert_eq!(status.enabled.as_deref(), Some("enabled"));
        assert!(status.config_exists);
        assert!(status.selected);
        let view = portal_view(&runner, &conf);
        assert_eq!(view.status, "running");
        assert!(view.lines.iter().any(|line| line.contains("portals.conf")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn noctalia_source_lists_plugins() {
        let dir = temp_dir("noctalia");
        std::fs::create_dir_all(dir.join("loom-audio")).unwrap();
        std::fs::write(dir.join("loom-audio/plugin.toml"), "id = \"audio\"\n").unwrap();
        std::fs::create_dir_all(dir.join("loom-sticky")).unwrap();
        std::fs::write(dir.join("loom-sticky/plugin.toml"), "id = \"sticky\"\n").unwrap();
        std::fs::create_dir_all(dir.join("not-a-plugin")).unwrap();
        std::fs::write(dir.join("verify.sh"), "#!/bin/sh\n").unwrap();
        let source = read_noctalia_source(&dir);
        assert!(source.exists);
        assert!(source.verify_script);
        assert_eq!(source.plugins, vec!["loom-audio", "loom-sticky"]);
        let view = noctalia_view(&dir);
        assert!(view.status.contains("2 plugin"));
        let missing = noctalia_view(Path::new("/tmp/no-such-noctalia-source"));
        assert_eq!(missing.status, "plugin source not installed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overview_status_counts_companions_without_failing() {
        let niri = niri_program();
        let runner = reference_runner()
            .on(
                "loom-session",
                &["history", "list"],
                result(
                    "loom-session",
                    &["history", "list"],
                    &fixture("session-history.json"),
                ),
            )
            .on(
                &niri,
                &["msg", "--json", "version"],
                result(
                    &niri,
                    &["msg", "--json", "version"],
                    &fixture("niri-version.json"),
                ),
            );
        let conf = Path::new("/tmp/no-portals.conf");
        let status = overview_status(&runner, conf);
        assert_eq!(status.profiles, 2);
        assert_eq!(status.contexts, 2);
        assert_eq!(status.scenes, 2);
        assert_eq!(status.sessions_history, 2);
        assert_eq!(
            status.compositor.compositor_version.as_deref(),
            Some("loom-niri 26.1")
        );
        assert_eq!(status.companion.status, "daemon running");
        assert!(status.tools.status.contains("installed"));
    }

    #[test]
    fn dispatch_exposes_the_new_sections_and_gates_mutations() {
        let runner = niri_runner();
        let call = |args: &[&str]| {
            dispatch(
                &runner,
                &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
            )
        };
        assert!(
            call(&["compositor", "status"])
                .unwrap()
                .contains("compositor")
        );
        assert!(call(&["compositor", "reload"]).is_err());
        assert!(call(&["compositor", "reload", "--apply"]).is_ok());
        assert!(is_section("compositor"));
        assert!(is_section("portal"));
        assert!(is_section("noctalia"));
        assert!(is_section("overview"));
        assert!(usage().contains("companion idle|rotate"));
    }

    #[test]
    fn wallpaper_scene_crud_export_import_and_session_reach_the_cli() {
        let image = "/home/user/Pictures/night.png";
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &["scene", "set", "night", "default", image],
                result(
                    "loom-wallpaper",
                    &["scene", "set", "night", "default", image],
                    &serde_json::json!({ "scene": "night", "workspace": "default", "image": image }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "show", "night"],
                result(
                    "loom-wallpaper",
                    &["scene", "show", "night"],
                    &serde_json::json!({ "default": image, "wallpapers": { "1": image } }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "delete", "night"],
                result(
                    "loom-wallpaper",
                    &["scene", "delete", "night"],
                    &serde_json::json!({ "deleted": "night" }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "session", "work", "night"],
                result(
                    "loom-wallpaper",
                    &["scene", "session", "work", "night"],
                    &serde_json::json!({ "session": "work", "scene": "night" }),
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "export", "night", "/tmp/night.json"],
                CommandResult::output(
                    "loom-wallpaper",
                    ["scene", "export", "night", "/tmp/night.json"],
                    0,
                    r#"{"exported":"night","path":"/tmp/night.json"}"#,
                    "",
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "export", "night"],
                CommandResult::output(
                    "loom-wallpaper",
                    ["scene", "export", "night"],
                    0,
                    r#"{"default":"/home/user/Pictures/night.png"}"#,
                    "",
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "import", "/tmp/office.json", "office"],
                result(
                    "loom-wallpaper",
                    &["scene", "import", "/tmp/office.json", "office"],
                    &serde_json::json!({ "imported": "office" }),
                ),
            );

        assert_eq!(
            wallpaper_set(&runner, "night", "default", Path::new(image)).unwrap()["image"],
            image
        );
        assert_eq!(wallpaper_show(&runner, "night").unwrap()["default"], image);
        assert_eq!(
            wallpaper_delete(&runner, "night").unwrap()["deleted"],
            "night"
        );
        assert_eq!(
            wallpaper_session(&runner, "work", "night").unwrap()["session"],
            "work"
        );
        assert_eq!(
            wallpaper_export(&runner, "night", Some(Path::new("/tmp/night.json"))).unwrap(),
            r#"{"exported":"night","path":"/tmp/night.json"}"#
        );
        assert!(
            wallpaper_export(&runner, "night", None)
                .unwrap()
                .contains("night.png")
        );
        assert_eq!(
            wallpaper_import(&runner, Path::new("/tmp/office.json"), Some("office")).unwrap()["imported"],
            "office"
        );
        assert_eq!(
            runner.calls(),
            vec![
                format!("loom-wallpaper scene set night default {image}"),
                "loom-wallpaper scene show night".to_owned(),
                "loom-wallpaper scene delete night".to_owned(),
                "loom-wallpaper scene session work night".to_owned(),
                "loom-wallpaper scene export night /tmp/night.json".to_owned(),
                "loom-wallpaper scene export night".to_owned(),
                "loom-wallpaper scene import /tmp/office.json office".to_owned(),
            ]
        );
    }

    #[test]
    fn wallpaper_clear_store_writes_an_empty_store() {
        let dir = std::env::temp_dir().join(format!(
            "loom-settings-wallpaper-clear-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("nested/scenes.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"scenes":{"day":{}}}"#).unwrap();

        wallpaper_clear_store(&path).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({ "scenes": {} }));
        assert!(!path.with_extension("json.tmp").exists());
        let keep = std::fs::read_dir(dir.join("nested"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("scenes.json.bak-"))
            })
            .expect("clear must keep a timestamped backup");
        assert_eq!(
            std::fs::read_to_string(keep).unwrap(),
            r#"{"scenes":{"day":{}}}"#
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_rules_add_and_remove_build_exact_arguments() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-audio",
                &[
                    "rules",
                    "add",
                    "firefox",
                    "alsa_output.speakers",
                    "--priority",
                    "5",
                    "--volume",
                    "0.5",
                    "--mute",
                    "on",
                ],
                result(
                    "loom-audio",
                    &[
                        "rules",
                        "add",
                        "firefox",
                        "alsa_output.speakers",
                        "--priority",
                        "5",
                        "--volume",
                        "0.5",
                        "--mute",
                        "on",
                    ],
                    &serde_json::json!({ "app": "firefox", "sink": "alsa_output.speakers" }),
                ),
            )
            .on(
                "loom-audio",
                &["rules", "add", "spotify", "alsa_output.speakers"],
                result(
                    "loom-audio",
                    &["rules", "add", "spotify", "alsa_output.speakers"],
                    &serde_json::json!({ "app": "spotify" }),
                ),
            )
            .on(
                "loom-audio",
                &["rules", "remove", "1"],
                result(
                    "loom-audio",
                    &["rules", "remove", "1"],
                    &serde_json::json!({ "app": "old" }),
                ),
            );

        audio_rules_add(
            &runner,
            "firefox",
            "alsa_output.speakers",
            Some(5),
            Some(0.5),
            Some(true),
        )
        .unwrap();
        audio_rules_add(&runner, "spotify", "alsa_output.speakers", None, None, None).unwrap();
        audio_rules_remove(&runner, 1).unwrap();
        assert_eq!(
            runner.calls(),
            vec![
                "loom-audio rules add firefox alsa_output.speakers --priority 5 --volume 0.5 --mute on",
                "loom-audio rules add spotify alsa_output.speakers",
                "loom-audio rules remove 1",
            ]
        );
    }

    #[test]
    fn audio_defaults_profiles_and_diagnostics_reach_the_cli() {
        let runner = ScriptedRunner::new()
            .on(
                "loom-audio",
                &["default-source", "alsa_input.usb-mic"],
                result(
                    "loom-audio",
                    &["default-source", "alsa_input.usb-mic"],
                    &serde_json::json!({ "default_source": "alsa_input.usb-mic" }),
                ),
            )
            .on(
                "loom-audio",
                &["default", "none"],
                result(
                    "loom-audio",
                    &["default", "none"],
                    &serde_json::json!({ "default_sink": null }),
                ),
            )
            .on(
                "loom-audio",
                &["default-source", "none"],
                result(
                    "loom-audio",
                    &["default-source", "none"],
                    &serde_json::json!({ "default_source": null }),
                ),
            )
            .on(
                "loom-audio",
                &["profile", "list"],
                result(
                    "loom-audio",
                    &["profile", "list"],
                    &serde_json::json!({ "work": {}, "headset": {} }),
                ),
            )
            .on(
                "loom-audio",
                &["profile", "show", "headset"],
                result(
                    "loom-audio",
                    &["profile", "show", "headset"],
                    &serde_json::json!({ "name": "headset" }),
                ),
            )
            .on(
                "loom-audio",
                &["profile", "apply", "headset"],
                result(
                    "loom-audio",
                    &["profile", "apply", "headset"],
                    &serde_json::json!({ "profile": "headset" }),
                ),
            )
            .on(
                "loom-audio",
                &["profile", "restore"],
                result(
                    "loom-audio",
                    &["profile", "restore"],
                    &serde_json::json!({ "restored": "headset" }),
                ),
            )
            .on(
                "loom-audio",
                &["diagnose"],
                result(
                    "loom-audio",
                    &["diagnose"],
                    &serde_json::json!({ "backend": { "active": "native" } }),
                ),
            )
            .on(
                "loom-audio",
                &["streams"],
                result(
                    "loom-audio",
                    &["streams"],
                    &serde_json::json!({ "streams": [] }),
                ),
            )
            .on(
                "loom-audio",
                &["links"],
                result(
                    "loom-audio",
                    &["links"],
                    &serde_json::json!({ "links": [] }),
                ),
            );

        audio_set_default_source(&runner, "alsa_input.usb-mic").unwrap();
        audio_clear_default(&runner, AudioDeviceKind::Sink).unwrap();
        audio_clear_default(&runner, AudioDeviceKind::Source).unwrap();
        assert_eq!(
            audio_profiles(&runner).unwrap(),
            vec!["headset".to_owned(), "work".to_owned()]
        );
        audio_profile_show(&runner, "headset").unwrap();
        audio_profile_apply(&runner, "headset").unwrap();
        audio_profile_restore(&runner).unwrap();
        audio_diagnose(&runner).unwrap();
        audio_streams(&runner).unwrap();
        audio_links(&runner).unwrap();
        assert_eq!(
            runner.calls(),
            vec![
                "loom-audio default-source alsa_input.usb-mic",
                "loom-audio default none",
                "loom-audio default-source none",
                "loom-audio profile list",
                "loom-audio profile show headset",
                "loom-audio profile apply headset",
                "loom-audio profile restore",
                "loom-audio diagnose",
                "loom-audio streams",
                "loom-audio links",
            ]
        );
    }

    #[test]
    fn sidepanels_init_and_state_helpers() {
        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-state-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.json");
        let config_text = config.display().to_string();
        let runner = ScriptedRunner::new().on(
            "loom-sidepanels",
            &["--init", "--config", &config_text],
            CommandResult::output(
                "loom-sidepanels",
                ["--init", "--config", &config_text],
                0,
                format!("wrote {config_text}\n"),
                "",
            ),
        );
        assert_eq!(
            sidepanels_init(&runner, &config).unwrap(),
            format!("wrote {config_text}")
        );
        assert_eq!(
            runner.calls(),
            vec![format!("loom-sidepanels --init --config {config_text}")]
        );

        let state = dir.join("state.json");
        assert_eq!(
            read_sidepanels_state(&state).unwrap(),
            serde_json::json!({})
        );
        std::fs::write(&state, r#"{"profile":"work","visible":{"DP-1":true}}"#).unwrap();
        let value = read_sidepanels_state(&state).unwrap();
        assert_eq!(value["profile"], "work");

        assert!(clear_sidepanels_profile_at(&state).unwrap());
        let value = read_sidepanels_state(&state).unwrap();
        assert!(value.get("profile").is_none());
        assert_eq!(value["visible"]["DP-1"], true);
        assert!(!clear_sidepanels_profile_at(&state).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_discovery_separates_bar_and_stack_daemons() {
        let dir = temp_dir("sidepanels-procs");
        for (pid, argv) in [
            (101, "/usr/bin/loom-sidepanels\0"),
            (102, "/usr/bin/loom-sidepanels-stack\0listen\0"),
            // One-shot CLI calls must never be signalled.
            (103, "loom-sidepanels-stack\0reorder\0"),
            (104, "loom-sidepanels-stack\0toggle-window\0right\0"),
            (105, "bash\0"),
            (107, "loom-sidepanels\0--init\0"),
            (
                108,
                "/usr/bin/loom-sidepanels\0--check\0--config\0/tmp/x.json\0",
            ),
            (109, "loom-sidepanels\0--validate\0"),
            (110, "loom-sidepanels\0tray-list\0"),
        ] {
            let proc = dir.join(pid.to_string());
            std::fs::create_dir_all(&proc).unwrap();
            std::fs::write(proc.join("cmdline"), argv.as_bytes()).unwrap();
        }
        // Kernel threads have an empty cmdline and are skipped.
        std::fs::create_dir_all(dir.join("106")).unwrap();
        std::fs::write(dir.join("106/cmdline"), b"").unwrap();

        let found = discover_sidepanels_processes(&dir);
        assert_eq!(found.bar, vec![101]);
        assert_eq!(found.stack, vec![102]);

        assert_eq!(
            classify_sidepanels_argv(&["/home/u/.cargo/bin/loom-sidepanels".to_owned()]),
            Some(Component::Bar)
        );
        assert_eq!(
            classify_sidepanels_argv(&["loom-sidepanels-stack".to_owned(), "listen".to_owned()]),
            Some(Component::Stack)
        );
        assert_eq!(
            classify_sidepanels_argv(&["loom-sidepanels".to_owned(), "--init".to_owned()]),
            None
        );
        assert_eq!(
            classify_sidepanels_argv(&["loom-sidepanels".to_owned(), "--check".to_owned()]),
            None
        );
        assert_eq!(
            classify_sidepanels_argv(&["loom-sidepanels".to_owned(), "--validate".to_owned()]),
            None
        );
        assert_eq!(
            classify_sidepanels_argv(&["loom-sidepanels".to_owned(), "tray-list".to_owned()]),
            None
        );
        assert_eq!(
            classify_sidepanels_argv(&["loom-sidepanels-stack".to_owned()]),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reload_signals_each_component_by_exact_pid() {
        let runner = ScriptedRunner::new()
            .on(
                "kill",
                &["-HUP", "101"],
                CommandResult::output("kill", ["-HUP", "101"], 0, "", ""),
            )
            .on(
                "kill",
                &["-HUP", "102"],
                CommandResult::output("kill", ["-HUP", "102"], 0, "", ""),
            );
        let processes = SidepanelsProcesses {
            bar: vec![101],
            stack: vec![102],
        };
        let report = reload_sidepanels_with(&runner, &processes).unwrap();
        assert!(report.contains("bar: reloaded (pid 101)"));
        assert!(report.contains("stack: reloaded (pid 102)"));
        assert_eq!(
            runner.calls(),
            vec!["kill -HUP 101".to_owned(), "kill -HUP 102".to_owned()]
        );

        // With nothing running, no signal is sent and the report says so.
        let idle = ScriptedRunner::new();
        let report = reload_sidepanels_with(&idle, &SidepanelsProcesses::default()).unwrap();
        assert!(report.contains("bar: not running"));
        assert!(report.contains("stack: not running"));
        assert!(idle.calls().is_empty());

        // A failing signal names the component instead of silently succeeding.
        let failing = ScriptedRunner::new().on(
            "kill",
            &["-HUP", "7"],
            CommandResult::output("kill", ["-HUP", "7"], 1, "", "No such process"),
        );
        let err = reload_component(&failing, Component::Stack, &[7]).unwrap_err();
        assert!(err.to_string().contains("stack (pid 7)"));
    }

    #[test]
    fn toggles_edit_both_configs_and_release_the_reservation() {
        let dir = temp_dir("sidepanels-toggles");
        let bar = dir.join("config.json");
        let stack = dir.join("config.toml");
        std::fs::write(
            &bar,
            r#"{"version":2,"enabled":true,"panels":[{"side":"left","floating":false}],"profiles":{"compact":[{"side":"left","floating":false}]}}"#,
        )
        .unwrap();
        std::fs::write(
            &stack,
            "# keep this comment\n[left]\nenabled = false\n\n[right]\nenabled = true\nstrut = 10\n",
        )
        .unwrap();

        let toggles = read_sidepanels_toggles(&bar, &stack).unwrap();
        assert!(toggles.bar_enabled);
        assert!(toggles.bar_reserve);
        assert!(toggles.stack_enabled);
        assert!(toggles.stack_reserve);

        set_bar_enabled(&bar, false).unwrap();
        set_bar_reserve(&bar, false).unwrap();
        set_stack_enabled(&stack, false).unwrap();
        set_stack_reserve(&stack, false).unwrap();

        let toggles = read_sidepanels_toggles(&bar, &stack).unwrap();
        assert!(!toggles.bar_enabled);
        assert!(!toggles.bar_reserve);
        assert!(!toggles.stack_enabled);
        assert!(!toggles.stack_reserve);

        let bar_value: Value = serde_json::from_slice(&std::fs::read(&bar).unwrap()).unwrap();
        assert_eq!(bar_value["enabled"], false);
        assert_eq!(bar_value["panels"][0]["floating"], true);
        // Named layouts keep their own floating intent; only the active
        // top-level panels change.
        assert_eq!(bar_value["profiles"]["compact"][0]["floating"], false);
        let stack_text = std::fs::read_to_string(&stack).unwrap();
        assert!(stack_text.contains("# keep this comment"));
        assert!(stack_text.contains("enabled = false"));
        assert!(!stack_text.contains("strut"));

        // Turning reservation back on writes a base instead of losing the
        // overlay choice; the user's other keys survive.
        set_stack_reserve(&stack, true).unwrap();
        let doc: toml_edit::DocumentMut = std::fs::read_to_string(&stack).unwrap().parse().unwrap();
        let right = doc
            .get("right")
            .and_then(toml_edit::Item::as_table)
            .unwrap();
        assert_eq!(
            right.get("strut").and_then(toml_edit::Item::as_integer),
            Some(0)
        );
        let left = doc.get("left").and_then(toml_edit::Item::as_table).unwrap();
        assert_eq!(
            left.get("enabled").and_then(toml_edit::Item::as_bool),
            Some(false)
        );

        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .count();
        assert!(backups > 0, "edits must leave a timestamped backup");

        // A legacy v1 bare-panel file keeps its panel when a toggle adds
        // top-level keys.
        let v1 = dir.join("v1.json");
        std::fs::write(&v1, r#"{"side":"top","title":"LOOM","rows":[]}"#).unwrap();
        set_bar_enabled(&v1, false).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&v1).unwrap()).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(value["enabled"], false);
        assert_eq!(value["panels"][0]["side"], "top");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mutators_refuse_a_document_the_app_rejects() {
        let dir = temp_dir("sidepanels-rejected");
        let path = dir.join("config.json");
        let original = r#"{"version":2,"panels":[]}"#;
        std::fs::write(&path, original).unwrap();
        let refusing = ScriptedRunner::new().on_prefix(
            "loom-sidepanels",
            &["--validate", "--config"],
            CommandResult::output(
                "loom-sidepanels",
                ["--validate", "--config"],
                1,
                "",
                "panel 0 is invalid",
            ),
        );

        let error = add_panel(&refusing, &path).unwrap_err();
        assert!(error.message.contains("panel 0 is invalid"), "{error}");
        let error = add_rule(&refusing, &path).unwrap_err();
        assert!(error.message.contains("panel 0 is invalid"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original,
            "a rejected document was written"
        );
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().contains(".bak-")),
            "a rejected document left a backup"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
