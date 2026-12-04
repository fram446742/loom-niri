//! Overview: state at a glance, navigation and safe quick actions.

use std::rc::Rc;

use gtk4 as gtk;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::App;
use crate::gui::pages::Page;
use crate::gui::widgets::{self, Tone};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();
    let portals_conf = integrations::portal_config_path(None);
    let status = integrations::overview_status(app.runner.as_ref(), &portals_conf);

    let system = widgets::group("System", None);
    let compositor_ready = status.compositor.error.is_none();
    let version = status
        .compositor
        .compositor_version
        .as_deref()
        .unwrap_or("not running");
    system.add(&widgets::status_row(
        "Compositor",
        version,
        if compositor_ready {
            "Ready"
        } else {
            "Unavailable"
        },
        if compositor_ready {
            Tone::Ok
        } else {
            Tone::Error
        },
    ));

    let portal_active = status.portal.active.as_deref() == Some("active");
    system.add(&widgets::status_row(
        "Portal",
        "Screenshots and screen sharing",
        if portal_active { "Active" } else { "Inactive" },
        if portal_active {
            Tone::Ok
        } else {
            Tone::Neutral
        },
    ));

    let companion_status = status.companion.status.to_lowercase();
    let companion_running = status.companion.error.is_none()
        && (companion_status.contains("run") || companion_status.contains("active"));
    system.add(&widgets::status_row(
        "Automation",
        "Idle, rotate and window-rule daemon",
        if status.companion.error.is_some() {
            "Unavailable"
        } else if companion_running {
            "Running"
        } else {
            "Stopped"
        },
        if status.companion.error.is_some() {
            Tone::Error
        } else if companion_running {
            Tone::Ok
        } else {
            Tone::Neutral
        },
    ));

    let mut files = 0;
    let mut problems = 0;
    for file in app.config_files() {
        if let Ok(file_text) = std::fs::read_to_string(file) {
            files += 1;
            problems += loom_settings::validate(&file_text).errors.len();
        }
    }
    let status_text = if problems == 0 {
        "Valid".to_owned()
    } else {
        plural(problems, "1 problem", "problems")
    };
    system.add(&widgets::status_row(
        "Configuration",
        &plural(files, "config file", "config files"),
        &status_text,
        if problems == 0 { Tone::Ok } else { Tone::Warn },
    ));
    page.add(&system);

    let glance = widgets::group("At a glance", None);
    {
        let app = app.clone();
        glance.add(&widgets::action_row(
            "Outputs",
            &format!(
                "{} connected, {} HDR capable",
                plural(status.compositor.outputs, "output", "outputs"),
                status.compositor.hdr_outputs
            ),
            "video-display-symbolic",
            move || app.select_page(Page::Displays),
        ));
    }
    {
        let app = app.clone();
        glance.add(&widgets::action_row(
            "Monitor profiles",
            &format!("{} saved", plural(status.profiles, "profile", "profiles")),
            "view-list-symbolic",
            move || app.select_page(Page::Displays),
        ));
    }
    {
        let app = app.clone();
        glance.add(&widgets::action_row(
            "Session contexts",
            &format!(
                "{} saved, {} snapshots",
                plural(status.contexts, "context", "contexts"),
                status.sessions_history
            ),
            "view-restore-symbolic",
            move || app.select_page(Page::Sessions),
        ));
    }
    {
        let app = app.clone();
        glance.add(&widgets::action_row(
            "Wallpaper scenes",
            &format!("{} saved", plural(status.scenes, "scene", "scenes")),
            "preferences-desktop-wallpaper-symbolic",
            move || app.select_page(Page::Wallpaper),
        ));
    }
    page.add(&glance);

    let actions = widgets::group("Quick actions", None);
    {
        let app = app.clone();
        actions.add(&widgets::action_row(
            "Validate configuration",
            "Check the structure and every value",
            "emblem-ok-symbolic",
            move || app.validate(),
        ));
    }
    {
        let app = app.clone();
        actions.add(&widgets::action_row(
            "Open configuration file",
            "Edit the file in your text editor",
            "document-open-symbolic",
            move || app.open_config(),
        ));
    }
    {
        let app = app.clone();
        actions.add(&widgets::action_row(
            "Reload compositor",
            "Apply the saved file to the running session",
            "view-refresh-symbolic",
            move || {
                app.run_with_runner(
                    |runner| integrations::reload_config(runner),
                    |app, result| match result {
                        Ok(()) => app.toast("Compositor reloaded the configuration"),
                        Err(err) => app.report("Reload failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        actions.add(&widgets::action_row(
            "Run diagnostics",
            "Check IPC, tools, HDR, audio and portals",
            "utilities-system-monitor-symbolic",
            move || {
                app.run_report("Loom doctor", |runner| {
                    integrations::doctor_report(runner).map_err(|err| err.to_string())
                });
            },
        ));
    }
    page.add(&actions);

    page.upcast()
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}
