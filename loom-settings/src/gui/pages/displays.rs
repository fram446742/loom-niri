//! Displays: monitor profiles, the arrangement editor and HDR controls.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita::prelude::*;
use loom_settings::integrations::{self, HdrOutput};
use loom_settings::{Arrangement, GRID, Kind, SNAP_THRESHOLD, Viewport};

use crate::gui::{App, format, settings, widgets};

struct ArrangementState {
    arrangement: Arrangement,
    drag: Option<loom_settings::DragState>,
    selected: Option<String>,
    width: f64,
    height: f64,
    /// Frozen for the duration of a drag: recomputing it from the moving
    /// arrangement changes the mapping under the pointer and makes the output
    /// run away.
    viewport: Option<Viewport>,
    /// Press position in widget coordinates; motion within a few pixels is a
    /// click, not a drag, so selecting an output never nudges it.
    press: Option<(f64, f64)>,
}

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let profiles = widgets::preferences_page();
    profiles.add(&profiles_group(app));

    let layout = widgets::preferences_page();
    layout.add(&arrangement_group(app));
    layout.add(&mirror_group(app));

    let rules = widgets::preferences_page();
    rules.add(&rules_group(app));

    let hdr = widgets::preferences_page();
    let (runtime, permanent) = hdr_groups(app);
    hdr.add(&runtime);
    hdr.add(&permanent);
    hdr.add(&auto_hdr_group(app));

    let advanced = widgets::preferences_page();
    advanced.add(&app.config_viewer());
    advanced.add(&app.json_editor(
        &integrations::monitor_profiles_path(),
        "Monitor profiles store (JSON)",
        "loom-monitor's own store, not the niri config.",
    ));
    advanced.add(&app.json_editor(
        &integrations::monitor_rules_path(),
        "Monitor rules store (JSON)",
        "loom-monitor's own store, not the niri config.",
    ));
    advanced.add(&recovery_group(app));

    widgets::tabs(vec![
        (
            "profiles",
            "Profiles",
            "document-save-symbolic",
            profiles.upcast(),
        ),
        (
            "layout",
            "Layout",
            "video-display-symbolic",
            layout.upcast(),
        ),
        ("rules", "Rules", "view-list-symbolic", rules.upcast()),
        ("hdr", "HDR", "display-brightness-symbolic", hdr.upcast()),
        (
            "advanced",
            "Advanced",
            "applications-engineering-symbolic",
            advanced.upcast(),
        ),
    ])
}

