//! `loomctl auto-hdr-pick`: enable or remove Auto HDR for an application
//! (matched by app-id).
//!
//! The generated window rule points at a per-application copy of the embedded
//! `auto-hdr.glsl` template with the chosen reference luminance baked in. Running
//! it again on the same app changes the reference; the generated rule replaces the
//! previous one because the KDL include is regenerated from the JSON state.
//! `--remove APP_ID` drops one app from that state and regenerates the include.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value, json};

const TEMPLATE: &str = include_str!("auto-hdr.glsl");

pub fn run(args: &[String]) -> i32 {
    match parse_args(args) {
        Invocation::Help => {
            eprintln!("usage: loomctl auto-hdr-pick [--app-id ID] [--reference NITS]");
            eprintln!("       loomctl auto-hdr-pick --remove APP_ID");
            0
        }
        Invocation::Error(message) => {
            eprintln!("loomctl auto-hdr-pick: {message}");
            2
        }
        Invocation::Remove { app_id } => remove(&app_id),
        Invocation::Run { app_id, reference } => pick(app_id, reference),
    }
}

fn pick(app_id: Option<String>, reference: Option<f64>) -> i32 {
    let (client, _) = crate::client::resolve_client();

    let app_id = match app_id {
        Some(app_id) => app_id,
        None => match pick_window(&client) {
            Ok(Some(app_id)) => app_id,
            Ok(None) => {
                eprintln!("picked window has no app-id; cannot write a persistent rule");
                return 1;
            }
            Err(()) => {
                eprintln!(
                    "loomctl auto-hdr-pick: cannot pick a window (`{client} msg --json pick-window` failed)"
                );
                return 1;
            }
        },
    };

    let sdr_ref = first_reference(&client).unwrap_or(300.0);
    let peak = match std::env::var("LOOM_AUTO_HDR_PEAK")
        .ok()
        .filter(|value| !value.is_empty())
    {
        Some(value) => match parse_positive(&value) {
            Some(peak) => peak,
            None => {
                eprintln!(
                    "loomctl auto-hdr-pick: invalid LOOM_AUTO_HDR_PEAK `{value}` (expected a positive number)"
                );
                return 2;
            }
        },
        None => 1000.0,
    };
    let template = match template() {
        Ok(template) => template,
        Err(path) => {
            eprintln!("missing shader template: {}", path.display());
            return 1;
        }
    };

    let paths = Paths::from_env();
    let applied = match apply(&app_id, reference, sdr_ref, peak, &template, &paths) {
        Ok(applied) => applied,
        Err(message) => {
            eprintln!("loomctl auto-hdr-pick: {message}");
            return 1;
        }
    };

    if let Err(message) = reload_config(&client) {
        eprintln!("loomctl auto-hdr-pick: {message}");
        return 1;
    }

    println!(
        "Auto HDR: {app_id} (reference {:.1} nits)",
        applied.reference
    );
    println!("rule: {}", applied.rule_file.display());
    println!("shader: {}", applied.shader_path.display());
    println!(
        "Use output hdr mode=\"on\" (or an HDR-signalled output), otherwise the shader runs on SDR."
    );
    0
}

fn remove(app_id: &str) -> i32 {
    let paths = Paths::from_env();
    if let Err(message) = remove_from(&paths, app_id) {
        eprintln!("loomctl auto-hdr-pick: {message}");
        return 1;
    }

    let (client, _) = crate::client::resolve_client();
    if let Err(message) = reload_config(&client) {
        eprintln!("loomctl auto-hdr-pick: {message}");
        return 1;
    }

    println!("Auto HDR: removed {app_id}");
    println!("rule: {}", paths.rule_file.display());
    0
}

/// Drops one app from the JSON state and regenerates the KDL include, using the
/// same atomic writes as [`apply`].
fn remove_from(paths: &Paths, app_id: &str) -> Result<(), String> {
    let json_text = match fs::read_to_string(&paths.state_file) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::from("{}"),
        Err(err) => {
            return Err(format!("cannot read {}: {err}", paths.state_file.display()));
        }
    };
    let (state, kdl) = remove_app(&json_text, app_id)?;
    for dir in [paths.rule_file.parent(), paths.state_file.parent()]
        .into_iter()
        .flatten()
    {
        fs::create_dir_all(dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    }
    // The KDL include is derived from the state, so the state is committed
    // last: a crash between the two renames leaves the rule ahead of the
    // source of truth, never behind it.
    write_pair((&paths.rule_file, &kdl), (&paths.state_file, &state))
}

