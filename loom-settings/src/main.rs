//! `loom-settings`: a GTK4/libadwaita control center for niri.
//!
//! The window edits the expanded catalog through the text-preserving model in
//! the library, so comments and formatting survive and every save keeps a
//! timestamped backup. Companion-app pages preview each tool's own dry run and
//! never rewrite another app's config; `loom-settingsctl` exposes the same
//! operations from a script.

mod gui;

use gtk4 as gtk;

fn discover_socket() {
    if std::env::var_os("NIRI_SOCKET").is_some() || std::env::var_os("LOOM_NIRI_SOCKET").is_some() {
        return;
    }
    let uid = std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned());
    let Some(uid) = uid else { return };
    let dir = format!("/run/user/{uid}");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("loom-niri.wayland-") || name.starts_with("niri.wayland-"))
            || !name.ends_with(".sock")
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if best.as_ref().is_none_or(|(time, _)| &modified > time) {
            best = Some((modified, entry.path()));
        }
    }
    if let Some((_, path)) = best {
        // SAFETY: set before any GTK thread starts; the environment is not read
        // concurrently here.
        unsafe { std::env::set_var("NIRI_SOCKET", path) };
    }
}

fn main() -> gtk::glib::ExitCode {
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("loom-settings {}", env!("CARGO_PKG_VERSION"));
        return gtk::glib::ExitCode::SUCCESS;
    }
    discover_socket();
    gui::run()
}
