//! Sessions: contexts, explain/activate, templates, capture and history.

use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::{App, format, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();

    let (contexts, contexts_error) = match integrations::session_contexts(app.runner.as_ref()) {
        Ok(contexts) => (contexts, None),
        Err(err) => (Vec::new(), Some(err.to_string())),
    };
    let group = widgets::group(
        "Contexts",
        Some(
            "Contexts live in loom-session. Explain is always read-only; Activate previews, then restores.",
        ),
    );
    let detail = widgets::info_row("Details", "Select a context to see its shape.");
    let selected = if contexts.is_empty() {
        if let Some(err) = &contexts_error {
            let row = app.error_row("Contexts unavailable", err);
            row.add_css_class("error");
            group.add(&row);
        } else {
            group.add(&widgets::info_row(
                "No saved contexts",
                "Capture the current session below, save one with loom-session, or import an exported store.",
            ));
        }
        group.add(&widgets::button_row(
            "Import contexts",
            "Merges a context or store exported by loom-session into the current store.",
            "Import",
            false,
            {
                let app = app.clone();
                move || import_dialog(&app)
            },
        ));
        None
    } else {
        let combo = adw::ComboRow::new();
        combo.set_title("Context");
        combo.set_subtitle("Saved windows, workspaces, outputs and profiles.");
        combo.add_prefix(&gtk::Image::from_icon_name("view-restore-symbolic"));
        let model = gtk::StringList::new(&contexts.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let items = Rc::new(contexts);
        group.add(&combo);
        group.add(&detail);
        if let Some(first) = items.first() {
            context_detail(app, &detail, first);
        }

        {
            let app = app.clone();
            let items = items.clone();
            let detail = detail.clone();
            combo.connect_selected_notify(move |combo| {
                let Some(name) = widgets::selected(combo, &items) else {
                    return;
                };
                context_detail(&app, &detail, &name);
            });
        }
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label("Explain");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                match integrations::session_explain(app.runner.as_ref(), &name) {
                    Ok(outcome) => {
                        app.report("Session restore plan", &format::session_outcome(&outcome));
                    }
                    Err(err) => app.report("Explain failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label("Activate");
            button.add_css_class("suggested-action");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                app.run_with_runner(
                    move |runner| {
                        let preview = integrations::session_explain(runner, &name)
                            .map(|outcome| format::session_outcome(&outcome))
                            .map_err(|err| format!("preview failed: {err}"))?;
                        integrations::session_activate(runner, &name)
                            .map(|outcome| {
                                format!(
                                    "{preview}\n\nActivated:\n{}",
                                    format::session_outcome(&outcome)
                                )
                            })
                            .map_err(|err| format!("{preview}\n\nerror: {err}"))
                    },
                    |app, result| match result {
                        Ok(body) => app.report("Activated session context", &body),
                        Err(err) => app.report("Activate failed", &err),
                    },
                );
            });
            combo.add_suffix(&button);
        }
        Some((combo, items))
    };
    page.add(&group);

    if let Some((combo, items)) = &selected {
        page.add(&manage_group(app, combo, items));
    }
    page.add(&capture_group(app));

    let templates_page = widgets::preferences_page();
    templates_page.add(&templates_group(app));

    let history_page = widgets::preferences_page();
    history_page.add(&history_group(app));

    widgets::tabs(vec![
        (
            "contexts",
            "Contexts",
            "view-restore-symbolic",
            page.upcast(),
        ),
        (
            "templates",
            "Templates",
            "view-grid-symbolic",
            templates_page.upcast(),
        ),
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
            {
                let advanced_page = widgets::preferences_page();
                advanced_page.add(&app.json_editor(
                    &integrations::session_state_path(),
                    "Saved contexts (JSON)",
                    "loom-session's own store, not the niri config. Read on the next restore.",
                ));
                advanced_page.upcast()
            },
        ),
    ])
}

