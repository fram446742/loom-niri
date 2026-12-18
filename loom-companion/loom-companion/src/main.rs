//! `loom-companion`: a small client for the `loom-companion` socket.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

use companion_core::{Request, Response};

fn usage() -> &'static str {
    "loom-companion [--socket PATH] [--id N] [--dry-run] <command> [args...]\n\n\
     A small client for the loom-companion socket.\n\n\
     Commands:\n\
     \x20 list                                List namespaces and actions\n\
     \x20 describe                            Protocol version and full action schema\n\
     \x20 status                              Daemon status\n\
     \x20 call <namespace> <action> [json]    Call an action (json defaults to {})\n\
     \x20 explain <rules|windows|adapters|...> [json]\n\
     \x20                                     Explain matches without acting\n\
     \x20 stage <list|pick|restore|activate|toggle|stage> [id] [--pick]\n\
     \x20   [--menu CMD] [--timeout-ms N]     Stage shortcuts; restore without an\n\
     \x20                                     id (or with --pick) opens the picker\n\
     \x20 history [limit]                     Show recent rule/automation runs\n\
     \x20 config <show|validate|reload> [json]\n\
     \x20                                     Inspect or reload the config file\n\
     \x20 subscribe [topic ...]               Stream events until interrupted\n\n\
     Options:\n\
     \x20 --socket PATH  Socket path (default: $XDG_RUNTIME_DIR/loom-companion.sock)\n\
     \x20 --id N         Echo this request id on the response\n\
     \x20 --dry-run      Add `dry_run: true` to call/explain params\n\
     \x20 --help, -h     Show this help\n\
     \x20 --version, -V  Print the version\n\n\
     Examples:\n\
     \x20 loom-companion status\n\
     \x20 loom-companion call automation run '{\"name\":\"focus\"}'\n\
     \x20 loom-companion explain windows '{\"app_id\":\"firefox\"}'\n\
     \x20 loom-companion subscribe park restore\n"
}

