use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use companion_core::{Registry, Request, Response};
use companion_daemon::{bind, build_runtime, serve_stream_with_events, socket_default};

const USAGE: &str = "loom-companion-daemon [--socket PATH] [--config PATH] [--once] [--no-track]\n\n\
     One daemon serving parking, automation, hooks, system, windows, idle, rotate and optional adapters over a Unix socket.\n\n\
     Options:\n\
     \x20 --socket PATH  Override the socket path (default: $XDG_RUNTIME_DIR/loom-companion.sock)\n\
     \x20 --config PATH  Config file (default: $XDG_CONFIG_HOME/loom-companion/config.json)\n\
     \x20 --once         Serve a single connection and exit (useful for tests)\n\
     \x20 --no-track     Do not subscribe to the niri event stream\n\
     \x20 --help, -h     Show this help\n\
     \x20 --version, -V  Print the version\n\n\
     Examples:\n\
     \x20 loom-companion-daemon\n\
     \x20 loom-companion-daemon --config ~/.config/loom-companion/config.json\n\
     \x20 loom-companion-daemon --once --socket /tmp/loom-test.sock\n";

/// Bounded queue between the niri tracker and window-rule dispatch.
///
/// Rule steps can round-trip to niri or run a command, so they must not block
/// event tracking. When the worker falls this far behind, further events are
/// dropped with a log line instead of stalling the tracker.
const WINDOW_RULE_QUEUE: usize = 128;

fn usage() -> &'static str {
    USAGE
}

fn main() -> ExitCode {
    let mut socket: Option<PathBuf> = None;
    let mut config: Option<PathBuf> = None;
    let mut once = false;
    let mut track = true;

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
            "--config" => match args.next() {
                Some(path) => config = Some(PathBuf::from(path)),
                None => {
                    eprintln!("--config needs a path");
                    return ExitCode::FAILURE;
                }
            },
            "--once" => once = true,
            "--no-track" => track = false,
            "--version" | "-V" => {
                println!("{} {}", env!("CARGO_BIN_NAME"), env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                print!("{}", usage());
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unexpected argument `{other}`\n\n{}", usage());
                return ExitCode::FAILURE;
            }
        }
    }

    let socket = socket.unwrap_or_else(socket_default);
    let config = config.unwrap_or_else(companion_core::config_path);
    match run(&socket, &config, once, track) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("loom-companion-daemon: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    socket: &std::path::Path,
    config_path: &std::path::Path,
    once: bool,
    track: bool,
) -> std::io::Result<()> {
    let activity = companion_idle::ActivityClock::new();
    let mut runtime = build_runtime(socket, activity.clone())?;
    runtime
        .apply_config(config_path)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let companion_daemon::Runtime {
        registry,
        parking,
        adapters,
        bus,
        swallow,
        plugins,
        minimized,
        ..
    } = runtime;
    adapters.start_worker();
    if track && let Some(niri_socket) = companion_niri::socket_from_env() {
        let parking = parking.clone();
        let tracker_socket = niri_socket.clone();
        let tracker_adapters = adapters.clone();
        // Rule steps can round-trip to niri or run a command, so dispatch runs
        // on its own worker. A full queue drops events instead of stalling the
        // tracker (and its event stream).
        let (rule_sender, rule_receiver) = std::sync::mpsc::sync_channel(WINDOW_RULE_QUEUE);
        let rule_registry = registry.shared_handle();
        std::thread::spawn(move || {
            while let Ok(params) = rule_receiver.recv() {
                if let Err(err) = rule_registry.call("rules", "run", &params) {
                    eprintln!("loom-companion-daemon: window-triggered rule failed: {err}");
                }
            }
        });
        std::thread::spawn(move || {
            companion_niri::run_tracker_with_observer(
                tracker_socket,
                parking,
                swallow,
                || tracker_adapters.reset_niri(),
                |event| {
                    // Keep the last-minimized stack in step with the stream
                    // before adapters and rules see the event.
                    minimized.observe(event);
                    tracker_adapters.niri_event(event);
                },
                move |kind, window| {
                    let window_state = match serde_json::to_value(window) {
                        Ok(window_state) => window_state,
                        Err(err) => {
                            eprintln!("loom-companion-daemon: cannot encode window event: {err}");
                            return;
                        }
                    };
                    let params = serde_json::json!({
                        "event": kind.as_str(),
                        "window_state": window_state,
                    });
                    match rule_sender.try_send(params) {
                        Ok(()) => {}
                        Err(std::sync::mpsc::TrySendError::Full(_)) => {
                            eprintln!(
                                "loom-companion-daemon: window rule queue full; dropping {}",
                                kind.as_str()
                            );
                        }
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {}
                    }
                },
            );
        });
        // A second, read-only subscription marks focus/window/workspace events
        // as idle activity. niri serves each connection independently.
        std::thread::spawn(move || companion_idle::run_activity_stream(niri_socket, activity));
    }
    let registry = std::sync::Arc::new(registry);
    let listener = bind(socket)?;
    eprintln!(
        "loom-companion-daemon {} listening on {}",
        companion_core::VERSION,
        socket.display()
    );

    if once {
        let (stream, _) = listener.accept()?;
        let served = serve_stream_with_events(stream, &registry, Some(&bus));
        companion_daemon::shutdown_plugins(&plugins);
        return served;
    }

    // Timer loops make idle timeouts and auto-rotation autonomous. Both
    // contexts are inert until configured; a disabled policy returns before
    // probing, so these loops stay cheap.
    spawn_ticker(registry.clone(), "idle", "tick", Duration::from_secs(5));
    spawn_ticker(registry.clone(), "rotate", "tick", Duration::from_secs(1));
    spawn_ticker(
        registry.clone(),
        "screentime",
        "tick",
        Duration::from_secs(1),
    );

    // SIGINT/SIGTERM end the accept loop so the plugins are unloaded on a
    // normal shutdown, not only under `--once`.
    let shutdown = companion_daemon::Shutdown::install()?;
    loop {
        match shutdown.accept(&listener) {
            Ok(Some(stream)) => {
                let registry = registry.clone();
                let bus = bus.clone();
                std::thread::spawn(move || {
                    if let Err(err) = serve_stream_with_events(stream, &registry, Some(&bus)) {
                        eprintln!("loom-companion-daemon: connection error: {err}");
                    }
                });
            }
            Ok(None) => break,
            Err(err) => eprintln!("loom-companion-daemon: accept error: {err}"),
        }
    }
    eprintln!("loom-companion-daemon: shutting down");
    companion_daemon::shutdown_plugins(&plugins);
    Ok(())
}

/// Calls one namespace action on an interval, logging only errors.
fn spawn_ticker(
    registry: Arc<Registry>,
    namespace: &'static str,
    action: &'static str,
    interval: Duration,
) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(interval);
            let response = registry.handle(Request::Call {
                namespace: namespace.to_owned(),
                action: action.to_owned(),
                params: serde_json::json!({}),
                id: None,
            });
            if let Response::Error { message, .. } = response {
                eprintln!("loom-companion-daemon: {namespace}.{action}: {message}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::USAGE;

    #[test]
    fn usage_lists_every_option() {
        for option in [
            "--socket",
            "--config",
            "--once",
            "--no-track",
            "--help",
            "--version",
        ] {
            assert!(USAGE.contains(option), "missing option {option}");
        }
    }
}
