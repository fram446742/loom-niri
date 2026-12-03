//! Side panels: config summary, validation and named layouts.

use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::{App, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();
    let path = integrations::sidepanels_path(None);
    let state_path = integrations::sidepanels_state_path();

    let status_group = widgets::group(
        "Configuration",
        Some(
            "loom-sidepanels owns this JSON file; edit it below with syntax checks, or validate with the tool.",
        ),
    );
    let view = integrations::sidepanels_view(app.runner.as_ref(), &path);
    app.view_group(&status_group, &view);
    status_group.add(&widgets::info_row(
        "Config path",
        &path.display().to_string(),
    ));
    let state = integrations::read_sidepanels_state(&state_path);
    match &state {
        Ok(state) => {
            let profile = state
                .get("profile")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("(default: none)");
            status_group.add(&widgets::info_row("Active layout profile", profile));
            status_group.add(&widgets::info_row(
                "State path",
                &state_path.display().to_string(),
            ));
        }
        Err(err) => {
            let row = widgets::info_row("State unavailable", &err.to_string());
            row.add_css_class("error");
            status_group.add(&row);
        }
    }
    {
        let app = app.clone();
        let path = path.clone();
        status_group.add(&widgets::button_row(
            "Init default config",
            "Run `loom-sidepanels --init` to write the built-in default bar. Overwrites the file.",
            "Init",
            false,
            move || {
                let app = app.clone();
                let path = path.clone();
                app.clone().confirm(
                    "Write the default side panels config?",
                    &format!(
                        "{} is replaced with the built-in default configuration; save a copy first if you edited it.",
                        path.display()
                    ),
                    "Init default",
                    move || match integrations::sidepanels_init(app.runner.as_ref(), &path) {
                        Ok(text) => app.report("Default config written", &text),
                        Err(err) => app.report("Init failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        status_group.add(&widgets::button_row(
            "Reload daemon (SIGHUP)",
            "Ask a running loom-sidepanels to reload its config and session state.",
            "Reload",
            false,
            move || match integrations::sidepanels_reload() {
                Ok(text) => app.toast(text),
                Err(err) => app.report("Reload failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        let path = path.clone();
        status_group.add(&widgets::button_row(
            "Validate with loom-sidepanels",
            "Run the app's own `--validate` against this file.",
            "Validate",
            false,
            move || match integrations::validate_sidepanels(app.runner.as_ref(), &path) {
                Ok(text) => app.report("Side panels validation", &text),
                Err(err) => app.report("Validation failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        let path = path.clone();
        status_group.add(&widgets::button_row(
            "Open config",
            "Open the JSON file in $VISUAL, $EDITOR or the desktop opener.",
            "Open",
            false,
            move || match integrations::open_sidepanels(&path) {
                Ok(text) => app.toast(text),
                Err(err) => app.report("Cannot open config", &err.to_string()),
            },
        ));
    }
    page.add(&status_group);
    page.add(&app.json_editor(
        &path,
        "Config JSON",
        "Saved atomically with a timestamped backup. Use Validate above for the loom-sidepanels schema.",
    ));

    let config = integrations::read_sidepanels(&path).ok();
    let layouts = config
        .as_ref()
        .map(|config| config.layouts.clone())
        .unwrap_or_default();
    let layouts_group = widgets::group(
        "Named layouts",
        Some(
            "Preview validates a layout; Apply saves it to the daemon session and sends SIGHUP (or applies it on next start).",
        ),
    );
    if layouts.is_empty() {
        layouts_group.add(&widgets::info_row(
            "No named layouts",
            "Add `layouts`/`profiles` entries to the JSON config to switch between panel sets.",
        ));
    } else {
        let combo = adw::ComboRow::new();
        combo.set_title("Layout");
        combo.set_subtitle("Named panel sets from the config file.");
        let model = gtk::StringList::new(&layouts.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let items = Rc::new(layouts);
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let path = path.clone();
            let button = gtk::Button::with_label("Preview");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(layout) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                match integrations::check_sidepanels_layout(app.runner.as_ref(), &path, &layout) {
                    Ok(text) => app.report(&format!("Layout `{layout}`"), &text),
                    Err(err) => app.report("Layout check failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let path = path.clone();
            let button = gtk::Button::with_label("Apply");
            button.add_css_class("suggested-action");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(layout) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                match integrations::apply_sidepanels_layout(app.runner.as_ref(), &path, &layout) {
                    Ok(text) => app.report(&format!("Layout `{layout}`"), &text),
                    Err(err) => app.report("Layout apply failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        layouts_group.add(&combo);
    }
    {
        let app = app.clone();
        let state_path = state_path.clone();
        layouts_group.add(&widgets::button_row(
            "Clear layout profile",
            "Remove the remembered profile from the session state so the next reload uses the config default.",
            "Clear profile",
            false,
            move || {
                let app = app.clone();
                let state_path = state_path.clone();
                app.clone().confirm(
                    "Clear the active layout profile?",
                    &format!(
                        "The `profile` key is removed from {}; the config default applies after reload.",
                        state_path.display()
                    ),
                    "Clear profile",
                    move || match integrations::clear_sidepanels_profile() {
                        Ok(text) => app.toast(text),
                        Err(err) => app.report("Clear profile failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    page.add(&layouts_group);
    page.add(&app.json_editor(
        &state_path,
        "Session state JSON",
        "Active layout profile and per-output visibility; a missing file means the default layout. Use Clear layout profile above instead of hand-editing `profile`.",
    ));

    let panels_group = widgets::group(
        "Panels",
        Some("Read-only summary of every panel in the active config."),
    );
    match config {
        Some(config) if !config.panels.is_empty() => {
            for (index, panel) in config.panels.iter().enumerate() {
                let title = if panel.title.is_empty() {
                    format!("Panel {index}")
                } else {
                    format!("{} · panel {index}", panel.title)
                };
                panels_group.add(&widgets::info_row(
                    &title,
                    &format!(
                        "{} edge, width {}, on {}, {} row(s)",
                        panel.side,
                        panel.width,
                        panel.output.as_deref().unwrap_or("*"),
                        panel.rows
                    ),
                ));
            }
        }
        Some(_) => panels_group.add(&widgets::info_row(
            "No config panels",
            "The built-in default bar is used when no config file exists.",
        )),
        None => panels_group.add(&widgets::info_row(
            "Config unreadable",
            "Fix the JSON file, then refresh this page.",
        )),
    }
    page.add(&panels_group);

    page.upcast()
}