fn reload_config(client: &str) -> Result<(), String> {
    match Command::new(client)
        .args(["msg", "action", "load-config-file"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!(
            "rule written but `{client} msg action load-config-file` failed ({status})"
        )),
        Err(err) => Err(format!(
            "rule written but cannot run `{client} msg action load-config-file`: {err}"
        )),
    }
}

enum Invocation {
    Run {
        app_id: Option<String>,
        reference: Option<f64>,
    },
    Remove {
        app_id: String,
    },
    Help,
    Error(String),
}

fn parse_args(args: &[String]) -> Invocation {
    let mut app_id = None;
    let mut reference = None;
    let mut remove = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--app-id" => {
                index += 1;
                let Some(value) = args.get(index).filter(|value| !value.is_empty()) else {
                    return Invocation::Error("--app-id needs a value".to_owned());
                };
                app_id = Some(value.clone());
            }
            "--reference" => {
                index += 1;
                let Some(value) = args.get(index).filter(|value| !value.is_empty()) else {
                    return Invocation::Error("--reference needs a value".to_owned());
                };
                let Some(parsed) = parse_positive(value) else {
                    return Invocation::Error(format!(
                        "invalid --reference `{value}` (expected a positive number)"
                    ));
                };
                reference = Some(parsed);
            }
            "--remove" => {
                index += 1;
                let Some(value) = args.get(index).filter(|value| !value.is_empty()) else {
                    return Invocation::Error("--remove needs an app-id".to_owned());
                };
                remove = Some(value.clone());
            }
            "-h" | "--help" => return Invocation::Help,
            other => return Invocation::Error(format!("unknown argument: {other}")),
        }
        index += 1;
    }
    if let Some(remove) = remove {
        if app_id.is_some() || reference.is_some() {
            return Invocation::Error(
                "--remove cannot be combined with --app-id or --reference".to_owned(),
            );
        }
        return Invocation::Remove { app_id: remove };
    }
    Invocation::Run { app_id, reference }
}

/// Positive finite number: shader references are nits, not arbitrary floats.
fn parse_positive(value: &str) -> Option<f64> {
    let value: f64 = value.parse().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

fn pick_window(client: &str) -> Result<Option<String>, ()> {
    let output = Command::new(client)
        .args(["msg", "--json", "pick-window"])
        .stderr(Stdio::null())
        .output()
        .map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|_| ())?;
    Ok(value
        .get("app_id")
        .and_then(Value::as_str)
        .filter(|app_id| !app_id.is_empty())
        .map(str::to_owned))
}

