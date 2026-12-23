//! Automation: companion daemon, rules, idle/rotation policies, marks and history.

use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::{App, format, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let daemon_page = widgets::preferences_page();
    let rules_page = widgets::preferences_page();
    let history_page = widgets::preferences_page();
    let advanced_page = widgets::preferences_page();

    let daemon = widgets::group(
        "Companion daemon",
        Some("Idle, rotation, marks and rules are executed by loom-companion."),
    );
    let view = integrations::companion_view(app.runner.as_ref());
    let running = view.error.is_none() && view.status.to_lowercase().contains("run");
    daemon.add(&widgets::status_row(
        "Status",
        &view.status,
        if running { "Running" } else { "Stopped" },
        if view.error.is_some() {
            widgets::Tone::Error
        } else if running {
            widgets::Tone::Ok
        } else {
            widgets::Tone::Neutral
        },
    ));
    {
        let app = app.clone();
        let lines = view.lines.join("\n");
        let error = view.error.clone().unwrap_or_default();
        daemon.add(&widgets::action_row(
            "Capabilities",
            "Actions and hooks advertised by the daemon",
            "view-list-symbolic",
            move || {
                let body = if error.is_empty() {
                    lines.clone()
                } else {
                    format!("{lines}\n\nerror: {error}")
                };
                app.report("Companion capabilities", &body);
            },
        ));
    }
    daemon_page.add(&daemon);

    advanced_page.add(&app.json_editor(
        &integrations::companion_config_path(),
        "Companion configuration (JSON)",
        "loom-companion's own file, not the niri config. Restart the daemon after saving.",
    ));

    let registry = widgets::group(
        "Action registry",
        Some("Namespaces and actions advertised by the running daemon."),
    );
    match integrations::companion_describe(app.runner.as_ref()) {
        Ok(description) => {
            registry.add(&widgets::info_row(
                "Protocol",
                &format!(
                    "{} v{} · {} namespace(s)",
                    description.protocol,
                    description.version,
                    description.namespaces.len()
                ),
            ));
            for namespace in description.namespaces {
                let total = namespace.actions.len();
                let available = namespace
                    .actions
                    .iter()
                    .filter(|action| action.available)
                    .count();
                let actions = namespace
                    .actions
                    .iter()
                    .map(|action| {
                        if action.available {
                            action.name.clone()
                        } else {
                            format!("{} (unavailable)", action.name)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let title = namespace.namespace.clone();
                let app = app.clone();
                registry.add(&widgets::action_row(
                    &namespace.namespace,
                    &format!("{available} of {total} actions available"),
                    "view-list-symbolic",
                    move || app.report(&title, &actions),
                ));
            }
        }
        Err(err) => {
            let row = app.error_row("Registry unavailable", &err.to_string());
            row.add_css_class("error");
            registry.add(&row);
        }
    }
    daemon_page.add(&registry);
    daemon_page.add(&plugins_group(app));

    let rules = widgets::group(
        "Rules",
        Some("Explain is read-only. Apply runs the matching rules' steps and asks first."),
    );
    {
        let app = app.clone();
        rules.add(&widgets::button_row(
            "Explain matching rules",
            "Show which rules match and what they would do.",
            "Explain",
            false,
            move || {
                app.run_report("Rules explanation", |runner| {
                    integrations::companion_explain(runner, "rules")
                        .map(|value| format::pretty(&value))
                        .map_err(|err| err.to_string())
                });
            },
        ));
    }
    {
        let app = app.clone();
        rules.add(&widgets::button_row(
            "Apply matching rules",
            "Execute every matching rule after confirmation.",
            "Apply rules",
            true,
            move || {
                let app = app.clone();
                app.clone().confirm(
                    "Run the matching companion rules?",
                    "This executes the configured steps for every matching window or workspace event.",
                    "Run rules",
                    move || {
                        app.run_report("Rules applied", |runner| {
                            integrations::companion_rules_apply(runner, false)
                                .map(|value| format::pretty(&value))
                                .map_err(|err| err.to_string())
                        });
                    },
                );
            },
        ));
    }
    rules_page.add(&rules);

    daemon_page.add(&adapter_group(
        app,
        "idle",
        "Idle policy",
        integrations::idle_status,
    ));
    daemon_page.add(&adapter_group(
        app,
        "rotate",
        "Auto-rotation",
        integrations::rotate_status,
    ));
    daemon_page.add(&windows_group(app));

    let marks = widgets::group(
        "Window marks",
        Some("Windows tagged by the daemon, newest first."),
    );
    match integrations::companion_marks(app.runner.as_ref()) {
        Ok(value) => {
            let count = value
                .get("count")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            marks.add(&widgets::info_row(
                "Marks",
                &format!("{count} tracked mark(s)"),
            ));
            if let Some(entries) = value.get("marks").and_then(serde_json::Value::as_array) {
                for entry in entries {
                    let window = entry
                        .get("window")
                        .and_then(serde_json::Value::as_u64)
                        .map(|window| window.to_string())
                        .unwrap_or_else(|| "?".to_owned());
                    let mark = entry
                        .get("mark")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("(none)");
                    marks.add(&widgets::info_row(mark, &format!("window {window}")));
                }
            }
        }
        Err(err) => {
            let row = app.error_row("Marks unavailable", &err.to_string());
            row.add_css_class("error");
            marks.add(&row);
        }
    }
    history_page.add(&marks);

    let history = widgets::group(
        "History",
        Some("Recent rule and automation runs recorded by loom-companion."),
    );
    match integrations::companion_history(app.runner.as_ref(), 20) {
        Ok(entries) if !entries.is_empty() => {
            for entry in entries {
                let when = gtk::glib::DateTime::from_unix_local((entry.timestamp_ms / 1000) as i64)
                    .ok()
                    .and_then(|time| time.format("%F %H:%M").ok())
                    .map(|text| text.to_string())
                    .unwrap_or_else(|| entry.timestamp_ms.to_string());
                let title = format!("{} · {} · {when}", entry.name, entry.source);
                let subtitle = if entry.ok {
                    format!("{} step(s) · ok", entry.steps)
                } else {
                    format!(
                        "{} step(s) · error: {}",
                        entry.steps,
                        entry.error.as_deref().unwrap_or("unknown")
                    )
                };
                let row = widgets::info_row(&title, &subtitle);
                if !entry.ok {
                    row.add_css_class("error");
                }
                history.add(&row);
            }
        }
        Ok(_) => history.add(&widgets::info_row(
            "No runs yet",
            "Rule and automation runs appear here after the daemon executes them.",
        )),
        Err(err) => history.add(&app.error_row("History unavailable", &err.to_string())),
    }
    history_page.add(&history);

    let custom = widgets::group(
        "Custom action",
        Some("Dry-run first; Apply asks before calling the daemon."),
    );
    let namespace = adw::EntryRow::new();
    namespace.set_title("Namespace");
    namespace.set_text("system");
    namespace.set_show_apply_button(false);
    let action = adw::EntryRow::new();
    action.set_title("Action");
    action.set_text("ping");
    action.set_show_apply_button(false);
    custom.add(&namespace);
    custom.add(&action);
    {
        let app = app.clone();
        let namespace = namespace.clone();
        let action = action.clone();
        custom.add(&widgets::button_row(
            "Dry-run action",
            "Preview the action without changing anything.",
            "Dry run",
            false,
            move || {
                let namespace = namespace.text().to_string();
                let action = action.text().to_string();
                if namespace.trim().is_empty() || action.trim().is_empty() {
                    app.toast("Enter a namespace and an action");
                    return;
                }
                app.run_report("Dry-run result", move |runner| {
                    integrations::companion_run(runner, &namespace, &action, None, true)
                        .map(|value| format::pretty(&value))
                        .map_err(|err| err.to_string())
                });
            },
        ));
    }
    {
        let app = app.clone();
        let namespace = namespace.clone();
        let action = action.clone();
        custom.add(&widgets::button_row(
            "Call action",
            "Confirm, then call the action without a dry run.",
            "Call",
            true,
            move || {
                let namespace = namespace.text().to_string();
                let action = action.text().to_string();
                if namespace.trim().is_empty() || action.trim().is_empty() {
                    app.toast("Enter a namespace and an action");
                    return;
                }
                let app = app.clone();
                app.clone().confirm(
                    "Call this companion action?",
                    &format!("{namespace}.{action} runs without a dry run."),
                    "Call action",
                    move || {
                        let namespace = namespace.clone();
                        let action = action.clone();
                        app.run_report("Action result", move |runner| {
                            integrations::companion_run(runner, &namespace, &action, None, false)
                                .map(|value| format::pretty(&value))
                                .map_err(|err| err.to_string())
                        });
                    },
                );
            },
        ));
    }
    advanced_page.add(&custom);

    widgets::tabs(vec![
        (
            "daemon",
            "Daemon",
            "emblem-system-symbolic",
            daemon_page.upcast(),
        ),
        ("rules", "Rules", "view-list-symbolic", rules_page.upcast()),
        (
            "history",
            "History",
            "document-open-recent-symbolic",
            history_page.upcast(),
        ),
        (
            "advanced",
            "Advanced",
            "applications-engineering-symbolic",
            advanced_page.upcast(),
        ),
    ])
}

/// Loaded plugins with their runtime and state, plus enable/disable/reload.
/// The companion owns the plugin config; the GUI only calls its actions.
fn plugins_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Plugins",
        Some("Plugins registered with loom-companion. The companion owns their configuration."),
    );
    match integrations::companion_plugins(app.runner.as_ref()) {
        Ok(plugins) if !plugins.is_empty() => {
            for plugin in plugins {
                group.add(&plugin_row(app, &plugin));
            }
        }
        Ok(_) => group.add(&widgets::info_row(
            "No plugins",
            "The companion has no plugins registered.",
        )),
        Err(err) => {
            let row = app.error_row("Plugins unavailable", &err.to_string());
            row.add_css_class("error");
            group.add(&row);
        }
    }
    {
        // The group is part of the app's widget tree, so the closure holds a
        // weak app handle to avoid a reference cycle.
        let app = Rc::downgrade(app);
        group.add(&widgets::button_row(
            "Refresh plugins",
            "Re-read the plugin list from the companion.",
            "Refresh",
            false,
            move || {
                if let Some(app) = app.upgrade() {
                    app.rebuild_deferred();
                }
            },
        ));
    }
    group
}

fn plugin_row(app: &Rc<App>, plugin: &integrations::CompanionPlugin) -> adw::ActionRow {
    let runtime = if plugin.runtime.is_empty() {
        "runtime unknown".to_owned()
    } else {
        format!("runtime: {}", plugin.runtime)
    };
    let row = widgets::info_row(&plugin.id, &runtime);
    row.add_suffix(&widgets::pill(&plugin.state, plugin_tone(&plugin.state)));
    for (label, action) in [
        ("Enable", "enable"),
        ("Disable", "disable"),
        ("Reload", "reload"),
    ] {
        let button = gtk::Button::with_label(label);
        button.set_valign(gtk::Align::Center);
        // The button is part of the app's widget tree, so the closure holds a
        // weak app handle to avoid a reference cycle.
        let app = Rc::downgrade(app);
        let id = plugin.id.clone();
        button.connect_clicked(move |_| {
            let Some(app) = app.upgrade() else {
                return;
            };
            let id = id.clone();
            let action_label = format!("{label} plugin");
            app.clone().confirm(
                &format!("{label} `{id}`?"),
                "The companion owns the plugin configuration; this only calls its action.",
                &action_label,
                move || {
                    let id = id.clone();
                    let app = app.clone();
                    app.run_with_runner(
                        move |runner| integrations::companion_plugin_action(runner, &id, action),
                        move |app, result| match result {
                            Ok(value) => {
                                app.toast(format!("Plugin {action}: {}", format::pretty(&value)));
                                app.rebuild_deferred();
                            }
                            Err(err) => app.report("Plugin action failed", &err.to_string()),
                        },
                    );
                },
            );
        });
        row.add_suffix(&button);
    }
    row
}

fn plugin_tone(state: &str) -> widgets::Tone {
    if state.starts_with("Failed") {
        widgets::Tone::Error
    } else if state == "Loaded" {
        widgets::Tone::Ok
    } else if state == "Disabled" {
        widgets::Tone::Neutral
    } else {
        widgets::Tone::Warn
    }
}

fn adapter_group<F>(
    app: &Rc<App>,
    namespace: &'static str,
    title: &'static str,
    status: F,
) -> libadwaita::PreferencesGroup
where
    F: Fn(
            &dyn integrations::CommandRunner,
        ) -> Result<integrations::CompanionAdapterStatus, integrations::IntegrationError>
        + 'static,
{
    let group = widgets::group(title, None);
    match status(app.runner.as_ref()) {
        Ok(status) => {
            let row = adw::ActionRow::new();
            row.set_title("Enabled");
            row.set_subtitle(if status.enabled {
                "Running with the companion daemon."
            } else {
                "Paused; the daemon keeps its state."
            });
            let switch = gtk::Switch::new();
            switch.set_active(status.enabled);
            switch.set_valign(gtk::Align::Center);
            row.add_suffix(&switch);
            row.set_activatable(false);
            group.add(&row);

            let initial = status.enabled;
            let guard = Rc::new(std::cell::Cell::new(false));
            let app = app.clone();
            switch.connect_active_notify(move |switch| {
                if guard.get() {
                    return;
                }
                let want = switch.is_active();
                if want == initial {
                    return;
                }
                let switch = switch.clone();
                let guard = guard.clone();
                let guard_for_revert = guard.clone();
                let app = app.clone();
                let revert = switch.clone();
                guard.set(true);
                let started = app.run_with_runner(
                    move |runner| {
                        integrations::companion_adapter_set_enabled(runner, namespace, want, false)
                    },
                    move |app, result| {
                        guard.set(false);
                        match result {
                            Ok(value) => {
                                app.toast(format!(
                                    "{namespace} {}: {}",
                                    if want { "enabled" } else { "disabled" },
                                    format::pretty(&value)
                                ));
                                app.rebuild_deferred();
                            }
                            Err(err) => {
                                switch.set_active(!want);
                                app.report("Policy change failed", &err.to_string());
                            }
                        }
                    },
                );
                if !started {
                    guard_for_revert.set(false);
                    revert.set_active(!want);
                }
            });

            for line in &status.lines {
                group.add(&widgets::info_row(line, ""));
            }
        }
        Err(err) => {
            let row = app.error_row("Policy unavailable", &err.to_string());
            row.add_css_class("error");
            group.add(&row);
        }
    }
    group
}

/// Sticky, staged and scratchpad windows with their toggles. Every action goes
/// through `companion_run` and only refreshes the page after it succeeds.
fn windows_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Windows",
        Some("Sticky, staged and scratchpad windows managed by loom-companion."),
    );
    match integrations::companion_windows(app.runner.as_ref()) {
        Ok(windows) if !windows.is_empty() => {
            let slot = adw::EntryRow::new();
            slot.set_title("Scratchpad slot");
            slot.set_text("default");
            slot.set_show_apply_button(false);
            group.add(&slot);
            for window in windows {
                group.add(&window_row(app, &slot, &window));
            }
        }
        Ok(_) => group.add(&widgets::info_row(
            "No tracked windows",
            "Windows appear here once they are sticky, staged or assigned to a scratchpad.",
        )),
        Err(err) => {
            let row = app.error_row("Windows unavailable", &err.to_string());
            row.add_css_class("error");
            group.add(&row);
        }
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Refresh windows",
            "Re-read sticky, staged and scratchpad windows from the companion.",
            "Refresh",
            false,
            move || app.rebuild_deferred(),
        ));
    }
    group
}

