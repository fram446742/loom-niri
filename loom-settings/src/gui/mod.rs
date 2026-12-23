//! The libadwaita control-center shell.
//!
//! Pages never duplicate the model or the CLI dispatch: they read the shared
//! config text, build catalog widgets from `loom-settings`'s catalog, and
//! route every action through the existing [`CommandRunner`] integrations.
//! Mutations stay explicit: preview-then-apply where the companion CLI has a
//! dry run, otherwise a confirmation dialog.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gtk::gio;
use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::integrations::{
    CommandRunner, IntegrationView, SystemRunner, sidepanels_open_command,
};
use loom_settings::{ConfigSet, config_path, save as save_config, unified_diff, validate};
use settings::CatalogRow;

pub mod format;
pub mod pages;
pub mod settings;
pub mod theme;
pub mod widgets;

use pages::Page;

/// Validates JSON editor text before it is written; the error is shown as is.
///
/// Send + Sync so Save can run it off the GTK thread: the owning app's
/// validator may take up to its probe cap.
type JsonValidator = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Shared state for every page.
pub(crate) struct App {
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    pub split: adw::NavigationSplitView,
    pub stack: gtk::Stack,
    pub sidebar: gtk::ListBox,
    pub content_title: gtk::Label,
    /// The root config and every include it reaches.
    pub config: RefCell<ConfigSet>,
    /// Root of the include tree; never changes while the app runs.
    pub root: PathBuf,
    /// File shown in the Advanced viewer and opened by "Open in editor".
    pub active: RefCell<PathBuf>,
    pub rows: RefCell<Vec<CatalogRow>>,
    /// Page-provided checks for drafts that a rebuild would discard. Pages
    /// register one while they are built; `rebuild` clears the list first.
    pub drafts: RefCell<Vec<Rc<dyn Fn() -> bool>>>,
    pub runner: Arc<dyn CommandRunner>,
    pub busy: gtk::Spinner,
}

impl App {
    /// The effective config: includes substituted at their include point.
    ///
    /// This is for reading and validating; writes target individual files.
    pub fn config_text(&self) -> String {
        self.config.borrow().merged_text()
    }

    /// Effective value of one setting, if any file defines it.
    pub fn value(&self, path: &str) -> Option<String> {
        settings::effective_value(&self.config.borrow(), path)
    }

    /// Files taking part in the config, root first.
    pub fn config_files(&self) -> Vec<PathBuf> {
        self.config.borrow().paths()
    }

    /// Text of the file shown in the viewer.
    pub fn active_text(&self) -> String {
        let active = self.active_path();
        self.config
            .borrow()
            .files
            .iter()
            .find(|file| file.path == active)
            .map(|file| file.text.clone())
            .unwrap_or_else(|| self.config_text())
    }

    /// The config file currently shown in the Advanced viewer.
    pub fn active_path(&self) -> PathBuf {
        self.active.borrow().clone()
    }

    /// Switches the file shown in the viewer. Catalog edits are unaffected:
    /// they always go to the file that owns each setting.
    pub fn set_active_path(self: &Rc<Self>, path: PathBuf) {
        *self.active.borrow_mut() = path;
        self.rebuild_deferred();
    }

    /// The last file whose text contains `marker`; the root when none does.
    ///
    /// Used to place a new bind, rule or startup command next to its peers.
    pub fn section_file(&self, marker: &str) -> PathBuf {
        let config = self.config.borrow();
        config
            .files
            .iter()
            .rev()
            .find(|file| file.text.contains(marker))
            .map(|file| file.path.clone())
            .unwrap_or_else(|| self.root.clone())
    }

    /// Shows a short toast.
    pub fn toast(&self, text: impl AsRef<str>) {
        let toast = adw::Toast::new(text.as_ref());
        toast.set_timeout(4);
        self.toasts.add_toast(toast);
    }

    /// Shows or hides the header activity spinner.
    pub fn set_busy(&self, busy: bool) {
        self.busy.set_spinning(busy);
        self.busy.set_visible(busy);
    }

    /// Runs one integration call off the GTK thread and hands the result back
    /// on the main loop. The header spinner stays visible meanwhile.
    pub fn run_with_runner<T, F, D>(self: &Rc<Self>, work: F, done: D) -> bool
    where
        T: Send + 'static,
        F: FnOnce(&dyn CommandRunner) -> T + Send + 'static,
        D: FnOnce(&Rc<App>, T) + 'static,
    {
        let runner = self.runner.clone();
        self.run_async(move || work(runner.as_ref()), done)
    }

    /// Runs arbitrary work off the GTK thread. Returns false when another
    /// action is already running and the work was not started.
    pub fn run_async<T, F, D>(self: &Rc<Self>, work: F, done: D) -> bool
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
        D: FnOnce(&Rc<App>, T) + 'static,
    {
        if self.busy.is_spinning() {
            self.toast("Another action is still running");
            return false;
        }
        self.set_busy(true);
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work());
        });
        let weak = Rc::downgrade(self);
        let mut done = Some(done);
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(40), move || match receiver
            .try_recv()
        {
            Ok(value) => {
                if let Some(app) = weak.upgrade() {
                    app.set_busy(false);
                    if let Some(done) = done.take() {
                        done(&app, value);
                    }
                }
                gtk::glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if let Some(app) = weak.upgrade() {
                    app.set_busy(false);
                }
                gtk::glib::ControlFlow::Break
            }
        });
        true
    }

    /// Runs a call that produces report text and opens the result dialog.
    pub fn run_report<F>(self: &Rc<Self>, title: impl Into<String> + Send + 'static, work: F)
    where
        F: FnOnce(&dyn CommandRunner) -> Result<String, String> + Send + 'static,
    {
        let title = title.into();
        self.run_with_runner(work, move |app, result| match result {
            Ok(body) => app.report(&title, &body),
            Err(err) => app.report(&title, &err),
        });
    }

    /// Shows long command output in a scrollable dialog.
    pub fn report(&self, title: &str, body: &str) {
        let view = gtk::TextView::new();
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.set_monospace(true);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_left_margin(12);
        view.set_right_margin(12);
        view.set_top_margin(12);
        view.set_bottom_margin(12);
        view.buffer()
            .set_text(if body.is_empty() { "(no output)" } else { body });
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&view)
            .build();

        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let close = gtk::Button::with_label("Close");
        header.pack_end(&close);
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&scrolled));

        let dialog = adw::Dialog::builder()
            .title(title)
            .content_width(780)
            .content_height(560)
            .child(&toolbar)
            .build();
        let dialog_for_close = dialog.clone();
        close.connect_clicked(move |_| {
            dialog_for_close.close();
        });
        dialog.present(Some(&self.window));
    }

    /// Shows a modal confirmation and runs `action` only on the destructive
    /// response.
    pub fn confirm<F>(&self, heading: &str, body: &str, label: &str, action: F)
    where
        F: Fn() + 'static,
    {
        let dialog = adw::AlertDialog::new(Some(heading), Some(body));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("go", label);
        dialog.set_response_appearance("go", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        // Widget tests need to tell an open dialog from an answered one that
        // is still in the tree; the marker is cleared on every response.
        #[cfg(test)]
        dialog.set_widget_name("loom-alert-open");
        let action = Rc::new(action);
        dialog.connect_response(None, move |_dialog: &adw::AlertDialog, response: &str| {
            #[cfg(test)]
            _dialog.set_widget_name("");
            if response == "go" {
                action();
            }
        });
        dialog.present(Some(&self.window));
    }

    /// Registers a page's check for edits a rebuild would discard.
    pub fn register_draft(&self, check: Rc<dyn Fn() -> bool>) {
        self.drafts.borrow_mut().push(check);
    }

    /// Whether any page holds edits that rebuilding would discard: changed
    /// catalog rows and the drafts pages registered.
    pub fn has_unsaved_drafts(&self) -> bool {
        let pending = settings::pending_edits(&self.rows.borrow());
        pending.changed > 0
            || !pending.errors.is_empty()
            || self.drafts.borrow().iter().any(|check| check())
    }

    /// Reloads from disk, but asks first when a rebuild would discard drafts.
    /// Cancelling leaves every page as it is.
    pub fn reload_guarded(self: &Rc<Self>) {
        self.reload_guarded_with(None);
    }

    /// Like [`App::reload_guarded`], but shows `saved` only once the reload is
    /// certain: after any discard confirmation, never before it.
    pub fn reload_guarded_after(self: &Rc<Self>, saved: &str) {
        self.reload_guarded_with(Some(saved.to_owned()));
    }

    fn reload_guarded_with(self: &Rc<Self>, saved: Option<String>) {
        let app = self.clone();
        let finish: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(saved) = &saved {
                app.toast(saved);
            }
            app.reload();
        });
        if !self.has_unsaved_drafts() {
            finish();
            return;
        }
        self.confirm(
            "Discard unsaved edits?",
            "Reloading rebuilds every page and discards drafts that were not saved.",
            "Discard and reload",
            move || finish(),
        );
    }

    /// Re-reads the root and its includes, then rebuilds every page.
    pub fn reload(self: &Rc<Self>) {
        match ConfigSet::load(&self.root) {
            Ok(config) => {
                *self.config.borrow_mut() = config;
                if !self
                    .config_files()
                    .iter()
                    .any(|path| *path == self.active_path())
                {
                    *self.active.borrow_mut() = self.root.clone();
                }
                self.rebuild_deferred();
                let report = config_report(&self.config.borrow());
                self.toast(report.summary());
            }
            Err(err) => self.report("Cannot reload config", &err.to_string()),
        }
    }

    /// Rebuilds after the next frame so the spinner is visible while the
    /// synchronous probes on each page run.
    ///
    /// Known hole (deferred): callers other than [`App::reload_guarded`] call
    /// this directly (for example the Audio "Refresh status" action or the
    /// Advanced file selector) and so can still drop a dirty draft without a
    /// prompt. `reload_guarded` covers the whole-app reload paths only.
    pub fn rebuild_deferred(self: &Rc<Self>) {
        self.set_busy(true);
        let app = self.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(30), move || {
            app.rebuild();
            app.set_busy(false);
        });
    }

    /// Rebuilds every page from the in-memory text.
    pub fn rebuild(self: &Rc<Self>) {
        theme::refresh(&self.config.borrow());
        let current = self
            .stack
            .visible_child_name()
            .map(|name| name.to_string())
            .unwrap_or_else(|| Page::Overview.name().to_owned());
        while let Some(child) = self.stack.first_child() {
            self.stack.remove(&child);
        }
        self.rows.borrow_mut().clear();
        self.drafts.borrow_mut().clear();
        for page in Page::ALL {
            let widget = pages::build(self, page);
            self.stack.add_named(&widget, Some(page.name()));
        }
        self.stack.set_visible_child_name(&current);
    }

    /// A combo that picks the file shown in the Advanced viewer.
    ///
    /// It does not change where settings are written: each setting is saved
    /// to the file that defines it, and new settings go to the file that owns
    /// the enclosing block.
    pub fn view_file_selector(self: &Rc<Self>, title: &str) -> adw::ComboRow {
        let row = adw::ComboRow::new();
        row.set_title(title);
        row.set_subtitle("Inspect one file; settings still save to the file that owns them.");
        let files = self.config_files();
        let root = files
            .first()
            .and_then(|path| path.parent())
            .unwrap_or_else(|| Path::new("/"))
            .to_path_buf();
        let labels: Vec<String> = files
            .iter()
            .map(|file| {
                file.strip_prefix(&root)
                    .unwrap_or(file)
                    .display()
                    .to_string()
            })
            .collect();
        let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        row.set_model(Some(&model));
        let active = self.active_path();
        let index = files.iter().position(|file| file == &active).unwrap_or(0);
        row.set_selected(index as u32);

        let app = self.clone();
        row.connect_selected_notify(move |row| {
            let files = app.config_files();
            let Some(file) = files.get(row.selected() as usize) else {
                return;
            };
            if *app.active.borrow() != *file {
                app.set_active_path(file.clone());
            }
        });
        row
    }

    /// A read-only view of the selected KDL file, for Advanced tabs.
    pub fn config_viewer(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = widgets::group(
            "Viewed file (KDL)",
            Some(
                "One file from the config and its includes. Settings are read from the \
                 effective config and saved to the file that defines them.",
            ),
        );
        group.add(&widgets::info_row(
            "File",
            &self.active_path().display().to_string(),
        ));
        {
            let app = self.clone();
            group.add(&widgets::action_row(
                "Open in editor",
                "Open the KDL file with your default editor.",
                "document-open-symbolic",
                move || app.open_config(),
            ));
        }
        let view = gtk::TextView::new();
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.set_monospace(true);
        view.set_wrap_mode(gtk::WrapMode::None);
        view.set_left_margin(12);
        view.set_right_margin(12);
        view.set_top_margin(12);
        view.set_bottom_margin(12);
        view.buffer().set_text(&self.active_text());
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .min_content_height(260)
            .child(&view)
            .build();
        group.add(&scrolled);
        group
    }

    /// Applies a text-preserving operation to one config file and saves it.
    pub fn edit_file<F>(self: &Rc<Self>, path: PathBuf, what: &str, op: F)
    where
        F: FnOnce(&str) -> Result<String, loom_settings::PatchError>,
    {
        let text = self
            .config
            .borrow()
            .files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.text.clone());
        let Some(text) = text else {
            self.report(
                "Cannot edit config",
                &format!("{} is no longer part of the config", path.display()),
            );
            return;
        };
        match op(&text) {
            Ok(patched) => self.commit_file(&path, patched, what),
            Err(err) => self.report("Cannot edit config", &err.to_string()),
        }
    }

    /// Collects changed rows and shows each owning file's diff without writing.
    pub fn preview(self: &Rc<Self>) {
        let pending = settings::pending_edits(&self.rows.borrow());
        if !pending.errors.is_empty() {
            self.report("Cannot preview", &pending.errors.join("\n"));
            return;
        }
        if pending.changed == 0 {
            self.toast("No changes to preview");
            return;
        }
        let patches = match self.config.borrow().apply(&pending.edits) {
            Ok(patches) => patches,
            Err(err) => {
                self.report("Cannot patch config", &err.to_string());
                return;
            }
        };
        if patches.is_empty() {
            self.toast("No changes to preview");
            return;
        }
        let mut body = String::new();
        let mut problems = Vec::new();
        for patch in &patches {
            let label = patch.path.display().to_string();
            body.push_str(&unified_diff(
                &patch.before,
                &patch.after,
                &format!("{label} (current)"),
                &format!("{label} (patched)"),
            ));
            body.push('\n');
            let report = validate(&patch.after);
            if !report.ok() {
                problems.push(format!("{label}: {}", report.errors.join("; ")));
            }
        }
        if !problems.is_empty() {
            body.push_str("\nValidation problems:\n");
            body.push_str(&problems.join("\n"));
        }
        self.report("Preview changes", &body);
    }

    /// Validates and saves changed rows to the files that own them.
    pub fn save(self: &Rc<Self>) {
        let pending = settings::pending_edits(&self.rows.borrow());
        if !pending.errors.is_empty() {
            self.report("Cannot save", &pending.errors.join("\n"));
            return;
        }
        if pending.changed == 0 {
            self.toast("No changes");
            return;
        }
        let patches = match self.config.borrow().apply(&pending.edits) {
            Ok(patches) => patches,
            Err(err) => {
                self.report("Cannot patch config", &err.to_string());
                return;
            }
        };
        let mut problems = Vec::new();
        for patch in &patches {
            let report = validate(&patch.after);
            if !report.ok() {
                problems.push(format!(
                    "{}: {}",
                    patch.path.display(),
                    report.errors.join("; ")
                ));
            }
        }
        if !problems.is_empty() {
            self.report("Refusing to save an invalid config", &problems.join("\n"));
            return;
        }
        let mut backups = Vec::new();
        for patch in &patches {
            match save_config(&patch.path, &patch.after, false) {
                Ok(Some(backup)) => backups.push(backup),
                Ok(None) => {}
                Err(err) => {
                    self.report(
                        "Cannot write config",
                        &format!("{}: {err}", patch.path.display()),
                    );
                    return;
                }
            }
        }
        self.reload();
        let files = patches.len();
        let summary = if backups.is_empty() {
            format!(
                "Saved {} setting(s) across {} file(s)",
                pending.changed, files
            )
        } else {
            format!(
                "Saved {} setting(s) across {} file(s); backups kept",
                pending.changed, files
            )
        };
        self.toast(summary);
    }

    /// Opens the config in `$VISUAL`/`$EDITOR` (or the desktop opener).
    pub fn open_config(&self) {
        let (program, args) = sidepanels_open_command(&self.active_path());
        match std::process::Command::new(&program).args(&args).status() {
            Ok(status) if status.success() => {
                self.toast(format!("Opened {}", self.active_path().display()));
            }
            Ok(status) => self.report(
                "Cannot open config",
                &format!("{program} exited with {status}"),
            ),
            Err(err) => self.report("Cannot open config", &format!("{program}: {err}")),
        }
    }

    /// Validates and saves one file after a structured change (bind, rule,
    /// startup command). Catalog rows are never silently discarded.
    pub fn commit_file(self: &Rc<Self>, path: &Path, patched: String, what: &str) {
        let pending = settings::pending_edits(&self.rows.borrow());
        if pending.changed > 0 || !pending.errors.is_empty() {
            self.report(
                "Save setting changes first",
                "Binds, rules and startup commands cannot be changed while setting edits are unsaved.",
            );
            return;
        }
        let report = validate(&patched);
        if !report.ok() {
            self.report(
                "Refusing to save an invalid config",
                &report.errors.join("\n"),
            );
            return;
        }
        match save_config(path, &patched, false) {
            Ok(backup) => {
                self.reload();
                let summary = match backup {
                    Some(backup) => format!("{what}; backup at {}", backup.display()),
                    None => what.to_owned(),
                };
                self.toast(summary);
            }
            Err(err) => self.report("Cannot write config", &format!("{}: {err}", path.display())),
        }
    }

    /// Re-runs structural and catalog validation on every file.
    pub fn validate(self: &Rc<Self>) {
        let report = config_report(&self.config.borrow());
        self.report("Config validation", &report.detail());
    }

    /// Builds an editable, syntactically validated JSON file group.
    ///
    /// External tool state is not part of the KDL config model, so it gets its
    /// own editor. Saving keeps a timestamped backup and replaces the file
    /// atomically; the owning tool still validates its schema.
    pub fn json_editor(
        self: &Rc<Self>,
        path: &Path,
        title: &str,
        description: &str,
    ) -> adw::PreferencesGroup {
        self.json_editor_with_default(path, title, description, "{}")
    }

    /// Like [`App::json_editor`], but Reset writes `default` (an empty store
    /// such as `{"scenes":{}}` for tools whose empty document is not `{}`).
    pub fn json_editor_with_default(
        self: &Rc<Self>,
        path: &Path,
        title: &str,
        description: &str,
        default: &str,
    ) -> adw::PreferencesGroup {
        self.json_editor_impl(path, title, description, default, None)
    }

    /// Like [`App::json_editor`], but Save first runs `validate` on the editor
    /// text and refuses to write when it fails. The text stays in the editor,
    /// so nothing typed is lost.
    pub fn json_editor_validated(
        self: &Rc<Self>,
        path: &Path,
        title: &str,
        description: &str,
        validate: impl Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    ) -> adw::PreferencesGroup {
        self.json_editor_impl(path, title, description, "{}", Some(Arc::new(validate)))
    }

    fn json_editor_impl(
        self: &Rc<Self>,
        path: &Path,
        title: &str,
        description: &str,
        default: &str,
        validator: Option<JsonValidator>,
    ) -> adw::PreferencesGroup {
        let group = widgets::group(title, Some(description));
        group.add(&widgets::info_row("File", &path.display().to_string()));
        let (initial, read_error) = match read(path) {
            Ok(text) if text.trim().is_empty() => (default.to_owned(), None),
            Ok(text) => (text, None),
            Err(err) => (default.to_owned(), Some(err)),
        };
        if let Some(err) = &read_error {
            group.add(&self.error_row("Cannot read this file", err));
        }
        let buffer = gtk::TextBuffer::new(None);
        buffer.set_text(&initial);
        // The text the file (or the default document) had when it was loaded:
        // anything else in the buffer is an unsaved edit.
        let saved_text = Rc::new(RefCell::new(initial.clone()));
        let default = default.to_owned();
        let view = gtk::TextView::with_buffer(&buffer);
        view.set_monospace(true);
        view.set_editable(true);
        view.set_wrap_mode(gtk::WrapMode::None);
        view.set_left_margin(12);
        view.set_right_margin(12);
        view.set_top_margin(12);
        view.set_bottom_margin(12);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .min_content_height(260)
            .child(&view)
            .build();
        group.add(&scrolled);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_margin_top(8);
        actions.set_margin_bottom(8);
        actions.set_margin_start(6);
        actions.set_margin_end(6);
        actions.set_halign(gtk::Align::End);
        let secondary = gtk::Box::new(gtk::Orientation::Vertical, 2);
        secondary.set_margin_top(6);
        secondary.set_margin_bottom(6);
        secondary.set_margin_start(6);
        secondary.set_margin_end(6);

        let buffer_text = {
            let buffer = buffer.clone();
            move || {
                buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), true)
                    .to_string()
            }
        };
        {
            // A whole-app reload rebuilds this page; the guard makes it ask
            // first when the buffer holds text that was not saved.
            let read = buffer_text.clone();
            let saved_text = saved_text.clone();
            self.register_draft(Rc::new(move || read() != *saved_text.borrow()));
        }
        // Saving is disabled until a successful Reload when the file could not
        // be read: showing the default document must not lead to overwriting a
        // file the editor never saw.
        let writable = Rc::new(Cell::new(read_error.is_none()));
        let save_button = gtk::Button::with_label("Save");
        save_button.add_css_class("suggested-action");
        save_button.set_sensitive(writable.get());

        {
            let button = gtk::Button::with_label("Validate");
            let app = self.clone();
            let read = buffer_text.clone();
            button.connect_clicked(move |_| match parse_json_text(&read()) {
                Ok(_) => app.toast("JSON is valid"),
                Err(err) => app.report("Invalid JSON", &err.to_string()),
            });
            secondary.append(&button);
        }
        {
            let button = gtk::Button::with_label("Format");
            let app = self.clone();
            let buffer = buffer.clone();
            let read = buffer_text.clone();
            button.connect_clicked(move |_| match parse_json_text(&read()) {
                Ok(value) => match serde_json::to_string_pretty(&value) {
                    Ok(text) => buffer.set_text(&text),
                    Err(err) => app.report("Cannot format JSON", &err.to_string()),
                },
                Err(err) => app.report("Invalid JSON", &err.to_string()),
            });
            secondary.append(&button);
        }
        {
            let button = gtk::Button::with_label("Reload");
            let app = self.clone();
            let buffer = buffer.clone();
            let path = path.to_path_buf();
            let default = default.clone();
            let writable = writable.clone();
            let save_button = save_button.clone();
            let saved_text = saved_text.clone();
            let read_buffer = buffer_text.clone();
            button.connect_clicked(move |_| {
                let app_for_reload = app.clone();
                let buffer = buffer.clone();
                let path = path.clone();
                let default = default.clone();
                let writable = writable.clone();
                let save_button = save_button.clone();
                let saved_text_for_reload = saved_text.clone();
                let reload = move || match read(&path) {
                    Ok(text) => {
                        let text = if text.trim().is_empty() {
                            default.clone()
                        } else {
                            text
                        };
                        buffer.set_text(&text);
                        *saved_text_for_reload.borrow_mut() = text;
                        writable.set(true);
                        save_button.set_sensitive(true);
                        app_for_reload.toast(format!("Reloaded {}", path.display()));
                    }
                    Err(err) => app_for_reload.report("Cannot reload", &err),
                };
                if read_buffer() != *saved_text.borrow() {
                    app.confirm(
                        "Discard unsaved edits?",
                        "Reloading the file replaces the text in this editor.",
                        "Discard and reload",
                        reload,
                    );
                } else {
                    reload();
                }
            });
            secondary.append(&button);
        }
        {
            let button = gtk::Button::with_label("Copy path");
            let app = self.clone();
            let path = path.to_path_buf();
            button.connect_clicked(move |_| match gtk::gdk::Display::default() {
                Some(display) => {
                    display.clipboard().set_text(&path.display().to_string());
                    app.toast("Copied the file path");
                }
                None => app.report("Cannot copy path", "no display is available"),
            });
            secondary.append(&button);
        }
        {
            let button = gtk::Button::with_label("Open folder");
            let app = self.clone();
            let path = path.to_path_buf();
            button.connect_clicked(move |_| match open_folder(&path) {
                Ok(()) => app.toast(format!("Opened {}", path.display())),
                Err(err) => app.report("Cannot open folder", &err),
            });
            secondary.append(&button);
        }
        {
            let button = gtk::Button::with_label("Reset");
            button.add_css_class("destructive-action");
            let app = self.clone();
            let path = path.to_path_buf();
            let buffer = buffer.clone();
            let read = buffer_text.clone();
            let default = default.clone();
            let writable_for_reset = writable.clone();
            let save_button_for_reset = save_button.clone();
            let saved_text_for_reset = saved_text.clone();
            button.connect_clicked(move |_| {
                let current = read();
                let unchanged = current.trim().is_empty() || current == default;
                let app_for_reset = app.clone();
                let path_for_reset = path.clone();
                let buffer_for_reset = buffer.clone();
                let default_for_reset = default.clone();
                let writable_for_reset = writable_for_reset.clone();
                let save_button_for_reset = save_button_for_reset.clone();
                let saved_text_for_reset = saved_text_for_reset.clone();
                let reset = move || {
                    match save_json_text(&path_for_reset, &default_for_reset) {
                        Ok(_) => {
                            buffer_for_reset.set_text(&default_for_reset);
                            *saved_text_for_reset.borrow_mut() = default_for_reset.clone();
                            writable_for_reset.set(true);
                            save_button_for_reset.set_sensitive(true);
                            app_for_reset.toast(format!(
                                "Reset {} to the empty document",
                                path_for_reset.display()
                            ));
                            let app = app_for_reset.clone();
                            app.rebuild_deferred();
                        }
                        Err(err) => app_for_reset.report(
                            "Cannot reset the file",
                            &format!("{}: {err}", path_for_reset.display()),
                        ),
                    }
                };
                if unchanged {
                    reset();
                } else {
                    app.confirm(
                        "Reset this file?",
                        &format!(
                            "{} will be replaced with the default empty document; a timestamped backup is kept.",
                            path.display()
                        ),
                        "Reset",
                        reset,
                    );
                }
            });
            secondary.append(&button);
        }
        {
            let button = save_button.clone();
            let app = self.clone();
            let path = path.to_path_buf();
            let read = buffer_text.clone();
            let validator = validator.clone();
            let saved_text = saved_text.clone();
            button.connect_clicked(move |_| {
                let text = read();
                // The validator calls the owning app, which can take up to
                // its probe cap: run it off the GTK thread.
                let Some(validate) = validator.clone() else {
                    app.save_json_editor_text(&path, text, &saved_text);
                    return;
                };
                let work_text = text.clone();
                let path = path.clone();
                let saved_text = saved_text.clone();
                app.run_async(
                    move || validate(&work_text),
                    move |app, result| match result {
                        Ok(()) => app.save_json_editor_text(&path, text, &saved_text),
                        Err(err) => app.report("Refusing to save an invalid config", &err),
                    },
                );
            });
            button.add_css_class("pill");
            actions.append(&button);

            let popover = gtk::Popover::new();
            popover.set_child(Some(&secondary));
            let menu = gtk::MenuButton::new();
            menu.set_icon_name("view-more-symbolic");
            menu.add_css_class("flat");
            menu.set_tooltip_text(Some("More file actions"));
            menu.set_popover(Some(&popover));
            actions.append(&menu);
            group.add(&actions);
        }
        group
    }

    /// Writes validated JSON editor text, keeping the editor's baseline in
    /// step so a reload does not ask to discard what was just saved.
    fn save_json_editor_text(
        self: &Rc<Self>,
        path: &Path,
        text: String,
        saved_text: &Rc<RefCell<String>>,
    ) {
        match save_json_text(path, &text) {
            Ok(backup) => {
                *saved_text.borrow_mut() = text;
                let summary = match backup {
                    Some(backup) => {
                        format!("Saved {}; backup at {}", path.display(), backup.display())
                    }
                    None => format!("Saved {}", path.display()),
                };
                self.toast(summary);
                self.rebuild_deferred();
            }
            Err(err) => self.report("Cannot save JSON", &format!("{}: {err}", path.display())),
        }
    }

    /// Selects a sidebar page and, on narrow layouts, reveals the content.
    pub fn select_page(self: &Rc<Self>, page: Page) {
        let mut child = self.sidebar.first_child();
        while let Some(row) = child {
            if row.widget_name() == page.name() {
                self.sidebar
                    .select_row(row.downcast_ref::<gtk::ListBoxRow>());
                break;
            }
            child = row.next_sibling();
        }
        self.split.set_show_content(true);
    }

    /// Adds a compact card-style group with a status badge and optional lines.
    pub fn view_group(
        self: &Rc<Self>,
        group: &adw::PreferencesGroup,
        label: &str,
        view: &IntegrationView,
    ) -> adw::PreferencesGroup {
        let details = view.lines.join("\n");
        let (status, tone) = status_badge(&view.status);
        let row = widgets::status_row(label, &details, &status, tone);
        if !details.is_empty() {
            row.set_subtitle_lines(0);
        }
        if let Some(error) = &view.error {
            row.set_subtitle("Could not read the configuration.");
            row.add_css_class("error");
            row.set_tooltip_text(Some(error));
            let app = self.clone();
            let title = label.to_owned();
            let error = error.clone();
            let button = gtk::Button::with_label("Details");
            button.add_css_class("pill");
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| app.report(&title, &error));
            row.add_suffix(&button);
        }
        group.add(&row);
        group.clone()
    }

    /// A failed probe: a concise row whose technical report opens on demand.
    pub fn error_row(self: &Rc<Self>, title: &str, detail: &str) -> adw::ActionRow {
        let row = widgets::status_row(
            title,
            "Could not read this component.",
            "Error",
            widgets::Tone::Error,
        );
        row.add_css_class("error");
        row.set_tooltip_text(Some(detail));
        let app = self.clone();
        let title = title.to_owned();
        let detail = detail.to_owned();
        let button = gtk::Button::with_label("Details");
        button.add_css_class("pill");
        button.set_valign(gtk::Align::Center);
        button.connect_clicked(move |_| app.report(&title, &detail));
        row.add_suffix(&button);
        row
    }
}