/// jq `[... | .value.hdr_reference_luminance // empty] | first // 300`.
fn first_reference(client: &str) -> Option<f64> {
    let output = Command::new(client)
        .args(["msg", "--json", "outputs"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let Value::Object(outputs) = serde_json::from_slice(&output.stdout).ok()? else {
        return None;
    };
    outputs.values().find_map(|output| {
        output
            .get("hdr_reference_luminance")
            .and_then(Value::as_f64)
    })
}

fn template() -> Result<String, PathBuf> {
    match std::env::var_os("LOOM_AUTO_HDR_TEMPLATE").filter(|value| !value.is_empty()) {
        Some(path) => {
            let path = PathBuf::from(path);
            fs::read_to_string(&path).map_err(|_| path)
        }
        None => Ok(TEMPLATE.to_owned()),
    }
}

struct Paths {
    rule_file: PathBuf,
    shader_dir: PathBuf,
    state_file: PathBuf,
}

impl Paths {
    fn from_env() -> Self {
        let config_home = xdg("XDG_CONFIG_HOME", ".config");
        let config_dir = config_home.join("loom-niri");
        Self {
            rule_file: config_dir.join("cfg/auto-hdr.kdl"),
            shader_dir: config_dir.join("shaders"),
            // The same resolver the settings GUI uses, so an empty
            // XDG_STATE_HOME falls back identically in both.
            state_file: loom_state::state_path("loom/auto-hdr.json"),
        }
    }
}

fn xdg(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(fallback))
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

struct Applied {
    rule_file: PathBuf,
    shader_path: PathBuf,
    reference: f64,
}

fn apply(
    app_id: &str,
    reference: Option<f64>,
    sdr_ref: f64,
    peak: f64,
    template: &str,
    paths: &Paths,
) -> Result<Applied, String> {
    // Default target: lift SDR white 100 nits above the compositor's encoding
    // point; highlights expand further up to PEAK.
    let reference = reference.unwrap_or(sdr_ref + 100.0);
    let shader = template
        .replace("@SDR_REF@", &format!("{sdr_ref:.1}"))
        .replace("@SDR_WHITE@", &format!("{reference:.1}"))
        .replace("@PEAK@", &format!("{peak:.1}"));

    for dir in [
        Some(paths.shader_dir.as_path()),
        paths.rule_file.parent(),
        paths.state_file.parent(),
    ]
    .into_iter()
    .flatten()
    {
        fs::create_dir_all(dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    }

    let shader_path = paths
        .shader_dir
        .join(format!("auto-hdr-{:016x}.glsl", fnv1a(app_id)));
    write_atomic(&shader_path, &shader)?;

    // JSON state is the source of truth; regenerate the KDL include from it.
    let mut rules = read_state(&paths.state_file)?;
    let object = rules
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", paths.state_file.display()))?;
    object.insert(
        app_id.to_owned(),
        json!({"path": shader_path.to_string_lossy(), "reference": reference}),
    );

    let state = serde_json::to_string_pretty(&rules)
        .map_err(|err| format!("cannot serialise the Auto HDR state: {err}"))?;
    let kdl = render_kdl(&rules);
    // Rule first, state last: the JSON state is the source of truth, so it is
    // only committed once the include that reads it is in place.
    write_pair(
        (&paths.rule_file, &kdl),
        (&paths.state_file, &(state + "\n")),
    )?;

    Ok(Applied {
        rule_file: paths.rule_file.clone(),
        shader_path,
        reference,
    })
}

/// Regenerates the KDL include from the JSON state: one window rule per app.
pub(crate) fn render_kdl(state: &Value) -> String {
    let mut kdl = String::from("// Generated by loom-auto-hdr-pick. Edit through the helper.\n");
    for (app, value) in state.as_object().into_iter().flatten() {
        let path = value
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        kdl.push_str("window-rule {\n    match app-id=\"");
        kdl.push_str(&escape_kdl(app));
        kdl.push_str("\"\n    shader {\n        path \"");
        kdl.push_str(&escape_kdl(path));
        kdl.push_str("\"\n    }\n}\n");
    }
    kdl
}

/// Deletes one app from the JSON state and re-renders the KDL include from the
/// remaining entries. Returns the new state file text and the new rule file.
fn remove_app(json_text: &str, app_id: &str) -> Result<(String, String), String> {
    let mut state: Value = serde_json::from_str(json_text)
        .map_err(|err| format!("cannot parse the Auto HDR state: {err}"))?;
    let rules = state
        .as_object_mut()
        .ok_or_else(|| "the Auto HDR state is not a JSON object".to_owned())?;
    if rules.remove(app_id).is_none() {
        return Err(format!("no Auto HDR rule for `{app_id}`"));
    }
    let kdl = render_kdl(&state);
    let json = serde_json::to_string_pretty(&state)
        .map_err(|err| format!("cannot serialise the Auto HDR state: {err}"))?;
    Ok((json + "\n", kdl))
}

/// Writes via a temporary file in the same directory so a crash cannot leave a
/// truncated source-of-truth file or a half-written KDL include.
fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if let Err(err) = fs::write(&tmp, contents) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {err}", tmp.display()));
    }
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        format!("cannot replace {}: {err}", path.display())
    })
}

/// The staged file a pair write uses: in the target's directory, so the final
/// rename stays on one filesystem.
fn staged_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".to_owned());
    path.with_file_name(format!("{name}.tmp-{}", std::process::id()))
}

