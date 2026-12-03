//! Wallpaper: scenes, apply previews and workspace/session bindings.

use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::{App, format, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();
    let state_path = integrations::wallpaper_state_path();

    let status = integrations::wallpaper_status(app.runner.as_ref());
    let status_group = widgets::group("Status", Some("Read-only state from loom-wallpaper."));
    match &status {
        Ok(status) => {
            status_group.add(&widgets::info_row(
                "Active scene",
                status.active.as_deref().unwrap_or("(none)"),
            ));
            status_group.add(&widgets::info_row(
                "Default image",
                status
                    .active
                    .as_ref()
                    .and_then(|active| status.scenes.iter().find(|scene| &scene.name == active))
                    .and_then(|scene| scene.default.as_deref())
                    .unwrap_or("(none)"),
            ));
            status_group.add(&widgets::info_row(
                "Scenes",
                &if status.scenes.is_empty() {
                    "none configured (empty store)".to_owned()
                } else {
                    format!("{} configured", status.scenes.len())
                },
            ));
            status_group.add(&widgets::info_row(
                "Backend",
                &format!(
                    "{} (native {})",
                    status.backend,
                    if status.native_available {
                        "available"
                    } else {
                        "unavailable"
                    }
                ),
            ));
            if let Some(error) = &status.native_error {
                status_group.add(&widgets::info_row("Native backend", error));
            }
            if let Some(template) = &status.template {
                status_group.add(&widgets::info_row("Command template", template));
            }
        }
        Err(err) => {
            let row = widgets::info_row("Status unavailable", &err.to_string());
            row.add_css_class("error");
            status_group.add(&row);
        }
    }
    page.add(&status_group);

    let scenes = integrations::wallpaper_scenes(app.runner.as_ref()).unwrap_or_default();
    let scenes_group = widgets::group(
        "Scenes",
        Some(
            "Scene selection writes loom-wallpaper state; Apply starts the backend for the active scene.",
        ),
    );
    if scenes.is_empty() {
        scenes_group.add(&widgets::info_row(
            "No scenes",
            "No scenes configured (empty state). Create one below or import a scene file.",
        ));
    } else {
        let combo = adw::ComboRow::new();
        combo.set_title("Scene");
        combo.set_subtitle("A named set of images and workspace overrides.");
        let model = gtk::StringList::new(&scenes.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let items = Rc::new(scenes.clone());

        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label("Use scene");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                let app = app.clone();
                app.clone().confirm(
                    "Activate this wallpaper scene?",
                    &format!("This changes the active scene in loom-wallpaper to `{name}`."),
                    "Use scene",
                    move || match integrations::wallpaper_use(app.runner.as_ref(), &name) {
                        Ok(value) => {
                            app.toast(format!("Active scene `{name}`: {}", format::pretty(&value)))
                        }
                        Err(err) => app.report("Use scene failed", &err.to_string()),
                    },
                );
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label("Show");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                match integrations::wallpaper_show(app.runner.as_ref(), &name) {
                    Ok(value) => app.report(&format!("Scene `{name}`"), &format::pretty(&value)),
                    Err(err) => app.report("Show scene failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label("Delete");
            button.add_css_class("destructive-action");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                let app = app.clone();
                app.clone().confirm(
                    "Delete this wallpaper scene?",
                    &format!("`{name}` and its workspace images are removed from loom-wallpaper."),
                    "Delete scene",
                    move || match integrations::wallpaper_delete(app.runner.as_ref(), &name) {
                        Ok(value) => {
                            app.toast(format!("Deleted `{name}`: {}", format::pretty(&value)))
                        }
                        Err(err) => app.report("Delete scene failed", &err.to_string()),
                    },
                );
            });
            combo.add_suffix(&button);
        }
        scenes_group.add(&combo);

        {
            let session = adw::EntryRow::new();
            session.set_title("Session name");
            session.set_text("default");
            scenes_group.add(&session);

            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            scenes_group.add(&widgets::button_row(
                "Bind selected scene to a session",
                "Sessions select their scene with `--session` or $LOOM_WALLPAPER_SESSION.",
                "Bind",
                false,
                move || {
                    let Some(scene) = widgets::selected(&selected_combo, &items) else {
                        return;
                    };
                    let session = session.text().to_string();
                    let session = session.trim();
                    if session.is_empty() {
                        app.toast("Enter a session name");
                        return;
                    }
                    match integrations::wallpaper_session(app.runner.as_ref(), session, &scene) {
                        Ok(value) => app.toast(format!(
                            "Scene `{scene}` bound to `{session}`: {}",
                            format::pretty(&value)
                        )),
                        Err(err) => app.report("Session binding failed", &err.to_string()),
                    }
                },
            ));
        }
    }
    {
        let app = app.clone();
        scenes_group.add(&widgets::button_row(
            "Disable wallpaper",
            "Clear the active scene so Apply renders no image; the scenes stay in the store.",
            "Disable",
            false,
            move || {
                let app = app.clone();
                app.clone().confirm(
                    "Disable the wallpaper scene?",
                    "loom-wallpaper will have no active scene; Apply renders the fallback colour.",
                    "Disable",
                    move || match integrations::wallpaper_disable(app.runner.as_ref()) {
                        Ok(value) => {
                            app.toast(format!("Wallpaper disabled: {}", format::pretty(&value)))
                        }
                        Err(err) => app.report("Disable failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        scenes_group.add(&widgets::button_row(
            "Preview apply",
            "Run `loom-wallpaper apply --dry-run` for the active scene.",
            "Preview",
            false,
            move || match integrations::wallpaper_preview(app.runner.as_ref()) {
                Ok(plan) => app.report("Wallpaper preview", &format::wallpaper_plan(&plan)),
                Err(err) => app.report("Preview failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        scenes_group.add(&widgets::button_row(
            "Apply active scene",
            "Preview, then start `loom-wallpaper apply` detached so the native backend stays on screen.",
            "Apply",
            true,
            move || {
                let preview = match integrations::wallpaper_preview(app.runner.as_ref()) {
                    Ok(plan) => format::wallpaper_plan(&plan),
                    Err(err) => {
                        app.report("Preview failed", &err.to_string());
                        return;
                    }
                };
                match integrations::wallpaper_apply_detached() {
                    Ok(text) => app.report("Wallpaper applied", &format!("{preview}\n\n{text}")),
                    Err(err) => {
                        app.report("Apply failed", &format!("{preview}\n\nerror: {err}"))
                    }
                }
            },
        ));
    }
    {
        let app = app.clone();
        let state_path = state_path.clone();
        scenes_group.add(&widgets::button_row(
            "Clear all scenes",
            "Replace the store with an empty document. This removes every scene, unlike Disable.",
            "Clear all",
            false,
            move || {
                let app = app.clone();
                let state_path = state_path.clone();
                app.clone().confirm(
                    "Clear every wallpaper scene?",
                    &format!(
                        "{} is replaced with an empty store; a timestamped backup is kept.",
                        state_path.display()
                    ),
                    "Clear all scenes",
                    move || match integrations::wallpaper_clear_store(&state_path) {
                        Ok(text) => {
                            app.toast(text);
                        }
                        Err(err) => app.report("Clear scenes failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    page.add(&scenes_group);

    let edit_group = widgets::group(
        "Create or update a scene",
        Some(
            "Saving an image creates the scene when it does not exist. `default` applies to every workspace without an override.",
        ),
    );
    let scene_name = adw::EntryRow::new();
    scene_name.set_title("Scene name");
    edit_group.add(&scene_name);
    let workspace = adw::EntryRow::new();
    workspace.set_title("Workspace key");
    workspace.set_text("default");
    edit_group.add(&workspace);
    let image = adw::EntryRow::new();
    image.set_title("Image path");
    edit_group.add(&image);
    let image_info = widgets::info_row("Selected image", "(none chosen)");
    edit_group.add(&image_info);
    {
        let app = app.clone();
        let picked = image.clone();
        let image_info = image_info.clone();
        let button = gtk::Button::with_label("Choose image…");
        button.set_valign(gtk::Align::Center);
        button.connect_clicked(move |_| {
            pick_file(&app, "Choose a wallpaper image", &picked, &image_info);
        });
        image.add_suffix(&button);
    }
    {
        let app = app.clone();
        let scene_name = scene_name.clone();
        let workspace = workspace.clone();
        let image = image.clone();
        edit_group.add(&widgets::button_row(
            "Save image",
            "Calls `loom-wallpaper scene set <scene> <workspace|default> <image>`.",
            "Save",
            true,
            move || {
                let scene = scene_name.text().to_string();
                let scene = scene.trim();
                if scene.is_empty() {
                    app.toast("Enter a scene name");
                    return;
                }
                let workspace = workspace.text().to_string();
                let workspace = workspace.trim();
                let workspace = if workspace.is_empty() {
                    "default"
                } else {
                    workspace
                };
                let image = image.text().to_string();
                let image = image.trim();
                if image.is_empty() {
                    app.toast("Choose an image or enter a path");
                    return;
                }
                if let Err(err) = file_description(PathBuf::from(image).as_path()) {
                    app.report("Image is not readable", &err);
                    return;
                }
                match integrations::wallpaper_set(
                    app.runner.as_ref(),
                    scene,
                    workspace,
                    &PathBuf::from(image),
                ) {
                    Ok(value) => app.toast(format!(
                        "Saved `{scene}` ({workspace}): {}",
                        format::pretty(&value)
                    )),
                    Err(err) => app.report("Save scene failed", &err.to_string()),
                }
            },
        ));
    }
    page.add(&edit_group);

    let transfer_group = widgets::group(
        "Export and import scenes",
        Some("Scene files are the tool's own JSON; imports keep metadata."),
    );
    let export_path = adw::EntryRow::new();
    export_path.set_title("Export path");
    export_path.set_tooltip_text(Some("Leave blank to print the scene JSON instead"));
    transfer_group.add(&export_path);
    if !scenes.is_empty() {
        let combo = adw::ComboRow::new();
        combo.set_title("Export scene");
        combo.set_subtitle("The scene file is written to the path above, or printed when blank.");
        let model = gtk::StringList::new(&scenes.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let items = Rc::new(scenes.clone());
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let export_path = export_path.clone();
            let button = gtk::Button::with_label("Export");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(scene) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                let path = export_path.text().to_string();
                let path = path.trim();
                let path = (!path.is_empty()).then(|| PathBuf::from(path));
                match integrations::wallpaper_export(app.runner.as_ref(), &scene, path.as_deref()) {
                    Ok(text) => app.report(&format!("Exported `{scene}`"), &text),
                    Err(err) => app.report("Export failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        transfer_group.add(&combo);
    }
    let import_path = adw::EntryRow::new();
    import_path.set_title("Import path");
    transfer_group.add(&import_path);
    let import_info = widgets::info_row("Selected file", "(none chosen)");
    transfer_group.add(&import_info);
    {
        let app = app.clone();
        let picked = import_path.clone();
        let import_info = import_info.clone();
        let button = gtk::Button::with_label("Choose file…");
        button.set_valign(gtk::Align::Center);
        button.connect_clicked(move |_| {
            pick_file(&app, "Choose a scene JSON file", &picked, &import_info);
        });
        import_path.add_suffix(&button);
    }
    let import_name = adw::EntryRow::new();
    import_name.set_title("Imported name (optional)");
    transfer_group.add(&import_name);
    {
        let app = app.clone();
        let import_path = import_path.clone();
        let import_name = import_name.clone();
        transfer_group.add(&widgets::button_row(
            "Import scene file",
            "Calls `loom-wallpaper scene import <path> [name]`.",
            "Import",
            false,
            move || {
                let path = import_path.text().to_string();
                let path = path.trim();
                if path.is_empty() {
                    app.toast("Choose the scene file or enter its path");
                    return;
                }
                if let Err(err) = file_description(PathBuf::from(path).as_path()) {
                    app.report("Scene file is not readable", &err);
                    return;
                }
                let name = import_name.text().to_string();
                let name = name.trim();
                let name = (!name.is_empty()).then_some(name);
                match integrations::wallpaper_import(
                    app.runner.as_ref(),
                    &PathBuf::from(path),
                    name,
                ) {
                    Ok(value) => app.toast(format!("Imported: {}", format::pretty(&value))),
                    Err(err) => app.report("Import failed", &err.to_string()),
                }
            },
        ));
    }
    page.add(&transfer_group);

    let bindings = widgets::group(
        "Workspace bindings",
        Some(
            "Images reported by loom-wallpaper. Default and workspace images are removed from the scene store.",
        ),
    );
    match status {
        Ok(status) if !status.scenes.is_empty() => {
            for scene in &status.scenes {
                if let Some(default) = &scene.default {
                    let app = app.clone();
                    let (name, image) = (scene.name.clone(), default.clone());
                    bindings.add(&widgets::button_row(
                        &format!("{} · default", name),
                        &image,
                        "Remove",
                        false,
                        move || remove_wallpaper(&app, &name, "default"),
                    ));
                }
                for workspace in &scene.workspaces {
                    let app = app.clone();
                    let (name, key) = (scene.name.clone(), workspace.clone());
                    bindings.add(&widgets::button_row(
                        &format!("{} · workspace {key}", name),
                        "workspace-specific image",
                        "Remove",
                        false,
                        move || remove_wallpaper(&app, &name, &key),
                    ));
                }
            }
        }
        Ok(_) => bindings.add(&widgets::info_row(
            "No bindings",
            "No wallpaper scenes are configured (default is empty).",
        )),
        Err(err) => bindings.add(&widgets::info_row("Bindings unavailable", &err.to_string())),
    }
    page.add(&bindings);
    page.add(&app.json_editor_with_default(
        &state_path,
        "Scenes JSON",
        "Scenes, per-workspace images and session selections. Reset writes an empty store (`{\"scenes\":{}}`), which is different from Disable. Save then choose Apply to start the backend.",
        "{\"scenes\":{}}",
    ));

    page.upcast()
}

fn remove_wallpaper(app: &Rc<App>, scene: &str, workspace: &str) {
    match integrations::wallpaper_unset(app.runner.as_ref(), scene, workspace) {
        Ok(value) => app.toast(format!(
            "Removed {workspace} from `{scene}`: {}",
            format::pretty(&value)
        )),
        Err(err) => app.report("Remove wallpaper failed", &err.to_string()),
    }
}

/// Opens a file picker and writes the chosen path plus its name and size into
/// the entry/info rows. The path entry stays editable as a fallback.
fn pick_file(app: &Rc<App>, title: &str, entry: &adw::EntryRow, info: &adw::ActionRow) {
    let dialog = gtk::FileDialog::builder().title(title).build();
    let entry = entry.clone();
    let info = info.clone();
    dialog.open(
        Some(&app.window),
        None::<&gtk::gio::Cancellable>,
        move |result| {
            let Ok(file) = result else {
                return;
            };
            let Some(path) = file.path() else {
                return;
            };
            entry.set_text(&path.display().to_string());
            match file_description(&path) {
                Ok(text) => {
                    info.set_subtitle(&gtk::glib::markup_escape_text(&text));
                    info.remove_css_class("error");
                }
                Err(err) => {
                    info.set_subtitle(&gtk::glib::markup_escape_text(&format!(
                        "not readable: {err}"
                    )));
                    info.add_css_class("error");
                }
            }
        },
    );
}

/// The selected file's name and human-readable size, after checking it is a
/// readable regular file.
fn file_description(path: &std::path::Path) -> Result<String, String> {
    let metadata = std::fs::metadata(path).map_err(|err| format!("{}: {err}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    std::fs::File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    Ok(format!("{name} · {}", human_size(metadata.len())))
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