#[derive(Debug, Clone, Default)]
struct Options {
    id: Option<u64>,
    dry_run: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Command {
    Request(Request),
    Subscribe { events: Vec<String> },
}

fn add_dry_run(params: serde_json::Value) -> Result<serde_json::Value, String> {
    match params {
        serde_json::Value::Null => Ok(serde_json::json!({ "dry_run": true })),
        serde_json::Value::Object(mut object) => {
            object.insert("dry_run".to_owned(), serde_json::json!(true));
            Ok(serde_json::Value::Object(object))
        }
        other => Err(format!("--dry-run needs object params, got `{other}`")),
    }
}

fn explain_params(json: Option<&String>, options: &Options) -> Result<serde_json::Value, String> {
    let params = match json {
        Some(text) => {
            serde_json::from_str(text).map_err(|err| format!("invalid params JSON: {err}"))?
        }
        None => serde_json::json!({}),
    };
    if options.dry_run {
        add_dry_run(params)
    } else {
        Ok(params)
    }
}

fn build_command(args: &[String], options: &Options) -> Result<Command, String> {
    let call = |namespace: &str, action: &str, params: serde_json::Value| {
        let params = if options.dry_run {
            add_dry_run(params)?
        } else {
            params
        };
        Ok(Command::Request(Request::Call {
            namespace: namespace.to_owned(),
            action: action.to_owned(),
            params,
            id: options.id,
        }))
    };

    match args {
        [command] if command == "list" => Ok(Command::Request(Request::List)),
        [command] if command == "describe" => Ok(Command::Request(Request::Describe)),
        [command] if command == "status" => Ok(Command::Request(Request::Status)),
        [command, namespace, action] if command == "call" => {
            call(namespace, action, serde_json::json!({}))
        }
        [command, namespace, action, params] if command == "call" => {
            let params = serde_json::from_str(params)
                .map_err(|err| format!("invalid params JSON: {err}"))?;
            call(namespace, action, params)
        }
        [command, target] if command == "explain" => {
            let action = if target == "windows" {
                "find"
            } else {
                "explain"
            };
            let params = explain_params(None, options)?;
            call(target, action, params)
        }
        [command, target, params] if command == "explain" => {
            let action = if target == "windows" {
                "find"
            } else {
                "explain"
            };
            let params = explain_params(Some(params), options)?;
            call(target, action, params)
        }
        [command, rest @ ..] if command == "stage" => {
            let mut action: Option<String> = None;
            let mut window: Option<u64> = None;
            let mut pick = false;
            let mut menu: Option<String> = None;
            let mut timeout_ms: Option<u64> = None;
            let mut args = rest.iter();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "list" | "pick" | "restore" | "activate" | "unstage" | "toggle" | "stage"
                    | "add" => action = Some(arg.clone()),
                    "--pick" => pick = true,
                    "--menu" => {
                        menu = Some(
                            args.next()
                                .ok_or_else(|| "--menu needs a command".to_owned())?
                                .clone(),
                        )
                    }
                    "--timeout-ms" => {
                        let value = args
                            .next()
                            .ok_or_else(|| "--timeout-ms needs a value".to_owned())?;
                        timeout_ms =
                            Some(value.parse().map_err(|_| {
                                format!("--timeout-ms needs an integer, got `{value}`")
                            })?)
                    }
                    other => {
                        let id: u64 = other
                            .parse()
                            .map_err(|_| format!("invalid stage argument `{other}`"))?;
                        if window.replace(id).is_some() {
                            return Err("stage takes at most one window id".to_owned());
                        }
                    }
                }
            }
            let action = action.ok_or_else(|| {
                "stage needs a subcommand: list, pick, restore, activate, toggle or stage"
                    .to_owned()
            })?;
            if !matches!(action.as_str(), "pick" | "restore")
                && (menu.is_some() || timeout_ms.is_some())
            {
                return Err(
                    "--menu/--timeout-ms only apply to `stage pick` or `stage restore`".to_owned(),
                );
            }
            if action == "restore" && window.is_some() && (menu.is_some() || timeout_ms.is_some()) {
                return Err(
                    "--menu/--timeout-ms only apply to a picker restore; omit the window or pass \
                     --pick"
                        .to_owned(),
                );
            }
            let window_params = || match window {
                Some(window) => serde_json::json!({ "window": window }),
                None => serde_json::json!({}),
            };
            match action.as_str() {
                "list" => call("stage", "list", serde_json::json!({})),
                "stage" | "add" => call("stage", "stage", window_params()),
                "toggle" => call("stage", "toggle", window_params()),
                "activate" | "unstage" => call("stage", "activate", window_params()),
                _ if action == "restore" && !pick && window.is_some() => {
                    call("stage", "activate", window_params())
                }
                _ => {
                    let mut params = serde_json::Map::new();
                    if let Some(menu) = menu {
                        params.insert("menu".to_owned(), serde_json::json!(menu));
                    }
                    if let Some(timeout_ms) = timeout_ms {
                        params.insert("timeout_ms".to_owned(), serde_json::json!(timeout_ms));
                    }
                    call("stage", "pick", serde_json::Value::Object(params))
                }
            }
        }
        [command] if command == "history" => call("history", "list", serde_json::json!({})),
        [command, limit] if command == "history" => {
            let limit: u64 = limit
                .parse()
                .map_err(|_| format!("history limit must be an integer, got `{limit}`"))?;
            call("history", "list", serde_json::json!({ "limit": limit }))
        }
        [command, sub] if command == "config" => call("config", sub, serde_json::json!({})),
        [command, sub, params] if command == "config" => {
            let params = serde_json::from_str(params)
                .map_err(|err| format!("invalid params JSON: {err}"))?;
            call("config", sub, params)
        }
        [command, topics @ ..] if command == "subscribe" => Ok(Command::Subscribe {
            events: topics.to_vec(),
        }),
        [] => Err("missing command".to_owned()),
        other => Err(format!("invalid arguments: {other:?}")),
    }
}

fn main() -> ExitCode {
    let mut socket = None;
    let mut options = Options::default();
    let mut rest = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => match args.next() {
                Some(path) => socket = Some(PathBuf::from(path)),
                None => {
                    eprintln!("--socket needs a path");
                    return ExitCode::FAILURE;
                }
            },
            "--id" => match args.next() {
                Some(id) => match id.parse() {
                    Ok(id) => options.id = Some(id),
                    Err(_) => {
                        eprintln!("--id needs an integer, got `{id}`");
                        return ExitCode::FAILURE;
                    }
                },
                None => {
                    eprintln!("--id needs a value");
                    return ExitCode::FAILURE;
                }
            },
            "--dry-run" => options.dry_run = true,
            "--version" | "-V" => {
                println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                print!("{}", usage());
                return ExitCode::SUCCESS;
            }
            other => rest.push(other.to_owned()),
        }
    }

    if options.dry_run && !matches!(rest.first().map(String::as_str), Some("call" | "explain")) {
        eprintln!("--dry-run is only valid with `call` or `explain`");
        return ExitCode::FAILURE;
    }

    let command = match build_command(&rest, &options) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("loom-companion: {err}\n\n{}", usage());
            return ExitCode::FAILURE;
        }
    };

    let socket = socket.unwrap_or_else(companion_core::socket_path);
    match command {
        Command::Request(request) => match send(&socket, &request) {
            Ok(response) => {
                println!("{}", serde_json::to_string_pretty(&response).unwrap());
                match response {
                    Response::Error { .. } => ExitCode::FAILURE,
                    _ => ExitCode::SUCCESS,
                }
            }
            Err(err) => {
                eprintln!("loom-companion: {err}");
                ExitCode::FAILURE
            }
        },
        Command::Subscribe { events } => match subscribe(&socket, events) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("loom-companion: {err}");
                ExitCode::FAILURE
            }
        },
    }
}

