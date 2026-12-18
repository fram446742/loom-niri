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
    // SAFETY: set before any GTK thread starts; the environment is not read
    // concurrently here.
    if let Some(path) = loom_state::default_socket_path() {
        unsafe { std::env::set_var("NIRI_SOCKET", path) };
    }
}

fn main() -> gtk::glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [arg] if arg == "--version" || arg == "-V" => {
            println!("loom-settings {}", env!("CARGO_PKG_VERSION"));
            return gtk::glib::ExitCode::SUCCESS;
        }
        [arg] if arg == "--help" || arg == "-h" => {
            println!("loom-settings [--help|-h] [--version|-V]");
            return gtk::glib::ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("loom-settings: unexpected argument(s): {}", args.join(" "));
            std::process::exit(2);
        }
    }
    discover_socket();
    gui::run()
}
