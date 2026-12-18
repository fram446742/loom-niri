use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use loom_wallpaper::backend::{Backend, Selection, select};
use loom_wallpaper::geom::{Color, Fit};
use loom_wallpaper::native::{self, Mode};
use loom_wallpaper::schedule::{Easing, Playlist, TransitionSpec};
use loom_wallpaper::{
    Scene, Store, apply_once, command_template, session_name, state_path, watch, workspace_plan,
};

fn usage() -> &'static str {
    "loom-wallpaper [--socket PATH] [--backend=auto|native|command] [--session NAME] <command>\n\n\
     Commands:\n\
       scene set <scene> <workspace|default> <image>\n\
       scene unset <scene> <workspace|default>  Remove an image from a scene\n\
       scene create <scene>          Create an empty scene\n\
       scene rename <old> <new>      Rename a scene (active/bindings follow)\n\
       scene duplicate <src> <dst>   Copy a scene under a new name\n\
       scene use <scene>             Make a scene the global active one\n\
       scene disable                 Clear the active scene (native paints the fallback colour)\n\
       scene session <session> <scene>  Bind a scene to a session name\n\
       scene fit <scene> <cover|contain|stretch|tile>\n\
       scene backdrop <scene> <#RRGGBB[AA]|none>\n\
       scene color <scene> space <srgb|display-p3|bt2020>\n\
       scene color <scene> transfer <srgb|extended-srgb|pq|hlg|linear>\n\
       scene color <scene> depth <8|10>\n\
       scene color <scene> alpha <true|false>\n\
       scene icc <scene> <path|none>  ICC source profile for native image pixels\n\
       scene playlist <scene> [--for <target>] add|remove <image>\n\
       scene playlist <scene> [--for <target>] move <from> <to>  1-based positions\n\
       scene playlist <scene> [--for <target>] list\n\
       scene playlist <scene> [--for <target>] interval <seconds>\n\
       scene playlist <scene> [--for <target>] shuffle <on|off>\n\
       scene playlist <scene> [--for <target>] clear  Remove the playlist\n\
       scene rule <scene> add <HH:MM> <HH:MM> <image>\n\
       scene rule <scene> remove <index>   1-based index from `list`\n\
       scene rule <scene> list\n\
       scene transition <scene> <milliseconds|none> [linear|in|out|in-out]\n\
       scene random <scene> <on|off>\n\
       scene session <session> none  Remove a session binding\n\
       scene list\n\
       scene show <scene>\n\
       scene export <scene> [path]   Print (or write) scene JSON\n\
       scene import <path> [name]    Import scene JSON\n\
       scene delete <scene>\n\
       enable [--dry-run]            Paint scenes again after `disable`\n\
       disable [--dry-run]           Stop painting and release surfaces (keeps scenes)\n\
       fallback <#RRGGBB[AA]|none> [--dry-run]   Colour for outputs without an image\n\
       apply [--dry-run]             Apply now; native starts a background renderer and returns\n\
       stop                          Stop the background native renderer started by apply\n\
       watch [--dry-run]             Follow niri and reapply on focus changes\n\
       status                        Show the active scene, mappings and backend\n\n\
     Backends:\n\
       auto     native when the compositor supports layer-shell, else command (default)\n\
       native   built-in wlr-layer-shell background renderer (no external program)\n\
       command  external command template per output, from $LOOM_WALLPAPER_COMMAND\n\
                (default `swaybg -i {image}`) with {image}, {workspace} and {output}\n\n\
     $LOOM_WALLPAPER_BACKEND sets the default backend; --socket defaults to $NIRI_SOCKET.\n\
     apply (native) returns after (re)starting one background renderer; repeated\n\
     applies replace it and `stop` ends it. `watch` stays in the foreground.\n\
     --session overrides $LOOM_WALLPAPER_SESSION / $LOOM_SESSION_CONTEXT for\n\
     per-session scene selection.\n\
     --for targets one playlist key: workspace:<name>, output:<connector>,\n\
     output:<connector>/workspace:<name> or default (a bare key is a workspace).\n\
     fit, backdrop, color and icc are native-backend settings; playlist, rule\n\
     and random resolve for both backends; transitions belong to the native\n\
     renderer. --help, -h shows this help; --version, -V prints the version.\n\
     Examples: loom-wallpaper scene use dusk; loom-wallpaper apply;\n\
     loom-wallpaper scene playlist dusk --for output:DP-1 interval 300."
}

