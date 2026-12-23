//! Side panels: config summary, validation and named layouts.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;
use loom_settings::integrations::{SidepanelsOverrides, SidepanelsPanel, SidepanelsRule};
use serde_json::Value;

use crate::gui::{App, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let panels_page = widgets::preferences_page();
    let rows_page = widgets::preferences_page();
    let outputs_page = widgets::preferences_page();
    let profiles_page = widgets::preferences_page();
    let rules_page = widgets::preferences_page();
    let layouts_page = widgets::preferences_page();
    let advanced_page = widgets::preferences_page();
    let path = integrations::sidepanels_path(None);
    let state_path = integrations::sidepanels_state_path();

    let status_group = widgets::group(
        "Configuration",
        Some(
            "Side panels and their reserved space. The built-in bar is used until a configuration exists.",
        ),
    );
    let view = integrations::sidepanels_view(app.runner.as_ref(), &path);
    app.view_group(&status_group, "Side panels", &view);
    let state = integrations::read_sidepanels_state(&state_path);
    match &state {
        Ok(state) => {
            let profile = state
                .get("profile")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("(default: none)");
            status_group.add(&widgets::info_row("Active layout profile", profile));
        }
        Err(err) => {
            let row = app.error_row("State unavailable", &err.to_string());
            row.add_css_class("error");
            status_group.add(&row);
        }
    }
    {
        let app = app.clone();
        let path = path.clone();
        status_group.add(&widgets::button_row(
            "Init default config",
            "Write the built-in default bar. This overwrites the file.",
            "Init",
            false,
            move || {
                let app = app.clone();
                let path = path.clone();
                app.clone().confirm(
                    "Write the default side panels config?",
                    &format!(
                        "{} is replaced with the built-in default configuration; save a copy first if you edited it.",
                        path.display()
                    ),
                    "Init default",
                    move || {
                        let path = path.clone();
                        app.run_with_runner(
                            move |runner| {
                                integrations::sidepanels_init(runner, &path)
                                    .map_err(|err| err.to_string())
                            },
                            |app, result| match result {
                                Ok(text) => {
                                    app.toast(text);
                                    // The editors were built for the old file;
                                    // rebuild so they show the new one.
                                    app.rebuild_deferred();
                                }
                                Err(err) => app.report("Default config written", &err),
                            },
                        );
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        status_group.add(&widgets::button_row(
            "Reload side panels",
            "Ask the running bar and stack to reread their configuration.",
            "Reload",
            false,
            move || {
                app.run_with_runner(
                    |runner| integrations::sidepanels_reload(runner),
                    |app, result| match result {
                        Ok(text) => app.toast(text),
                        Err(err) => app.report("Reload failed", &err.to_string()),
                    },
                );
            },
        ));
    }
    {
        let app = app.clone();
        let path = path.clone();
        status_group.add(&widgets::button_row(
            "Check configuration",
            "Validate the file with the side panels tool.",
            "Validate",
            false,
            move || {
                let path = path.clone();
                app.run_report("Side panels validation", move |runner| {
                    integrations::validate_sidepanels(runner, &path).map_err(|err| err.to_string())
                });
            },
        ));
    }
    {
        let app = app.clone();
        let path = path.clone();
        status_group.add(&widgets::button_row(
            "Open config",
            "Open the JSON file with your default editor.",
            "Open",
            false,
            move || match integrations::open_sidepanels(&path) {
                Ok(text) => app.toast(text),
                Err(err) => app.report("Cannot open config", &err.to_string()),
            },
        ));
    }
    panels_page.add(&status_group);

    // Enable/reserve switches for both components. Each edit is written to the
    // owning config and only that daemon is signalled (by exact PID).
    let stack_path = integrations::stack_config_path();
    let toggles_group = widgets::group(
        "Enable and reserve",
        Some(
            "Disabling a component releases its reserved space but keeps the process alive. \
             Reserve keeps tiled windows clear; overlay lets them slide underneath.",
        ),
    );
    match integrations::read_sidepanels_toggles(&path, &stack_path) {
        Ok(toggles) => {
            {
                let app = app.clone();
                let path = path.clone();
                toggles_group.add(&switch_row(
                    "Bar enabled",
                    "Destroy the bar's layer surfaces (releases its exclusive zone) without exiting.",
                    toggles.bar_enabled,
                    move |enabled| {
                        if let Err(err) = integrations::set_bar_enabled(&path, enabled) {
                            app.report("Cannot update bar config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_bar(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Bar reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            {
                let app = app.clone();
                let path = path.clone();
                toggles_group.add(&switch_row(
                    "Bar reserve space",
                    "Off overlays the panels: tiled windows may use the bar's width.",
                    toggles.bar_reserve,
                    move |reserve| {
                        if let Err(err) = integrations::set_bar_reserve(&path, reserve) {
                            app.report("Cannot update bar config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_bar(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Bar reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            {
                let app = app.clone();
                let stack = stack_path.clone();
                toggles_group.add(&switch_row(
                    "Stack enabled",
                    "Stop managing floating panel windows and release the reserved edges.",
                    toggles.stack_enabled,
                    move |enabled| {
                        if let Err(err) = integrations::set_stack_enabled(&stack, enabled) {
                            app.report("Cannot update stack config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_stack(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Stack reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            {
                let app = app.clone();
                let stack = stack_path.clone();
                toggles_group.add(&switch_row(
                    "Stack reserve space",
                    "On reserves space with a strut; off overlays the panels.",
                    toggles.stack_reserve,
                    move |reserve| {
                        if let Err(err) = integrations::set_stack_reserve(&stack, reserve) {
                            app.report("Cannot update stack config", &err.to_string());
                            return;
                        }
                        app.run_with_runner(
                            |runner| integrations::reload_stack(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Stack reload failed", &err.to_string()),
                            },
                        );
                    },
                ));
            }
            toggles_group.add(&widgets::info_row(
                "Stack config path",
                &stack_path.display().to_string(),
            ));
        }
        Err(err) => {
            let text = err.to_string();
            let friendly = if text.contains("does not exist") || text.contains("No such file") {
                "No configuration file yet. Use Init default config above.".to_owned()
            } else {
                text
            };
            toggles_group.add(&widgets::info_row("Panel controls", &friendly));
        }
    }
    panels_page.add(&toggles_group);
    let runner = app.runner.clone();
    let config_json = app.json_editor_validated(
        &path,
        "Panel configuration",
        "Read by loom-sidepanels; a document its validator rejects is not saved.",
        move |text| {
            integrations::validate_sidepanels_text(runner.as_ref(), text)
                .map(|_| ())
                .map_err(|err| err.to_string())
        },
    );

    let config = integrations::read_sidepanels(&path).ok();
    let layouts = config
        .as_ref()
        .map(|config| config.layouts.clone())
        .unwrap_or_default();
    let layouts_group = widgets::group(
        "Named layouts",
        Some(
            "Preview validates a layout; Apply saves it to the daemon session and sends SIGHUP (or applies it on next start).",
        ),
    );
    if layouts.is_empty() {
        layouts_group.add(&widgets::info_row(
            "No named layouts",
            "Add layouts or profiles to the configuration to switch between panel sets.",
        ));
    } else {
        let combo = adw::ComboRow::new();
        combo.set_title("Layout");
        combo.set_subtitle("Named panel sets from the config file.");
        let model = gtk::StringList::new(&layouts.iter().map(String::as_str).collect::<Vec<_>>());
        combo.set_model(Some(&model));
        let items = Rc::new(layouts);
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let path = path.clone();
            let button = gtk::Button::with_label("Preview");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(layout) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                let path = path.clone();
                let title = format!("Layout \"{layout}\"");
                app.run_report(title, move |runner| {
                    integrations::check_sidepanels_layout(runner, &path, &layout)
                        .map_err(|err| err.to_string())
                });
            });
            combo.add_suffix(&button);
        }
        {
            let app = app.clone();
            let selected_combo = combo.clone();
            let items = items.clone();
            let path = path.clone();
            let button = gtk::Button::with_label("Apply");
            button.add_css_class("suggested-action");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| {
                let Some(layout) = widgets::selected(&selected_combo, &items) else {
                    return;
                };
                let path = path.clone();
                let title = format!("Layout \"{layout}\"");
                app.run_report(title, move |runner| {
                    integrations::apply_sidepanels_layout(runner, &path, &layout)
                        .map_err(|err| err.to_string())
                });
            });
            combo.add_suffix(&button);
        }
        layouts_group.add(&combo);
    }
    {
        let app = app.clone();
        let state_path = state_path.clone();
        layouts_group.add(&widgets::button_row(
            "Clear layout profile",
            "Remove the remembered profile from the session state so the next reload uses the config default.",
            "Clear profile",
            false,
            move || {
                let app = app.clone();
                let state_path = state_path.clone();
                app.clone().confirm(
                    "Clear the active layout profile?",
                    &format!(
                        "The profile key is removed from {}; the config default applies after reload.",
                        state_path.display()
                    ),
                    "Clear profile",
                    move || {
                        app.run_with_runner(
                            |runner| integrations::clear_sidepanels_profile(runner),
                            |app, result| match result {
                                Ok(text) => app.toast(text),
                                Err(err) => app.report("Clear profile failed", &err.to_string()),
                            },
                        );
                    },
                );
            },
        ));
    }
    layouts_page.add(&layouts_group);
    let state_json = app.json_editor(
        &state_path,
        "Session state",
        "Stores the active layout profile and per-output visibility.",
    );
    let tray = widgets::group("Tray", Some("StatusNotifier items shown by the bar."));
    {
        let app = app.clone();
        tray.add(&widgets::button_row(
            "List tray items",
            "Print the SNI items with their service and object paths.",
            "List",
            false,
            move || {
                app.run_report("Tray items", |runner| {
                    let result = runner.run("loom-sidepanels", &["tray-list"]);
                    if result.success() {
                        Ok(result.stdout.trim().to_owned())
                    } else {
                        Err(format!("tray-list failed: {}", result.stderr.trim()))
                    }
                });
            },
        ));
    }
    advanced_page.add(&tray);
    let paths = widgets::group("Files", Some("Stored by loom-sidepanels."));
    paths.add(&widgets::info_row(
        "Configuration",
        &path.display().to_string(),
    ));
    paths.add(&widgets::info_row(
        "Session state",
        &state_path.display().to_string(),
    ));
    advanced_page.add(&paths);
    advanced_page.add(&config_json);
    advanced_page.add(&state_json);

    for group in panels_editor(app, &path) {
        panels_page.add(&group);
    }
    for group in rows_editor(app, &path) {
        rows_page.add(&group);
    }
    outputs_editor(app, &path, &outputs_page);
    for group in profiles_editor(app, &path) {
        profiles_page.add(&group);
    }
    for group in rules_editor(app, &path) {
        rules_page.add(&group);
    }

    let (tabs, _stack) = widgets::tabs_with_stack(vec![
        (
            "panels",
            "Panels",
            "sidebar-show-symbolic",
            panels_page.upcast(),
        ),
        ("rows", "Rows", "view-list-symbolic", rows_page.upcast()),
        (
            "outputs",
            "Outputs",
            "video-display-symbolic",
            outputs_page.upcast(),
        ),
        (
            "profiles",
            "Profiles",
            "view-grid-symbolic",
            profiles_page.upcast(),
        ),
        (
            "rules",
            "Rules",
            "view-filter-symbolic",
            rules_page.upcast(),
        ),
        (
            "stack",
            "Window stack",
            "view-list-symbolic",
            stack_page(app),
        ),
        (
            "layouts",
            "Layouts",
            "view-grid-symbolic",
            layouts_page.upcast(),
        ),
        (
            "advanced",
            "Advanced",
            "applications-engineering-symbolic",
            advanced_page.upcast(),
        ),
    ]);
    tabs
}

/// A row with a suffix switch and a change callback.
fn switch_row<F>(title: &str, subtitle: &str, active: bool, on_change: F) -> adw::ActionRow
where
    F: Fn(bool) + 'static,
{
    let row = widgets::info_row(title, subtitle);
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk::Align::Center);
    switch.connect_notify_local(Some("active"), move |switch, _| {
        on_change(switch.is_active());
    });
    row.add_suffix(&switch);
    row
}

/// The sides a panel can be docked to, in choice-row order.
const SIDES: [&str; 4] = ["left", "right", "top", "bottom"];

/// Runs `action` after confirming when an editor form has unsaved edits.
/// Discarding edits is never silent: cancelling keeps the form as typed.
fn confirm_discard(app: &Rc<App>, dirty: bool, action: Rc<dyn Fn()>) {
    if !dirty {
        action();
        return;
    }
    app.confirm(
        "Discard unsaved edits?",
        "The form has changes that were not saved.",
        "Discard changes",
        move || action(),
    );
}

/// The Panels tab: a selectable panel list and one form for the selected panel.
///
/// Every edit goes through the integration writers, which patch the JSON file
/// atomically and keep unknown fields; the list and form are then re-read from
/// the file so they always show what was stored.
fn panels_editor(app: &Rc<App>, path: &Path) -> Vec<adw::PreferencesGroup> {
    let list = widgets::group("Panels", Some("Select a panel to edit it below."));
    let form = widgets::group(
        "Edit panel",
        Some("Saved fields are written to the config file with a timestamped backup."),
    );
    let config = match integrations::read_sidepanels_full(path) {
        Ok(Some(config)) => config,
        Ok(None) => {
            list.add(&widgets::info_row(
                "No config file",
                "Use Init default config above to write one, then reload this page.",
            ));
            return vec![list];
        }
        Err(err) => {
            let row = app.error_row("Cannot read configuration", &err.to_string());
            row.add_css_class("error");
            list.add(&row);
            return vec![list];
        }
    };

    let fields = PanelFields::new(&form);

    let add = gtk::Button::with_label("Add panel");
    let remove = gtk::Button::with_label("Remove panel");
    let up = gtk::Button::with_label("Move up");
    let down = gtk::Button::with_label("Move down");
    let actions_row = adw::ActionRow::new();
    actions_row.set_title("Panel actions");
    actions_row.set_subtitle("Add, remove or reorder the selected panel.");
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_valign(gtk::Align::Center);
    for button in [&add, &remove, &up, &down] {
        actions.append(button);
    }
    actions_row.add_suffix(&actions);
    list.add(&actions_row);

    let save_row = widgets::info_row(
        "Save panel",
        "Write the changed fields; unchanged fields are left alone.",
    );
    let save = gtk::Button::with_label("Save panel");
    save.add_css_class("suggested-action");
    save.set_valign(gtk::Align::Center);
    save_row.add_suffix(&save);
    form.add(&save_row);

    let panels = config.panels;
    let selected = (!panels.is_empty()).then_some(0);
    let editor = Rc::new(PanelsEditor {
        app: Rc::downgrade(app),
        path: path.to_path_buf(),
        panels: RefCell::new(panels),
        selected: Cell::new(selected),
        list: list.clone(),
        list_rows: RefCell::new(Vec::new()),
        actions_row,
        fields,
        remove: remove.clone(),
        up: up.clone(),
        down: down.clone(),
    });
    {
        // The Add button lives in the actions row the editor owns, so a strong
        // handle here would be a cycle. Save is not owned by the editor and is
        // the handle that keeps it alive.
        let editor = Rc::downgrade(&editor);
        add.connect_clicked(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.add();
            }
        });
    }
    for (button, action) in [
        (&remove, PanelAction::Remove),
        (&up, PanelAction::Up),
        (&down, PanelAction::Down),
    ] {
        let editor = Rc::downgrade(&editor);
        button.connect_clicked(move |_| {
            let Some(editor) = editor.upgrade() else {
                return;
            };
            match action {
                PanelAction::Remove => editor.remove(),
                PanelAction::Up => editor.move_by(-1),
                PanelAction::Down => editor.move_by(1),
            }
        });
    }
    {
        // The Save row is outside every widget the editor owns, so this strong
        // handle is the editor's owner rather than a cycle.
        let editor = editor.clone();
        save.connect_clicked(move |_| editor.save());
    }
    {
        // A whole-app reload rebuilds this page; the guard makes it ask first.
        let editor = editor.clone();
        app.register_draft(Rc::new(move || editor.dirty()));
    }
    editor.render();
    vec![list, form]
}

/// One reorder action, so those buttons share a single connection loop.
#[derive(Clone, Copy)]
enum PanelAction {
    Remove,
    Up,
    Down,
}

/// Shared state of the panel list and form.
struct PanelsEditor {
    /// Weak: the editor is owned by a widget closure in the app's tree, and a
    /// strong app handle here would close the cycle back to that tree.
    app: Weak<App>,
    path: PathBuf,
    panels: RefCell<Vec<SidepanelsPanel>>,
    selected: Cell<Option<usize>>,
    list: adw::PreferencesGroup,
    list_rows: RefCell<Vec<adw::ActionRow>>,
    actions_row: adw::ActionRow,
    fields: PanelFields,
    remove: gtk::Button,
    up: gtk::Button,
    down: gtk::Button,
}

impl PanelsEditor {
    fn app(&self) -> Rc<App> {
        self.app
            .upgrade()
            .expect("a settings widget can only act while its window exists")
    }

    fn render(self: &Rc<Self>) {
        self.render_list();
        self.render_form();
        self.update_actions();
    }

    /// Rebuilds the panel rows from the stored panels.
    fn render_list(self: &Rc<Self>) {
        for row in self.list_rows.borrow_mut().drain(..) {
            self.list.remove(&row);
        }
        self.list.remove(&self.actions_row);
        {
            let panels = self.panels.borrow();
            for (index, panel) in panels.iter().enumerate() {
                let editor = Rc::downgrade(self);
                let row = widgets::action_row(
                    &panel_title(index, panel),
                    &panel_summary(panel),
                    side_icon(&panel.side),
                    move || {
                        if let Some(editor) = editor.upgrade() {
                            editor.select(index);
                        }
                    },
                );
                if self.selected.get() == Some(index) {
                    row.add_suffix(&widgets::pill("Editing", widgets::Tone::Ok));
                }
                self.list.add(&row);
                self.list_rows.borrow_mut().push(row);
            }
        }
        self.list.add(&self.actions_row);
    }

    /// Loads the selected panel into the form (or empties it).
    fn render_form(self: &Rc<Self>) {
        let panel = self
            .selected
            .get()
            .and_then(|index| self.panels.borrow().get(index).cloned());
        match panel {
            Some(panel) => {
                self.fields.set_sensitive(true);
                self.fields.fill(&panel);
            }
            None => {
                self.fields.clear();
                self.fields.set_sensitive(false);
            }
        }
    }

    fn update_actions(&self) {
        let selected = self.selected.get();
        let count = self.panels.borrow().len();
        self.remove.set_sensitive(selected.is_some());
        self.up
            .set_sensitive(selected.is_some_and(|index| index > 0));
        self.down
            .set_sensitive(selected.is_some_and(|index| index + 1 < count));
    }

    fn select(self: &Rc<Self>, index: usize) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.select_now(index)),
        );
    }

    fn select_now(self: &Rc<Self>, index: usize) {
        self.selected.set(Some(index));
        self.render();
    }

    /// Whether the form holds edits the selected panel does not have.
    fn dirty(&self) -> bool {
        self.selected
            .get()
            .and_then(|index| self.panels.borrow().get(index).cloned())
            .is_some_and(
                |panel| !matches!(self.fields.changes(&panel), Ok(changes) if changes.is_empty()),
            )
    }

    /// Re-reads the file and renders it, clamping the selection.
    fn reload(self: &Rc<Self>) {
        self.refresh_list();
        self.render_form();
    }

    /// Re-reads the file into the list and actions only, leaving the form's
    /// edits: a failed save uses this so nothing typed is discarded.
    fn refresh_list(self: &Rc<Self>) {
        match integrations::read_sidepanels_full(&self.path) {
            Ok(Some(config)) => {
                let count = config.panels.len();
                *self.panels.borrow_mut() = config.panels;
                let selected = if count == 0 {
                    None
                } else {
                    Some(self.selected.get().unwrap_or(0).min(count - 1))
                };
                self.selected.set(selected);
                self.render_list();
                self.update_actions();
            }
            Ok(None) => {
                self.panels.borrow_mut().clear();
                self.selected.set(None);
                self.render_list();
                self.update_actions();
            }
            Err(err) => self
                .app()
                .report("Cannot read configuration", &err.to_string()),
        }
    }

    fn add(self: &Rc<Self>) {
        let this = self.clone();
        confirm_discard(&self.app(), self.dirty(), Rc::new(move || this.add_now()));
    }

    fn add_now(self: &Rc<Self>) {
        match integrations::add_panel(self.app().runner.as_ref(), &self.path) {
            Ok(index) => {
                self.selected.set(Some(index));
                self.reload();
                self.app().toast(format!("Panel {index} added"));
            }
            Err(err) => self.app().report("Cannot add panel", &err.to_string()),
        }
    }

    fn remove(self: &Rc<Self>) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.remove_now()),
        );
    }

    fn remove_now(self: &Rc<Self>) {
        let Some(index) = self.selected.get() else {
            return;
        };
        match integrations::remove_panel(self.app().runner.as_ref(), &self.path, index) {
            Ok(()) => {
                self.reload();
                self.app().toast(format!("Panel {index} removed"));
            }
            Err(err) => self.app().report("Cannot remove panel", &err.to_string()),
        }
    }

    fn move_by(self: &Rc<Self>, delta: isize) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.move_by_now(delta)),
        );
    }

    fn move_by_now(self: &Rc<Self>, delta: isize) {
        let Some(index) = self.selected.get() else {
            return;
        };
        let count = self.panels.borrow().len();
        let Some(target) = index
            .checked_add_signed(delta)
            .filter(|target| *target < count)
        else {
            return;
        };
        match integrations::move_panel(self.app().runner.as_ref(), &self.path, index, target) {
            Ok(()) => {
                self.selected.set(Some(target));
                self.reload();
                self.app().toast(format!("Panel moved to {target}"));
            }
            Err(err) => self.app().report("Cannot move panel", &err.to_string()),
        }
    }

    fn save(self: &Rc<Self>) {
        let Some(index) = self.selected.get() else {
            self.app().toast("Select a panel first");
            return;
        };
        let Some(panel) = self.panels.borrow().get(index).cloned() else {
            return;
        };
        // Every value is validated before the first write, so an invalid field
        // cannot leave a partially applied save behind.
        let changes = match self.fields.changes(&panel) {
            Ok(changes) => changes,
            Err(message) => {
                self.app().report("Cannot save panel", &message);
                return;
            }
        };
        if changes.is_empty() {
            self.app().toast("Nothing changed");
            return;
        }
        // One write for the whole save, so one backup holds the pre-save file.
        let fields: Vec<(&str, &str)> = changes
            .iter()
            .map(|(field, value)| (*field, value.as_str()))
            .collect();
        match integrations::apply_panel_fields(
            self.app().runner.as_ref(),
            &self.path,
            index,
            &fields,
        ) {
            Ok(()) => {
                self.reload();
                self.app()
                    .toast(format!("Panel {index}: {} field(s) saved", fields.len()));
            }
            Err(err) => {
                // Keep the form's edits: only the list is refreshed, so a
                // retry compares against what was actually written.
                self.refresh_list();
                self.app().report("Cannot save panel", &err.to_string());
            }
        }
    }
}

/// The scalar fields of one panel, as fixed widgets updated on selection.
struct PanelFields {
    rows: Vec<adw::PreferencesRow>,
    side: adw::ComboRow,
    width: adw::EntryRow,
    margin: adw::EntryRow,
    padding: adw::EntryRow,
    row_height: adw::EntryRow,
    height: adw::EntryRow,
    title: adw::EntryRow,
    auto_hide: adw::SwitchRow,
    reveal: adw::EntryRow,
    floating: adw::SwitchRow,
    output: adw::EntryRow,
}

impl PanelFields {
    fn new(group: &adw::PreferencesGroup) -> Self {
        let side = adw::ComboRow::new();
        side.set_title("Side");
        side.set_subtitle("Edge the panel is docked to.");
        let model = gtk::StringList::new(&SIDES);
        side.set_model(Some(&model));
        group.add(&side);

        let entry = |title: &str, subtitle: &str, digits: bool| {
            let row = adw::EntryRow::new();
            row.set_title(title);
            row.set_tooltip_text(Some(subtitle));
            if digits {
                row.set_input_purpose(gtk::InputPurpose::Digits);
            }
            group.add(&row);
            row
        };
        let width = entry("Width", "Reserved width in pixels.", true);
        let margin = entry("Margin", "Outer margin in pixels.", true);
        let padding = entry("Padding", "Inner padding in pixels.", true);
        let row_height = entry("Row height", "Height of one row in pixels.", true);
        let height = entry("Height", "Empty uses the automatic height.", true);
        let title = entry("Title", "Shown at the top of the panel.", false);
        let reveal = entry(
            "Reveal",
            "Pixels shown while the panel is auto-hidden.",
            true,
        );
        let output = entry("Output", "Empty applies to every output.", false);

        let auto_hide = adw::SwitchRow::new();
        auto_hide.set_title("Auto hide");
        auto_hide.set_subtitle("Hide until the pointer reaches the edge.");
        group.add(&auto_hide);
        let floating = adw::SwitchRow::new();
        floating.set_title("Floating");
        floating.set_subtitle("Overlay windows instead of reserving space.");
        group.add(&floating);

        let rows = vec![
            side.clone().upcast::<adw::PreferencesRow>(),
            width.clone().upcast(),
            margin.clone().upcast(),
            padding.clone().upcast(),
            row_height.clone().upcast(),
            height.clone().upcast(),
            title.clone().upcast(),
            auto_hide.clone().upcast(),
            reveal.clone().upcast(),
            floating.clone().upcast(),
            output.clone().upcast(),
        ];
        Self {
            rows,
            side,
            width,
            margin,
            padding,
            row_height,
            height,
            title,
            auto_hide,
            reveal,
            floating,
            output,
        }
    }

    fn set_sensitive(&self, sensitive: bool) {
        for row in &self.rows {
            row.set_sensitive(sensitive);
        }
    }

    /// Empties every field, for when no panel is selected.
    fn clear(&self) {
        self.side.set_selected(0);
        self.width.set_text("");
        self.margin.set_text("");
        self.padding.set_text("");
        self.row_height.set_text("");
        self.height.set_text("");
        self.title.set_text("");
        self.auto_hide.set_active(false);
        self.reveal.set_text("");
        self.floating.set_active(false);
        self.output.set_text("");
    }

    fn fill(&self, panel: &SidepanelsPanel) {
        // An unrecognized side is kept as an extra choice instead of being
        // shown as Left: it is only rewritten when the user picks another one.
        let mut sides: Vec<String> = SIDES.iter().map(|side| (*side).to_owned()).collect();
        let position = match SIDES.iter().position(|side| *side == panel.side) {
            Some(position) => position,
            None => {
                sides.push(format!("{} (unknown)", panel.side));
                SIDES.len()
            }
        };
        let texts: Vec<&str> = sides.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&texts);
        self.side.set_model(Some(&model));
        self.side.set_selected(position as u32);
        self.width.set_text(&panel.width.to_string());
        self.margin.set_text(&panel.margin.to_string());
        self.padding.set_text(&panel.padding.to_string());
        self.row_height.set_text(&panel.row_height.to_string());
        self.height.set_text(
            &panel
                .height
                .map(|height| height.to_string())
                .unwrap_or_default(),
        );
        self.title.set_text(&panel.title);
        self.auto_hide.set_active(panel.auto_hide);
        self.reveal.set_text(&panel.reveal.to_string());
        self.floating.set_active(panel.floating);
        self.output
            .set_text(panel.output.as_deref().unwrap_or_default());
    }

    /// The `(field, value)` pairs that differ from the loaded panel, or the
    /// first validation error.
    ///
    /// Values are trimmed like the integration writer does, so a difference
    /// that would not survive the write is not reported. Every value is
    /// checked here so a save is all-or-nothing.
    fn changes(&self, panel: &SidepanelsPanel) -> Result<Vec<(&'static str, String)>, String> {
        let mut changes = Vec::new();
        let mut push = |field: &'static str, old: String, new: String| {
            let new = new.trim().to_owned();
            if old != new {
                changes.push((field, new));
            }
        };
        // Index 4 is the unknown-side entry, which stands for the loaded side.
        let selected = self.side.selected() as usize;
        let side = match SIDES.get(selected) {
            Some(side) => *side,
            None => panel.side.as_str(),
        };
        push("side", panel.side.clone(), side.to_owned());
        push(
            "width",
            panel.width.to_string(),
            self.width.text().to_string(),
        );
        push(
            "margin",
            panel.margin.to_string(),
            self.margin.text().to_string(),
        );
        push(
            "padding",
            panel.padding.to_string(),
            self.padding.text().to_string(),
        );
        push(
            "row_height",
            panel.row_height.to_string(),
            self.row_height.text().to_string(),
        );
        push(
            "height",
            panel
                .height
                .map(|height| height.to_string())
                .unwrap_or_default(),
            self.height.text().to_string(),
        );
        push("title", panel.title.clone(), self.title.text().to_string());
        push(
            "auto_hide",
            panel.auto_hide.to_string(),
            self.auto_hide.is_active().to_string(),
        );
        push(
            "reveal",
            panel.reveal.to_string(),
            self.reveal.text().to_string(),
        );
        push(
            "floating",
            panel.floating.to_string(),
            self.floating.is_active().to_string(),
        );
        push(
            "output",
            panel.output.clone().unwrap_or_default(),
            self.output.text().to_string(),
        );
        for (field, value) in &changes {
            match *field {
                "side" if !SIDES.contains(&value.as_str()) => {
                    return Err(format!(
                        "`side` must be left, right, top or bottom, got `{value}`"
                    ));
                }
                "width" | "margin" | "padding" | "row_height" | "reveal" => {
                    value.parse::<u32>().map_err(|_| {
                        format!("`{field}` must be a 32-bit unsigned integer, got `{value}`")
                    })?;
                }
                "height" if !value.is_empty() => {
                    value.parse::<u32>().map_err(|_| {
                        format!("`height` must be a 32-bit unsigned integer, got `{value}`")
                    })?;
                }
                _ => {}
            }
        }
        Ok(changes)
    }
}

fn panel_title(index: usize, panel: &SidepanelsPanel) -> String {
    if panel.title.is_empty() {
        format!("Panel {index}")
    } else {
        format!("Panel {index} · {}", panel.title)
    }
}

fn panel_summary(panel: &SidepanelsPanel) -> String {
    let output = panel.output.as_deref().unwrap_or("all outputs");
    let size = match panel.height {
        Some(height) => format!("{}×{} px", panel.width, height),
        None => format!("{} px wide", panel.width),
    };
    format!(
        "{} edge · {output} · {size} · {} row(s)",
        panel.side,
        panel.rows.len()
    )
}

fn side_icon(side: &str) -> &'static str {
    match side {
        "right" => "go-next-symbolic",
        "top" => "go-up-symbolic",
        "bottom" => "go-down-symbolic",
        _ => "go-previous-symbolic",
    }
}

/// The Rows tab: a panel selector, the selected panel's rows and one form for
/// the selected row.
///
/// Every edit goes through the row writers, which patch the JSON file
/// atomically and keep unknown fields; the list and form are then re-read from
/// the file so they always show what was stored.
fn rows_editor(app: &Rc<App>, path: &Path) -> Vec<adw::PreferencesGroup> {
    let list = widgets::group(
        "Rows",
        Some("Select a panel, then a row, to edit it below."),
    );
    let form = widgets::group(
        "Edit row",
        Some("Saved fields are written to the config file with a timestamped backup."),
    );
    let config = match integrations::read_sidepanels_full(path) {
        Ok(Some(config)) => config,
        Ok(None) => {
            list.add(&widgets::info_row(
                "No config file",
                "Use Init default config above to write one, then reload this page.",
            ));
            return vec![list];
        }
        Err(err) => {
            let row = app.error_row("Cannot read configuration", &err.to_string());
            row.add_css_class("error");
            list.add(&row);
            return vec![list];
        }
    };

    let panel_combo = adw::ComboRow::new();
    panel_combo.set_title("Panel");
    panel_combo.set_subtitle("The panel whose rows are edited.");
    list.add(&panel_combo);

    let fields = RowFields::new(&form);

    let add = gtk::Button::with_label("Add row");
    let remove = gtk::Button::with_label("Remove row");
    let up = gtk::Button::with_label("Row up");
    let down = gtk::Button::with_label("Row down");
    let actions_row = adw::ActionRow::new();
    actions_row.set_title("Row actions");
    actions_row.set_subtitle("Add, remove or reorder the selected row.");
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_valign(gtk::Align::Center);
    for button in [&add, &remove, &up, &down] {
        actions.append(button);
    }
    actions_row.add_suffix(&actions);
    list.add(&actions_row);

    let save_row = widgets::info_row(
        "Save row",
        "Write the changed fields; unchanged fields are left alone.",
    );
    let save = gtk::Button::with_label("Save row");
    save.add_css_class("suggested-action");
    save.set_valign(gtk::Align::Center);
    save_row.add_suffix(&save);
    form.add(&save_row);

    let panels = config.panels;
    let selected_panel = (!panels.is_empty()).then_some(0);
    let selected_row = panels
        .first()
        .and_then(|panel| (!panel.rows.is_empty()).then_some(0));
    let editor = Rc::new(RowsEditor {
        app: Rc::downgrade(app),
        path: path.to_path_buf(),
        panels: RefCell::new(panels),
        panel: Cell::new(selected_panel),
        row: Cell::new(selected_row),
        updating: Cell::new(false),
        panel_combo: panel_combo.clone(),
        list: list.clone(),
        list_rows: RefCell::new(Vec::new()),
        actions_row,
        fields,
        remove: remove.clone(),
        up: up.clone(),
        down: down.clone(),
    });
    {
        // The selector is owned by the editor through the list group, so its
        // handler holds a weak handle to avoid a reference cycle.
        let editor = Rc::downgrade(&editor);
        panel_combo.connect_notify_local(Some("selected"), move |combo, _| {
            if let Some(editor) = editor.upgrade() {
                editor.choose_panel(combo.selected() as usize);
            }
        });
    }
    {
        // The Add button lives in the actions row the editor owns, so a strong
        // handle here would be a cycle. Save is not owned by the editor and is
        // the handle that keeps it alive.
        let editor = Rc::downgrade(&editor);
        add.connect_clicked(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.add();
            }
        });
    }
    for (button, action) in [
        (&remove, RowAction::Remove),
        (&up, RowAction::Up),
        (&down, RowAction::Down),
    ] {
        let editor = Rc::downgrade(&editor);
        button.connect_clicked(move |_| {
            let Some(editor) = editor.upgrade() else {
                return;
            };
            match action {
                RowAction::Remove => editor.remove(),
                RowAction::Up => editor.move_by(-1),
                RowAction::Down => editor.move_by(1),
            }
        });
    }
    {
        // The Save row is outside every widget the editor owns, so this strong
        // handle is the editor's owner rather than a cycle.
        let editor = editor.clone();
        save.connect_clicked(move |_| editor.save());
    }
    {
        // A whole-app reload rebuilds this page; the guard makes it ask first.
        let editor = editor.clone();
        app.register_draft(Rc::new(move || editor.dirty()));
    }
    editor.render();
    vec![list, form]
}