/// A human label and tone for an integration status string.
fn status_badge(status: &str) -> (String, widgets::Tone) {
    if status == "installed" {
        ("Installed".to_owned(), widgets::Tone::Ok)
    } else if status.starts_with("not installed") {
        ("Not installed".to_owned(), widgets::Tone::Warn)
    } else if status.starts_with("file only") {
        ("Config only".to_owned(), widgets::Tone::Warn)
    } else if status == "error" {
        ("Error".to_owned(), widgets::Tone::Error)
    } else {
        (status.to_owned(), widgets::Tone::Neutral)
    }
}

/// Which page a config path came from.
fn configured_path() -> PathBuf {
    // `config_path` already tries LOOM_NIRI_CONFIG, NIRI_CONFIG and the
    // existing loom-niri/niri configs, so the GUI edits what the compositor
    // loads.
    std::env::var_os("LOOM_SETTINGS_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(config_path)
}

pub(crate) fn read(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!("cannot read {}: {err}", path.display())),
    }
}

/// Opens the directory holding `path` with the desktop opener.
fn open_folder(path: &Path) -> Result<(), String> {
    let folder = path.parent().unwrap_or_else(|| Path::new("/"));
    let status = std::process::Command::new("xdg-open")
        .arg(folder)
        .status()
        .map_err(|err| format!("cannot run xdg-open: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xdg-open exited with {status}"))
    }
}

/// Per-file validation result for the effective configuration.
struct ConfigReport {
    files: usize,
    blocks: usize,
    keys: usize,
    errors: Vec<String>,
    warnings: Vec<String>,
}

impl ConfigReport {
    fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    fn summary(&self) -> String {
        if self.ok() {
            format!(
                "Config OK: {} file(s), {} blocks, {} keys",
                self.files, self.blocks, self.keys
            )
        } else {
            format!(
                "Config problems ({}): {}",
                self.errors.len(),
                self.errors.first().cloned().unwrap_or_default()
            )
        }
    }

    fn detail(&self) -> String {
        let mut detail = if self.ok() {
            format!(
                "{} file(s), {} blocks, {} keys. Each setting is read from the effective \
                 config and written to the file that defines it.",
                self.files, self.blocks, self.keys
            )
        } else {
            self.errors.join("\n")
        };
        if !self.warnings.is_empty() {
            detail.push_str("\nWarnings:\n");
            detail.push_str(&self.warnings.join("\n"));
        }
        detail
    }
}

fn config_report(set: &ConfigSet) -> ConfigReport {
    let mut report = ConfigReport {
        files: set.files.len(),
        blocks: 0,
        keys: 0,
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    for file in &set.files {
        let validation = validate(&file.text);
        report.blocks += validation.blocks;
        report.keys += validation.keys;
        for error in validation.errors {
            report
                .errors
                .push(format!("{}: {error}", file.path.display()));
        }
        for warning in validation.warnings {
            report
                .warnings
                .push(format!("{}: {warning}", file.path.display()));
        }
    }
    report
}

/// Parses an editor document; an empty one is the empty object.
fn parse_json_text(text: &str) -> Result<serde_json::Value, serde_json::Error> {
    if text.trim().is_empty() {
        Ok(serde_json::json!({}))
    } else {
        serde_json::from_str(text)
    }
}

/// Validates JSON syntax, backs up an existing file, and replaces it atomically.
fn save_json_text(path: &Path, text: &str) -> Result<Option<PathBuf>, String> {
    // An empty editor means "no entries"; store `{}` so the owning tool always
    // reads valid JSON.
    let text = if text.trim().is_empty() { "{}" } else { text };
    parse_json_text(text).map_err(|err| format!("invalid JSON: {err}"))?;
    let path = &loom_settings::resolved_write_path(path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let backup = if path.exists() {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let backup = path.with_extension(format!("json.bak-{millis}"));
        std::fs::copy(path, &backup)
            .map_err(|err| format!("cannot back up to {}: {err}", backup.display()))?;
        Some(backup)
    } else {
        None
    };
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|err| format!("cannot write {}: {err}", tmp.display()))?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot replace {}: {err}", path.display()));
    }
    Ok(backup)
}

fn sidebar_heading(title: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.add_css_class("sidebar-heading");
    label.set_margin_top(10);
    label.set_margin_bottom(2);
    label.set_margin_start(12);
    row.set_child(Some(&label));
    row
}

fn sidebar_row(page: Page) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_widget_name(page.name());
    row.set_tooltip_text(Some(page.search_terms()));

    let body = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    body.set_margin_top(8);
    body.set_margin_bottom(8);
    body.set_margin_start(10);
    body.set_margin_end(10);

    let icon = gtk::Image::from_icon_name(page.icon());
    icon.set_pixel_size(18);
    body.append(&icon);

    let label = gtk::Label::new(Some(page.title()));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    body.append(&label);

    row.set_child(Some(&body));
    row
}

#[cfg(test)]
fn build_application(
    application: &adw::Application,
    path: PathBuf,
    text: String,
    runner: Arc<dyn CommandRunner>,
) -> Rc<App> {
    build_application_with_config(application, ConfigSet::single(path, text), runner)
}

