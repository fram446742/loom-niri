use std::path::PathBuf;
use std::process::ExitCode;

use loom_wallpaper::backend::{Backend, Selection, select};
use loom_wallpaper::geom::{Color, Fit};
use loom_wallpaper::native::{self, Mode};
use loom_wallpaper::schedule::{Easing, TransitionSpec};
use loom_wallpaper::{
    Scene, Store, apply_once, command_template, session_name, state_path, watch, workspace_plan,
};

fn usage() -> &'static str {
    "loom-wallpaper [--socket PATH] [--backend=auto|native|command] <command>\n\n\
     Commands:\n\
       scene set <scene> <workspace|default> <image>\n\
       scene unset <scene> <workspace|default>  Remove an image from a scene\n\
       scene use <scene>             Make a scene the global active one\n\
       scene disable                 Clear the active scene (apply nothing)\n\
       scene session <session> <scene>  Bind a scene to a session name\n\
       scene fit <scene> <cover|contain|stretch|tile>\n\
       scene backdrop <scene> <#RRGGBB[AA]|none>\n\
       scene color <scene> <space|transfer|depth|alpha> <value>\n\
       scene icc <scene> <path|none>  ICC source profile for native image pixels\n\
       scene playlist <scene> add|remove <image>\n\
       scene playlist <scene> list\n\
       scene playlist <scene> interval <seconds>\n\
       scene playlist <scene> shuffle <on|off>\n\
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
       enable                        Paint scenes again after `disable`\n\
       disable                       Stop painting and release surfaces (keeps scenes)\n\
       fallback <#RRGGBB[AA]|none>   Colour for outputs without an image\n\
       apply [--dry-run]             Apply to every output now (native keeps running)\n\
       watch [--dry-run]             Follow niri and reapply on focus changes\n\
       status                        Show the active scene, mappings and backend\n\n\
     Backends:\n\
       auto     native when the compositor supports layer-shell, else command (default)\n\
       native   built-in wlr-layer-shell background renderer (no external program)\n\
       command  external command template per output, from $LOOM_WALLPAPER_COMMAND\n\
                (default `swaybg -i {image}`) with {image}, {workspace} and {output}\n\n\
     $LOOM_WALLPAPER_BACKEND sets the default backend; --socket defaults to $NIRI_SOCKET.\n\
     --session overrides $LOOM_WALLPAPER_SESSION / $LOOM_SESSION_CONTEXT for\n\
     per-session scene selection.\n\
     fit, backdrop, color and icc are native-backend settings; playlist, rule\n\
     and random resolve for both backends; transitions belong to the native\n\
     renderer."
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
            _ => args.push(arg),
        }
    }
    let Some(command) = args.first().cloned() else {
        return Err(format!("missing command\n\n{}", usage()));
    };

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
                .ok_or_else(|| "scene needs set/use/list/show/delete".to_owned())?;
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
                    let action = args.get(3).ok_or_else(|| {
                        "scene playlist needs add/remove/list/interval/shuffle".to_owned()
                    })?;
                    match action.as_str() {
                        "add" => {
                            let image = args.get(4).ok_or_else(|| {
                                "scene playlist add needs an image path".to_owned()
                            })?;
                            let scene = edit_scene(&mut store, name)?;
                            let playlist = scene.playlist.get_or_insert_default();
                            if !playlist.images.iter().any(|existing| existing == image) {
                                playlist.images.push(image.clone());
                            }
                            let playlist = playlist.clone();
                            save_store(&store, &state)?;
                            println!(
                                "{}",
                                serde_json::json!({ "scene": name, "playlist": playlist })
                            );
                        }
                        "remove" => {
                            let image = args.get(4).ok_or_else(|| {
                                "scene playlist remove needs an image path".to_owned()
                            })?;
                            let scene = edit_scene(&mut store, name)?;
                            let Some(playlist) = scene.playlist.as_mut() else {
                                return Err(format!("scene `{name}` has no playlist"));
                            };
                            let before = playlist.images.len();
                            playlist.images.retain(|existing| existing != image);
                            if playlist.images.len() == before {
                                return Err(format!("`{image}` is not in the playlist"));
                            }
                            let playlist = playlist.clone();
                            save_store(&store, &state)?;
                            println!(
                                "{}",
                                serde_json::json!({ "scene": name, "playlist": playlist })
                            );
                        }
                        "list" => {
                            let scene = store
                                .scenes
                                .get(name)
                                .ok_or_else(|| format!("unknown scene `{name}`"))?;
                            println!(
                                "{}",
                                serde_json::json!({ "scene": name, "playlist": scene.playlist })
                            );
                        }
                        "interval" => {
                            let text = args.get(4).ok_or_else(|| {
                                "scene playlist interval needs seconds".to_owned()
                            })?;
                            let interval_secs: u64 = text.parse().map_err(|_| {
                                format!("playlist interval must be seconds, not `{text}`")
                            })?;
                            if interval_secs == 0 {
                                return Err(
                                    "playlist interval must be at least 1 second".to_owned()
                                );
                            }
                            let scene = edit_scene(&mut store, name)?;
                            let playlist = scene.playlist.get_or_insert_default();
                            playlist.interval_secs = interval_secs;
                            let playlist = playlist.clone();
                            save_store(&store, &state)?;
                            println!(
                                "{}",
                                serde_json::json!({ "scene": name, "playlist": playlist })
                            );
                        }
                        "shuffle" => {
                            let text = args.get(4).ok_or_else(|| {
                                "scene playlist shuffle needs on or off".to_owned()
                            })?;
                            let shuffle = parse_toggle(text)?;
                            let scene = edit_scene(&mut store, name)?;
                            let playlist = scene.playlist.get_or_insert_default();
                            playlist.shuffle = shuffle;
                            let playlist = playlist.clone();
                            save_store(&store, &state)?;
                            println!(
                                "{}",
                                serde_json::json!({ "scene": name, "playlist": playlist })
                            );
                        }
                        other => return Err(format!("unknown playlist command `{other}`")),
                    }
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
                            std::fs::write(path, format!("{text}\n"))
                                .map_err(|err| format!("cannot write {path}: {err}"))?;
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
                "delete" => {
                    let name = args
                        .get(2)
                        .ok_or_else(|| "scene delete needs a scene name".to_owned())?;
                    store.scenes.remove(name);
                    if store.active.as_deref() == Some(name) {
                        store.active = None;
                    }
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
            if let Err(err) = print_plan(
                requested,
                &socket,
                &session_store(&store, session.as_deref()),
                false,
                "apply",
            ) {
                eprintln!("loom-wallpaper: {err}; continuing with the scene default");
            }
            eprintln!(
                "loom-wallpaper: native apply keeps running to stay on screen; \
                 use `watch` to follow workspaces"
            );
            match native::run(
                &store,
                Some(&state),
                session.as_deref(),
                Some(&socket),
                Mode::Apply,
            ) {
                Ok(()) => Ok(()),
                Err(native::NativeError::Unsupported(reason)) if requested == Backend::Auto => {
                    eprintln!("loom-wallpaper: {reason}; using the command backend");
                    let image =
                        apply_once(&socket, &session_store(&store, session.as_deref()), false)?;
                    print_json(&serde_json::json!({
                        "dry_run": false,
                        "backend": "command",
                        "image": image,
                        "template": command_template(),
                    }));
                    Ok(())
                }
                Err(err) => Err(err.to_string()),
            }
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

#[cfg(test)]
mod tests {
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
}
