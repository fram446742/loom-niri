//! Shaders: global, region, decoration, per-output and preset shader settings.
//!
//! The page is catalog-driven like the Compositor page: every row is an
//! `OwnedSetting` from `loom_settings::catalog_for`, and edits go through the
//! shared Preview/Save path (the header buttons) because the page registers
//! its rows on `App::rows`. Named preset blocks additionally get add/remove
//! actions backed by the text-preserving patcher.

use std::collections::BTreeMap;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::catalog::{duplicate_preset_names, preset_names};
use loom_settings::nodes::{add_shader_preset, remove_shader_preset};
use loom_settings::{OwnedSetting, catalog_for};

use crate::gui::{App, settings, widgets};

/// One catalog section shown on this page.
struct ShaderGroup {
    /// The `section` string produced by the catalog.
    section: &'static str,
    /// The group title (the section name, except for the per-output rows).
    title: &'static str,
    description: &'static str,
}

/// Display order of the shader groups.
const GROUPS: &[ShaderGroup] = &[
    ShaderGroup {
        section: "Global shader",
        title: "Global shader",
        description: "A shader over the whole output.",
    },
    ShaderGroup {
        section: "Region shader",
        title: "Region shader",
        description: "A shader limited to a rectangle of an output.",
    },
    ShaderGroup {
        section: "Decoration shader",
        title: "Decoration shader",
        description: "Shader effects for focus rings and borders.",
    },
    ShaderGroup {
        section: "Outputs / Shader",
        title: "Output shaders",
        description: "Per-output shader overrides.",
    },
    ShaderGroup {
        section: "Window shader presets",
        title: "Window shader presets",
        description: "Named presets referenced by window rules.",
    },
    ShaderGroup {
        section: "Output shader presets",
        title: "Output shader presets",
        description: "Named presets referenced by outputs.",
    },
];

fn group_for(section: &str) -> Option<&'static ShaderGroup> {
    GROUPS.iter().find(|group| group.section == section)
}

/// The internal tab that owns a shader section. The tab titles are the section
/// prefixes; both preset sections and the preset editors share Presets.
fn tab_for(section: &str) -> &'static str {
    match section {
        "Global shader" => "global",
        "Region shader" => "region",
        "Decoration shader" => "decoration",
        "Outputs / Shader" => "outputs",
        _ => "presets",
    }
}