fn context_detail(app: &Rc<App>, detail: &adw::ActionRow, name: &str) {
    match integrations::session_context(app.runner.as_ref(), name) {
        Ok(context) => {
            let mut parts = vec![
                format!("{} workspace(s)", context.workspaces),
                format!("{} window(s)", context.windows),
            ];
            parts.push(if context.outputs.is_empty() {
                "outputs (none)".to_owned()
            } else {
                format!("outputs {}", context.outputs.join(", "))
            });
            if context.profiles > 0 {
                parts.push(format!("{} profile(s)", context.profiles));
            }
            if context.hooks > 0 {
                parts.push(format!("{} hook(s)", context.hooks));
            }
            if let Some(template) = &context.template {
                parts.push(format!("template {template}"));
            }
            if context.commands > 0 {
                parts.push(format!("{} launch command(s)", context.commands));
            }
            detail.set_subtitle(&gtk::glib::markup_escape_text(&parts.join(" · ")));
            detail.remove_css_class("error");
        }
        Err(err) => {
            detail.set_subtitle(&gtk::glib::markup_escape_text(&format!(
                "details unavailable: {err}"
            )));
            detail.add_css_class("error");
        }
    }
}

fn manage_group(
    app: &Rc<App>,
    combo: &adw::ComboRow,
    items: &Rc<Vec<String>>,
) -> adw::PreferencesGroup {
    let group = widgets::group(
        "Manage selected context",
        Some("These change the loom-session store; the compositor is not touched."),
    );

    let rename_row = adw::EntryRow::new();
    rename_row.set_title("Rename to");
    rename_row.set_show_apply_button(false);
    group.add(&rename_row);
    {
        let app = app.clone();
        let combo = combo.clone();
        let items = items.clone();
        group.add(&widgets::button_row(
            "Rename selected context",
            "Rename this context in the store.",
            "Rename",
            false,
            move || {
                let Some(from) = widgets::selected(&combo, &items) else {
                    return;
                };
                let to = rename_row.text().trim().to_owned();
                if to.is_empty() {
                    app.toast("Enter a new name first");
                    return;
                }
                match integrations::session_rename(app.runner.as_ref(), &from, &to) {
                    Ok(_) => {
                        app.toast(format!("Renamed \"{from}\" to \"{to}\""));
                        let app = app.clone();
                        app.rebuild_deferred();
                    }
                    Err(err) => app.report("Rename failed", &err.to_string()),
                }
            },
        ));
    }

    {
        let app = app.clone();
        let combo = combo.clone();
        let items = items.clone();
        group.add(&widgets::button_row(
            "Deactivate selected context",
            "Runs deactivate hooks and profile deactivate commands; no niri changes.",
            "Deactivate",
            false,
            move || {
                let Some(name) = widgets::selected(&combo, &items) else {
                    return;
                };
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Run deactivate hooks?",
                    &format!("This runs the deactivate hooks recorded in \"{name}\"."),
                    "Deactivate",
                    move || {
                        let name = name.clone();
                        app.run_with_runner(
                            move |runner| integrations::session_deactivate(runner, &name, false),
                            |app, result| match result {
                                Ok(report) => app.report(
                                    "Deactivated session context",
                                    &format!(
                                        "{}: ok={}, {} profile(s){}",
                                        report.context,
                                        report.ok,
                                        report.profiles,
                                        report
                                            .error
                                            .map(|error| format!("\nerror: {error}"))
                                            .unwrap_or_default()
                                    ),
                                ),
                                Err(err) => app.report("Deactivate failed", &err.to_string()),
                            },
                        );
                    },
                );
            },
        ));
    }

    {
        let app = app.clone();
        let combo = combo.clone();
        let items = items.clone();
        group.add(&widgets::button_row(
            "Delete selected context",
            "Removes the context from the loom-session store. History is kept.",
            "Delete",
            false,
            move || {
                let Some(name) = widgets::selected(&combo, &items) else {
                    return;
                };
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Delete this context?",
                    &format!("\"{name}\" is removed from the session store."),
                    "Delete",
                    move || match integrations::session_delete(app.runner.as_ref(), &name) {
                        Ok(_) => {
                            app.toast(format!("Deleted \"{name}\""));
                            let app = app.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app.report("Delete failed", &err.to_string()),
                    },
                );
            },
        ));
    }

    {
        let app = app.clone();
        let combo = combo.clone();
        let items = items.clone();
        group.add(&widgets::button_row(
            "Export selected context",
            "Writes one context as JSON to a file you choose.",
            "Export",
            false,
            move || {
                let Some(name) = widgets::selected(&combo, &items) else {
                    return;
                };
                export_dialog(&app, Some(name));
            },
        ));
    }
    group.add(&widgets::button_row(
        "Export all contexts",
        "Writes the whole loom-session store as JSON.",
        "Export all",
        false,
        {
            let app = app.clone();
            move || export_dialog(&app, None)
        },
    ));
    group.add(&widgets::button_row(
        "Import contexts",
        "Merges a context or store exported by loom-session into the current store.",
        "Import",
        false,
        {
            let app = app.clone();
            move || import_dialog(&app)
        },
    ));
    group
}