fn main() -> ExitCode {
    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("loom-wallpaper: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_cli() -> Result<(), String> {
    let mut socket = std::env::var_os("NIRI_SOCKET").map(PathBuf::from);
    let mut dry_run = false;
    let mut worker = false;
    let mut backend = None;
    let mut session = session_name();
    let mut args = Vec::new();
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--socket" => {
                socket = Some(PathBuf::from(
                    iter.next()
                        .ok_or_else(|| "--socket needs a path".to_owned())?,
                ))
            }
            "--session" => {
                session = Some(
                    iter.next()
                        .ok_or_else(|| "--session needs a name".to_owned())?,
                );
            }
            "--backend" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--backend needs auto, native or command".to_owned())?;
                backend = Some(Backend::parse(&value)?);
            }
            "--dry-run" => dry_run = true,
            // Private: the background child spawned by a detached `apply`.
            "--apply-worker" => worker = true,
            "--version" | "-V" => {
                println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                print!("{}", usage());
                return Ok(());
            }
            other if other.starts_with("--backend=") => {
                backend = Some(Backend::parse(&other["--backend=".len()..])?);
            }
            // Command-specific flag: keep it (and its value) in the positional
            // arguments for the `scene playlist` handler.
            "--for" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--for needs a target".to_owned())?;
                args.push("--for".to_owned());
                args.push(value);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option `{other}`\n\n{}", usage()));
            }
            _ => args.push(arg),
        }
    }
    let Some(command) = args.first().cloned() else {
        return Err(format!("missing command\n\n{}", usage()));
    };
    if args.iter().any(|arg| arg == "--for")
        && !(command == "scene" && args.get(1).map(String::as_str) == Some("playlist"))
    {
        return Err(format!(
            "`--for` is only valid for `scene playlist`\n\n{}",
            usage()
        ));
    }

    let state = std::env::var_os("LOOM_WALLPAPER_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(state_path);
    let mut store = Store::load(&state).map_err(|err| format!("cannot load state: {err}"))?;
    let socket = || {
        match socket.clone() {
            Some(path) => Ok(path),
            // No active scene applies nothing, so a GUI-launched detached
            // `apply`/`watch` works even without $NIRI_SOCKET (historical).
            None if store.scene_for_session(session.as_deref()).is_none() => Ok(PathBuf::new()),
            // Suspended with a configured scene: `apply` has nothing to draw,
            // but `watch` still needs a real socket to reconnect when niri
            // returns and the store is re-enabled.
            None if command == "apply" && !store.enabled => Ok(PathBuf::new()),
            None => Err("NIRI_SOCKET is not set; run inside niri or pass --socket".to_owned()),
        }
    };

    match command.as_str() {
        "scene" => {
            let sub = args
                .get(1)
                .ok_or_else(|| "scene needs a command (set, use, list, show, create, rename, duplicate, delete, …)".to_owned())?;
            match sub.as_str() {
                "set" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene set needs a scene name".to_owned())?;
                    let key = args
                        .get(3)
                        .ok_or_else(|| "scene set needs `<workspace|default>`".to_owned())?;
                    let image = args
                        .get(4)
                        .ok_or_else(|| "scene set needs an image path".to_owned())?;
                    if image.trim().is_empty() {
                        return Err("scene image must not be empty".to_owned());
                    }
                    let scene = store.scenes.entry(name.clone()).or_default();
                    if key == "default" {
                        scene.default = Some(image.clone());
                    } else {
                        scene.wallpapers.insert(key.clone(), image.clone());
                    }
                    store
                        .save(&state)
                        .map_err(|err| format!("cannot save state: {err}"))?;
                    println!(
                        "{}",
                        serde_json::json!({ "scene": name, "workspace": key, "image": image })
                    );
                }
                "use" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene use needs a scene name".to_owned())?;
                    if !store.scenes.contains_key(name) {
                        return Err(format!("unknown scene `{name}`"));
                    }
                    store.active = Some(name.clone());
                    store
                        .save(&state)
                        .map_err(|err| format!("cannot save state: {err}"))?;
                    println!("{}", serde_json::json!({ "active": name }));
                }
                "disable" => {
                    store.active = None;
                    store
                        .save(&state)
                        .map_err(|err| format!("cannot save state: {err}"))?;
                    println!("{}", serde_json::json!({ "active": null }));
                }
                "unset" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene unset needs a scene name".to_owned())?;
                    let key = args
                        .get(3)
                        .ok_or_else(|| "scene unset needs `<workspace|default>`".to_owned())?;
                    let scene = store
                        .scenes
                        .get_mut(name)
                        .ok_or_else(|| format!("unknown scene `{name}`"))?;
                    if key == "default" {
                        scene.default = None;
                    } else {
                        scene.wallpapers.remove(key);
                    }
                    store
                        .save(&state)
                        .map_err(|err| format!("cannot save state: {err}"))?;
                    println!(
                        "{}",
                        serde_json::json!({ "scene": name, "workspace": key, "removed": true })
                    );
                }
                "session" => {
                    let session = args
                        .get(2)
                        .ok_or_else(|| "scene session needs a session name".to_owned())?;
                    let scene = args.get(3).ok_or_else(|| {
                        "scene session needs a scene name or `none` to unbind".to_owned()
                    })?;
                    if scene.eq_ignore_ascii_case("none") {
                        store.session_scenes.remove(session);
                    } else {
                        store.use_scene_for_session(session, scene)?;
                    }
                    store
                        .save(&state)
                        .map_err(|err| format!("cannot save state: {err}"))?;
                    println!(
                        "{}",
                        serde_json::json!({ "session": session, "scene": scene })
                    );
                }
                "fit" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene fit needs a scene name".to_owned())?;
                    let text = args.get(3).ok_or_else(|| {
                        "scene fit needs cover, contain, stretch or tile".to_owned()
                    })?;
                    let fit = parse_fit(text)?;
                    edit_scene(&mut store, name)?.fit = fit;
                    save_store(&store, &state)?;
                    println!(
                        "{}",
                        serde_json::json!({ "scene": name, "fit": fit.as_str() })
                    );
                }
                "backdrop" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene backdrop needs a scene name".to_owned())?;
                    let text = args.get(3).ok_or_else(|| {
                        "scene backdrop needs #RRGGBB, #RRGGBBAA or none".to_owned()
                    })?;
                    let backdrop = parse_backdrop(text)?;
                    edit_scene(&mut store, name)?.backdrop = backdrop;
                    save_store(&store, &state)?;
                    println!(
                        "{}",
                        serde_json::json!({ "scene": name, "backdrop": backdrop })
                    );
                }
                "color" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene color needs a scene name".to_owned())?;
                    let field = args.get(3).ok_or_else(|| {
                        "scene color needs space, transfer, depth or alpha".to_owned()
                    })?;
                    let value = args
                        .get(4)
                        .ok_or_else(|| "scene color needs a value".to_owned())?;
                    let scene = edit_scene(&mut store, name)?;
                    scene.color.set(field, value)?;
                    let spec = scene.color;
                    save_store(&store, &state)?;
                    println!("{}", serde_json::json!({ "scene": name, "color": spec }));
                }
                "icc" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene icc needs a scene name".to_owned())?;
                    let value = args
                        .get(3)
                        .ok_or_else(|| "scene icc needs a profile path or none".to_owned())?;
                    let icc = if value.eq_ignore_ascii_case("none") {
                        None
                    } else {
                        let path = PathBuf::from(value);
                        if let Err(err) = loom_wallpaper::color::IccProfile::load(&path) {
                            return Err(format!("ICC profile rejected: {err}"));
                        }
                        Some(path)
                    };
                    edit_scene(&mut store, name)?.icc = icc.clone();
                    save_store(&store, &state)?;
                    println!("{}", serde_json::json!({ "scene": name, "icc": icc }));
                }
                "playlist" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene playlist needs a scene name".to_owned())?;
                    let (target, action, args) = parse_playlist_args(&args, 3)?;
                    let value = edit_playlist(&mut store, name, target, action, &args)?;
                    // `list` only reads, like it always did.
                    if action != "list" {
                        save_store(&store, &state)?;
                    }
                    println!("{value}");
                }
                "rule" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene rule needs a scene name".to_owned())?;
                    let action = args
                        .get(3)
                        .ok_or_else(|| "scene rule needs add/remove/list".to_owned())?;
                    match action.as_str() {
                        "add" => {
                            let rule = loom_wallpaper::schedule::TimeRule {
                                start: args
                                    .get(4)
                                    .ok_or_else(|| "scene rule add needs a start HH:MM".to_owned())?
                                    .clone(),
                                end: args
                                    .get(5)
                                    .ok_or_else(|| "scene rule add needs an end HH:MM".to_owned())?
                                    .clone(),
                                image: args
                                    .get(6)
                                    .ok_or_else(|| "scene rule add needs an image path".to_owned())?
                                    .clone(),
                            };
                            rule.validate()?;
                            edit_scene(&mut store, name)?.time_rules.push(rule.clone());
                            save_store(&store, &state)?;
                            println!("{}", serde_json::json!({ "scene": name, "rule": rule }));
                        }
                        "remove" => {
                            let text = args.get(4).ok_or_else(|| {
                                "scene rule remove needs a 1-based index".to_owned()
                            })?;
                            let index: usize = text.parse().map_err(|_| {
                                format!("time rule index must be a number, not `{text}`")
                            })?;
                            let scene = edit_scene(&mut store, name)?;
                            if index == 0 || index > scene.time_rules.len() {
                                return Err(format!(
                                    "time rule index {index} is out of range (1..={})",
                                    scene.time_rules.len()
                                ));
                            }
                            let rule = scene.time_rules.remove(index - 1);
                            save_store(&store, &state)?;
                            println!("{}", serde_json::json!({ "scene": name, "removed": rule }));
                        }
                        "list" => {
                            let scene = store
                                .scenes
                                .get(name)
                                .ok_or_else(|| format!("unknown scene `{name}`"))?;
                            println!(
                                "{}",
                                serde_json::json!({
                                    "scene": name,
                                    "time_rules": scene.time_rules,
                                })
                            );
                        }
                        other => return Err(format!("unknown rule command `{other}`")),
                    }
                }
                "transition" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene transition needs a scene name".to_owned())?;
                    let text = args
                        .get(3)
                        .ok_or_else(|| "scene transition needs milliseconds or none".to_owned())?;
                    let scene = edit_scene(&mut store, name)?;
                    let transition =
                        parse_transition(text, args.get(4).map(String::as_str), scene.transition)?;
                    scene.transition = transition;
                    save_store(&store, &state)?;
                    println!(
                        "{}",
                        serde_json::json!({ "scene": name, "transition": transition })
                    );
                }
                "random" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene random needs a scene name".to_owned())?;
                    let text = args
                        .get(3)
                        .ok_or_else(|| "scene random needs on or off".to_owned())?;
                    let random = parse_toggle(text)?;
                    edit_scene(&mut store, name)?.random = random;
                    save_store(&store, &state)?;
                    println!("{}", serde_json::json!({ "scene": name, "random": random }));
                }
                "export" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene export needs a scene name".to_owned())?;
                    let text = store.export_scene(name)?;
                    match args.get(3) {
                        Some(path) => {
                            // Write beside the target and rename, so an
                            // interrupted export cannot truncate the old file.
                            let target = PathBuf::from(path);
                            let tmp = target.with_extension("loom-tmp");
                            std::fs::write(&tmp, format!("{text}\n"))
                                .map_err(|err| format!("cannot write {}: {err}", tmp.display()))?;
                            if let Err(err) = std::fs::rename(&tmp, &target) {
                                let _ = std::fs::remove_file(&tmp);
                                return Err(format!("cannot replace {path}: {err}"));
                            }
                            println!("{}", serde_json::json!({ "exported": name, "path": path }));
                        }
                        None => println!("{text}"),
                    }
                }
                "import" => {
                    let path = args
                        .get(2)
                        .ok_or_else(|| "scene import needs a path".to_owned())?;
                    let text = std::fs::read_to_string(path)
                        .map_err(|err| format!("cannot read {path}: {err}"))?;
                    let name = store.import_scene(&text, args.get(3).map(String::as_str))?;
                    store
                        .save(&state)
                        .map_err(|err| format!("cannot save state: {err}"))?;
                    println!("{}", serde_json::json!({ "imported": name }));
                }
                "list" => {
                    let names: Vec<_> = store.scenes.keys().cloned().collect();
                    println!("{}", serde_json::to_string_pretty(&names).unwrap());
                }
                "show" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene show needs a scene name".to_owned())?;
                    let scene: &Scene = store
                        .scenes
                        .get(name)
                        .ok_or_else(|| format!("unknown scene `{name}`"))?;
                    println!("{}", serde_json::to_string_pretty(scene).unwrap());
                }
                "create" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene create needs a scene name".to_owned())?;
                    let value = create_scene(&mut store, name)?;
                    save_store(&store, &state)?;
                    println!("{value}");
                }
                "rename" => {
                    let old = args.get(2).ok_or_else(|| {
                        "scene rename needs the old and new scene name".to_owned()
                    })?;
                    let new = args.get(3).ok_or_else(|| {
                        "scene rename needs the old and new scene name".to_owned()
                    })?;
                    let value = rename_scene(&mut store, old, new)?;
                    save_store(&store, &state)?;
                    println!("{value}");
                }
                "duplicate" => {
                    let source = args.get(2).ok_or_else(|| {
                        "scene duplicate needs a source and destination name".to_owned()
                    })?;
                    let destination = args.get(3).ok_or_else(|| {
                        "scene duplicate needs a source and destination name".to_owned()
                    })?;
                    let value = duplicate_scene(&mut store, source, destination)?;
                    save_store(&store, &state)?;
                    println!("{value}");
                }
                "delete" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene delete needs a scene name".to_owned())?;
                    store.scenes.remove(name);
                    if store.active.as_deref() == Some(name) {
                        store.active = None;
                    }
                    store.session_scenes.retain(|_, scene| scene != name);
                    store
                        .save(&state)
                        .map_err(|err| format!("cannot save state: {err}"))?;
                    println!("{}", serde_json::json!({ "deleted": name }));
                }
                other => return Err(format!("unknown scene command `{other}`")),
            }
            Ok(())
        }
        "enable" | "disable" => {
            let enabled = command == "enable";
            store.enabled = enabled;
            if !dry_run {
                save_store(&store, &state)?;
            }
            print_json(&serde_json::json!({ "enabled": enabled, "dry_run": dry_run }));
            Ok(())
        }
        "fallback" => {
            let text = args
                .get(1)
                .ok_or_else(|| "fallback needs #RRGGBB, #RRGGBBAA or none".to_owned())?;
            let fallback = parse_backdrop(text)?;
            store.fallback = fallback;
            if !dry_run {
                save_store(&store, &state)?;
            }
            print_json(&serde_json::json!({ "fallback": fallback, "dry_run": dry_run }));
            Ok(())
        }
        "apply" => {
            let requested = requested_backend(backend)?;
            let socket = socket()?;
            if dry_run {
                if requested == Backend::Command {
                    // Keep the original single-workspace dry-run output for the
                    // command backend.
                    let image =
                        apply_once(&socket, &session_store(&store, session.as_deref()), true)?;
                    print_json(&serde_json::json!({
                        "dry_run": true,
                        "backend": requested.as_str(),
                        "image": image,
                        "template": command_template(),
                    }));
                } else {
                    print_plan(
                        requested,
                        &socket,
                        &session_store(&store, session.as_deref()),
                        true,
                        "apply",
                    )?;
                }
                return Ok(());
            }
            let selection = select(requested, native::probe())?;
            if !matches!(selection, Selection::Native) {
                let image = apply_once(&socket, &session_store(&store, session.as_deref()), false)?;
                print_json(&serde_json::json!({
                    "dry_run": false,
                    "backend": selection.as_str(),
                    "image": image,
                    "template": command_template(),
                }));
                return Ok(());
            }
            if !worker {
                let images =
                    match workspace_plan(&socket, &session_store(&store, session.as_deref())) {
                        Ok(images) => images,
                        Err(err) => {
                            eprintln!("loom-wallpaper: {err}; continuing with the scene default");
                            Default::default()
                        }
                    };
                let pid = spawn_detached_apply(&socket, session.as_deref())?;
                print_json(&serde_json::json!({
                    "dry_run": false,
                    "backend": "native",
                    "detached": true,
                    "pid": pid,
                    "log": apply_log_path().display().to_string(),
                    "images": images,
                }));
                return Ok(());
            }
            // Background child: one renderer at a time. `apply` in the parent
            // already asked the previous instance to exit; this lock also
            // serialises two applies that raced each other.
            let _lock = ApplyLock::acquire(&socket)?;
            native::run(
                &store,
                Some(&state),
                session.as_deref(),
                Some(&socket),
                Mode::Apply,
            )
            .map_err(|err| err.to_string())
        }
        "watch" => {
            let requested = requested_backend(backend)?;
            let socket = socket()?;
            if dry_run {
                print_plan(
                    requested,
                    &socket,
                    &session_store(&store, session.as_deref()),
                    true,
                    "watch",
                )?;
                return Ok(());
            }
            let selection = select(requested, native::probe())?;
            match selection {
                Selection::Command => {
                    let applied = watch(
                        &socket,
                        &state,
                        session.as_deref(),
                        &command_template(),
                        false,
                    )?;
                    print_json(&serde_json::json!({
                        "backend": selection.as_str(),
                        "applied": applied,
                    }));
                    Ok(())
                }
                Selection::Native => {
                    if let Err(err) = print_plan(
                        requested,
                        &socket,
                        &session_store(&store, session.as_deref()),
                        false,
                        "watch",
                    ) {
                        eprintln!("loom-wallpaper: {err}; continuing with the scene default");
                    }
                    match native::run(
                        &store,
                        Some(&state),
                        session.as_deref(),
                        Some(&socket),
                        Mode::Watch,
                    ) {
                        Ok(()) => Ok(()),
                        Err(native::NativeError::Unsupported(reason))
                            if requested == Backend::Auto =>
                        {
                            eprintln!(
                                "loom-wallpaper: {reason}; using the command backend instead"
                            );
                            let applied = watch(
                                &socket,
                                &state,
                                session.as_deref(),
                                &command_template(),
                                false,
                            )?;
                            print_json(&serde_json::json!({
                                "backend": "command",
                                "applied": applied,
                            }));
                            Ok(())
                        }
                        Err(err) => Err(err.to_string()),
                    }
                }
            }
        }
        "stop" => {
            let stopped = stop_all_applies();
            print_json(&serde_json::json!({ "stopped": stopped }));
            Ok(())
        }
        "status" => {
            let requested = requested_backend(backend)?;
            let probe = native::probe();
            print_json(&serde_json::json!({
                "enabled": store.enabled,
                "fallback": store.fallback,
                "active": store.active,
                "selected_scene": store.scene_name_for_session(session.as_deref()),
                "session": session,
                "session_scenes": store.session_scenes,
                "scenes": store.scenes,
                "template": command_template(),
                "backend": {
                    "requested": requested.as_str(),
                    "native_available": probe.is_ok(),
                    "native_error": probe.err(),
                },
            }));
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n\n{}", usage())),
    }
}

