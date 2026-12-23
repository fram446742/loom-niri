//! Wallpaper: scenes, apply previews and workspace/session bindings.

use std::cell::{Cell, RefCell};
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
        {
            // A whole-app reload rebuilds this page; the guard makes it ask
            // first when the name entry holds text that was not used yet.
            let scene_name = scene_name.clone();
            app.register_draft(Rc::new(move || !scene_name.text().trim().is_empty()));
        }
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
        for group in scene_editor(app, selection) {
            scenes_page.add(&group);
        }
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
/// The target edited before the assignment rows choose one (Task 6).
const SHARED_TARGET: &str = "default";

/// Unsaved edits for one target of one scene.
///
/// Nothing reaches the store until Save: the appearance rows, the playlist
/// list and the interval/shuffle rows only mutate this value. Revert replaces
/// it with a fresh read of the scene.
#[derive(Clone, Debug, PartialEq)]
struct WallpaperDraft {
    target: String,
    image: Option<String>,
    playlist: Option<integrations::WallpaperPlaylist>,
    fit: String,
    backdrop: Option<String>,
    /// Cross-fade duration in milliseconds; `None` disables it.
    transition: Option<String>,
    easing: String,
    random: bool,
}

impl WallpaperDraft {
    /// Reads one target, the appearance fields and the time rules from the
    /// CLI.
    fn load(
        runner: &dyn integrations::CommandRunner,
        scene: &str,
        key: &str,
    ) -> Result<SceneSnapshot, integrations::IntegrationError> {
        let target = integrations::wallpaper_targets(runner, scene)?
            .into_iter()
            .find(|target| target.key == key)
            .unwrap_or(integrations::WallpaperTarget {
                key: key.to_owned(),
                image: None,
                playlist: None,
                playlist_shared: false,
                problem: None,
            });
        let playlist_shared = target.playlist_shared;
        let value = integrations::wallpaper_show(runner, scene)?;
        Ok(SceneSnapshot {
            draft: Self::from_show(&value, target),
            rules: rules_from_show(&value),
            playlist_shared,
        })
    }

