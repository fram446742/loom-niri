//! Side panels: config summary, validation and named layouts.

use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::{App, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let panels_page = widgets::preferences_page();
    let layouts_page = widgets::preferences_page();
    let advanced_page = widgets::preferences_page();
    let path = integrations::sidepanels_path(None);
    let state_path = integrations::sidepanels_state_path();

    let status_group = widgets::group(
        "Configuration",
        Some(
            "Side panels and their reserved space. The built-in bar is used until a configuration exists.",
        ),
    );
    let view = integrations::sidepanels_view(app.runner.as_ref(), &path);
    app.view_group(&status_group, &view);
    let state = integrations::read_sidepanels_state(&state_path);
    match &state {
        Ok(state) => {
            let profile = state
                .get("profile")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("(default: none)");
            status_group.add(&widgets::info_row("Active layout profile", profile));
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
            "Write the built-in default bar. This overwrites the file.",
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
                    move || {
                        let path = path.clone();
                        app.run_report("Default config written", move |runner| {
                            integrations::sidepanels_init(runner, &path)
                                .map_err(|err| err.to_string())
                        });
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        status_group.add(&widgets::button_row(
            "Reload side panels",
            "Ask the running bar and stack to reread their configuration.",
            "Reload",
            false,
            move || {
                app.run_with_runner(
                    |runner| integrations::sidepanels_reload(runner),
                    |app, result| match result {
                        Ok(text) => app.toast(text),
                        Err(err) => app.report("Reload failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        let path = path.clone();
        status_group.add(&widgets::button_row(
            "Check configuration",
            "Validate the file with the side panels tool.",
            "Validate",
            false,
            move || {
                let path = path.clone();
                app.run_report("Side panels validation", move |runner| {
                    integrations::validate_sidepanels(runner, &path).map_err(|err| err.to_string())
                });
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
    panels_page.add(&status_group);

    // Enable/reserve switches for both components. Each edit is written to the
    // owning config and only that daemon is signalled (by exact PID).
    let stack_path = integrations::stack_config_path();
    let toggles_group = widgets::group(
        "Enable and reserve",
        Some(
            "Disabling a component releases its reserved space but keeps the process alive. \
             Reserve keeps tiled windows clear; overlay lets them slide underneath.",
        ),
    );
    match integrations::read_sidepanels_toggles(&path, &stack_path) {
        Ok(toggles) => {
            {
                let app = app.clone();
                let path = path.clone();
                toggles_group.add(&switch_row(
                    "Bar enabled",
                    "Destroy the bar's layer surfaces (releases its exclusive zone) without exiting.",
                    toggles.bar_enabled,
                    move |enabled| {
                        if let Err(err) = integrations::set_bar_enabled(&path, enabled) {
                            app.report("Cannot update bar config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_bar(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Bar reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            {
                let app = app.clone();
                let path = path.clone();
                toggles_group.add(&switch_row(
                    "Bar reserve space",
                    "Off overlays the panels: tiled windows may use the bar's width.",
                    toggles.bar_reserve,
                    move |reserve| {
                        if let Err(err) = integrations::set_bar_reserve(&path, reserve) {
                            app.report("Cannot update bar config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_bar(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Bar reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            {
                let app = app.clone();
                let stack = stack_path.clone();
                toggles_group.add(&switch_row(
                    "Stack enabled",
                    "Stop managing floating panel windows and release the reserved edges.",
                    toggles.stack_enabled,
                    move |enabled| {
                        if let Err(err) = integrations::set_stack_enabled(&stack, enabled) {
                            app.report("Cannot update stack config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_stack(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Stack reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            {
                let app = app.clone();
                let stack = stack_path.clone();
                toggles_group.add(&switch_row(
                    "Stack reserve space",
                    "On reserves space with a strut; off overlays the panels.",
                    toggles.stack_reserve,
                    move |reserve| {
                        if let Err(err) = integrations::set_stack_reserve(&stack, reserve) {
                            app.report("Cannot update stack config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_stack(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Stack reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            toggles_group.add(&widgets::info_row(
                "Stack config path",
                &stack_path.display().to_string(),
            ));
        }
        Err(err) => {
            let text = err.to_string();
            let friendly = if text.contains("does not exist") || text.contains("No such file") {
                "No configuration file yet. Use Init default config above.".to_owned()
            } else {
                text
            };
            toggles_group.add(&widgets::info_row("Panel controls", &friendly));
        }
    }
    panels_page.add(&toggles_group);
    let config_json = app.json_editor(
        &path,
        "Panel configuration",
        "Read by loom-sidepanels. Use Validate above for the schema.",
    );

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
            "Add layouts or profiles to the configuration to switch between panel sets.",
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
                let path = path.clone();
                let title = format!("Layout \"{layout}\"");
                app.run_report(title, move |runner| {
                    integrations::check_sidepanels_layout(runner, &path, &layout)
                        .map_err(|err| err.to_string())
                });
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
                let path = path.clone();
                let title = format!("Layout \"{layout}\"");
                app.run_report(title, move |runner| {
                    integrations::apply_sidepanels_layout(runner, &path, &layout)
                        .map_err(|err| err.to_string())
                });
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
                        "The profile key is removed from {}; the config default applies after reload.",
                        state_path.display()
                    ),
                    "Clear profile",
                    move || {
                        app.run_with_runner(
                            |runner| integrations::clear_sidepanels_profile(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Clear profile failed", &err.to_string()),
                            },
                        );
                    },
                );
            },
        ));
    }
    layouts_page.add(&layouts_group);
    let state_json = app.json_editor(
        &state_path,
        "Session state",
        "Stores the active layout profile and per-output visibility.",
    );
    let tray = widgets::group("Tray", Some("StatusNotifier items shown by the bar."));
    {
        let app = app.clone();
        tray.add(&widgets::button_row(
            "List tray items",
            "Print the SNI items with their service and object paths.",
            "List",
            false,
            move || {
                app.run_report("Tray items", |runner| {
                    let result = runner.run("loom-sidepanels", &["tray-list"]);
                    if result.success() {
                        Ok(result.stdout.trim().to_owned())
                    } else {
                        Err(format!("tray-list failed: {}", result.stderr.trim()))
                    }
                });
            },
        ));
    }
    advanced_page.add(&tray);
    let paths = widgets::group("Files", Some("Stored by loom-sidepanels."));
    paths.add(&widgets::info_row(
        "Configuration",
        &path.display().to_string(),
    ));
    paths.add(&widgets::info_row(
        "Session state",
        &state_path.display().to_string(),
    ));
    advanced_page.add(&paths);
    advanced_page.add(&config_json);
    advanced_page.add(&state_json);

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
    panels_page.add(&panels_group);

    widgets::tabs(vec![
        (
            "panels",
            "Panels",
            "sidebar-show-symbolic",
            panels_page.upcast(),
        ),
        (
            "stack",
            "Window stack",
            "view-list-symbolic",
            stack_page(app),
        ),
        (
            "layouts",
            "Layouts",
            "view-grid-symbolic",
            layouts_page.upcast(),
        ),
        (
            "advanced",
            "Advanced",
            "applications-engineering-symbolic",
            advanced_page.upcast(),
        ),
    ])
}

/// A row with a suffix switch and a change callback.
fn switch_row<F>(title: &str, subtitle: &str, active: bool, on_change: F) -> adw::ActionRow
where
    F: Fn(bool) + 'static,
{
    let row = widgets::info_row(title, subtitle);
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk::Align::Center);
    switch.connect_notify_local(Some("active"), move |switch, _| {
        on_change(switch.is_active());
    });
    row.add_suffix(&switch);
    row
}

/// Actions for the `loom-sidepanels-stack` window manager.
fn stack_page(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();
    let group = widgets::group(
        "Window stack",
        Some("Move and arrange windows in the side panels."),
    );
    let rows: [(&str, &str, &str, &[&str]); 11] = [
        (
            "Toggle focused window in the left panel",
            "Put the focused window into the left stack, or take it out.",
            "Left panel",
            &["toggle-window", "left"],
        ),
        (
            "Toggle focused window in the right panel",
            "Put the focused window into the right stack, or take it out.",
            "Right panel",
            &["toggle-window", "right"],
        ),
        (
            "Send focused window to the center",
            "Remove it from the stack and return it to the tiling tape.",
            "Center",
            &["send", "center"],
        ),
        (
            "Flip the left stack",
            "Reverse the order of the windows in the left panel.",
            "Flip left",
            &["flip", "left"],
        ),
        (
            "Flip the right stack",
            "Reverse the order of the windows in the right panel.",
            "Flip right",
            &["flip", "right"],
        ),
        (
            "Focus the next left window",
            "Cycle focus through the left stack.",
            "Focus left",
            &["focus", "left"],
        ),
        (
            "Focus the next right window",
            "Cycle focus through the right stack.",
            "Focus right",
            &["focus", "right"],
        ),
        (
            "Re-stack both panels",
            "Recompute the layout for every tracked window.",
            "Reorder",
            &["reorder"],
        ),
        (
            "Close the focused window",
            "Close it and remove it from its panel.",
            "Close",
            &["close"],
        ),
        (
            "Hide or show the left panel",
            "Toggle the left panel without moving its windows.",
            "Left panel",
            &["toggle-visibility", "left"],
        ),
        (
            "Hide or show the right panel",
            "Toggle the right panel without moving its windows.",
            "Right panel",
            &["toggle-visibility", "right"],
        ),
    ];
    for (title, subtitle, label, args) in rows {
        let app = app.clone();
        group.add(&widgets::button_row(
            title,
            subtitle,
            label,
            false,
            move || {
                app.run_report("Window stack", move |runner| {
                    integrations::sidepanels_stack(runner, args).map_err(|err| err.to_string())
                });
            },
        ));
    }
    page.add(&group);
    page.upcast()
}