/// The parent blocks that hold `preset "<name>"` children.
const PRESET_PARENTS: &[&str] = &["window-shaders", "output-shaders"];

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let text = app.config_text();
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Filter shader settings by name, path or section"));

    // Keep the filter aligned with the preferences groups: both use an
    // AdwClamp of 600 with 12 px inner margins.
    let search_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    search_box.set_margin_start(12);
    search_box.set_margin_end(12);
    search_box.set_margin_top(6);
    search_box.set_margin_bottom(6);
    search_box.append(&search);
    let search_clamp = adw::Clamp::new();
    search_clamp.set_maximum_size(600);
    search_clamp.set_child(Some(&search_box));

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&search_clamp);

    // One page per tab, like the Wallpaper page. Every tab exists even when
    // the config has no rows for it, so the switcher stays stable.
    let global_page = widgets::preferences_page();
    let global_index = Rc::new(settings::SearchIndex::new());
    let region_page = widgets::preferences_page();
    let region_index = Rc::new(settings::SearchIndex::new());
    let decoration_page = widgets::preferences_page();
    let decoration_index = Rc::new(settings::SearchIndex::new());
    let outputs_page = widgets::preferences_page();
    let outputs_index = Rc::new(settings::SearchIndex::new());
    let presets_page = widgets::preferences_page();
    let presets_index = Rc::new(settings::SearchIndex::new());

    let mut grouped: BTreeMap<&'static str, Vec<OwnedSetting>> = BTreeMap::new();
    for spec in catalog_for(&text) {
        if let Some(group) = group_for(spec.section) {
            grouped.entry(group.section).or_default().push(spec);
        }
    }
    for group in GROUPS {
        let Some(specs) = grouped.remove(group.section) else {
            continue;
        };
        let (page, index) = match tab_for(group.section) {
            "global" => (&global_page, &global_index),
            "region" => (&region_page, &region_index),
            "decoration" => (&decoration_page, &decoration_index),
            "outputs" => (&outputs_page, &outputs_index),
            _ => (&presets_page, &presets_index),
        };
        add_spec_group(
            app,
            page,
            index,
            group.title,
            Some(group.description),
            specs,
        );
    }

    add_preset_group(app, &presets_page, &presets_index);
    add_builtin_preset_group(app, &presets_page, &presets_index);

    let (tabs, stack) = widgets::tabs_with_stack(vec![
        (
            "global",
            "Global",
            "applications-graphics-symbolic",
            global_page.upcast(),
        ),
        (
            "region",
            "Region",
            "edit-select-all-symbolic",
            region_page.upcast(),
        ),
        (
            "decoration",
            "Decoration",
            "preferences-desktop-theme-symbolic",
            decoration_page.upcast(),
        ),
        (
            "outputs",
            "Outputs",
            "video-display-symbolic",
            outputs_page.upcast(),
        ),
        (
            "presets",
            "Presets",
            "bookmark-new-symbolic",
            presets_page.upcast(),
        ),
    ]);
    root.append(&tabs);

    {
        let indices: Vec<(&'static str, Rc<settings::SearchIndex>)> = vec![
            ("global", global_index.clone()),
            ("region", region_index.clone()),
            ("decoration", decoration_index.clone()),
            ("outputs", outputs_index.clone()),
            ("presets", presets_index.clone()),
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

/// Adds one preferences group with a catalog row per setting.
fn add_spec_group(
    app: &Rc<App>,
    page: &adw::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    title: &str,
    description: Option<&str>,
    specs: Vec<OwnedSetting>,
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

/// The config files and their text, root first.
fn config_snapshot(app: &Rc<App>) -> Vec<(std::path::PathBuf, String)> {
    app.config
        .borrow()
        .files
        .iter()
        .map(|file| (file.path.clone(), file.text.clone()))
        .collect()
}

/// A path relative to the include tree root, for row subtitles.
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

/// Whether `(parent, name)` is already listed as a duplicate.
fn contains_pair(pairs: &[(&'static str, String)], parent: &str, name: &str) -> bool {
    pairs
        .iter()
        .any(|(other_parent, other_name)| *other_parent == parent && other_name == name)
}

/// Lists existing preset blocks with Remove buttons and offers to create one.
fn add_preset_group(app: &Rc<App>, page: &adw::PreferencesPage, index: &Rc<settings::SearchIndex>) {
    let group = widgets::group(
        "Preset blocks",
        Some(
            "Add or remove the named preset blocks edited above. Fields inside a preset \
             are saved with the header Preview/Save buttons.",
        ),
    );
    let group_index = index.group(&group);

    // The catalog lists presets from the merged config, but a removal must
    // target the exact file that owns the preset: the same parent block can
    // exist in several files, and `section_file` would pick the last one.
    let files = config_snapshot(app);
    let multi = files.len() > 1;
    let mut entries = Vec::new();
    let mut duplicates: Vec<(&'static str, String)> = Vec::new();
    for (path, text) in &files {
        for parent in PRESET_PARENTS {
            let repeated = duplicate_preset_names(text, parent).unwrap_or_default();
            for name in preset_names(text, parent).unwrap_or_default() {
                if repeated.contains(&name) && !contains_pair(&duplicates, parent, &name) {
                    duplicates.push((*parent, name.clone()));
                }
                entries.push((path.clone(), *parent, name));
            }
        }
    }
    // `preset_names` already dedupes within one file, so a pair that appears
    // in more than one entry is declared by more than one file. The merged
    // config then holds two blocks with the same name and niri resolves the
    // first, exactly like a within-file duplicate.
    for (index, (_, parent, name)) in entries.iter().enumerate() {
        let cross_file = entries[..index]
            .iter()
            .any(|(_, other_parent, other_name)| other_parent == parent && other_name == name);
        if cross_file && !contains_pair(&duplicates, parent, name) {
            duplicates.push((*parent, name.clone()));
        }
    }
    for (parent, name) in &duplicates {
        let owners: Vec<String> = entries
            .iter()
            .filter(|(_, entry_parent, entry_name)| entry_parent == parent && entry_name == name)
            .map(|(path, _, _)| file_label(app, path))
            .collect();
        let row = settings::summary_row(
            &format!("Duplicate preset \"{name}\""),
            &format!(
                "{parent} defines preset \"{name}\" more than once (in {}); niri uses the first \
                 block. Edit the blocks by hand.",
                owners.join(", ")
            ),
        );
        index.row(
            group_index,
            &row,
            format!("{parent} preset {name} duplicate"),
        );
        group.add(&row);
    }
    for (path, parent, name) in entries {
        let duplicate = contains_pair(&duplicates, parent, &name);
        let subtitle = if duplicate {
            format!(
                "Duplicate name: niri uses the first block, so this row cannot be edited{}",
                if multi {
                    format!(" (in {})", file_label(app, &path))
                } else {
                    String::new()
                }
            )
        } else if multi {
            format!("In {}", file_label(app, &path))
        } else {
            "Remove this preset block".to_owned()
        };
        let row = settings::summary_row(&format!("{parent} preset \"{name}\""), &subtitle);
        let app_for_remove = app.clone();
        let path_for_remove = path.clone();
        let parent_for_remove = parent.to_owned();
        let name_for_remove = name.clone();
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.set_sensitive(!duplicate);
        if duplicate {
            remove.set_tooltip_text(Some(
                "Resolve the duplicate preset blocks by hand before removing one",
            ));
        }
        remove.connect_clicked(move |_| {
            let path = path_for_remove.clone();
            let parent = parent_for_remove.clone();
            let name = name_for_remove.clone();
            app_for_remove.edit_file(path.clone(), "Preset removed", move |text| {
                let patched = remove_shader_preset(text, &parent, &name)?;
                if patched == text {
                    return Err(loom_settings::PatchError::Syntax(format!(
                        "preset \"{name}\" is no longer in {}",
                        path.display()
                    )));
                }
                Ok(patched)
            });
        });
        row.add_suffix(&remove);
        index.row(group_index, &row, format!("{parent} preset {name} remove"));
        group.add(&row);
    }

    let name_row = adw::EntryRow::new();
    name_row.set_title("New preset name");
    name_row.set_show_apply_button(false);
    let parent_row = adw::ComboRow::new();
    parent_row.set_title("Preset parent");
    let model = gtk::StringList::new(PRESET_PARENTS);
    parent_row.set_model(Some(&model));
    parent_row.set_selected(0);
    group.add(&name_row);
    group.add(&parent_row);
    {
        let app = app.clone();
        let name_row = name_row.clone();
        let parent_row = parent_row.clone();
        let add = gtk::Button::with_label("Add preset");
        add.add_css_class("suggested-action");
        add.connect_clicked(move |_| {
            let name = name_row.text().trim().to_owned();
            if name.is_empty() {
                app.toast("Enter a preset name");
                return;
            }
            let parent = PRESET_PARENTS
                .get(parent_row.selected() as usize)
                .copied()
                .unwrap_or(PRESET_PARENTS[0]);
            if preset_names(&app.config_text(), parent)
                .unwrap_or_default()
                .contains(&name)
            {
                app.toast(format!("Preset \"{name}\" already exists"));
                return;
            }
            let target = app.section_file(parent);
            app.edit_file(target, "Preset added", |text| {
                add_shader_preset(text, parent, &name)
            });
        });
        group.add(&add);
    }
    page.add(&group);
}

/// Lists niri's built-in colour-filter presets as read-only rows. Each row can
/// copy the preset reference into `output-shaders` as a new editable preset, so
/// a user can start from a built-in without writing GLSL.
fn add_builtin_preset_group(
    app: &Rc<App>,
    page: &adw::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
) {
    let group = widgets::group(
        "Built-in presets",
        Some(
            "Colour filters shipped with niri. Copy one into output-shaders to \
             reference it from an editable preset.",
        ),
    );
    let group_index = index.group(&group);
    for name in niri_config::shader_presets::BUILTIN_PRESET_NAMES {
        let subtitle = match name {
            "saturation" => "Built-in colour filter; takes an amount property.",
            "temperature" => "Built-in colour filter; takes a kelvin property.",
            _ => "Built-in colour filter.",
        };
        let row = settings::summary_row(name, subtitle);
        let copy = gtk::Button::with_label("Copy to config");
        copy.set_valign(gtk::Align::Center);
        {
            let app = app.clone();
            copy.connect_clicked(move |_| {
                let copy_name = format!("{name}-copy");
                if preset_names(&app.config_text(), "output-shaders")
                    .unwrap_or_default()
                    .contains(&copy_name)
                {
                    app.toast(format!("Preset \"{copy_name}\" already exists"));
                    return;
                }
                let target = app.section_file("output-shaders");
                app.edit_file(target, "Built-in preset copied", move |text| {
                    loom_settings::nodes::copy_builtin_preset(text, "output-shaders", name)
                });
            });
        }
        row.add_suffix(&copy);
        index.row(group_index, &row, format!("built-in preset {name} copy"));
        group.add(&row);
    }
    page.add(&group);
}