/// Scene mutated by a CLI command; unknown names are an error (typos must not
/// silently create a scene).
fn edit_scene<'a>(store: &'a mut Store, name: &str) -> Result<&'a mut Scene, String> {
    store
        .scenes
        .get_mut(name)
        .ok_or_else(|| format!("unknown scene `{name}`"))
}

/// Splits the positional arguments of `scene playlist <scene>` into
/// `[--for <target>] <verb> [args…]`.
///
/// `--for` selects the playlist and must come before the verb; a leftover one
/// would otherwise be mistaken for the verb's argument (or be silently
/// ignored).
fn parse_playlist_args(
    args: &[String],
    start: usize,
) -> Result<(Option<&str>, &str, Vec<&str>), String> {
    let mut index = start;
    let mut target = None;
    if args.get(index).map(String::as_str) == Some("--for") {
        let value = args
            .get(index + 1)
            .ok_or_else(|| "scene playlist --for needs a target key".to_owned())?;
        target = Some(value.as_str());
        index += 2;
    }
    let verb = args.get(index).ok_or_else(|| {
        "scene playlist needs add/remove/move/list/interval/shuffle/clear".to_owned()
    })?;
    if args[index + 1..].iter().any(|arg| arg == "--for") {
        return Err("--for must come before the playlist verb".to_owned());
    }
    Ok((
        target,
        verb,
        args[index + 1..].iter().map(String::as_str).collect(),
    ))
}