fn connect(
    socket: &std::path::Path,
    read_timeout: Option<std::time::Duration>,
) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let stream = UnixStream::connect(socket)
        .map_err(|err| format!("cannot connect to {}: {err}", socket.display()))?;
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(10)))
        .map_err(|err| format!("cannot set write timeout: {err}"))?;
    if let Some(timeout) = read_timeout {
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|err| format!("cannot set read timeout: {err}"))?;
    }
    let reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|err| format!("cannot clone socket: {err}"))?,
    );
    Ok((stream, reader))
}

fn write_request(writer: &mut UnixStream, request: &Request) -> Result<(), String> {
    let body = serde_json::to_string(request).map_err(|err| format!("encode: {err}"))?;
    writer
        .write_all(body.as_bytes())
        .and_then(|()| writer.write_all(b"\n"))
        .and_then(|()| writer.flush())
        .map_err(|err| format!("write: {err}"))
}

fn send(socket: &std::path::Path, request: &Request) -> Result<Response, String> {
    let (mut writer, mut reader) = connect(socket, Some(std::time::Duration::from_secs(10)))?;
    write_request(&mut writer, request)?;

    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|err| format!("read: {err}"))?;
    if line.trim().is_empty() {
        return Err("daemon closed the connection without a response".to_owned());
    }
    serde_json::from_str(line.trim()).map_err(|err| format!("invalid response: {err}"))
}