/// A backup name that cannot collide with another write in the same
/// millisecond: the timestamp is joined by the process id and, if that is
/// still taken, a counter.
fn backup_path(path: &Path, millis: u128) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".to_owned());
    let mut candidate = path.with_file_name(format!("{name}.bak-{millis}-{}", std::process::id()));
    let mut counter = 0;
    while candidate.exists() {
        counter += 1;
        candidate = path.with_file_name(format!(
            "{name}.bak-{millis}-{}-{counter}",
            std::process::id()
        ));
    }
    candidate
}

/// Writes two files as one unit: both are staged before either target is
/// replaced, and a failure after the first rename restores it from its backup,
/// so the pair is old-or-new and never mixed. Each existing file is backed up
/// once, before any rename.
fn write_pair(first: (&Path, &str), second: (&Path, &str)) -> Result<(), String> {
    // Finish (or roll back) a pair write interrupted by a crash first.
    recover_journal(first.0)?;
    write_pair_with(first, second, |from, to| fs::rename(from, to))
}

fn write_pair_with(
    first: (&Path, &str),
    second: (&Path, &str),
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let (first_path, first_contents) = first;
    let (second_path, second_contents) = second;
    for path in [first_path, second_path] {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
    }

    let first_tmp = staged_path(first_path);
    let second_tmp = staged_path(second_path);
    let discard_staged = || {
        let _ = fs::remove_file(&first_tmp);
        let _ = fs::remove_file(&second_tmp);
    };
    // Stage both before touching either target.
    if let Err(err) = fs::write(&first_tmp, first_contents) {
        discard_staged();
        return Err(format!("cannot write {}: {err}", first_tmp.display()));
    }
    if let Err(err) = fs::write(&second_tmp, second_contents) {
        discard_staged();
        return Err(format!("cannot write {}: {err}", second_tmp.display()));
    }

    // One backup per file, taken before the first rename. A missing file needs
    // none: there is nothing to restore.
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let first_backup = match backup(first_path, millis) {
        Ok(backup) => backup,
        Err(err) => {
            discard_staged();
            return Err(err);
        }
    };
    let second_backup = match backup(second_path, millis) {
        Ok(backup) => backup,
        Err(err) => {
            if let Some(backup) = &first_backup {
                let _ = fs::remove_file(backup);
            }
            discard_staged();
            return Err(err);
        }
    };

    let entries = [
        JournalEntry {
            path: first_path.to_path_buf(),
            backup: first_backup.clone(),
        },
        JournalEntry {
            path: second_path.to_path_buf(),
            backup: second_backup.clone(),
        },
    ];
    // The journal makes a crash between the two renames recoverable: the next
    // write restores the old pair instead of leaving it mixed.
    if let Err(err) = write_journal(first_path, Phase::InFlight, &entries) {
        for backup in [&first_backup, &second_backup].into_iter().flatten() {
            let _ = fs::remove_file(backup);
        }
        discard_staged();
        return Err(err);
    }

    if let Err(err) = rename(&first_tmp, first_path) {
        discard_staged();
        let _ = remove_journal(first_path);
        for backup in [&first_backup, &second_backup].into_iter().flatten() {
            let _ = fs::remove_file(backup);
        }
        return Err(format!("cannot replace {}: {err}", first_path.display()));
    }
    if let Err(err) = rename(&second_tmp, second_path) {
        let _ = fs::remove_file(&second_tmp);
        let restore_error = restore(first_path, first_backup.as_deref(), &rename);
        let mut message = format!("cannot replace {}: {err}", second_path.display());
        match restore_error {
            Ok(()) => {
                let _ = remove_journal(first_path);
                if let Some(backup) = &second_backup {
                    let _ = fs::remove_file(backup);
                }
            }
            Err(restore_error) => {
                // Keep the backup and the journal so the next run can retry.
                message.push_str(&format!(
                    "; restoring {} failed: {restore_error} (backup kept)",
                    first_path.display()
                ));
            }
        }
        return Err(message);
    }
    // Both targets are new: the journal is marked committed before it is
    // removed, so a crash here does not roll a successful write back.
    let _ = write_journal(first_path, Phase::Committed, &entries);
    let _ = remove_journal(first_path);
    Ok(())
}