/// One reorder action, so those buttons share a single connection loop.
#[derive(Clone, Copy)]
enum RowAction {
    Remove,
    Up,
    Down,
}

/// Shared state of the row selector, list and form.
struct RowsEditor {
    /// Weak: the editor is owned by a widget closure in the app's tree, and a
    /// strong app handle here would close the cycle back to that tree.
    app: Weak<App>,
    path: PathBuf,
    panels: RefCell<Vec<SidepanelsPanel>>,
    panel: Cell<Option<usize>>,
    row: Cell<Option<usize>>,
    /// Set while the selector is updated from code, so its `selected` notify
    /// does not re-enter the render.
    updating: Cell<bool>,
    panel_combo: adw::ComboRow,
    list: adw::PreferencesGroup,
    list_rows: RefCell<Vec<adw::ActionRow>>,
    actions_row: adw::ActionRow,
    fields: RowFields,
    remove: gtk::Button,
    up: gtk::Button,
    down: gtk::Button,
}

impl RowsEditor {
    fn app(&self) -> Rc<App> {
        self.app
            .upgrade()
            .expect("a settings widget can only act while its window exists")
    }

    fn render(self: &Rc<Self>) {
        self.render_panel_combo();
        self.render_list();
        self.render_form();
        self.update_actions();
    }

