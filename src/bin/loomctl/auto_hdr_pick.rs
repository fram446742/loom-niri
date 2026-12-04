//! `loomctl auto-hdr-pick`: enable Auto HDR for an application (matched by app-id).
//!
//! The generated window rule points at a per-application copy of the embedded
//! `auto-hdr.glsl` template with the chosen reference luminance baked in. Running
//! it again on the same app changes the reference; the generated rule replaces the
//! previous one because the KDL include is regenerated from the JSON state.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value, json};

const TEMPLATE: &str = include_str!("auto-hdr.glsl");

pub fn run(args: &[String]) -> i32 {
    let (app_id, reference) = match parse_args(args) {
        Invocation::Help => {
            eprintln!("usage: loomctl auto-hdr-pick [--app-id ID] [--reference NITS]");
            return 0;
        }
        Invocation::Error(message) => {
            eprintln!("loomctl auto-hdr-pick: {message}");
            return 2;
        }
        Invocation::Run { app_id, reference } => (app_id, reference),
    };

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
    Help,
    Error(String),
}

fn parse_args(args: &[String]) -> Invocation {
    let mut app_id = None;
    let mut reference = None;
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
            "-h" | "--help" => return Invocation::Help,
            other => return Invocation::Error(format!("unknown argument: {other}")),
        }
        index += 1;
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
        let state_home = xdg("XDG_STATE_HOME", ".local/state");
        let config_dir = config_home.join("loom-niri");
        Self {
            rule_file: config_dir.join("cfg/auto-hdr.kdl"),
            shader_dir: config_dir.join("shaders"),
            state_file: state_home.join("loom/auto-hdr.json"),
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
    write_atomic(&paths.state_file, &(state + "\n"))?;

    let mut kdl = String::from("// Generated by loom-auto-hdr-pick. Edit through the helper.\n");
    for (app, value) in rules.as_object().into_iter().flatten() {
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
    write_atomic(&paths.rule_file, &kdl)?;

    Ok(Applied {
        rule_file: paths.rule_file.clone(),
        shader_path,
        reference,
    })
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
}