/// Whether an interrupted pair write had already replaced both files.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Phase {
    InFlight,
    Committed,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct JournalEntry {
    path: PathBuf,
    backup: Option<PathBuf>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    phase: Phase,
    entries: Vec<JournalEntry>,
}

fn journal_path(first_path: &Path) -> PathBuf {
    first_path.with_file_name(".loom-auto-hdr-pair-journal.json")
}

fn write_journal(first_path: &Path, phase: Phase, entries: &[JournalEntry]) -> Result<(), String> {
    let path = journal_path(first_path);
    let text = serde_json::to_string(&Journal {
        phase,
        entries: entries.to_vec(),
    })
    .map_err(|err| format!("cannot encode the pair journal: {err}"))?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text).map_err(|err| format!("cannot write {}: {err}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {err}", path.display()));
    }
    Ok(())
}

fn remove_journal(first_path: &Path) -> Result<(), String> {
    match fs::remove_file(journal_path(first_path)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "cannot remove {}: {err}",
            journal_path(first_path).display()
        )),
    }
}

/// Finishes a pair write a crash interrupted: an in-flight journal restores
/// every backed-up target, a committed one just cleans up.
fn recover_journal(first_path: &Path) -> Result<(), String> {
    let path = journal_path(first_path);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
    };
    let journal: Journal = serde_json::from_str(&text)
        .map_err(|err| format!("cannot parse {}: {err}", path.display()))?;
    if journal.phase == Phase::InFlight {
        for entry in &journal.entries {
            match &entry.backup {
                Some(backup) if backup.exists() => {
                    fs::rename(backup, &entry.path).map_err(|err| {
                        format!(
                            "cannot restore {} from {}: {err}",
                            entry.path.display(),
                            backup.display()
                        )
                    })?
                }
                Some(_) => {}
                None => {
                    let _ = fs::remove_file(&entry.path);
                }
            }
        }
    }
    fs::remove_file(&path).map_err(|err| format!("cannot remove {}: {err}", path.display()))?;
    Ok(())
}

/// Copies an existing file to a timestamped backup. Missing files need none.
fn backup(path: &Path, millis: u128) -> Result<Option<PathBuf>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let backup = backup_path(path, millis);
    fs::copy(path, &backup)
        .map_err(|err| format!("cannot back up to {}: {err}", backup.display()))?;
    Ok(Some(backup))
}

/// Puts a file back after a half-committed pair write: the backup is renamed
/// over the new content, or a file that did not exist before is removed.
/// A failed rollback is reported, never swallowed: the backup is the only
/// copy of the old content left.
fn restore(
    path: &Path,
    backup: Option<&Path>,
    rename: &impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    match backup {
        Some(backup) => rename(backup, path).map_err(|err| {
            format!(
                "cannot restore {} from {}: {err}",
                path.display(),
                backup.display()
            )
        }),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("cannot remove {}: {err}", path.display())),
        },
    }
}

fn read_state(path: &Path) -> Result<Value, String> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|err| format!("cannot parse {}: {err}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(err) => Err(format!("cannot read {}: {err}", path.display())),
    }
}

fn escape_kdl(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character.is_control() => {
                escaped.push_str(&format!("\\u{{{:x}}}", character as u32));
            }
            character => escaped.push(character),
        }
    }
    escaped
}