/// Edits the legacy scene playlist (`target` = None) or the playlist stored
/// under one target key. Returns the JSON the CLI prints; the caller saves the
/// store, so the behaviour is testable without touching a file.
fn edit_playlist(
    store: &mut Store,
    scene: &str,
    target: Option<&str>,
    verb: &str,
    args: &[&str],
) -> Result<serde_json::Value, String> {
    if target.is_some_and(|target| target.trim().is_empty()) {
        return Err("playlist target must not be empty".to_owned());
    }
    let arg = args.first().copied();
    match verb {
        "add" => {
            let image = arg.ok_or_else(|| "scene playlist add needs an image path".to_owned())?;
            if image.trim().is_empty() {
                return Err("playlist image must not be empty".to_owned());
            }
            let playlist = playlist_mut(edit_scene(store, scene)?, scene, target, true)?;
            if !playlist.images.iter().any(|existing| existing == image) {
                playlist.images.push(image.to_owned());
            }
            Ok(playlist_json(scene, target, playlist))
        }
        "remove" => {
            let image =
                arg.ok_or_else(|| "scene playlist remove needs an image path".to_owned())?;
            let playlist = playlist_mut(edit_scene(store, scene)?, scene, target, false)?;
            let before = playlist.images.len();
            playlist.images.retain(|existing| existing != image);
            if playlist.images.len() == before {
                return Err(format!("`{image}` is not in the playlist"));
            }
            Ok(playlist_json(scene, target, playlist))
        }
        "move" => {
            let from = args
                .first()
                .ok_or_else(|| "scene playlist move needs a from position".to_owned())?;
            let to = args
                .get(1)
                .ok_or_else(|| "scene playlist move needs a to position".to_owned())?;
            let from: usize = (*from)
                .parse()
                .map_err(|_| format!("playlist move from must be a number, not `{from}`"))?;
            let to: usize = (*to)
                .parse()
                .map_err(|_| format!("playlist move to must be a number, not `{to}`"))?;
            let playlist = playlist_mut(edit_scene(store, scene)?, scene, target, false)?;
            let len = playlist.images.len();
            if from == 0 || from > len || to == 0 || to > len {
                return Err(format!(
                    "playlist move positions must be 1..={len}, not {from} and {to}"
                ));
            }
            let image = playlist.images.remove(from - 1);
            playlist.images.insert(to - 1, image);
            Ok(playlist_json(scene, target, playlist))
        }
        "list" => {
            let stored = store
                .scenes
                .get(scene)
                .ok_or_else(|| format!("unknown scene `{scene}`"))?;
            let playlist = match target {
                Some(target) => stored.playlists.get(target),
                None => stored.playlist.as_ref(),
            };
            Ok(serde_json::json!({
                "scene": scene,
                "target": target,
                "playlist": playlist,
            }))
        }
        "interval" => {
            let text = arg.ok_or_else(|| "scene playlist interval needs seconds".to_owned())?;
            let interval_secs: u64 = text
                .parse()
                .map_err(|_| format!("playlist interval must be seconds, not `{text}`"))?;
            if interval_secs == 0 {
                return Err("playlist interval must be at least 1 second".to_owned());
            }
            let playlist = playlist_mut(edit_scene(store, scene)?, scene, target, true)?;
            playlist.interval_secs = interval_secs;
            Ok(playlist_json(scene, target, playlist))
        }
        "shuffle" => {
            let text = arg.ok_or_else(|| "scene playlist shuffle needs on or off".to_owned())?;
            let shuffle = parse_toggle(text)?;
            let playlist = playlist_mut(edit_scene(store, scene)?, scene, target, true)?;
            playlist.shuffle = shuffle;
            Ok(playlist_json(scene, target, playlist))
        }
        "clear" => {
            let stored = edit_scene(store, scene)?;
            let removed = match target {
                Some(target) => stored.playlists.remove(target),
                None => stored.playlist.take(),
            };
            Ok(serde_json::json!({
                "scene": scene,
                "target": target,
                "cleared": removed.is_some(),
            }))
        }
        other => Err(format!("unknown playlist command `{other}`")),
    }
}