fn templates_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let group = widgets::group(
        "Templates",
        Some("Built-in Development/Gaming/Work shapes. Applying writes a new context."),
    );
    let templates = integrations::session_templates(app.runner.as_ref()).unwrap_or_default();
    if templates.is_empty() {
        group.add(&widgets::info_row(
            "No templates available",
            "Install loom-session to use the built-in templates.",
        ));
        return group;
    }

    let names: Vec<String> = templates.iter().map(|t| t.name.clone()).collect();
    let combo = adw::ComboRow::new();
    combo.set_title("Template");
    combo.set_subtitle(
        templates
            .first()
            .map(|t| t.description.as_str())
            .unwrap_or_default(),
    );
    let model = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
    combo.set_model(Some(&model));
    group.add(&combo);
    let templates = Rc::new(templates);
    {
        let templates = templates.clone();
        combo.connect_selected_notify(move |combo| {
            if let Some(template) = templates.get(combo.selected() as usize) {
                combo.set_subtitle(&template.description);
            }
        });
    }
    {
        let app = app.clone();
        let combo = combo.clone();
        let templates = templates.clone();
        group.add(&widgets::button_row(
            "Show template blueprint",
            "Show the template's workspaces and placeholders.",
            "Show",
            false,
            move || {
                let Some(template) = templates.get(combo.selected() as usize) else {
                    return;
                };
                match integrations::session_template_show(app.runner.as_ref(), &template.name) {
                    Ok(value) => app.report("Template blueprint", &format::pretty(&value)),
                    Err(err) => app.report("Template show failed", &err.to_string()),
                }
            },
        ));
    }

    let context_row = adw::EntryRow::new();
    context_row.set_title("New context name");
    context_row.set_text("template");
    context_row.set_show_apply_button(false);
    group.add(&context_row);
    let values_row = adw::EntryRow::new();
    values_row.set_title("Values (key=value, comma separated)");
    values_row.set_show_apply_button(false);
    group.add(&values_row);
    {
        let app = app.clone();
        let combo = combo.clone();
        let templates = templates.clone();
        group.add(&widgets::button_row(
            "Apply template",
            "Write the template into a new context.",
            "Apply",
            false,
            move || {
                let Some(template) = templates.get(combo.selected() as usize) else {
                    return;
                };
                let name = context_row.text().trim().to_owned();
                if name.is_empty() {
                    app.toast("Enter a context name first");
                    return;
                }
                let values = parse_values(&values_row.text());
                let template_name = template.name.clone();
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Apply this template?",
                    &format!(
                        "This writes the context \"{name}\" with {} value(s).",
                        values.len()
                    ),
                    "Apply",
                    move || match integrations::session_template_apply(
                        app.runner.as_ref(),
                        &template_name,
                        &name,
                        &values,
                        true,
                    ) {
                        Ok(context) => {
                            app.toast(format!(
                                "Wrote \"{}\": {} window(s)",
                                context.name, context.windows
                            ));
                            let app = app.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app.report("Template apply failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    group
}

fn capture_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let capture = widgets::group(
        "Capture current session",
        Some(
            "Snapshots the current windows, workspaces and outputs. This writes a context, so it asks first.",
        ),
    );
    let name_row = adw::EntryRow::new();
    name_row.set_title("New context name");
    name_row.set_text("current");
    name_row.set_show_apply_button(false);
    capture.add(&name_row);
    {
        let app = app.clone();
        let name_row = name_row.clone();
        capture.add(&widgets::button_row(
            "Capture now",
            "Capture the current windows, workspaces and outputs.",
            "Capture",
            true,
            move || {
                let name = name_row.text().trim().to_owned();
                if name.is_empty() {
                    app.toast("Enter a context name first");
                    return;
                }
                let app = app.clone();
                app.clone().confirm(
                    "Capture the current session?",
                    &format!("This writes a context named \"{name}\"."),
                    "Capture",
                    move || {
                        let name = name.clone();
                        app.run_with_runner(
                            move |runner| integrations::session_capture(runner, &name),
                            move |app, result| match result {
                                Ok(context) => {
                                    app.toast(format!(
                                        "Captured \"{}\": {} window(s), {} workspace(s)",
                                        context.name, context.windows, context.workspaces
                                    ));
                                    // Rebuild from the main loop, not while this
                                    // button's clicked handler still owns the page.
                                    let app = app.clone();
                                    app.rebuild_deferred();
                                }
                                Err(err) => app.report("Capture failed", &err.to_string()),
                            },
                        );
                    },
                );
            },
        ));
    }
    capture
}

fn history_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let history = widgets::group(
        "History",
        Some("Snapshots recorded by loom-session, newest first."),
    );
    let entries = match integrations::session_history(app.runner.as_ref()) {
        Ok(entries) => entries,
        Err(err) => {
            let row = app.error_row("History unavailable", &err.to_string());
            row.add_css_class("error");
            history.add(&row);
            return history;
        }
    };
    if entries.is_empty() {
        history.add(&widgets::info_row(
            "No history yet",
            "Snapshots appear after a restore or when you create one below.",
        ));
    } else {
        let ids: Vec<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        let combo = adw::ComboRow::new();
        combo.set_title("Snapshot");
        combo.set_subtitle(&format!("{} snapshot(s) recorded.", entries.len()));
        let model = gtk::StringList::new(&ids.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        history.add(&combo);
        let ids = Rc::new(ids);

        {
            let app = app.clone();
            let combo = combo.clone();
            let combo_for_click = combo.clone();
            let ids = ids.clone();
            let button = gtk::Button::with_label("Show");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(id) = widgets::selected(&combo_for_click, &ids) else {
                    return;
                };
                match integrations::session_history_show(app.runner.as_ref(), &id) {
                    Ok(value) => app.report("History snapshot", &format::pretty(&value)),
                    Err(err) => app.report("Show snapshot failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let combo = combo.clone();
            let combo_for_click = combo.clone();
            let ids = ids.clone();
            let button = gtk::Button::with_label("Restore");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(id) = widgets::selected(&combo_for_click, &ids) else {
                    return;
                };
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Restore this snapshot?",
                    &format!("The snapshot \"{id}\" replaces the current layout."),
                    "Restore",
                    move || {
                        let id = id.clone();
                        app.run_report("Restored snapshot", move |runner| {
                            integrations::session_history_restore(runner, &id)
                                .map(|outcome| format::session_outcome(&outcome))
                                .map_err(|err| err.to_string())
                        });
                    },
                );
            });
            combo.add_suffix(&button);
        }
        for entry in &entries {
            let title = format!("{}  ·  {}", entry.name, entry.id);
            let subtitle = format!(
                "{}  ·  {} window(s), {} workspace(s)",
                entry.trigger, entry.windows, entry.workspaces
            );
            history.add(&widgets::info_row(&title, &subtitle));
        }
    }

    let keep_row = adw::EntryRow::new();
    keep_row.set_title("Keep newest (blank = tool default)");
    keep_row.set_show_apply_button(false);
    history.add(&keep_row);
    {
        let app = app.clone();
        let keep_row = keep_row.clone();
        history.add(&widgets::button_row(
            "Prune history",
            "Keep only the newest N snapshots.",
            "Prune",
            false,
            move || {
                let text = keep_row.text().trim().to_owned();
                let keep = if text.is_empty() {
                    None
                } else {
                    match text.parse::<usize>() {
                        Ok(keep) => Some(keep),
                        Err(_) => {
                            app.toast("Keep must be a whole number");
                            return;
                        }
                    }
                };
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Prune history?",
                    &format!(
                        "Removes older snapshots{}.",
                        keep.map(|keep| format!(", keeping the newest {keep}"))
                            .unwrap_or_default()
                    ),
                    "Prune",
                    move || {
                        app.run_with_runner(
                            move |runner| integrations::session_history_prune(runner, keep),
                            |app, result| match result {
                                Ok(value) => {
                                    app.toast(format!("Pruned: {}", format::pretty(&value)));
                                    let app = app.clone();
                                    app.rebuild_deferred();
                                }
                                Err(err) => app.report("Prune failed", &err.to_string()),
                            },
                        );
                    },
                );
            },
        ));
    }

    let snapshot_row = adw::EntryRow::new();
    snapshot_row.set_title("Snapshot name");
    snapshot_row.set_text("manual");
    snapshot_row.set_show_apply_button(false);
    history.add(&snapshot_row);
    {
        let app = app.clone();
        let snapshot_row = snapshot_row.clone();
        history.add(&widgets::button_row(
            "Record snapshot now",
            "Writes one history entry without changing any context.",
            "Snapshot",
            false,
            move || {
                let name = snapshot_row.text().trim().to_owned();
                if name.is_empty() {
                    app.toast("Enter a snapshot name first");
                    return;
                }
                match integrations::session_snapshot(app.runner.as_ref(), &name) {
                    Ok(value) => {
                        app.toast(format!("Snapshot: {}", format::pretty(&value)));
                        let app = app.clone();
                        app.rebuild_deferred();
                    }
                    Err(err) => app.report("Snapshot failed", &err.to_string()),
                }
            },
        ));
    }
    history
}

/// Parses `key=value, key2=value2` into pairs, skipping empty or malformed
/// entries (the tool reports unresolved placeholders itself).
fn parse_values(text: &str) -> Vec<(String, String)> {
    text.split(',')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            let key = key.trim();
            (!key.is_empty()).then(|| (key.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn export_dialog(app: &Rc<App>, name: Option<String>) {
    let initial = name
        .as_deref()
        .map(|name| format!("{name}.json"))
        .unwrap_or_else(|| "contexts.json".to_owned());
    let dialog = gtk::FileDialog::builder()
        .title("Export session")
        .initial_name(initial)
        .filters(&widgets::file_filters("Session JSON", &["*.json"]))
        .build();
    let app = app.clone();
    let window = app.window.clone();
    dialog.save(
        Some(&window),
        None::<&gtk::gio::Cancellable>,
        move |result| {
            let Ok(file) = result else {
                return;
            };
            let Some(path) = file.path() else {
                return;
            };
            match integrations::session_export(app.runner.as_ref(), name.as_deref(), &path) {
                Ok(_) => app.toast(format!("Exported to {}", path.display())),
                Err(err) => app.report("Export failed", &err.to_string()),
            }
        },
    );
}

fn import_dialog(app: &Rc<App>) {
    let dialog = gtk::FileDialog::builder()
        .title("Import session contexts")
        .filters(&widgets::file_filters("Session JSON", &["*.json"]))
        .build();
    let app = app.clone();
    let window = app.window.clone();
    dialog.open(
        Some(&window),
        None::<&gtk::gio::Cancellable>,
        move |result| {
            let Ok(file) = result else {
                return;
            };
            let Some(path) = file.path() else {
                return;
            };
            let app_for_confirm = app.clone();
            app_for_confirm.confirm(
                "Import these session contexts?",
                &format!(
                    "Importing {} merges it into the loom-session store; a context with the same name replaces the saved one.",
                    path.display()
                ),
                "Import",
                move || match integrations::session_import(app.runner.as_ref(), &path, false, None) {
                    Ok(value) => {
                        app.toast(format!("Imported: {}", format::pretty(&value)));
                        let app = app.clone();
                        app.rebuild_deferred();
                    }
                    Err(err) => app.report("Import failed", &err.to_string()),
                },
            );
        },
    );
}
