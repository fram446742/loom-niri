//! Noctalia's generated colour palette, shared by the colour pickers.
//!
//! Noctalia writes a small KDL file with the palette applied to niri. It is
//! the source of truth for the theme colours, while individual settings may
//! still override them. The picker offers the palette separately, and this
//! module also lets the palette be edited and linked into both config trees.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::{ConfigSet, Kind, OwnedSetting, save as save_config, scan, validate};

use crate::gui::{App, settings, widgets};

thread_local! {
    static SWATCHES: RefCell<Option<Vec<(String, String)>>> = const { RefCell::new(None) };
}

/// A colour slot from the generated palette.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeColor {
    pub path: String,
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Default)]
pub struct ThemePalette {
    pub file: Option<PathBuf>,
    pub linked: bool,
    pub colors: Vec<ThemeColor>,
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_default()
}

fn candidates() -> (PathBuf, PathBuf) {
    let home = config_home();
    (
        home.join("niri/noctalia.kdl"),
        home.join("loom-niri/noctalia.kdl"),
    )
}

fn role_label(path: &str) -> String {
    let mut parts = path.rsplit('.').take(2).collect::<Vec<_>>();
    parts.reverse();
    let joined = parts.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => joined,
    }
}

fn friendly(path: &str) -> &'static str {
    match path {
        "layout.focus-ring.active-color" => "Primary",
        "layout.focus-ring.urgent-color" => "Urgent",
        "layout.focus-ring.inactive-color" => "Inactive",
        "layout.tab-indicator.inactive-color" => "Tab inactive",
        "layout.insert-hint.color" => "Insert hint",
        "recent-windows.highlight.active-color" => "Recent active",
        "recent-windows.highlight.urgent-color" => "Recent urgent",
        _ => "",
    }
}

fn is_palette_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "noctalia.kdl")
}

/// Finds the palette file inside the app's own config tree, so tests and
/// sandboxes never read the real home directory.
pub fn palette_for(app: &Rc<App>) -> ThemePalette {
    let config = app.config.borrow();
    let Some(file) = config.files.iter().find(|file| is_palette_file(&file.path)) else {
        return ThemePalette::default();
    };
    let text = file.text.clone();
    let path = file.path.clone();
    drop(config);
    let Ok(scan) = scan(&text) else {
        return ThemePalette {
            file: Some(path),
            ..ThemePalette::default()
        };
    };
    let mut colors = Vec::new();
    for key in &scan.keys {
        if csscolorparser::parse(&key.value).is_err() {
            continue;
        }
        let path = key
            .path
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(".");
        let friendly = friendly(&path);
        colors.push(ThemeColor {
            path: path.clone(),
            label: if friendly.is_empty() {
                role_label(&path)
            } else {
                friendly.to_owned()
            },
            value: key.value.clone(),
        });
    }
    colors.dedup_by(|a, b| a.path == b.path);
    let linked = std::fs::symlink_metadata(&path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false);
    ThemePalette {
        file: Some(path),
        linked,
        colors,
    }
}

/// Recomputes the cached swatches from the app's effective config.
pub fn refresh(config: &loom_settings::ConfigSet) {
    let mut seen = std::collections::BTreeSet::new();
    let mut swatches = Vec::new();
    if let Some(file) = config.files.iter().find(|file| is_palette_file(&file.path))
        && let Ok(scan) = scan(&file.text)
    {
        for key in &scan.keys {
            if csscolorparser::parse(&key.value).is_err() {
                continue;
            }
            let path = key
                .path
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(".");
            if seen.insert(key.value.to_lowercase()) {
                let friendly = friendly(&path);
                swatches.push((
                    if friendly.is_empty() {
                        role_label(&path)
                    } else {
                        friendly.to_owned()
                    },
                    key.value.clone(),
                ));
            }
        }
    }
    SWATCHES.with(|cache| *cache.borrow_mut() = Some(swatches));
}

/// Palette swatches for the colour pickers, deduplicated by value.
pub fn swatches() -> Vec<(String, String)> {
    SWATCHES.with(|cache| cache.borrow().clone().unwrap_or_default())
}

/// The palette can change whenever Noctalia regenerates it.
pub fn invalidate() {
    SWATCHES.with(|cache| *cache.borrow_mut() = None);
}

pub fn group(app: &Rc<App>, index: &settings::SearchIndex) -> adw::PreferencesGroup {
    let palette = palette_for(app);
    let group = widgets::group(
        "Noctalia theme colours",
        Some(
            "Palette generated by Noctalia. Settings can override these colours; \
             saving here edits the generated file until Noctalia rewrites it.",
        ),
    );

    let group_index = index.group(&group);
    let Some(file) = palette.file.clone() else {
        group.add(&widgets::info_row(
            "No palette included",
            "Noctalia's noctalia.kdl is not part of this config yet.",
        ));
        link_row(app, &group);
        return group;
    };

    let source = if palette.linked {
        "Linked file"
    } else {
        "Generated file"
    };
    group.add(&widgets::info_row(source, &file.display().to_string()));

    let rows = Rc::new(RefCell::new(Vec::new()));
    for color in &palette.colors {
        let spec = OwnedSetting {
            path: color.path.clone(),
            label: color.label.clone(),
            help: "Theme palette colour",
            kind: Kind::Text,
            section: "Theme",
        };
        let row = settings::build_row(spec, Some(&color.value));
        index.row(
            group_index,
            &row.widget,
            format!("{} {} theme colour", color.label, color.path),
        );
        group.add(&row.widget);
        rows.borrow_mut().push(row);
    }

    {
        // A whole-app reload rebuilds this page; the guard makes it ask first
        // when a palette row holds an edit that was not saved.
        let rows = rows.clone();
        app.register_draft(Rc::new(move || {
            let pending = settings::pending_edits(&rows.borrow());
            pending.changed > 0 || !pending.errors.is_empty()
        }));
    }

    if !palette.colors.is_empty() {
        let app = app.clone();
        let rows = rows.clone();
        let file = file.clone();
        group.add(&widgets::button_row(
            "Save theme colours",
            "Rewrite the generated palette file. Noctalia may regenerate it later.",
            "Save",
            true,
            move || save_palette(&app, &file, &rows),
        ));
    }

    group
}