    /// A copy of the selected panel's rows; empty without a panel.
    fn panel_rows(&self) -> Vec<Value> {
        self.panel
            .get()
            .and_then(|index| {
                self.panels
                    .borrow()
                    .get(index)
                    .map(|panel| panel.rows.clone())
            })
            .unwrap_or_default()
    }

    fn render_panel_combo(&self) {
        let titles: Vec<String> = self
            .panels
            .borrow()
            .iter()
            .enumerate()
            .map(|(index, panel)| panel_title(index, panel))
            .collect();
        let texts: Vec<&str> = titles.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&texts);
        self.updating.set(true);
        self.panel_combo.set_model(Some(&model));
        if let Some(index) = self.panel.get().filter(|index| *index < titles.len()) {
            self.panel_combo.set_selected(index as u32);
        }
        self.updating.set(false);
    }

    /// Rebuilds the row list from the selected panel's rows.
    fn render_list(self: &Rc<Self>) {
        for row in self.list_rows.borrow_mut().drain(..) {
            self.list.remove(&row);
        }
        self.list.remove(&self.actions_row);
        {
            let rows = self.panel_rows();
            for (index, row) in rows.iter().enumerate() {
                let editor = Rc::downgrade(self);
                let row_widget = widgets::action_row(
                    &row_title(index, row),
                    &row_summary(row),
                    "view-list-symbolic",
                    move || {
                        if let Some(editor) = editor.upgrade() {
                            editor.select_row(index);
                        }
                    },
                );
                if self.row.get() == Some(index) {
                    row_widget.add_suffix(&widgets::pill("Editing", widgets::Tone::Ok));
                }
                self.list.add(&row_widget);
                self.list_rows.borrow_mut().push(row_widget);
            }
        }
        self.list.add(&self.actions_row);
    }

    /// Loads the selected row into the form (or empties it).
    fn render_form(self: &Rc<Self>) {
        let row = self
            .row
            .get()
            .and_then(|index| self.panel_rows().get(index).cloned());
        match row {
            Some(row) => {
                self.fields.set_sensitive(true);
                self.fields.fill(&row);
            }
            None => {
                self.fields.clear();
                self.fields.set_sensitive(false);
            }
        }
    }

    fn update_actions(&self) {
        let row = self.row.get();
        let count = self.panel_rows().len();
        self.remove.set_sensitive(row.is_some());
        self.up.set_sensitive(row.is_some_and(|index| index > 0));
        self.down
            .set_sensitive(row.is_some_and(|index| index + 1 < count));
    }

    fn choose_panel(self: &Rc<Self>, index: usize) {
        if self.updating.get() || self.panel.get() == Some(index) {
            return;
        }
        if index >= self.panels.borrow().len() {
            return;
        }
        let dirty = self.dirty();
        if dirty {
            // Put the selector back until the discard is confirmed, so it
            // never lies about what the form edits. Only the selection is
            // touched (not the model) to stay safe inside its own notify.
            self.updating.set(true);
            if let Some(index) = self.panel.get() {
                self.panel_combo.set_selected(index as u32);
            }
            self.updating.set(false);
        }
        let this = self.clone();
        confirm_discard(
            &self.app(),
            dirty,
            Rc::new(move || this.choose_panel_now(index)),
        );
    }

    fn choose_panel_now(self: &Rc<Self>, index: usize) {
        self.panel.set(Some(index));
        self.row.set((!self.panel_rows().is_empty()).then_some(0));
        self.render_list();
        self.render_form();
        self.update_actions();
    }

    fn select_row(self: &Rc<Self>, index: usize) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.select_row_now(index)),
        );
    }

    fn select_row_now(self: &Rc<Self>, index: usize) {
        self.row.set(Some(index));
        self.render_list();
        self.render_form();
        self.update_actions();
    }

    /// Whether the form holds edits the selected row does not have.
    fn dirty(&self) -> bool {
        self.row
            .get()
            .and_then(|index| self.panel_rows().get(index).cloned())
            .is_some_and(
                |row| !matches!(self.fields.changes(&row), Ok(changes) if changes.is_empty()),
            )
    }

    /// Re-reads the file and renders it, clamping both selections.
    fn reload(self: &Rc<Self>) {
        self.refresh_list();
        self.render_form();
    }

    /// Re-reads the file into the selector and list only, leaving the form's
    /// edits: a failed save uses this so nothing typed is discarded.
    fn refresh_list(self: &Rc<Self>) {
        match integrations::read_sidepanels_full(&self.path) {
            Ok(Some(config)) => {
                *self.panels.borrow_mut() = config.panels;
                self.clamp();
                self.render_panel_combo();
                self.render_list();
                self.update_actions();
            }
            Ok(None) => {
                self.panels.borrow_mut().clear();
                self.panel.set(None);
                self.row.set(None);
                self.render_panel_combo();
                self.render_list();
                self.update_actions();
            }
            Err(err) => self
                .app()
                .report("Cannot read configuration", &err.to_string()),
        }
    }

    fn clamp(&self) {
        let panels = self.panels.borrow();
        let panel = if panels.is_empty() {
            None
        } else {
            Some(self.panel.get().unwrap_or(0).min(panels.len() - 1))
        };
        self.panel.set(panel);
        let rows = panel.map(|index| panels[index].rows.len()).unwrap_or(0);
        let row = if rows == 0 {
            None
        } else {
            Some(self.row.get().unwrap_or(0).min(rows - 1))
        };
        self.row.set(row);
    }

    fn add(self: &Rc<Self>) {
        let this = self.clone();
        confirm_discard(&self.app(), self.dirty(), Rc::new(move || this.add_now()));
    }

    fn add_now(self: &Rc<Self>) {
        let Some(panel) = self.panel.get() else {
            self.app().toast("Select a panel first");
            return;
        };
        // A row with neither a label nor a module is invalid, so the default
        // carries a label the user can replace.
        let row = serde_json::json!({"label": "New row"});
        match integrations::add_row(self.app().runner.as_ref(), &self.path, panel, &row) {
            Ok(index) => {
                self.row.set(Some(index));
                self.reload();
                self.app().toast(format!("Row {index} added"));
            }
            Err(err) => self.app().report("Cannot add row", &err.to_string()),
        }
    }

    fn remove(self: &Rc<Self>) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.remove_now()),
        );
    }

    fn remove_now(self: &Rc<Self>) {
        let (Some(panel), Some(row)) = (self.panel.get(), self.row.get()) else {
            return;
        };
        match integrations::remove_row(self.app().runner.as_ref(), &self.path, panel, row) {
            Ok(()) => {
                self.reload();
                self.app().toast(format!("Row {row} removed"));
            }
            Err(err) => self.app().report("Cannot remove row", &err.to_string()),
        }
    }

    fn move_by(self: &Rc<Self>, delta: isize) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.move_by_now(delta)),
        );
    }

    fn move_by_now(self: &Rc<Self>, delta: isize) {
        let (Some(panel), Some(row)) = (self.panel.get(), self.row.get()) else {
            return;
        };
        let count = self.panel_rows().len();
        let Some(target) = row
            .checked_add_signed(delta)
            .filter(|target| *target < count)
        else {
            return;
        };
        match integrations::move_row(self.app().runner.as_ref(), &self.path, panel, row, target) {
            Ok(()) => {
                self.row.set(Some(target));
                self.reload();
                self.app().toast(format!("Row moved to {target}"));
            }
            Err(err) => self.app().report("Cannot move row", &err.to_string()),
        }
    }

    fn save(self: &Rc<Self>) {
        let (Some(panel), Some(index)) = (self.panel.get(), self.row.get()) else {
            self.app().toast("Select a row first");
            return;
        };
        let Some(row) = self.panel_rows().get(index).cloned() else {
            return;
        };
        // Every value is validated before the first write, so an invalid field
        // cannot leave a partially applied save behind.
        let changes = match self.fields.changes(&row) {
            Ok(changes) => changes,
            Err(message) => {
                self.app().report("Cannot save row", &message);
                return;
            }
        };
        if changes.is_empty() {
            self.app().toast("Nothing changed");
            return;
        }
        // One write for the whole save, so one backup holds the pre-save file.
        let fields: Vec<(&str, &str)> = changes
            .iter()
            .map(|change| match change {
                RowChange::Scalar(field, value) | RowChange::Raw(field, value) => {
                    (*field, value.as_str())
                }
            })
            .collect();
        match integrations::apply_row_fields_checked(
            self.app().runner.as_ref(),
            &self.path,
            panel,
            index,
            &fields,
        ) {
            Ok(()) => {
                self.reload();
                self.app()
                    .toast(format!("Row {index}: {} field(s) saved", fields.len()));
            }
            Err(err) => {
                // Keep the form's edits: only the selector and list are
                // refreshed, so a retry compares against what was written.
                self.refresh_list();
                self.app().report("Cannot save row", &err.to_string());
            }
        }
    }
}

