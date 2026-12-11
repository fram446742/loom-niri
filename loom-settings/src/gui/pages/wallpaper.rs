//! Wallpaper: scenes, apply previews and workspace/session bindings.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::{App, format, widgets};

/// The one scene selector shared by every group on the Wallpaper page.
#[derive(Clone)]
struct SceneSelection {
    combo: adw::ComboRow,
    items: Rc<Vec<String>>,
}

impl SceneSelection {
    fn selected(&self) -> Option<String> {
        widgets::selected(&self.combo, &self.items)
    }
}

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let overview_page = widgets::preferences_page();
    let scenes_page = widgets::preferences_page();
    let sessions_page = widgets::preferences_page();
    let advanced_page = widgets::preferences_page();
    let state_path = integrations::wallpaper_state_path();

    let status = integrations::wallpaper_status(app.runner.as_ref());
    let status_group = widgets::group("Status", Some("Read-only state from loom-wallpaper."));
    match &status {
        Ok(status) => {
            let backend = widgets::status_row(
                "Backend",
                &status.backend,
                if status.native_available {
                    "Native"
                } else {
                    "Command"
                },
                if status.native_available {
                    widgets::Tone::Ok
                } else {
                    widgets::Tone::Neutral
                },
            );
            if let Some(template) = &status.template {
                backend.set_tooltip_text(Some(template));
            }
            status_group.add(&backend);
            status_group.add(&widgets::status_row(
                "Enabled",
                "Background surfaces follow this switch.",
                if status.enabled { "On" } else { "Paused" },
                if status.enabled {
                    widgets::Tone::Ok
                } else {
                    widgets::Tone::Neutral
                },
            ));
            status_group.add(&widgets::info_row(
                "Active scene",
                status.active.as_deref().unwrap_or("None"),
            ));
            status_group.add(&widgets::info_row(
                "Scenes",
                &if status.scenes.is_empty() {
                    "None configured".to_owned()
                } else {
                    format!("{} configured", status.scenes.len())
                },
            ));
            if let Some(error) = &status.native_error {
                let row = widgets::info_row("Native backend", error);
                row.add_css_class("error");
                status_group.add(&row);
            }
        }
        Err(err) => {
            let row = app.error_row("Status unavailable", &err.to_string());
            row.add_css_class("error");
            status_group.add(&row);
        }
    }
    overview_page.add(&status_group);

    let daemon_group = widgets::group(
        "Daemon",
        Some("Turn the wallpaper backend on or off; scenes and their state are kept."),
    );
    {
        let app = app.clone();
        let active = status.as_ref().map(|status| status.enabled).unwrap_or(true);
        let (row, switch) = toggle_row("Enabled", "When off, the backend paints nothing.", active);
        let guard = Rc::new(Cell::new(false));
        {
            let app = app.clone();
            let guard = guard.clone();
            let reset = switch.clone();
            switch.connect_notify_local(Some("active"), move |switch, _| {
                if guard.get() {
                    return;
                }
                let on = switch.is_active();
                if let Err(err) = integrations::wallpaper_set_enabled(app.runner.as_ref(), on) {
                    app.report("Enable/disable failed", &err.to_string());
                    guard.set(true);
                    reset.set_active(!on);
                    guard.set(false);
                }
            });
        }
        daemon_group.add(&row);
    }
    let fallback = adw::EntryRow::new();
    fallback.set_title("Fallback colour");
    fallback.set_text(
        status
            .as_ref()
            .ok()
            .and_then(|status| status.fallback.as_deref())
            .unwrap_or("none"),
    );
    fallback.set_tooltip_text(Some("#RRGGBB, #RRGGBBAA or none"));
    daemon_group.add(&fallback);
    {
        let app = app.clone();
        let fallback = fallback.clone();
        daemon_group.add(&widgets::button_row(
            "Save fallback colour",
            "Global colour for outputs without an image; a scene backdrop still wins.",
            "Save",
            false,
            move || {
                let text = fallback.text().to_string();
                match integrations::wallpaper_fallback(app.runner.as_ref(), text.trim()) {
                    Ok(value) => app.toast(format!("Fallback colour: {}", format::pretty(&value))),
                    Err(err) => app.report("Fallback colour failed", &err.to_string()),
                }
            },
        ));
    }
    overview_page.add(&daemon_group);

    let (scenes, scenes_error) = match integrations::wallpaper_scenes(app.runner.as_ref()) {
        Ok(scenes) => (scenes, None),
        Err(err) => (Vec::new(), Some(err.to_string())),
    };
    let scenes_group = widgets::group(
        "Scenes",
        Some(
            "Scene selection writes loom-wallpaper state; Apply starts the backend for the active scene.",
        ),
    );
    let selection = if scenes.is_empty() {
        if let Some(err) = &scenes_error {
            let row = app.error_row("Scenes unavailable", err);
            row.add_css_class("error");
            scenes_group.add(&row);
        } else {
            scenes_group.add(&widgets::info_row(
                "No scenes",
                "No scenes configured (empty state). Create one below or import a scene file.",
            ));
        }
        None
    } else {
        let combo = adw::ComboRow::new();
        combo.set_title("Scene");
        combo.set_subtitle("A named set of images and workspace overrides.");
        combo.add_prefix(&gtk::Image::from_icon_name("image-x-generic-symbolic"));
        let model = gtk::StringList::new(&scenes.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let selection = SceneSelection {
            combo: combo.clone(),
            items: Rc::new(scenes.clone()),
        };

        {
            let app = app.clone();
            let selection = selection.clone();
            let button = gtk::Button::with_label("Use scene");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = selection.selected() else {
                    return;
                };
                let app = app.clone();
                app.clone().confirm(
                    "Activate this wallpaper scene?",
                    &format!("This changes the active scene in loom-wallpaper to \"{name}\"."),
                    "Use scene",
                    move || match integrations::wallpaper_use(app.runner.as_ref(), &name) {
                        Ok(value) => app.toast(format!(
                            "Active scene \"{name}\": {}",
                            format::pretty(&value)
                        )),
                        Err(err) => app.report("Use scene failed", &err.to_string()),
                    },
                );
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let selection = selection.clone();
            let button = gtk::Button::with_label("Show");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = selection.selected() else {
                    return;
                };
                match integrations::wallpaper_show(app.runner.as_ref(), &name) {
                    Ok(value) => app.report(&format!("Scene \"{name}\""), &format::pretty(&value)),
                    Err(err) => app.report("Show scene failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        let scene_name = adw::EntryRow::new();
        scene_name.set_title("Scene name");
        scene_name.set_tooltip_text(Some("Used by New, Duplicate and Rename"));
        combo.add_suffix(&scene_actions(app, &selection, &scene_name));
        scenes_group.add(&combo);
        scenes_group.add(&scene_name);

        {
            let session = adw::EntryRow::new();
            session.set_title("Session name");
            session.set_text("default");
            scenes_group.add(&session);

            let app = app.clone();
            let selection = selection.clone();
            scenes_group.add(&widgets::button_row(
                "Bind selected scene to a session",
                "Sessions choose their scene by name.",
                "Bind",
                false,
                move || {
                    let Some(scene) = selection.selected() else {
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
                            "Scene \"{scene}\" bound to \"{session}\": {}",
                            format::pretty(&value)
                        )),
                        Err(err) => app.report("Session binding failed", &err.to_string()),
                    }
                },
            ));
        }
        Some(selection)
    };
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
            "Show the plan without painting.",
            "Preview",
            false,
            move || {
                app.run_report("Wallpaper preview", |runner| {
                    integrations::wallpaper_preview(runner)
                        .map(|plan| format::wallpaper_plan(&plan))
                        .map_err(|err| err.to_string())
                });
            },
        ));
    }
    {
        let app = app.clone();
        scenes_group.add(&widgets::button_row(
            "Apply active scene",
            "Preview, then start the wallpaper backend.",
            "Apply",
            true,
            move || {
                app.run_with_runner(
                    |runner| {
                        let preview = integrations::wallpaper_preview(runner)
                            .map(|plan| format::wallpaper_plan(&plan))
                            .map_err(|err| format!("preview failed: {err}"))?;
                        integrations::wallpaper_apply_detached()
                            .map(|text| format!("{preview}\n\n{text}"))
                            .map_err(|err| format!("{preview}\n\nerror: {err}"))
                    },
                    |app, result| match result {
                        Ok(body) => app.report("Wallpaper applied", &body),
                        Err(err) => app.report("Apply failed", &err),
                    },
                );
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
                            let app = app.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app.report("Clear scenes failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    scenes_page.add(&scenes_group);

    if let Some(selection) = &selection {
        scenes_page.add(&scene_editor(app, selection));
    }

    let sessions_group = widgets::group(
        "Session bindings",
        Some("A session name selects its scene."),
    );
    let bindings_text = status
        .as_ref()
        .map(|status| {
            if status.session_scenes.is_empty() {
                "none".to_owned()
            } else {
                status
                    .session_scenes
                    .iter()
                    .map(|(session, scene)| format!("{session} → {scene}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        })
        .unwrap_or_else(|_| "unavailable".to_owned());
    sessions_group.add(&widgets::info_row("Bindings", &bindings_text));
    let session_name = adw::EntryRow::new();
    session_name.set_title("Session name");
    sessions_group.add(&session_name);
    {
        let app = app.clone();
        let session_name = session_name.clone();
        sessions_group.add(&widgets::button_row(
            "Unbind session",
            "Remove this session's scene so the active scene is used.",
            "Unbind",
            false,
            move || {
                let session = session_name.text().to_string();
                let session = session.trim();
                if session.is_empty() {
                    app.toast("Enter a session name");
                    return;
                }
                match integrations::wallpaper_unbind_session(app.runner.as_ref(), session) {
                    Ok(value) => app.toast(format!(
                        "Session \"{session}\" unbound: {}",
                        format::pretty(&value)
                    )),
                    Err(err) => app.report("Unbind failed", &err.to_string()),
                }
            },
        ));
    }
    sessions_page.add(&sessions_group);

    let edit_group = widgets::group(
        "Create or update a scene",
        Some(
            "Saving an image creates the scene if needed. \"default\" covers every workspace without an override.",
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
            pick_file(
                &app,
                "Choose a wallpaper image",
                "Images",
                &["*.png", "*.jpg", "*.jpeg", "*.webp", "*.gif", "*.avif"],
                &picked,
                &image_info,
            );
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
            "Save this image for the workspace.",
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
                    Ok(value) => {
                        app.toast(format!(
                            "Saved \"{scene}\" ({workspace}): {}",
                            format::pretty(&value)
                        ));
                        let rebuild_app = app.clone();
                        rebuild_app.rebuild_deferred();
                    }
                    Err(err) => app.report("Save scene failed", &err.to_string()),
                }
            },
        ));
    }
    scenes_page.add(&edit_group);

    let transfer_group = widgets::group(
        "Export and import scenes",
        Some("Scene files are the tool's own JSON; imports keep metadata."),
    );
    let export_path = adw::EntryRow::new();
    export_path.set_title("Export path");
    export_path.set_tooltip_text(Some("Leave blank to print the scene JSON instead"));
    transfer_group.add(&export_path);
    if let Some(selection) = &selection {
        let app = app.clone();
        let selection = selection.clone();
        let export_path = export_path.clone();
        let path_entry = export_path.clone();
        let button = gtk::Button::with_label("Export");
        button.set_valign(gtk::Align::Center);
        button.connect_clicked(move |_| {
            let Some(scene) = selection.selected() else {
                return;
            };
            let path = path_entry.text().to_string();
            let path = path.trim();
            let path = (!path.is_empty()).then(|| PathBuf::from(path));
            match integrations::wallpaper_export(app.runner.as_ref(), &scene, path.as_deref()) {
                Ok(text) => app.report(&format!("Exported \"{scene}\""), &text),
                Err(err) => app.report("Export failed", &err.to_string()),
            }
        });
        export_path.add_suffix(&button);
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
            pick_file(
                &app,
                "Choose a scene JSON file",
                "Scene JSON",
                &["*.json"],
                &picked,
                &import_info,
            );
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
            "Import a scene bundle from a file.",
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
                    Ok(value) => {
                        app.toast(format!("Imported: {}", format::pretty(&value)));
                        let rebuild_app = app.clone();
                        rebuild_app.rebuild_deferred();
                    }
                    Err(err) => app.report("Import failed", &err.to_string()),
                }
            },
        ));
    }
    advanced_page.add(&transfer_group);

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
        Err(err) => bindings.add(&app.error_row("Bindings unavailable", &err.to_string())),
    }
    sessions_page.add(&bindings);
    let scenes_json = app.json_editor_with_default(
        &state_path,
        "Saved scenes (JSON)",
        "loom-wallpaper's own store, not the niri config. Read on the next apply.",
        "{\"scenes\":{}}",
    );
    advanced_page.add(&scenes_json);

    widgets::tabs(vec![
        (
            "overview",
            "Overview",
            "preferences-desktop-wallpaper-symbolic",
            overview_page.upcast(),
        ),
        (
            "scenes",
            "Scenes",
            "image-x-generic-symbolic",
            scenes_page.upcast(),
        ),
        (
            "sessions",
            "Sessions",
            "view-restore-symbolic",
            sessions_page.upcast(),
        ),
        (
            "advanced",
            "Advanced",
            "applications-engineering-symbolic",
            advanced_page.upcast(),
        ),
    ])
}

/// A row with a suffix switch, returned separately so callers can connect it.
fn toggle_row(title: &str, subtitle: &str, active: bool) -> (adw::ActionRow, gtk::Switch) {
    let row = widgets::info_row(title, subtitle);
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk::Align::Center);
    row.add_suffix(&switch);
    (row, switch)
}