fn window_row(
    app: &Rc<App>,
    slot: &adw::EntryRow,
    window: &integrations::CompanionWindow,
) -> adw::ActionRow {
    let title = if window.title.is_empty() {
        format!("Window {}", window.id)
    } else {
        format!("#{} · {}", window.id, window.title)
    };
    let mut details = vec![window.app_id.clone()];
    if window.sticky {
        details.push("sticky".to_owned());
    }
    if window.staged {
        details.push("staged".to_owned());
    }
    if let Some(name) = &window.scratchpad {
        details.push(format!("scratchpad: {name}"));
    }
    let row = widgets::info_row(&title, &details.join(" · "));

    let id = window.id;
    row.add_suffix(&switch_suffix(
        app,
        window.sticky,
        "Sticky",
        move |runner, _want| {
            let params = format!(r#"{{"window":{id}}}"#);
            integrations::companion_run(runner, "windows", "toggle-sticky", Some(&params), false)
        },
    ));
    row.add_suffix(&switch_suffix(
        app,
        window.staged,
        "Stage",
        move |runner, _want| {
            let params = format!(r#"{{"window":{id}}}"#);
            integrations::companion_run(runner, "stage", "toggle", Some(&params), false)
        },
    ));

    let assign = gtk::Button::with_label("Assign");
    assign.set_valign(gtk::Align::Center);
    {
        let app = app.clone();
        let slot = slot.clone();
        assign.connect_clicked(move |_| {
            let name = match scratchpad_slot(&slot.text()) {
                Ok(name) => name,
                Err(message) => {
                    app.toast(message);
                    return;
                }
            };
            let params = serde_json::json!({ "name": name, "window": id }).to_string();
            app.run_with_runner(
                move |runner| {
                    integrations::companion_run(
                        runner,
                        "scratchpad",
                        "assign",
                        Some(&params),
                        false,
                    )
                },
                move |app, result| match result {
                    Ok(value) => {
                        app.toast(format!("Scratchpad assigned: {}", format::pretty(&value)));
                        app.rebuild_deferred();
                    }
                    Err(err) => app.report("Scratchpad assign failed", &err.to_string()),
                },
            );
        });
    }
    row.add_suffix(&assign);
    row
}

/// The scratchpad slot to assign to: trimmed, or the message to show.
fn scratchpad_slot(text: &str) -> Result<String, &'static str> {
    let name = text.trim();
    if name.is_empty() {
        Err("Enter a scratchpad slot")
    } else {
        Ok(name.to_owned())
    }
}

/// A switch that runs a companion mutation and reverts (and reports) when it
/// fails. The guard keeps the programmatic revert from starting another call.
fn switch_suffix<F>(app: &Rc<App>, active: bool, label: &'static str, call: F) -> gtk::Switch
where
    F: Fn(
            &dyn integrations::CommandRunner,
            bool,
        ) -> Result<serde_json::Value, integrations::IntegrationError>
        + Clone
        + Send
        + 'static,
{
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk::Align::Center);
    let current = Rc::new(std::cell::Cell::new(active));
    let guard = Rc::new(std::cell::Cell::new(false));
    let app = app.clone();
    switch.connect_active_notify(move |switch| {
        if guard.get() {
            return;
        }
        let want = switch.is_active();
        if want == current.get() {
            return;
        }
        let switch = switch.clone();
        let revert = switch.clone();
        let guard = guard.clone();
        let guard_for_done = guard.clone();
        let current = current.clone();
        let current_for_done = current.clone();
        let call = call.clone();
        let app = app.clone();
        guard.set(true);
        let started = app.run_with_runner(
            move |runner| call(runner, want),
            move |app, result| {
                guard_for_done.set(false);
                match result {
                    Ok(value) => {
                        current_for_done.set(want);
                        app.toast(format!("{label}: {}", format::pretty(&value)));
                        app.rebuild_deferred();
                    }
                    Err(err) => {
                        switch.set_active(current_for_done.get());
                        app.report(&format!("{label} failed"), &err.to_string());
                    }
                }
            },
        );
        if !started {
            guard.set(false);
            revert.set_active(current.get());
        }
    });
    switch
}

#[cfg(test)]
mod tests {
    use super::scratchpad_slot;

    #[test]
    fn scratchpad_slot_is_trimmed_and_never_blank() {
        assert_eq!(scratchpad_slot("  term \n").unwrap(), "term");
        assert!(scratchpad_slot(" \t ").is_err());
        assert!(scratchpad_slot("").is_err());
    }
}