fn build_application_with_config(
    application: &adw::Application,
    config: ConfigSet,
    runner: Arc<dyn CommandRunner>,
) -> Rc<App> {
    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title("Loom Settings")
        .default_width(1180)
        .default_height(780)
        .width_request(760)
        .height_request(540)
        .build();

    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);

    let root = config.root().path.clone();
    let active_path = root.clone();

    let content_title = gtk::Label::new(Some("Overview"));
    content_title.add_css_class("title-4");

    let content_header = adw::HeaderBar::new();
    content_header.set_title_widget(Some(&content_title));
    let menu_button = gtk::MenuButton::new();
    menu_button.set_icon_name("view-more-symbolic");
    menu_button.set_tooltip_text(Some("More actions"));
    menu_button.add_css_class("flat");
    let menu_popover = gtk::Popover::new();
    let menu_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu_box.set_margin_top(6);
    menu_box.set_margin_bottom(6);
    menu_box.set_margin_start(6);
    menu_box.set_margin_end(6);
    let menu_item = |label: &str| {
        let button = gtk::Button::with_label(label);
        button.add_css_class("flat");
        button.set_halign(gtk::Align::Fill);
        button
    };
    let preview_item = menu_item("Preview changes…");
    let reload_item = menu_item("Reload from disk");
    let open_item = menu_item("Open configuration");
    menu_box.append(&preview_item);
    menu_box.append(&reload_item);
    menu_box.append(&open_item);
    menu_popover.set_child(Some(&menu_box));
    menu_button.set_popover(Some(&menu_popover));

    let save_button = gtk::Button::with_label("Save");
    save_button.set_tooltip_text(Some("Save changed settings"));
    save_button.add_css_class("suggested-action");

    let busy = gtk::Spinner::new();
    busy.set_visible(false);
    busy.set_valign(gtk::Align::Center);
    busy.set_tooltip_text(Some("Working…"));

    let content_actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content_actions.set_valign(gtk::Align::Center);
    content_actions.append(&busy);
    content_actions.append(&menu_button);
    content_actions.append(&save_button);
    content_header.pack_end(&content_actions);

    let content_toolbar = adw::ToolbarView::new();
    content_toolbar.add_top_bar(&content_header);
    content_toolbar.set_content(Some(&stack));
    let content_page = adw::NavigationPage::new(&content_toolbar, "Loom Settings");

    let sidebar = gtk::ListBox::new();
    sidebar.add_css_class("navigation-sidebar");
    sidebar.set_selection_mode(gtk::SelectionMode::Single);

    let sidebar_header = adw::HeaderBar::new();
    let sidebar_title = gtk::Label::new(Some("Loom Settings"));
    sidebar_title.add_css_class("title-4");
    sidebar_header.set_title_widget(Some(&sidebar_title));

    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search pages"));
    search.set_margin_top(6);
    search.set_margin_bottom(6);
    search.set_margin_start(12);
    search.set_margin_end(12);

    let sidebar_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_body.append(&search);
    let sidebar_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&sidebar)
        .build();
    sidebar_body.append(&sidebar_scroll);

    let version = gtk::Label::new(Some(&format!(
        "Loom Settings {}",
        env!("CARGO_PKG_VERSION")
    )));
    version.add_css_class("dim-label");
    version.add_css_class("caption");
    version.set_margin_top(6);
    version.set_margin_bottom(10);
    sidebar_body.append(&version);

    let sidebar_toolbar = adw::ToolbarView::new();
    sidebar_toolbar.add_css_class("sidebar-pane");
    sidebar_toolbar.add_top_bar(&sidebar_header);
    sidebar_toolbar.set_content(Some(&sidebar_body));
    let sidebar_page = adw::NavigationPage::new(&sidebar_toolbar, "Loom Settings");

    let split = adw::NavigationSplitView::new();
    split.set_sidebar(Some(&sidebar_page));
    split.set_content(Some(&content_page));
    split.set_min_sidebar_width(220.0);
    split.set_max_sidebar_width(330.0);
    split.set_sidebar_width_fraction(0.24);

    // Small visual polish that works with the system palette: a consistent
    // separator between the navigation sidebar and the content, and a little
    // breathing room under row titles.
    if let Some(display) = gtk::gdk::Display::default() {
        let css = gtk::CssProvider::new();
        css.load_from_data(
            ".sidebar-pane { border-right: 1px solid alpha(@window_fg_color, 0.10); }\n\
             .sidebar-pane list.navigation-sidebar { padding: 6px 8px; }\n\
             .sidebar-pane list.navigation-sidebar > row { border-radius: 10px; margin: 1px 0; }\n\
             .sidebar-heading { font-size: 11px; font-weight: 700; opacity: 0.55; }\n\
             .status-pill {\n\
                 border-radius: 999px;\n\
                 padding: 2px 10px;\n\
                 font-size: 12px;\n\
                 font-weight: 600;\n\
                 background-color: alpha(@window_fg_color, 0.10);\n\
             }\n\
             .status-pill.ok { color: @success_color; background-color: alpha(@success_color, 0.15); }\n\
             .status-pill.warn { color: @warning_color; background-color: alpha(@warning_color, 0.15); }\n\
             .status-pill.error { color: @error_color; background-color: alpha(@error_color, 0.15); }\n\
             preferencesgroup row { padding-top: 8px; padding-bottom: 8px; }\n\
             preferencesgroup row:not(:last-child) {\n\
                 border-bottom: 1px solid alpha(@window_fg_color, 0.08);\n\
             }\n\
             preferencesgroup row button { border-radius: 999px; min-height: 30px; }\n\
             row .subtitle { margin-top: 3px; }\n",
        );
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&split));
    window.set_content(Some(&toasts));

    let app = Rc::new(App {
        window: window.clone(),
        toasts,
        split,
        stack,
        sidebar: sidebar.clone(),
        content_title: content_title.clone(),
        config: RefCell::new(config),
        root,
        active: RefCell::new(active_path),
        rows: RefCell::new(Vec::new()),
        drafts: RefCell::new(Vec::new()),
        runner,
        busy,
    });

    for (heading, pages) in [
        (
            "System",
            &[
                Page::Overview,
                Page::Compositor,
                Page::Shaders,
                Page::Displays,
                Page::Sessions,
            ][..],
        ),
        (
            "Desktop",
            &[
                Page::Workspaces,
                Page::Wallpaper,
                Page::Audio,
                Page::Sidepanels,
                Page::Automation,
            ][..],
        ),
        ("Tools", &[Page::Services, Page::About][..]),
    ] {
        sidebar.append(&sidebar_heading(heading));
        for page in pages {
            sidebar.append(&sidebar_row(*page));
        }
    }

    {
        let weak = Rc::downgrade(&app);
        let preview_item = preview_item.clone();
        let save_button = save_button.clone();
        sidebar.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                return;
            };
            let Some(page) = Page::from_name(&row.widget_name()) else {
                return;
            };
            let Some(app) = weak.upgrade() else {
                return;
            };
            app.stack.set_visible_child_name(page.name());
            app.content_title.set_text(page.title());
            app.split.set_show_content(true);

            // Only the catalog pages (Compositor, Shaders, Workspaces) and the
            // permanent HDR rows are edited in place; other pages have their
            // own explicit actions.
            let edits_config = matches!(
                page,
                Page::Compositor | Page::Shaders | Page::Workspaces | Page::Displays
            );
            preview_item.set_sensitive(edits_config);
            save_button.set_visible(edits_config);
        });
    }

    {
        let weak = Rc::downgrade(&app);
        search.connect_search_changed(move |search| {
            let query = search.text().to_lowercase();
            let Some(app) = weak.upgrade() else {
                return;
            };
            let mut child = app.sidebar.first_child();
            while let Some(row) = child {
                let name = row.widget_name();
                match Page::from_name(&name) {
                    Some(page) => row.set_visible(
                        query.is_empty()
                            || page.title().to_lowercase().contains(&query)
                            || page.search_terms().contains(&query),
                    ),
                    // Section headings only make sense while browsing.
                    None => row.set_visible(query.is_empty()),
                }
                child = row.next_sibling();
            }
        });
    }

    {
        let weak = Rc::downgrade(&app);
        reload_item.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.reload_guarded();
            }
        });
    }
    {
        let weak = Rc::downgrade(&app);
        open_item.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.open_config();
            }
        });
    }
    {
        let weak = Rc::downgrade(&app);
        save_button.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.save();
            }
        });
    }
    {
        let weak = Rc::downgrade(&app);
        preview_item.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.preview();
            }
        });
    }

    {
        let about = gio::SimpleAction::new("about", None);
        let weak = Rc::downgrade(&app);
        about.connect_activate(move |_, _| {
            if let Some(app) = weak.upgrade() {
                app.select_page(Page::About);
            }
        });
        window.add_action(&about);
        application.set_accels_for_action("win.about", &["F1"]);
    }

    app.rebuild();
    let initial = std::env::var("LOOM_SETTINGS_PAGE")
        .ok()
        .and_then(|name| Page::from_name(&name))
        .unwrap_or(Page::Overview);
    app.select_page(initial);
    app
}

/// Application entry point shared by `main` and the headless test.
pub fn run() -> gtk::glib::ExitCode {
    // A distinct id lets a development build run beside the installed one.
    let app_id =
        std::env::var("LOOM_SETTINGS_APP_ID").unwrap_or_else(|_| "org.loom.Settings".to_owned());
    let application = adw::Application::builder().application_id(&app_id).build();
    application.connect_startup(|_| {
        // Explicitly follow the desktop's light/dark preference. libadwaita's
        // default is `ColorScheme::Default`, which does exactly that; keeping
        // the call here documents the intent and works on older libadwaita.
        let _manager = adw::StyleManager::default();
    });
    application.connect_activate(build_ui);
    application.run()
}