    fn from_show(value: &serde_json::Value, target: integrations::WallpaperTarget) -> Self {
        let transition = value.get("transition");
        Self {
            target: target.key,
            image: target.image,
            playlist: target.playlist,
            fit: value
                .get("fit")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("cover")
                .to_owned(),
            backdrop: value
                .get("backdrop")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            transition: transition
                .and_then(|transition| transition.get("duration_ms"))
                .and_then(serde_json::Value::as_u64)
                .map(|ms| ms.to_string()),
            easing: transition
                .and_then(|transition| transition.get("easing"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("in-out")
                .to_owned(),
            random: value
                .get("random")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        }
    }

    fn images(&self) -> Vec<String> {
        self.playlist
            .as_ref()
            .map(|playlist| playlist.images.clone())
            .unwrap_or_default()
    }

    fn interval(&self) -> u64 {
        self.playlist
            .as_ref()
            .map(|playlist| playlist.interval_secs)
            .unwrap_or(1)
    }

    fn shuffle(&self) -> bool {
        self.playlist
            .as_ref()
            .map(|playlist| playlist.shuffle)
            .unwrap_or(false)
    }

    /// Sets the interval, creating the playlist when the target has none.
    fn with_interval(&mut self, interval: u64) {
        let playlist = self.playlist.get_or_insert_with(empty_playlist);
        playlist.interval_secs = interval;
    }

    fn with_shuffle(&mut self, shuffle: bool) {
        let playlist = self.playlist.get_or_insert_with(empty_playlist);
        playlist.shuffle = shuffle;
    }

    fn add_image(&mut self, image: &str) {
        let playlist = self.playlist.get_or_insert_with(empty_playlist);
        if !playlist.images.iter().any(|existing| existing == image) {
            playlist.images.push(image.to_owned());
        }
    }

    fn move_image(&mut self, from: usize, to: usize) {
        if let Some(playlist) = self.playlist.as_mut()
            && from < playlist.images.len()
            && to < playlist.images.len()
        {
            playlist.images.swap(from, to);
        }
    }

    fn remove_image(&mut self, index: usize) {
        if let Some(playlist) = self.playlist.as_mut()
            && index < playlist.images.len()
        {
            playlist.images.remove(index);
        }
    }
}

/// An unloaded draft: every widget is reset to this after a failed read.
fn empty_draft() -> WallpaperDraft {
    WallpaperDraft {
        target: SHARED_TARGET.to_owned(),
        image: None,
        playlist: None,
        fit: String::new(),
        backdrop: None,
        transition: None,
        easing: String::new(),
        random: false,
    }
}

/// One read of a scene: the draftable fields, the time rules and whether the
/// shown playlist is the scene-wide fallback.
struct SceneSnapshot {
    draft: WallpaperDraft,
    rules: Vec<RuleDraft>,
    playlist_shared: bool,
}

fn empty_playlist() -> integrations::WallpaperPlaylist {
    integrations::WallpaperPlaylist {
        images: Vec::new(),
        interval_secs: 1,
        shuffle: false,
    }
}

/// Whether two image lists hold the same images, ignoring order.
fn same_images(left: &[String], right: &[String]) -> bool {
    let mut left = left.to_vec();
    let mut right = right.to_vec();
    left.sort();
    right.sort();
    left == right
}

/// The images of a `scene playlist … list` JSON reply (a missing or null
/// playlist has none).
fn listed_images(value: &serde_json::Value) -> Vec<String> {
    value
        .get("playlist")
        .filter(|playlist| !playlist.is_null())
        .and_then(|playlist| playlist.get("images"))
        .and_then(serde_json::Value::as_array)
        .map(|images| {
            images
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// What a multi-file pick does to a draft: one file replaces the target image
/// and clears its playlist, several files are added to the playlist and clear
/// the image.
fn apply_picked_images(draft: &mut WallpaperDraft, paths: &[PathBuf]) {
    match paths {
        [] => {}
        [one] => {
            draft.image = Some(one.display().to_string());
            draft.playlist = None;
        }
        many => {
            draft.image = None;
            for path in many {
                draft.add_image(&path.display().to_string());
            }
        }
    }
}

/// The interval a text field holds: a positive whole number of seconds.
fn parse_interval(text: &str) -> Option<u64> {
    text.trim()
        .parse::<u64>()
        .ok()
        .filter(|seconds| *seconds > 0)
}

/// Whether the draft has edits that a target switch would discard. A failed
/// load has no baseline, so it is not treated as dirty.
fn draft_is_dirty(
    draft: &WallpaperDraft,
    saved: Option<&WallpaperDraft>,
    rules: &[RuleDraft],
    saved_rules: &[RuleDraft],
) -> bool {
    saved.is_some_and(|saved| draft != saved) || rules != saved_rules
}

/// One time rule in the draft: the fields `scene rule add` takes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RuleDraft {
    start: String,
    end: String,
    image: String,
}

fn rules_from_show(value: &serde_json::Value) -> Vec<RuleDraft> {
    value
        .get("time_rules")
        .and_then(serde_json::Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .map(|rule| RuleDraft {
                    start: rule
                        .get("start")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    end: rule
                        .get("end")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    image: rule
                        .get("image")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Replaces the stored time rules with the draft: remove from the end so the
/// remaining 1-based indices stay valid, then add every draft rule in order.
fn apply_rules(
    runner: &dyn integrations::CommandRunner,
    scene: &str,
    saved: &[RuleDraft],
    draft: &[RuleDraft],
) -> Vec<String> {
    let mut errors = Vec::new();
    if saved == draft {
        return errors;
    }
    for index in (1..=saved.len()).rev() {
        if let Err(err) = integrations::wallpaper_rule_remove(runner, scene, &index.to_string()) {
            errors.push(format!("rule remove {index}: {err}"));
        }
    }
    for rule in draft {
        if let Err(err) =
            integrations::wallpaper_rule_add(runner, scene, &rule.start, &rule.end, &rule.image)
        {
            errors.push(format!("rule add {}–{}: {err}", rule.start, rule.end));
        }
    }
    errors
}

/// A render callback stored behind a weak self-reference: a row mutates the
/// draft and then asks the list to render itself again.
type Rerender = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// Work a target row runs after its target is selected.
type TargetAction = Rc<dyn Fn()>;

/// Switches the edited target, confirming first when the draft is dirty.
type WithTarget = Rc<dyn Fn(String, TargetAction)>;

fn clear_rows(container: &gtk::ListBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

/// Applies the draft through the CLI in order, returning one message per
/// failed step. A failed step does not stop the steps after it.
///
/// `shared` says the shown playlist is the scene-wide fallback and
/// `clear_shared` says the user confirmed clearing it.
fn apply_draft(
    runner: &dyn integrations::CommandRunner,
    scene: &str,
    saved: &WallpaperDraft,
    draft: &WallpaperDraft,
    shared: bool,
    clear_shared: bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut record =
        |what: &str, result: Result<serde_json::Value, integrations::IntegrationError>| {
            if let Err(err) = result {
                errors.push(format!("{what}: {err}"));
            }
        };

    if draft.fit != saved.fit {
        record(
            "fit",
            integrations::wallpaper_fit(runner, scene, &draft.fit),
        );
    }
    if draft.backdrop != saved.backdrop {
        record(
            "backdrop",
            integrations::wallpaper_backdrop(
                runner,
                scene,
                draft.backdrop.as_deref().unwrap_or("none"),
            ),
        );
    }
    if draft.transition != saved.transition || draft.easing != saved.easing {
        record(
            "transition",
            integrations::wallpaper_transition(
                runner,
                scene,
                draft.transition.as_deref().unwrap_or("none"),
                &draft.easing,
            ),
        );
    }
    if draft.random != saved.random {
        record(
            "random",
            integrations::wallpaper_random(runner, scene, draft.random),
        );
    }
    if draft.image != saved.image {
        let result = match &draft.image {
            Some(image) => {
                integrations::wallpaper_set_target_image(runner, scene, &draft.target, image)
            }
            None => integrations::wallpaper_clear_target(runner, scene, &draft.target),
        };
        record("image", result);
    }

    let images_changed = draft.images() != saved.images();
    let interval_changed = draft.interval() != saved.interval();
    let shuffle_changed = draft.shuffle() != saved.shuffle();
    let clearing = images_changed && draft.images().is_empty() && !saved.images().is_empty();
    let interval = draft.interval().to_string();
    let shuffle = if draft.shuffle() { "on" } else { "off" };

    if clearing {
        // Emptying a playlist that only exists as the scene-wide fallback is
        // confirmed first and clears that fallback; anything else clears the
        // target's own playlist.
        let result = if shared {
            clear_shared.then(|| integrations::wallpaper_playlist_clear(runner, scene, None))
        } else {
            Some(integrations::wallpaper_playlist_clear(
                runner,
                scene,
                Some(&draft.target),
            ))
        };
        if let Some(result) = result {
            record("playlist clear", result);
        }
    }

    // Interval/shuffle edits are applied after a clear, not skipped by it:
    // the draft still holds them when the images were emptied. They edit the
    // legacy fallback while it is the playlist shown, and the target only
    // once images are materialised under it.
    let mut edit_legacy = shared;
    if images_changed && !clearing {
        // Reconcile against what the target actually stores. A shared
        // playlist has no target playlist by definition, so the base is
        // empty and the draft is materialised as-is.
        let target_base = if shared {
            Vec::new()
        } else {
            match integrations::wallpaper_playlist(runner, scene, &draft.target, "list", None) {
                Ok(value) => listed_images(&value),
                Err(err) => {
                    record("playlist list", Err(err));
                    Vec::new()
                }
            }
        };
        // A reorder of the shared fallback must move the legacy
        // playlist, not copy it under the target.
        let move_base = if shared {
            match integrations::wallpaper_playlist_legacy(runner, scene, "list", None) {
                Ok(value) => listed_images(&value),
                Err(err) => {
                    record("playlist list", Err(err));
                    Vec::new()
                }
            }
        } else {
            target_base.clone()
        };
        if move_base.len() == draft.images().len() && same_images(&move_base, &draft.images()) {
            // Same images, different order: persist it as moves so
            // Up/Down does not replace the whole playlist.
            let mut working = move_base;
            for (to, image) in draft.images().iter().enumerate() {
                if working.get(to) == Some(image) {
                    continue;
                }
                if let Some(from) = working.iter().position(|existing| existing == image) {
                    let result = if shared {
                        integrations::wallpaper_playlist_legacy_move(
                            runner,
                            scene,
                            from + 1,
                            to + 1,
                        )
                    } else {
                        integrations::wallpaper_playlist_move(
                            runner,
                            scene,
                            &draft.target,
                            from + 1,
                            to + 1,
                        )
                    };
                    // The local list follows the store only when the
                    // command succeeded; a failed move stops the
                    // reorder instead of issuing moves from a stale
                    // order.
                    match result {
                        Ok(_) => {
                            let moved = working.remove(from);
                            working.insert(to, moved);
                        }
                        Err(err) => {
                            record("playlist move", Err(err));
                            break;
                        }
                    }
                }
            }
        } else {
            edit_legacy = false;
            // Replace instead of patching so a move is persisted in
            // its new order.
            for image in &target_base {
                record(
                    "playlist remove",
                    integrations::wallpaper_playlist(
                        runner,
                        scene,
                        &draft.target,
                        "remove",
                        Some(image),
                    ),
                );
            }
            for image in &draft.images() {
                record(
                    "playlist add",
                    integrations::wallpaper_playlist(
                        runner,
                        scene,
                        &draft.target,
                        "add",
                        Some(image),
                    ),
                );
            }
        }
    }
    if interval_changed {
        record(
            "playlist interval",
            apply_playlist_scalar(
                runner,
                scene,
                &draft.target,
                edit_legacy,
                "interval",
                &interval,
            ),
        );
    }
    if shuffle_changed {
        record(
            "playlist shuffle",
            apply_playlist_scalar(
                runner,
                scene,
                &draft.target,
                edit_legacy,
                "shuffle",
                shuffle,
            ),
        );
    }

    errors
}

/// Applies one playlist setting to the legacy fallback or to the target,
/// matching the playlist the other edits of the same save went to.
fn apply_playlist_scalar(
    runner: &dyn integrations::CommandRunner,
    scene: &str,
    target: &str,
    legacy: bool,
    verb: &str,
    value: &str,
) -> Result<serde_json::Value, integrations::IntegrationError> {
    if legacy {
        integrations::wallpaper_playlist_legacy(runner, scene, verb, Some(value))
    } else {
        integrations::wallpaper_playlist(runner, scene, target, verb, Some(value))
    }
}

/// The workspaces and outputs the compositor currently reports, used to
/// derive the target rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RuntimeTargets {
    /// Workspace name and the output it is on.
    workspaces: Vec<(String, Option<String>)>,
    outputs: Vec<String>,
}

/// Replaces the runtime snapshot in place; returns whether it changed.
///
/// The editor keeps one snapshot so rows can be refreshed on demand without
/// rebuilding the page.
fn refresh_runtime(runtime: &RefCell<RuntimeTargets>, fresh: RuntimeTargets) -> bool {
    let changed = *runtime.borrow() != fresh;
    *runtime.borrow_mut() = fresh;
    changed
}

fn dedupe<T: PartialEq>(items: &mut Vec<T>) {
    let mut unique = Vec::new();
    for item in items.drain(..) {
        if !unique.contains(&item) {
            unique.push(item);
        }
    }
    *items = unique;
}

fn runtime_targets(runner: &dyn integrations::CommandRunner) -> RuntimeTargets {
    let workspaces = integrations::workspaces(runner)
        .unwrap_or_default()
        .into_iter()
        .map(|workspace| {
            (
                workspace
                    .name
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| workspace.idx.to_string()),
                workspace.output.filter(|output| !output.is_empty()),
            )
        })
        .collect::<Vec<_>>();
    let mut outputs: Vec<String> = integrations::display_hdr_outputs(runner)
        .map(|outputs| outputs.into_iter().map(|output| output.name).collect())
        .unwrap_or_default();
    if outputs.is_empty() {
        outputs = workspaces
            .iter()
            .filter_map(|(_, output)| output.clone())
            .collect();
    }
    dedupe(&mut outputs);
    RuntimeTargets {
        workspaces,
        outputs,
    }
}

/// The target key each assignment row edits. Both sharing switches on means
/// one shared target; otherwise the rows follow the runtime workspaces and
/// monitors at the level that is still split.
fn target_keys(
    same_workspaces: bool,
    same_monitors: bool,
    runtime: &RuntimeTargets,
) -> Vec<String> {
    use integrations::TargetKey;
    let mut keys: Vec<TargetKey> = Vec::new();
    match (same_workspaces, same_monitors) {
        (true, true) => keys.push(TargetKey::Shared),
        (true, false) => keys.extend(runtime.outputs.iter().cloned().map(TargetKey::Output)),
        (false, true) => {
            for (workspace, output) in &runtime.workspaces {
                // A name shared by workspaces on different outputs cannot be
                // addressed by `workspace:<name>` alone: each occurrence gets
                // the combined key so every output keeps its own row.
                let shared_name = runtime
                    .workspaces
                    .iter()
                    .filter(|(other, _)| other == workspace)
                    .count()
                    > 1;
                keys.push(match (shared_name, output) {
                    (true, Some(output)) => TargetKey::OutputWorkspace {
                        output: output.clone(),
                        workspace: workspace.clone(),
                    },
                    _ => TargetKey::Workspace(workspace.clone()),
                });
            }
        }
        (false, false) => {
            keys.extend(runtime.workspaces.iter().filter_map(|(workspace, output)| {
                output.as_ref().map(|output| TargetKey::OutputWorkspace {
                    output: output.clone(),
                    workspace: workspace.clone(),
                })
            }))
        }
    }
    let mut keys: Vec<String> = keys.iter().map(TargetKey::canonical).collect();
    dedupe(&mut keys);
    keys
}

/// One assignment row: the title shown, the exact store key it writes and,
/// for an invalid stored key, why it cannot be edited.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TargetRow {
    display: String,
    key: String,
    problem: Option<String>,
}

/// The stored keys that belong to the level the sharing switches show: the
/// shared target, per-monitor, per-workspace or per workspace/monitor pair.
/// Keys from another level stay in the store but are edited by switching the
/// level. A malformed key belongs to no level and is kept everywhere so it is
/// never hidden.
fn stored_keys_for_level(
    keys: &[String],
    same_workspaces: bool,
    same_monitors: bool,
) -> Vec<String> {
    keys.iter()
        .filter(|key| match integrations::TargetKey::parse(key) {
            Err(_) => true,
            Ok(target) => match (same_workspaces, same_monitors) {
                (true, true) => target.is_shared(),
                (true, false) => matches!(target, integrations::TargetKey::Output(_)),
                (false, true) => matches!(
                    target,
                    integrations::TargetKey::Workspace(_)
                        | integrations::TargetKey::LegacyWorkspace(_)
                ),
                (false, false) => matches!(target, integrations::TargetKey::OutputWorkspace { .. }),
            },
        })
        .cloned()
        .collect()
}

/// Stored targets first (a legacy bare key displays as its workspace row but
/// keeps writing the exact stored key), then runtime targets with no row yet.
/// A malformed stored key gets a read-only row carrying its reason.
fn target_rows(stored: &[String], runtime: &[String]) -> Vec<TargetRow> {
    let mut rows: Vec<TargetRow> = Vec::new();
    for key in stored {
        let target = match integrations::TargetKey::parse(key) {
            Ok(target) => target,
            Err(err) => {
                rows.push(TargetRow {
                    display: key.clone(),
                    key: key.clone(),
                    problem: Some(err.to_string()),
                });
                continue;
            }
        };
        let display = target.canonical();
        if let Some(index) = rows.iter().position(|row| row.display == display) {
            let existing = rows[index].clone();
            if existing.key == *key {
                continue;
            }
            // Both the bare and the prefixed key exist: keep both editable
            // under distinct titles instead of hiding one. The "(legacy)"
            // label always follows the bare key, whatever its stored order.
            let is_legacy = |key: &str| {
                matches!(
                    integrations::TargetKey::parse(key),
                    Ok(integrations::TargetKey::LegacyWorkspace(_))
                )
            };
            if is_legacy(key) && !is_legacy(&existing.key) {
                rows.push(TargetRow {
                    display: format!("{display} (legacy \"{key}\")"),
                    key: key.clone(),
                    problem: None,
                });
            } else {
                rows[index].display = format!("{display} (legacy \"{}\")", existing.key);
                rows.push(TargetRow {
                    display,
                    key: key.clone(),
                    problem: None,
                });
            }
        } else {
            rows.push(TargetRow {
                display,
                key: key.clone(),
                problem: None,
            });
        }
    }
    for key in runtime {
        let Ok(target) = integrations::TargetKey::parse(key) else {
            continue;
        };
        let display = target.canonical();
        if !rows.iter().any(|row| row.display == display) {
            rows.push(TargetRow {
                display,
                key: key.clone(),
                problem: None,
            });
        }
    }
    rows
}

/// A one-line summary of what a target stores, for the assignment rows.
fn target_summary(target: &integrations::WallpaperTarget) -> String {
    let mut parts = Vec::new();
    if let Some(image) = &target.image {
        parts.push(format!("image: {image}"));
    }
    if let Some(playlist) = &target.playlist {
        let label = if target.playlist_shared {
            "shared playlist"
        } else {
            "playlist"
        };
        if playlist.images.is_empty() {
            parts.push(format!("{label}: empty"));
        } else {
            parts.push(format!("{label}: {} image(s)", playlist.images.len()));
        }
    }
    if parts.is_empty() {
        "not set".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// A switch row (libadwaita's own switch, not a suffix on an ActionRow).
fn switch_row(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_active(active);
    row
}

/// Shows the draft's image in the entry without treating it as a user edit.
fn show_draft_image(entry: &adw::EntryRow, guard: &Rc<Cell<bool>>, draft: &WallpaperDraft) {
    let previous = guard.replace(true);
    entry.set_text(draft.image.as_deref().unwrap_or(""));
    guard.set(previous);
}

#[cfg(test)]
type TestPicker = Rc<dyn Fn() -> Vec<PathBuf>>;

#[cfg(test)]
thread_local! {
    /// A dialog cannot open in the widget test, so it substitutes the picked
    /// paths.
    static TEST_PICKER: RefCell<Option<TestPicker>> = RefCell::new(None);
}

#[cfg(test)]
pub(crate) fn set_test_picker(picker: Option<TestPicker>) {
    TEST_PICKER.with(|slot| *slot.borrow_mut() = picker);
}

thread_local! {
    /// Set while a picker's nested loop runs: a second pick would re-enter it.
    static PICKING: Cell<bool> = const { Cell::new(false) };
}

/// Marks one picker as running for as long as it lives.
struct Picking;

impl Picking {
    /// Enters the picker, or `None` when one already runs on this thread.
    fn enter() -> Option<Self> {
        PICKING.with(|picking| (!picking.replace(true)).then_some(Self))
    }
}

impl Drop for Picking {
    fn drop(&mut self) {
        PICKING.with(|picking| picking.set(false));
    }
}

/// Opens a multi-select image dialog and blocks until it closes. The callback
/// runs in this thread's main context, so a nested iteration is enough and the
/// caller stays a plain function.
fn pick_images(parent: &impl IsA<gtk::Window>) -> Vec<PathBuf> {
    // The nested loop dispatches events, so a second pick could re-enter here.
    let Some(_picking) = Picking::enter() else {
        return Vec::new();
    };
    #[cfg(test)]
    if let Some(picker) = TEST_PICKER.with(|slot| slot.borrow().clone()) {
        return picker();
    }
    const IMAGE_PATTERNS: [&str; 6] = ["*.png", "*.jpg", "*.jpeg", "*.webp", "*.gif", "*.avif"];
    let dialog = gtk::FileDialog::builder()
        .title("Choose wallpaper images")
        .filters(&widgets::file_filters("Images", &IMAGE_PATTERNS))
        .build();
    let picked: Rc<RefCell<Option<Vec<PathBuf>>>> = Rc::new(RefCell::new(None));
    {
        let picked = picked.clone();
        dialog.open_multiple(Some(parent), None::<&gtk::gio::Cancellable>, move |files| {
            let paths = files
                .map(|files| {
                    (0..files.n_items())
                        .filter_map(|index| files.item(index))
                        .filter_map(|item| item.downcast::<gtk::gio::File>().ok())
                        .filter_map(|file| file.path())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            *picked.borrow_mut() = Some(paths);
        });
    }
    let context = gtk::glib::MainContext::default();
    // `iteration` blocks for an event and returns false when there is nothing
    // left to dispatch, so the loop cannot spin on an empty context. The
    // borrow is released before iterating: the dialog callback writes it.
    loop {
        if picked.borrow().is_some() {
            break;
        }
        if !context.iteration(true) {
            break;
        }
    }
    picked.borrow_mut().take().unwrap_or_default()
}

/// Editors for one scene: target assignment, appearance, playlist and time
/// rules on a draft. Save writes the draft through the CLI; Revert reloads it.
fn scene_editor(app: &Rc<App>, selection: &SceneSelection) -> Vec<adw::PreferencesGroup> {
    let assignment = widgets::group(
        "Assignment",
        Some("The sharing switches choose which target the editor, picker and playlist edit."),
    );
    let same_workspaces = switch_row(
        "Same for every workspace",
        "One image or playlist for all workspaces.",
        true,
    );
    let same_monitors = switch_row(
        "Same for every monitor",
        "One image or playlist for all monitors.",
        true,
    );
    assignment.add(&same_workspaces);
    assignment.add(&same_monitors);
    let targets_list = gtk::ListBox::new();
    targets_list.set_selection_mode(gtk::SelectionMode::None);
    assignment.add(&targets_list);

    let group = widgets::group(
        "Scene appearance and rotation",
        Some(
            "Edits stay in a draft until Save. Revert reloads the selected scene and discards them.",
        ),
    );

    let guard = Rc::new(Cell::new(false));
    let draft = Rc::new(RefCell::new(WallpaperDraft {
        target: SHARED_TARGET.to_owned(),
        image: None,
        playlist: None,
        fit: "cover".to_owned(),
        backdrop: None,
        transition: None,
        easing: "in-out".to_owned(),
        random: false,
    }));
    let saved: Rc<RefCell<Option<WallpaperDraft>>> = Rc::new(RefCell::new(None));
    let rules: Rc<RefCell<Vec<RuleDraft>>> = Rc::new(RefCell::new(Vec::new()));
    let saved_rules: Rc<RefCell<Vec<RuleDraft>>> = Rc::new(RefCell::new(Vec::new()));
    // A scene is loaded, so handlers may edit the draft and Save may run.
    let loaded = Rc::new(Cell::new(false));
    // The shown playlist is the scene-wide fallback.
    let shared = Rc::new(Cell::new(false));
    let current: Rc<dyn Fn() -> Option<String>> = {
        let selection = selection.clone();
        Rc::new(move || selection.selected())
    };
    // The target the draft editor and playlist edit; the assignment rows set it.
    let selected_target = Rc::new(RefCell::new(SHARED_TARGET.to_owned()));
    // One runtime snapshot, refreshed on demand by the Refresh button below.
    let runtime = Rc::new(RefCell::new(runtime_targets(app.runner.as_ref())));
    // The keys the assignment rows currently show, so a toggle change can
    // pick a valid target.
    let current_keys: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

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

    let image_entry = adw::EntryRow::new();
    image_entry.set_title("Image");
    image_entry.set_tooltip_text(Some(
        "One image for this target; picking several fills the playlist instead.",
    ));
    group.add(&image_entry);

    let playlist_source = widgets::info_row("Playlist", "none");
    group.add(&playlist_source);
    let playlist_images = gtk::ListBox::new();
    playlist_images.set_selection_mode(gtk::SelectionMode::None);
    group.add(&playlist_images);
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

    let rules_list = gtk::ListBox::new();
    rules_list.set_selection_mode(gtk::SelectionMode::None);
    group.add(&rules_list);
    let rule_start = adw::EntryRow::new();
    rule_start.set_title("Rule start (HH:MM)");
    group.add(&rule_start);
    let rule_end = adw::EntryRow::new();
    rule_end.set_title("Rule end (HH:MM)");
    group.add(&rule_end);
    let rule_image = adw::EntryRow::new();
    rule_image.set_title("Rule image");
    group.add(&rule_image);

    // Kept as a handle so a failed scene read can disable it.
    let save_button = gtk::Button::with_label("Save draft");
    save_button.add_css_class("suggested-action");
    save_button.set_valign(gtk::Align::Center);
    save_button.set_sensitive(false);

    // Rebuilds the playlist rows from the draft; buttons mutate the draft and
    // ask for another render through a weak self-reference (no Rc cycle).
    let render_playlist: Rc<dyn Fn()> = {
        let container = playlist_images.clone();
        let draft_state = draft.clone();
        let rerender: Rerender = Rc::new(RefCell::new(None));
        let rerender_handle = Rc::downgrade(&rerender);
        let render: Rc<dyn Fn()> = Rc::new(move || {
            clear_rows(&container);
            let images = draft_state.borrow().images();
            if images.is_empty() {
                container.append(&widgets::info_row("Playlist images", "none"));
            }
            let last = images.len().saturating_sub(1);
            for (index, image) in images.iter().enumerate() {
                let row = widgets::info_row(image, &format!("Image {}", index + 1));

                let up = gtk::Button::with_label("Up");
                up.set_valign(gtk::Align::Center);
                up.set_sensitive(index > 0);
                {
                    let draft_state = draft_state.clone();
                    let rerender_handle = rerender_handle.clone();
                    up.connect_clicked(move |_| {
                        draft_state
                            .borrow_mut()
                            .move_image(index, index.saturating_sub(1));
                        if let Some(render) = rerender_handle
                            .upgrade()
                            .and_then(|cell| cell.borrow().clone())
                        {
                            render();
                        }
                    });
                }

                let down = gtk::Button::with_label("Down");
                down.set_valign(gtk::Align::Center);
                down.set_sensitive(index < last);
                {
                    let draft_state = draft_state.clone();
                    let rerender_handle = rerender_handle.clone();
                    down.connect_clicked(move |_| {
                        draft_state
                            .borrow_mut()
                            .move_image(index, (index + 1).min(last));
                        if let Some(render) = rerender_handle
                            .upgrade()
                            .and_then(|cell| cell.borrow().clone())
                        {
                            render();
                        }
                    });
                }

                let remove = gtk::Button::with_label("Remove");
                remove.set_valign(gtk::Align::Center);
                {
                    let draft_state = draft_state.clone();
                    let rerender_handle = rerender_handle.clone();
                    remove.connect_clicked(move |_| {
                        draft_state.borrow_mut().remove_image(index);
                        if let Some(render) = rerender_handle
                            .upgrade()
                            .and_then(|cell| cell.borrow().clone())
                        {
                            render();
                        }
                    });
                }

                row.add_suffix(&up);
                row.add_suffix(&down);
                row.add_suffix(&remove);
                container.append(&row);
            }
        });
        *rerender.borrow_mut() = Some(render.clone());
        render
    };

    // Rebuilds the time-rule rows from the draft; Add/Remove only mutate it.
    let render_rules: Rc<dyn Fn()> = {
        let container = rules_list.clone();
        let rules_state = rules.clone();
        let rerender: Rerender = Rc::new(RefCell::new(None));
        let rerender_handle = Rc::downgrade(&rerender);
        let render: Rc<dyn Fn()> = Rc::new(move || {
            clear_rows(&container);
            let rules = rules_state.borrow();
            if rules.is_empty() {
                container.append(&widgets::info_row("Time rules", "none"));
            }
            for (index, rule) in rules.iter().enumerate() {
                let row = widgets::info_row(&format!("{}–{}", rule.start, rule.end), &rule.image);
                let remove = gtk::Button::with_label("Remove");
                remove.set_valign(gtk::Align::Center);
                {
                    let rules_state = rules_state.clone();
                    let rerender_handle = rerender_handle.clone();
                    remove.connect_clicked(move |_| {
                        if index < rules_state.borrow().len() {
                            rules_state.borrow_mut().remove(index);
                        }
                        if let Some(render) = rerender_handle
                            .upgrade()
                            .and_then(|cell| cell.borrow().clone())
                        {
                            render();
                        }
                    });
                }
                row.add_suffix(&remove);
                container.append(&row);
            }
        });
        *rerender.borrow_mut() = Some(render.clone());
        render
    };

    // Reloads the draft (and every row) from the store. A failed read empties
    // the editor and keeps the guard set, so handlers cannot edit a stale
    // draft and Save stays disabled until a read succeeds.
    let refresh: Rc<dyn Fn()> = {
        let app = app.clone();
        let current = current.clone();
        let guard = guard.clone();
        let loaded = loaded.clone();
        let shared = shared.clone();
        let draft_state = draft.clone();
        let saved_state = saved.clone();
        let rules_state = rules.clone();
        let saved_rules_state = saved_rules.clone();
        let fit = fit.clone();
        let random = random.clone();
        let backdrop = backdrop.clone();
        let transition_ms = transition_ms.clone();
        let easing = easing.clone();
        let image_entry = image_entry.clone();
        let selected_target = selected_target.clone();
        let playlist_interval = playlist_interval.clone();
        let shuffle = shuffle.clone();
        let playlist_source = playlist_source.clone();
        let playlist_images = playlist_images.clone();
        let rules_list = rules_list.clone();
        let save_button = save_button.clone();
        let render_playlist = render_playlist.clone();
        let render_rules = render_rules.clone();
        Rc::new(move || {
            let Some(scene) = current() else {
                return;
            };
            let target = selected_target.borrow().clone();
            let snapshot = match WallpaperDraft::load(app.runner.as_ref(), &scene, &target) {
                Ok(snapshot) => snapshot,
                Err(err) => {
                    loaded.set(false);
                    shared.set(false);
                    *draft_state.borrow_mut() = empty_draft();
                    *saved_state.borrow_mut() = None;
                    rules_state.borrow_mut().clear();
                    saved_rules_state.borrow_mut().clear();
                    // Keep the guard set: edits stay inert until a read
                    // succeeds and Save is enabled again.
                    guard.set(true);
                    fit.set_selected(gtk::INVALID_LIST_POSITION);
                    random.set_active(false);
                    backdrop.set_text("");
                    transition_ms.set_text("");
                    easing.set_selected(gtk::INVALID_LIST_POSITION);
                    image_entry.set_text("");
                    playlist_interval.set_text("");
                    shuffle.set_active(false);
                    playlist_source.set_title("Playlist");
                    playlist_source.set_subtitle(&gtk::glib::markup_escape_text(&format!(
                        "unavailable: {err}"
                    )));
                    save_button.set_sensitive(false);
                    for (container, title) in [
                        (&playlist_images, "Playlist images"),
                        (&rules_list, "Time rules"),
                    ] {
                        clear_rows(container);
                        container.append(&widgets::info_row(title, &format!("unavailable: {err}")));
                    }
                    return;
                }
            };
            let loaded_draft = snapshot.draft;
            guard.set(true);
            fit.set_selected(
                FITS.iter()
                    .position(|candidate| *candidate == loaded_draft.fit)
                    .unwrap_or(0) as u32,
            );
            random.set_active(loaded_draft.random);
            backdrop.set_text(loaded_draft.backdrop.as_deref().unwrap_or("none"));
            transition_ms.set_text(loaded_draft.transition.as_deref().unwrap_or("none"));
            easing.set_selected(
                EASINGS
                    .iter()
                    .position(|candidate| *candidate == loaded_draft.easing)
                    .unwrap_or(3) as u32,
            );
            image_entry.set_text(loaded_draft.image.as_deref().unwrap_or(""));
            playlist_interval.set_text(&loaded_draft.interval().to_string());
            shuffle.set_active(loaded_draft.shuffle());
            guard.set(false);
            loaded.set(true);
            shared.set(snapshot.playlist_shared);
            if snapshot.playlist_shared {
                playlist_source.set_title("Playlist (shared)");
                playlist_source.set_subtitle(
                    "The scene-wide fallback is shown; it applies to every target without its own playlist.",
                );
            } else {
                playlist_source.set_title(&format!("Playlist ({})", loaded_draft.target));
                playlist_source.set_subtitle("Stored for this target.");
            }
            *draft_state.borrow_mut() = loaded_draft.clone();
            *saved_state.borrow_mut() = Some(loaded_draft);
            *rules_state.borrow_mut() = snapshot.rules.clone();
            *saved_rules_state.borrow_mut() = snapshot.rules;
            save_button.set_sensitive(true);
            render_playlist();
            render_rules();
        })
    };

    // Whether the widgets hold edits the store does not have.
    let draft_dirty: Rc<dyn Fn() -> bool> = {
        let draft = draft.clone();
        let saved = saved.clone();
        let rules = rules.clone();
        let saved_rules = saved_rules.clone();
        Rc::new(move || {
            draft_is_dirty(
                &draft.borrow(),
                saved.borrow().as_ref(),
                &rules.borrow(),
                &saved_rules.borrow(),
            )
        })
    };
    // A whole-app reload rebuilds this page; the guard makes it ask first.
    app.register_draft(draft_dirty.clone());

    // Runs an action, asking first when the draft has unsaved edits. Shared by
    // every reload (target and scene switches, sharing switches, Revert) so the
    // draft contract is the same everywhere. The body and button name say what
    // the action does.
    let confirm_discard: Rc<dyn Fn(&'static str, &'static str, TargetAction)> = {
        let app = app.clone();
        let draft_dirty = draft_dirty.clone();
        Rc::new(move |body, label, action| {
            if draft_dirty() {
                let action = action.clone();
                app.confirm("Discard unsaved edits?", body, label, move || action());
            } else {
                action();
            }
        })
    };

    // Selects a target and reloads the editor, without asking: callers run it
    // only once a discard has been confirmed (or when the draft is clean).
    let apply_target: WithTarget = {
        let selected_target = selected_target.clone();
        let refresh = refresh.clone();
        Rc::new(move |target, action| {
            *selected_target.borrow_mut() = target.clone();
            refresh();
            action();
        })
    };

    // Switches the edited target. Switching to the target already selected
    // never reloads (so Pick/Clear on that row keep the draft edits).
    let with_target: WithTarget = {
        let selected_target = selected_target.clone();
        let apply_target = apply_target.clone();
        let confirm_discard = confirm_discard.clone();
        Rc::new(move |target, action| {
            if *selected_target.borrow() == target {
                action();
                return;
            }
            let run: TargetAction = {
                let apply_target = apply_target.clone();
                let action = action.clone();
                Rc::new(move || apply_target(target.clone(), action.clone()))
            };
            confirm_discard(
                "The draft has unsaved changes. Switching reloads it from the store.",
                "Discard and switch",
                run,
            );
        })
    };

    // Rebuilds the assignment rows for the sharing level. Rows only read the
    // store; Pick and Clear edit the draft like every other control.
    let render_targets: Rc<dyn Fn()> = {
        let app = app.clone();
        let current = current.clone();
        let same_workspaces = same_workspaces.clone();
        let same_monitors = same_monitors.clone();
        let runtime = runtime.clone();
        let current_keys = current_keys.clone();
        let targets_list = targets_list.clone();
        let with_target = with_target.clone();
        let loaded = loaded.clone();
        let guard = guard.clone();
        let draft_state = draft.clone();
        let image_entry = image_entry.clone();
        let render_playlist = render_playlist.clone();
        Rc::new(move || {
            clear_rows(&targets_list);
            let runtime_keys = target_keys(
                same_workspaces.is_active(),
                same_monitors.is_active(),
                &runtime.borrow(),
            );
            let Some(scene) = current() else {
                return;
            };
            let stored =
                integrations::wallpaper_targets(app.runner.as_ref(), &scene).unwrap_or_default();
            let stored_keys: Vec<String> = stored.iter().map(|target| target.key.clone()).collect();
            let stored_keys = stored_keys_for_level(
                &stored_keys,
                same_workspaces.is_active(),
                same_monitors.is_active(),
            );
            let rows = target_rows(&stored_keys, &runtime_keys);
            // Only addressable targets may be selected for editing.
            *current_keys.borrow_mut() = rows
                .iter()
                .filter(|row| row.problem.is_none())
                .map(|row| row.key.clone())
                .collect();
            if rows.is_empty() {
                targets_list.append(&widgets::info_row(
                    "Targets",
                    "No runtime workspaces or outputs were reported.",
                ));
            }
            for TargetRow {
                display,
                key,
                problem,
            } in rows
            {
                let summary = stored
                    .iter()
                    .find(|target| target.key == key)
                    .map(target_summary)
                    .unwrap_or_else(|| "not set".to_owned());
                let row = widgets::info_row(&display, &summary);
                if let Some(problem) = problem {
                    // A malformed stored key is shown so it is not silently
                    // ignored, but it cannot be edited from here.
                    row.add_css_class("error");
                    row.set_subtitle(&format!("{summary} · {problem}"));
                    targets_list.append(&row);
                    continue;
                }
                row.set_activatable(true);

                let pick = gtk::Button::with_label("Pick");
                pick.set_valign(gtk::Align::Center);
                {
                    let app = app.clone();
                    let key = key.clone();
                    let with_target = with_target.clone();
                    let loaded = loaded.clone();
                    let draft_state = draft_state.clone();
                    let guard = guard.clone();
                    let image_entry = image_entry.clone();
                    let render_playlist = render_playlist.clone();
                    pick.connect_clicked(move |_| {
                        let action: Rc<dyn Fn()> = {
                            let app = app.clone();
                            let loaded = loaded.clone();
                            let draft_state = draft_state.clone();
                            let guard = guard.clone();
                            let image_entry = image_entry.clone();
                            let render_playlist = render_playlist.clone();
                            Rc::new(move || {
                                if !loaded.get() {
                                    return;
                                }
                                let paths = pick_images(&app.window);
                                if paths.is_empty() {
                                    return;
                                }
                                apply_picked_images(&mut draft_state.borrow_mut(), &paths);
                                show_draft_image(&image_entry, &guard, &draft_state.borrow());
                                render_playlist();
                            })
                        };
                        with_target(key.clone(), action);
                    });
                }

                let clear = gtk::Button::with_label("Clear");
                clear.set_valign(gtk::Align::Center);
                {
                    let key = key.clone();
                    let with_target = with_target.clone();
                    let loaded = loaded.clone();
                    let draft_state = draft_state.clone();
                    let guard = guard.clone();
                    let image_entry = image_entry.clone();
                    let render_playlist = render_playlist.clone();
                    clear.connect_clicked(move |_| {
                        let action: Rc<dyn Fn()> = {
                            let loaded = loaded.clone();
                            let draft_state = draft_state.clone();
                            let guard = guard.clone();
                            let image_entry = image_entry.clone();
                            let render_playlist = render_playlist.clone();
                            Rc::new(move || {
                                if !loaded.get() {
                                    return;
                                }
                                let mut draft = draft_state.borrow_mut();
                                draft.image = None;
                                draft.playlist = None;
                                drop(draft);
                                show_draft_image(&image_entry, &guard, &draft_state.borrow());
                                render_playlist();
                            })
                        };
                        with_target(key.clone(), action);
                    });
                }

                row.add_suffix(&pick);
                row.add_suffix(&clear);
                {
                    let key = key.clone();
                    let with_target = with_target.clone();
                    row.connect_activated(move |_| {
                        with_target(key.clone(), Rc::new(|| {}));
                    });
                }
                targets_list.append(&row);
            }
        })
    };

    {
        let app = app.clone();
        let runtime = runtime.clone();
        let render_targets = render_targets.clone();
        assignment.add(&widgets::button_row(
            "Refresh targets",
            "Re-reads the compositor's workspaces and outputs without rebuilding the page.",
            "Refresh",
            false,
            move || {
                refresh_runtime(&runtime, runtime_targets(app.runner.as_ref()));
                render_targets();
            },
        ));
    }

    // The sharing level decides which target rows exist; changing it selects
    // the first remaining target so the editor never edits a hidden one.
    // Like a target switch, it asks before discarding a dirty draft, and the
    // switch is put back until the discard is confirmed.
    for switch in [&same_workspaces, &same_monitors] {
        let render_targets = render_targets.clone();
        let current_keys = current_keys.clone();
        let apply_target = apply_target.clone();
        let confirm_discard = confirm_discard.clone();
        let draft_dirty = draft_dirty.clone();
        let updating = Rc::new(Cell::new(false));
        let committed = Rc::new(Cell::new(switch.is_active()));
        switch.connect_active_notify(move |switch| {
            if updating.get() {
                return;
            }
            let desired = switch.is_active();
            if desired == committed.get() {
                return;
            }
            let run: TargetAction = {
                let switch = switch.clone();
                let updating = updating.clone();
                let committed = committed.clone();
                let render_targets = render_targets.clone();
                let current_keys = current_keys.clone();
                let apply_target = apply_target.clone();
                Rc::new(move || {
                    updating.set(true);
                    switch.set_active(desired);
                    updating.set(false);
                    committed.set(desired);
                    render_targets();
                    if let Some(first) = current_keys.borrow().first().cloned() {
                        apply_target(first, Rc::new(|| {}));
                    }
                })
            };
            if draft_dirty() {
                updating.set(true);
                switch.set_active(committed.get());
                updating.set(false);
            }
            confirm_discard(
                "The sharing level changes the edited target. Switching reloads the draft.",
                "Discard and switch",
                run,
            );
        });
    }

    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        fit.connect_selected_notify(move |combo| {
            if guard.get() {
                return;
            }
            if let Some(fit) = FITS.get(combo.selected() as usize) {
                draft_state.borrow_mut().fit = (*fit).to_owned();
            }
        });
    }
    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        random.connect_notify_local(Some("active"), move |switch, _| {
            if guard.get() {
                return;
            }
            draft_state.borrow_mut().random = switch.is_active();
        });
    }
    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        backdrop.connect_changed(move |entry| {
            if guard.get() {
                return;
            }
            let text = entry.text().to_string();
            let text = text.trim();
            draft_state.borrow_mut().backdrop =
                (!text.is_empty() && text != "none").then(|| text.to_owned());
        });
    }
    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        transition_ms.connect_changed(move |entry| {
            if guard.get() {
                return;
            }
            let text = entry.text().to_string();
            let text = text.trim();
            draft_state.borrow_mut().transition =
                (!text.is_empty() && text != "none").then(|| text.to_owned());
        });
    }
    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        easing.connect_selected_notify(move |combo| {
            if guard.get() {
                return;
            }
            if let Some(easing) = EASINGS.get(combo.selected() as usize) {
                draft_state.borrow_mut().easing = (*easing).to_owned();
            }
        });
    }
    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        image_entry.connect_changed(move |entry| {
            if guard.get() {
                return;
            }
            let text = entry.text().to_string();
            let text = text.trim();
            draft_state.borrow_mut().image = (!text.is_empty()).then(|| text.to_owned());
        });
    }
    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        playlist_interval.connect_changed(move |entry| {
            if guard.get() {
                return;
            }
            match parse_interval(&entry.text()) {
                Some(seconds) => {
                    entry.remove_css_class("error");
                    draft_state.borrow_mut().with_interval(seconds);
                }
                None => entry.add_css_class("error"),
            }
        });
    }
    {
        let guard = guard.clone();
        let draft_state = draft.clone();
        shuffle.connect_notify_local(Some("active"), move |switch, _| {
            if guard.get() {
                return;
            }
            draft_state.borrow_mut().with_shuffle(switch.is_active());
        });
    }
    {
        let app = app.clone();
        let loaded = loaded.clone();
        let playlist_image = playlist_image.clone();
        let draft_state = draft.clone();
        let render_playlist = render_playlist.clone();
        group.add(&widgets::button_row(
            "Add playlist image",
            "Adds an image to the draft's rotation.",
            "Add",
            false,
            move || {
                if !loaded.get() {
                    return;
                }
                let image = playlist_image.text().to_string();
                let image = image.trim();
                if image.is_empty() {
                    app.toast("Enter a playlist image path");
                    return;
                }
                draft_state.borrow_mut().add_image(image);
                render_playlist();
            },
        ));
    }
    {
        let app = app.clone();
        let loaded = loaded.clone();
        let rule_start = rule_start.clone();
        let rule_end = rule_end.clone();
        let rule_image = rule_image.clone();
        let rules_state = rules.clone();
        let render_rules = render_rules.clone();
        group.add(&widgets::button_row(
            "Add time rule",
            "First matching HH:MM–HH:MM range wins over workspace and playlist images.",
            "Add",
            false,
            move || {
                if !loaded.get() {
                    return;
                }
                let start = rule_start.text().to_string();
                let end = rule_end.text().to_string();
                let image = rule_image.text().to_string();
                if start.trim().is_empty() || end.trim().is_empty() || image.trim().is_empty() {
                    app.toast("Enter start, end and image for the rule");
                    return;
                }
                rules_state.borrow_mut().push(RuleDraft {
                    start: start.trim().to_owned(),
                    end: end.trim().to_owned(),
                    image: image.trim().to_owned(),
                });
                render_rules();
            },
        ));
    }
    let do_save: Rc<dyn Fn(bool)> = {
        let app = app.clone();
        let current = current.clone();
        let loaded = loaded.clone();
        let shared = shared.clone();
        let draft_state = draft.clone();
        let saved_state = saved.clone();
        let rules_state = rules.clone();
        let saved_rules_state = saved_rules.clone();
        let selected_target = selected_target.clone();
        let render_targets = render_targets.clone();
        Rc::new(move |clear_shared: bool| {
            if !loaded.get() {
                return;
            }
            let Some(scene) = current() else {
                return;
            };
            let target = selected_target.borrow().clone();
            let Some(saved) = saved_state.borrow().clone() else {
                return;
            };
            let draft = draft_state.borrow().clone();
            let saved_rules = saved_rules_state.borrow().clone();
            let rules = rules_state.borrow().clone();
            let mut errors = apply_draft(
                app.runner.as_ref(),
                &scene,
                &saved,
                &draft,
                shared.get(),
                clear_shared,
            );
            errors.extend(apply_rules(
                app.runner.as_ref(),
                &scene,
                &saved_rules,
                &rules,
            ));
            // The baseline follows the store, not the draft: a partly applied
            // save must not mark the whole draft as saved.
            match WallpaperDraft::load(app.runner.as_ref(), &scene, &target) {
                Ok(snapshot) => {
                    shared.set(snapshot.playlist_shared);
                    *saved_state.borrow_mut() = Some(snapshot.draft);
                    *saved_rules_state.borrow_mut() = snapshot.rules;
                }
                Err(err) => {
                    // A failed re-read keeps the old baseline: the save must
                    // not pretend to have advanced it.
                    errors.push(format!("reload: {err}"));
                }
            }
            if errors.is_empty() {
                app.toast("Draft saved");
            } else {
                app.report("Draft save failed", &errors.join("\n"));
            }
            render_targets();
        })
    };
    {
        let save_row = widgets::info_row(
            "Save draft",
            "Applies every changed field through loom-wallpaper, in order.",
        );
        save_row.add_suffix(&save_button);
        group.add(&save_row);

        let app = app.clone();
        let loaded = loaded.clone();
        let shared = shared.clone();
        let draft_state = draft.clone();
        let saved_state = saved.clone();
        let do_save = do_save.clone();
        save_button.connect_clicked(move |_| {
            if !loaded.get() {
                return;
            }
            let draft = draft_state.borrow().clone();
            let saved = saved_state.borrow().clone();
            let clears_shared = shared.get()
                && draft.images().is_empty()
                && saved.as_ref().is_some_and(|saved| !saved.images().is_empty());
            if clears_shared {
                let do_save = do_save.clone();
                app.confirm(
                    "Clear the shared playlist?",
                    "The scene-wide playlist is shown. Clearing it affects every target without its own playlist.",
                    "Clear shared playlist",
                    move || do_save(true),
                );
            } else {
                do_save(false);
            }
        });
    }
    {
        let refresh = refresh.clone();
        let confirm_discard = confirm_discard.clone();
        group.add(&widgets::button_row(
            "Revert draft",
            "Reloads the selected scene and discards unsaved edits.",
            "Revert draft",
            false,
            move || {
                confirm_discard(
                    "Reloading the scene discards the draft.",
                    "Discard and reload",
                    Rc::new({
                        let refresh = refresh.clone();
                        move || refresh()
                    }),
                )
            },
        ));
    }

    {
        let refresh = refresh.clone();
        let render_targets = render_targets.clone();
        let selected_target = selected_target.clone();
        let current_keys = current_keys.clone();
        let confirm_discard = confirm_discard.clone();
        // The combo is put back on the old scene until the dirty draft is
        // confirmed, so the selector never lies about what the editor edits.
        let committed = Rc::new(Cell::new(selection.combo.selected()));
        let switching = Rc::new(Cell::new(false));
        selection.combo.connect_selected_notify(move |combo| {
            if switching.get() {
                return;
            }
            let selected = combo.selected();
            if selected == committed.get() {
                return;
            }
            switching.set(true);
            combo.set_selected(committed.get());
            switching.set(false);

            let action: TargetAction = {
                let combo = combo.clone();
                let switching = switching.clone();
                let committed = committed.clone();
                let refresh = refresh.clone();
                let render_targets = render_targets.clone();
                let selected_target = selected_target.clone();
                let current_keys = current_keys.clone();
                Rc::new(move || {
                    committed.set(selected);
                    switching.set(true);
                    combo.set_selected(selected);
                    switching.set(false);
                    render_targets();
                    if let Some(first) = current_keys.borrow().first().cloned() {
                        *selected_target.borrow_mut() = first;
                    }
                    refresh();
                })
            };
            confirm_discard(
                "Switching scenes reloads the draft from the store.",
                "Discard and switch",
                action,
            );
        });
    }
    render_targets();
    refresh();
    vec![assignment, group]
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
    use loom_settings::integrations::{CommandResult, ScriptedRunner, WallpaperPlaylist};

    use super::*;

    fn draft_with_playlist(images: &[&str], interval_secs: u64) -> WallpaperDraft {
        WallpaperDraft {
            target: SHARED_TARGET.to_owned(),
            image: None,
            playlist: Some(WallpaperPlaylist {
                images: images.iter().map(|image| (*image).to_owned()).collect(),
                interval_secs,
                shuffle: false,
            }),
            fit: "cover".to_owned(),
            backdrop: None,
            transition: None,
            easing: "in-out".to_owned(),
            random: false,
        }
    }

    fn ok(program: &str, args: &[&str]) -> CommandResult {
        CommandResult::output(program, args.to_vec(), 0, "{}", "")
    }

    #[test]
    fn a_picker_cannot_reenter_itself() {
        let first = Picking::enter().expect("the first picker enters");
        assert!(Picking::enter().is_none(), "a second picker must not enter");
        drop(first);
        assert!(
            Picking::enter().is_some(),
            "the guard clears when the picker ends"
        );
    }

    #[test]
    fn interval_text_must_be_a_positive_number() {
        assert_eq!(parse_interval("300"), Some(300));
        assert_eq!(parse_interval(" 30 "), Some(30));
        assert_eq!(parse_interval("0"), None, "zero would rotate every redraw");
        assert_eq!(parse_interval("abc"), None);
        assert_eq!(parse_interval(""), None);
    }

    #[test]
    fn clearing_a_shared_playlist_needs_confirmation_and_clears_the_legacy_one() {
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &["scene", "playlist", "day", "clear"],
            ok("loom-wallpaper", &["scene", "playlist", "day", "clear"]),
        );
        let saved = draft_with_playlist(&["/legacy.png"], 1);
        let mut draft = saved.clone();
        draft.playlist = None;

        // Without the confirmation nothing is written.
        let errors = apply_draft(&runner, "day", &saved, &draft, true, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(runner.calls().is_empty(), "{:?}", runner.calls());

        // Confirmed, the legacy playlist itself is cleared.
        let errors = apply_draft(&runner, "day", &saved, &draft, true, true);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(runner.calls(), ["loom-wallpaper scene playlist day clear"]);
    }

    #[test]
    fn interval_edits_on_a_shared_playlist_edit_the_legacy_playlist() {
        let runner = ScriptedRunner::new().on(
            "loom-wallpaper",
            &["scene", "playlist", "day", "interval", "60"],
            ok(
                "loom-wallpaper",
                &["scene", "playlist", "day", "interval", "60"],
            ),
        );
        let saved = draft_with_playlist(&["/legacy.png"], 1);
        let mut draft = saved.clone();
        draft.with_interval(60);

        let errors = apply_draft(&runner, "day", &saved, &draft, true, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            runner.calls(),
            ["loom-wallpaper scene playlist day interval 60"]
        );
    }

    #[test]
    fn several_picked_files_fill_the_playlist_and_clear_the_image() {
        let mut draft = draft_with_playlist(&["/old.png"], 1);
        draft.image = Some("/single.png".to_owned());
        apply_picked_images(
            &mut draft,
            &[PathBuf::from("/a.png"), PathBuf::from("/b.png")],
        );
        assert_eq!(draft.image, None, "several files must clear the image");
        assert_eq!(draft.images(), ["/old.png", "/a.png", "/b.png"]);

        // Re-picking an existing image does not duplicate it.
        apply_picked_images(
            &mut draft,
            &[PathBuf::from("/a.png"), PathBuf::from("/c.png")],
        );
        assert_eq!(draft.images(), ["/old.png", "/a.png", "/b.png", "/c.png"]);
    }

    #[test]
    fn one_picked_file_sets_the_image_and_clears_the_playlist() {
        let mut draft = draft_with_playlist(&["/old.png"], 1);
        apply_picked_images(&mut draft, &[PathBuf::from("/only.png")]);
        assert_eq!(draft.image.as_deref(), Some("/only.png"));
        assert!(
            draft.images().is_empty(),
            "one file must clear the playlist"
        );

        // Cancelling the picker leaves the draft alone.
        apply_picked_images(&mut draft, &[]);
        assert_eq!(draft.image.as_deref(), Some("/only.png"));
    }

    #[test]
    fn assignment_rows_union_stored_and_runtime_keys() {
        let runtime = ["workspace:1".to_owned(), "workspace:2".to_owned()];
        let rows = target_rows(
            &[
                "1".to_owned(),
                "workspace:2".to_owned(),
                "output:DP-9".to_owned(),
                "output:DP-1/workspace:2".to_owned(),
            ],
            &runtime,
        );
        assert_eq!(
            rows,
            [
                // A legacy bare key keeps its exact write key.
                TargetRow {
                    display: "workspace:1".to_owned(),
                    key: "1".to_owned(),
                    problem: None,
                },
                TargetRow {
                    display: "workspace:2".to_owned(),
                    key: "workspace:2".to_owned(),
                    problem: None,
                },
                // Stored targets for absent outputs are still listed.
                TargetRow {
                    display: "output:DP-9".to_owned(),
                    key: "output:DP-9".to_owned(),
                    problem: None,
                },
                TargetRow {
                    display: "output:DP-1/workspace:2".to_owned(),
                    key: "output:DP-1/workspace:2".to_owned(),
                    problem: None,
                },
            ]
        );

        // `default` is the shared target, not a workspace named default.
        let rows = target_rows(&["default".to_owned()], &["default".to_owned()]);
        assert_eq!(
            rows,
            [TargetRow {
                display: "default".to_owned(),
                key: "default".to_owned(),
                problem: None,
            }]
        );

        // When both forms exist neither is hidden.
        let rows = target_rows(&["1".to_owned(), "workspace:1".to_owned()], &[]);
        assert_eq!(
            rows,
            [
                TargetRow {
                    display: "workspace:1 (legacy \"1\")".to_owned(),
                    key: "1".to_owned(),
                    problem: None,
                },
                TargetRow {
                    display: "workspace:1".to_owned(),
                    key: "workspace:1".to_owned(),
                    problem: None,
                },
            ]
        );
    }

    #[test]
    fn each_sharing_level_sees_its_own_stored_keys() {
        let keys = [
            "default".to_owned(),
            "output:DP-1".to_owned(),
            "output:DP-1/workspace:2".to_owned(),
            "workspace:1".to_owned(),
            "1".to_owned(),
        ];
        assert_eq!(
            stored_keys_for_level(&keys, true, true),
            ["default".to_owned()]
        );
        assert_eq!(
            stored_keys_for_level(&keys, true, false),
            ["output:DP-1".to_owned()]
        );
        assert_eq!(
            stored_keys_for_level(&keys, false, true),
            ["workspace:1".to_owned(), "1".to_owned()]
        );
        assert_eq!(
            stored_keys_for_level(&keys, false, false),
            ["output:DP-1/workspace:2".to_owned()]
        );
    }

    #[test]
    fn a_draft_is_dirty_until_it_matches_the_saved_one() {
        let saved = draft_with_playlist(&["/a.png"], 1);
        assert!(!draft_is_dirty(&saved, Some(&saved), &[], &[]));

        let mut edited = saved.clone();
        edited.with_interval(60);
        assert!(draft_is_dirty(&edited, Some(&saved), &[], &[]));

        // Time rules count too.
        let rule = RuleDraft {
            start: "08:00".to_owned(),
            end: "18:00".to_owned(),
            image: "/day.png".to_owned(),
        };
        assert!(draft_is_dirty(&saved, Some(&saved), &[rule], &[]));

        // A failed load has no baseline to discard.
        assert!(!draft_is_dirty(&saved, None, &[], &[]));
    }

    #[test]
    fn reordering_a_playlist_persists_as_moves() {
        let list = ["scene", "playlist", "day", "--for", "workspace:1", "list"];
        let move_down = [
            "scene",
            "playlist",
            "day",
            "--for",
            "workspace:1",
            "move",
            "2",
            "1",
        ];
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &list,
                CommandResult::output(
                    "loom-wallpaper",
                    list,
                    0,
                    r#"{"scene":"day","target":"workspace:1","playlist":{"images":["/a.png","/b.png"],"interval_secs":1,"shuffle":false}}"#,
                    "",
                ),
            )
            .on(
                "loom-wallpaper",
                &move_down,
                ok("loom-wallpaper", &move_down),
            );
        let saved = draft_with_playlist(&["/a.png", "/b.png"], 1);
        let mut draft = saved.clone();
        draft.target = "workspace:1".to_owned();
        draft.move_image(0, 1);

        let errors = apply_draft(&runner, "day", &saved, &draft, false, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            runner.calls(),
            [
                "loom-wallpaper scene playlist day --for workspace:1 list",
                "loom-wallpaper scene playlist day --for workspace:1 move 2 1"
            ]
        );
    }

    #[test]
    fn a_clear_still_applies_interval_and_shuffle_edits() {
        let clear = ["scene", "playlist", "day", "--for", "workspace:1", "clear"];
        let interval = [
            "scene",
            "playlist",
            "day",
            "--for",
            "workspace:1",
            "interval",
            "60",
        ];
        let shuffle = [
            "scene",
            "playlist",
            "day",
            "--for",
            "workspace:1",
            "shuffle",
            "on",
        ];
        let runner = ScriptedRunner::new()
            .on("loom-wallpaper", &clear, ok("loom-wallpaper", &clear))
            .on("loom-wallpaper", &interval, ok("loom-wallpaper", &interval))
            .on("loom-wallpaper", &shuffle, ok("loom-wallpaper", &shuffle));
        let saved = draft_with_playlist(&["/a.png"], 1);
        let mut draft = saved.clone();
        draft.target = "workspace:1".to_owned();
        draft.playlist = Some(WallpaperPlaylist {
            images: Vec::new(),
            interval_secs: 60,
            shuffle: true,
        });

        let errors = apply_draft(&runner, "day", &saved, &draft, false, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            runner.calls(),
            [
                "loom-wallpaper scene playlist day --for workspace:1 clear",
                "loom-wallpaper scene playlist day --for workspace:1 interval 60",
                "loom-wallpaper scene playlist day --for workspace:1 shuffle on",
            ],
            "the interval/shuffle edits were skipped because the save also cleared"
        );
    }

    #[test]
    fn a_shared_reorder_keeps_the_interval_edit_on_the_legacy_playlist() {
        let list = ["scene", "playlist", "day", "list"];
        let move_down = ["scene", "playlist", "day", "move", "2", "1"];
        let interval = ["scene", "playlist", "day", "interval", "60"];
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &list,
                CommandResult::output(
                    "loom-wallpaper",
                    list,
                    0,
                    r#"{"scene":"day","target":null,"playlist":{"images":["/a.png","/b.png"],"interval_secs":1,"shuffle":false}}"#,
                    "",
                ),
            )
            .on("loom-wallpaper", &move_down, ok("loom-wallpaper", &move_down))
            .on("loom-wallpaper", &interval, ok("loom-wallpaper", &interval));
        let saved = draft_with_playlist(&["/a.png", "/b.png"], 1);
        let mut draft = saved.clone();
        draft.move_image(0, 1);
        draft.with_interval(60);

        let errors = apply_draft(&runner, "day", &saved, &draft, true, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            runner.calls(),
            [
                "loom-wallpaper scene playlist day list",
                "loom-wallpaper scene playlist day move 2 1",
                "loom-wallpaper scene playlist day interval 60",
            ],
            "the interval edit must stay on the legacy playlist the reorder edited"
        );
    }

    #[test]
    fn reordering_a_shared_playlist_moves_the_legacy_one() {
        let list = ["scene", "playlist", "day", "list"];
        let move_down = ["scene", "playlist", "day", "move", "2", "1"];
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &list,
                CommandResult::output(
                    "loom-wallpaper",
                    list,
                    0,
                    r#"{"scene":"day","target":null,"playlist":{"images":["/a.png","/b.png"],"interval_secs":1,"shuffle":false}}"#,
                    "",
                ),
            )
            .on("loom-wallpaper", &move_down, ok("loom-wallpaper", &move_down));
        let saved = draft_with_playlist(&["/a.png", "/b.png"], 1);
        let mut draft = saved.clone();
        draft.move_image(0, 1);

        let errors = apply_draft(&runner, "day", &saved, &draft, true, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            runner.calls(),
            [
                "loom-wallpaper scene playlist day list",
                "loom-wallpaper scene playlist day move 2 1"
            ],
            "the shared reorder must move the legacy playlist in place"
        );
    }