/// One pending row edit: a scalar field or structured JSON text, both applied
/// by `apply_row_fields`.
enum RowChange {
    Scalar(&'static str, String),
    Raw(&'static str, String),
}

/// The editable fields of one row, as fixed widgets updated on selection.
struct RowFields {
    rows: Vec<adw::PreferencesRow>,
    label: adw::EntryRow,
    icon: adw::EntryRow,
    command: adw::EntryRow,
    separator: adw::SwitchRow,
    workspaces: adw::EntryRow,
    apps: adw::EntryRow,
    module: adw::EntryRow,
    click: adw::EntryRow,
    scroll_up: adw::EntryRow,
    scroll_down: adw::EntryRow,
}

impl RowFields {
    fn new(group: &adw::PreferencesGroup) -> Self {
        let entry = |title: &str, subtitle: &str| {
            let row = adw::EntryRow::new();
            row.set_title(title);
            row.set_tooltip_text(Some(subtitle));
            group.add(&row);
            row
        };
        let label = entry("Label", "Text drawn in the panel.");
        let icon = entry("Icon", "Optional glyph drawn before the label.");
        let command = entry("Command", "v1 click command; empty removes it.");
        let separator = adw::SwitchRow::new();
        separator.set_title("Separator");
        separator.set_subtitle("Draw a divider instead of a label.");
        group.add(&separator);
        let workspaces = entry(
            "Workspaces",
            "Comma-separated names or a JSON array; empty shows everywhere.",
        );
        let apps = entry(
            "Apps",
            "Comma-separated app ids or a JSON array; empty shows for every app.",
        );
        let module = entry("Module", "Module spec as JSON, e.g. {\"kind\": \"clock\"}.");
        let click = entry("Click", "Click action as JSON.");
        let scroll_up = entry("Scroll up", "Scroll-up action as JSON.");
        let scroll_down = entry("Scroll down", "Scroll-down action as JSON.");

        let rows = vec![
            label.clone().upcast::<adw::PreferencesRow>(),
            icon.clone().upcast(),
            command.clone().upcast(),
            separator.clone().upcast(),
            workspaces.clone().upcast(),
            apps.clone().upcast(),
            module.clone().upcast(),
            click.clone().upcast(),
            scroll_up.clone().upcast(),
            scroll_down.clone().upcast(),
        ];
        Self {
            rows,
            label,
            icon,
            command,
            separator,
            workspaces,
            apps,
            module,
            click,
            scroll_up,
            scroll_down,
        }
    }

    fn set_sensitive(&self, sensitive: bool) {
        for row in &self.rows {
            row.set_sensitive(sensitive);
        }
    }

    /// Empties every field, for when no row is selected.
    fn clear(&self) {
        self.label.set_text("");
        self.icon.set_text("");
        self.command.set_text("");
        self.separator.set_active(false);
        self.workspaces.set_text("");
        self.apps.set_text("");
        self.module.set_text("");
        self.click.set_text("");
        self.scroll_up.set_text("");
        self.scroll_down.set_text("");
    }

    fn fill(&self, row: &Value) {
        self.label.set_text(&string_field(row, "label"));
        self.icon.set_text(&string_field(row, "icon"));
        self.command.set_text(&string_field(row, "command"));
        self.separator.set_active(
            row.get("separator")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        );
        self.workspaces.set_text(&list_text(row.get("workspaces")));
        self.apps.set_text(&list_text(row.get("apps")));
        self.module.set_text(&raw_text(row.get("module")));
        self.click.set_text(&raw_text(row.get("click")));
        self.scroll_up.set_text(&raw_text(row.get("scroll_up")));
        self.scroll_down.set_text(&raw_text(row.get("scroll_down")));
    }

    /// The `(field, value)` pairs that differ from the loaded row, or the first
    /// validation error.
    ///
    /// Values are trimmed like the integration writer does. Every value is
    /// checked here so a save is all-or-nothing.
    fn changes(&self, row: &Value) -> Result<Vec<RowChange>, String> {
        let mut changes = Vec::new();
        push_scalar(
            &mut changes,
            "label",
            string_field(row, "label"),
            self.label.text().to_string(),
        );
        push_scalar(
            &mut changes,
            "icon",
            string_field(row, "icon"),
            self.icon.text().to_string(),
        );
        push_scalar(
            &mut changes,
            "command",
            string_field(row, "command"),
            self.command.text().to_string(),
        );
        push_scalar(
            &mut changes,
            "separator",
            row.get("separator")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                .to_string(),
            self.separator.is_active().to_string(),
        );

        let workspaces = self.workspaces.text().to_string();
        validate_list("workspaces", workspaces.trim())?;
        push_scalar(
            &mut changes,
            "workspaces",
            list_text(row.get("workspaces")),
            workspaces,
        );
        let apps = self.apps.text().to_string();
        validate_list("apps", apps.trim())?;
        push_scalar(&mut changes, "apps", list_text(row.get("apps")), apps);

        push_raw(
            &mut changes,
            "module",
            raw_text(row.get("module")),
            self.module.text().to_string(),
        )?;
        push_raw(
            &mut changes,
            "click",
            raw_text(row.get("click")),
            self.click.text().to_string(),
        )?;
        push_raw(
            &mut changes,
            "scroll_up",
            raw_text(row.get("scroll_up")),
            self.scroll_up.text().to_string(),
        )?;
        push_raw(
            &mut changes,
            "scroll_down",
            raw_text(row.get("scroll_down")),
            self.scroll_down.text().to_string(),
        )?;
        Ok(changes)
    }
}

fn push_scalar(changes: &mut Vec<RowChange>, field: &'static str, old: String, new: String) {
    let new = new.trim().to_owned();
    if old != new {
        changes.push(RowChange::Scalar(field, new));
    }
}

/// A structured field: the text must parse as JSON before anything is written.
/// Empty text (or `null`) removes the key.
fn push_raw(
    changes: &mut Vec<RowChange>,
    field: &'static str,
    old: String,
    new: String,
) -> Result<(), String> {
    let new = new.trim().to_owned();
    if old == new {
        return Ok(());
    }
    if !new.is_empty() {
        serde_json::from_str::<Value>(&new)
            .map_err(|err| format!("`{field}` must be valid JSON: {err}"))?;
    }
    changes.push(RowChange::Raw(field, new));
    Ok(())
}

/// Checks a `workspaces`/`apps` entry that looks like a JSON array, like the
/// integration writer will.
fn validate_list(field: &str, text: &str) -> Result<(), String> {
    if !text.starts_with('[') {
        return Ok(());
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|err| format!("`{field}` must be a JSON array of strings: {err}"))?;
    let items = value
        .as_array()
        .ok_or_else(|| format!("`{field}` must be a JSON array of strings"))?;
    if items.iter().any(|item| !item.is_string()) {
        return Err(format!("`{field}` must contain only strings"));
    }
    Ok(())
}

fn string_field(row: &Value, field: &str) -> String {
    row.get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The text shown for a list field: its JSON array, or the stored value.
fn list_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Array(items)) => serde_json::to_string(items).unwrap_or_default(),
        Some(value) => value.to_string(),
        None => String::new(),
    }
}

