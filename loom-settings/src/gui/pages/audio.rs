//! Audio: backend status, mixer, defaults, profiles, rules and diagnostics.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations::{self, AudioDeviceKind};

use crate::gui::{App, format, widgets};

struct MixerRow {
    kind: AudioDeviceKind,
    name: String,
    initial_volume: f64,
    initial_mute: bool,
    scale: gtk::Scale,
    mute: gtk::Switch,
}

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();

    let status_group = widgets::group(
        "Backend",
        Some("Audio routing backend and its current state."),
    );
    match integrations::audio_status(app.runner.as_ref()) {
        Ok(status) => {
            status_group.add(&widgets::info_row(
                "Backend",
                &format!(
                    "{} (requested {}){}",
                    status.active_backend.as_deref().unwrap_or("unavailable"),
                    status.requested_backend,
                    if status.degraded { ", degraded" } else { "" }
                ),
            ));
            if let Some(description) = &status.description {
                status_group.add(&widgets::info_row("Details", description));
            }
            if let Some(reason) = &status.reason {
                status_group.add(&widgets::info_row("Reason", reason));
            }
            for attempt in &status.attempts {
                status_group.add(&widgets::info_row("Probe", attempt));
            }
            status_group.add(&widgets::info_row(
                "Default sink",
                status.current_default.as_deref().unwrap_or("(none)"),
            ));
            status_group.add(&widgets::info_row(
                "Rules",
                &format!(
                    "{} rule(s); configured default {}",
                    status.rules,
                    status.configured_default.as_deref().unwrap_or("(none)")
                ),
            ));
            status_group.add(&widgets::info_row(
                "Restore entries",
                &status.restore_count.to_string(),
            ));
        }
        Err(err) => {
            let row = widgets::info_row("Backend unavailable", &err.to_string());
            row.add_css_class("error");
            status_group.add(&row);
        }
    }
    {
        let app = app.clone();
        status_group.add(&widgets::button_row(
            "Diagnose",
            "Report backend attempts, devices, links and why each rule matched.",
            "Diagnose",
            false,
            move || match integrations::audio_diagnose(app.runner.as_ref()) {
                Ok(value) => app.report("Audio diagnostics", &format::pretty(&value)),
                Err(err) => app.report("Diagnose failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        status_group.add(&widgets::button_row(
            "Refresh status",
            "Re-read the backend, devices, profiles and rules.",
            "Refresh",
            false,
            move || app.rebuild(),
        ));
    }
    page.add(&status_group);
    let audio_json = app.json_editor(
        &integrations::audio_config_path(),
        "Routing configuration",
        "Read by loom-audio. Save, then preview or apply from this page.",
    );
    audio_json.set_visible(false);
    let advanced_group = widgets::group("Advanced", None);
    let advanced = libadwaita::SwitchRow::new();
    advanced.set_title("Show the raw configuration file");
    advanced_group.add(&advanced);
    page.add(&advanced_group);
    {
        let audio_json = audio_json.clone();
        advanced.connect_active_notify(move |row| audio_json.set_visible(row.is_active()));
    }
    page.add(&audio_json);

    let devices_result = integrations::audio_devices(app.runner.as_ref());
    let devices = match devices_result {
        Ok(devices) => devices,
        Err(err) => {
            let group =
                widgets::group("Devices", Some("Sinks and sources reported by loom-audio."));
            let row = widgets::info_row("Devices unavailable", &err.to_string());
            row.add_css_class("error");
            group.add(&row);
            page.add(&group);
            integrations::AudioDevices {
                backend: "unavailable".to_owned(),
                default_sink: None,
                default_source: None,
                sinks: Vec::new(),
                sources: Vec::new(),
            }
        }
    };

    let mixer = widgets::group(
        "Mixer",
        Some("Move a slider or toggle mute; nothing is sent until Preview or Apply."),
    );
    mixer.add(&widgets::info_row(
        "Devices",
        &format!(
            "{} sink(s), {} source(s) via {}",
            devices.sinks.len(),
            devices.sources.len(),
            devices.backend
        ),
    ));
    let rows: Rc<RefCell<Vec<MixerRow>>> = Rc::new(RefCell::new(Vec::new()));
    let append = |kind: AudioDeviceKind,
                  name: String,
                  description: String,
                  volume: Option<f64>,
                  mute: Option<bool>| {
        let row = adw::ActionRow::new();
        row.set_title(&name);
        row.set_subtitle(&description);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
        scale.set_draw_value(true);
        scale.set_digits(2);
        scale.set_hexpand(true);
        scale.set_width_request(180);
        scale.set_value(volume.unwrap_or(1.0));
        scale.set_tooltip_text(Some("Volume (0.00–1.00)"));
        let mute_switch = gtk::Switch::new();
        mute_switch.set_active(mute.unwrap_or(false));
        mute_switch.set_valign(gtk::Align::Center);
        mute_switch.set_tooltip_text(Some("Mute"));
        row.add_suffix(&scale);
        row.add_suffix(&mute_switch);
        mixer.add(&row);
        rows.borrow_mut().push(MixerRow {
            kind,
            name,
            initial_volume: volume.unwrap_or(1.0),
            initial_mute: mute.unwrap_or(false),
            scale,
            mute: mute_switch,
        });
    };
    for sink in &devices.sinks {
        append(
            AudioDeviceKind::Sink,
            sink.name.clone(),
            sink.description.clone(),
            sink.volume,
            sink.mute,
        );
    }
    for source in &devices.sources {
        append(
            AudioDeviceKind::Source,
            source.name.clone(),
            source.description.clone(),
            source.volume,
            source.mute,
        );
    }
    if rows.borrow().is_empty() {
        mixer.add(&widgets::info_row(
            "No devices",
            "The backend reported no sinks or sources.",
        ));
    }

    let changes = {
        let rows = rows.clone();
        Rc::new(move || {
            let mut changes = Vec::new();
            for row in rows.borrow().iter() {
                let volume = row.scale.value();
                if (volume - row.initial_volume).abs() > 0.005 {
                    changes.push((row.kind, row.name.clone(), Some(volume), None));
                }
                if row.mute.is_active() != row.initial_mute {
                    changes.push((row.kind, row.name.clone(), None, Some(row.mute.is_active())));
                }
            }
            changes
        })
    };

    {
        let app = app.clone();
        let changes = changes.clone();
        mixer.add(&widgets::button_row(
            "Preview mixer changes",
            "Print the loom-audio dry-run result without changing volumes.",
            "Preview",
            false,
            move || {
                let changes = changes();
                if changes.is_empty() {
                    app.toast("No mixer changes");
                    return;
                }
                let mut lines = Vec::new();
                for (kind, name, volume, mute) in changes {
                    let result = match (volume, mute) {
                        (Some(volume), _) => integrations::audio_set_volume(
                            app.runner.as_ref(),
                            kind,
                            &name,
                            volume,
                            true,
                        ),
                        (None, Some(mute)) => integrations::audio_set_mute(
                            app.runner.as_ref(),
                            kind,
                            &name,
                            mute,
                            true,
                        ),
                        (None, None) => continue,
                    };
                    match result {
                        Ok(value) => lines.push(format!("{name}: {}", format::pretty(&value))),
                        Err(err) => lines.push(format!("{name}: {err}")),
                    }
                }
                app.report("Mixer dry run", &lines.join("\n"));
            },
        ));
    }
    {
        let app = app.clone();
        let changes = changes.clone();
        let rows = rows.clone();
        mixer.add(&widgets::button_row(
            "Apply mixer changes",
            "Run the previewed loom-audio volume and mute commands.",
            "Apply",
            true,
            move || {
                let changes = changes();
                if changes.is_empty() {
                    app.toast("No mixer changes");
                    return;
                }
                let mut lines = Vec::new();
                let mut failed = false;
                for (kind, name, volume, mute) in changes {
                    let result = match (volume, mute) {
                        (Some(volume), _) => integrations::audio_set_volume(
                            app.runner.as_ref(),
                            kind,
                            &name,
                            volume,
                            false,
                        ),
                        (None, Some(mute)) => integrations::audio_set_mute(
                            app.runner.as_ref(),
                            kind,
                            &name,
                            mute,
                            false,
                        ),
                        (None, None) => continue,
                    };
                    match result {
                        Ok(value) => lines.push(format!("{name}: {}", format::pretty(&value))),
                        Err(err) => {
                            failed = true;
                            lines.push(format!("{name}: {err}"));
                        }
                    }
                }
                if !failed {
                    for row in rows.borrow_mut().iter_mut() {
                        row.initial_volume = row.scale.value();
                        row.initial_mute = row.mute.is_active();
                    }
                }
                app.report(
                    if failed {
                        "Mixer applied with errors"
                    } else {
                        "Mixer applied"
                    },
                    &lines.join("\n"),
                );
            },
        ));
    }
    {
        let rows = rows.clone();
        mixer.add(&widgets::button_row(
            "Reset mixer changes",
            "Revert every slider and mute switch to the baseline from the last load or successful Apply.",
            "Reset",
            false,
            move || {
                for row in rows.borrow().iter() {
                    row.scale.set_value(row.initial_volume);
                    row.mute.set_active(row.initial_mute);
                }
            },
        ));
    }
    page.add(&mixer);

    let sink_names = devices
        .sinks
        .iter()
        .map(|sink| sink.name.clone())
        .collect::<Vec<_>>();
    let source_names = devices
        .sources
        .iter()
        .map(|source| source.name.clone())
        .collect::<Vec<_>>();

    page.add(&default_group(
        app,
        "Default sink",
        "Used by the routing rules and the default-sink fallback.",
        "Set default",
        AudioDeviceKind::Sink,
        &sink_names,
        devices.default_sink.as_deref(),
    ));
    page.add(&default_group(
        app,
        "Default source",
        "Used by the capture default and the routing rules.",
        "Set default source",
        AudioDeviceKind::Source,
        &source_names,
        devices.default_source.as_deref(),
    ));

    let (profiles, profiles_error) = match integrations::audio_profiles(app.runner.as_ref()) {
        Ok(profiles) => (profiles, None),
        Err(err) => (Vec::new(), Some(err.to_string())),
    };
    let profiles_group = widgets::group(
        "Profiles",
        Some("Named sink/source/volume sets from the rules file."),
    );
    if profiles.is_empty() {
        if let Some(err) = &profiles_error {
            let row = widgets::info_row("Profiles unavailable", err);
            row.add_css_class("error");
            profiles_group.add(&row);
        } else {
            profiles_group.add(&widgets::info_row(
                "No profiles",
                "No named profiles yet. Add them under Advanced.",
            ));
        }
    } else {
        let combo = adw::ComboRow::new();
        combo.set_title("Profile");
        combo.set_subtitle("Apply switches defaults, volumes and mute states.");
        let model = gtk::StringList::new(&profiles.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let items = Rc::new(profiles.clone());
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label("Show");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                match integrations::audio_profile_show(app.runner.as_ref(), &name) {
                    Ok(value) => {
                        app.report(&format!("Profile \"{name}\""), &format::pretty(&value))
                    }
                    Err(err) => app.report("Show profile failed", &err.to_string()),
                }
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label("Apply");
            button.add_css_class("suggested-action");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                let app = app.clone();
                app.clone().confirm(
                    "Apply this audio profile?",
                    &format!("Switch defaults and device levels to \"{name}\"."),
                    "Apply profile",
                    move || match integrations::audio_profile_apply(app.runner.as_ref(), &name) {
                        Ok(value) => app.report(
                            &format!("Profile \"{name}\" applied"),
                            &format::pretty(&value),
                        ),
                        Err(err) => app.report("Apply profile failed", &err.to_string()),
                    },
                );
            });
            combo.add_suffix(&button);
        }
        profiles_group.add(&combo);
    }
    {
        let app = app.clone();
        profiles_group.add(&widgets::button_row(
            "Restore profile defaults",
            "Move defaults and levels back to what loom-audio captured before the last profile.",
            "Restore",
            false,
            move || {
                let app = app.clone();
                app.clone().confirm(
                    "Restore the pre-profile defaults?",
                    "loom-audio restores the defaults and levels saved before the active profile.",
                    "Restore",
                    move || match integrations::audio_profile_restore(app.runner.as_ref()) {
                        Ok(value) => {
                            app.report("Profile defaults restored", &format::pretty(&value))
                        }
                        Err(err) => app.report("Restore profile failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    page.add(&profiles_group);

    let rules_group = widgets::group(
        "Routing rules",
        Some("Route matching apps to an output; leave a field empty to keep it."),
    );
    match integrations::audio_rules(app.runner.as_ref()) {
        Ok(rules) if !rules.is_empty() => {
            for (index, rule) in rules.iter().enumerate() {
                let subtitle = format!(
                    "sink {} · priority {} · volume {} · mute {}",
                    rule.sink,
                    rule.priority,
                    rule.volume
                        .map(|volume| format!("{volume:.2}"))
                        .unwrap_or_else(|| "unchanged".to_owned()),
                    rule.mute
                        .map(|mute| mute.to_string())
                        .unwrap_or_else(|| "unchanged".to_owned())
                );
                let app = app.clone();
                rules_group.add(&widgets::button_row(
                    &format!("{index}: {}", rule.app),
                    &subtitle,
                    "Remove",
                    false,
                    move || {
                        let app = app.clone();
                        app.clone().confirm(
                            "Remove this routing rule?",
                            &format!("Rule {index} is removed from the rules file."),
                            "Remove rule",
                            move || match integrations::audio_rules_remove(
                                app.runner.as_ref(),
                                index,
                            ) {
                                Ok(value) => {
                                    app.toast(format!("Rule removed: {}", format::pretty(&value)));
                                    // Rebuild so the per-row indices are regenerated;
                                    // a stale index would remove the wrong rule next.
                                    app.rebuild();
                                }
                                Err(err) => app.report("Remove rule failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
        }
        Ok(_) => rules_group.add(&widgets::info_row(
            "No rules",
            "No per-app routing rules are configured (empty state).",
        )),
        Err(err) => rules_group.add(&widgets::info_row("Rules unavailable", &err.to_string())),
    }
    let rule_app = adw::EntryRow::new();
    rule_app.set_title("App pattern");
    rule_app.set_tooltip_text(Some("Case-insensitive text or pattern (*, ?)"));
    rules_group.add(&rule_app);
    let rule_sink = adw::ComboRow::new();
    rule_sink.set_title("Sink");
    rule_sink.set_subtitle("Target playback device for matching streams.");
    let sink_model =
        gtk::StringList::new(&sink_names.iter().map(String::as_str).collect::<Vec<_>>());
    rule_sink.set_model(Some(&sink_model));
    let rule_sinks = Rc::new(sink_names.clone());
    rules_group.add(&rule_sink);
    let rule_priority = adw::EntryRow::new();
    rule_priority.set_title("Priority (optional)");
    rule_priority.set_tooltip_text(Some("Higher wins when several rules match"));
    rules_group.add(&rule_priority);
    let rule_volume = adw::EntryRow::new();
    rule_volume.set_title("Volume (optional, 0.00–1.00)");
    rules_group.add(&rule_volume);
    let rule_mute = adw::ComboRow::new();
    rule_mute.set_title("Mute");
    let mute_model = gtk::StringList::new(&["unchanged", "mute", "unmute"]);
    rule_mute.set_model(Some(&mute_model));
    rules_group.add(&rule_mute);
    {
        let app = app.clone();
        let rule_app = rule_app.clone();
        let rule_sink = rule_sink.clone();
        let rule_sinks = rule_sinks.clone();
        let rule_priority = rule_priority.clone();
        let rule_volume = rule_volume.clone();
        let rule_mute = rule_mute.clone();
        rules_group.add(&widgets::button_row(
            "Add routing rule",
            "Route matching app names or patterns to this output.",
            "Add rule",
            true,
            move || {
                let pattern = rule_app.text().to_string();
                let pattern = pattern.trim();
                if pattern.is_empty() {
                    app.toast("Enter an app pattern");
                    return;
                }
                if pattern.starts_with('-') {
                    app.report(
                        "Invalid app pattern",
                        "App patterns cannot start with \"-\": it would be read as an option. Use the app name or a glob instead.",
                    );
                    return;
                }
                let sink = rule_sinks.get(rule_sink.selected() as usize).cloned();
                let Some(sink) = sink else {
                    app.toast("No sink is available to route to");
                    return;
                };
                let priority_text = rule_priority.text();
                let priority = match priority_text.trim() {
                    "" => None,
                    text => match text.parse::<i32>() {
                        Ok(value) => Some(value),
                        Err(_) => {
                            app.toast("Priority must be an integer");
                            return;
                        }
                    },
                };
                let volume_text = rule_volume.text();
                let volume = match volume_text.trim() {
                    "" => None,
                    text => match text.parse::<f64>() {
                        Ok(value) if (0.0..=1.0).contains(&value) => Some(value),
                        _ => {
                            app.toast("Volume must be between 0.00 and 1.00");
                            return;
                        }
                    },
                };
                let mute = match rule_mute.selected() {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                };
                match integrations::audio_rules_add(
                    app.runner.as_ref(),
                    pattern,
                    &sink,
                    priority,
                    volume,
                    mute,
                ) {
                    Ok(value) => app.toast(format!("Rule added: {}", format::pretty(&value))),
                    Err(err) => app.report("Add rule failed", &err.to_string()),
                }
            },
        ));
    }
    page.add(&rules_group);

    let routing = widgets::group(
        "Apply and restore",
        Some("Apply and restore are previewed first; loom-audio keeps its own rollback history."),
    );
    {
        let app = app.clone();
        routing.add(&widgets::button_row(
            "Preview rule apply",
            "Route matching streams without changing anything.",
            "Preview",
            false,
            move || match integrations::audio_apply_preview(app.runner.as_ref()) {
                Ok(value) => app.report("Audio apply preview", &format::pretty(&value)),
                Err(err) => app.report("Preview failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        routing.add(&widgets::button_row(
            "Apply routing rules",
            "Preview, then route matching streams.",
            "Apply",
            true,
            move || {
                let preview = match integrations::audio_apply_preview(app.runner.as_ref()) {
                    Ok(value) => format::pretty(&value),
                    Err(err) => {
                        app.report("Preview failed", &err.to_string());
                        return;
                    }
                };
                match integrations::audio_apply(app.runner.as_ref()) {
                    Ok(value) => app.report(
                        "Audio rules applied",
                        &format!("{preview}\n\nApplied:\n{}", format::pretty(&value)),
                    ),
                    Err(err) => app.report("Apply failed", &format!("{preview}\n\nerror: {err}")),
                }
            },
        ));
    }
    {
        let app = app.clone();
        routing.add(&widgets::button_row(
            "Preview stream restore",
            "Show which streams loom-audio would move back.",
            "Preview",
            false,
            move || match integrations::audio_restore_preview(app.runner.as_ref()) {
                Ok(value) => app.report("Audio restore preview", &format::pretty(&value)),
                Err(err) => app.report("Preview failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        routing.add(&widgets::button_row(
            "Restore streams",
            "Preview, then move streams back.",
            "Restore",
            false,
            move || {
                let preview = match integrations::audio_restore_preview(app.runner.as_ref()) {
                    Ok(value) => format::pretty(&value),
                    Err(err) => {
                        app.report("Preview failed", &err.to_string());
                        return;
                    }
                };
                match integrations::audio_restore(app.runner.as_ref()) {
                    Ok(value) => app.report(
                        "Streams restored",
                        &format!("{preview}\n\nRestored:\n{}", format::pretty(&value)),
                    ),
                    Err(err) => app.report("Restore failed", &format!("{preview}\n\nerror: {err}")),
                }
            },
        ));
    }
    page.add(&routing);

    let diagnostics = widgets::group(
        "Diagnostics",
        Some("Read-only views from loom-audio; nothing is changed."),
    );
    {
        let app = app.clone();
        diagnostics.add(&widgets::button_row(
            "Streams",
            "Playback streams and their current sink.",
            "Show",
            false,
            move || match integrations::audio_streams(app.runner.as_ref()) {
                Ok(value) => app.report("Audio streams", &format::pretty(&value)),
                Err(err) => app.report("Streams failed", &err.to_string()),
            },
        ));
    }
    {
        let app = app.clone();
        diagnostics.add(&widgets::button_row(
            "Links",
            "PipeWire links reported by the backend.",
            "Show",
            false,
            move || match integrations::audio_links(app.runner.as_ref()) {
                Ok(value) => app.report("PipeWire links", &format::pretty(&value)),
                Err(err) => app.report("Links failed", &err.to_string()),
            },
        ));
    }
    page.add(&diagnostics);

    page.upcast()
}

/// One sink/source default group with Set and Clear actions.
fn default_group(
    app: &Rc<App>,
    title: &str,
    description: &str,
    set_label: &str,
    kind: AudioDeviceKind,
    names: &[String],
    current: Option<&str>,
) -> adw::PreferencesGroup {
    let group = widgets::group(title, Some(description));
    group.add(&widgets::info_row(
        "Current default",
        current.unwrap_or("(none)"),
    ));
    if names.is_empty() {
        group.add(&widgets::info_row(
            "No devices",
            "The backend reported no devices of this kind.",
        ));
    } else {
        let combo = adw::ComboRow::new();
        combo.set_title("Device");
        let model = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let items = Rc::new(names.to_vec());
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let button = gtk::Button::with_label(set_label);
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(name) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                let app = app.clone();
                app.clone().confirm(
                    "Set this device as the default?",
                    &format!("Store \"{name}\" as the configured default."),
                    "Set default",
                    move || {
                        let result = match kind {
                            AudioDeviceKind::Sink => {
                                integrations::audio_set_default(app.runner.as_ref(), &name)
                            }
                            AudioDeviceKind::Source => {
                                integrations::audio_set_default_source(app.runner.as_ref(), &name)
                            }
                        };
                        match result {
                            Ok(value) => app.toast(format!(
                                "Default {}: {}",
                                kind.as_str(),
                                format::pretty(&value)
                            )),
                            Err(err) => app.report("Set default failed", &err.to_string()),
                        }
                    },
                );
            });
            combo.add_suffix(&button);
        }
        group.add(&combo);
    }
    {
        let app = app.clone();
        group.add(&widgets::button_row(
            "Clear default",
            "Remove the configured default; the backend's own default applies.",
            "Clear",
            false,
            move || {
                let app = app.clone();
                app.clone().confirm(
                    "Clear the configured default?",
                    &format!("loom-audio will stop pinning a default {}.", kind.as_str()),
                    "Clear",
                    move || match integrations::audio_clear_default(app.runner.as_ref(), kind) {
                        Ok(value) => app.toast(format!(
                            "Default {} cleared: {}",
                            kind.as_str(),
                            format::pretty(&value)
                        )),
                        Err(err) => app.report("Clear default failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    group
}