/// The shell helper hashed with sha256 and took 16 hex digits; a stable FNV-1a
/// keeps the same filename width without pulling in a crypto dependency.
fn fnv1a(value: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths() -> Paths {
        let root = std::env::temp_dir().join(format!(
            "loom-auto-hdr-pick-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Paths {
            rule_file: root.join("cfg/auto-hdr.kdl"),
            shader_dir: root.join("shaders"),
            state_file: root.join("state/auto-hdr.json"),
        }
    }

    #[test]
    fn parse_args_accepts_flags_and_reports_errors() {
        let invocation = parse_args(&["--app-id".into(), "steam_app_1".into()]);
        assert!(matches!(
            &invocation,
            Invocation::Run { app_id: Some(id), reference: None } if id == "steam_app_1"
        ));
        let invocation = parse_args(&["--reference".into(), "400.5".into()]);
        assert!(matches!(
            &invocation,
            Invocation::Run {
                app_id: None,
                reference: Some(400.5)
            }
        ));
        assert!(matches!(parse_args(&["--help".into()]), Invocation::Help));
        assert!(matches!(
            parse_args(&["--wat".into()]),
            Invocation::Error(_)
        ));
        assert!(matches!(
            parse_args(&["--reference".into()]),
            Invocation::Error(_)
        ));
        for invalid in ["0", "-5", "nan", "inf", "abc"] {
            assert!(
                matches!(
                    parse_args(&["--reference".into(), invalid.into()]),
                    Invocation::Error(_)
                ),
                "{invalid} was accepted"
            );
        }
        assert!(matches!(
            parse_args(&["--app-id".into(), "".into()]),
            Invocation::Error(_)
        ));
        let invocation = parse_args(&["--remove".into(), "steam_app_1".into()]);
        assert!(matches!(
            &invocation,
            Invocation::Remove { app_id } if app_id == "steam_app_1"
        ));
        for invalid in [
            &["--remove"][..],
            &["--remove", "steam_app_1", "--reference", "300"][..],
            &["--remove", "steam_app_1", "--app-id", "firefox"][..],
        ] {
            let args: Vec<String> = invalid.iter().map(|arg| (*arg).to_owned()).collect();
            assert!(
                matches!(parse_args(&args), Invocation::Error(_)),
                "{invalid:?} was accepted"
            );
        }
    }

    #[test]
    fn apply_writes_shader_state_and_regenerates_the_rule() {
        let paths = temp_paths();
        let template = "ref=@SDR_REF@ white=@SDR_WHITE@ peak=@PEAK@";

        let applied = apply("steam_app_1", None, 300.0, 1000.0, template, &paths).unwrap();
        assert_eq!(applied.reference, 400.0);
        let shader = fs::read_to_string(&applied.shader_path).unwrap();
        assert_eq!(shader, "ref=300.0 white=400.0 peak=1000.0");

        let state: Value =
            serde_json::from_str(&fs::read_to_string(&paths.state_file).unwrap()).unwrap();
        assert_eq!(state["steam_app_1"]["reference"], 400.0);

        let rule = fs::read_to_string(&paths.rule_file).unwrap();
        assert!(rule.contains("match app-id=\"steam_app_1\""), "{rule}");
        assert!(
            rule.contains(&applied.shader_path.to_string_lossy().into_owned()),
            "{rule}"
        );

        // A second pick updates the reference in place and keeps one rule per app.
        let applied = apply("steam_app_1", Some(500.0), 300.0, 1000.0, template, &paths).unwrap();
        let shader = fs::read_to_string(&applied.shader_path).unwrap();
        assert_eq!(shader, "ref=300.0 white=500.0 peak=1000.0");
        let rule = fs::read_to_string(&paths.rule_file).unwrap();
        assert_eq!(rule.matches("window-rule {").count(), 1, "{rule}");
        assert!(!rule.contains("400.0"));

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn removing_an_app_drops_its_rule_and_keeps_the_rest() {
        let json = r#"{"steam_app_1":{"reference":300.0},"firefox":{"reference":203.0}}"#;
        let (json, kdl) = remove_app(json, "steam_app_1").unwrap();
        assert!(!json.contains("steam_app_1"));
        assert!(json.contains("firefox"));
        assert!(!kdl.contains("steam_app_1"));
        assert!(kdl.contains("firefox"));
    }

    #[test]
    fn remove_rejects_unknown_apps_and_invalid_state() {
        let json = r#"{"firefox":{"reference":203.0}}"#;
        let error = remove_app(json, "steam_app_1").unwrap_err();
        assert!(error.contains("no Auto HDR rule"), "{error}");
        assert!(remove_app("not json", "firefox").is_err());
        assert!(remove_app("[]", "firefox").is_err());
    }

    #[test]
    fn remove_from_rewrites_state_and_rule() {
        let paths = temp_paths();
        fs::create_dir_all(paths.state_file.parent().unwrap()).unwrap();
        fs::write(
            &paths.state_file,
            r#"{"steam_app_1":{"path":"/tmp/a.glsl","reference":300.0},"firefox":{"path":"/tmp/b.glsl","reference":203.0}}"#,
        )
        .unwrap();

        remove_from(&paths, "steam_app_1").unwrap();
        let state: Value =
            serde_json::from_str(&fs::read_to_string(&paths.state_file).unwrap()).unwrap();
        assert!(state.get("steam_app_1").is_none());
        assert!(state.get("firefox").is_some());
        let rule = fs::read_to_string(&paths.rule_file).unwrap();
        assert!(!rule.contains("steam_app_1"), "{rule}");
        assert!(rule.contains("firefox"), "{rule}");
        assert!(remove_from(&paths, "steam_app_1").is_err());

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }

    /// The file names a pair write leaves next to its targets.
    fn entries(paths: &Paths, marker: &str) -> Vec<String> {
        let mut found = Vec::new();
        for dir in [
            paths.rule_file.parent().unwrap(),
            paths.state_file.parent().unwrap(),
        ] {
            let Ok(read) = fs::read_dir(dir) else {
                continue;
            };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.contains(marker) {
                    found.push(name);
                }
            }
        }
        found.sort();
        found
    }

    fn seed_pair(paths: &Paths, rule: &str, state: &str) {
        fs::create_dir_all(paths.rule_file.parent().unwrap()).unwrap();
        fs::create_dir_all(paths.state_file.parent().unwrap()).unwrap();
        fs::write(&paths.rule_file, rule).unwrap();
        fs::write(&paths.state_file, state).unwrap();
    }

    #[test]
    fn a_pair_write_commits_both_files_with_one_backup_each() {
        let paths = temp_paths();
        seed_pair(&paths, "old rule", "old state");

        write_pair(
            (&paths.rule_file, "new rule"),
            (&paths.state_file, "new state"),
        )
        .unwrap();

        assert_eq!(fs::read_to_string(&paths.rule_file).unwrap(), "new rule");
        assert_eq!(fs::read_to_string(&paths.state_file).unwrap(), "new state");
        let backups = entries(&paths, ".bak-");
        assert_eq!(backups.len(), 2, "one backup per written file: {backups:?}");
        let rule_backup = backups
            .iter()
            .find(|name| name.starts_with("auto-hdr.kdl.bak-"))
            .expect("no rule backup");
        assert_eq!(
            fs::read_to_string(paths.rule_file.with_file_name(rule_backup)).unwrap(),
            "old rule"
        );
        let state_backup = backups
            .iter()
            .find(|name| name.starts_with("auto-hdr.json.bak-"))
            .expect("no state backup");
        assert_eq!(
            fs::read_to_string(paths.state_file.with_file_name(state_backup)).unwrap(),
            "old state"
        );
        assert!(
            entries(&paths, ".tmp-").is_empty(),
            "staged files survived a successful write"
        );

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn a_failed_second_rename_restores_the_first_file() {
        let paths = temp_paths();
        seed_pair(&paths, "old rule", "old state");

        let error = write_pair_with(
            (&paths.rule_file, "new rule"),
            (&paths.state_file, "new state"),
            |from, to| {
                if to == paths.state_file {
                    Err(std::io::Error::other("injected rename failure"))
                } else {
                    fs::rename(from, to)
                }
            },
        )
        .unwrap_err();

        assert!(error.contains("cannot replace"), "{error}");
        assert_eq!(
            fs::read_to_string(&paths.rule_file).unwrap(),
            "old rule",
            "the already-replaced file was not restored"
        );
        assert_eq!(fs::read_to_string(&paths.state_file).unwrap(), "old state");
        assert!(
            entries(&paths, ".tmp-").is_empty(),
            "staged files survived a failed write"
        );

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn a_pair_write_touches_nothing_when_the_second_file_cannot_be_staged() {
        let paths = temp_paths();
        seed_pair(&paths, "old rule", "old state");
        // A directory where the second staged file goes makes its write fail
        // after the first file was already staged.
        let blocked = staged_path(&paths.state_file);
        fs::create_dir_all(&blocked).unwrap();

        assert!(
            write_pair(
                (&paths.rule_file, "new rule"),
                (&paths.state_file, "new state"),
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&paths.rule_file).unwrap(), "old rule");
        assert_eq!(fs::read_to_string(&paths.state_file).unwrap(), "old state");
        assert!(
            !staged_path(&paths.rule_file).exists(),
            "the first staged file was not cleaned up"
        );
        assert!(entries(&paths, ".bak-").is_empty(), "a backup was written");

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn kdl_escaping_matches_the_shell_helper() {
        assert_eq!(escape_kdl(r#"a"b\c"#), r#"a\"b\\c"#);
        assert_eq!(escape_kdl("a\nb\tc\r"), r"a\nb\tc\r");
        assert_eq!(escape_kdl("\u{1}"), r"\u{1}");
    }

    #[test]
    fn positive_numbers_reject_zero_non_finite_and_text() {
        assert_eq!(parse_positive("400"), Some(400.0));
        assert_eq!(parse_positive("0.5"), Some(0.5));
        for invalid in ["0", "-1", "nan", "inf", "abc", ""] {
            assert_eq!(parse_positive(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn hash_is_sixteen_hex_digits() {
        assert_eq!(format!("{:016x}", fnv1a("steam_app_1")).len(), 16);
        assert_eq!(fnv1a("a"), fnv1a("a"));
        assert_ne!(fnv1a("a"), fnv1a("b"));
    }

    #[test]
    fn a_failed_rollback_is_reported_and_keeps_the_backup() {
        let paths = temp_paths();
        seed_pair(&paths, "old rule", "old state");

        let error = write_pair_with(
            (&paths.rule_file, "new rule"),
            (&paths.state_file, "new state"),
            |from, to| {
                if to == paths.state_file {
                    Err(std::io::Error::other("injected rename failure"))
                } else if from.to_string_lossy().contains(".bak-") {
                    Err(std::io::Error::other("injected restore failure"))
                } else {
                    fs::rename(from, to)
                }
            },
        )
        .unwrap_err();

        assert!(error.contains("restoring"), "{error}");
        assert!(error.contains("backup kept"), "{error}");
        let backups = entries(&paths, ".bak-");
        let rule_backup = backups
            .iter()
            .find(|name| name.starts_with("auto-hdr.kdl.bak-"))
            .expect("the rollback deleted its only copy of the old rule");
        assert_eq!(
            fs::read_to_string(paths.rule_file.with_file_name(rule_backup)).unwrap(),
            "old rule"
        );

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn an_interrupted_pair_write_is_rolled_back_on_recovery() {
        let paths = temp_paths();
        seed_pair(&paths, "old rule", "old state");
        let rule_backup = backup_path(&paths.rule_file, 1);
        let state_backup = backup_path(&paths.state_file, 1);
        fs::copy(&paths.rule_file, &rule_backup).unwrap();
        fs::copy(&paths.state_file, &state_backup).unwrap();
        // A crash after the first rename leaves a mixed pair plus a journal.
        fs::write(&paths.rule_file, "half new").unwrap();
        write_journal(
            &paths.rule_file,
            Phase::InFlight,
            &[
                JournalEntry {
                    path: paths.rule_file.clone(),
                    backup: Some(rule_backup),
                },
                JournalEntry {
                    path: paths.state_file.clone(),
                    backup: Some(state_backup),
                },
            ],
        )
        .unwrap();

        recover_journal(&paths.rule_file).unwrap();

        assert_eq!(fs::read_to_string(&paths.rule_file).unwrap(), "old rule");
        assert_eq!(fs::read_to_string(&paths.state_file).unwrap(), "old state");
        assert!(!journal_path(&paths.rule_file).exists(), "journal survived");

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn a_committed_journal_does_not_roll_a_successful_write_back() {
        let paths = temp_paths();
        seed_pair(&paths, "new rule", "new state");
        let rule_backup = backup_path(&paths.rule_file, 1);
        fs::copy(&paths.rule_file, &rule_backup).unwrap();
        write_journal(
            &paths.rule_file,
            Phase::Committed,
            &[JournalEntry {
                path: paths.rule_file.clone(),
                backup: Some(rule_backup.clone()),
            }],
        )
        .unwrap();

        recover_journal(&paths.rule_file).unwrap();

        assert_eq!(fs::read_to_string(&paths.rule_file).unwrap(), "new rule");
        assert!(rule_backup.exists(), "the user backup was consumed");
        assert!(!journal_path(&paths.rule_file).exists());

        fs::remove_dir_all(paths.rule_file.parent().unwrap().parent().unwrap()).ok();
    }
}