/// The text shown for a structured field: compact JSON, empty when absent.
fn raw_text(value: Option<&Value>) -> String {
    value.map(Value::to_string).unwrap_or_default()
}

/// The module kind of a row, for the list summary.
fn module_kind(row: &Value) -> Option<String> {
    match row.get("module")? {
        Value::Object(module) => Some(
            module
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("custom")
                .to_owned(),
        ),
        Value::String(kind) => Some(kind.clone()),
        _ => None,
    }
}

fn row_title(index: usize, row: &Value) -> String {
    let label = string_field(row, "label");
    let name = if !label.is_empty() {
        label
    } else if row
        .get("separator")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        "Separator".to_owned()
    } else if let Some(kind) = module_kind(row) {
        format!("{kind} module")
    } else {
        "(empty)".to_owned()
    };
    format!("Row {index} · {name}")
}

fn row_summary(row: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if row
        .get("separator")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        parts.push("separator".to_owned());
    }
    if let Some(kind) = module_kind(row) {
        parts.push(format!("{kind} module"));
    }
    for (key, label) in [
        ("click", "click"),
        ("scroll_up", "scroll up"),
        ("scroll_down", "scroll down"),
    ] {
        if row.get(key).is_some() {
            parts.push(format!("{label} action"));
        }
    }
    for (key, label) in [("workspaces", "workspace filter"), ("apps", "app filter")] {
        if let Some(items) = row.get(key).and_then(Value::as_array) {
            parts.push(format!("{label} ({})", items.len()));
        }
    }
    if parts.is_empty() {
        parts.push("no actions".to_owned());
    }
    parts.join(" · ")
}

/// The connector choices of an output form. The first leaves the stored side
/// unchanged: the output writer cannot unset it.
const OUTPUT_SIDES: [&str; 5] = ["(unset)", "left", "right", "top", "bottom"];

/// The text shown for an output override's raw `theme`: compact JSON, empty
/// when the key is absent (`Null`, the view's default).
fn theme_text(theme: &Value) -> String {
    if theme.is_null() {
        String::new()
    } else {
        theme.to_string()
    }
}

/// The Outputs tab: one form per output override.
///
/// Every form saves only its changed fields through the output writer and can
/// remove all overrides for its output. The forms are built from the file once;
/// a saved form compares the next save against what was written.
fn outputs_editor(app: &Rc<App>, path: &Path, page: &adw::PreferencesPage) {
    let config = match integrations::read_sidepanels_full(path) {
        Ok(Some(config)) => config,
        Ok(None) => {
            let group = widgets::group("Outputs", Some("Per-output panel overrides."));
            group.add(&widgets::info_row(
                "No config file",
                "Use Init default config above to write one, then reload this page.",
            ));
            page.add(&group);
            return;
        }
        Err(err) => {
            let group = widgets::group("Outputs", Some("Per-output panel overrides."));
            let row = app.error_row("Cannot read configuration", &err.to_string());
            row.add_css_class("error");
            group.add(&row);
            page.add(&group);
            return;
        }
    };
    if config.outputs.is_empty() {
        let group = widgets::group(
            "Outputs",
            Some("Per-output panel overrides, keyed by connector name."),
        );
        group.add(&widgets::info_row(
            "No output overrides",
            "Add an entry under `outputs` in the Advanced JSON editor to override a panel per output.",
        ));
        page.add(&group);
        return;
    }
    for (output, overrides) in config.outputs {
        page.add(&output_form(app, path, page, &output, overrides));
    }
}

