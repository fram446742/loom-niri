//! Compositor: the full niri catalog, grouped and searchable.

use std::collections::BTreeMap;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::{
    Bind, RuleKind, RuleSpec, add_rule, add_startup, binds, default_column_width, environment,
    preset_column_widths, remove_bind, remove_rule, remove_startup, rules, set_bind,
    spawn_at_startup,
};

use crate::gui::{App, settings, widgets};

fn group_title(section: &str) -> &'static str {
    if section == "Layout" || section.starts_with("Layout /") || section == "Outputs / Layout" {
        return "Layout";
    }
    if section.starts_with("Input") {
        return "Input";
    }
    if section == "Outputs" {
        return "Outputs";
    }
    if section == "Animations" {
        return "Animations";
    }
    if section == "Cursor" {
        return "Cursor";
    }
    "Misc"
}

fn group_description(title: &str) -> Option<&'static str> {
    match title {
        "Layout" => Some("Gaps, columns, borders, shadows and per-output layout overrides."),
        "Input" => Some("Keyboard, touchpad, mouse, touch, tablet and global input options."),
        "Outputs" => Some(
            "Output mode, scale, transform, VRR and colour settings. HDR lives on the Displays page.",
        ),
        "Animations" => Some("Animation timings and curves."),
        "Cursor" => Some("Cursor theme, size and hiding behaviour."),
        "Misc" => Some("Gestures, overview, clipboard and miscellaneous options."),
        _ => None,
    }
}

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let text = app.config_text();
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Filter settings by name, path or section"));

    // Keep the filter aligned with the preferences groups: both use an
    // AdwClamp of 600 with 12 px inner margins.
    let search_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    search_box.set_margin_start(12);
    search_box.set_margin_end(12);
    search_box.set_margin_top(6);
    search_box.set_margin_bottom(6);
    search_box.append(&search);
    let search_clamp = libadwaita::Clamp::new();
    search_clamp.set_maximum_size(600);
    search_clamp.set_child(Some(&search_box));

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&search_clamp);

    let appearance_page = widgets::preferences_page();
    let appearance_index = Rc::new(settings::SearchIndex::new());
    let input_page = widgets::preferences_page();
    let input_index = Rc::new(settings::SearchIndex::new());
    let outputs_page = widgets::preferences_page();
    let outputs_index = Rc::new(settings::SearchIndex::new());
    let rules_page = widgets::preferences_page();
    let rules_index = Rc::new(settings::SearchIndex::new());
    let advanced_page = widgets::preferences_page();
    let advanced_index = Rc::new(settings::SearchIndex::new());

    let mut grouped: BTreeMap<&'static str, Vec<loom_settings::OwnedSetting>> = BTreeMap::new();
    let mut legacy = Vec::new();
    for spec in loom_settings::catalog_for(&text) {
        // HDR is edited on the Displays page next to the runtime controls, so
        // there is exactly one row per setting.
        if spec.path.ends_with(".hdr.mode") || spec.path.ends_with(".hdr.reference-luminance") {
            continue;
        }
        // `off` duplicates the `on` switch for these blocks; keep the legacy
        // key available under Advanced instead of showing two opposite rows.
        if is_legacy_switch(&spec.path) {
            legacy.push(spec);
            continue;
        }
        grouped
            .entry(group_title(spec.section))
            .or_default()
            .push(spec);
    }

    file_hint(app, &appearance_page, &text, "appearance");
    add_catalog_groups(
        app,
        &appearance_page,
        &appearance_index,
        &text,
        &mut grouped,
        &["Layout", "Animations", "Cursor"],
    );
    add_read_only(
        &appearance_page,
        &appearance_index,
        "Column widths",
        "Default and preset column widths.",
        vec![
            format!(
                "default: {}",
                default_column_width(&text).unwrap_or_else(|| "(not set)".to_owned())
            ),
            format!(
                "presets: {}",
                if preset_column_widths(&text).is_empty() {
                    "(not set)".to_owned()
                } else {
                    preset_column_widths(&text).join(", ")
                }
            ),
        ],
    );

    file_hint(app, &input_page, &text, "input");
    add_catalog_groups(
        app,
        &input_page,
        &input_index,
        &text,
        &mut grouped,
        &["Input"],
    );
    file_hint(app, &outputs_page, &text, "outputs");
    add_catalog_groups(
        app,
        &outputs_page,
        &outputs_index,
        &text,
        &mut grouped,
        &["Outputs"],
    );

    file_hint(app, &rules_page, &text, "rules");
    add_binds(app, &rules_page, &rules_index, &text);
    add_rule_group(
        app,
        &rules_page,
        &rules_index,
        &text,
        RuleKind::Window,
        "Window rules",
        "Window matching rules. Add a rule below; later rules win.",
    );
    add_rule_group(
        app,
        &rules_page,
        &rules_index,
        &text,
        RuleKind::Layer,
        "Layer rules",
        "Layer-shell matching rules. Add a rule below; later rules win.",
    );

    add_startup_group(app, &advanced_page, &advanced_index, &text);
    add_read_only(
        &advanced_page,
        &advanced_index,
        &format!("Environment ({})", environment(&text).len()),
        "Environment variables passed to niri and spawned apps.",
        environment(&text)
            .into_iter()
            .map(|(name, value)| match value {
                Some(value) => format!("{name} = {value}"),
                None => format!("{name} (unset)"),
            })
            .collect(),
    );
    advanced_page.add(&app.config_viewer());
    add_catalog_groups(
        app,
        &advanced_page,
        &advanced_index,
        &text,
        &mut grouped,
        &["Misc"],
    );
    add_spec_group(
        app,
        &advanced_page,
        &advanced_index,
        &text,
        "Legacy switches",
        Some("Older alternatives to the enabled switches. Set only one of each pair."),
        legacy,
    );

    let file_group = widgets::group(
        "Editing file",
        Some("Settings are split across the main config and its includes; pick one."),
    );
    file_group.add(&app.config_file_selector("File"));
    file_group.add(&widgets::info_row(
        "Path",
        &app.active_path().display().to_string(),
    ));
    let file_clamp = libadwaita::Clamp::new();
    file_clamp.set_maximum_size(600);
    file_clamp.set_child(Some(&file_group));
    root.append(&file_clamp);

    let (tabs, stack) = widgets::tabs_with_stack(vec![
        (
            "appearance",
            "Appearance",
            "applications-graphics-symbolic",
            appearance_page.upcast(),
        ),
        (
            "input",
            "Input",
            "input-keyboard-symbolic",
            input_page.upcast(),
        ),
        (
            "outputs",
            "Outputs",
            "video-display-symbolic",
            outputs_page.upcast(),
        ),
        ("rules", "Rules", "view-list-symbolic", rules_page.upcast()),
        (
            "advanced",
            "Advanced",
            "applications-engineering-symbolic",
            advanced_page.upcast(),
        ),
    ]);
    root.append(&tabs);

    {
        let indices: Vec<(&'static str, Rc<settings::SearchIndex>)> = vec![
            ("appearance", appearance_index.clone()),
            ("input", input_index.clone()),
            ("outputs", outputs_index.clone()),
            ("rules", rules_index.clone()),
            ("advanced", advanced_index.clone()),
        ];
        let stack = stack.clone();
        search.connect_search_changed(move |search| {
            let query = search.text();
            let mut target = None;
            for (name, index) in &indices {
                let matches = index.apply(&query);
                if target.is_none() && !query.trim().is_empty() && matches > 0 {
                    target = Some(*name);
                }
            }
            if let Some(name) = target {
                stack.set_visible_child_name(name);
            }
        });
    }

    root.upcast()
}