fn save_palette(app: &Rc<App>, file: &Path, rows: &Rc<RefCell<Vec<settings::CatalogRow>>>) {
    let pending = settings::pending_edits(&rows.borrow());
    if !pending.errors.is_empty() {
        app.report("Cannot save theme colours", &pending.errors.join("\n"));
        return;
    }
    if pending.changed == 0 {
        app.toast("No theme colour changes");
        return;
    }
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(err) => {
            app.report(
                "Cannot read theme colours",
                &format!("{}: {err}", file.display()),
            );
            return;
        }
    };
    let set = ConfigSet::single(file.to_path_buf(), text);
    let patches = match set.apply(&pending.edits) {
        Ok(patches) => patches,
        Err(err) => {
            app.report("Cannot patch theme colours", &err.to_string());
            return;
        }
    };
    for patch in &patches {
        let report = validate(&patch.after);
        if !report.ok() {
            app.report(
                "Refusing to save invalid colours",
                &format!("{}: {}", patch.path.display(), report.errors.join("; ")),
            );
            return;
        }
    }
    for patch in &patches {
        if let Err(err) = save_config(&patch.path, &patch.after, false) {
            app.report(
                "Cannot write theme colours",
                &format!("{}: {err}", patch.path.display()),
            );
            return;
        }
    }
    invalidate();
    // The rows now match the file: move their baselines so a reload after a
    // successful save does not ask to discard edits that were just written.
    for row in rows.borrow_mut().iter_mut() {
        let value = settings::value_of(row);
        row.initial = value;
    }
    app.reload_guarded_after("Theme colours saved");
}

/// Offers to link the generated palette into the other config tree.
///
/// The click is where the filesystem is inspected, so building the page (and
/// tests) never reads the real user configuration.
fn link_row(app: &Rc<App>, group: &adw::PreferencesGroup) {
    let app = app.clone();
    group.add(&widgets::button_row(
        "Link Noctalia colours",
        "Create a symbolic link for niri and include it from the main config.",
        "Link",
        false,
        move || {
            let app_dialog = app.clone();
            app.confirm(
                "Link the Noctalia palette?",
                "Links niri/noctalia.kdl and loom-niri/noctalia.kdl, and adds the include \
                 to the main config when it is missing.",
                "Link",
                move || link_palette(&app_dialog),
            );
        },
    ));
}

fn link_palette(app: &Rc<App>) {
    let (niri, loom) = candidates();
    if !niri.exists() && !loom.exists() {
        app.report(
            "No palette found",
            "Noctalia has not generated noctalia.kdl yet.",
        );
        return;
    }
    // The main config includes "noctalia.kdl" relative to itself, so the
    // Loom copy is the one that must exist there.
    if let Some(parent) = loom.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        app.report(
            "Cannot create link",
            &format!("{}: {err}", parent.display()),
        );
        return;
    }
    if loom.exists()
        && !std::fs::symlink_metadata(&loom)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        && niri.exists()
    {
        // A copied palette would keep showing stale colours after Noctalia
        // regenerates the source. Back it up before replacing it with a link.
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let backup = loom.with_file_name(format!("noctalia.kdl.bak-{epoch}"));
        if let Err(err) = std::fs::copy(&loom, &backup) {
            app.report(
                "Cannot back up the palette",
                &format!("{}: {err}", backup.display()),
            );
            return;
        }
        if let Err(err) = std::fs::remove_file(&loom) {
            app.report(
                "Cannot replace the palette",
                &format!("{}: {err}", loom.display()),
            );
            return;
        }
    }
    if !loom.exists()
        && let Err(err) = std::os::unix::fs::symlink(&niri, &loom)
    {
        app.report("Cannot create link", &format!("{}: {err}", loom.display()));
        return;
    }
    let root = config_home().join("loom-niri/config.kdl");
    let Ok(text) = std::fs::read_to_string(&root) else {
        app.report(
            "Cannot read the main config",
            &format!("{}", root.display()),
        );
        return;
    };
    if !text.contains("include \"noctalia.kdl\"") {
        let text = format!("{text}\ninclude \"noctalia.kdl\"\n");
        if let Err(err) = save_config(&root, &text, false) {
            app.report(
                "Link created but include failed",
                &format!("{}: {err}", root.display()),
            );
            return;
        }
    }
    invalidate();
    app.reload_guarded_after("Noctalia colours linked");
}