/// Mutable playlist for `target` (or the legacy scene playlist), creating it
/// only when the verb needs one (`remove` must not invent an empty playlist).
fn playlist_mut<'a>(
    scene: &'a mut Scene,
    name: &str,
    target: Option<&str>,
    create: bool,
) -> Result<&'a mut Playlist, String> {
    match target {
        Some(target) if create => Ok(scene.playlists.entry(target.to_owned()).or_default()),
        Some(target) => scene
            .playlists
            .get_mut(target)
            .ok_or_else(|| format!("scene `{name}` has no playlist for `{target}`")),
        None if create => Ok(scene.playlist.get_or_insert_default()),
        None => scene
            .playlist
            .as_mut()
            .ok_or_else(|| format!("scene `{name}` has no playlist")),
    }
}

fn playlist_json(scene: &str, target: Option<&str>, playlist: &Playlist) -> serde_json::Value {
    serde_json::json!({ "scene": scene, "target": target, "playlist": playlist })
}

/// Creates an empty scene. An existing name is an error so a typo cannot
/// silently replace a configured scene.
fn create_scene(store: &mut Store, name: &str) -> Result<serde_json::Value, String> {
    check_new_scene_name(name)?;
    if store.scenes.contains_key(name) {
        return Err(format!("scene `{name}` already exists"));
    }
    store.scenes.insert(name.to_owned(), Scene::default());
    Ok(serde_json::json!({ "created": name }))
}

/// Renames a scene, keeping its images, playlists and metadata. The active
/// scene and session bindings follow the new name.
fn rename_scene(store: &mut Store, old: &str, new: &str) -> Result<serde_json::Value, String> {
    // Report an unknown source before judging the new name, so
    // `rename missing ""` does not blame the empty name for a missing scene.
    if !store.scenes.contains_key(old) {
        return Err(format!("unknown scene `{old}`"));
    }
    check_new_scene_name(new)?;
    if old == new {
        return Ok(serde_json::json!({ "renamed": { "from": old, "to": new } }));
    }
    if store.scenes.contains_key(new) {
        return Err(format!("scene `{new}` already exists"));
    }
    let scene = store.scenes.remove(old).expect("checked above");
    store.scenes.insert(new.to_owned(), scene);
    if store.active.as_deref() == Some(old) {
        store.active = Some(new.to_owned());
    }
    for bound in store.session_scenes.values_mut() {
        if bound == old {
            *bound = new.to_owned();
        }
    }
    Ok(serde_json::json!({ "renamed": { "from": old, "to": new } }))
}

/// Copies a scene (images, playlists and metadata) under a new name.
fn duplicate_scene(
    store: &mut Store,
    source: &str,
    destination: &str,
) -> Result<serde_json::Value, String> {
    check_new_scene_name(destination)?;
    if !store.scenes.contains_key(source) {
        return Err(format!("unknown scene `{source}`"));
    }
    if store.scenes.contains_key(destination) {
        return Err(format!("scene `{destination}` already exists"));
    }
    let scene = store.scenes[source].clone();
    store.scenes.insert(destination.to_owned(), scene);
    Ok(serde_json::json!({ "duplicated": { "from": source, "to": destination } }))
}

fn check_new_scene_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("scene name must not be empty".to_owned());
    }
    Ok(())
}

fn save_store(store: &Store, state: &std::path::Path) -> Result<(), String> {
    store
        .save(state)
        .map_err(|err| format!("cannot save state: {err}"))
}

fn parse_fit(text: &str) -> Result<Fit, String> {
    Fit::parse(text)
        .ok_or_else(|| format!("fit must be cover, contain, stretch or tile, not `{text}`"))
}