/// The New / Duplicate / Rename / Delete menu next to the scene selector.
/// `name` supplies the name for New, the copy name for Duplicate and the new
/// name for Rename.
fn scene_actions(
    app: &Rc<App>,
    selection: &SceneSelection,
    name: &adw::EntryRow,
) -> gtk::MenuButton {
    let button = gtk::MenuButton::new();
    button.set_icon_name("view-more-symbolic");
    button.set_tooltip_text(Some("Scene actions"));
    button.add_css_class("flat");
    button.set_valign(gtk::Align::Center);

    let popover = gtk::Popover::new();
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu.set_margin_top(6);
    menu.set_margin_bottom(6);
    menu.set_margin_start(6);
    menu.set_margin_end(6);
    let item = |label: &str| {
        let item = gtk::Button::with_label(label);
        item.add_css_class("flat");
        item.set_halign(gtk::Align::Fill);
        item
    };
    let new_item = item("New scene");
    let duplicate_item = item("Duplicate scene");
    let rename_item = item("Rename scene");
    let delete_item = item("Delete scene");
    menu.append(&new_item);
    menu.append(&duplicate_item);
    menu.append(&rename_item);
    menu.append(&delete_item);
    popover.set_child(Some(&menu));
    button.set_popover(Some(&popover));

    {
        let app = app.clone();
        let name = name.clone();
        new_item.connect_clicked(move |_| {
            let scene = name.text().to_string();
            let scene = scene.trim();
            if scene.is_empty() {
                app.toast("Enter a scene name");
                return;
            }
            match integrations::wallpaper_scene_create(app.runner.as_ref(), scene) {
                Ok(value) => {
                    app.toast(format!("Created \"{scene}\": {}", format::pretty(&value)));
                    app.rebuild_deferred();
                }
                Err(err) => app.report("Create scene failed", &err.to_string()),
            }
        });
    }
    {
        let app = app.clone();
        let selection = selection.clone();
        let name = name.clone();
        duplicate_item.connect_clicked(move |_| {
            let Some(source) = selection.selected() else {
                return;
            };
            let destination = name.text().to_string();
            let destination = destination.trim();
            if destination.is_empty() {
                app.toast("Enter a name for the copy");
                return;
            }
            match integrations::wallpaper_scene_duplicate(app.runner.as_ref(), &source, destination)
            {
                Ok(value) => {
                    app.toast(format!("Duplicated: {}", format::pretty(&value)));
                    app.rebuild_deferred();
                }
                Err(err) => app.report("Duplicate scene failed", &err.to_string()),
            }
        });
    }
    {
        let app = app.clone();
        let selection = selection.clone();
        let name = name.clone();
        rename_item.connect_clicked(move |_| {
            let Some(old) = selection.selected() else {
                return;
            };
            let new = name.text().to_string();
            let new = new.trim();
            if new.is_empty() {
                app.toast("Enter the new scene name");
                return;
            }
            match integrations::wallpaper_scene_rename(app.runner.as_ref(), &old, new) {
                Ok(value) => {
                    app.toast(format!("Renamed: {}", format::pretty(&value)));
                    app.rebuild_deferred();
                }
                Err(err) => app.report("Rename scene failed", &err.to_string()),
            }
        });
    }
    {
        let app = app.clone();
        let selection = selection.clone();
        delete_item.connect_clicked(move |_| {
            let Some(scene) = selection.selected() else {
                return;
            };
            let app = app.clone();
            app.clone().confirm(
                "Delete this wallpaper scene?",
                &format!("\"{scene}\" and its images are removed."),
                "Delete scene",
                move || match integrations::wallpaper_delete(app.runner.as_ref(), &scene) {
                    Ok(value) => {
                        app.toast(format!("Deleted \"{scene}\": {}", format::pretty(&value)));
                        app.rebuild_deferred();
                    }
                    Err(err) => app.report("Delete scene failed", &err.to_string()),
                },
            );
        });
    }
    button
}