/// One output's override form, with Save and Remove actions.
fn output_form(
    app: &Rc<App>,
    path: &Path,
    page: &adw::PreferencesPage,
    output: &str,
    overrides: SidepanelsOverrides,
) -> adw::PreferencesGroup {
    let group = widgets::group(
        &format!("Output {output}"),
        Some("Applied to every panel on this output."),
    );
    let fields = Rc::new(OutputFields::new(&group, &overrides));
    let baseline = Rc::new(RefCell::new(overrides));
    {
        // A whole-app reload rebuilds this page; the guard makes it ask first
        // when a field holds an edit that was not saved.
        let fields = fields.clone();
        let baseline = baseline.clone();
        app.register_draft(Rc::new(move || match fields.changes(&baseline.borrow()) {
            Ok(changes) => !changes.is_empty(),
            Err(_) => true,
        }));
    }

    let actions = adw::ActionRow::new();
    actions.set_title("Output actions");
    actions.set_subtitle("Save the changed fields, or remove every override for this output.");
    let save = gtk::Button::with_label("Save output");
    save.add_css_class("suggested-action");
    save.set_valign(gtk::Align::Center);
    let remove = gtk::Button::with_label("Remove output");
    remove.set_valign(gtk::Align::Center);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    buttons.set_valign(gtk::Align::Center);
    buttons.append(&remove);
    buttons.append(&save);
    actions.add_suffix(&buttons);
    group.add(&actions);

    {
        // The app owns the page and the page owns this button, so the closure
        // holds weak handles to the app, the group and the page: any strong
        // one would close a reference cycle.
        let app = Rc::downgrade(app);
        let path = path.to_path_buf();
        let output = output.to_owned();
        let group = group.downgrade();
        let page = page.downgrade();
        remove.connect_clicked(move |_| {
            let Some(app) = app.upgrade() else {
                return;
            };
            let path = path.clone();
            let output = output.clone();
            let group = group.clone();
            let page = page.clone();
            app.clone().confirm(
                "Remove the output overrides?",
                &format!(
                    "Every override for {output} is deleted from {}; the panels themselves are not changed.",
                    path.display()
                ),
                "Remove overrides",
                move || match integrations::remove_output_override(&path, &output) {
                    Ok(()) => {
                        if let (Some(group), Some(page)) = (group.upgrade(), page.upgrade()) {
                            page.remove(&group);
                        }
                        app.toast(format!("Output {output} overrides removed"));
                    }
                    Err(err) => app.report("Cannot remove output overrides", &err.to_string()),
                },
            );
        });
    }
    {
        // Same as Remove: the button is part of the app's widget tree, so the
        // closure must not hold the app strongly.
        let app = Rc::downgrade(app);
        let path = path.to_path_buf();
        let output = output.to_owned();
        save.connect_clicked(move |_| {
            let Some(app) = app.upgrade() else {
                return;
            };
            let changes = match fields.changes(&baseline.borrow()) {
                Ok(changes) => changes,
                Err(message) => {
                    app.report("Cannot save output", &message);
                    return;
                }
            };
            if changes.is_empty() {
                app.toast("Nothing changed");
                return;
            }
            // One write for the whole save, so one backup holds the pre-save
            // file.
            let fields: Vec<(&str, &str)> = changes
                .iter()
                .map(|(field, value)| (*field, value.as_str()))
                .collect();
            if let Err(err) = integrations::apply_output_override_fields_checked(
                app.runner.as_ref(),
                &path,
                &output,
                &fields,
            ) {
                app.report("Cannot save output", &err.to_string());
                return;
            }
            // The next save must compare against what is stored now, not the
            // values this form was built with.
            if let Ok(Some(config)) = integrations::read_sidepanels_full(&path)
                && let Some(overrides) = config.outputs.get(&output)
            {
                *baseline.borrow_mut() = overrides.clone();
            }
            app.toast(format!("Output {output}: {} field(s) saved", fields.len()));
        });
    }
    group
}

/// The editable fields of one output override.
struct OutputFields {
    /// The side combo's entries: [`OUTPUT_SIDES`], plus the stored side when it
    /// is not one of them, so an unknown value is kept instead of rewritten.
    choices: Vec<String>,
    side: adw::ComboRow,
    width: adw::EntryRow,
    margin: adw::EntryRow,
    padding: adw::EntryRow,
    row_height: adw::EntryRow,
    title: adw::EntryRow,
    theme: adw::EntryRow,
}

impl OutputFields {
    fn new(group: &adw::PreferencesGroup, overrides: &SidepanelsOverrides) -> Self {
        let side = adw::ComboRow::new();
        side.set_title("Side");
        side.set_subtitle("Docked edge on this output; (unset) keeps the panel's own.");
        let mut choices: Vec<String> = OUTPUT_SIDES
            .iter()
            .map(|choice| (*choice).to_owned())
            .collect();
        let selected = match overrides.side.as_deref() {
            Some(stored) => match OUTPUT_SIDES.iter().position(|choice| *choice == stored) {
                Some(position) => position as u32,
                None => {
                    choices.push(format!("{stored} (unknown)"));
                    (choices.len() - 1) as u32
                }
            },
            None => 0,
        };
        let texts: Vec<&str> = choices.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&texts);
        side.set_model(Some(&model));
        side.set_selected(selected);
        group.add(&side);

        let entry = |title: &str, subtitle: &str, text: String| {
            let row = adw::EntryRow::new();
            row.set_title(title);
            row.set_tooltip_text(Some(subtitle));
            row.set_text(&text);
            group.add(&row);
            row
        };
        let number = |value: Option<u32>| value.map(|value| value.to_string()).unwrap_or_default();
        let width = entry(
            "Width",
            "Reserved width in pixels; empty keeps the panel's.",
            number(overrides.width),
        );
        let margin = entry(
            "Margin",
            "Outer margin in pixels; empty keeps the panel's.",
            number(overrides.margin),
        );
        let padding = entry(
            "Padding",
            "Inner padding in pixels; empty keeps the panel's.",
            number(overrides.padding),
        );
        let row_height = entry(
            "Row height",
            "Height of one row in pixels; empty keeps the panel's.",
            number(overrides.row_height),
        );
        let title = entry(
            "Title",
            "Panel title on this output; empty removes the override.",
            overrides.title.clone().unwrap_or_default(),
        );
        let theme = entry(
            "Theme",
            "Theme overrides as a JSON object; empty removes them.",
            theme_text(&overrides.theme),
        );
        Self {
            choices,
            side,
            width,
            margin,
            padding,
            row_height,
            title,
            theme,
        }
    }

    /// The `(field, value)` pairs that differ from the stored override, or the
    /// first validation error.
    ///
    /// Every value is checked before the first write, so a save never applies
    /// half of the form.
    fn changes(
        &self,
        overrides: &SidepanelsOverrides,
    ) -> Result<Vec<(&'static str, String)>, String> {
        let mut changes = Vec::new();
        match self
            .choices
            .get(self.side.selected() as usize)
            .map(String::as_str)
        {
            Some("(unset)") => {
                if overrides.side.is_some() {
                    return Err(
                        "`side` cannot be unset here; remove it in the JSON editor".to_owned()
                    );
                }
            }
            Some(choice) => {
                let choice = choice.strip_suffix(" (unknown)").unwrap_or(choice);
                if overrides.side.as_deref() != Some(choice) {
                    changes.push(("side", choice.to_owned()));
                }
            }
            None => {}
        }
        let mut push_number =
            |field: &'static str, old: Option<u32>, entry: &adw::EntryRow| -> Result<(), String> {
                let text = entry.text().trim().to_owned();
                if text.is_empty() {
                    if old.is_some() {
                        return Err(format!(
                            "`{field}` cannot be cleared here; remove it in the JSON editor"
                        ));
                    }
                    return Ok(());
                }
                let value: u32 = text.parse().map_err(|_| {
                    format!("`{field}` must be a 32-bit unsigned integer, got `{text}`")
                })?;
                if old != Some(value) {
                    changes.push((field, text));
                }
                Ok(())
            };
        push_number("width", overrides.width, &self.width)?;
        push_number("margin", overrides.margin, &self.margin)?;
        push_number("padding", overrides.padding, &self.padding)?;
        push_number("row_height", overrides.row_height, &self.row_height)?;

        let title = self.title.text().trim().to_owned();
        if overrides.title.as_deref().unwrap_or("") != title.as_str() {
            changes.push(("title", title));
        }
        let theme = self.theme.text().trim().to_owned();
        if theme_text(&overrides.theme) != theme {
            if !theme.is_empty() {
                let value: Value = serde_json::from_str(&theme)
                    .map_err(|err| format!("`theme` must be valid JSON: {err}"))?;
                if !value.is_object() {
                    return Err("`theme` must be a JSON object".to_owned());
                }
            }
            changes.push(("theme", theme));
        }
        Ok(changes)
    }
}

#[derive(Clone, Copy)]
enum ProfileAction {
    Rename,
    Activate,
    Delete,
}

/// The Profiles tab: the named layouts, with create, rename, activate and
/// delete.
///
/// The list is re-read from the file after every change. Activate writes the
/// config default (`active_profile`) only; the running layout is switched from
/// the Layouts tab.
fn profiles_editor(app: &Rc<App>, path: &Path) -> Vec<adw::PreferencesGroup> {
    let list = widgets::group(
        "Profiles",
        Some("Named panel layouts. Select one to rename, activate or delete it."),
    );
    let form = widgets::group(
        "Edit profile",
        Some("Changes are written to the config file with a timestamped backup."),
    );
    let create = widgets::group(
        "New profile",
        Some("A new profile starts from the default panels."),
    );
    let config = match integrations::read_sidepanels_full(path) {
        Ok(Some(config)) => config,
        Ok(None) => {
            list.add(&widgets::info_row(
                "No config file",
                "Use Init default config above to write one, then reload this page.",
            ));
            return vec![list];
        }
        Err(err) => {
            let row = app.error_row("Cannot read configuration", &err.to_string());
            row.add_css_class("error");
            list.add(&row);
            return vec![list];
        }
    };

    let name = adw::EntryRow::new();
    name.set_title("Name");
    name.set_tooltip_text(Some("New name for the selected profile (Rename)."));
    form.add(&name);

    let actions_row = adw::ActionRow::new();
    actions_row.set_title("Profile actions");
    actions_row.set_subtitle(
        "Activate sets the config default; apply it from the Layouts tab to switch the running layout.",
    );
    let rename = gtk::Button::with_label("Rename");
    let activate = gtk::Button::with_label("Activate");
    let delete = gtk::Button::with_label("Delete");
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_valign(gtk::Align::Center);
    for button in [&rename, &activate, &delete] {
        actions.append(button);
    }
    actions_row.add_suffix(&actions);
    form.add(&actions_row);

    let new_name = adw::EntryRow::new();
    new_name.set_title("New profile");
    new_name.set_tooltip_text(Some("Name for the created profile."));
    create.add(&new_name);
    let create_row = widgets::info_row(
        "Create profile",
        "Copy the default panels into a new profile.",
    );
    let create_button = gtk::Button::with_label("Create profile");
    create_button.add_css_class("suggested-action");
    create_button.set_valign(gtk::Align::Center);
    create_row.add_suffix(&create_button);
    create.add(&create_row);

    let selected = config.profiles.keys().next().cloned();
    let editor = Rc::new(ProfilesEditor {
        app: Rc::downgrade(app),
        path: path.to_path_buf(),
        profiles: RefCell::new(config.profiles),
        active: RefCell::new(config.active_profile),
        selected: RefCell::new(selected),
        list: list.clone(),
        list_rows: RefCell::new(Vec::new()),
        name,
        new_name: new_name.clone(),
        rename,
        activate,
        delete,
    });
    {
        // The create group is not owned by the editor, so this closure may
        // keep it alive; the rows and buttons it owns use weak handles.
        let editor = editor.clone();
        create_button.connect_clicked(move |_| editor.create());
    }
    for (button, action) in [
        (&editor.rename, ProfileAction::Rename),
        (&editor.activate, ProfileAction::Activate),
        (&editor.delete, ProfileAction::Delete),
    ] {
        let editor = Rc::downgrade(&editor);
        button.connect_clicked(move |_| {
            let Some(editor) = editor.upgrade() else {
                return;
            };
            match action {
                ProfileAction::Rename => editor.rename_selected(),
                ProfileAction::Activate => editor.activate_selected(),
                ProfileAction::Delete => editor.delete_selected(),
            }
        });
    }
    {
        // A whole-app reload rebuilds this page; the guard makes it ask first.
        let editor = editor.clone();
        app.register_draft(Rc::new(move || editor.dirty()));
    }
    editor.render();
    vec![list, form, create]
}