    #[test]
    fn a_failed_move_does_not_update_the_local_order() {
        let list = ["scene", "playlist", "day", "--for", "workspace:1", "list"];
        let move_down = [
            "scene",
            "playlist",
            "day",
            "--for",
            "workspace:1",
            "move",
            "2",
            "1",
        ];
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &list,
                CommandResult::output(
                    "loom-wallpaper",
                    list,
                    0,
                    r#"{"scene":"day","target":"workspace:1","playlist":{"images":["/a.png","/b.png"],"interval_secs":1,"shuffle":false}}"#,
                    "",
                ),
            )
            .on(
                "loom-wallpaper",
                &move_down,
                CommandResult::output("loom-wallpaper", move_down, 1, "", "move refused"),
            );
        let saved = draft_with_playlist(&["/a.png", "/b.png"], 1);
        let mut draft = saved.clone();
        draft.target = "workspace:1".to_owned();
        draft.move_image(0, 1);

        let errors = apply_draft(&runner, "day", &saved, &draft, false, false);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("move refused"), "{errors:?}");
        // One failed move stops the reorder; no move is computed from the
        // unchanged local order.
        assert_eq!(
            runner.calls(),
            [
                "loom-wallpaper scene playlist day --for workspace:1 list",
                "loom-wallpaper scene playlist day --for workspace:1 move 2 1"
            ]
        );
    }

    #[test]
    fn a_failed_step_does_not_stop_the_later_ones() {
        let fit = ["scene", "fit", "day", "contain"];
        let random = ["scene", "random", "day", "on"];
        let runner = ScriptedRunner::new()
            .on(
                "loom-wallpaper",
                &fit,
                CommandResult::output("loom-wallpaper", fit, 1, "", "fit refused"),
            )
            .on("loom-wallpaper", &random, ok("loom-wallpaper", &random));
        let saved = draft_with_playlist(&[], 1);
        let mut draft = saved.clone();
        draft.fit = "contain".to_owned();
        draft.random = true;

        let errors = apply_draft(&runner, "day", &saved, &draft, false, false);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("fit") && errors[0].contains("fit refused"),
            "the per-step error is missing: {errors:?}"
        );
        // The failed fit did not stop the random step.
        assert_eq!(
            runner.calls(),
            [
                "loom-wallpaper scene fit day contain",
                "loom-wallpaper scene random day on"
            ]
        );
        // A failed step does not roll the draft back.
        assert_eq!(draft.fit, "contain");
        assert!(draft.random);
    }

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

    #[test]
    fn same_named_workspaces_get_one_row_per_output() {
        let runtime = RuntimeTargets {
            workspaces: vec![
                ("1".to_owned(), Some("DP-1".to_owned())),
                ("1".to_owned(), Some("DP-2".to_owned())),
                ("2".to_owned(), Some("DP-1".to_owned())),
            ],
            outputs: vec!["DP-1".to_owned(), "DP-2".to_owned()],
        };
        assert_eq!(
            target_keys(false, true, &runtime),
            [
                "output:DP-1/workspace:1".to_owned(),
                "output:DP-2/workspace:1".to_owned(),
                "workspace:2".to_owned(),
            ],
            "a name shared by two workspaces must not collapse their rows"
        );
    }

    #[test]
    fn runtime_targets_refresh_in_place() {
        let runtime = RefCell::new(RuntimeTargets {
            workspaces: vec![("1".to_owned(), Some("DP-1".to_owned()))],
            outputs: vec!["DP-1".to_owned()],
        });
        let fresh = RuntimeTargets {
            workspaces: vec![("1".to_owned(), Some("DP-2".to_owned()))],
            outputs: vec!["DP-2".to_owned()],
        };
        assert!(refresh_runtime(&runtime, fresh.clone()));
        assert_eq!(*runtime.borrow(), fresh);
        // Re-reading the same compositor state changes nothing.
        assert!(!refresh_runtime(&runtime, fresh));
    }

    #[test]
    fn a_malformed_stored_key_is_shown_but_not_editable() {
        let rows = target_rows(&["output:".to_owned(), "workspace:1".to_owned()], &[]);
        assert_eq!(rows[0].display, "output:");
        assert_eq!(rows[0].key, "output:");
        assert!(
            rows[0].problem.is_some(),
            "the invalid row must carry its reason"
        );
        assert_eq!(
            rows[1],
            TargetRow {
                display: "workspace:1".to_owned(),
                key: "workspace:1".to_owned(),
                problem: None,
            }
        );
    }

    #[test]
    fn the_legacy_label_follows_the_bare_key() {
        // Whichever key is stored first, the "(legacy)" title belongs to the
        // bare form and the prefixed form keeps the plain title.
        for stored in [
            ["workspace:1".to_owned(), "1".to_owned()],
            ["1".to_owned(), "workspace:1".to_owned()],
        ] {
            let rows = target_rows(&stored, &[]);
            let legacy = rows
                .iter()
                .find(|row| row.key == "1")
                .expect("the bare key is hidden");
            assert_eq!(legacy.display, "workspace:1 (legacy \"1\")");
            let canonical = rows
                .iter()
                .find(|row| row.key == "workspace:1")
                .expect("the prefixed key is hidden");
            assert_eq!(canonical.display, "workspace:1");
        }
    }

    #[test]
    fn a_malformed_stored_key_is_kept_at_every_level() {
        let keys = ["output:".to_owned(), "workspace:".to_owned()];
        for (same_workspaces, same_monitors) in
            [(true, true), (true, false), (false, true), (false, false)]
        {
            assert_eq!(
                stored_keys_for_level(&keys, same_workspaces, same_monitors),
                keys,
                "a malformed key belongs to no level but must not be hidden"
            );
        }
    }
}