fn build_ui(application: &adw::Application) {
    let path = configured_path();
    let config = match ConfigSet::load(&path) {
        Ok(config) => config,
        Err(err) => {
            // Keep the window usable and show the unreadable root as empty.
            eprintln!(
                "loom-settings: cannot read includes of {}: {err}",
                path.display()
            );
            ConfigSet::single(path.clone(), read(&path).unwrap_or_default())
        }
    };
    let runner: Arc<dyn CommandRunner> = Arc::new(SystemRunner);
    let app = build_application_with_config(application, config, runner);
    app.window.present();
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use loom_settings::integrations::{CommandResult, ScriptedRunner};

    use super::*;

    fn fixture(name: &str) -> serde_json::Value {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
    }

    fn response(program: &str, args: &[&str], fixture_name: &str) -> CommandResult {
        CommandResult::output(
            program,
            args.to_vec(),
            0,
            fixture(fixture_name).to_string(),
            "",
        )
    }

    /// A runner whose sidepanels validator accepts anything, so a save that is
    /// validated against the owning app before writing still reaches the file
    /// in a widget test.
    fn accepting_sidepanels_runner() -> ScriptedRunner {
        ScriptedRunner::new().on_prefix(
            "loom-sidepanels",
            &["--validate", "--config"],
            CommandResult::output("loom-sidepanels", ["--validate", "--config"], 0, "", ""),
        )
    }

    /// A runner that validates like [`accepting_sidepanels_runner`] and, for
    /// `--init`, actually writes the config the way the real tool does, so a
    /// rebuilt page has a file to read.
    struct InitWritingRunner {
        inner: ScriptedRunner,
        config: String,
    }

    impl CommandRunner for InitWritingRunner {
        fn run(&self, program: &str, args: &[&str]) -> CommandResult {
            if program == "loom-sidepanels" && args.contains(&"--init") {
                let path = args
                    .iter()
                    .position(|arg| *arg == "--config")
                    .and_then(|index| args.get(index + 1))
                    .map(PathBuf::from)
                    .expect("--init without --config");
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &self.config).unwrap();
                return CommandResult::output(
                    program,
                    args.iter().copied(),
                    0,
                    format!("wrote {}", path.display()),
                    "",
                );
            }
            self.inner.run(program, args)
        }
    }

    fn display_available() -> bool {
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
    }

    fn ensure_gtk() -> bool {
        if !display_available() {
            return false;
        }
        if gtk::is_initialized() {
            return true;
        }
        gtk::init().is_ok() && adw::init().is_ok()
    }

    fn page_count(app: &App) -> usize {
        let mut count = 0;
        let mut child = app.stack.first_child();
        while let Some(current) = child {
            count += 1;
            child = current.next_sibling();
        }
        count
    }

    fn sidebar_count(app: &App) -> usize {
        let mut pages = 0;
        let mut child = app.sidebar.first_child();
        while let Some(current) = child {
            if Page::from_name(&current.widget_name()).is_some() {
                pages += 1;
            }
            child = current.next_sibling();
        }
        pages
    }

    /// Every button label in a page, recursively (used to prove that the new
    /// controls are constructed by the headless build).
    fn button_labels(widget: &gtk::Widget) -> Vec<String> {
        fn walk(widget: &gtk::Widget, out: &mut Vec<String>) {
            if let Some(button) = widget.downcast_ref::<gtk::Button>()
                && let Some(label) = button.label()
            {
                out.push(label.to_string());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                walk(&current, out);
                child = current.next_sibling();
            }
        }
        let mut labels = Vec::new();
        walk(widget, &mut labels);
        labels
    }

    fn assert_labels(page: &gtk::Widget, expected: &[&str]) {
        let labels = button_labels(page);
        for label in expected {
            assert!(
                labels.iter().any(|candidate| candidate == label),
                "missing button `{label}` (have {labels:?})"
            );
        }
    }

    /// Whether a page contains an ActionRow with this title.
    fn has_row_title(widget: &gtk::Widget, title: &str) -> bool {
        if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>()
            && row.title().contains(title)
        {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_row_title(&current, title) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }

    /// Whether a page contains an ActionRow whose subtitle contains this text.
    fn has_row_subtitle(widget: &gtk::Widget, text: &str) -> bool {
        if let Some(row) = widget.downcast_ref::<adw::ActionRow>()
            && row
                .subtitle()
                .is_some_and(|subtitle| subtitle.contains(text))
        {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_row_subtitle(&current, text) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }

    /// Whether any label (a state pill, a button, ...) carries exactly this text.
    fn has_label_text(widget: &gtk::Widget, text: &str) -> bool {
        if let Some(label) = widget.downcast_ref::<gtk::Label>()
            && label.text() == text
        {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_label_text(&current, text) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }

    /// How many rows on a page carry exactly this title.
    fn count_rows_titled(widget: &gtk::Widget, title: &str) -> usize {
        let mut count = usize::from(
            widget
                .downcast_ref::<adw::PreferencesRow>()
                .is_some_and(|row| row.title() == title),
        );
        let mut child = widget.first_child();
        while let Some(current) = child {
            count += count_rows_titled(&current, title);
            child = current.next_sibling();
        }
        count
    }

    /// Every row with exactly this title, in widget order.
    fn rows_titled(widget: &gtk::Widget, title: &str, rows: &mut Vec<adw::PreferencesRow>) {
        if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>()
            && row.title() == title
        {
            rows.push(row.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            rows_titled(&current, title, rows);
            child = current.next_sibling();
        }
    }

    fn find_group(widget: &gtk::Widget, title: &str) -> Option<adw::PreferencesGroup> {
        if let Some(group) = widget.downcast_ref::<adw::PreferencesGroup>()
            && group.title() == title
        {
            return Some(group.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(group) = find_group(&current, title) {
                return Some(group);
            }
            child = current.next_sibling();
        }
        None
    }

    fn find_row_with_title(widget: &gtk::Widget, part: &str) -> Option<adw::PreferencesRow> {
        if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>()
            && row.title().contains(part)
        {
            return Some(row.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(row) = find_row_with_title(&current, part) {
                return Some(row);
            }
            child = current.next_sibling();
        }
        None
    }

    fn find_entry_row(widget: &gtk::Widget, title: &str) -> Option<adw::EntryRow> {
        if let Some(row) = widget.downcast_ref::<adw::EntryRow>()
            && row.title() == title
        {
            return Some(row.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(row) = find_entry_row(&current, title) {
                return Some(row);
            }
            child = current.next_sibling();
        }
        None
    }

    fn button_text(button: &gtk::Button) -> Option<String> {
        if let Some(label) = button.label() {
            return Some(label.to_string());
        }
        fn label_in(widget: &gtk::Widget) -> Option<String> {
            if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                return Some(label.text().to_string());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(text) = label_in(&current) {
                    return Some(text);
                }
                child = current.next_sibling();
            }
            None
        }
        label_in(button.upcast_ref())
    }

    fn find_button(widget: &gtk::Widget, text: &str) -> Option<gtk::Button> {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button_text(button).as_deref() == Some(text)
        {
            return Some(button.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(button) = find_button(&current, text) {
                return Some(button);
            }
            child = current.next_sibling();
        }
        None
    }

    fn find_icon_button(widget: &gtk::Widget, icon: &str) -> Option<gtk::Button> {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button.icon_name().as_deref() == Some(icon)
        {
            return Some(button.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(button) = find_icon_button(&current, icon) {
                return Some(button);
            }
            child = current.next_sibling();
        }
        None
    }

    /// A preferences group by exact title, for scoping a lookup to one editor.
    fn find_text_view(widget: &gtk::Widget) -> Option<gtk::TextView> {
        if let Some(view) = widget.downcast_ref::<gtk::TextView>() {
            return Some(view.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(view) = find_text_view(&current) {
                return Some(view);
            }
            child = current.next_sibling();
        }
        None
    }

    fn find_combo_row(widget: &gtk::Widget, title: &str) -> Option<adw::ComboRow> {
        if let Some(row) = widget.downcast_ref::<adw::ComboRow>()
            && row.title() == title
        {
            return Some(row.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(row) = find_combo_row(&current, title) {
                return Some(row);
            }
            child = current.next_sibling();
        }
        None
    }

    fn find_switch_row(widget: &gtk::Widget, title: &str) -> Option<adw::SwitchRow> {
        if let Some(row) = widget.downcast_ref::<adw::SwitchRow>()
            && row.title() == title
        {
            return Some(row.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(row) = find_switch_row(&current, title) {
                return Some(row);
            }
            child = current.next_sibling();
        }
        None
    }

    /// The first plain [`gtk::Switch`] inside `widget` (titled rows carry one
    /// as a suffix instead of being a `SwitchRow`).
    fn find_switch(widget: &gtk::Widget) -> Option<gtk::Switch> {
        if let Some(switch) = widget.downcast_ref::<gtk::Switch>() {
            return Some(switch.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(switch) = find_switch(&current) {
                return Some(switch);
            }
            child = current.next_sibling();
        }
        None
    }

    fn find_dropdown(widget: &gtk::Widget) -> Option<gtk::DropDown> {
        if let Some(dropdown) = widget.downcast_ref::<gtk::DropDown>() {
            return Some(dropdown.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(dropdown) = find_dropdown(&current) {
                return Some(dropdown);
            }
            child = current.next_sibling();
        }
        None
    }

    fn click(button: &gtk::Button) {
        button.emit_by_name::<()>("clicked", &[]);
    }

    /// Clicks a button by label in an open alert dialog. Answered dialogs can
    /// stay in the widget tree, so only dialogs `App::confirm` still marks as
    /// open are searched, and the label must be unambiguous among them:
    /// clicking a stale dialog would make an assertion pass for the wrong
    /// reason.
    fn click_toplevel_button(label: &str) -> bool {
        let mut alerts = Vec::new();
        for toplevel in gtk::Window::list_toplevels() {
            collect_alerts(toplevel.upcast_ref(), &mut alerts);
        }
        let mut matches = Vec::new();
        for alert in alerts
            .iter()
            .filter(|alert| alert.widget_name() == "loom-alert-open")
        {
            if let Some(button) = find_button(alert.upcast_ref(), label) {
                matches.push(button);
            }
        }
        match matches.len() {
            0 => false,
            1 => {
                click(&matches[0]);
                true
            }
            count => panic!("`{label}` appears in {count} open alert dialogs"),
        }
    }

    fn collect_alerts(widget: &gtk::Widget, found: &mut Vec<adw::AlertDialog>) {
        if let Some(dialog) = widget.downcast_ref::<adw::AlertDialog>() {
            found.push(dialog.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            collect_alerts(&current, found);
            child = current.next_sibling();
        }
    }

    fn pump(milliseconds: u64) {
        let context = gtk::glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(milliseconds);
        while std::time::Instant::now() < deadline {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Sets an environment variable for one scope and restores it afterwards.
    ///
    /// The Sidepanels and Services pages resolve their config path from the
    /// environment when they are built, so a widget test points them at a
    /// fixture instead of the real user config.
    struct EnvGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let previous = std::env::var_os(key);
            // SAFETY: no other test reads this variable; it is only read by
            // the pages built on this thread while the guard is alive.
            unsafe { std::env::set_var(key, value) };
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // SAFETY: see `EnvGuard::set`.
            unsafe {
                match &self.previous {
                    Some(value) => std::env::set_var(self.key, value),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    /// Emits the `activated` signal of a panel list row.
    fn activate_row(row: &adw::PreferencesRow) {
        let row = row
            .downcast_ref::<adw::ActionRow>()
            .expect("the row is not an ActionRow");
        adw::prelude::ActionRowExt::activate(row);
    }

    fn has_group_title(widget: &gtk::Widget, title: &str) -> bool {
        if let Some(group) = widget.downcast_ref::<adw::PreferencesGroup>()
            && group.title() == title
        {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_group_title(&current, title) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }

    fn find_view_stack(widget: &gtk::Widget) -> Option<adw::ViewStack> {
        if let Some(stack) = widget.downcast_ref::<adw::ViewStack>() {
            return Some(stack.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(stack) = find_view_stack(&current) {
                return Some(stack);
            }
            child = current.next_sibling();
        }
        None
    }

    /// The `(name, title)` of every child of a page's internal view stack, in
    /// order. The switcher titles come from these pages, so this asserts both
    /// the tab count and their labels.
    fn view_stack_pages(widget: &gtk::Widget) -> Vec<(String, String)> {
        let stack = find_view_stack(widget).expect("the page has no internal tabs");
        let pages = stack.pages();
        let mut out = Vec::new();
        for position in 0..pages.n_items() {
            let Some(page) = pages.item(position).and_downcast::<adw::ViewStackPage>() else {
                continue;
            };
            out.push((
                page.name().map(|name| name.to_string()).unwrap_or_default(),
                page.title()
                    .map(|title| title.to_string())
                    .unwrap_or_default(),
            ));
        }
        out
    }

    fn assert_view_stack_pages(widget: &gtk::Widget, expected: &[(&str, &str)]) {
        let pages = view_stack_pages(widget);
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(name, title)| ((*name).to_owned(), (*title).to_owned()))
            .collect();
        assert_eq!(pages, expected);
    }

    fn has_tooltip(widget: &gtk::Widget, text: &str) -> bool {
        if widget
            .tooltip_text()
            .is_some_and(|tooltip| tooltip.contains(text))
        {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_tooltip(&current, text) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }

    fn has_color_picker(widget: &gtk::Widget) -> bool {
        if widget.is::<gtk::ColorDialogButton>() {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_color_picker(&current) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }

    #[test]
    fn page_catalog_is_complete_and_unique() {
        let mut names = std::collections::BTreeSet::new();
        for page in Page::ALL {
            assert!(names.insert(page.name()), "duplicate page {}", page.name());
            assert!(!page.title().is_empty());
            assert!(!page.icon().is_empty());
        }
        assert_eq!(names.len(), 12);
        assert_eq!(Page::from_name("compositor"), Some(Page::Compositor));
        assert_eq!(Page::from_name("shaders"), Some(Page::Shaders));
        assert_eq!(Page::from_name("workspaces"), Some(Page::Workspaces));
        assert_eq!(Page::from_name("nope"), None);
    }

    /// An absent key shows niri's effective default, not the control's zero.
    fn absent_rows_show_niri_defaults() {
        if !ensure_gtk() {
            return;
        }
        let catalog = loom_settings::catalog_for("");
        let row = |path: &str, value: Option<&str>| {
            let spec = catalog
                .iter()
                .find(|spec| spec.path == path)
                .unwrap_or_else(|| panic!("missing {path}"))
                .clone();
            settings::build_row(spec, value)
        };

        // A default-true Bool must look on, not off.
        match row("grid-overview.grid-all-monitors", None).control {
            settings::Control::Switch(switch) => assert!(switch.is_active()),
            _ => panic!("grid-all-monitors is not a switch"),
        }
        // A default-false Bool still looks off.
        match row("layout.shadow.draw-behind-window", None).control {
            settings::Control::Switch(switch) => assert!(!switch.is_active()),
            _ => panic!("draw-behind-window is not a switch"),
        }
        // A number shows its niri default instead of the minimum.
        for (path, expected) in [
            ("layout.gaps", 16.0),
            ("input.keyboard.repeat-delay", 600.0),
            // niri's shader speed defaults to 1, not the control's 0.
            ("layout.focus-ring.shader.speed", 1.0),
        ] {
            match row(path, None).control {
                settings::Control::Spin(spin) => assert_eq!(spin.value(), expected, "{path}"),
                _ => panic!("{path} is not a spin"),
            }
        }
        // An explicit value wins over the default.
        match row("layout.gaps", Some("4")).control {
            settings::Control::Spin(spin) => assert_eq!(spin.value(), 4.0),
            _ => panic!("gaps is not a spin"),
        }
        // The default is the initial value: an untouched row writes nothing.
        let untouched = row("layout.gaps", None);
        assert_eq!(untouched.initial, "16");
        assert!(
            settings::pending_edits(std::slice::from_ref(&untouched))
                .edits
                .is_empty(),
            "an untouched default row produced an edit"
        );
    }

    /// A multi-token choice (`cubic-bezier 0.4 0 0.2 1`) keeps its extra
    /// tokens while its leading choice stays selected, so an untouched row
    /// never overwrites it with a bare `linear`.
    fn multi_token_choice_rows_keep_their_value() {
        if !ensure_gtk() {
            return;
        }
        let path = "animations.layer-open.curve";
        let spec = loom_settings::catalog_for("")
            .into_iter()
            .find(|spec| spec.path == path)
            .expect("curve row");
        let row = settings::build_row(spec, Some("cubic-bezier 0.4 0 0.2 1"));
        let combo = match &row.control {
            settings::Control::Combo(combo, _) => combo.clone(),
            _ => panic!("curve is not a combo"),
        };
        assert_eq!(combo.selected(), 4, "cubic-bezier is the fifth choice");
        let pending = settings::pending_edits(std::slice::from_ref(&row));
        assert!(
            pending.edits.is_empty(),
            "an untouched row produced an edit"
        );

        // Deliberately picking another curve is a real edit.
        combo.set_selected(0);
        let pending = settings::pending_edits(std::slice::from_ref(&row));
        assert!(pending.errors.is_empty());
        assert_eq!(pending.edits.len(), 1);
        assert_eq!(pending.edits[0].value.trim_matches('"'), "linear");
    }

    /// A OneOfInt row maps every allowed value to its entry, and an
    /// out-of-set stored value is shown as it is rather than as the first
    /// allowed one.
    fn one_of_int_rows_map_values_and_show_an_invalid_one() {
        if !ensure_gtk() {
            return;
        }
        let catalog = loom_settings::catalog_for("output \"eDP-1\" {\n}\n");
        let spec = catalog
            .into_iter()
            .find(|spec| spec.path == "output \"eDP-1\".max-bpc")
            .expect("max-bpc row");
        let combo = |value: &str| {
            let row = settings::build_row(spec.clone(), Some(value));
            let (combo, choices) = match &row.control {
                settings::Control::Combo(combo, choices) => (combo.clone(), choices.clone()),
                _ => panic!("max-bpc is not a combo"),
            };
            (row, combo, choices)
        };

        let (_, widget, choices) = combo("10");
        assert_eq!(choices[widget.selected() as usize], "10");

        let (row, widget, choices) = combo("7");
        assert_eq!(choices[widget.selected() as usize], "7");
        assert!(
            settings::pending_edits(std::slice::from_ref(&row))
                .edits
                .is_empty(),
            "an untouched invalid row produced an edit"
        );

        widget.set_selected(choices.iter().position(|c| c == "6").unwrap() as u32);
        let pending = settings::pending_edits(std::slice::from_ref(&row));
        assert_eq!(pending.edits.len(), 1);
        assert_eq!(pending.edits[0].value, "6");
    }

    /// A repeated key is an ordered list: editing one entry keeps the others,
    /// removing deletes the right one, and moving reorders them.
    fn repeatable_rows_model_ordered_lists() {
        if !ensure_gtk() {
            return;
        }
        let text = "debug {\n    ignore-drm-device \"/dev/dri/card1\"\n    ignore-drm-device \"/dev/dri/card2\"\n}\n";
        let path = "debug.ignore-drm-device";
        let spec = loom_settings::catalog_for(text)
            .into_iter()
            .find(|spec| spec.path == path)
            .expect("ignore-drm-device is catalogued");
        let value = loom_settings::current(text, path).unwrap();
        let row = settings::build_row(spec, value.as_deref());
        let entries = match &row.control {
            settings::Control::Repeatable(entries) => entries.clone(),
            _ => panic!("ignore-drm-device is not a repeatable row"),
        };
        assert_eq!(entries.borrow().len(), 2);

        // Editing the second entry keeps the first.
        entries.borrow()[1].set_text("/dev/dri/card9");
        let pending = settings::pending_edits(std::slice::from_ref(&row));
        assert_eq!(pending.errors, Vec::<String>::new());
        assert_eq!(pending.edits.len(), 1);
        let patched = loom_settings::patch(text, &pending.edits[0]).unwrap();
        assert_eq!(
            loom_settings::nodes::repeated_values(&patched, path).unwrap(),
            vec!["/dev/dri/card1", "/dev/dri/card9"]
        );

        // Removing the first entry deletes exactly the first one.
        let remove = find_button(entries.borrow()[0].upcast_ref(), "Remove").unwrap();
        click(&remove);
        assert_eq!(entries.borrow().len(), 1);
        let pending = settings::pending_edits(std::slice::from_ref(&row));
        let patched = loom_settings::patch(&patched, &pending.edits[0]).unwrap();
        assert_eq!(
            loom_settings::nodes::repeated_values(&patched, path).unwrap(),
            vec!["/dev/dri/card9"]
        );

        // Adding appends an entry, and moving it up reorders the list.
        let add = find_button(&row.widget, "Add entry").unwrap();
        click(&add);
        assert_eq!(entries.borrow().len(), 2);
        entries.borrow()[1].set_text("/dev/dri/card3");
        let up = find_icon_button(entries.borrow()[1].upcast_ref(), "go-up-symbolic").unwrap();
        click(&up);
        let pending = settings::pending_edits(std::slice::from_ref(&row));
        let patched = loom_settings::patch(&patched, &pending.edits[0]).unwrap();
        assert_eq!(
            loom_settings::nodes::repeated_values(&patched, path).unwrap(),
            vec!["/dev/dri/card3", "/dev/dri/card9"]
        );
    }

    /// GTK objects have thread affinity, so every widget test runs here, in
    /// one test process and on one thread.
    #[test]
    fn gui_workflows() {
        if !ensure_gtk() {
            return;
        }
        headless_control_center_builds_every_page();
        absent_rows_show_niri_defaults();
        multi_token_choice_rows_keep_their_value();
        one_of_int_rows_map_values_and_show_an_invalid_one();
        async_work_shows_the_busy_state_and_returns_on_the_main_loop();
        saving_edits_writes_the_owning_include_and_not_the_root();
        repeatable_rows_model_ordered_lists();
        buttons_and_file_propagation();
        shaders_page_builds();
        shader_preset_remove_targets_the_owning_file();
        duplicate_preset_names_disable_the_row();
        cross_file_duplicate_preset_names_disable_the_row();
        workspaces_page_builds();
        sidepanels_panels_tab();
        sidepanels_rows_tab();
        sidepanels_outputs_tab();
        sidepanels_profiles_tab();
        sidepanels_rules_tab();
        sidepanels_rebuilds_after_init_and_advanced_saves();
        sidepanels_validation_runs_off_the_gtk_thread();
        displays_mirror_apply_reaches_the_monitor_cli();
        automation_plugins_group();
    }

    /// The Automation page's Plugins group lists the companion's plugins, runs
    /// their actions through the CLI, and shows an error row when the daemon
    /// cannot be reached.
    fn automation_plugins_group() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.PluginsTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let list_args = ["call", "plugins", "list"];
        let reload_args = ["call", "plugins", "reload", r#"{"id":"echo"}"#];
        let runner = Arc::new(
            ScriptedRunner::new()
                .on(
                    "loom-companion",
                    &list_args,
                    CommandResult::output(
                        "loom-companion",
                        list_args,
                        0,
                        r#"{"kind":"value","value":{"count":2,"plugins":[{"id":"echo","state":"Loaded","runtime":"service"},{"id":"boom","state":{"Failed":"timeout"},"runtime":"compiled"}]}}"#,
                        "",
                    ),
                )
                .on(
                    "loom-companion",
                    &reload_args,
                    CommandResult::output(
                        "loom-companion",
                        reload_args,
                        0,
                        r#"{"kind":"value","value":{"id":"echo","reloaded":true}}"#,
                        "",
                    ),
                ),
        );
        let app = build_application(
            &application,
            std::env::temp_dir().join("loom-settings-plugins-config.kdl"),
            String::new(),
            runner.clone() as Arc<dyn CommandRunner>,
        );

        let automation = app
            .stack
            .child_by_name(Page::Automation.name())
            .expect("the Automation page is not in the stack");
        let group = find_group(&automation, "Plugins").expect("the Plugins group is missing");
        let group = group.upcast::<gtk::Widget>();
        for plugin in ["echo", "boom"] {
            assert!(
                has_row_title(&group, plugin),
                "the plugin `{plugin}` is not listed"
            );
        }
        assert!(
            has_row_subtitle(&group, "runtime: service"),
            "the plugin runtime is not shown"
        );
        assert!(
            has_label_text(&group, "Loaded"),
            "the loaded state chip is missing"
        );
        assert!(
            has_label_text(&group, "Failed: timeout"),
            "the failed state chip is missing"
        );
        assert_labels(&group, &["Enable", "Disable", "Reload", "Refresh"]);

        fn plugin_list_calls(runner: &ScriptedRunner) -> usize {
            runner
                .calls()
                .iter()
                .filter(|call| call.as_str() == "loom-companion call plugins list")
                .count()
        }

        // Refresh re-reads the list from the companion.
        let before = plugin_list_calls(&runner);
        click(&find_button(&group, "Refresh").expect("the Refresh button is missing"));
        pump(150);
        assert_eq!(
            plugin_list_calls(&runner),
            before + 1,
            "Refresh did not re-read the plugin list (calls: {:?})",
            runner.calls()
        );

        // Reload asks first, then calls the companion.
        let automation = app
            .stack
            .child_by_name(Page::Automation.name())
            .expect("the Automation page is not in the stack");
        let group = find_group(&automation, "Plugins").expect("the Plugins group is missing");
        let group = group.upcast::<gtk::Widget>();
        let row = find_row_with_title(&group, "echo").expect("the echo row is missing");
        click(&find_button(row.upcast_ref(), "Reload").expect("the Reload button is missing"));
        pump(60);
        assert!(
            click_toplevel_button("Reload plugin"),
            "the plugin action confirmation was not shown"
        );
        let expected = r#"loom-companion call plugins reload {"id":"echo"}"#;
        for _ in 0..100 {
            if runner.calls().iter().any(|call| call == expected) {
                break;
            }
            pump(50);
        }
        assert!(
            runner.calls().iter().any(|call| call == expected),
            "Reload did not run `{expected}` (calls: {:?})",
            runner.calls()
        );

        // A companion that cannot be reached must show an error row, not an
        // empty success.
        let unreachable = Arc::new(ScriptedRunner::new().on(
            "loom-companion",
            &list_args,
            CommandResult::output(
                "loom-companion",
                list_args,
                1,
                "",
                "cannot connect to the companion socket",
            ),
        ));
        let app = build_application(
            &application,
            std::env::temp_dir().join("loom-settings-plugins-unreachable.kdl"),
            String::new(),
            unreachable as Arc<dyn CommandRunner>,
        );
        let automation = app
            .stack
            .child_by_name(Page::Automation.name())
            .expect("the Automation page is not in the stack");
        let group = find_group(&automation, "Plugins").expect("the Plugins group is missing");
        assert!(
            has_row_title(&group.upcast::<gtk::Widget>(), "Plugins unavailable"),
            "an unreachable companion did not show an error row"
        );
    }

    /// The Shaders page groups every shader catalog section and the preset
    /// management rows, using the same catalog machinery as Compositor.
    fn shaders_page_builds() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.ShadersTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let path = std::env::temp_dir().join("loom-settings-shaders-config.kdl");
        let text = "\
global-shader {
    enable
    redraw \"auto\"
}
region-shader {
    geometry x=0 y=0 width=320 height=180
}
layout {
    focus-ring {
        shader {
            speed 1.5
        }
    }
}
output \"eDP-1\" {
    shader {
        path \"/tmp/output.frag\"
    }
}
window-shaders {
    preset \"video\" {
        path \"/tmp/video.frag\"
    }
}
output-shaders {
    preset \"warm\" {
        path \"/tmp/warm.frag\"
    }
}
";
        let app = build_application(
            &application,
            path.clone(),
            text.to_owned(),
            Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
        );

        let page = app
            .stack
            .child_by_name(Page::Shaders.name())
            .expect("the Shaders page is not in the stack");
        assert!(
            page.is::<gtk::Box>(),
            "the Shaders page is not a catalog page"
        );
        for title in [
            "Global shader",
            "Region shader",
            "Decoration shader",
            "Output shaders",
            "Window shader presets",
            "Output shader presets",
            "Preset blocks",
        ] {
            assert!(
                has_group_title(&page, title),
                "missing shader group `{title}`"
            );
        }
        assert_labels(&page, &["Add preset"]);
        assert_view_stack_pages(
            &page,
            &[
                ("global", "Global"),
                ("region", "Region"),
                ("decoration", "Decoration"),
                ("outputs", "Outputs"),
                ("presets", "Presets"),
            ],
        );

        // Creating and removing a preset goes through the patcher, not a
        // second config model.
        {
            let entry = find_entry_row(&page, "New preset name").unwrap();
            entry.set_text("test-preset");
            click(&find_button(&page, "Add preset").unwrap());
        }
        pump(120);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("preset \"test-preset\""),
            "Add preset did not write the preset block"
        );
        {
            let page = app.stack.child_by_name(Page::Shaders.name()).unwrap();
            let row = find_row_with_title(&page, "window-shaders preset \"test-preset\"").unwrap();
            click(&find_button(row.upcast_ref(), "Remove").unwrap());
        }
        pump(120);
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("test-preset"),
            "Remove preset did not remove the preset block"
        );
    }

    /// With the same parent block in several files, Remove edits the file that
    /// owns the clicked preset (the first one here), not the last matching one.
    fn shader_preset_remove_targets_the_owning_file() {
        if !ensure_gtk() {
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "loom-settings-shaders-multi-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.join("config.kdl");
        std::fs::write(
            &root,
            "include \"extra.kdl\"\nwindow-shaders {\n    preset \"root-preset\" {\n        path \"/tmp/root.frag\"\n    }\n}\n",
        )
        .unwrap();
        let extra = dir.join("extra.kdl");
        std::fs::write(
            &extra,
            "window-shaders {\n    preset \"extra-preset\" {\n        path \"/tmp/extra.frag\"\n    }\n}\n",
        )
        .unwrap();

        let application = adw::Application::builder()
            .application_id("org.loom.Settings.ShadersFilesTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let app = build_application_with_config(
            &application,
            ConfigSet::load(&root).unwrap(),
            Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
        );

        let page = app
            .stack
            .child_by_name(Page::Shaders.name())
            .expect("the Shaders page is not in the stack");
        let row = find_row_with_title(&page, "window-shaders preset \"root-preset\"")
            .expect("the preset from the first file is not listed");
        click(&find_button(row.upcast_ref(), "Remove").unwrap());
        pump(120);

        let root_text = std::fs::read_to_string(&root).unwrap();
        assert!(
            !root_text.contains("root-preset"),
            "the preset in the first file was not removed: {root_text}"
        );
        assert!(
            std::fs::read_to_string(&extra)
                .unwrap()
                .contains("extra-preset"),
            "the other file's preset was removed instead"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A preset name declared twice has no unambiguous field rows, is called
    /// out in the page, and its Remove button is disabled.
    fn duplicate_preset_names_disable_the_row() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.DuplicatePresetTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let path = std::env::temp_dir().join("loom-settings-duplicate-preset.kdl");
        let text = "\
window-shaders {
    preset \"video\" {
        path \"/tmp/a.frag\"
    }
    preset \"video\" {
        path \"/tmp/b.frag\"
    }
}
";
        let app = build_application(
            &application,
            path,
            text.to_owned(),
            Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
        );
        let page = app
            .stack
            .child_by_name(Page::Shaders.name())
            .expect("the Shaders page is not in the stack");
        assert!(
            has_row_title(&page, "Duplicate preset \"video\""),
            "the duplicate preset is not reported"
        );
        assert!(
            find_row_with_title(&page, "video:").is_none(),
            "an ambiguous preset still has editable field rows"
        );
        let row = find_row_with_title(&page, "window-shaders preset \"video\"")
            .expect("the duplicated preset block is not listed");
        let remove = find_button(row.upcast_ref(), "Remove").expect("no Remove button");
        assert!(!remove.is_sensitive(), "Remove is enabled for a duplicate");
    }

    /// The same preset name in two files is one merged-config duplicate: it is
    /// reported once and every row for it, in both files, is disabled.
    fn cross_file_duplicate_preset_names_disable_the_row() {
        if !ensure_gtk() {
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "loom-settings-shaders-duplicate-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.join("config.kdl");
        std::fs::write(
            &root,
            "include \"extra.kdl\"\nwindow-shaders {\n    preset \"video\" {\n        path \"/tmp/root.frag\"\n    }\n}\n",
        )
        .unwrap();
        let extra = dir.join("extra.kdl");
        std::fs::write(
            &extra,
            "window-shaders {\n    preset \"video\" {\n        path \"/tmp/extra.frag\"\n    }\n}\n",
        )
        .unwrap();

        let application = adw::Application::builder()
            .application_id("org.loom.Settings.CrossFileDuplicatePresetTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let app = build_application_with_config(
            &application,
            ConfigSet::load(&root).unwrap(),
            Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
        );

        let page = app
            .stack
            .child_by_name(Page::Shaders.name())
            .expect("the Shaders page is not in the stack");
        assert!(
            has_row_title(&page, "Duplicate preset \"video\""),
            "the cross-file duplicate preset is not reported"
        );
        assert!(
            find_row_with_title(&page, "video:").is_none(),
            "an ambiguous preset still has editable field rows"
        );
        let mut rows = Vec::new();
        rows_titled(&page, "window-shaders preset \"video\"", &mut rows);
        assert_eq!(rows.len(), 2, "one row per file should be listed");
        for row in &rows {
            let remove = find_button(row.upcast_ref(), "Remove").expect("no Remove button");
            assert!(
                !remove.is_sensitive(),
                "Remove is enabled for a cross-file duplicate"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Workspaces page lists the named-workspace catalog rows, adds and
    /// removes workspace blocks through the patcher, and shows the runtime
    /// workspaces read from the compositor.
    fn workspaces_page_builds() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.WorkspacesTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir =
            std::env::temp_dir().join(format!("loom-settings-workspaces-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.kdl");
        std::fs::write(
            &path,
            "workspace \"chat\" {\n    hidden true\n}\nworkspace \"media\"\n",
        )
        .unwrap();

        let workspace_json = r#"[{"id":1,"idx":1,"name":"chat","output":"eDP-1","is_active":true,"is_focused":true,"active_window_id":null},{"id":2,"idx":2,"name":null,"output":null,"is_active":false,"is_focused":false,"active_window_id":null}]"#;
        let args = ["msg", "--json", "workspaces"];
        // The page does not know whether the upstream or the Loom client is
        // installed, so answer for both (like the headless page test).
        let runner = Arc::new(
            ScriptedRunner::new()
                .on(
                    "niri",
                    &args,
                    CommandResult::output("niri", args, 0, workspace_json, ""),
                )
                .on(
                    "loom-niri",
                    &args,
                    CommandResult::output("loom-niri", args, 0, workspace_json, ""),
                ),
        );
        let app = build_application(
            &application,
            path.clone(),
            std::fs::read_to_string(&path).unwrap(),
            runner.clone() as Arc<dyn CommandRunner>,
        );

        let page = app
            .stack
            .child_by_name(Page::Workspaces.name())
            .expect("the Workspaces page is not in the stack");
        assert!(
            page.is::<gtk::Box>(),
            "the Workspaces page is not a catalog page"
        );
        for title in [
            "Workspaces",
            "Workspace blocks",
            "Workspaces (this session)",
        ] {
            assert!(
                has_group_title(&page, title),
                "missing workspace group `{title}`"
            );
        }
        assert!(has_row_title(&page, "chat: Hidden"));
        assert!(has_row_title(&page, "Workspace 1 · chat"));
        assert!(
            has_row_title(&page, "Workspace 2 · unnamed"),
            "an unnamed runtime workspace was not listed"
        );
        assert_labels(&page, &["Add workspace", "Refresh"]);
        assert_view_stack_pages(
            &page,
            &[("appearance", "Appearance"), ("bindings", "Bindings")],
        );

        // Adding and removing a block goes through the patcher.
        {
            let entry = find_entry_row(&page, "New workspace name").unwrap();
            entry.set_text("scratch");
            click(&find_button(&page, "Add workspace").unwrap());
        }
        pump(120);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("workspace \"scratch\""),
            "Add workspace did not write the workspace block"
        );
        {
            let page = app.stack.child_by_name(Page::Workspaces.name()).unwrap();
            let row = find_row_with_title(&page, "workspace \"scratch\"").unwrap();
            click(&find_button(row.upcast_ref(), "Remove").unwrap());
        }
        pump(120);
        assert!(
            !std::fs::read_to_string(&path).unwrap().contains("scratch"),
            "Remove workspace did not remove the workspace block"
        );

        // Refresh re-reads the runtime list from the compositor.
        let workspace_calls = || {
            runner
                .calls()
                .iter()
                .filter(|call| call.ends_with("msg --json workspaces"))
                .count()
        };
        let before = workspace_calls();
        {
            let page = app.stack.child_by_name(Page::Workspaces.name()).unwrap();
            click(&find_button(&page, "Refresh").unwrap());
        }
        pump(120);
        assert_eq!(
            workspace_calls(),
            before + 1,
            "Refresh did not re-read the runtime workspaces"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Side panels page's Panels tab lists the config panels, loads every
    /// scalar into the form, and writes edits through the integration.
    fn sidepanels_panels_tab() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SidepanelsTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-panels-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json"),
            &config_path,
        )
        .unwrap();

        // The app resolves its own config path from the environment, so point
        // it at the fixture only while the pages are built.
        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &config_path);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert_view_stack_pages(
            &page,
            &[
                ("panels", "Panels"),
                ("rows", "Rows"),
                ("outputs", "Outputs"),
                ("profiles", "Profiles"),
                ("rules", "Rules"),
                ("stack", "Window stack"),
                ("layouts", "Layouts"),
                ("advanced", "Advanced"),
            ],
        );

        // Both fixture panels are listed with their summary.
        assert!(
            has_row_title(&page, "Panel 0 · LOOM"),
            "the first fixture panel is not listed"
        );
        assert!(
            has_row_title(&page, "Panel 1 · BAR"),
            "the second fixture panel is not listed"
        );
        assert!(
            has_row_subtitle(&page, "bottom edge · HDMI-1 · 480×48 px"),
            "the panel summary is incomplete"
        );

        // Selecting a panel loads every scalar into the form.
        let row = find_row_with_title(&page, "Panel 1 · BAR").expect("panel 1 is not listed");
        activate_row(&row);
        pump(60);
        let side = find_combo_row(&page, "Side").expect("the side choice is missing");
        assert_eq!(side.selected(), 3, "the bottom side was not selected");
        for (title, text) in [
            ("Width", "480"),
            ("Margin", "0"),
            ("Padding", "6"),
            ("Row height", "24"),
            ("Height", "48"),
            ("Title", "BAR"),
            ("Reveal", "4"),
            ("Output", "HDMI-1"),
        ] {
            let entry = find_entry_row(&page, title)
                .unwrap_or_else(|| panic!("the `{title}` entry is missing"));
            assert_eq!(entry.text(), text, "`{title}` did not load the panel");
        }
        let auto_hide =
            find_switch_row(&page, "Auto hide").expect("the auto-hide switch is missing");
        assert!(
            auto_hide.is_active(),
            "the fixture's auto-hide is not shown"
        );
        let floating = find_switch_row(&page, "Floating").expect("the floating switch is missing");
        assert!(floating.is_active(), "the fixture's floating is not shown");

        // A save with several changed fields writes them in one go, through
        // the integration (unknown sibling fields survive), and leaves exactly
        // one backup holding the file as it was before the save.
        let backups = || {
            std::fs::read_dir(&dir)
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .contains(".bak-")
                })
                .count()
        };
        let before_file = std::fs::read(&config_path).unwrap();
        auto_hide.set_active(false);
        find_entry_row(&page, "Width")
            .expect("the Width entry is missing")
            .set_text("500");
        find_entry_row(&page, "Margin")
            .expect("the Margin entry is missing")
            .set_text("2");
        click(&find_button(&page, "Save panel").expect("Save panel is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["panels"][1]["auto_hide"],
            serde_json::json!(false),
            "Save did not write auto_hide"
        );
        assert_eq!(
            saved["panels"][1]["width"],
            serde_json::json!(500),
            "Save did not write width"
        );
        assert_eq!(
            saved["panels"][1]["margin"],
            serde_json::json!(2),
            "Save did not write margin"
        );
        assert_eq!(
            saved["panels"][1]["future_panel"],
            serde_json::json!("kept"),
            "an unknown panel field was lost"
        );
        assert_eq!(
            saved["panels"][0]["title"],
            serde_json::json!("LOOM"),
            "the other panel was touched"
        );
        assert_eq!(
            backups(),
            1,
            "a three-field save must create exactly one backup"
        );
        let backup = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .expect("no backup was written");
        assert_eq!(
            std::fs::read(backup.path()).unwrap(),
            before_file,
            "the backup must be the file as it was before the save"
        );

        // An invalid width writes nothing: the side change before it must not
        // be applied either, and the form keeps both edits.
        let before_backups = backups();
        let before_file = std::fs::read(&config_path).unwrap();
        side.set_selected(0);
        let width = find_entry_row(&page, "Width").expect("the Width entry is missing");
        width.set_text("not a number");
        click(&find_button(&page, "Save panel").expect("Save panel is missing"));
        pump(60);
        assert_eq!(
            std::fs::read(&config_path).unwrap(),
            before_file,
            "an invalid width partially saved the panel"
        );
        assert_eq!(backups(), before_backups, "an invalid width wrote a backup");
        assert_eq!(
            width.text(),
            "not a number",
            "the form was reloaded and lost the edits"
        );
        assert_eq!(
            side.selected(),
            0,
            "the form was reloaded and lost the side edit"
        );

        // Add is a discarding action: it asks first while the form has
        // unsaved edits, and cancelling keeps them.
        click(&find_button(&page, "Add panel").expect("Add panel is missing"));
        pump(60);
        assert!(
            !has_row_title(&page, "Panel 2"),
            "Add panel ran before the discard was confirmed"
        );
        assert!(
            click_toplevel_button("Cancel"),
            "the panel discard confirmation was not shown"
        );
        pump(60);
        assert_eq!(
            width.text(),
            "not a number",
            "cancelling the discard lost the form's edits"
        );
        assert!(
            !has_row_title(&page, "Panel 2"),
            "cancelling the discard still added a panel"
        );

        // Add appends a panel and updates the list.
        click(&find_button(&page, "Add panel").expect("Add panel is missing"));
        pump(60);
        assert!(
            click_toplevel_button("Discard changes"),
            "the panel discard confirmation was not shown"
        );
        pump(60);
        assert!(
            has_row_title(&page, "Panel 2"),
            "Add panel did not update the list"
        );
        // Remove deletes the selected panel and updates the list.
        let row = find_row_with_title(&page, "Panel 2").expect("the added panel is not listed");
        activate_row(&row);
        pump(60);
        click(&find_button(&page, "Remove panel").expect("Remove panel is missing"));
        pump(60);
        assert!(
            !has_row_title(&page, "Panel 2"),
            "Remove panel did not update the list"
        );

        // An unrecognized side is shown as unknown and is not rewritten by an
        // unrelated save.
        let unknown_path = dir.join("unknown-side.json");
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        value["panels"][1]["side"] = serde_json::json!("botom");
        value["panels"][1]["auto_hide"] = serde_json::json!(true);
        std::fs::write(&unknown_path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &unknown_path);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        let row = find_row_with_title(&page, "Panel 1 · BAR").expect("panel 1 is not listed");
        activate_row(&row);
        pump(60);
        let side = find_combo_row(&page, "Side").expect("the side choice is missing");
        assert_eq!(
            side.selected(),
            4,
            "an unknown side is not shown as unknown"
        );
        let auto_hide =
            find_switch_row(&page, "Auto hide").expect("the auto-hide switch is missing");
        assert!(auto_hide.is_active(), "the panel's auto-hide is not shown");
        auto_hide.set_active(false);
        click(&find_button(&page, "Save panel").expect("Save panel is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&unknown_path).unwrap()).unwrap();
        assert_eq!(
            saved["panels"][1]["side"],
            serde_json::json!("botom"),
            "an unrelated save rewrote the unknown side"
        );
        assert_eq!(
            saved["panels"][1]["auto_hide"],
            serde_json::json!(false),
            "the auto-hide edit was not saved"
        );

        // A missing config is not an empty editor: the page offers to create
        // one with the existing Init action.
        let missing = dir.join("missing.json");
        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &missing);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert!(
            has_row_title(&page, "No config file"),
            "a missing config is not reported"
        );
        assert_labels(&page, &["Init"]);
        assert!(
            find_switch_row(&page, "Auto hide").is_none(),
            "a missing config must not show an empty editor"
        );

        // A malformed config is an error row, not an editor, and nothing is
        // written or backed up while the page is built.
        let malformed = dir.join("malformed.json");
        std::fs::write(&malformed, "{not json").unwrap();
        let before = std::fs::read(&malformed).unwrap();
        let backups_before = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .count();
        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &malformed);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert!(
            has_row_title(&page, "Cannot read configuration"),
            "a malformed config is not reported"
        );
        assert!(
            !has_row_title(&page, "Panel 0"),
            "a malformed config must not show an editor"
        );
        assert_eq!(
            std::fs::read(&malformed).unwrap(),
            before,
            "building the page rewrote the malformed config"
        );
        let backups_after = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak-"))
            .count();
        assert_eq!(
            backups_after, backups_before,
            "a malformed config produced a backup"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Side panels page's Rows tab lists a panel's rows, loads a row into
    /// the form, and writes edits through the row integration helpers.
    fn sidepanels_rows_tab() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SidepanelsRowsTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-rows-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json"),
            &config_path,
        )
        .unwrap();

        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &config_path);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");

        // The first panel's rows are listed with their summary.
        assert!(
            has_row_title(&page, "Row 0 · Workspaces"),
            "the first row is not listed"
        );
        assert!(
            has_row_title(&page, "Row 1 · Separator"),
            "the separator row is not listed"
        );
        assert!(
            has_row_subtitle(&page, "separator"),
            "the separator summary is missing"
        );

        // Selecting another panel lists only that panel's rows.
        let panel = find_combo_row(&page, "Panel").expect("the panel selector is missing");
        panel.set_selected(1);
        pump(60);
        assert!(
            has_row_title(&page, "Row 0 · Clock"),
            "the second panel's row is not listed"
        );
        assert!(
            !has_row_title(&page, "Row 0 · Workspaces"),
            "the first panel's rows are still listed"
        );
        assert!(
            has_row_subtitle(&page, "datetime module"),
            "the module summary is missing"
        );

        // Selecting a row loads its fields into the form.
        let row = find_row_with_title(&page, "Row 0 · Clock").expect("the row is not listed");
        activate_row(&row);
        pump(60);
        for (title, text) in [("Label", "Clock"), ("Module", "datetime")] {
            let entry = find_entry_row(&page, title)
                .unwrap_or_else(|| panic!("the `{title}` entry is missing"));
            assert!(
                entry.text().contains(text),
                "`{title}` did not load the row: {}",
                entry.text()
            );
        }

        // Editing the label keeps the module JSON and leaves the other panel
        // alone.
        let label = find_entry_row(&page, "Label").expect("the Label entry is missing");
        label.set_text("Time");
        click(&find_button(&page, "Save row").expect("Save row is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["panels"][1]["rows"][0]["label"],
            serde_json::json!("Time"),
            "Save did not write the label"
        );
        assert_eq!(
            saved["panels"][1]["rows"][0]["module"],
            serde_json::json!({"kind": "datetime", "interval_secs": 1}),
            "the module JSON was lost"
        );
        assert_eq!(
            saved["panels"][0]["rows"].as_array().unwrap().len(),
            2,
            "the other panel's rows were touched"
        );

        // Structured fields are saved as raw JSON.
        let module = find_entry_row(&page, "Module").expect("the Module entry is missing");
        module.set_text(r#"{"kind": "clock", "interval_secs": 5}"#);
        click(&find_button(&page, "Save row").expect("Save row is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["panels"][1]["rows"][0]["module"],
            serde_json::json!({"kind": "clock", "interval_secs": 5}),
            "Save did not write the module"
        );

        // Add appends a row to the selected panel and updates the list.
        click(&find_button(&page, "Add row").expect("Add row is missing"));
        pump(60);
        assert!(
            has_row_title(&page, "Row 1 · New row"),
            "Add row did not update the list"
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["panels"][1]["rows"].as_array().unwrap().len(),
            2,
            "Add row did not write the row"
        );

        // Move up reorders the rows through the helper.
        let row =
            find_row_with_title(&page, "Row 1 · New row").expect("the added row is not listed");
        activate_row(&row);
        pump(60);
        click(&find_button(&page, "Row up").expect("Row up is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["panels"][1]["rows"][0]["label"],
            serde_json::json!("New row"),
            "Move up did not move the row to the top"
        );
        assert_eq!(
            saved["panels"][1]["rows"][1]["module"],
            serde_json::json!({"kind": "clock", "interval_secs": 5}),
            "Move up lost a row"
        );

        // Remove deletes the selected row and updates the list.
        let row =
            find_row_with_title(&page, "Row 0 · New row").expect("the moved row is not listed");
        activate_row(&row);
        pump(60);
        click(&find_button(&page, "Remove row").expect("Remove row is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["panels"][1]["rows"].as_array().unwrap().len(),
            1,
            "Remove row did not write the file"
        );
        assert_eq!(
            saved["panels"][1]["rows"][0]["label"],
            serde_json::json!("Time"),
            "Remove row removed the wrong row"
        );

        // Row actions ask before discarding unsaved form edits, and a
        // cancelled confirmation keeps them.
        let label = find_entry_row(&page, "Label").expect("the Label entry is missing");
        label.set_text("Unsaved");
        click(&find_button(&page, "Add row").expect("Add row is missing"));
        pump(60);
        assert!(
            !has_row_title(&page, "Row 1 · New row"),
            "Add row ran before the discard was confirmed"
        );
        assert!(
            click_toplevel_button("Cancel"),
            "the row discard confirmation was not shown"
        );
        pump(60);
        assert_eq!(
            label.text(),
            "Unsaved",
            "cancelling the discard lost the row's edits"
        );

        // Changing the panel selector is the same kind of discard: cancel
        // puts the selector back and keeps the form.
        let panel = find_combo_row(&page, "Panel").expect("the panel selector is missing");
        panel.set_selected(0);
        pump(60);
        assert_eq!(
            panel.selected(),
            1,
            "a cancelled panel change must put the selector back"
        );
        assert!(click_toplevel_button("Cancel"));
        pump(60);
        assert_eq!(panel.selected(), 1, "cancelling changed the panel anyway");
        assert_eq!(label.text(), "Unsaved", "cancelling lost the row's edits");

        // Confirming the discard runs the action.
        click(&find_button(&page, "Add row").expect("Add row is missing"));
        pump(60);
        assert!(
            click_toplevel_button("Discard changes"),
            "the row discard confirmation was not shown"
        );
        pump(60);
        assert!(
            has_row_title(&page, "Row 1 · New row"),
            "Add row did not update the list"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Side panels page's Outputs tab shows one form per output override,
    /// saves individual fields through the integration and removes an output.
    fn sidepanels_outputs_tab() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SidepanelsOutputsTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-outputs-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json"),
            &config_path,
        )
        .unwrap();

        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &config_path);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        let form = find_group(&page, "Output DP-1")
            .expect("the DP-1 output form is missing")
            .upcast::<gtk::Widget>();

        // Every stored override is loaded into the form.
        let side = find_combo_row(&form, "Side").expect("the side choice is missing");
        assert_eq!(side.selected(), 2, "the stored right side was not selected");
        for (title, text) in [
            ("Width", "300"),
            ("Margin", "4"),
            ("Padding", "10"),
            ("Row height", "28"),
            ("Title", "DP-1 PANEL"),
        ] {
            let entry = find_entry_row(&form, title)
                .unwrap_or_else(|| panic!("the `{title}` entry is missing"));
            assert_eq!(entry.text(), text, "`{title}` did not load the override");
        }
        let theme = find_entry_row(&form, "Theme").expect("the theme entry is missing");
        assert!(
            theme.text().contains("\"fg\""),
            "the theme was not loaded: {}",
            theme.text()
        );

        // Saving writes only the changed field; unknown siblings survive.
        let width = find_entry_row(&form, "Width").expect("the Width entry is missing");
        width.set_text("320");
        click(&find_button(&form, "Save output").expect("Save output is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["outputs"]["DP-1"]["width"],
            serde_json::json!(320),
            "Save did not write the width"
        );
        assert_eq!(
            saved["outputs"]["DP-1"]["future_override"],
            serde_json::json!(1),
            "an unknown override field was lost"
        );
        assert_eq!(
            saved["outputs"]["DP-1"]["theme"]["fg"],
            serde_json::json!("#ff0000"),
            "the theme was lost"
        );
        assert_eq!(
            saved["future_field"]["kept"],
            serde_json::json!(true),
            "an unknown top-level field was lost"
        );

        // An empty title removes the key.
        let title = find_entry_row(&form, "Title").expect("the Title entry is missing");
        title.set_text("");
        click(&find_button(&form, "Save output").expect("Save output is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert!(
            saved["outputs"]["DP-1"].get("title").is_none(),
            "an empty title did not remove the key"
        );

        // An invalid width writes nothing, not even the side change made
        // before it, and the form keeps both edits.
        side.set_selected(1);
        width.set_text("not a number");
        let before = std::fs::read(&config_path).unwrap();
        click(&find_button(&form, "Save output").expect("Save output is missing"));
        pump(60);
        assert_eq!(
            std::fs::read(&config_path).unwrap(),
            before,
            "an invalid width partially saved the override"
        );
        assert_eq!(
            width.text(),
            "not a number",
            "the form lost its edits after a failed save"
        );
        assert_eq!(side.selected(), 1, "the form lost the side edit");

        // Remove deletes every override for the output after confirming.
        click(&find_button(&form, "Remove output").expect("Remove output is missing"));
        pump(60);
        assert!(
            click_toplevel_button("Remove overrides"),
            "the remove confirmation was not shown"
        );
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert!(
            saved["outputs"].get("DP-1").is_none(),
            "Remove output kept the overrides"
        );

        // An unrecognized side is shown as unknown and is not rewritten by an
        // unrelated save.
        let unknown_path = dir.join("unknown-side.json");
        let mut value: serde_json::Value = serde_json::from_slice(
            &std::fs::read(
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/sidepanels-config.json"),
            )
            .unwrap(),
        )
        .unwrap();
        value["outputs"]["DP-1"]["side"] = serde_json::json!("center");
        std::fs::write(&unknown_path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &unknown_path);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        let form = find_group(&page, "Output DP-1")
            .expect("the DP-1 output form is missing")
            .upcast::<gtk::Widget>();
        let side = find_combo_row(&form, "Side").expect("the side choice is missing");
        assert_eq!(
            side.selected(),
            5,
            "an unknown side is not shown as unknown"
        );
        let width = find_entry_row(&form, "Width").expect("the Width entry is missing");
        width.set_text("301");
        click(&find_button(&form, "Save output").expect("Save output is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&unknown_path).unwrap()).unwrap();
        assert_eq!(
            saved["outputs"]["DP-1"]["side"],
            serde_json::json!("center"),
            "an unrelated save rewrote the unknown side"
        );
        assert_eq!(
            saved["outputs"]["DP-1"]["width"],
            serde_json::json!(301),
            "the width edit was not saved"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Side panels page's Profiles tab lists the profiles and creates,
    /// renames, activates and deletes them through the integration.
    fn sidepanels_profiles_tab() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SidepanelsProfilesTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-profiles-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json"),
            &config_path,
        )
        .unwrap();

        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &config_path);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert!(
            has_row_title(&page, "Profile compact"),
            "the fixture profile is not listed"
        );
        assert!(
            has_row_subtitle(&page, "1 panel"),
            "the profile panel count is missing"
        );
        assert!(
            has_label_text(&page, "Active"),
            "the active profile is not marked"
        );

        // Selecting a profile loads it into the form.
        let row = find_row_with_title(&page, "Profile compact").expect("the profile is not listed");
        activate_row(&row);
        pump(60);
        let name = find_entry_row(&page, "Name").expect("the profile name entry is missing");
        assert_eq!(name.text(), "compact", "the selected profile did not load");

        // Rename keeps the panels and follows the active selection.
        name.set_text("dense");
        click(&find_button(&page, "Rename").expect("Rename is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert!(
            saved["profiles"].get("compact").is_none(),
            "the old profile name survived"
        );
        assert_eq!(
            saved["profiles"]["dense"][0]["title"],
            serde_json::json!("COMPACT"),
            "the renamed profile lost its panels"
        );
        assert_eq!(
            saved["active_profile"],
            serde_json::json!("dense"),
            "the active selection did not follow the rename"
        );
        assert!(
            has_row_title(&page, "Profile dense"),
            "the list did not update after the rename"
        );

        // Create seeds a profile from the default panels and selects it.
        let new_name =
            find_entry_row(&page, "New profile").expect("the new-profile entry is missing");
        new_name.set_text("wide");
        click(&find_button(&page, "Create profile").expect("Create profile is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["profiles"]["wide"].as_array().map(Vec::len),
            Some(2),
            "the new profile was not seeded from the default panels"
        );
        assert!(
            has_row_title(&page, "Profile wide"),
            "the created profile is not listed"
        );
        assert_eq!(name.text(), "wide", "the created profile is not selected");

        // Selecting another profile asks before discarding an unsaved rename.
        name.set_text("pending");
        let row =
            find_row_with_title(&page, "Profile dense").expect("the renamed profile is listed");
        activate_row(&row);
        pump(60);
        assert_eq!(
            name.text(),
            "pending",
            "a profile switch discarded the rename without asking"
        );
        assert!(
            click_toplevel_button("Cancel"),
            "the profile discard confirmation was not shown"
        );
        pump(60);
        assert_eq!(
            name.text(),
            "pending",
            "cancelling the profile switch lost the rename"
        );
        // Back to the selected profile's name, so the next actions are clean.
        name.set_text("wide");

        // Activate writes the config default; the running layout is applied
        // from the Layouts tab.
        click(&find_button(&page, "Activate").expect("Activate is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["active_profile"],
            serde_json::json!("wide"),
            "Activate did not set active_profile"
        );

        // Delete confirms first and clears the active selection.
        click(&find_button(&page, "Delete").expect("Delete is missing"));
        pump(60);
        assert!(
            click_toplevel_button("Delete profile"),
            "the delete confirmation was not shown"
        );
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert!(
            saved["profiles"].get("wide").is_none(),
            "Delete profile kept the profile"
        );
        assert!(
            saved.get("active_profile").is_none(),
            "the deleted active profile was not cleared"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Side panels page's Rules tab lists the rules, loads one into the
    /// form, and adds, saves and removes rules through the integration.
    fn sidepanels_rules_tab() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SidepanelsRulesTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-rules-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json"),
            &config_path,
        )
        .unwrap();

        let app = {
            let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &config_path);
            build_application(
                &application,
                dir.join("config.kdl"),
                String::new(),
                Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
            )
        };
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert!(
            has_row_title(&page, "Rule 0 · firefox*"),
            "the fixture rule is not listed"
        );
        assert!(
            has_row_subtitle(&page, "workspace web"),
            "the rule summary is incomplete"
        );

        // Selecting a rule loads every field into the form.
        let row = find_row_with_title(&page, "Rule 0 · firefox*").expect("the rule is not listed");
        activate_row(&row);
        pump(60);
        for (title, text) in [
            ("App", "firefox*"),
            ("Workspace", "web"),
            ("Show", r##"["Workspaces","#2"]"##),
            ("Hide", r#"["Clock"]"#),
            ("Order", r##"["#2","Workspaces"]"##),
        ] {
            let entry = find_entry_row(&page, title)
                .unwrap_or_else(|| panic!("the `{title}` entry is missing"));
            assert_eq!(entry.text(), text, "`{title}` did not load the rule");
        }

        // Saving the app keeps the other fields.
        let app_entry = find_entry_row(&page, "App").expect("the App entry is missing");
        app_entry.set_text("kitty");
        click(&find_button(&page, "Save rule").expect("Save rule is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["rules"][0]["app"],
            serde_json::json!("kitty"),
            "Save did not write the app"
        );
        assert_eq!(
            saved["rules"][0]["workspace"],
            serde_json::json!("web"),
            "the workspace was lost"
        );
        assert_eq!(
            saved["rules"][0]["show"],
            serde_json::json!(["Workspaces", "#2"]),
            "the show list was lost"
        );

        // List fields also accept a comma-separated list.
        let show = find_entry_row(&page, "Show").expect("the Show entry is missing");
        show.set_text("Clock, Volume");
        click(&find_button(&page, "Save rule").expect("Save rule is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["rules"][0]["show"],
            serde_json::json!(["Clock", "Volume"]),
            "a comma list was not written as an array"
        );

        // Add appends a rule, selects it, and Remove deletes it.
        click(&find_button(&page, "Add rule").expect("Add rule is missing"));
        pump(60);
        assert!(
            has_row_title(&page, "Rule 1 · (any app)"),
            "Add rule did not update the list"
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["rules"].as_array().map(Vec::len),
            Some(2),
            "Add rule did not write the rule"
        );
        click(&find_button(&page, "Remove rule").expect("Remove rule is missing"));
        pump(60);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            saved["rules"].as_array().map(Vec::len),
            Some(1),
            "Remove rule did not write the file"
        );
        assert_eq!(
            saved["rules"][0]["app"],
            serde_json::json!("kitty"),
            "Remove rule removed the wrong rule"
        );

        // Rule actions ask before discarding unsaved form edits.
        let app_entry = find_entry_row(&page, "App").expect("the App entry is missing");
        app_entry.set_text("dirty");
        click(&find_button(&page, "Add rule").expect("Add rule is missing"));
        pump(60);
        assert!(
            !has_row_title(&page, "Rule 1 · (any app)"),
            "Add rule ran before the discard was confirmed"
        );
        assert!(
            click_toplevel_button("Cancel"),
            "the rule discard confirmation was not shown"
        );
        pump(60);
        assert_eq!(
            app_entry.text(),
            "dirty",
            "cancelling the discard lost the rule's edits"
        );
        click(&find_button(&page, "Add rule").expect("Add rule is missing"));
        pump(60);
        assert!(
            click_toplevel_button("Discard changes"),
            "the rule discard confirmation was not shown"
        );
        pump(60);
        assert!(
            has_row_title(&page, "Rule 1 · (any app)"),
            "Add rule did not update the list after the discard"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Init writes a missing config and rebuilds the page, and a save in the
    /// Advanced JSON editor rebuilds it again so the structured tabs see the
    /// edit. Both used to leave the page showing the pre-write state.
    fn sidepanels_rebuilds_after_init_and_advanced_saves() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SidepanelsRebuildTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-rebuild-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        let fixture = std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json"),
        )
        .unwrap();

        // The page resolves its path when it is built, and a rebuild builds it
        // again: the override has to stay set for the whole test.
        let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &config_path);
        let app = build_application(
            &application,
            dir.join("config.kdl"),
            String::new(),
            Arc::new(InitWritingRunner {
                inner: accepting_sidepanels_runner(),
                config: fixture,
            }) as Arc<dyn CommandRunner>,
        );
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert!(
            has_row_title(&page, "No config file"),
            "the missing config is not reported"
        );

        click(&find_button(&page, "Init").expect("Init is missing"));
        pump(60);
        assert!(
            click_toplevel_button("Init default"),
            "the init confirmation was not shown"
        );
        pump(500);
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert!(
            !has_row_title(&page, "No config file"),
            "Init did not rebuild the page"
        );
        assert!(
            has_row_title(&page, "Panel 0 · LOOM"),
            "the rebuilt page does not list the new config's panels"
        );

        // Saving the Advanced JSON editor changes the file; the rebuild makes
        // the Panels tab (built from the same file) show the new title.
        let group =
            find_group(&page, "Panel configuration").expect("the config JSON editor is missing");
        let view = find_text_view(group.upcast_ref()).expect("the JSON editor has no text view");
        let buffer = view.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value["panels"][0]["title"] = serde_json::json!("ADVANCED");
        buffer.set_text(&serde_json::to_string_pretty(&value).unwrap());
        click(&find_button(group.upcast_ref(), "Save").expect("the JSON Save button is missing"));
        pump(500);
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        assert!(
            has_row_title(&page, "Panel 0 · ADVANCED"),
            "the Advanced save did not rebuild the page"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owning app's validator runs off the GTK thread, so a slow probe
    /// cannot freeze the window.
    fn sidepanels_validation_runs_off_the_gtk_thread() {
        if !ensure_gtk() {
            return;
        }
        #[derive(Default)]
        struct ThreadRecordingRunner {
            thread: std::sync::Mutex<Option<std::thread::ThreadId>>,
        }
        impl CommandRunner for ThreadRecordingRunner {
            fn run(&self, program: &str, args: &[&str]) -> CommandResult {
                if program == "loom-sidepanels" && args.contains(&"--validate") {
                    *self.thread.lock().unwrap() = Some(std::thread::current().id());
                }
                CommandResult::output(program, args.iter().copied(), 0, "", "")
            }
        }

        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SidepanelsThreadTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let dir = std::env::temp_dir().join(format!(
            "loom-settings-sidepanels-thread-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sidepanels-config.json"),
            &config_path,
        )
        .unwrap();
        let _env = EnvGuard::set("LOOM_SIDEPANELS_CONFIG", &config_path);
        let runner = Arc::new(ThreadRecordingRunner::default());
        let app = build_application(
            &application,
            dir.join("config.kdl"),
            String::new(),
            runner.clone() as Arc<dyn CommandRunner>,
        );
        let page = app
            .stack
            .child_by_name(Page::Sidepanels.name())
            .expect("the Sidepanels page is not in the stack");
        let group =
            find_group(&page, "Panel configuration").expect("the config JSON editor is missing");
        let view = find_text_view(group.upcast_ref()).expect("the JSON editor has no text view");
        let buffer = view.buffer();
        buffer.set_text(r#"{"version":2,"panels":[]}"#);
        click(&find_button(group.upcast_ref(), "Save").expect("the JSON Save button is missing"));
        for _ in 0..100 {
            if runner.thread.lock().unwrap().is_some() {
                break;
            }
            pump(30);
        }
        let recorded = *runner.thread.lock().unwrap();
        assert_ne!(
            recorded.expect("the validator never ran"),
            std::thread::current().id(),
            "the validator ran on the GTK thread"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Choosing a Mirror of entry and pressing Apply reaches loom-monitor's
    /// mirror command through the CommandRunner.
    fn displays_mirror_apply_reaches_the_monitor_cli() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.MirrorTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();

        let set_args = [
            "--json",
            "mirror",
            "set",
            "--profile",
            "desk",
            "--output",
            "DP-1",
            "--mirror-of",
            "eDP-1",
        ];
        let runner = Arc::new(
            ScriptedRunner::new()
                .on(
                    "loom-monitor",
                    &["--json", "list"],
                    response("loom-monitor", &["--json", "list"], "monitor-list.json"),
                )
                .on(
                    "loom-monitor",
                    &["--json", "position"],
                    response(
                        "loom-monitor",
                        &["--json", "position"],
                        "monitor-position.json",
                    ),
                )
                .on(
                    "loom-monitor",
                    &["--json", "show", "desk"],
                    response(
                        "loom-monitor",
                        &["--json", "show", "desk"],
                        "monitor-show.json",
                    ),
                )
                .on(
                    "loom-monitor",
                    &set_args,
                    CommandResult::output(
                        "loom-monitor",
                        set_args,
                        0,
                        serde_json::json!({
                            "command": "mirror set",
                            "ok": true,
                            "data": {
                                "profile": "desk",
                                "output": "DP-1",
                                "mirror": "eDP-1",
                                "dry_run": false,
                                "saved": true,
                                "steps": [],
                            },
                        })
                        .to_string(),
                        "",
                    ),
                ),
        );
        let app = build_application(
            &application,
            std::env::temp_dir().join("loom-settings-mirror-config.kdl"),
            String::new(),
            runner.clone() as Arc<dyn CommandRunner>,
        );

        let displays = app
            .stack
            .child_by_name(Page::Displays.name())
            .expect("the Displays page is not in the stack");
        let row = find_row_with_title(&displays, "DP-1").expect("DP-1 has no mirror row");
        let dropdown = find_dropdown(row.upcast_ref()).expect("the mirror row has no selector");
        dropdown.set_selected(1);
        click(&find_button(&displays, "Apply mirrors").expect("Apply mirrors is missing"));

        let expected = format!("loom-monitor {}", set_args.join(" "));
        for _ in 0..100 {
            if runner.calls().iter().any(|call| call == &expected) {
                break;
            }
            pump(50);
        }
        assert!(
            runner.calls().iter().any(|call| call == &expected),
            "Apply mirrors did not run `{expected}` (calls: {:?})",
            runner.calls()
        );
    }

    fn headless_control_center_builds_every_page() {
        // GTK is not initialized twice per process; this is the only widget test.
        if !ensure_gtk() {
            return;
        }

        let runner = ScriptedRunner::new()
            .on(
                "niri",
                &["msg", "--json", "version"],
                response("niri", &["msg", "--json", "version"], "niri-version.json"),
            )
            .on(
                "loom-niri",
                &["msg", "--json", "version"],
                response(
                    "loom-niri",
                    &["msg", "--json", "version"],
                    "niri-version.json",
                ),
            )
            .on(
                "niri",
                &["msg", "--json", "capabilities"],
                response(
                    "niri",
                    &["msg", "--json", "capabilities"],
                    "niri-capabilities.json",
                ),
            )
            .on(
                "loom-niri",
                &["msg", "--json", "capabilities"],
                response(
                    "loom-niri",
                    &["msg", "--json", "capabilities"],
                    "niri-capabilities.json",
                ),
            )
            .on(
                "niri",
                &["msg", "--json", "outputs"],
                response("niri", &["msg", "--json", "outputs"], "niri-outputs.json"),
            )
            .on(
                "loom-niri",
                &["msg", "--json", "outputs"],
                response(
                    "loom-niri",
                    &["msg", "--json", "outputs"],
                    "niri-outputs.json",
                ),
            )
            .on(
                "niri",
                &["msg", "--json", "workspaces"],
                CommandResult::output(
                    "niri",
                    ["msg", "--json", "workspaces"],
                    0,
                    r#"[{"id":1,"idx":1,"name":"1","output":"DP-1","is_active":true,"is_focused":true},{"id":2,"idx":2,"name":"2","output":"eDP-1","is_active":false,"is_focused":false}]"#,
                    "",
                ),
            )
            .on(
                "loom-niri",
                &["msg", "--json", "workspaces"],
                CommandResult::output(
                    "loom-niri",
                    ["msg", "--json", "workspaces"],
                    0,
                    r#"[{"id":1,"idx":1,"name":"1","output":"DP-1","is_active":true,"is_focused":true},{"id":2,"idx":2,"name":"2","output":"eDP-1","is_active":false,"is_focused":false}]"#,
                    "",
                ),
            )
            .on(
                "loom-monitor",
                &["--version"],
                CommandResult::output("loom-monitor", ["--version"], 0, "1\n", ""),
            )
            .on(
                "loom-monitor",
                &["--json", "list"],
                response("loom-monitor", &["--json", "list"], "monitor-list.json"),
            )
            .on(
                "loom-monitor",
                &["--json", "show", "desk"],
                response("loom-monitor", &["--json", "show", "desk"], "monitor-show.json"),
            )
            .on(
                "loom-monitor",
                &["--json", "position"],
                response(
                    "loom-monitor",
                    &["--json", "position"],
                    "monitor-position.json",
                ),
            )
            .on(
                "loom-session",
                &["--version"],
                CommandResult::output("loom-session", ["--version"], 0, "1\n", ""),
            )
            .on(
                "loom-session",
                &["list"],
                response("loom-session", &["list"], "session-list.json"),
            )
            .on(
                "loom-session",
                &["history", "list"],
                response("loom-session", &["history", "list"], "session-history.json"),
            )
            .on(
                "loom-wallpaper",
                &["--version"],
                CommandResult::output("loom-wallpaper", ["--version"], 0, "1\n", ""),
            )
            .on(
                "loom-wallpaper",
                &["status"],
                response("loom-wallpaper", &["status"], "wallpaper-status.json"),
            )
            .on(
                "loom-wallpaper",
                &["scene", "list"],
                response(
                    "loom-wallpaper",
                    &["scene", "list"],
                    "wallpaper-scene-list.json",
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "show", "day"],
                response(
                    "loom-wallpaper",
                    &["scene", "show", "day"],
                    "wallpaper-scene-show.json",
                ),
            )
            .on(
                "loom-wallpaper",
                &["scene", "playlist", "day", "interval", "60"],
                CommandResult::output(
                    "loom-wallpaper",
                    ["scene", "playlist", "day", "interval", "60"],
                    0,
                    r#"{"scene":"day","target":null,"playlist":{"images":["/home/user/Pictures/legacy.png"],"interval_secs":60,"shuffle":false}}"#,
                    "",
                ),
            )
            .on(
                "loom-audio",
                &["--version"],
                CommandResult::output("loom-audio", ["--version"], 0, "1\n", ""),
            )
            .on(
                "loom-audio",
                &["status"],
                response("loom-audio", &["status"], "audio-status.json"),
            )
            .on(
                "loom-audio",
                &["sinks"],
                response("loom-audio", &["sinks"], "audio-sinks.json"),
            )
            .on(
                "loom-audio",
                &["sources"],
                response("loom-audio", &["sources"], "audio-sources.json"),
            )
            .on(
                "loom-audio",
                &["profile", "list"],
                CommandResult::output("loom-audio", ["profile", "list"], 0, "{}", ""),
            )
            .on(
                "loom-audio",
                &["rules"],
                response("loom-audio", &["rules"], "audio-rules.json"),
            )
            .on(
                "loom-sidepanels",
                &["--version"],
                CommandResult::output("loom-sidepanels", ["--version"], 0, "1\n", ""),
            )
            .on(
                "loom-companion",
                &["--version"],
                CommandResult::output("loom-companion", ["--version"], 0, "1\n", ""),
            )
            .on(
                "loom-companion",
                &["status"],
                response("loom-companion", &["status"], "companion-status.json"),
            )
            .on(
                "loom-companion",
                &["describe"],
                response("loom-companion", &["describe"], "companion-describe.json"),
            )
            .on(
                "loom-companion",
                &["list"],
                response("loom-companion", &["list"], "companion-list.json"),
            )
            .on(
                "loom-companion",
                &["history", "20"],
                response("loom-companion", &["history", "20"], "companion-history.json"),
            )
            .on(
                "loom-companion",
                &["call", "idle", "status"],
                response(
                    "loom-companion",
                    &["call", "idle", "status"],
                    "companion-idle-status.json",
                ),
            )
            .on(
                "loom-companion",
                &["call", "rotate", "status"],
                response(
                    "loom-companion",
                    &["call", "rotate", "status"],
                    "companion-rotate-status.json",
                ),
            )
            .on(
                "loom-companion",
                &["call", "marks", "list"],
                response(
                    "loom-companion",
                    &["call", "marks", "list"],
                    "companion-marks.json",
                ),
            )
            .on(
                "loom-companion",
                &["call", "windows", "list-sticky"],
                CommandResult::output(
                    "loom-companion",
                    ["call", "windows", "list-sticky"],
                    0,
                    r#"{"windows":[{"id":7,"title":"Term","app_id":"foot"}],"count":1}"#,
                    "",
                ),
            )
            .on(
                "loom-companion",
                &["call", "stage", "list"],
                CommandResult::output(
                    "loom-companion",
                    ["call", "stage", "list"],
                    0,
                    r#"{"lot":"stage","windows":[],"count":0}"#,
                    "",
                ),
            )
            .on(
                "loom-companion",
                &["call", "scratchpad", "list"],
                CommandResult::output(
                    "loom-companion",
                    ["call", "scratchpad", "list"],
                    0,
                    r#"{"lot":"scratchpad","scratchpads":[],"count":0}"#,
                    "",
                ),
            )
            .on(
                "loom-session",
                &["template", "list"],
                CommandResult::output(
                    "loom-session",
                    ["template", "list"],
                    0,
                    r#"[{"name":"development","description":"Code, web and terminal.","placeholders":["code_app"]}]"#,
                    "",
                ),
            )
            .on(
                "loom-monitor",
                &["--json", "rules", "list"],
                CommandResult::output(
                    "loom-monitor",
                    ["--json", "rules", "list"],
                    0,
                    r#"{"command":"rules list","ok":true,"data":{"version":2,"rules":[{"name":"docked","profile":"desk"}]}}"#,
                    "",
                ),
            );

        // A test-owned adw::Application never runs a main loop.
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.Test")
            .build();
        // Emit startup before creating an ApplicationWindow; no activate
        // handler is connected, so this only satisfies GTK's lifecycle rule.
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let path = std::env::temp_dir().join("loom-settings-headless-config.kdl");
        let text = "layout {\n    gaps 12\n}\noutput \"eDP-1\" {\n    scale 1.5\n}\n".to_owned();
        let runner = Arc::new(runner);
        // Keep a handle to the shared runner so the widget assertions can
        // inspect the commands a control did (or did not) run.
        let scripted = runner.clone();
        let runner = runner as Arc<dyn CommandRunner>;
        let app = build_application(&application, path, text, runner.clone());

        assert_eq!(page_count(&app), Page::ALL.len());
        assert_eq!(sidebar_count(&app), Page::ALL.len());
        assert!(!app.rows.borrow().is_empty(), "catalog rows were not built");
        assert_eq!(
            app.stack.visible_child_name().as_deref(),
            Some(Page::Overview.name())
        );

        // Loading a config must not mark rows dirty, and every row must read
        // back as a non-empty KDL value.
        let pending = settings::pending_edits(&app.rows.borrow());
        assert_eq!(pending.changed, 0, "loading a config marked rows dirty");
        assert!(pending.errors.is_empty());

        // Every page must be present by name, not just in the sidebar.
        for page in Page::ALL {
            assert!(
                app.stack.child_by_name(page.name()).is_some(),
                "missing page {}",
                page.name()
            );
        }

        // The catalog pages organize their groups as internal tabs: one stack
        // child per group, with the switcher titles matching the section
        // prefixes.
        if let Some(compositor) = app.stack.child_by_name(Page::Compositor.name()) {
            assert_view_stack_pages(
                &compositor,
                &[
                    ("layout", "Layout"),
                    ("input", "Input"),
                    ("outputs", "Outputs"),
                    ("animations", "Animations"),
                    ("misc", "Misc"),
                ],
            );
        }

        // The wall/sidepanel/audio redesigns add controls; building the pages
        // must construct them, and the pickers are buttons too.
        if let Some(wallpaper) = app.stack.child_by_name(Page::Wallpaper.name()) {
            assert_labels(
                &wallpaper,
                &[
                    "Choose image…",
                    "Choose file…",
                    "Save",
                    "Show",
                    "New scene",
                    "Duplicate scene",
                    "Rename scene",
                    "Delete scene",
                    "Export",
                    "Import",
                    "Clear all",
                ],
            );
            assert_eq!(
                count_rows_titled(&wallpaper, "Scene"),
                1,
                "the page must have one shared Scene selector"
            );
            assert!(
                !has_row_title(&wallpaper, "Export scene"),
                "the export combo must be gone"
            );

            // The appearance editor edits a draft: an interval change stays
            // local until Save, and Revert reloads the stored value. The
            // fixture's playlist only exists as the scene-wide fallback, so
            // it must be labelled shared.
            assert!(
                has_row_title(&wallpaper, "Playlist (shared)"),
                "the legacy fallback playlist is not labelled shared"
            );
            let interval = find_entry_row(&wallpaper, "Playlist interval (seconds)")
                .expect("the playlist interval entry is missing");
            assert_eq!(
                interval.text(),
                "1",
                "the draft did not load the stored playlist interval"
            );
            interval.set_text("99");
            pump(60);
            assert!(
                !scripted
                    .calls()
                    .iter()
                    .any(|call| call.contains("scene playlist") && call.contains("interval")),
                "editing the interval called the runner before Save: {:?}",
                scripted.calls()
            );
            // Revert is a reload: a dirty draft is only discarded after a
            // confirmation, and cancelling keeps it.
            click(&find_button(&wallpaper, "Revert draft").expect("Revert draft is missing"));
            pump(60);
            assert_eq!(
                interval.text(),
                "99",
                "Revert discarded the draft without confirmation"
            );
            assert!(
                click_toplevel_button("Cancel"),
                "the Revert discard confirmation was not shown"
            );
            pump(60);
            assert_eq!(
                interval.text(),
                "99",
                "cancelling Revert still discarded the draft"
            );
            click(&find_button(&wallpaper, "Revert draft").expect("Revert draft is missing"));
            pump(60);
            assert!(
                click_toplevel_button("Discard and reload"),
                "the Revert discard confirmation was not shown"
            );
            pump(60);
            assert_eq!(
                interval.text(),
                "1",
                "Revert did not restore the loaded interval"
            );
            interval.set_text("60");
            click(&find_button(&wallpaper, "Save draft").expect("Save draft is missing"));
            pump(120);
            assert!(
                scripted
                    .calls()
                    .iter()
                    .any(|call| call == "loom-wallpaper scene playlist day interval 60"),
                "Save draft did not apply the interval: {:?}",
                scripted.calls()
            );
            // The scripted `scene show` still reports the old interval, so
            // resync the baseline before switching targets.
            click(&find_button(&wallpaper, "Revert draft").expect("Revert draft is missing"));
            pump(60);
            assert!(
                click_toplevel_button("Discard and reload"),
                "the Revert discard confirmation was not shown"
            );
            pump(60);

            // The sharing switches decide which target rows exist: with both
            // on there is one shared target, with both off one row per runtime
            // workspace/output pair.
            let assignment = find_group(&wallpaper, "Assignment")
                .expect("the Assignment group is missing")
                .upcast::<gtk::Widget>();
            assert_eq!(
                count_rows_titled(&assignment, "default"),
                1,
                "both sharing switches on must leave one target row"
            );
            assert!(
                !has_row_title(&assignment, "output:"),
                "a monitor target is shown while monitors are shared"
            );
            let same_workspaces = find_switch_row(&assignment, "Same for every workspace")
                .expect("the workspace sharing switch is missing");
            let same_monitors = find_switch_row(&assignment, "Same for every monitor")
                .expect("the monitor sharing switch is missing");
            // Invalid interval text is marked instead of silently dropped,
            // and a valid one clears the mark.
            interval.set_text("not a number");
            pump(60);
            assert!(
                interval.has_css_class("error"),
                "invalid interval text must be marked"
            );
            // A sharing switch changes the edited target, so it follows the
            // same discard contract: confirm while dirty, and put the switch
            // back when the confirmation is cancelled.
            interval.set_text("88");
            pump(60);
            assert!(
                !interval.has_css_class("error"),
                "valid interval text must clear the mark"
            );
            same_workspaces.set_active(false);
            pump(60);
            assert!(
                same_workspaces.is_active(),
                "the sharing switch changed while its discard was unconfirmed"
            );
            assert!(
                click_toplevel_button("Cancel"),
                "the sharing switch discard confirmation was not shown"
            );
            pump(60);
            assert!(
                same_workspaces.is_active(),
                "cancelling must put the sharing switch back"
            );
            assert_eq!(
                interval.text(),
                "88",
                "cancelling the sharing switch discarded the draft"
            );
            click(&find_button(&wallpaper, "Revert draft").expect("Revert draft is missing"));
            pump(60);
            assert!(click_toplevel_button("Discard and reload"));
            pump(60);
            assert_eq!(interval.text(), "1");
            same_workspaces.set_active(false);
            pump(60);
            assert_eq!(
                count_rows_titled(&assignment, "workspace:1"),
                1,
                "splitting workspaces must add a row per workspace"
            );
            assert_eq!(
                count_rows_titled(&assignment, "workspace:2"),
                1,
                "splitting workspaces must add a row per workspace"
            );

            // One picked file sets the image and clears the playlist; several
            // add to the playlist and clear the image. The dialog itself is
            // substituted.
            let image_row =
                find_entry_row(&wallpaper, "Image").expect("the target image row is missing");
            assert_eq!(
                image_row.text(),
                "/home/user/Pictures/one.png",
                "the first workspace did not load its stored image"
            );
            let pick_row = find_row_with_title(&assignment, "workspace:1")
                .expect("the first workspace target row is missing");
            crate::gui::pages::wallpaper::set_test_picker(Some(Rc::new(|| {
                vec![PathBuf::from("/tmp/single.png")]
            })));
            click(&find_button(pick_row.upcast_ref(), "Pick").expect("the Pick button is missing"));
            pump(120);
            assert_eq!(
                image_row.text(),
                "/tmp/single.png",
                "one picked file did not set the image"
            );
            assert!(
                !has_row_title(&wallpaper, "/home/user/Pictures/a.png"),
                "one picked file must clear the playlist rows"
            );

            crate::gui::pages::wallpaper::set_test_picker(Some(Rc::new(|| {
                vec![
                    PathBuf::from("/tmp/picked-a.png"),
                    PathBuf::from("/tmp/picked-b.png"),
                ]
            })));
            click(&find_button(pick_row.upcast_ref(), "Pick").expect("the Pick button is missing"));
            pump(120);
            crate::gui::pages::wallpaper::set_test_picker(None);
            assert_eq!(
                image_row.text(),
                "",
                "picking several files did not clear the image"
            );
            for picked in ["/tmp/picked-a.png", "/tmp/picked-b.png"] {
                assert!(
                    has_row_title(&wallpaper, picked),
                    "the picked image {picked} is not in the playlist rows"
                );
            }

            // Clear empties both kinds for the selected target.
            click(
                &find_button(pick_row.upcast_ref(), "Clear").expect("the Clear button is missing"),
            );
            pump(60);
            assert_eq!(image_row.text(), "", "Clear did not empty the image");
            assert!(
                !has_row_title(&wallpaper, "/tmp/picked-a.png"),
                "Clear did not empty the playlist rows"
            );

            // A dirty draft is not discarded by a target switch without a
            // confirmation.
            let interval = find_entry_row(&wallpaper, "Playlist interval (seconds)")
                .expect("the playlist interval entry is missing");
            interval.set_text("77");
            pump(60);
            let other_row = find_row_with_title(&assignment, "workspace:2")
                .expect("the second workspace target row is missing");
            other_row.emit_by_name::<()>("activated", &[]);
            pump(60);
            assert_eq!(
                interval.text(),
                "77",
                "a target switch discarded the draft without confirmation"
            );
            assert!(
                click_toplevel_button("Discard and switch"),
                "the discard confirmation was not shown"
            );
            pump(60);
            assert_eq!(
                interval.text(),
                "1",
                "confirming the switch must reload the new target"
            );

            // A failed save keeps the draft and does not advance the
            // baseline: the next Save offers the same edit again.
            let fit_combo = find_combo_row(&wallpaper, "Fit").expect("the Fit selector is missing");
            scripted.script(
                "loom-wallpaper",
                &["scene", "fit", "day", "contain"],
                CommandResult::output(
                    "loom-wallpaper",
                    ["scene", "fit", "day", "contain"],
                    1,
                    "",
                    "fit refused",
                ),
            );
            fit_combo.set_selected(1);
            pump(60);
            let fit_calls = || {
                scripted
                    .calls()
                    .iter()
                    .filter(|call| *call == "loom-wallpaper scene fit day contain")
                    .count()
            };
            click(&find_button(&wallpaper, "Save draft").expect("Save draft is missing"));
            pump(120);
            assert_eq!(fit_combo.selected(), 1, "a failed save discarded the draft");
            assert_eq!(fit_calls(), 1, "the failed save did not run the fit write");
            click(&find_button(&wallpaper, "Save draft").expect("Save draft is missing"));
            pump(120);
            assert_eq!(fit_calls(), 2, "a failed save advanced the baseline");

            // A save whose result cannot be re-read keeps the old baseline
            // too, instead of pretending the write advanced it.
            let interval_42 = [
                "scene",
                "playlist",
                "day",
                "--for",
                "workspace:2",
                "interval",
                "42",
            ];
            scripted.script(
                "loom-wallpaper",
                &interval_42,
                CommandResult::output("loom-wallpaper", interval_42, 0, "{}", ""),
            );
            scripted.script(
                "loom-wallpaper",
                &["scene", "show", "day"],
                CommandResult::output(
                    "loom-wallpaper",
                    ["scene", "show", "day"],
                    1,
                    "",
                    "show refused",
                ),
            );
            interval.set_text("42");
            pump(60);
            let interval_calls = || {
                scripted
                    .calls()
                    .iter()
                    .filter(|call| {
                        *call == "loom-wallpaper scene playlist day --for workspace:2 interval 42"
                    })
                    .count()
            };
            click(&find_button(&wallpaper, "Save draft").expect("Save draft is missing"));
            pump(120);
            assert_eq!(
                interval.text(),
                "42",
                "a failed post-save reload discarded the draft"
            );
            assert_eq!(interval_calls(), 1);
            click(&find_button(&wallpaper, "Save draft").expect("Save draft is missing"));
            pump(120);
            assert_eq!(
                interval_calls(),
                2,
                "a failed post-save reload advanced the baseline"
            );
            scripted.script(
                "loom-wallpaper",
                &["scene", "show", "day"],
                response(
                    "loom-wallpaper",
                    &["scene", "show", "day"],
                    "wallpaper-scene-show.json",
                ),
            );
            click(&find_button(&wallpaper, "Revert draft").expect("Revert draft is missing"));
            pump(60);
            assert!(click_toplevel_button("Discard and reload"));
            pump(60);

            // A partial save records what succeeded: the re-read baseline
            // keeps the random edit, so the next Save retries only the fit.
            let random_row =
                find_row_with_title(&wallpaper, "Random image").expect("the random row is missing");
            let random =
                find_switch(random_row.upcast_ref()).expect("the random switch is missing");
            scripted.script(
                "loom-wallpaper",
                &["scene", "random", "day", "on"],
                CommandResult::output(
                    "loom-wallpaper",
                    ["scene", "random", "day", "on"],
                    0,
                    "{}",
                    "",
                ),
            );
            let mut show_after: serde_json::Value = fixture("wallpaper-scene-show.json");
            show_after["random"] = serde_json::json!(true);
            scripted.script(
                "loom-wallpaper",
                &["scene", "show", "day"],
                CommandResult::output(
                    "loom-wallpaper",
                    ["scene", "show", "day"],
                    0,
                    show_after.to_string(),
                    "",
                ),
            );
            let random_calls = || {
                scripted
                    .calls()
                    .iter()
                    .filter(|call| *call == "loom-wallpaper scene random day on")
                    .count()
            };
            random.set_active(true);
            fit_combo.set_selected(1);
            pump(60);
            let fit_before = fit_calls();
            click(&find_button(&wallpaper, "Save draft").expect("Save draft is missing"));
            pump(120);
            assert_eq!(
                fit_combo.selected(),
                1,
                "a partial save discarded the draft"
            );
            assert!(random.is_active(), "a partial save discarded the draft");
            assert_eq!(fit_calls(), fit_before + 1);
            assert_eq!(random_calls(), 1);
            click(&find_button(&wallpaper, "Save draft").expect("Save draft is missing"));
            pump(120);
            assert_eq!(
                fit_calls(),
                fit_before + 2,
                "the failed fit was not retried"
            );
            assert_eq!(
                random_calls(),
                1,
                "the successful random edit was not recorded in the baseline"
            );
            scripted.script(
                "loom-wallpaper",
                &["scene", "show", "day"],
                response(
                    "loom-wallpaper",
                    &["scene", "show", "day"],
                    "wallpaper-scene-show.json",
                ),
            );
            click(&find_button(&wallpaper, "Revert draft").expect("Revert draft is missing"));
            pump(60);
            assert!(click_toplevel_button("Discard and reload"));
            pump(60);

            same_monitors.set_active(false);
            pump(120);
            for key in ["output:DP-1/workspace:1", "output:eDP-1/workspace:2"] {
                assert_eq!(
                    count_rows_titled(&assignment, key),
                    1,
                    "missing target row {key}"
                );
            }
            assert_eq!(
                count_rows_titled(&assignment, "output:DP-1/workspace:2"),
                1,
                "a stored target with no runtime pair must still have a row"
            );
            assert_eq!(
                count_rows_titled(&assignment, "default"),
                0,
                "the shared target row must disappear when nothing is shared"
            );

            // Switching the scene follows the same draft contract: cancel
            // keeps the draft and the old selection, confirm discards it.
            let scene_combo =
                find_combo_row(&wallpaper, "Scene").expect("the Scene selector is missing");
            interval.set_text("55");
            pump(60);
            scene_combo.set_selected(1);
            pump(60);
            assert_eq!(
                interval.text(),
                "55",
                "a scene switch discarded the draft without confirmation"
            );
            assert_eq!(
                scene_combo.selected(),
                0,
                "a cancelled scene switch must put the selector back"
            );
            assert!(
                click_toplevel_button("Cancel"),
                "the scene discard confirmation was not shown"
            );
            pump(60);
            assert_eq!(interval.text(), "55");
            assert_eq!(scene_combo.selected(), 0);
            scene_combo.set_selected(1);
            pump(60);
            assert!(
                click_toplevel_button("Discard and switch"),
                "the scene discard confirmation was not shown"
            );
            pump(120);

            // The unscripted scene fails to load: the editor empties, Save is
            // disabled, and the previous scene's draft is not written.
            assert_eq!(
                interval.text(),
                "",
                "a failed load must empty the interval row"
            );
            let save = find_button(&wallpaper, "Save draft").expect("Save draft is missing");
            assert!(
                !save.is_sensitive(),
                "Save must be disabled after a failed load"
            );
            let calls = scripted.calls().len();
            click(&save);
            pump(60);
            assert_eq!(
                scripted.calls().len(),
                calls,
                "Save wrote something after a failed load: {:?}",
                scripted.calls()
            );

            // Reload from disk rebuilds every page, so it follows the same
            // discard contract as the other reloads: cancel keeps the draft.
            let header = app.window.upcast_ref::<gtk::Widget>();
            let reload =
                find_button(header, "Reload from disk").expect("the Reload menu item is missing");
            // Reload reads the root from disk; this test's config is in memory
            // until it is written.
            std::fs::write(&app.root, app.config_text()).expect("cannot write the test config");
            click(&reload);
            pump(120);
            let wallpaper = app
                .stack
                .child_by_name(Page::Wallpaper.name())
                .expect("the wallpaper page is missing after Reload");
            let interval = find_entry_row(&wallpaper, "Playlist interval (seconds)")
                .expect("the playlist interval entry is missing after Reload");
            assert_eq!(
                interval.text(),
                "1",
                "Reload did not rebuild the scene that failed to load"
            );
            interval.set_text("77");
            pump(60);
            click(&reload);
            pump(60);
            // Look the widget up again: the captured handle keeps its old text
            // after a rebuild, so only a fresh lookup can tell whether Reload
            // actually rebuilt the page.
            let wallpaper = app
                .stack
                .child_by_name(Page::Wallpaper.name())
                .expect("the wallpaper page is missing after Reload");
            let interval = find_entry_row(&wallpaper, "Playlist interval (seconds)")
                .expect("the playlist interval entry is missing after Reload");
            assert_eq!(
                interval.text(),
                "77",
                "Reload discarded the draft without confirmation"
            );
            assert!(
                click_toplevel_button("Cancel"),
                "the Reload discard confirmation was not shown"
            );
            pump(60);
            let wallpaper = app
                .stack
                .child_by_name(Page::Wallpaper.name())
                .expect("the wallpaper page is missing after Reload");
            let interval = find_entry_row(&wallpaper, "Playlist interval (seconds)")
                .expect("the playlist interval entry is missing after Reload");
            assert_eq!(
                interval.text(),
                "77",
                "cancelling Reload still discarded the draft"
            );
            click(&reload);
            pump(60);
            assert!(
                click_toplevel_button("Discard and reload"),
                "the Reload discard confirmation was not shown"
            );
            pump(120);
            let wallpaper = app
                .stack
                .child_by_name(Page::Wallpaper.name())
                .expect("the wallpaper page is missing after Reload");
            let interval = find_entry_row(&wallpaper, "Playlist interval (seconds)")
                .expect("the playlist interval entry is missing after Reload");
            assert_eq!(
                interval.text(),
                "1",
                "confirmed Reload did not rebuild from disk"
            );
        }
        if let Some(audio) = app.stack.child_by_name(Page::Audio.name()) {
            assert_labels(
                &audio,
                &[
                    "Add rule",
                    "Remove",
                    "Diagnose",
                    "Show",
                    "Set default",
                    "Set default source",
                    "Clear",
                    "Reset",
                    "Restore",
                ],
            );
        }
        if let Some(sidepanels) = app.stack.child_by_name(Page::Sidepanels.name()) {
            assert_labels(&sidepanels, &["Init", "Reload", "Clear profile"]);
        }
        if let Some(sessions) = app.stack.child_by_name(Page::Sessions.name()) {
            assert_labels(
                &sessions,
                &[
                    "Explain",
                    "Activate",
                    "Rename",
                    "Deactivate",
                    "Delete",
                    "Export",
                    "Export all",
                    "Import",
                    "Show",
                    "Restore",
                    "Prune",
                    "Snapshot",
                ],
            );
        }
        if let Some(displays) = app.stack.child_by_name(Page::Displays.name()) {
            assert!(
                has_row_title(&displays, "HDR peak luminance (nits)"),
                "HDR peak luminance row is missing"
            );
            assert!(
                has_row_title(&displays, "HDR reference luminance (nits)"),
                "HDR reference luminance row is missing"
            );
            assert!(
                has_group_title(&displays, "Mirroring"),
                "the Mirroring section is missing"
            );
            assert!(
                has_group_title(&displays, "Auto HDR (per application)"),
                "the Auto HDR section is missing"
            );
            assert_labels(
                &displays,
                &[
                    "Save profile",
                    "Validate",
                    "Explain",
                    "Apply rules",
                    "Restore",
                    "Confirm",
                    "Cancel apply",
                    "Migrate",
                    "Refresh",
                    "Disable HDR",
                    "Apply mirrors",
                ],
            );
        }
        if let Some(automation) = app.stack.child_by_name(Page::Automation.name()) {
            assert!(
                has_group_title(&automation, "Windows"),
                "the companion Windows group is missing"
            );
            assert!(
                has_row_title(&automation, "#7 · Term"),
                "the sticky window row is missing"
            );
            assert!(
                has_row_title(&automation, "Scratchpad slot"),
                "the scratchpad slot row is missing"
            );
            assert_labels(&automation, &["Refresh", "Assign"]);
        }

        // Switching pages updates the title and visible child.
        let switched = Rc::new(Cell::new(false));
        let switched_for_page = switched.clone();
        let page = Page::Compositor;
        app.stack.connect_visible_child_name_notify(move |stack| {
            if stack.visible_child_name().as_deref() == Some(page.name()) {
                switched_for_page.set(true);
            }
        });
        app.select_page(Page::Compositor);
        assert_eq!(
            app.stack.visible_child_name().as_deref(),
            Some(Page::Compositor.name())
        );
        assert!(switched.get(), "page switch did not notify");
        assert_eq!(app.content_title.text(), Page::Compositor.title());

        // Rebuilding (as Save/Reload do) keeps every page and no duplicate rows.
        let rows_before = app.rows.borrow().len();
        app.rebuild();
        assert_eq!(page_count(&app), Page::ALL.len());
        assert_eq!(app.rows.borrow().len(), rows_before);

        // First run: the GUI falls back to an empty config when the file is
        // missing, so every page must build from nothing and nothing may look
        // dirty (Save must write nothing).
        let empty = build_application(
            &application,
            std::env::temp_dir().join("loom-settings-headless-empty.kdl"),
            String::new(),
            runner,
        );
        assert_eq!(page_count(&empty), Page::ALL.len());
        for page in Page::ALL {
            assert!(
                empty.stack.child_by_name(page.name()).is_some(),
                "missing page {} from an empty config",
                page.name()
            );
        }
        let pending = settings::pending_edits(&empty.rows.borrow());
        assert_eq!(pending.changed, 0, "an empty config marked rows dirty");
        assert!(pending.edits.is_empty());
        assert!(pending.errors.is_empty());
    }

    fn async_work_shows_the_busy_state_and_returns_on_the_main_loop() {
        if !ensure_gtk() {
            return;
        }
        let application = adw::Application::builder()
            .application_id("org.loom.Settings.AsyncTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let app = build_application(
            &application,
            std::env::temp_dir().join("loom-settings-async-config.kdl"),
            String::new(),
            Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
        );

        let fired = Rc::new(Cell::new(false));
        let fired_for_done = fired.clone();
        let started = app.run_async(
            || {
                std::thread::sleep(std::time::Duration::from_millis(120));
                7
            },
            move |app, value| {
                assert_eq!(value, 7);
                assert!(!app.busy.is_spinning());
                fired_for_done.set(true);
            },
        );
        assert!(started, "the first action did not start");
        // The window is never presented, so only the spinner state is
        // observable here; effective visibility needs a mapped window.
        assert!(app.busy.is_spinning(), "busy spinner was not started");

        // A second action must not start while the header spinner is busy.
        let duplicate = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let duplicate_for_work = duplicate.clone();
        let duplicate_started = app.run_async(
            move || {
                duplicate_for_work.store(true, std::sync::atomic::Ordering::SeqCst);
                8
            },
            |_, _| {},
        );
        assert!(!duplicate_started, "a busy action accepted a duplicate");

        let context = gtk::glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !fired.get() && std::time::Instant::now() < deadline {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(fired.get(), "completion callback never ran");
        assert!(
            !duplicate.load(std::sync::atomic::Ordering::SeqCst),
            "a second action ran while the first was busy"
        );
    }

    fn saving_edits_writes_the_owning_include_and_not_the_root() {
        if !ensure_gtk() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("loom-settings-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = dir.join("layout.kdl");
        std::fs::write(
            &layout,
            "// keep this comment\nlayout {\n    gaps 16\n    background-color \"#003300\"\n    border {\n        off\n        width 4\n    }\n}\nbinds {\n    Mod+A { spawn \"a\"; }\n}\nspawn-at-startup \"waybar\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("noctalia.kdl"),
            "layout {\n    focus-ring {\n        active-color \"#e4a067\"\n        inactive-color \"#000000\"\n        urgent-color \"#c89367\"\n    }\n    insert-hint {\n        color \"#e4a06780\"\n    }\n}\n",
        )
        .unwrap();
        let root = dir.join("config.kdl");
        std::fs::write(
            &root,
            "include \"noctalia.kdl\"\ninclude \"layout.kdl\"\nbinds {\n    Mod+B { spawn \"b\"; }\n}\n",
        )
        .unwrap();

        let application = adw::Application::builder()
            .application_id("org.loom.Settings.SaveTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let app = build_application_with_config(
            &application,
            ConfigSet::load(&root).unwrap(),
            Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
        );

        if let Some(compositor) = app.stack.child_by_name(Page::Compositor.name()) {
            assert!(
                has_group_title(&compositor, "Binds (2)"),
                "binds from every file were not listed"
            );
            assert!(
                has_group_title(&compositor, "Startup (1)"),
                "startup commands were not listed"
            );
            assert!(
                has_row_title(&compositor, "Border enabled"),
                "border row is missing"
            );
            let mut color_found = false;
            let mut child = compositor.first_child();
            while let Some(current) = child {
                if has_row_title(&current, "Background color") && has_color_picker(&current) {
                    color_found = true;
                }
                child = current.next_sibling();
            }
            assert!(
                color_found,
                "the color row has no color picker (row={}, any picker={})",
                has_row_title(&compositor, "Background color"),
                has_color_picker(&compositor)
            );
            let tabs = find_view_stack(&compositor).expect("compositor tabs are missing");
            tabs.set_visible_child_name("misc");
            assert_eq!(tabs.visible_child_name().as_deref(), Some("misc"));
            tabs.set_visible_child_name("input");
            assert_eq!(tabs.visible_child_name().as_deref(), Some("input"));
            tabs.set_visible_child_name("layout");
            assert!(
                has_tooltip(&compositor, "Noctalia theme"),
                "the picker has no theme palette menu"
            );
            assert!(
                has_group_title(&compositor, "Noctalia theme colours"),
                "the theme colour section is missing"
            );
            assert!(
                has_row_title(&compositor, "Primary"),
                "the theme palette row is missing"
            );
            assert!(
                super::theme::swatches()
                    .iter()
                    .any(|(_, value)| value == "#e4a067"),
                "the palette swatches were not loaded"
            );
        }

        {
            let rows = app.rows.borrow();
            for (label, active) in [
                ("Border enabled", true),
                ("Always center single column", true),
            ] {
                let row = rows
                    .iter()
                    .find(|row| row.spec.label == label)
                    .unwrap_or_else(|| panic!("missing row {label}"));
                match &row.control {
                    settings::Control::Switch(switch) => switch.set_active(active),
                    _ => panic!("{label} is not a switch"),
                }
            }
        }
        // Switching the viewed file must not discard unsaved row edits.
        app.set_active_path(app.config_files()[0].clone());
        assert!(
            settings::pending_edits(&app.rows.borrow()).changed >= 2,
            "switching the viewer discarded setting edits"
        );
        app.save();

        let written = std::fs::read_to_string(&layout).unwrap();
        assert!(written.contains("// keep this comment"), "{written}");
        assert!(written.contains("gaps 16"), "{written}");
        assert!(written.contains("always-center-single-column"), "{written}");
        assert!(written.contains("width 4"), "{written}");
        assert!(!written.contains("        off"), "{written}");
        assert_eq!(
            std::fs::read_to_string(&root).unwrap(),
            "include \"noctalia.kdl\"\ninclude \"layout.kdl\"\nbinds {\n    Mod+B { spawn \"b\"; }\n}\n"
        );

        let reloaded = ConfigSet::load(&root).unwrap();
        assert_eq!(
            reloaded
                .switch_value("layout.border.on")
                .unwrap()
                .as_deref(),
            Some("true")
        );
        assert_eq!(
            reloaded
                .value("layout.always-center-single-column")
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    fn buttons_and_file_propagation() {
        let dir =
            std::env::temp_dir().join(format!("loom-settings-buttons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = dir.join("layout.kdl");
        std::fs::write(
            &layout,
            "layout {\n    gaps 16\n    background-color \"#003300\"\n}\nbinds {\n    Mod+A { spawn \"a\"; }\n}\nspawn-at-startup \"waybar\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("noctalia.kdl"),
            "layout {\n    focus-ring {\n        active-color \"#e4a067\"\n    }\n}\n",
        )
        .unwrap();
        let root = dir.join("config.kdl");
        std::fs::write(
            &root,
            "include \"noctalia.kdl\"\ninclude \"layout.kdl\"\nbinds {\n    Mod+B { spawn \"b\"; }\n}\n",
        )
        .unwrap();

        let application = adw::Application::builder()
            .application_id("org.loom.Settings.ButtonTest")
            .build();
        let _ = application.register(None::<&gtk::gio::Cancellable>);
        application.connect_activate(|_| {});
        application.activate();
        let app = build_application_with_config(
            &application,
            ConfigSet::load(&root).unwrap(),
            Arc::new(accepting_sidepanels_runner()) as Arc<dyn CommandRunner>,
        );

        // Add bind through the real button.
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let key = find_entry_row(&compositor, "Key (e.g. Mod+Return)").unwrap();
            let action = find_entry_row(&compositor, "Action (e.g. spawn \"foot\")").unwrap();
            key.set_text("Mod+X");
            action.set_text("spawn \"x\"");
            click(&find_button(&compositor, "Add bind").unwrap());
        }
        pump(120);
        assert!(
            std::fs::read_to_string(&layout).unwrap().contains("Mod+X"),
            "the Add bind button did not reach the owning file"
        );
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let row = find_row_with_title(&compositor, "Mod+X").unwrap();
            click(&find_button(row.upcast_ref(), "Remove").unwrap());
        }
        pump(120);
        assert!(
            !std::fs::read_to_string(&layout).unwrap().contains("Mod+X"),
            "the Remove bind button did not remove the bind"
        );

        // Add a window rule; there is no rule block yet, so it goes to the root.
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let matches = find_entry_row(&compositor, "match (e.g. app-id=\"foot\")").unwrap();
            matches.set_text("app-id=\"foot\"");
            click(&find_button(&compositor, "Add rule").unwrap());
        }
        pump(120);
        assert!(
            std::fs::read_to_string(&root)
                .unwrap()
                .contains("window-rule"),
            "the Add rule button did not write a rule"
        );

        // Add a startup command to the file that already owns them.
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let command = find_entry_row(&compositor, "Command (e.g. waybar)").unwrap();
            command.set_text("foot");
            click(&find_button(&compositor, "Add startup").unwrap());
        }
        pump(120);
        assert!(
            std::fs::read_to_string(&layout)
                .unwrap()
                .contains("spawn-at-startup \"foot\""),
            "the Add startup button did not reach the owning file"
        );
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let row = find_row_with_title(&compositor, "spawn-at-startup foot").unwrap();
            click(&find_button(row.upcast_ref(), "Remove").unwrap());
        }
        pump(120);
        assert!(
            !std::fs::read_to_string(&layout)
                .unwrap()
                .contains("spawn-at-startup \"foot\""),
            "the Remove startup button did not remove the command"
        );

        // The palette chip writes the theme colour into the setting entry.
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let row = find_entry_row(&compositor, "Background color").unwrap();
            click(&find_button(row.upcast_ref(), "Primary").expect("palette chip is missing"));
            assert_eq!(
                row.text(),
                "#e4a067",
                "the palette chip did not fill the colour entry"
            );
        }

        // Saving the theme writes the palette file only.
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let theme = find_group(&compositor, "Noctalia theme colours").unwrap();
            let primary = find_entry_row(theme.upcast_ref(), "Primary").unwrap();
            primary.set_text("#abcdef");
            click(&find_button(theme.upcast_ref(), "Save").unwrap());
            pump(120);
            assert!(
                std::fs::read_to_string(dir.join("noctalia.kdl"))
                    .unwrap()
                    .contains("#abcdef"),
                "Save theme colours did not rewrite the palette"
            );
            // The earlier background-colour edit is still a draft, so the
            // post-save reload asks before rebuilding. Discard it so the next
            // step starts from a clean page.
            if click_toplevel_button("Discard and reload") {
                pump(120);
            }
        }

        // An edited palette row is a draft: Reload asks before discarding it.
        {
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let theme = find_group(&compositor, "Noctalia theme colours").unwrap();
            let primary = find_entry_row(theme.upcast_ref(), "Primary").unwrap();
            primary.set_text("#fedcba");
            let reload = find_button(app.window.upcast_ref::<gtk::Widget>(), "Reload from disk")
                .expect("the Reload menu item is missing");
            click(&reload);
            pump(60);
            assert!(
                click_toplevel_button("Cancel"),
                "the palette draft did not guard Reload"
            );
            pump(60);
            // Re-fetch: a captured row keeps its text even after a rebuild.
            let compositor = app.stack.child_by_name(Page::Compositor.name()).unwrap();
            let theme = find_group(&compositor, "Noctalia theme colours").unwrap();
            let primary = find_entry_row(theme.upcast_ref(), "Primary").unwrap();
            assert_eq!(
                primary.text(),
                "#fedcba",
                "cancelling Reload discarded the palette edit"
            );
            // Back to the saved value so the next steps start clean.
            primary.set_text("#abcdef");
        }

        // The selected wallpaper path reaches the form and is described.
        {
            let image = dir.join("picked image.png");
            std::fs::write(&image, b"png").unwrap();
            let entry = adw::EntryRow::new();
            let info = adw::ActionRow::new();
            crate::gui::pages::wallpaper::apply_picked_path(&entry, &info, &image);
            assert_eq!(entry.text(), image.display().to_string());
            assert!(
                info.subtitle()
                    .is_some_and(|text| text.contains("picked image.png")),
                "the picked file was not described"
            );
        }

        // Contextual filters carry the expected name.
        {
            let filters = widgets::file_filters("Images", &["*.png", "*.jpg"]);
            let filter = filters
                .item(0)
                .and_downcast::<gtk::FileFilter>()
                .expect("filter");
            assert_eq!(filter.name().as_deref(), Some("Images"));
        }
    }

    #[test]
    fn json_save_rejects_invalid_input_and_keeps_a_backup() {
        let dir = std::env::temp_dir().join(format!("loom-settings-json-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"profile":"work"}"#).unwrap();

        let backup = save_json_text(&path, r#"{"profile":"media"}"#)
            .unwrap()
            .expect("existing file must be backed up");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"profile":"media"}"#
        );
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            r#"{"profile":"work"}"#
        );

        assert!(save_json_text(&path, "{not json").is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"profile":"media"}"#
        );

        // An empty editor document means "no entries" and is stored as `{}`;
        // removing the last scene/wallpaper is an ordinary JSON edit.
        save_json_text(&path, "").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        save_json_text(&path, "  \n\t").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        assert_eq!(parse_json_text("").unwrap(), serde_json::json!({}));
        save_json_text(&path, r#"{"active":null,"scenes":{}}"#).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"active":null,"scenes":{}}"#
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