/// Shared state of the profile list and form.
struct ProfilesEditor {
    /// Weak: the editor is owned by a widget closure in the app's tree, and a
    /// strong app handle here would close the cycle back to that tree.
    app: Weak<App>,
    path: PathBuf,
    profiles: RefCell<BTreeMap<String, Vec<SidepanelsPanel>>>,
    active: RefCell<Option<String>>,
    selected: RefCell<Option<String>>,
    list: adw::PreferencesGroup,
    list_rows: RefCell<Vec<adw::ActionRow>>,
    name: adw::EntryRow,
    /// The "New profile" entry: typed text is an unsaved draft too.
    new_name: adw::EntryRow,
    rename: gtk::Button,
    activate: gtk::Button,
    delete: gtk::Button,
}

impl ProfilesEditor {
    fn app(&self) -> Rc<App> {
        self.app
            .upgrade()
            .expect("a settings widget can only act while its window exists")
    }

    fn render(self: &Rc<Self>) {
        self.render_list();
        self.render_form();
    }

    /// Rebuilds the profile rows from the stored profiles.
    fn render_list(self: &Rc<Self>) {
        for row in self.list_rows.borrow_mut().drain(..) {
            self.list.remove(&row);
        }
        let entries: Vec<(String, usize)> = self
            .profiles
            .borrow()
            .iter()
            .map(|(name, panels)| (name.clone(), panels.len()))
            .collect();
        for (name, panels) in entries {
            let editor = Rc::downgrade(self);
            let selected_name = name.clone();
            let row = widgets::action_row(
                &format!("Profile {name}"),
                &format!("{panels} panel(s)"),
                "view-grid-symbolic",
                move || {
                    if let Some(editor) = editor.upgrade() {
                        editor.select(&selected_name);
                    }
                },
            );
            if self.active.borrow().as_deref() == Some(name.as_str()) {
                row.add_suffix(&widgets::pill("Active", widgets::Tone::Ok));
            }
            if self.selected.borrow().as_deref() == Some(name.as_str()) {
                row.add_suffix(&widgets::pill("Editing", widgets::Tone::Neutral));
            }
            self.list.add(&row);
            self.list_rows.borrow_mut().push(row);
        }
    }

    fn render_form(&self) {
        let selected = self.selected.borrow().clone();
        self.name.set_text(selected.as_deref().unwrap_or_default());
        for button in [&self.rename, &self.activate, &self.delete] {
            button.set_sensitive(selected.is_some());
        }
    }

    fn select(self: &Rc<Self>, name: &str) {
        if self.selected.borrow().as_deref() == Some(name) {
            return;
        }
        let this = self.clone();
        let name = name.to_owned();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.select_now(&name)),
        );
    }

    fn select_now(self: &Rc<Self>, name: &str) {
        *self.selected.borrow_mut() = Some(name.to_owned());
        self.render();
    }

    /// Whether the name entry is an unsaved rename of the selected profile, or
    /// the "New profile" entry holds a name that was not created yet.
    fn dirty(&self) -> bool {
        !self.new_name.text().trim().is_empty()
            || self
                .selected
                .borrow()
                .as_deref()
                .is_some_and(|name| self.name.text().trim() != name)
    }

    /// Re-reads the file and renders it, clamping the selection.
    fn reload(self: &Rc<Self>) {
        match integrations::read_sidepanels_full(&self.path) {
            Ok(Some(config)) => {
                *self.profiles.borrow_mut() = config.profiles;
                *self.active.borrow_mut() = config.active_profile;
                let current = self.selected.borrow().clone();
                let selected = current
                    .filter(|name| self.profiles.borrow().contains_key(name))
                    .or_else(|| self.profiles.borrow().keys().next().cloned());
                *self.selected.borrow_mut() = selected;
                self.render();
            }
            Ok(None) => {
                self.profiles.borrow_mut().clear();
                *self.active.borrow_mut() = None;
                *self.selected.borrow_mut() = None;
                self.render();
            }
            Err(err) => self
                .app()
                .report("Cannot read configuration", &err.to_string()),
        }
    }

    fn rename_selected(self: &Rc<Self>) {
        let Some(old) = self.selected.borrow().clone() else {
            self.app().toast("Select a profile first");
            return;
        };
        let new = self.name.text().trim().to_owned();
        if new == old {
            self.app().toast("Nothing changed");
            return;
        }
        match integrations::rename_profile(self.app().runner.as_ref(), &self.path, &old, &new) {
            Ok(()) => {
                *self.selected.borrow_mut() = Some(new.clone());
                self.reload();
                self.app().toast(format!("Profile renamed to {new}"));
            }
            Err(err) => self.app().report("Cannot rename profile", &err.to_string()),
        }
    }

    fn activate_selected(self: &Rc<Self>) {
        let Some(name) = self.selected.borrow().clone() else {
            self.app().toast("Select a profile first");
            return;
        };
        match integrations::activate_profile(self.app().runner.as_ref(), &self.path, &name) {
            Ok(()) => {
                self.reload();
                self.app().toast(format!(
                    "Profile {name} is now the config default; apply it from the Layouts tab"
                ));
            }
            Err(err) => self
                .app()
                .report("Cannot activate profile", &err.to_string()),
        }
    }

    fn delete_selected(self: &Rc<Self>) {
        let Some(name) = self.selected.borrow().clone() else {
            self.app().toast("Select a profile first");
            return;
        };
        let app = self.app();
        let runner = app.runner.clone();
        let editor = Rc::downgrade(self);
        let path = self.path.clone();
        self.app().confirm(
            "Delete the profile?",
            &format!(
                "Profile {name} is removed from {}; its panels are deleted.",
                path.display()
            ),
            "Delete profile",
            move || match integrations::delete_profile(runner.as_ref(), &path, &name) {
                Ok(()) => {
                    if let Some(editor) = editor.upgrade() {
                        *editor.selected.borrow_mut() = None;
                        editor.reload();
                    }
                    app.toast(format!("Profile {name} deleted"));
                }
                Err(err) => app.report("Cannot delete profile", &err.to_string()),
            },
        );
    }

    fn create(self: &Rc<Self>) {
        let name = self.new_name.text().trim().to_owned();
        match integrations::create_profile(self.app().runner.as_ref(), &self.path, &name) {
            Ok(()) => {
                // The entry is no longer a draft once its name is created.
                self.new_name.set_text("");
                *self.selected.borrow_mut() = Some(name.clone());
                self.reload();
                self.app().toast(format!("Profile {name} created"));
            }
            Err(err) => self.app().report("Cannot create profile", &err.to_string()),
        }
    }
}

/// The show/hide/order list of a rule as text: its JSON array, or empty.
fn rule_list_text(items: &[String]) -> String {
    if items.is_empty() {
        String::new()
    } else {
        serde_json::to_string(items).unwrap_or_default()
    }
}

fn rule_title(index: usize, rule: &SidepanelsRule) -> String {
    let app = if rule.app.is_empty() {
        "(any app)"
    } else {
        rule.app.as_str()
    };
    format!("Rule {index} · {app}")
}

fn rule_summary(rule: &SidepanelsRule) -> String {
    let mut parts = Vec::new();
    if let Some(workspace) = &rule.workspace {
        parts.push(format!("workspace {workspace}"));
    }
    for (label, items) in [
        ("show", &rule.show),
        ("hide", &rule.hide),
        ("order", &rule.order),
    ] {
        if !items.is_empty() {
            parts.push(format!("{label} {}", items.len()));
        }
    }
    if parts.is_empty() {
        parts.push("matches every app".to_owned());
    }
    parts.join(" · ")
}

/// The Rules tab: a rule list and one form for the selected rule.
///
/// Every edit goes through the rule writers, which patch the JSON file
/// atomically and keep unknown fields; the list and form are then re-read from
/// the file so they always show what was stored.
fn rules_editor(app: &Rc<App>, path: &Path) -> Vec<adw::PreferencesGroup> {
    let list = widgets::group(
        "Rules",
        Some("Show, hide or reorder rows per app or workspace. Select a rule to edit it."),
    );
    let form = widgets::group(
        "Edit rule",
        Some("Saved fields are written to the config file with a timestamped backup."),
    );
    let config = match integrations::read_sidepanels_full(path) {
        Ok(Some(config)) => config,
        Ok(None) => {
            list.add(&widgets::info_row(
                "No config file",
                "Use Init default config above to write one, then reload this page.",
            ));
            return vec![list];
        }
        Err(err) => {
            let row = app.error_row("Cannot read configuration", &err.to_string());
            row.add_css_class("error");
            list.add(&row);
            return vec![list];
        }
    };

    let fields = RuleFields::new(&form);

    let add = gtk::Button::with_label("Add rule");
    let remove = gtk::Button::with_label("Remove rule");
    let actions_row = adw::ActionRow::new();
    actions_row.set_title("Rule actions");
    actions_row.set_subtitle("Add a rule or remove the selected one.");
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_valign(gtk::Align::Center);
    for button in [&add, &remove] {
        actions.append(button);
    }
    actions_row.add_suffix(&actions);
    list.add(&actions_row);

    let save_row = widgets::info_row(
        "Save rule",
        "Write the changed fields; unchanged fields are left alone.",
    );
    let save = gtk::Button::with_label("Save rule");
    save.add_css_class("suggested-action");
    save.set_valign(gtk::Align::Center);
    save_row.add_suffix(&save);
    form.add(&save_row);

    let rules = config.rules;
    let selected = (!rules.is_empty()).then_some(0);
    let editor = Rc::new(RulesEditor {
        app: Rc::downgrade(app),
        path: path.to_path_buf(),
        rules: RefCell::new(rules),
        selected: Cell::new(selected),
        list: list.clone(),
        list_rows: RefCell::new(Vec::new()),
        actions_row,
        fields,
        remove: remove.clone(),
    });
    {
        // The Add button lives in the actions row the editor owns, so a strong
        // handle here would be a cycle. Save is not owned by the editor and is
        // the handle that keeps it alive.
        let editor = Rc::downgrade(&editor);
        add.connect_clicked(move |_| {
            if let Some(editor) = editor.upgrade() {
                editor.add();
            }
        });
    }
    {
        let editor = Rc::downgrade(&editor);
        remove.connect_clicked(move |_| {
            let Some(editor) = editor.upgrade() else {
                return;
            };
            editor.remove();
        });
    }
    {
        // The Save row is outside every widget the editor owns, so this strong
        // handle is the editor's owner rather than a cycle.
        let editor = editor.clone();
        save.connect_clicked(move |_| editor.save());
    }
    {
        // A whole-app reload rebuilds this page; the guard makes it ask first.
        let editor = editor.clone();
        app.register_draft(Rc::new(move || editor.dirty()));
    }
    editor.render();
    vec![list, form]
}

/// Shared state of the rule list and form.
struct RulesEditor {
    /// Weak: the editor is owned by a widget closure in the app's tree, and a
    /// strong app handle here would close the cycle back to that tree.
    app: Weak<App>,
    path: PathBuf,
    rules: RefCell<Vec<SidepanelsRule>>,
    selected: Cell<Option<usize>>,
    list: adw::PreferencesGroup,
    list_rows: RefCell<Vec<adw::ActionRow>>,
    actions_row: adw::ActionRow,
    fields: RuleFields,
    remove: gtk::Button,
}