fn parse_backdrop(text: &str) -> Result<Option<Color>, String> {
    if text.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    Color::parse(text)
        .map(Some)
        .ok_or_else(|| format!("backdrop must be #RRGGBB, #RRGGBBAA or none, not `{text}`"))
}

fn parse_toggle(text: &str) -> Result<bool, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        other => Err(format!("expected on or off, not `{other}`")),
    }
}

fn parse_easing(text: &str) -> Result<Easing, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "linear" => Ok(Easing::Linear),
        "in" => Ok(Easing::In),
        "out" => Ok(Easing::Out),
        "in-out" | "inout" => Ok(Easing::InOut),
        other => Err(format!(
            "easing must be linear, in, out or in-out, not `{other}`"
        )),
    }
}

/// `none` removes the transition; a duration keeps the current easing unless
/// one is given.
fn parse_transition(
    text: &str,
    easing: Option<&str>,
    current: Option<TransitionSpec>,
) -> Result<Option<TransitionSpec>, String> {
    if text.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let duration_ms: u64 = text
        .parse()
        .map_err(|_| format!("transition duration must be milliseconds or none, not `{text}`"))?;
    let easing = match easing {
        Some(text) => parse_easing(text)?,
        None => current.map_or(Easing::InOut, |spec| spec.easing),
    };
    Ok(Some(TransitionSpec {
        duration_ms,
        easing,
    }))
}

/// Backend from `--backend`, else `$LOOM_WALLPAPER_BACKEND`, else `auto`.
fn requested_backend(explicit: Option<Backend>) -> Result<Backend, String> {
    match explicit {
        Some(backend) => Ok(backend),
        None => Backend::from_env(),
    }
}

fn session_store(store: &Store, session: Option<&str>) -> Store {
    let mut copy = store.clone();
    if let Some(name) = store.scene_name_for_session(session) {
        copy.active = Some(name.to_owned());
    }
    copy
}

fn print_plan(
    requested: Backend,
    socket: &std::path::Path,
    store: &Store,
    dry_run: bool,
    mode: &str,
) -> Result<(), String> {
    let images = workspace_plan(socket, store)?;
    print_json(&serde_json::json!({
        "dry_run": dry_run,
        "backend": requested.as_str(),
        "mode": mode,
        "images": images,
        "template": command_template(),
    }));
    Ok(())
}

fn print_json(value: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(value).unwrap());
}

// ---------------------------------------------------------------------------
// Detached native apply
//
// `apply` with the native backend cannot return while it owns layer surfaces,
// so the CLI process starts one background renderer (a copy of this binary
// with `--apply-worker`), records its pid and exits. A second `apply` stops the
// recorded renderer first; the worker takes a flock so two racing applies
// cannot both paint. `watch` remains the foreground alternative.
// ---------------------------------------------------------------------------

/// How long the parent waits for the background renderer to record its pid.
const APPLY_READY: Duration = Duration::from_secs(5);
/// How long a worker waits for a previous renderer to release its lock.
const APPLY_LOCK: Duration = Duration::from_secs(3);

fn apply_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .map(|dir| dir.join("loom-wallpaper"))
        .or_else(|| state_path().parent().map(Path::to_path_buf))
        .unwrap_or_else(|| std::env::temp_dir().join("loom-wallpaper"))
}

fn apply_log_path() -> PathBuf {
    apply_dir().join("apply.log")
}

/// Lock and pid files keyed by the niri socket, so nested sessions do not
/// replace each other's renderer.
fn apply_paths(socket: &Path) -> (PathBuf, PathBuf) {
    let dir = apply_dir();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in socket.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    (
        dir.join(format!("apply-{hash:016x}.lock")),
        dir.join(format!("apply-{hash:016x}.pid")),
    )
}

fn read_pid(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Whether `pid` still belongs to a loom-wallpaper process (guards against a
/// stale pid file whose number was reused).
fn is_apply_process(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|comm| comm.trim() == "loom-wallpaper")
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        true
    }
}

