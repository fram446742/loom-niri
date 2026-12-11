//! Workspaces: per-workspace settings and the runtime workspace list.
//!
//! The page follows the Compositor and Shaders pages: every named
//! `workspace "<name>"` row is an `OwnedSetting` from
//! `loom_settings::catalog_for`, edited through the shared Preview/Save path.
//! Workspace blocks additionally get add/remove actions backed by the
//! text-preserving patcher, and the compositor's live workspace list is shown
//! read-only so the user can see which workspace they are editing.

use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::catalog::workspace_names;
use loom_settings::integrations::{self, WorkspaceSummary};
use loom_settings::nodes::{add_workspace, remove_workspace};
use loom_settings::{OwnedSetting, catalog_for};

use crate::gui::{App, settings, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let text = app.config_text();
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Filter workspace settings by name or setting"));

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

    // Like the Wallpaper page: the editable workspace settings and the live
    // workspace list are separate tabs in one view stack.
    let appearance_page = widgets::preferences_page();
    let appearance_index = Rc::new(settings::SearchIndex::new());
    let bindings_page = widgets::preferences_page();
    let bindings_index = Rc::new(settings::SearchIndex::new());

    add_catalog_group(app, &appearance_page, &appearance_index, &text);
    add_workspace_blocks(app, &appearance_page, &appearance_index);
    add_runtime_group(app, &bindings_page, &bindings_index);

    let (tabs, stack) = widgets::tabs_with_stack(vec![
        (
            "appearance",
            "Appearance",
            "view-grid-symbolic",
            appearance_page.upcast(),
        ),
        (
            "bindings",
            "Bindings",
            "view-restore-symbolic",
            bindings_page.upcast(),
        ),
    ]);
    root.append(&tabs);
    {
        let indices: Vec<(&'static str, Rc<settings::SearchIndex>)> = vec![
            ("appearance", appearance_index.clone()),
            ("bindings", bindings_index.clone()),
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

/// Adds the catalog rows for every declared `workspace "<name>"` block.
fn add_catalog_group(
    app: &Rc<App>,
    page: &adw::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
    text: &str,
) {
    let specs: Vec<OwnedSetting> = catalog_for(text)
        .into_iter()
        .filter(|spec| spec.section == "Workspaces")
        .collect();
    if specs.is_empty() {
        return;
    }
    let group = widgets::group(
        "Workspaces",
        Some("Settings for each named workspace block in the config."),
    );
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

/// Lists existing workspace blocks with Remove buttons and offers to create one.
fn add_workspace_blocks(
    app: &Rc<App>,
    page: &adw::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
) {
    let group = widgets::group(
        "Workspace blocks",
        Some(
            "Add or remove the top-level `workspace \"name\"` blocks edited above. Their \
             settings are saved with the header Preview/Save buttons.",
        ),
    );
    let group_index = index.group(&group);

    // The catalog lists names from the merged config, but a removal must
    // target the exact file that owns the block: the same workspace can be
    // declared in more than one file.
    let files = config_snapshot(app);
    let multi = files.len() > 1;
    let mut entries = Vec::new();
    for (path, text) in &files {
        for name in workspace_names(text).unwrap_or_default() {
            entries.push((path.clone(), name));
        }
    }
    for (path, name) in entries {
        let subtitle = if multi {
            format!("In {}", file_label(app, &path))
        } else {
            "Remove this workspace block".to_owned()
        };
        let row = settings::summary_row(&format!("workspace \"{name}\""), &subtitle);
        let app_for_remove = app.clone();
        let path_for_remove = path.clone();
        let name_for_remove = name.clone();
        let remove = gtk::Button::with_label("Remove");
        remove.set_valign(gtk::Align::Center);
        remove.connect_clicked(move |_| {
            let path = path_for_remove.clone();
            let name = name_for_remove.clone();
            app_for_remove.edit_file(path.clone(), "Workspace removed", move |text| {
                let patched = remove_workspace(text, &name)?;
                if patched == text {
                    return Err(loom_settings::PatchError::Syntax(format!(
                        "workspace \"{name}\" is no longer in {}",
                        path.display()
                    )));
                }
                Ok(patched)
            });
        });
        row.add_suffix(&remove);
        index.row(group_index, &row, format!("workspace {name} remove"));
        group.add(&row);
    }

    let name_row = adw::EntryRow::new();
    name_row.set_title("New workspace name");
    name_row.set_show_apply_button(false);
    group.add(&name_row);
    {
        let app = app.clone();
        let name_row = name_row.clone();
        let add = gtk::Button::with_label("Add workspace");
        add.add_css_class("suggested-action");
        add.connect_clicked(move |_| {
            let name = name_row.text().trim().to_owned();
            if name.is_empty() {
                app.toast("Enter a workspace name");
                return;
            }
            if workspace_names(&app.config_text())
                .unwrap_or_default()
                .contains(&name)
            {
                app.toast(format!("Workspace \"{name}\" already exists"));
                return;
            }
            // A new block goes next to the existing workspace declarations;
            // without any it falls back to the root config file.
            let target = app.section_file("workspace ");
            app.edit_file(target, "Workspace added", |text| add_workspace(text, &name));
        });
        group.add(&add);
    }
    page.add(&group);
}

/// A read-only list of the compositor's live workspaces, refreshed on demand.
fn add_runtime_group(
    app: &Rc<App>,
    page: &adw::PreferencesPage,
    index: &Rc<settings::SearchIndex>,
) {
    let group = widgets::group(
        "Workspaces (this session)",
        Some(
            "Read-only list reported by the compositor. The settings above are written to \
             the config file.",
        ),
    );
    let group_index = index.group(&group);
    match integrations::workspaces(app.runner.as_ref()) {
        Ok(list) if list.is_empty() => {
            group.add(&widgets::info_row(
                "No workspaces",
                "The compositor reported no workspaces.",
            ));
        }
        Ok(list) => {
            for workspace in list {
                let row = runtime_row(&workspace);
                index.row(
                    group_index,
                    &row,
                    format!(
                        "workspace {} {} {}",
                        workspace.idx,
                        workspace.name.as_deref().unwrap_or(""),
                        workspace.output.as_deref().unwrap_or("")
                    ),
                );
                group.add(&row);
            }
        }
        Err(err) => {
            group.add(&app.error_row("Workspace list unavailable", &err.to_string()));
        }
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Refresh runtime workspaces",
            "Re-read the workspace list from the compositor.",
            "Refresh",
            false,
            move || {
                let app = app.clone();
                app.rebuild_deferred();
            },
        ));
    }
    page.add(&group);
}

/// One runtime workspace: index and name, with its id, output and state.
fn runtime_row(workspace: &WorkspaceSummary) -> adw::ActionRow {
    let name = workspace.name.as_deref().unwrap_or("unnamed");
    let output = workspace.output.as_deref().unwrap_or("no output");
    let (status, tone) = if workspace.is_focused {
        ("Focused", widgets::Tone::Ok)
    } else if workspace.is_active {
        ("Active", widgets::Tone::Neutral)
    } else {
        ("Inactive", widgets::Tone::Neutral)
    };
    widgets::status_row(
        &format!("Workspace {} · {name}", workspace.idx),
        &format!("id {} · {output}", workspace.id),
        status,
        tone,
    )
}