const FITS: [&str; 4] = ["cover", "contain", "stretch", "tile"];
const EASINGS: [&str; 4] = ["linear", "in", "out", "in-out"];

/// Editors for one scene: fit, backdrop, transition, random, playlist and time
/// rules. Every control writes through the CLI and refreshes from `show`.
fn scene_editor(app: &Rc<App>, selection: &SceneSelection) -> adw::PreferencesGroup {
    let group = widgets::group(
        "Scene appearance and rotation",
        Some("Edits apply to the selected scene; the daemon picks them up without a restart."),
    );

    let fit = adw::ComboRow::new();
    fit.set_title("Fit");
    let fit_model = gtk::StringList::new(&FITS);
    fit.set_model(Some(&fit_model));
    fit.set_subtitle("How the image is fitted to each output.");
    group.add(&fit);

    let (random_row, random) = toggle_row(
        "Random image",
        "Pick a scene image per five-minute slot instead of the default.",
        false,
    );
    group.add(&random_row);

    let backdrop = adw::EntryRow::new();
    backdrop.set_title("Backdrop colour");
    backdrop.set_text("none");
    backdrop.set_tooltip_text(Some("#RRGGBB, #RRGGBBAA or none"));
    group.add(&backdrop);

    let transition_ms = adw::EntryRow::new();
    transition_ms.set_title("Transition (milliseconds)");
    transition_ms.set_text("none");
    transition_ms.set_tooltip_text(Some("A duration in ms, or none"));
    group.add(&transition_ms);

    let easing = adw::ComboRow::new();
    easing.set_title("Easing");
    let easing_model = gtk::StringList::new(&EASINGS);
    easing.set_model(Some(&easing_model));
    group.add(&easing);

    let playlist_row = widgets::info_row("Playlist", "none");
    group.add(&playlist_row);
    let playlist_image = adw::EntryRow::new();
    playlist_image.set_title("Playlist image");
    group.add(&playlist_image);
    let playlist_interval = adw::EntryRow::new();
    playlist_interval.set_title("Playlist interval (seconds)");
    playlist_interval.set_text("300");
    group.add(&playlist_interval);
    let (shuffle_row, shuffle) = toggle_row(
        "Shuffle playlist",
        "Rotate playlist images in a stable shuffled order.",
        false,
    );
    group.add(&shuffle_row);

    let rules_row = widgets::info_row("Time rules", "none");
    group.add(&rules_row);
    let rule_start = adw::EntryRow::new();
    rule_start.set_title("Rule start (HH:MM)");
    group.add(&rule_start);
    let rule_end = adw::EntryRow::new();
    rule_end.set_title("Rule end (HH:MM)");
    group.add(&rule_end);
    let rule_image = adw::EntryRow::new();
    rule_image.set_title("Rule image");
    group.add(&rule_image);
    let rule_index = adw::EntryRow::new();
    rule_index.set_title("Rule index to remove (1-based)");
    group.add(&rule_index);

    let guard = Rc::new(Cell::new(false));
    let current: Rc<dyn Fn() -> Option<String>> = {
        let selection = selection.clone();
        Rc::new(move || selection.selected())
    };

    let refresh: Rc<dyn Fn()> = {
        let app = app.clone();
        let current = current.clone();
        let guard = guard.clone();
        let fit = fit.clone();
        let random = random.clone();
        let backdrop = backdrop.clone();
        let transition_ms = transition_ms.clone();
        let easing = easing.clone();
        let playlist_row = playlist_row.clone();
        let playlist_interval = playlist_interval.clone();
        let shuffle = shuffle.clone();
        let rules_row = rules_row.clone();
        Rc::new(move || {
            let Some(name) = current() else {
                return;
            };
            let value = match integrations::wallpaper_show(app.runner.as_ref(), &name) {
                Ok(value) => value,
                Err(err) => {
                    let text =
                        gtk::glib::markup_escape_text(&format!("scene details unavailable: {err}"));
                    playlist_row.set_subtitle(&text);
                    rules_row.set_subtitle(&text);
                    return;
                }
            };
            let Some(object) = value.as_object() else {
                return;
            };
            let fit_name = object
                .get("fit")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("cover");
            let backdrop_text = object
                .get("backdrop")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let transition = object.get("transition");
            let transition_text = transition
                .and_then(|transition| transition.get("duration_ms"))
                .and_then(serde_json::Value::as_u64)
                .map(|ms| ms.to_string());
            let easing_name = transition
                .and_then(|transition| transition.get("easing"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("in-out");
            let random_on = object
                .get("random")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let playlist = object.get("playlist");
            let images = playlist
                .and_then(|playlist| playlist.get("images"))
                .and_then(serde_json::Value::as_array)
                .map(|images| {
                    images
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|images| !images.is_empty())
                .unwrap_or_else(|| "none".to_owned());
            let interval = playlist
                .and_then(|playlist| playlist.get("interval_secs"))
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(300)
                .to_string();
            let shuffle_on = playlist
                .and_then(|playlist| playlist.get("shuffle"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let rules = object
                .get("time_rules")
                .and_then(serde_json::Value::as_array)
                .map(|rules| {
                    rules
                        .iter()
                        .enumerate()
                        .map(|(index, rule)| {
                            format!(
                                "{}. {}–{} {}",
                                index + 1,
                                rule.get("start")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("?"),
                                rule.get("end")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("?"),
                                rule.get("image")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("?"),
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .filter(|rules| !rules.is_empty())
                .unwrap_or_else(|| "none".to_owned());

            guard.set(true);
            fit.set_selected(
                FITS.iter()
                    .position(|candidate| *candidate == fit_name)
                    .unwrap_or(0) as u32,
            );
            backdrop.set_text(backdrop_text.as_deref().unwrap_or("none"));
            transition_ms.set_text(transition_text.as_deref().unwrap_or("none"));
            easing.set_selected(
                EASINGS
                    .iter()
                    .position(|candidate| *candidate == easing_name)
                    .unwrap_or(3) as u32,
            );
            random.set_active(random_on);
            playlist_interval.set_text(&interval);
            shuffle.set_active(shuffle_on);
            playlist_row.set_subtitle(&gtk::glib::markup_escape_text(&images));
            rules_row.set_subtitle(&gtk::glib::markup_escape_text(&rules));
            guard.set(false);
        })
    };

    {
        let app = app.clone();
        let guard = guard.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        fit.connect_selected_notify(move |combo| {
            if guard.get() {
                return;
            }
            let Some(scene) = current() else {
                return;
            };
            let fit = FITS[combo.selected() as usize];
            match integrations::wallpaper_fit(app.runner.as_ref(), &scene, fit) {
                Ok(_) => refresh(),
                Err(err) => app.report("Fit failed", &err.to_string()),
            }
        });
    }
    {
        let app = app.clone();
        let guard = guard.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        random.connect_notify_local(Some("active"), move |switch, _| {
            if guard.get() {
                return;
            }
            let Some(scene) = current() else {
                return;
            };
            match integrations::wallpaper_random(app.runner.as_ref(), &scene, switch.is_active()) {
                Ok(_) => refresh(),
                Err(err) => app.report("Random toggle failed", &err.to_string()),
            }
        });
    }
    {
        let app = app.clone();
        let backdrop = backdrop.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        group.add(&widgets::button_row(
            "Save backdrop",
            "Colour behind letterboxed images and on outputs with no image.",
            "Save",
            false,
            move || {
                let Some(scene) = current() else {
                    return;
                };
                let text = backdrop.text().to_string();
                match integrations::wallpaper_backdrop(app.runner.as_ref(), &scene, text.trim()) {
                    Ok(_) => refresh(),
                    Err(err) => app.report("Backdrop failed", &err.to_string()),
                }
            },
        ));
    }
    {
        let app = app.clone();
        let transition_ms = transition_ms.clone();
        let easing = easing.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        group.add(&widgets::button_row(
            "Save transition",
            "Cross-fade duration; none disables it.",
            "Save",
            false,
            move || {
                let Some(scene) = current() else {
                    return;
                };
                let text = transition_ms.text().to_string();
                let text = text.trim();
                let duration = if text.is_empty() { "none" } else { text };
                let easing = EASINGS[easing.selected() as usize];
                match integrations::wallpaper_transition(
                    app.runner.as_ref(),
                    &scene,
                    duration,
                    easing,
                ) {
                    Ok(_) => refresh(),
                    Err(err) => app.report("Transition failed", &err.to_string()),
                }
            },
        ));
    }
    {
        let app = app.clone();
        let playlist_image = playlist_image.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        group.add(&widgets::button_row(
            "Add playlist image",
            "Adds an image to the rotation for the selected scene.",
            "Add",
            false,
            move || {
                let Some(scene) = current() else {
                    return;
                };
                let image = playlist_image.text().to_string();
                let image = image.trim();
                if image.is_empty() {
                    app.toast("Enter a playlist image path");
                    return;
                }
                match integrations::wallpaper_playlist_add(app.runner.as_ref(), &scene, image) {
                    Ok(_) => refresh(),
                    Err(err) => app.report("Playlist add failed", &err.to_string()),
                }
            },
        ));
    }
    {
        let app = app.clone();
        let playlist_image = playlist_image.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        group.add(&widgets::button_row(
            "Remove playlist image",
            "Removes the path from the selected scene's playlist.",
            "Remove",
            false,
            move || {
                let Some(scene) = current() else {
                    return;
                };
                let image = playlist_image.text().to_string();
                let image = image.trim();
                if image.is_empty() {
                    app.toast("Enter a playlist image path");
                    return;
                }
                match integrations::wallpaper_playlist_remove(app.runner.as_ref(), &scene, image) {
                    Ok(_) => refresh(),
                    Err(err) => app.report("Playlist remove failed", &err.to_string()),
                }
            },
        ));
    }
    {
        let app = app.clone();
        let playlist_interval = playlist_interval.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        group.add(&widgets::button_row(
            "Save playlist interval",
            "Seconds each playlist image stays; at least 1.",
            "Save",
            false,
            move || {
                let Some(scene) = current() else {
                    return;
                };
                let text = playlist_interval.text().to_string();
                match integrations::wallpaper_playlist_interval(
                    app.runner.as_ref(),
                    &scene,
                    text.trim(),
                ) {
                    Ok(_) => refresh(),
                    Err(err) => app.report("Playlist interval failed", &err.to_string()),
                }
            },
        ));
    }
    {
        let app = app.clone();
        let guard = guard.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        shuffle.connect_notify_local(Some("active"), move |switch, _| {
            if guard.get() {
                return;
            }
            let Some(scene) = current() else {
                return;
            };
            match integrations::wallpaper_playlist_shuffle(
                app.runner.as_ref(),
                &scene,
                switch.is_active(),
            ) {
                Ok(_) => refresh(),
                Err(err) => app.report("Shuffle toggle failed", &err.to_string()),
            }
        });
    }
    {
        let app = app.clone();
        let rule_start = rule_start.clone();
        let rule_end = rule_end.clone();
        let rule_image = rule_image.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        group.add(&widgets::button_row(
            "Add time rule",
            "First matching HH:MM–HH:MM range wins over workspace and playlist images.",
            "Add",
            false,
            move || {
                let Some(scene) = current() else {
                    return;
                };
                let start = rule_start.text().to_string();
                let end = rule_end.text().to_string();
                let image = rule_image.text().to_string();
                if start.trim().is_empty() || end.trim().is_empty() || image.trim().is_empty() {
                    app.toast("Enter start, end and image for the rule");
                    return;
                }
                match integrations::wallpaper_rule_add(
                    app.runner.as_ref(),
                    &scene,
                    start.trim(),
                    end.trim(),
                    image.trim(),
                ) {
                    Ok(_) => refresh(),
                    Err(err) => app.report("Add rule failed", &err.to_string()),
                }
            },
        ));
    }
    {
        let app = app.clone();
        let rule_index = rule_index.clone();
        let current = current.clone();
        let refresh = refresh.clone();
        group.add(&widgets::button_row(
            "Remove time rule",
            "Uses the 1-based index shown in the time rules list.",
            "Remove",
            false,
            move || {
                let Some(scene) = current() else {
                    return;
                };
                let index = rule_index.text().to_string();
                match integrations::wallpaper_rule_remove(app.runner.as_ref(), &scene, index.trim())
                {
                    Ok(_) => refresh(),
                    Err(err) => app.report("Remove rule failed", &err.to_string()),
                }
            },
        ));
    }

    {
        let refresh = refresh.clone();
        selection.combo.connect_selected_notify(move |_| refresh());
    }
    refresh();
    group
}

fn remove_wallpaper(app: &Rc<App>, scene: &str, workspace: &str) {
    match integrations::wallpaper_unset(app.runner.as_ref(), scene, workspace) {
        Ok(value) => {
            app.toast(format!(
                "Removed {workspace} from \"{scene}\": {}",
                format::pretty(&value)
            ));
            let app = app.clone();
            app.rebuild_deferred();
        }
        Err(err) => app.report("Remove wallpaper failed", &err.to_string()),
    }
}

/// Opens a file picker and writes the chosen path plus its name and size into
/// the entry/info rows. The path entry stays editable as a fallback.
fn pick_file(
    app: &Rc<App>,
    title: &str,
    filter_name: &str,
    patterns: &[&str],
    entry: &adw::EntryRow,
    info: &adw::ActionRow,
) {
    let dialog = gtk::FileDialog::builder()
        .title(title)
        .filters(&widgets::file_filters(filter_name, patterns))
        .build();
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
            apply_picked_path(&entry, &info, &path);
        },
    );
}

/// Applies a chosen path to the form; kept separate so the propagation from
/// the native dialog to the form can be tested without opening a dialog.
pub(crate) fn apply_picked_path(
    entry: &adw::EntryRow,
    info: &adw::ActionRow,
    path: &std::path::Path,
) {
    entry.set_text(&path.display().to_string());
    match file_description(path) {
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

#[cfg(test)]
mod tests {
    use super::file_description;

    #[test]
    fn picked_files_are_checked_before_use() {
        let dir = std::env::temp_dir().join(format!("loom-wallpaper-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("image with spaces.png");
        std::fs::write(&image, b"not really a png").unwrap();

        let description = file_description(&image).unwrap();
        assert!(
            description.contains("image with spaces.png"),
            "{description}"
        );
        assert!(
            file_description(&dir).is_err(),
            "a directory must be rejected"
        );
        assert!(
            file_description(&dir.join("absent.png")).is_err(),
            "a missing file must be rejected"
        );
    }
}