fn open_log() -> std::io::Result<File> {
    let dir = apply_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("apply.log");
    // Keep the log bounded: it is append-only across renderer restarts.
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > 1 << 20) {
        let _ = std::fs::remove_file(&path);
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Stops the renderer recorded for `socket`, waiting briefly for it to exit.
fn stop_previous_apply(socket: &Path) {
    let (_, pid_path) = apply_paths(socket);
    let Some(pid) = read_pid(&pid_path) else {
        return;
    };
    if pid < 2 || pid == std::process::id() {
        return;
    }
    if !is_apply_process(pid) {
        let _ = std::fs::remove_file(&pid_path);
        return;
    }
    // SAFETY: the pid was verified to be a loom-wallpaper renderer.
    if unsafe { libc::kill(pid as i32, libc::SIGTERM) } != 0 {
        return;
    }
    for _ in 0..100 {
        // SAFETY: signal 0 only probes whether the pid still exists.
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn spawn_detached_apply(socket: &Path, session: Option<&str>) -> Result<u32, String> {
    stop_previous_apply(socket);
    let (_, pid_path) = apply_paths(socket);
    let exe = std::env::current_exe()
        .map_err(|err| format!("cannot find the loom-wallpaper binary: {err}"))?;
    let mut command = Command::new(exe);
    command
        .arg("--socket")
        .arg(socket)
        .arg("--backend")
        .arg("native")
        .arg("apply")
        .arg("--apply-worker");
    if let Some(session) = session {
        command.arg("--session").arg(session);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null());
    match open_log() {
        Ok(file) => {
            command.stderr(Stdio::from(file));
        }
        Err(_) => {
            command.stderr(Stdio::null());
        }
    }
    // Own process group: closing the launching terminal must not stop it.
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|err| format!("cannot start the background renderer: {err}"))?;
    let pid = child.id();
    let deadline = Instant::now() + APPLY_READY;
    loop {
        if read_pid(&pid_path) == Some(pid) {
            // Give an immediately-failing session time to report itself.
            std::thread::sleep(Duration::from_millis(150));
            return match child.try_wait() {
                Ok(None) => Ok(pid),
                Ok(Some(status)) => Err(format!(
                    "the background renderer exited immediately ({status}); see {}",
                    apply_log_path().display()
                )),
                Err(err) => Err(format!("cannot check the background renderer: {err}")),
            };
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(format!(
                    "the background renderer exited before it was ready ({status}); see {}",
                    apply_log_path().display()
                ));
            }
            Ok(None) => {}
            Err(err) => {
                return Err(format!("cannot check the background renderer: {err}"));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "the background renderer did not become ready; see {}",
                apply_log_path().display()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Exclusive-lock guard held by the background renderer for its lifetime.
struct ApplyLock {
    _file: File,
    pid_path: PathBuf,
    pid: u32,
}

impl ApplyLock {
    fn acquire(socket: &Path) -> Result<Self, String> {
        let (lock_path, pid_path) = apply_paths(socket);
        if let Some(dir) = lock_path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|err| format!("cannot open {}: {err}", lock_path.display()))?;
        let deadline = Instant::now() + APPLY_LOCK;
        loop {
            // SAFETY: `file` owns a valid descriptor; flock locks this open
            // file description only.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            match err.kind() {
                std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err("another loom-wallpaper apply is already running".to_owned());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                std::io::ErrorKind::Interrupted => {}
                _ => return Err(format!("cannot lock {}: {err}", lock_path.display())),
            }
        }
        let pid = std::process::id();
        std::fs::write(&pid_path, format!("{pid}\n"))
            .map_err(|err| format!("cannot write {}: {err}", pid_path.display()))?;
        Ok(Self {
            _file: file,
            pid_path,
            pid,
        })
    }
}

impl Drop for ApplyLock {
    fn drop(&mut self) {
        if read_pid(&self.pid_path) == Some(self.pid) {
            let _ = std::fs::remove_file(&self.pid_path);
        }
    }
}

/// Stops every recorded native renderer (`loom-wallpaper stop`).
fn stop_all_applies() -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(apply_dir()) else {
        return Vec::new();
    };
    let mut stopped = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("pid") {
            continue;
        }
        if let Some(pid) = read_pid(&path)
            && pid >= 2
            && is_apply_process(pid)
            // SAFETY: the pid was verified to be a loom-wallpaper renderer.
            && unsafe { libc::kill(pid as i32, libc::SIGTERM) } == 0
        {
            stopped.push(pid);
        }
        let _ = std::fs::remove_file(&path);
    }
    stopped
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn parses_fit_backdrop_and_toggles() {
        assert_eq!(parse_fit("contain").unwrap(), Fit::Contain);
        assert_eq!(parse_fit("TILE").unwrap(), Fit::Tile);
        assert!(parse_fit("fill").is_err());

        assert_eq!(
            parse_backdrop("#112233").unwrap(),
            Some(Color::new(0x11, 0x22, 0x33, 0xFF))
        );
        assert_eq!(
            parse_backdrop("#11223380").unwrap(),
            Some(Color::new(0x11, 0x22, 0x33, 0x80))
        );
        assert_eq!(parse_backdrop("none").unwrap(), None);
        assert!(parse_backdrop("#12345").is_err());

        assert!(parse_toggle("on").unwrap());
        assert!(!parse_toggle("OFF").unwrap());
        assert!(parse_toggle("maybe").is_err());
    }

    #[test]
    fn transition_parsing_keeps_or_overrides_easing() {
        assert_eq!(parse_transition("none", None, None).unwrap(), None);

        let spec = parse_transition("250", Some("out"), None).unwrap().unwrap();
        assert_eq!(
            spec,
            TransitionSpec {
                duration_ms: 250,
                easing: Easing::Out,
            }
        );

        let current = TransitionSpec {
            duration_ms: 100,
            easing: Easing::Linear,
        };
        // A new duration without an easing keeps the existing easing.
        assert_eq!(
            parse_transition("900", None, Some(current)).unwrap(),
            Some(TransitionSpec {
                duration_ms: 900,
                easing: Easing::Linear,
            })
        );
        // No current transition and no easing falls back to the default.
        assert_eq!(
            parse_transition("10", None, None).unwrap().unwrap().easing,
            Easing::InOut
        );
        assert!(parse_transition("slow", None, None).is_err());
        assert!(parse_transition("10", Some("bounce"), None).is_err());
        assert_eq!(parse_easing("in-out").unwrap(), Easing::InOut);
    }

    #[test]
    fn playlist_for_a_target_edits_that_target() {
        let mut store = Store {
            enabled: true,
            active: Some("desk".into()),
            scenes: BTreeMap::from([("desk".into(), Scene::default())]),
            ..Default::default()
        };
        let out =
            edit_playlist(&mut store, "desk", Some("output:DP-1"), "add", &["/a.png"]).unwrap();
        assert_eq!(out["target"], "output:DP-1");
        assert!(store.scenes["desk"].playlists.contains_key("output:DP-1"));
        assert!(store.scenes["desk"].playlist.is_none());
    }

    #[test]
    fn playlist_without_a_target_keeps_editing_the_legacy_playlist() {
        let mut store = Store {
            scenes: BTreeMap::from([("desk".into(), Scene::default())]),
            ..Default::default()
        };
        let out = edit_playlist(&mut store, "desk", None, "add", &["/a.png"]).unwrap();
        assert!(out["target"].is_null());
        assert!(store.scenes["desk"].playlists.is_empty());
        assert_eq!(
            store.scenes["desk"].playlist.as_ref().unwrap().images,
            ["/a.png"]
        );
        // The remaining verbs reach the same legacy playlist.
        edit_playlist(&mut store, "desk", None, "interval", &["30"]).unwrap();
        edit_playlist(&mut store, "desk", None, "shuffle", &["on"]).unwrap();
        let out = edit_playlist(&mut store, "desk", None, "list", &[]).unwrap();
        assert_eq!(out["playlist"]["interval_secs"], 30);
        assert_eq!(out["playlist"]["shuffle"], true);
        edit_playlist(&mut store, "desk", None, "remove", &["/a.png"]).unwrap();
        assert!(
            store.scenes["desk"]
                .playlist
                .as_ref()
                .unwrap()
                .images
                .is_empty()
        );
    }

    #[test]
    fn playlist_clear_removes_the_target_or_the_legacy_playlist() {
        let mut store = Store {
            scenes: BTreeMap::from([("desk".into(), Scene::default())]),
            ..Default::default()
        };
        edit_playlist(&mut store, "desk", Some("output:DP-1"), "add", &["/a.png"]).unwrap();
        edit_playlist(&mut store, "desk", None, "add", &["/legacy.png"]).unwrap();

        let out = edit_playlist(&mut store, "desk", Some("output:DP-1"), "clear", &[]).unwrap();
        assert_eq!(out["cleared"], true);
        assert!(!store.scenes["desk"].playlists.contains_key("output:DP-1"));
        assert!(
            store.scenes["desk"].playlist.is_some(),
            "clearing one target must keep the legacy playlist"
        );

        let out = edit_playlist(&mut store, "desk", None, "clear", &[]).unwrap();
        assert_eq!(out["cleared"], true);
        assert!(store.scenes["desk"].playlist.is_none());

        // Clearing an absent playlist is a no-op, not an error.
        let out = edit_playlist(&mut store, "desk", Some("output:DP-1"), "clear", &[]).unwrap();
        assert_eq!(out["cleared"], false);
    }

    #[test]
    fn playlist_move_reorders_the_target_playlist() {
        let mut store = Store {
            scenes: BTreeMap::from([("desk".into(), Scene::default())]),
            ..Default::default()
        };
        for image in ["/a.png", "/b.png", "/c.png"] {
            edit_playlist(&mut store, "desk", Some("output:DP-1"), "add", &[image]).unwrap();
        }
        let out =
            edit_playlist(&mut store, "desk", Some("output:DP-1"), "move", &["1", "3"]).unwrap();
        assert_eq!(
            out["playlist"]["images"],
            serde_json::json!(["/b.png", "/c.png", "/a.png"])
        );
        // It is a move within the same playlist, not a swap of a copy.
        assert_eq!(
            store.scenes["desk"].playlists["output:DP-1"].images,
            ["/b.png", "/c.png", "/a.png"]
        );

        // Indices are 1-based, in range, and need an existing playlist.
        assert!(
            edit_playlist(&mut store, "desk", Some("output:DP-1"), "move", &["0", "1"]).is_err()
        );
        assert!(
            edit_playlist(&mut store, "desk", Some("output:DP-1"), "move", &["1", "4"]).is_err()
        );
        assert!(
            edit_playlist(
                &mut store,
                "desk",
                Some("output:missing"),
                "move",
                &["1", "2"]
            )
            .is_err()
        );
        assert!(edit_playlist(&mut store, "desk", Some("output:DP-1"), "move", &["1"]).is_err());
    }

    #[test]
    fn playlist_rejects_a_stray_for_after_the_verb() {
        fn args(items: &[&str]) -> Vec<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        }

        // The flag before the verb selects the target.
        let valid = args(&[
            "scene",
            "playlist",
            "desk",
            "--for",
            "output:DP-1",
            "add",
            "/a.png",
        ]);
        assert_eq!(
            parse_playlist_args(&valid, 3),
            Ok((Some("output:DP-1"), "add", vec!["/a.png"]))
        );

        // `add --for <target> <image>` must not add the literal image `--for`
        // and drop the target and the real image.
        let stray = args(&[
            "scene",
            "playlist",
            "desk",
            "add",
            "--for",
            "output:DP-1",
            "/a.png",
        ]);
        let err = parse_playlist_args(&stray, 3).unwrap_err();
        assert!(err.contains("--for must come before"), "{err}");

        // `list --for <target>` must not silently list the legacy playlist.
        let stray = args(&["scene", "playlist", "desk", "list", "--for", "output:DP-1"]);
        let err = parse_playlist_args(&stray, 3).unwrap_err();
        assert!(err.contains("--for must come before"), "{err}");

        // Also after the verb's argument.
        let stray = args(&[
            "scene",
            "playlist",
            "desk",
            "add",
            "/a.png",
            "--for",
            "output:DP-1",
        ]);
        assert!(parse_playlist_args(&stray, 3).is_err());
    }

    #[test]
    fn scene_create_rename_and_duplicate_edit_the_store() {
        let mut store = Store {
            active: Some("desk".into()),
            scenes: BTreeMap::from([("desk".into(), Scene::default())]),
            ..Default::default()
        };
        store.session_scenes.insert("work".into(), "desk".into());

        let out = create_scene(&mut store, "night").unwrap();
        assert_eq!(out["created"], "night");
        assert!(store.scenes.contains_key("night"));
        assert!(create_scene(&mut store, "night").is_err());

        store.scenes.get_mut("desk").unwrap().default = Some("/desk.png".into());
        let out = rename_scene(&mut store, "desk", "office").unwrap();
        assert_eq!(out["renamed"]["from"], "desk");
        assert_eq!(out["renamed"]["to"], "office");
        assert!(!store.scenes.contains_key("desk"));
        assert_eq!(store.scenes["office"].default.as_deref(), Some("/desk.png"));
        assert_eq!(store.active.as_deref(), Some("office"));
        assert_eq!(store.session_scenes["work"], "office");

        // Renaming a scene to itself is a no-op, not an "already exists" error.
        let out = rename_scene(&mut store, "office", "office").unwrap();
        assert_eq!(out["renamed"]["to"], "office");
        // An unknown source is reported before the new name is judged.
        let err = rename_scene(&mut store, "missing", "").unwrap_err();
        assert!(err.contains("unknown scene"), "{err}");
        // A rejected rename or duplicate leaves the existing scenes alone.
        assert!(rename_scene(&mut store, "office", "night").is_err());
        assert!(store.scenes.contains_key("office"));
        assert!(rename_scene(&mut store, "missing", "other").is_err());
        assert!(duplicate_scene(&mut store, "office", "night").is_err());
        assert!(duplicate_scene(&mut store, "missing", "copy").is_err());

        let out = duplicate_scene(&mut store, "office", "copy").unwrap();
        assert_eq!(out["duplicated"]["from"], "office");
        assert_eq!(out["duplicated"]["to"], "copy");
        assert_eq!(store.scenes["copy"].default, store.scenes["office"].default);
    }

    #[test]
    fn apply_lock_paths_are_stable_and_socket_specific() {
        let first = apply_paths(Path::new("/run/user/1000/niri.sock"));
        let same = apply_paths(Path::new("/run/user/1000/niri.sock"));
        let other = apply_paths(Path::new("/run/user/1000/other.sock"));
        assert_eq!(first, same);
        assert_ne!(first.0, other.0);
        assert_ne!(first.1, other.1);
        assert_eq!(
            first.0.file_name().unwrap().to_str().unwrap().len(),
            "apply-0123456789abcdef.lock".len()
        );
        assert_eq!(
            first.0.extension().and_then(|ext| ext.to_str()),
            Some("lock")
        );
        assert_eq!(
            first.1.extension().and_then(|ext| ext.to_str()),
            Some("pid")
        );
    }

    #[test]
    fn usage_lists_every_command_and_option() {
        let usage = usage();
        for command in [
            "scene", "enable", "disable", "fallback", "apply", "stop", "watch", "status",
        ] {
            assert!(usage.contains(command), "usage is missing `{command}`");
        }
        for option in [
            "--socket",
            "--session",
            "--backend",
            "--dry-run",
            "--for",
            "--help",
            "--version",
        ] {
            assert!(usage.contains(option), "usage is missing `{option}`");
        }
    }
}