/// Adds a one-click hint when this tab's settings live in another include.
fn file_hint(app: &Rc<App>, page: &libadwaita::PreferencesPage, text: &str, tab: &str) {
    let Some(marker) = section_marker(tab) else {
        return;
    };
    if text.contains(marker) {
        return;
    }
    let target = app.config_files.iter().find(|file| {
        std::fs::read_to_string(file)
            .map(|body| body.contains(marker))
            .unwrap_or(false)
    });
    let Some(target) = target else {
        return;
    };
    let root = app
        .config_files
        .first()
        .and_then(|path| path.parent())
        .unwrap_or_else(|| std::path::Path::new("/"))
        .to_path_buf();
    let label = target
        .strip_prefix(&root)
        .unwrap_or(target)
        .display()
        .to_string();
    let target = target.clone();
    let app = app.clone();
    let group = widgets::group("Settings are in another file", None);
    group.add(&widgets::action_row(
        &format!("Open {label}"),
        "Switch to the include that owns these settings.",
        "document-open-symbolic",
        move || app.set_active_path(target.clone()),
    ));
    page.add(&group);
}

/// Which config construct belongs to a compositor tab.
fn section_marker(tab: &str) -> Option<&'static str> {
    match tab {
        "appearance" => Some("layout {"),
        "input" => Some("input {"),
        "outputs" => Some("output \""),
        "rules" => Some("binds {"),
        _ => None,
    }
}

