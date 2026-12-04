//! Services: companion tools, portal backend, Noctalia source and diagnostics.

use std::cell::Cell;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;

use crate::gui::App;
use crate::gui::widgets::{self, Tone};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();

    let statuses = integrations::tool_statuses(app.runner.as_ref());
    let installed = statuses.iter().filter(|status| status.installed).count();
    let tools = widgets::group(
        "Companion tools",
        Some(&format!(
            "{installed} of {} installed. Each tool owns its data.",
            statuses.len()
        )),
    );
    for status in &statuses {
        let subtitle = if status.installed {
            status
                .version
                .clone()
                .or_else(|| status.detail.clone())
                .unwrap_or_else(|| "Installed".to_owned())
        } else {
            "Not installed".to_owned()
        };
        let row = widgets::status_row(
            status.tool.program(),
            &subtitle,
            if status.installed {
                "Installed"
            } else {
                "Missing"
            },
            if status.installed {
                Tone::Ok
            } else {
                Tone::Neutral
            },
        );
        let icon = match status.tool.program() {
            "loom-monitor" => "video-display-symbolic",
            "loom-session" => "view-restore-symbolic",
            "loom-wallpaper" => "preferences-desktop-wallpaper-symbolic",
            "loom-audio" => "audio-speakers-symbolic",
            "loom-sidepanels" => "sidebar-show-symbolic",
            "loom-companion" => "emblem-system-symbolic",
            "loom-shot" => "camera-photo-symbolic",
            "loom-portal" => "emblem-shared-symbolic",
            "loom-tui" => "utilities-terminal-symbolic",
            _ => "application-x-executable-symbolic",
        };
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        row.set_tooltip_text(Some(&status.program));
        tools.add(&row);
    }
    page.add(&tools);

    let services = widgets::group(
        "Background services",
        Some("Start or stop the user units; enable them at login from systemd."),
    );
    services.add(&service_switch(
        app,
        "loom-companion",
        "Automation daemon",
        "Idle, rotation, marks and rules.",
    ));
    services.add(&service_switch(
        app,
        "loom-portal",
        "Portal backend",
        "Screenshots and screen sharing.",
    ));
    page.add(&services);

    let portals_conf = integrations::portal_config_path(None);
    let portal = widgets::group("Portal", Some("Screenshots and screen sharing."));
    let status = integrations::portal_status(app.runner.as_ref(), &portals_conf);
    portal.add(&widgets::status_row(
        "Backend",
        &format!("Selection in {}", status.config),
        if status.selected {
            "Selected"
        } else {
            "Not selected"
        },
        if status.selected {
            Tone::Ok
        } else {
            Tone::Neutral
        },
    ));
    page.add(&portal);

    let noctalia_path = integrations::noctalia_source(None);
    let source = integrations::read_noctalia_source(&noctalia_path);
    let noctalia = widgets::group("Noctalia plugins", None);
    noctalia.add(&widgets::status_row(
        "Plugin source",
        &source.path,
        if source.exists {
            "Installed"
        } else {
            "Missing"
        },
        if source.exists {
            Tone::Ok
        } else {
            Tone::Neutral
        },
    ));
    noctalia.add(&widgets::info_row(
        "Plugins",
        &if source.plugins.is_empty() {
            "None".to_owned()
        } else {
            source.plugins.join(", ")
        },
    ));
    page.add(&noctalia);

    let diagnostics = widgets::group("Diagnostics", None);
    {
        let app = app.clone();
        let portals_conf = portals_conf.clone();
        diagnostics.add(&widgets::action_row(
            "Collect diagnostics",
            "Versions, paths and live status in one report",
            "edit-copy-symbolic",
            move || {
                let path = app.active_path();
                let portals = portals_conf.clone();
                app.run_report("Diagnostics", move |runner| {
                    Ok(diagnostics_text(runner, &path, &portals))
                });
            },
        ));
    }
    {
        let app = app.clone();
        diagnostics.add(&widgets::action_row(
            "Run loom doctor",
            "Full IPC, config, tools, HDR, audio and portal checks",
            "utilities-system-monitor-symbolic",
            move || {
                app.run_report("Loom doctor", |runner| {
                    integrations::doctor_report(runner).map_err(|err| err.to_string())
                });
            },
        ));
    }
    page.add(&diagnostics);

    page.upcast()
}