impl RulesEditor {
    fn app(&self) -> Rc<App> {
        self.app
            .upgrade()
            .expect("a settings widget can only act while its window exists")
    }

    fn render(self: &Rc<Self>) {
        self.render_list();
        self.render_form();
        self.update_actions();
    }

    /// Rebuilds the rule rows from the stored rules.
    fn render_list(self: &Rc<Self>) {
        for row in self.list_rows.borrow_mut().drain(..) {
            self.list.remove(&row);
        }
        self.list.remove(&self.actions_row);
        {
            let rules = self.rules.borrow();
            for (index, rule) in rules.iter().enumerate() {
                let editor = Rc::downgrade(self);
                let row = widgets::action_row(
                    &rule_title(index, rule),
                    &rule_summary(rule),
                    "view-filter-symbolic",
                    move || {
                        if let Some(editor) = editor.upgrade() {
                            editor.select(index);
                        }
                    },
                );
                if self.selected.get() == Some(index) {
                    row.add_suffix(&widgets::pill("Editing", widgets::Tone::Ok));
                }
                self.list.add(&row);
                self.list_rows.borrow_mut().push(row);
            }
        }
        self.list.add(&self.actions_row);
    }

    /// Loads the selected rule into the form (or empties it).
    fn render_form(&self) {
        let rule = self
            .selected
            .get()
            .and_then(|index| self.rules.borrow().get(index).cloned());
        match rule {
            Some(rule) => {
                self.fields.set_sensitive(true);
                self.fields.fill(&rule);
            }
            None => {
                self.fields.clear();
                self.fields.set_sensitive(false);
            }
        }
    }

    fn update_actions(&self) {
        self.remove.set_sensitive(self.selected.get().is_some());
    }

    fn select(self: &Rc<Self>, index: usize) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.select_now(index)),
        );
    }

    fn select_now(self: &Rc<Self>, index: usize) {
        self.selected.set(Some(index));
        self.render();
    }

    /// Whether the form holds edits the selected rule does not have.
    fn dirty(&self) -> bool {
        self.selected
            .get()
            .and_then(|index| self.rules.borrow().get(index).cloned())
            .is_some_and(
                |rule| !matches!(self.fields.changes(&rule), Ok(changes) if changes.is_empty()),
            )
    }

    /// Re-reads the file and renders it, clamping the selection.
    fn reload(self: &Rc<Self>) {
        self.refresh_list();
        self.render_form();
    }

    /// Re-reads the file into the list and actions only, leaving the form's
    /// edits: a failed save uses this so nothing typed is discarded.
    fn refresh_list(self: &Rc<Self>) {
        match integrations::read_sidepanels_full(&self.path) {
            Ok(Some(config)) => {
                let count = config.rules.len();
                *self.rules.borrow_mut() = config.rules;
                let selected = if count == 0 {
                    None
                } else {
                    Some(self.selected.get().unwrap_or(0).min(count - 1))
                };
                self.selected.set(selected);
                self.render_list();
                self.update_actions();
            }
            Ok(None) => {
                self.rules.borrow_mut().clear();
                self.selected.set(None);
                self.render_list();
                self.update_actions();
            }
            Err(err) => self
                .app()
                .report("Cannot read configuration", &err.to_string()),
        }
    }

    fn add(self: &Rc<Self>) {
        let this = self.clone();
        confirm_discard(&self.app(), self.dirty(), Rc::new(move || this.add_now()));
    }

    fn add_now(self: &Rc<Self>) {
        match integrations::add_rule(self.app().runner.as_ref(), &self.path) {
            Ok(index) => {
                self.selected.set(Some(index));
                self.reload();
                self.app().toast(format!("Rule {index} added"));
            }
            Err(err) => self.app().report("Cannot add rule", &err.to_string()),
        }
    }

    fn remove(self: &Rc<Self>) {
        let this = self.clone();
        confirm_discard(
            &self.app(),
            self.dirty(),
            Rc::new(move || this.remove_now()),
        );
    }

    fn remove_now(self: &Rc<Self>) {
        let Some(index) = self.selected.get() else {
            return;
        };
        match integrations::remove_rule(self.app().runner.as_ref(), &self.path, index) {
            Ok(()) => {
                self.selected.set(None);
                self.reload();
                self.app().toast(format!("Rule {index} removed"));
            }
            Err(err) => self.app().report("Cannot remove rule", &err.to_string()),
        }
    }

    fn save(self: &Rc<Self>) {
        let Some(index) = self.selected.get() else {
            self.app().toast("Select a rule first");
            return;
        };
        let Some(rule) = self.rules.borrow().get(index).cloned() else {
            return;
        };
        // Every value is validated before the first write, so an invalid field
        // cannot leave a partially applied save behind.
        let changes = match self.fields.changes(&rule) {
            Ok(changes) => changes,
            Err(message) => {
                self.app().report("Cannot save rule", &message);
                return;
            }
        };
        if changes.is_empty() {
            self.app().toast("Nothing changed");
            return;
        }
        // One write for the whole save, so one backup holds the pre-save file.
        let fields: Vec<(&str, &str)> = changes
            .iter()
            .map(|(field, value)| (*field, value.as_str()))
            .collect();
        match integrations::apply_rule_fields(
            self.app().runner.as_ref(),
            &self.path,
            index,
            &fields,
        ) {
            Ok(()) => {
                self.reload();
                self.app()
                    .toast(format!("Rule {index}: {} field(s) saved", fields.len()));
            }
            Err(err) => {
                // Keep the form's edits: only the list is refreshed, so a
                // retry compares against what was actually written.
                self.refresh_list();
                self.app().report("Cannot save rule", &err.to_string());
            }
        }
    }
}

/// The editable fields of one rule, as fixed widgets updated on selection.
struct RuleFields {
    rows: Vec<adw::PreferencesRow>,
    app: adw::EntryRow,
    workspace: adw::EntryRow,
    show: adw::EntryRow,
    hide: adw::EntryRow,
    order: adw::EntryRow,
}

impl RuleFields {
    fn new(group: &adw::PreferencesGroup) -> Self {
        let entry = |title: &str, subtitle: &str| {
            let row = adw::EntryRow::new();
            row.set_title(title);
            row.set_tooltip_text(Some(subtitle));
            group.add(&row);
            row
        };
        let app = entry("App", "App id or glob; empty matches every app.");
        let workspace = entry(
            "Workspace",
            "Workspace name; empty matches every workspace.",
        );
        let show = entry(
            "Show",
            "Rows to show: comma-separated names or a JSON array; empty removes the key.",
        );
        let hide = entry(
            "Hide",
            "Rows to hide: comma-separated names or a JSON array; empty removes the key.",
        );
        let order = entry(
            "Order",
            "Row order: comma-separated names or a JSON array; empty removes the key.",
        );
        let rows = vec![
            app.clone().upcast::<adw::PreferencesRow>(),
            workspace.clone().upcast(),
            show.clone().upcast(),
            hide.clone().upcast(),
            order.clone().upcast(),
        ];
        Self {
            rows,
            app,
            workspace,
            show,
            hide,
            order,
        }
    }

    fn set_sensitive(&self, sensitive: bool) {
        for row in &self.rows {
            row.set_sensitive(sensitive);
        }
    }

    /// Empties every field, for when no rule is selected.
    fn clear(&self) {
        for entry in [
            &self.app,
            &self.workspace,
            &self.show,
            &self.hide,
            &self.order,
        ] {
            entry.set_text("");
        }
    }

    fn fill(&self, rule: &SidepanelsRule) {
        self.app.set_text(&rule.app);
        self.workspace
            .set_text(rule.workspace.as_deref().unwrap_or_default());
        self.show.set_text(&rule_list_text(&rule.show));
        self.hide.set_text(&rule_list_text(&rule.hide));
        self.order.set_text(&rule_list_text(&rule.order));
    }

    /// The `(field, value)` pairs that differ from the loaded rule, or the
    /// first validation error.
    fn changes(&self, rule: &SidepanelsRule) -> Result<Vec<(&'static str, String)>, String> {
        let mut changes = Vec::new();
        push_change(
            &mut changes,
            "app",
            rule.app.clone(),
            self.app.text().to_string(),
        );
        push_change(
            &mut changes,
            "workspace",
            rule.workspace.clone().unwrap_or_default(),
            self.workspace.text().to_string(),
        );
        for (field, old, entry) in [
            ("show", rule_list_text(&rule.show), &self.show),
            ("hide", rule_list_text(&rule.hide), &self.hide),
            ("order", rule_list_text(&rule.order), &self.order),
        ] {
            let text = entry.text().trim().to_owned();
            validate_list(field, &text)?;
            push_change(&mut changes, field, old, text);
        }
        Ok(changes)
    }
}

/// Records a trimmed field when it differs from the stored text.
fn push_change(
    changes: &mut Vec<(&'static str, String)>,
    field: &'static str,
    old: String,
    new: String,
) {
    let new = new.trim().to_owned();
    if old != new {
        changes.push((field, new));
    }
}

/// Actions for the `loom-sidepanels-stack` window manager.
fn stack_page(app: &Rc<App>) -> gtk::Widget {
    let page = widgets::preferences_page();
    let group = widgets::group(
        "Window stack",
        Some("Move and arrange windows in the side panels."),
    );
    let rows: [(&str, &str, &str, &[&str]); 11] = [
        (
            "Toggle focused window in the left panel",
            "Put the focused window into the left stack, or take it out.",
            "Left panel",
            &["toggle-window", "left"],
        ),
        (
            "Toggle focused window in the right panel",
            "Put the focused window into the right stack, or take it out.",
            "Right panel",
            &["toggle-window", "right"],
        ),
        (
            "Send focused window to the center",
            "Remove it from the stack and return it to the tiling tape.",
            "Center",
            &["send", "center"],
        ),
        (
            "Flip the left stack",
            "Reverse the order of the windows in the left panel.",
            "Flip left",
            &["flip", "left"],
        ),
        (
            "Flip the right stack",
            "Reverse the order of the windows in the right panel.",
            "Flip right",
            &["flip", "right"],
        ),
        (
            "Focus the next left window",
            "Cycle focus through the left stack.",
            "Focus left",
            &["focus", "left"],
        ),
        (
            "Focus the next right window",
            "Cycle focus through the right stack.",
            "Focus right",
            &["focus", "right"],
        ),
        (
            "Re-stack both panels",
            "Recompute the layout for every tracked window.",
            "Reorder",
            &["reorder"],
        ),
        (
            "Close the focused window",
            "Close it and remove it from its panel.",
            "Close",
            &["close"],
        ),
        (
            "Hide or show the left panel",
            "Toggle the left panel without moving its windows.",
            "Left panel",
            &["toggle-visibility", "left"],
        ),
        (
            "Hide or show the right panel",
            "Toggle the right panel without moving its windows.",
            "Right panel",
            &["toggle-visibility", "right"],
        ),
    ];
    for (title, subtitle, label, args) in rows {
        let app = app.clone();
        group.add(&widgets::button_row(
            title,
            subtitle,
            label,
            false,
            move || {
                app.run_report("Window stack", move |runner| {
                    integrations::sidepanels_stack(runner, args).map_err(|err| err.to_string())
                });
            },
        ));
    }
    page.add(&group);
    page.upcast()
}