fn is_legacy_switch(path: &str) -> bool {
    matches!(
        path,
        "layout.focus-ring.off"
            | "layout.border.off"
            | "layout.shadow.off"
            | "layout.insert-hint.off"
    )
}

fn add_catalog_groups(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    text: &str,
    grouped: &mut BTreeMap<&'static str, Vec<loom_settings::OwnedSetting>>,
    order: &[&'static str],
) {
    for title in order {
        let Some(specs) = grouped.remove(title) else {
            continue;
        };
        add_spec_group(
            app,
            page,
            index,
            text,
            title,
            group_description(title),
            specs,
        );
    }
}

fn add_spec_group(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    text: &str,
    title: &str,
    description: Option<&str>,
    specs: Vec<loom_settings::OwnedSetting>,
) {
    if specs.is_empty() {
        return;
    }
    let group = widgets::group(title, description);
    let group_index = index.group(&group);
    for spec in specs {
        let haystack = format!(
            "{} {} {} {}",
            spec.label, spec.path, spec.help, spec.section
        );
        let row = settings::build_row(spec, text);
        group.add(&row.widget);
        index.row(group_index, &row.widget, haystack);
        app.rows.borrow_mut().push(row);
    }
    page.add(&group);
}

fn add_read_only(
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    title: &str,
    description: &str,
    lines: Vec<String>,
) {
    if lines.is_empty() {
        return;
    }
    let group = widgets::group(title, Some(description));
    let group_index = index.group(&group);
    for line in lines {
        let row = settings::summary_row(&line, title);
        group.add(&row);
        index.row(group_index, &row, format!("{line} {title}"));
    }
    page.add(&group);
}

fn add_rule_group(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    text: &str,
    kind: RuleKind,
    title: &str,
    description: &str,
) {
    let entries = rules(text, kind);
    let group = widgets::group(&format!("{title} ({})", entries.len()), Some(description));
    let group_index = index.group(&group);
    for (position, rule) in entries.iter().enumerate() {
        let row = settings::summary_row(&format!("#{position}: {}", rule.summary()), title);
        let app = app.clone();
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.connect_clicked(move |_| {
            let patched = remove_rule(&app.config_text(), kind, position);
            match patched {
                Ok(patched) => app.commit_text(patched, "Rule removed"),
                Err(err) => app.report("Cannot remove rule", &err.to_string()),
            }
        });
        row.add_suffix(&remove);
        index.row(group_index, &row, format!("{title} {position}"));
        group.add(&row);
    }

    let matches = adw::EntryRow::new();
    matches.set_title("match (e.g. app-id=\"foot\")");
    matches.set_show_apply_button(false);
    let property = adw::EntryRow::new();
    property.set_title("property (e.g. open-on-output \"DP-1\")");
    property.set_show_apply_button(false);
    group.add(&matches);
    group.add(&property);
    {
        let app = app.clone();
        let matches = matches.clone();
        let property = property.clone();
        let add = gtk::Button::with_label("Add rule");
        add.add_css_class("suggested-action");
        add.connect_clicked(move |_| {
            let line = matches.text().to_string();
            if line.trim().is_empty() {
                app.toast("Enter a match line");
                return;
            }
            let prop = property.text().to_string();
            let spec = if kind == RuleKind::Window {
                RuleSpec::window(
                    vec![line],
                    if prop.trim().is_empty() {
                        vec![]
                    } else {
                        vec![prop]
                    },
                )
            } else {
                RuleSpec::layer(
                    vec![line],
                    if prop.trim().is_empty() {
                        vec![]
                    } else {
                        vec![prop]
                    },
                )
            };
            match add_rule(&app.config_text(), &spec) {
                Ok(patched) => app.commit_text(patched, "Rule added"),
                Err(err) => app.report("Cannot add rule", &err.to_string()),
            }
        });
        group.add(&add);
    }
    page.add(&group);
}

fn add_binds(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    text: &str,
) {
    let entries = binds(text);
    let group = widgets::group(
        &format!("Binds ({})", entries.len()),
        Some(
            "Key bindings. Add or remove actions directly; they are saved through the text-preserving patcher.",
        ),
    );
    let group_index = index.group(&group);
    for bind in &entries {
        let row = settings::summary_row(&bind.summary(), "Binds");
        let app = app.clone();
        let key = bind.key.clone();
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.connect_clicked(move |_| match remove_bind(&app.config_text(), &key) {
            Ok(patched) => app.commit_text(patched, "Bind removed"),
            Err(err) => app.report("Cannot remove bind", &err.to_string()),
        });
        row.add_suffix(&remove);
        index.row(group_index, &row, bind.summary());
        group.add(&row);
    }
    let key = adw::EntryRow::new();
    key.set_title("Key (e.g. Mod+Return)");
    key.set_show_apply_button(false);
    let action = adw::EntryRow::new();
    action.set_title("Action (e.g. spawn \"foot\")");
    action.set_show_apply_button(false);
    group.add(&key);
    group.add(&action);
    {
        let app = app.clone();
        let add = gtk::Button::with_label("Add bind");
        add.add_css_class("suggested-action");
        add.connect_clicked(move |_| {
            let key_text = key.text().to_string();
            let action_text = action.text().to_string();
            if key_text.trim().is_empty() || action_text.trim().is_empty() {
                app.toast("Enter a key and an action");
                return;
            }
            let bind = Bind::new(key_text, vec![action_text]);
            match set_bind(&app.config_text(), &bind) {
                Ok(patched) => app.commit_text(patched, "Bind added"),
                Err(err) => app.report("Cannot add bind", &err.to_string()),
            }
        });
        group.add(&add);
    }
    page.add(&group);
}

fn add_startup_group(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    text: &str,
) {
    let entries = spawn_at_startup(text);
    let group = widgets::group(
        &format!("Startup ({})", entries.len()),
        Some("spawn-at-startup commands. Add or remove them without opening the KDL file."),
    );
    let group_index = index.group(&group);
    for (position, command) in entries.iter().enumerate() {
        let row = settings::summary_row(
            &format!("spawn-at-startup {}", command.join(" ")),
            "Startup",
        );
        let app = app.clone();
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.connect_clicked(
            move |_| match remove_startup(&app.config_text(), position) {
                Ok(patched) => app.commit_text(patched, "Startup command removed"),
                Err(err) => app.report("Cannot remove startup command", &err.to_string()),
            },
        );
        row.add_suffix(&remove);
        index.row(
            group_index,
            &row,
            format!("spawn-at-startup {}", command.join(" ")),
        );
        group.add(&row);
    }
    let command = adw::EntryRow::new();
    command.set_title("Command (e.g. waybar)");
    command.set_show_apply_button(false);
    group.add(&command);
    {
        let app = app.clone();
        let add = gtk::Button::with_label("Add startup");
        add.add_css_class("suggested-action");
        add.connect_clicked(move |_| {
            let text = command.text().to_string();
            if text.trim().is_empty() {
                app.toast("Enter a command");
                return;
            }
            let args = text
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            match add_startup(&app.config_text(), &args) {
                Ok(patched) => app.commit_text(patched, "Startup command added"),
                Err(err) => app.report("Cannot add startup command", &err.to_string()),
            }
        });
        group.add(&add);
    }
    page.add(&group);
}
