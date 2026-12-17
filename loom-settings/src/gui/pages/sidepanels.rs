//! Side panels: config summary, validation and named layouts.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations;
use loom_settings::integrations::SidepanelsPanel;

use crate::gui::{App, widgets};

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let panels_page = widgets::preferences_page();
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
                        app.run_report("Default config written", move |runner| {
                            integrations::sidepanels_init(runner, &path)
                                .map_err(|err| err.to_string())
                        });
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
    let config_json = app.json_editor(
        &path,
        "Panel configuration",
        "Read by loom-sidepanels. Use Validate above for the schema.",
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

    let (tabs, _stack) = widgets::tabs_with_stack(vec![
        (
            "panels",
            "Panels",
            "sidebar-show-symbolic",
            panels_page.upcast(),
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
        app: app.clone(),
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
        // The Add and Save buttons are not owned by the editor, so their
        // closures can keep it alive; the list and the reorder buttons are,
        // so they hold weak handles to avoid a reference cycle.
        let editor = editor.clone();
        add.connect_clicked(move |_| editor.add());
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
        let editor = editor.clone();
        save.connect_clicked(move |_| editor.save());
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
    app: Rc<App>,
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
        self.selected.set(Some(index));
        self.render();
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
                .app
                .report("Cannot read configuration", &err.to_string()),
        }
    }

    fn add(self: &Rc<Self>) {
        match integrations::add_panel(&self.path) {
            Ok(index) => {
                self.selected.set(Some(index));
                self.reload();
                self.app.toast(format!("Panel {index} added"));
            }
            Err(err) => self.app.report("Cannot add panel", &err.to_string()),
        }
    }

    fn remove(self: &Rc<Self>) {
        let Some(index) = self.selected.get() else {
            return;
        };
        match integrations::remove_panel(&self.path, index) {
            Ok(()) => {
                self.reload();
                self.app.toast(format!("Panel {index} removed"));
            }
            Err(err) => self.app.report("Cannot remove panel", &err.to_string()),
        }
    }

    fn move_by(self: &Rc<Self>, delta: isize) {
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
        match integrations::move_panel(&self.path, index, target) {
            Ok(()) => {
                self.selected.set(Some(target));
                self.reload();
                self.app.toast(format!("Panel moved to {target}"));
            }
            Err(err) => self.app.report("Cannot move panel", &err.to_string()),
        }
    }

    fn save(self: &Rc<Self>) {
        let Some(index) = self.selected.get() else {
            self.app.toast("Select a panel first");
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
                self.app.report("Cannot save panel", &message);
                return;
            }
        };
        if changes.is_empty() {
            self.app.toast("Nothing changed");
            return;
        }
        let mut saved = 0;
        for (field, value) in changes {
            match integrations::set_panel_field(&self.path, index, field, &value) {
                Ok(()) => saved += 1,
                Err(err) => {
                    // Keep the form's edits: only the list is refreshed, so a
                    // retry compares against what was actually written.
                    self.refresh_list();
                    self.app.report("Cannot save panel", &err.to_string());
                    return;
                }
            }
        }
        self.reload();
        self.app
            .toast(format!("Panel {index}: {saved} field(s) saved"));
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