/// Rarely used rollback, migration and inspection actions.
fn recovery_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Recovery",
        Some("Restore, cancel or migrate stored layouts."),
    );
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Restore previous layout",
            "Return to the layout stored before the last apply.",
            "Restore",
            false,
            move || {
                app.run_with_runner(
                    |runner| integrations::display_restore_preview(runner),
                    |app, preview| match preview {
                        Ok(plan) if plan.errors.is_empty() => {
                            let preview = format::display_plan(&plan);
                            app.run_report("Restored previous layout", move |runner| {
                                integrations::display_restore(runner)
                                    .map(|plan| {
                                        format!(
                                            "{preview}\n\nRestored:\n{}",
                                            format::display_plan(&plan)
                                        )
                                    })
                                    .map_err(|err| format!("{preview}\n\nerror: {err}"))
                            });
                        }
                        Ok(plan) => app.report("Preview has errors", &format::display_plan(&plan)),
                        Err(err) => app.report("Preview failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Confirm pending apply",
            "Keep the current layout and cancel the rollback timer.",
            "Confirm",
            false,
            move || match integrations::display_confirm(app.runner.as_ref()) {
                Ok(value) => app.toast(format!("Confirmed: {}", format::pretty(&value))),
                Err(err) => app.report("Confirm failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Cancel pending apply",
            "Roll back immediately to the previous layout.",
            "Cancel apply",
            false,
            move || {
                let app = app.clone();
                app.clone().confirm(
                    "Cancel the pending apply?",
                    "The layout stored before the pending apply is restored.",
                    "Cancel apply",
                    move || match integrations::display_cancel(app.runner.as_ref()) {
                        Ok(value) => {
                            app.toast(format!("Rolled back: {}", format::pretty(&value)));
                        }
                        Err(err) => app.report("Cancel failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Migrate stores",
            "Rewrite profiles and rules in the current schema.",
            "Migrate",
            false,
            move || {
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Migrate the display stores?",
                    "Both the profiles and rules files are rewritten in the current schema.",
                    "Migrate",
                    move || match integrations::display_migrate(app.runner.as_ref()) {
                        Ok(value) => {
                            app.toast(format!("Migrated: {}", format::pretty(&value)));
                            let app = app.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app.report("Migrate failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    group
}

fn profiles_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Monitor profiles",
        Some("Apply a saved output layout. A rollback profile is kept."),
    );
    let profiles = match integrations::display_profiles(app.runner.as_ref()) {
        Ok(profiles) => profiles,
        Err(err) => {
            let row = app.error_row("Profiles unavailable", &err.to_string());
            row.add_css_class("error");
            group.add(&row);
            save_and_migrate_rows(app, &group);
            return group;
        }
    };
    if profiles.is_empty() {
        group.add(&widgets::info_row(
            "No saved profiles",
            "Save the current outputs as a profile below.",
        ));
        save_and_migrate_rows(app, &group);
        return group;
    }

    let combo = libadwaita::ComboRow::new();
    combo.set_title("Profile");
    combo.set_subtitle("The stored output layout to preview or apply.");
    combo.add_prefix(&gtk::Image::from_icon_name("document-save-symbolic"));
    let model = gtk::StringList::new(&profiles.iter().map(String::as_str).collect::<Vec<_>>());
    combo.set_model(Some(&model));
    group.add(&combo);
    let items = Rc::new(profiles);

    {
        let app = app.clone();
        let combo = combo.clone();
        let items = items.clone();
        group.add(&widgets::button_row(
            "Preview apply",
            "Show the plan without changing the session.",
            "Preview",
            false,
            move || {
                let Some(name) = widgets::selected(&combo, &items) else {
                    return;
                };
                app.run_report("Display preview", move |runner| {
                    integrations::display_preview(runner, &name)
                        .map(|plan| format::display_plan(&plan))
                        .map_err(|err| err.to_string())
                });
            },
        ));
    }
    {
        let app = app.clone();
        let combo = combo.clone();
        let items = items.clone();
        group.add(&widgets::button_row(
            "Apply profile",
            "Preview, then switch to this layout.",
            "Apply",
            true,
            move || {
                let Some(name) = widgets::selected(&combo, &items) else {
                    return;
                };
                app.run_report("Display profile", move |runner| {
                    let preview = match integrations::display_preview(runner, &name) {
                        Ok(plan) if plan.errors.is_empty() => format::display_plan(&plan),
                        Ok(plan) => {
                            return Err(format!(
                                "Preview has errors:\n{}",
                                format::display_plan(&plan)
                            ));
                        }
                        Err(err) => return Err(format!("Preview failed: {err}")),
                    };
                    integrations::display_apply(runner, &name)
                        .map(|plan| {
                            format!("{preview}\n\nApplied:\n{}", format::display_plan(&plan))
                        })
                        .map_err(|err| format!("{preview}\n\nerror: {err}"))
                });
            },
        ));
    }
    {
        let app = app.clone();
        let combo = combo.clone();
        let items = items.clone();
        group.add(&widgets::button_row(
            "Delete selected profile",
            "Remove it from the stored profiles.",
            "Delete profile",
            false,
            move || {
                let Some(name) = widgets::selected(&combo, &items) else {
                    return;
                };
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Delete this display profile?",
                    &format!("\"{name}\" is removed from the stored profiles."),
                    "Delete profile",
                    move || match integrations::display_delete(app.runner.as_ref(), &name) {
                        Ok(_) => {
                            app.toast(format!("Deleted profile \"{name}\""));
                            let app = app.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app.report("Delete profile failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    save_and_migrate_rows(app, &group);
    group
}

/// Save-current row, shared by the empty and populated profile groups because
/// neither needs a selected profile.
fn save_and_migrate_rows(app: &Rc<App>, group: &libadwaita::PreferencesGroup) {
    let name_row = libadwaita::EntryRow::new();
    name_row.set_title("New profile name");
    name_row.set_text("current");
    name_row.set_show_apply_button(false);
    group.add(&name_row);
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Save current outputs as profile",
            "Store every connected output under this name.",
            "Save profile",
            true,
            move || {
                let name = name_row.text().trim().to_owned();
                if name.is_empty() {
                    app.toast("Enter a profile name first");
                    return;
                }
                let app_for_confirm = app.clone();
                let app = app.clone();
                app_for_confirm.confirm(
                    "Save current outputs as a profile?",
                    &format!("This writes \"{name}\", replacing it if it already exists."),
                    "Save profile",
                    move || match integrations::display_save(app.runner.as_ref(), &name) {
                        Ok(_) => {
                            app.toast(format!("Saved profile \"{name}\""));
                            let app = app.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app.report("Save profile failed", &err.to_string()),
                    },
                );
            },
        ));
    }
}

fn rules_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Output matching rules",
        Some("Pick a profile for each connected output."),
    );
    match integrations::monitor_rules(app.runner.as_ref()) {
        Ok(rules) if rules.is_empty() => group.add(&widgets::info_row(
            "No matching rules",
            "Add rules under Advanced, then apply them here.",
        )),
        Ok(rules) => group.add(&widgets::info_row(
            &format!(
                "{} {}",
                rules.len(),
                if rules.len() == 1 { "rule" } else { "rules" }
            ),
            &rules.join(", "),
        )),
        Err(err) => {
            let row = app.error_row("Rules unavailable", &err.to_string());
            row.add_css_class("error");
            group.add(&row);
        }
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Validate rules",
            "Report schema errors in the stored rules.",
            "Validate",
            false,
            move || {
                app.run_with_runner(
                    |runner| integrations::monitor_rules(runner),
                    |app, result| match result {
                        Ok(rules) => app.toast(format!(
                            "{} {} valid",
                            rules.len(),
                            if rules.len() == 1 { "rule" } else { "rules" }
                        )),
                        Err(err) => app.report("Rules invalid", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Explain rules",
            "Show which rule wins for each output.",
            "Explain",
            false,
            move || {
                app.run_report("Rules explanation", |runner| {
                    integrations::monitor_rules_explain(runner)
                        .map(|explanation| {
                            let mut text = explanation.decisions.join("\n");
                            text.push_str("\n\n");
                            text.push_str(&format::display_plan(&explanation.plan));
                            for warning in &explanation.warnings {
                                text.push_str("\nwarning: ");
                                text.push_str(warning);
                            }
                            text
                        })
                        .map_err(|err| err.to_string())
                });
            },
        ));
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Apply rules",
            "Previews, then applies the winning rule for every output.",
            "Apply rules",
            true,
            move || {
                app.run_with_runner(
                    |runner| integrations::monitor_rules_apply(runner, true),
                    |app, preview| match preview {
                        Ok(plan) if plan.errors.is_empty() => {
                            let preview = format::display_plan(&plan);
                            let app_for_confirm = app.clone();
                            let app = app.clone();
                            app_for_confirm.confirm(
                                "Apply the matching rules?",
                                "Each connected output gets its winning rule's profile. A rollback profile is stored.",
                                "Apply rules",
                                move || {
                                    let preview = preview.clone();
                                    app.run_report("Applied matching rules", move |runner| {
                                        integrations::monitor_rules_apply(runner, false)
                                            .map(|plan| {
                                                format!(
                                                    "{preview}\n\nApplied:\n{}",
                                                    format::display_plan(&plan)
                                                )
                                            })
                                            .map_err(|err| {
                                                format!("{preview}\n\nerror: {err}")
                                            })
                                    });
                                },
                            );
                        }
                        Ok(plan) => app.report("Preview has errors", &format::display_plan(&plan)),
                        Err(err) => app.report("Preview failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    group
}

fn arrangement_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Arrange outputs",
        Some(
            "Drag or type logical pixels (mode size divided by scale). Preview is a dry run; Apply sends positions to niri.",
        ),
    );
    let arrangement = match integrations::display_positions(app.runner.as_ref()) {
        Ok(arrangement) if !arrangement.displays.is_empty() => arrangement,
        Ok(_) => {
            group.add(&widgets::info_row(
                "Arrangement editor unavailable",
                "The compositor reports no connected outputs.",
            ));
            return group;
        }
        Err(err) => {
            group.add(&app.error_row("Arrangement editor unavailable", &err.to_string()));
            return group;
        }
    };

    let editor = gtk::Box::new(gtk::Orientation::Vertical, 8);
    editor.set_margin_top(10);
    editor.set_margin_bottom(10);
    editor.set_margin_start(12);
    editor.set_margin_end(12);

    let drawing = gtk::DrawingArea::new();
    drawing.set_content_height(260);
    drawing.set_hexpand(true);
    drawing.set_cursor_from_name(Some("grab"));
    editor.append(&drawing);

    let names: Vec<String> = arrangement
        .displays
        .iter()
        .map(|display| display.output.clone())
        .collect();
    let output_dd =
        gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let names = Rc::new(names);
    let x_spin = gtk::SpinButton::with_range(
        -f64::from(loom_settings::MAX_COORDINATE),
        f64::from(loom_settings::MAX_COORDINATE),
        1.0,
    );
    let y_spin = gtk::SpinButton::with_range(
        -f64::from(loom_settings::MAX_COORDINATE),
        f64::from(loom_settings::MAX_COORDINATE),
        1.0,
    );
    for spin in [&x_spin, &y_spin] {
        spin.set_width_chars(7);
        spin.set_numeric(true);
    }

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    controls.append(&widgets::note("Output"));
    controls.append(&output_dd);
    controls.append(&widgets::note("X"));
    controls.append(&x_spin);
    controls.append(&widgets::note("Y"));
    controls.append(&y_spin);
    editor.append(&controls);

    let info = widgets::note(
        "Drag an output to move it; snap uses output edges and centres, then a grid.",
    );
    let preview = gtk::Button::with_label("Preview arrangement");
    let apply = gtk::Button::with_label("Apply arrangement");
    apply.add_css_class("suggested-action");
    let reset = gtk::Button::with_label("Reset");
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.append(&preview);
    actions.append(&apply);
    actions.append(&reset);
    actions.append(&info);
    info.set_hexpand(true);
    editor.append(&actions);
    editor.append(&widgets::note(&format!(
        "Snap {SNAP_THRESHOLD} px · grid {GRID} px"
    )));
    group.add(&editor);

    let selected = arrangement
        .displays
        .first()
        .map(|display| display.output.clone());
    let state = Rc::new(RefCell::new(ArrangementState {
        arrangement,
        drag: None,
        selected,
        width: 640.0,
        height: 260.0,
        viewport: None,
        press: None,
    }));

    if let Some(name) = state.borrow().selected.clone()
        && let Some(display) = state.borrow().arrangement.get(&name)
    {
        x_spin.set_value(f64::from(display.x));
        y_spin.set_value(f64::from(display.y));
    }

    fn update_info(info: &gtk::Label, state: &ArrangementState) {
        let errors = state.arrangement.validate();
        if errors.is_empty() {
            let position = state
                .selected
                .as_deref()
                .and_then(|name| state.arrangement.get(name))
                .map(|display| format!("{}: {},{}", display.output, display.x, display.y))
                .unwrap_or_else(|| "select an output".to_owned());
            info.set_text(&format!("{position}; drag or type coordinates"));
        } else {
            info.set_text(&format!("cannot apply: {}", errors.join("; ")));
        }
    }

    {
        let state = state.clone();
        drawing.set_draw_func(move |_area, cr, width, height| {
            let mut state = state.borrow_mut();
            state.width = f64::from(width);
            state.height = f64::from(height);
            let viewport = state.viewport.unwrap_or_else(|| {
                Viewport::fit(&state.arrangement, state.width, state.height, 14.0)
            });
            cr.set_source_rgb(0.09, 0.09, 0.11);
            let _ = cr.paint();
            for display in &state.arrangement.displays {
                if !display.enabled {
                    continue;
                }
                let (x, y, w, h) = viewport.rectangle(display);
                let is_selected = state.selected.as_deref() == Some(display.output.as_str());
                if is_selected {
                    cr.set_source_rgba(0.20, 0.45, 0.72, 0.9);
                } else {
                    cr.set_source_rgba(0.24, 0.28, 0.34, 0.9);
                }
                cr.rectangle(x, y, w, h);
                let _ = cr.fill_preserve();
                cr.set_source_rgba(0.85, 0.88, 0.92, 0.9);
                cr.set_line_width(1.5);
                let _ = cr.stroke();
                cr.set_source_rgb(0.96, 0.97, 0.99);
                cr.set_font_size(12.0);
                cr.move_to(x + 6.0, y + 17.0);
                let _ = cr.show_text(&display.output);
                cr.set_font_size(9.0);
                cr.set_source_rgba(0.86, 0.89, 0.93, 0.9);
                cr.move_to(x + 6.0, y + 30.0);
                let _ = cr.show_text(&format!(
                    "{},{}  {}x{}",
                    display.x, display.y, display.width, display.height
                ));
            }
        });
    }

    {
        let state = state.clone();
        let drawing_for_event = drawing.clone();
        let x_spin = x_spin.clone();
        let y_spin = y_spin.clone();
        let info = info.clone();
        let gesture = gtk::GestureClick::new();
        gesture.set_button(1);
        gesture.connect_pressed(move |_, _, px, py| {
            let viewport = {
                let state = state.borrow();
                Viewport::fit(
                    &state.arrangement,
                    f64::from(drawing_for_event.width()),
                    f64::from(drawing_for_event.height()),
                    14.0,
                )
            };
            let (logical_x, logical_y) = viewport.to_logical(px, py);
            let selected_position = {
                let mut state = state.borrow_mut();
                state.viewport = Some(viewport);
                state.press = Some((px, py));
                state.drag = state.arrangement.begin_drag(logical_x, logical_y);
                if let Some(drag) = &state.drag {
                    state.selected = Some(drag.output.clone());
                }
                state
                    .selected
                    .as_deref()
                    .and_then(|name| state.arrangement.get(name))
                    .map(|display| (display.x, display.y))
            };
            if let Some((x, y)) = selected_position {
                x_spin.set_value(f64::from(x));
                y_spin.set_value(f64::from(y));
            }
            update_info(&info, &state.borrow());
            drawing_for_event.queue_draw();
        });
        drawing.add_controller(gesture);
    }

    {
        let state = state.clone();
        let drawing_for_event = drawing.clone();
        let x_spin = x_spin.clone();
        let y_spin = y_spin.clone();
        let info = info.clone();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(move |_, px, py| {
            let selected_position = {
                let mut state = state.borrow_mut();
                if state.drag.is_none() {
                    return;
                }
                if let Some((press_x, press_y)) = state.press {
                    let dx = px - press_x;
                    let dy = py - press_y;
                    if dx * dx + dy * dy < 9.0 {
                        return;
                    }
                    state.press = None;
                }
                let viewport = state.viewport.unwrap_or_else(|| {
                    Viewport::fit(&state.arrangement, state.width, state.height, 14.0)
                });
                let (logical_x, logical_y) = viewport.to_logical(px, py);
                let drag = state.drag.clone();
                if let Some(drag) = drag {
                    let _snap = state.arrangement.drag_to(
                        &drag,
                        logical_x,
                        logical_y,
                        (f64::from(SNAP_THRESHOLD) / viewport.scale().max(0.01)) as i32,
                    );
                }
                state
                    .selected
                    .as_deref()
                    .and_then(|name| state.arrangement.get(name))
                    .map(|display| (display.x, display.y))
            };
            if let Some((x, y)) = selected_position {
                x_spin.set_value(f64::from(x));
                y_spin.set_value(f64::from(y));
            }
            update_info(&info, &state.borrow());
            drawing_for_event.queue_draw();
        });
        drawing.add_controller(motion);
    }

    {
        let state = state.clone();
        let drawing_for_event = drawing.clone();
        let info = info.clone();
        let gesture = gtk::GestureClick::new();
        gesture.set_button(1);
        gesture.connect_released(move |_, _, _, _| {
            let mut state = state.borrow_mut();
            state.drag = None;
            state.viewport = None;
            state.press = None;
            update_info(&info, &state);
            drawing_for_event.queue_draw();
        });
        drawing.add_controller(gesture);
    }

    {
        let state = state.clone();
        let drawing = drawing.clone();
        let x_spin = x_spin.clone();
        let y_spin = y_spin.clone();
        let info = info.clone();
        output_dd.connect_selected_notify(move |dropdown| {
            let selected_position = {
                let mut state = state.borrow_mut();
                state.selected = names.get(dropdown.selected() as usize).cloned();
                state
                    .selected
                    .as_deref()
                    .and_then(|name| state.arrangement.get(name))
                    .map(|display| (display.x, display.y))
            };
            if let Some((x, y)) = selected_position {
                x_spin.set_value(f64::from(x));
                y_spin.set_value(f64::from(y));
            }
            update_info(&info, &state.borrow());
            drawing.queue_draw();
        });
    }

    {
        let state = state.clone();
        let drawing = drawing.clone();
        let info = info.clone();
        x_spin.connect_value_changed(move |spin| {
            let mut state = state.borrow_mut();
            if let Some(name) = state.selected.clone()
                && let Some(display) = state.arrangement.get(&name)
            {
                let y = display.y;
                state
                    .arrangement
                    .move_to(&name, spin.value().round() as i32, y);
            }
            update_info(&info, &state);
            drawing.queue_draw();
        });
    }
    {
        let state = state.clone();
        let drawing = drawing.clone();
        let info = info.clone();
        y_spin.connect_value_changed(move |spin| {
            let mut state = state.borrow_mut();
            if let Some(name) = state.selected.clone()
                && let Some(display) = state.arrangement.get(&name)
            {
                let x = display.x;
                state
                    .arrangement
                    .move_to(&name, x, spin.value().round() as i32);
            }
            update_info(&info, &state);
            drawing.queue_draw();
        });
    }

    let reload: Rc<dyn Fn()> = {
        let state = state.clone();
        let app = app.clone();
        let drawing = drawing.clone();
        let x_spin = x_spin.clone();
        let y_spin = y_spin.clone();
        let info = info.clone();
        Rc::new(
            move || match integrations::display_positions(app.runner.as_ref()) {
                Ok(arrangement) => {
                    let selected_position = {
                        let mut state = state.borrow_mut();
                        state.arrangement = arrangement;
                        if let Some(name) = state.selected.clone()
                            && !state.arrangement.displays.iter().any(|d| d.output == name)
                        {
                            state.selected = state
                                .arrangement
                                .displays
                                .first()
                                .map(|display| display.output.clone());
                        }
                        state
                            .selected
                            .as_deref()
                            .and_then(|name| state.arrangement.get(name))
                            .map(|display| (display.x, display.y))
                    };
                    if let Some((x, y)) = selected_position {
                        x_spin.set_value(f64::from(x));
                        y_spin.set_value(f64::from(y));
                    }
                    update_info(&info, &state.borrow());
                    drawing.queue_draw();
                }
                Err(err) => info.set_text(&format!("cannot reload positions: {err}")),
            },
        )
    };

    {
        let state = state.clone();
        let app = app.clone();
        preview.connect_clicked(move |_| {
            let errors = state.borrow().arrangement.validate();
            if !errors.is_empty() {
                app.report("Cannot preview arrangement", &errors.join("\n"));
                return;
            }
            let plan = state.borrow().arrangement.plan_string();
            match integrations::display_arrange_preview(app.runner.as_ref(), &plan) {
                Ok(plan) => app.report("Arrangement preview", &format::display_plan(&plan)),
                Err(err) => app.report("Preview failed", &err.to_string()),
            }
        });
    }
    {
        let state = state.clone();
        let app = app.clone();
        let reload = reload.clone();
        apply.connect_clicked(move |_| {
            let errors = state.borrow().arrangement.validate();
            if !errors.is_empty() {
                app.report("Cannot apply arrangement", &errors.join("\n"));
                return;
            }
            let plan = state.borrow().arrangement.plan_string();
            let preview = match integrations::display_arrange_preview(app.runner.as_ref(), &plan) {
                Ok(preview) if preview.errors.is_empty() => format::display_plan(&preview),
                Ok(preview) => {
                    app.report("Preview has errors", &format::display_plan(&preview));
                    return;
                }
                Err(err) => {
                    app.report("Preview failed", &err.to_string());
                    return;
                }
            };
            match integrations::display_arrange(app.runner.as_ref(), &plan) {
                Ok(report) => {
                    app.report(
                        "Applied arrangement",
                        &format!("{preview}\n\nApplied:\n{}", format::display_plan(&report)),
                    );
                    reload();
                }
                Err(err) => app.report("Apply failed", &format!("{preview}\n\nerror: {err}")),
            }
        });
    }
    reset.connect_clicked(move |_| reload());

    group
}

/// One "Mirror of" selector per output of the selected loom-monitor profile.
///
/// The selector only edits through `loom-monitor mirror set|clear`: the tool
/// owns the profile store, so validation and the wl-mirror sync stay there.
fn mirror_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Mirroring",
        Some(
            "Show one output's content on another through wl-mirror. Stored in the selected loom-monitor profile; settings never edits the profile JSON.",
        ),
    );
    let profiles = match integrations::display_profiles(app.runner.as_ref()) {
        Ok(profiles) if profiles.is_empty() => {
            group.add(&widgets::info_row(
                "No saved profiles",
                "Save a profile under Profiles before mirroring outputs.",
            ));
            return group;
        }
        Ok(profiles) => profiles,
        Err(err) => {
            group.add(&app.error_row("Mirroring unavailable", &err.to_string()));
            return group;
        }
    };

    let profile_combo = libadwaita::ComboRow::new();
    profile_combo.set_title("Profile");
    profile_combo.set_subtitle("The saved output layout whose mirror entries are edited.");
    profile_combo.add_prefix(&gtk::Image::from_icon_name("video-display-symbolic"));
    let model = gtk::StringList::new(&profiles.iter().map(String::as_str).collect::<Vec<_>>());
    profile_combo.set_model(Some(&model));
    group.add(&profile_combo);
    let profiles = Rc::new(profiles);

    let rows_box = gtk::ListBox::new();
    rows_box.add_css_class("boxed-list");
    rows_box.set_selection_mode(gtk::SelectionMode::None);
    group.add(&rows_box);

    struct MirrorRow {
        output: String,
        current: Option<String>,
        choices: Vec<Option<String>>,
        dropdown: gtk::DropDown,
    }
    let rows: Rc<RefCell<Vec<MirrorRow>>> = Rc::new(RefCell::new(Vec::new()));

    let populate: Rc<dyn Fn(&str)> = {
        let app = app.clone();
        let rows_box = rows_box.clone();
        let rows = rows.clone();
        Rc::new(move |profile: &str| {
            while let Some(child) = rows_box.first_child() {
                rows_box.remove(&child);
            }
            rows.borrow_mut().clear();
            let stored = match integrations::display_profile(app.runner.as_ref(), profile) {
                Ok(stored) => stored,
                Err(err) => {
                    rows_box.append(&app.error_row("Profile unavailable", &err.to_string()));
                    return;
                }
            };
            for output in &stored.outputs {
                let current = stored.mirrors.get(output).cloned().flatten();
                let row = libadwaita::ActionRow::new();
                row.set_title(output);
                row.set_subtitle(&match &current {
                    Some(source) => format!("Mirrors {source}"),
                    None => "No mirror".to_owned(),
                });
                let mut choices = vec![None];
                choices.extend(
                    stored
                        .outputs
                        .iter()
                        .filter(|candidate| *candidate != output)
                        .map(|candidate| Some(candidate.clone())),
                );
                let labels: Vec<&str> = choices
                    .iter()
                    .map(|choice| choice.as_deref().unwrap_or("None"))
                    .collect();
                let dropdown = gtk::DropDown::from_strings(&labels);
                dropdown.set_valign(gtk::Align::Center);
                if let Some(index) = choices.iter().position(|choice| *choice == current) {
                    dropdown.set_selected(index as u32);
                }
                row.add_suffix(&dropdown);
                rows_box.append(&row);
                rows.borrow_mut().push(MirrorRow {
                    output: output.clone(),
                    current,
                    choices,
                    dropdown,
                });
            }
            if stored.outputs.is_empty() {
                rows_box.append(&widgets::info_row(
                    "No outputs",
                    "This profile stores no outputs.",
                ));
            }
        })
    };
    if let Some(first) = profiles.first() {
        populate(first);
    }
    {
        let populate = populate.clone();
        let profiles = profiles.clone();
        profile_combo.connect_selected_notify(move |combo| {
            if let Some(name) = widgets::selected(combo, &profiles) {
                populate(&name);
            }
        });
    }

    {
        let app = app.clone();
        let profiles = profiles.clone();
        let rows = rows.clone();
        let profile_combo = profile_combo.clone();
        group.add(&widgets::button_row(
            "Apply mirrors",
            "Writes changed Mirror of choices and resyncs the running wl-mirror processes.",
            "Apply mirrors",
            true,
            move || {
                let Some(profile) = widgets::selected(&profile_combo, &profiles) else {
                    return;
                };
                let changes: Vec<(String, Option<String>)> = rows
                    .borrow()
                    .iter()
                    .filter_map(|row| {
                        let chosen = row
                            .choices
                            .get(row.dropdown.selected() as usize)
                            .cloned()
                            .flatten();
                        (chosen != row.current).then(|| (row.output.clone(), chosen))
                    })
                    .collect();
                if changes.is_empty() {
                    app.toast("No mirror changes");
                    return;
                }
                app.run_with_runner(
                    move |runner| {
                        let mut lines = Vec::new();
                        for (output, chosen) in &changes {
                            let result = match chosen {
                                Some(source) => integrations::monitor_mirror_set(
                                    runner, &profile, output, source,
                                ),
                                None => {
                                    integrations::monitor_mirror_clear(runner, &profile, output)
                                }
                            };
                            match result {
                                Ok(value) => {
                                    lines.push(format!("{output}: {}", format::pretty(&value)));
                                }
                                Err(err) => lines.push(format!("{output}: error: {err}")),
                            }
                        }
                        lines.join("\n")
                    },
                    |app, body| {
                        app.report("Mirror changes", &body);
                        app.rebuild_deferred();
                    },
                );
            },
        ));
    }
    group
}

fn hdr_groups(app: &Rc<App>) -> (libadwaita::PreferencesGroup, libadwaita::PreferencesGroup) {
    let runtime = widgets::group(
        "HDR (this session)",
        Some("Changes apply immediately and are not written to the config file."),
    );
    let outputs: Vec<HdrOutput> = integrations::display_hdr_outputs(app.runner.as_ref())
        .unwrap_or_default()
        .into_iter()
        .filter(|output| output.supported)
        .collect();
    runtime.add(&widgets::info_row(
        "Defaults",
        "When an output has no HDR setting, the mode is auto and the reference luminance is 203 cd/m².",
    ));
    if outputs.is_empty() {
        runtime.add(&widgets::info_row(
            "No HDR-capable output",
            "niri reported no output with HDR support.",
        ));
    } else {
        let names: Vec<String> = outputs.iter().map(|output| output.name.clone()).collect();
        let output_combo = libadwaita::ComboRow::new();
        output_combo.set_title("Output");
        output_combo.set_subtitle("HDR-capable outputs reported by niri.");
        let output_model =
            gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
        output_combo.set_model(Some(&output_model));

        let modes = [
            "auto".to_owned(),
            "hybrid".to_owned(),
            "on".to_owned(),
            "off".to_owned(),
        ];
        let mode_combo = libadwaita::ComboRow::new();
        mode_combo.set_title("Mode");
        mode_combo.set_subtitle(
            "auto follows fullscreen HDR, hybrid follows any visible HDR window, on forces HDR, off disables it.",
        );
        let mode_model =
            gtk::StringList::new(&modes.iter().map(String::as_str).collect::<Vec<_>>());
        mode_combo.set_model(Some(&mode_model));

        let brightness = gtk::SpinButton::with_range(50.0, 1000.0, 10.0);
        brightness.set_digits(0);
        brightness.set_valign(gtk::Align::Center);
        if let Some(first) = outputs.first() {
            brightness.set_value(first.reference_luminance.unwrap_or(203.0));
        }

        let outputs = Rc::new(outputs);
        {
            let outputs = outputs.clone();
            let mode_combo = mode_combo.clone();
            let brightness = brightness.clone();
            output_combo.connect_selected_notify(move |combo| {
                let Some(output) = outputs.get(combo.selected() as usize) else {
                    return;
                };
                mode_combo.set_selected(match output.mode.as_str() {
                    "hybrid" => 1,
                    "on" => 2,
                    "off" => 3,
                    _ => 0,
                });
                brightness.set_value(output.reference_luminance.unwrap_or(203.0));
            });
        }
        if let Some(first) = outputs.first() {
            mode_combo.set_selected(match first.mode.as_str() {
                "hybrid" => 1,
                "on" => 2,
                "off" => 3,
                _ => 0,
            });
        }

        let apply = libadwaita::ActionRow::new();
        apply.set_title("Apply runtime HDR mode");
        apply.set_subtitle(
            "Changes the live output only; use the permanent group below for config.kdl.",
        );
        let button = gtk::Button::with_label("Apply HDR");
        button.add_css_class("suggested-action");
        button.set_valign(gtk::Align::Center);
        {
            let app = app.clone();
            let outputs = outputs.clone();
            let output_combo = output_combo.clone();
            let mode_combo = mode_combo.clone();
            button.connect_clicked(move |_| {
                let Some(output) = outputs.get(output_combo.selected() as usize) else {
                    return;
                };
                let mode = match mode_combo.selected() {
                    1 => "hybrid",
                    2 => "on",
                    3 => "off",
                    _ => "auto",
                };
                match integrations::display_hdr_set(app.runner.as_ref(), &output.name, mode) {
                    Ok(()) => app.toast(format!("HDR {mode} applied to {}", output.name)),
                    Err(err) => app.report("HDR failed", &err.to_string()),
                }
            });
        }
        apply.add_suffix(&button);

        let brightness_row = libadwaita::ActionRow::new();
        brightness_row.set_title("Software HDR brightness");
        brightness_row.set_subtitle(
            "SDR reference luminance; scales SDR and HDR in composition without monitor DDC.",
        );
        let brightness_widget = brightness.clone();
        {
            let app = app.clone();
            let outputs = outputs.clone();
            let output_combo = output_combo.clone();
            let mode_combo = mode_combo.clone();
            let brightness = brightness.clone();
            let apply_button = gtk::Button::with_label("Apply");
            apply_button.set_valign(gtk::Align::Center);
            apply_button.connect_clicked(move |_| {
                let Some(output) = outputs.get(output_combo.selected() as usize) else {
                    return;
                };
                let mode = match mode_combo.selected() {
                    1 => "hybrid",
                    2 => "on",
                    3 => "off",
                    _ => "auto",
                };
                let nits = brightness.value();
                match integrations::display_hdr_reference_set(
                    app.runner.as_ref(),
                    &output.name,
                    mode,
                    nits,
                ) {
                    Ok(()) => app.toast(format!("{}: reference luminance {nits:.0}", output.name)),
                    Err(err) => app.report("HDR brightness failed", &err.to_string()),
                }
            });
            brightness_row.add_suffix(&brightness_widget);
            brightness_row.add_suffix(&apply_button);
        }

        runtime.add(&output_combo);
        runtime.add(&mode_combo);
        runtime.add(&apply);
        runtime.add(&brightness_row);

        {
            let app = app.clone();
            runtime.add(&widgets::button_row(
                "Refresh HDR outputs",
                "Re-read the connected outputs from the compositor.",
                "Refresh",
                false,
                move || {
                    let app = app.clone();
                    app.rebuild_deferred();
                },
            ));
        }
        {
            let app = app.clone();
            let outputs = outputs.clone();
            let output_combo = output_combo.clone();
            runtime.add(&widgets::button_row(
                "Disable HDR on the selected output",
                "Switch this output back to SDR for the current session.",
                "Disable HDR",
                false,
                move || {
                    let Some(output) = outputs.get(output_combo.selected() as usize) else {
                        return;
                    };
                    match integrations::display_hdr_set(app.runner.as_ref(), &output.name, "off") {
                        Ok(()) => app.toast(format!("HDR disabled on {}", output.name)),
                        Err(err) => app.report("Disable HDR failed", &err.to_string()),
                    }
                },
            ));
        }
    }

    let permanent = widgets::group(
        "HDR (saved configuration)",
        Some("Saved to the file that defines the output; press Save to apply it."),
    );
    let text = app.config_text();
    let mut count = 0;
    for spec in loom_settings::catalog_for(&text) {
        if !(spec.path.ends_with(".hdr.mode")
            || spec.path.ends_with(".hdr.reference-luminance")
            || spec.path.ends_with(".hdr.peak-luminance"))
        {
            continue;
        }
        if !matches!(
            spec.kind,
            Kind::Choice(_) | Kind::Int { .. } | Kind::Float { .. }
        ) {
            continue;
        }
        let value = app.value(&spec.path);
        let row = settings::build_row(spec, value.as_deref());
        permanent.add(&row.widget);
        app.rows.borrow_mut().push(row);
        count += 1;
    }
    if count == 0 {
        permanent.add(&widgets::info_row(
            "No output blocks in the configuration",
            "Add an output block in Advanced before editing HDR settings.",
        ));
    }
    (runtime, permanent)
}

/// Per-application Auto HDR rules written by `loomctl auto-hdr-pick`.
///
/// The CLI owns the JSON state and the generated KDL include; this section only
/// lists the rules and removes one through it.
fn auto_hdr_group(app: &Rc<App>) -> libadwaita::PreferencesGroup {
    let group = widgets::group(
        "Auto HDR (per application)",
        Some(
            "Per-app rules generated by `loomctl auto-hdr-pick`. Removing one rewrites its JSON state and the `cfg/auto-hdr.kdl` include, then reloads the compositor config.",
        ),
    );
    let rules = match integrations::auto_hdr_rules() {
        Ok(rules) => rules,
        Err(err) => {
            group.add(&app.error_row("Auto HDR rules unavailable", &err.to_string()));
            return group;
        }
    };
    if rules.is_empty() {
        group.add(&widgets::info_row(
            "No Auto HDR apps",
            "Run `loomctl auto-hdr-pick` on a window to add one.",
        ));
        return group;
    }
    for rule in rules {
        let subtitle = match rule.reference {
            Some(reference) => format!("Reference luminance {reference:.1} nits"),
            None => "No reference luminance stored".to_owned(),
        };
        let app = app.clone();
        let app_id = rule.app_id.clone();
        group.add(&widgets::button_row(
            &rule.app_id,
            &subtitle,
            "Remove",
            false,
            move || {
                let app_for_confirm = app.clone();
                let app = app.clone();
                let app_id = app_id.clone();
                app_for_confirm.confirm(
                    "Remove this Auto HDR rule?",
                    &format!(
                        "`{app_id}` is removed from the Auto HDR state and the generated rule file is rewritten."
                    ),
                    "Remove",
                    move || match integrations::auto_hdr_remove(app.runner.as_ref(), &app_id) {
                        Ok(()) => {
                            app.toast(format!("Removed Auto HDR for {app_id}"));
                            let app = app.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app.report("Remove Auto HDR failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    group
}