fn diagnostics_text(
    runner: &dyn integrations::CommandRunner,
    path: &std::path::Path,
    portals_conf: &std::path::Path,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!("loom-settings {}", env!("CARGO_PKG_VERSION")));
    lines.push(format!("config: {}", path.display()));
    lines.push(format!("portals.conf: {}", portals_conf.display()));
    lines.push(String::new());
    lines.push("== compositor ==".to_owned());
    let compositor = integrations::compositor_status(runner);
    lines.push(format!(
        "version: compositor {} / cli {}",
        compositor
            .compositor_version
            .as_deref()
            .unwrap_or("unknown"),
        compositor.cli_version.as_deref().unwrap_or("unknown")
    ));
    lines.push(format!(
        "renderer: {}; hdr {}; outputs {} ({} HDR, {} active)",
        compositor.renderer(),
        compositor.hdr,
        compositor.outputs,
        compositor.hdr_outputs,
        compositor.hdr_active
    ));
    if let Some(error) = &compositor.error {
        lines.push(format!("error: {error}"));
    }

    lines.push(String::new());
    lines.push("== tools ==".to_owned());
    for status in integrations::tool_statuses(runner) {
        lines.push(format!(
            "{}: {}",
            status.tool.program(),
            if status.installed {
                status.version.as_deref().unwrap_or("installed")
            } else {
                "not installed"
            }
        ));
    }

    lines.push(String::new());
    lines.push("== portal ==".to_owned());
    let portal = integrations::portal_status(runner, portals_conf);
    lines.push(format!(
        "{}: {} ({})",
        portal.unit,
        portal.active.as_deref().unwrap_or("unknown"),
        portal.enabled.as_deref().unwrap_or("unknown")
    ));
    lines.push(format!(
        "frontend selection: {}",
        if portal.selected {
            "Loom backend named"
        } else {
            "Loom backend not named"
        }
    ));

    lines.push(String::new());
    lines.push("== integrations ==".to_owned());
    let sidepanels = integrations::sidepanels_path(None);
    let overview = integrations::overview(runner, &sidepanels);
    for (title, view) in overview.sections() {
        lines.push(format!("{title}: {}", view.status));
        if let Some(error) = &view.error {
            lines.push(format!("  error: {error}"));
        }
    }

    lines.push(String::new());
    lines.push("== noctalia ==".to_owned());
    let source = integrations::read_noctalia_source(&integrations::noctalia_source(None));
    lines.push(format!("source: {}", source.path));
    lines.push(format!(
        "exists: {}; plugins: {}; verify.sh: {}",
        source.exists,
        if source.plugins.is_empty() {
            "(none)".to_owned()
        } else {
            source.plugins.join(", ")
        },
        source.verify_script
    ));

    lines.join("\n")
}

/// A row with a switch that starts or stops one systemd user unit.
fn service_switch(
    app: &Rc<App>,
    unit: &'static str,
    title: &str,
    subtitle: &str,
) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_activatable(false);

    let Some(active) = integrations::service_active(app.runner.as_ref(), unit) else {
        row.add_suffix(&widgets::pill("Unavailable", Tone::Neutral));
        return row;
    };
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk::Align::Center);
    row.add_suffix(&switch);

    let guard = Rc::new(Cell::new(false));
    let app = app.clone();
    switch.connect_active_notify(move |switch| {
        if guard.get() {
            return;
        }
        let want = switch.is_active();
        if want == active {
            return;
        }
        let switch = switch.clone();
        let guard = guard.clone();
        let guard_for_revert = guard.clone();
        let app = app.clone();
        let revert = switch.clone();
        guard.set(true);
        let started = app.run_with_runner(
            move |runner| integrations::service_set_active(runner, unit, want),
            move |app, result| {
                guard.set(false);
                match result {
                    Ok(text) => {
                        app.toast(text);
                        app.rebuild_deferred();
                    }
                    Err(err) => {
                        switch.set_active(!want);
                        app.report("Service change failed", &err.to_string());
                    }
                }
            },
        );
        if !started {
            guard_for_revert.set(false);
            revert.set_active(!want);
        }
    });
    row
}
