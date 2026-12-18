//! Compositor: the full niri catalog, grouped and searchable.

use std::collections::BTreeMap;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::{
    Bind, RuleKind, RuleSpec, StickyOrderEntry, StickyStripKind, add_rule, add_startup,
    add_sticky_order_entry, binds, environment, move_sticky_order_entry, remove_bind, remove_rule,
    remove_startup, remove_sticky_order_entry, rules, set_bind, spawn_at_startup,
    sticky_order_entries,
};

use crate::gui::{App, settings, widgets};

fn group_title(section: &str) -> &'static str {
    if section == "Layout" || section.starts_with("Layout /") || section == "Outputs / Layout" {
        return "Layout";
    }
    if section.starts_with("Input") {
        return "Input";
    }
    if section == "Outputs" || section.starts_with("Outputs /") {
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

#[cfg(test)]
mod tests {
    use super::group_title;

    #[test]
    fn output_subsections_stay_under_outputs() {
        assert_eq!(group_title("Outputs"), "Outputs");
        assert_eq!(group_title("Outputs / Hot corners"), "Outputs");
        assert_eq!(group_title("Outputs / Shader"), "Outputs");
        // Layout overrides are layout, not output, rows.
        assert_eq!(group_title("Outputs / Layout"), "Layout");
    }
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

    // One page per catalog group, like the Wallpaper page. Every group gets a
    // page even when the config has no rows for it, so the tabs stay stable.
    let layout_page = widgets::preferences_page();
    let layout_index = Rc::new(settings::SearchIndex::new());
    let input_page = widgets::preferences_page();
    let input_index = Rc::new(settings::SearchIndex::new());
    let outputs_page = widgets::preferences_page();
    let outputs_index = Rc::new(settings::SearchIndex::new());
    let animations_page = widgets::preferences_page();
    let animations_index = Rc::new(settings::SearchIndex::new());
    let misc_page = widgets::preferences_page();
    let misc_index = Rc::new(settings::SearchIndex::new());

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

    add_catalog_groups(app, &layout_page, &layout_index, &mut grouped, &["Layout"]);
    add_read_only(
        &layout_page,
        &layout_index,
        "Column widths",
        "Default and preset column widths.",
        vec![
            format!(
                "default: {}",
                app.value("layout.default-column-width")
                    .unwrap_or_else(|| "(not set)".to_owned())
            ),
            format!(
                "presets: {}",
                app.value("layout.preset-column-widths")
                    .unwrap_or_else(|| "(not set)".to_owned())
            ),
        ],
    );

    add_catalog_groups(app, &input_page, &input_index, &mut grouped, &["Input"]);
    add_binds(app, &input_page, &input_index);
    add_catalog_groups(
        app,
        &outputs_page,
        &outputs_index,
        &mut grouped,
        &["Outputs"],
    );
    add_catalog_groups(
        app,
        &animations_page,
        &animations_index,
        &mut grouped,
        &["Animations"],
    );

    // Cursor settings and everything that is not layout/input/outputs or an
    // animation share the Misc tab, together with the non-catalog editors.
    add_catalog_groups(
        app,
        &misc_page,
        &misc_index,
        &mut grouped,
        &["Cursor", "Misc"],
    );
    misc_page.add(&crate::gui::theme::group(app, &misc_index));
    add_rule_group(
        app,
        &misc_page,
        &misc_index,
        RuleKind::Window,
        "Window rules",
        "Window matching rules. Add a rule below; later rules win.",
    );
    add_rule_group(
        app,
        &misc_page,
        &misc_index,
        RuleKind::Layer,
        "Layer rules",
        "Layer-shell matching rules. Add a rule below; later rules win.",
    );
    add_sticky_order_group(
        app,
        &misc_page,
        &misc_index,
        StickyStripKind::Overview,
        "Sticky strip order (overview)",
        "Custom-order match entries for the overview strip. Earlier entries win; reorder or remove them here.",
    );
    add_sticky_order_group(
        app,
        &misc_page,
        &misc_index,
        StickyStripKind::GridOverview,
        "Sticky strip order (grid overview)",
        "Custom-order match entries for the grid overview strip. Earlier entries win; reorder or remove them here.",
    );

    add_startup_group(app, &misc_page, &misc_index);
    let env = app
        .config
        .borrow()
        .files
        .iter()
        .fold(BTreeMap::new(), |mut merged, file| {
            merged.extend(environment(&file.text));
            merged
        });
    add_read_only(
        &misc_page,
        &misc_index,
        &format!("Environment ({})", env.len()),
        "Environment variables passed to niri and spawned apps.",
        env.into_iter()
            .map(|(name, value)| match value {
                Some(value) => format!("{name} = {value}"),
                None => format!("{name} (unset)"),
            })
            .collect(),
    );
    let file_group = widgets::group(
        "Files",
        Some("Pick a file to inspect. Settings save to the file that defines them."),
    );
    file_group.add(&app.view_file_selector("View file"));
    misc_page.add(&file_group);
    misc_page.add(&app.config_viewer());
    add_spec_group(
        app,
        &misc_page,
        &misc_index,
        "Legacy switches",
        Some("Older alternatives to the enabled switches. Set only one of each pair."),
        legacy,
    );

    let (tabs, stack) = widgets::tabs_with_stack(vec![
        (
            "layout",
            "Layout",
            "preferences-desktop-display-symbolic",
            layout_page.upcast(),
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
        (
            "animations",
            "Animations",
            "media-playlist-shuffle-symbolic",
            animations_page.upcast(),
        ),
        (
            "misc",
            "Misc",
            "applications-engineering-symbolic",
            misc_page.upcast(),
        ),
    ]);
    root.append(&tabs);

    {
        let indices: Vec<(&'static str, Rc<settings::SearchIndex>)> = vec![
            ("layout", layout_index.clone()),
            ("input", input_index.clone()),
            ("outputs", outputs_index.clone()),
            ("animations", animations_index.clone()),
            ("misc", misc_index.clone()),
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
    grouped: &mut BTreeMap<&'static str, Vec<loom_settings::OwnedSetting>>,
    order: &[&'static str],
) {
    for title in order {
        let Some(specs) = grouped.remove(title) else {
            continue;
        };
        add_spec_group(app, page, index, title, group_description(title), specs);
    }
}

fn add_spec_group(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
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
        let value = app.value(&spec.path);
        let row = settings::build_row(spec, value.as_deref());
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

fn config_snapshot(app: &Rc<App>) -> Vec<(std::path::PathBuf, String)> {
    app.config
        .borrow()
        .files
        .iter()
        .map(|file| (file.path.clone(), file.text.clone()))
        .collect()
}

fn file_label(app: &Rc<App>, path: &std::path::Path) -> String {
    let root = app
        .root
        .parent()
        .unwrap_or_else(|| std::path::Path::new("/"));
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn add_rule_group(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    kind: RuleKind,
    title: &str,
    description: &str,
) {
    let files = config_snapshot(app);
    let multi = files.len() > 1;
    let mut entries = Vec::new();
    for (path, text) in &files {
        for (position, rule) in rules(text, kind).into_iter().enumerate() {
            entries.push((path.clone(), position, rule));
        }
    }
    let group = widgets::group(&format!("{title} ({})", entries.len()), Some(description));
    let group_index = index.group(&group);
    for (path, position, rule) in &entries {
        let row = settings::summary_row(
            &rule.summary(),
            &if multi {
                format!("in {}", file_label(app, path))
            } else {
                title.to_owned()
            },
        );
        let app_for_remove = app.clone();
        let path = path.clone();
        let position = *position;
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.connect_clicked(move |_| {
            app_for_remove.edit_file(path.clone(), "Rule removed", |text| {
                remove_rule(text, kind, position)
            });
        });
        row.add_suffix(&remove);
        index.row(group_index, &row, format!("{title} {}", rule.summary()));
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
        let marker = if kind == RuleKind::Window {
            "window-rule"
        } else {
            "layer-rule"
        };
        let add = gtk::Button::with_label("Add rule");
        add.add_css_class("suggested-action");
        add.connect_clicked(move |_| {
            let line = matches.text().to_string();
            if line.trim().is_empty() {
                app.toast("Enter a match line");
                return;
            }
            let prop = property.text().to_string();
            let properties = if prop.trim().is_empty() {
                vec![]
            } else {
                vec![prop]
            };
            let spec = if kind == RuleKind::Window {
                RuleSpec::window(vec![line], properties)
            } else {
                RuleSpec::layer(vec![line], properties)
            };
            let target = app.section_file(marker);
            app.edit_file(target, "Rule added", |text| add_rule(text, &spec));
        });
        group.add(&add);
    }
    page.add(&group);
}

fn sticky_target(app: &Rc<App>, kind: StickyStripKind) -> std::path::PathBuf {
    config_snapshot(app)
        .into_iter()
        .rev()
        .find(|(_, text)| {
            loom_settings::nodes(text)
                .iter()
                .any(|node| node.depth == 0 && node.name == kind.node_name())
        })
        .map(|(path, _)| path)
        .unwrap_or_else(|| app.root.clone())
}

fn nonempty(row: &adw::EntryRow) -> Option<String> {
    let value = row.text().trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn add_sticky_order_group(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    kind: StickyStripKind,
    title: &str,
    description: &str,
) {
    let files = config_snapshot(app);
    let multi = files.len() > 1;
    let mut entries = Vec::new();
    for (path, text) in &files {
        let found = sticky_order_entries(text, kind);
        let count = found.len();
        for (position, entry) in found.into_iter().enumerate() {
            entries.push((path.clone(), position, count, entry));
        }
    }
    let group = widgets::group(&format!("{title} ({})", entries.len()), Some(description));
    let group_index = index.group(&group);
    for (path, position, count, entry) in &entries {
        let row = settings::summary_row(
            &entry.summary(),
            &if multi {
                format!("in {}", file_label(app, path))
            } else {
                title.to_owned()
            },
        );
        let up = gtk::Button::from_icon_name("go-up-symbolic");
        up.set_valign(gtk::Align::Center);
        up.set_tooltip_text(Some("Move earlier"));
        up.set_sensitive(*position > 0);
        {
            let app = app.clone();
            let path = path.clone();
            let position = *position;
            up.connect_clicked(move |_| {
                app.edit_file(path.clone(), "Sticky order moved", |text| {
                    move_sticky_order_entry(text, kind, position, position - 1)
                });
            });
        }
        row.add_suffix(&up);

        let down = gtk::Button::from_icon_name("go-down-symbolic");
        down.set_valign(gtk::Align::Center);
        down.set_tooltip_text(Some("Move later"));
        down.set_sensitive(*position + 1 < *count);
        {
            let app = app.clone();
            let path = path.clone();
            let position = *position;
            down.connect_clicked(move |_| {
                app.edit_file(path.clone(), "Sticky order moved", |text| {
                    move_sticky_order_entry(text, kind, position, position + 1)
                });
            });
        }
        row.add_suffix(&down);

        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        {
            let app = app.clone();
            let path = path.clone();
            let position = *position;
            remove.connect_clicked(move |_| {
                app.edit_file(path.clone(), "Sticky order entry removed", |text| {
                    remove_sticky_order_entry(text, kind, position)
                });
            });
        }
        row.add_suffix(&remove);
        index.row(group_index, &row, format!("{title} {}", entry.summary()));
        group.add(&row);
    }

    let app_id = adw::EntryRow::new();
    app_id.set_title("app-id (one id or a comma-separated list)");
    app_id.set_show_apply_button(false);
    let match_title = adw::EntryRow::new();
    match_title.set_title("title regex (optional)");
    match_title.set_show_apply_button(false);
    let exclude_title = adw::EntryRow::new();
    exclude_title.set_title("exclude-title regex (optional)");
    exclude_title.set_show_apply_button(false);
    let floating = adw::EntryRow::new();
    floating.set_title("floating (true/false, empty for any)");
    floating.set_show_apply_button(false);
    let output = adw::EntryRow::new();
    output.set_title("output (optional, e.g. eDP-1)");
    output.set_show_apply_button(false);
    for row in [&app_id, &match_title, &exclude_title, &floating, &output] {
        group.add(row);
    }

    let add = gtk::Button::with_label("Add custom-order entry");
    add.add_css_class("suggested-action");
    {
        let app = app.clone();
        add.connect_clicked(move |_| {
            let floating = match floating.text().trim() {
                "" => None,
                "true" => Some(true),
                "false" => Some(false),
                _ => {
                    app.toast("floating must be true or false");
                    return;
                }
            };
            let entry = StickyOrderEntry {
                app_id: app_id.text().trim().to_owned(),
                title: nonempty(&match_title),
                exclude_title: nonempty(&exclude_title),
                floating,
                output: nonempty(&output),
            };
            if entry.properties().is_empty() {
                app.toast("Enter at least one match field");
                return;
            }
            let target = sticky_target(&app, kind);
            app.edit_file(target, "Sticky order entry added", move |text| {
                add_sticky_order_entry(text, kind, &entry)
            });
        });
    }
    group.add(&add);
    page.add(&group);
}

fn add_binds(app: &Rc<App>, page: &libadwaita::PreferencesPage, index: &Rc<settings::SearchIndex>) {
    let files = config_snapshot(app);
    let multi = files.len() > 1;
    let mut entries = Vec::new();
    for (path, text) in &files {
        for bind in binds(text) {
            entries.push((path.clone(), bind));
        }
    }
    let group = widgets::group(
        &format!("Binds ({})", entries.len()),
        Some(
            "Key bindings from every file. Add or remove actions directly; they are saved through the text-preserving patcher.",
        ),
    );
    let group_index = index.group(&group);
    for (path, bind) in &entries {
        let row = settings::summary_row(
            &bind.summary(),
            &if multi {
                format!("in {}", file_label(app, path))
            } else {
                "Binds".to_owned()
            },
        );
        let app_for_remove = app.clone();
        let path = path.clone();
        let key = bind.key.clone();
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.connect_clicked(move |_| {
            app_for_remove.edit_file(path.clone(), "Bind removed", |text| remove_bind(text, &key));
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
            let target = app.section_file("binds {");
            app.edit_file(target, "Bind added", |text| set_bind(text, &bind));
        });
        group.add(&add);
    }
    page.add(&group);
}

fn add_startup_group(
    app: &Rc<App>,
    page: &libadwaita::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
) {
    let files = config_snapshot(app);
    let multi = files.len() > 1;
    let mut entries = Vec::new();
    for (path, text) in &files {
        for (position, command) in spawn_at_startup(text).into_iter().enumerate() {
            entries.push((path.clone(), position, command));
        }
    }
    let group = widgets::group(
        &format!("Startup ({})", entries.len()),
        Some(
            "spawn-at-startup commands from every file. Add or remove them without opening the KDL file.",
        ),
    );
    let group_index = index.group(&group);
    for (path, position, command) in &entries {
        let summary = format!("spawn-at-startup {}", command.join(" "));
        let row = settings::summary_row(
            &summary,
            &if multi {
                format!("in {}", file_label(app, path))
            } else {
                "Startup".to_owned()
            },
        );
        let app_for_remove = app.clone();
        let path = path.clone();
        let position = *position;
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.connect_clicked(move |_| {
            app_for_remove.edit_file(path.clone(), "Startup command removed", |text| {
                remove_startup(text, position)
            });
        });
        row.add_suffix(&remove);
        index.row(group_index, &row, summary);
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
            let target = app.section_file("spawn-at-startup");
            app.edit_file(target, "Startup command added", |text| {
                add_startup(text, &args)
            });
        });
        group.add(&add);
    }
    page.add(&group);
}