/// Streams subscription events until the daemon closes the connection.
fn subscribe(socket: &std::path::Path, events: Vec<String>) -> Result<(), String> {
    let (mut writer, reader) = connect(socket, None)?;
    write_request(&mut writer, &Request::Subscribe { events, id: None })?;
    for line in reader.lines() {
        let line = line.map_err(|err| format!("read: {err}"))?;
        if line.trim().is_empty() {
            continue;
        }
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(args: &[&str]) -> Command {
        build_command(
            &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
            &Options::default(),
        )
        .unwrap()
    }

    fn call(namespace: &str, action: &str, params: serde_json::Value) -> Command {
        Command::Request(Request::Call {
            namespace: namespace.into(),
            action: action.into(),
            params,
            id: None,
        })
    }

    #[test]
    fn builds_requests_with_default_and_explicit_params() {
        assert_eq!(command(&["list"]), Command::Request(Request::List));
        assert_eq!(command(&["status"]), Command::Request(Request::Status));
        assert_eq!(
            command(&["call", "system", "ping"]),
            call("system", "ping", serde_json::json!({}))
        );
        assert_eq!(
            command(&["call", "parking", "park", r#"{"id":"x"}"#]),
            call("parking", "park", serde_json::json!({ "id": "x" }))
        );
        assert!(build_command(&[], &Options::default()).is_err());
        assert!(build_command(&["nope".to_owned()], &Options::default()).is_err());
    }

    #[test]
    fn request_ids_are_attached_to_calls() {
        let options = Options {
            id: Some(9),
            dry_run: false,
        };
        match build_command(&["status".to_owned()], &options).unwrap() {
            Command::Request(Request::Status) => {}
            other => panic!("unexpected: {other:?}"),
        }
        match build_command(
            &["call".to_owned(), "system".to_owned(), "ping".to_owned()],
            &options,
        )
        .unwrap()
        {
            Command::Request(Request::Call { id, .. }) => assert_eq!(id, Some(9)),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn explain_maps_rules_and_windows_to_existing_actions() {
        assert_eq!(
            command(&["explain", "rules"]),
            call("rules", "explain", serde_json::json!({}))
        );
        assert_eq!(
            command(&["explain", "windows", r#"{"app_id":"firefox"}"#]),
            call(
                "windows",
                "find",
                serde_json::json!({ "app_id": "firefox" })
            )
        );
        assert_eq!(
            command(&["explain", "adapters", r#"{"event":"workspace-activated"}"#]),
            call(
                "adapters",
                "explain",
                serde_json::json!({ "event": "workspace-activated" })
            )
        );
    }

    #[test]
    fn dry_run_adds_the_flag_to_call_and_explain_params() {
        let options = Options {
            id: None,
            dry_run: true,
        };
        match build_command(
            &[
                "call".to_owned(),
                "automation".to_owned(),
                "run".to_owned(),
                r#"{"name":"focus"}"#.to_owned(),
            ],
            &options,
        )
        .unwrap()
        {
            Command::Request(Request::Call { params, .. }) => {
                assert_eq!(params["dry_run"], true);
                assert_eq!(params["name"], "focus");
            }
            other => panic!("unexpected: {other:?}"),
        }
        match build_command(&["explain".to_owned(), "windows".to_owned()], &options).unwrap() {
            Command::Request(Request::Call { params, .. }) => {
                assert_eq!(params["dry_run"], true);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn stage_shortcuts_map_to_stage_calls() {
        assert_eq!(
            command(&["stage", "list"]),
            call("stage", "list", serde_json::json!({}))
        );
        assert_eq!(
            command(&["stage", "stage", "7"]),
            call("stage", "stage", serde_json::json!({ "window": 7 }))
        );
        assert_eq!(
            command(&["stage", "toggle", "7"]),
            call("stage", "toggle", serde_json::json!({ "window": 7 }))
        );
        assert_eq!(
            command(&["stage", "restore", "7"]),
            call("stage", "activate", serde_json::json!({ "window": 7 }))
        );
        // No window (or an explicit --pick) opens the picker.
        assert_eq!(
            command(&["stage", "restore"]),
            call("stage", "pick", serde_json::json!({}))
        );
        assert_eq!(
            command(&["stage", "restore", "--pick"]),
            call("stage", "pick", serde_json::json!({}))
        );
        assert_eq!(
            command(&["stage", "pick", "--menu", "fzf", "--timeout-ms", "500"]),
            call(
                "stage",
                "pick",
                serde_json::json!({ "menu": "fzf", "timeout_ms": 500 })
            )
        );
        assert!(
            build_command(
                &["stage".to_owned(), "pick".to_owned(), "--menu".to_owned()],
                &Options::default()
            )
            .is_err()
        );
        assert!(
            build_command(
                &[
                    "stage".to_owned(),
                    "list".to_owned(),
                    "--menu".to_owned(),
                    "fzf".to_owned()
                ],
                &Options::default()
            )
            .is_err()
        );
        // An id-based restore cannot use the picker options.
        assert!(
            build_command(
                &[
                    "stage".to_owned(),
                    "restore".to_owned(),
                    "7".to_owned(),
                    "--menu".to_owned(),
                    "fzf".to_owned()
                ],
                &Options::default()
            )
            .is_err()
        );
        assert!(
            build_command(
                &[
                    "stage".to_owned(),
                    "restore".to_owned(),
                    "7".to_owned(),
                    "--timeout-ms".to_owned(),
                    "5".to_owned()
                ],
                &Options::default()
            )
            .is_err()
        );
    }

    #[test]
    fn usage_lists_every_command_and_option() {
        let text = usage();
        for command in [
            "list",
            "describe",
            "status",
            "call",
            "explain",
            "history",
            "config",
            "subscribe",
        ] {
            assert!(text.contains(command), "missing command {command}");
        }
        for option in ["--socket", "--id", "--dry-run", "--help", "--version"] {
            assert!(text.contains(option), "missing option {option}");
        }
    }

    #[test]
    fn history_config_and_subscribe_commands() {
        assert_eq!(
            command(&["history", "5"]),
            call("history", "list", serde_json::json!({ "limit": 5 }))
        );
        assert_eq!(
            command(&["config", "show"]),
            call("config", "show", serde_json::json!({}))
        );
        assert_eq!(
            command(&["config", "validate", r#"{"config":{}}"#]),
            call("config", "validate", serde_json::json!({ "config": {} }))
        );
        assert_eq!(
            command(&["subscribe", "park", "restore"]),
            Command::Subscribe {
                events: vec!["park".into(), "restore".into()]
            }
        );
    }
}
