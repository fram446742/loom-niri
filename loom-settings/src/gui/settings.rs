//! Catalog rows shared by the Compositor and Displays pages.
//!
//! The row widgets are libadwaita preference rows, but the data path is the
//! same one the CLI uses: every value is read with `current` and every change
//! becomes an [`Edit`] that goes through the text-preserving patcher.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;
use loom_settings::{ConfigSet, Edit, Kind, OwnedSetting, normalize};

/// The editable control behind one catalog row.
pub enum Control {
    Switch(adw::SwitchRow),
    Combo(adw::ComboRow, Vec<String>),
    Spin(adw::SpinRow),
    Entry(adw::EntryRow),
    Multiline(gtk::TextView),
    /// An ordered list: one entry row per occurrence plus add/remove/move
    /// controls, edited as a whole list so no entry edits only the first one.
    Repeatable(Rc<RefCell<Vec<adw::EntryRow>>>),
}

/// One catalog setting plus its live widget state.
pub struct CatalogRow {
    pub spec: OwnedSetting,
    pub control: Control,
    /// The value the widget showed when it was built; a mismatch means dirty.
    pub initial: String,
    /// The value read from the file, before a combo fell back to a choice.
    /// A multi-token value (`cubic-bezier 0.4 0 0.2 1`) is kept verbatim while
    /// its leading choice stays selected, so an untouched row writes nothing.
    pub original: Option<String>,
    pub widget: gtk::Widget,
}

/// Whether this catalog path is a CSS color.
fn is_color_path(path: &str) -> bool {
    let last = path.rsplit('.').next().unwrap_or_default();
    last == "color" || last.ends_with("-color")
}

/// Parses the same CSS colors niri accepts (the workspace pins
/// `csscolorparser` for the compositor as well).
fn parse_color(text: &str) -> Option<gtk::gdk::RGBA> {
    let color = csscolorparser::parse(text).ok()?;
    let [r, g, b, a] = color.to_array();
    Some(gtk::gdk::RGBA::new(r, g, b, a))
}

fn color_hex(color: &gtk::gdk::RGBA) -> String {
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b, a) = (
        byte(color.red()),
        byte(color.green()),
        byte(color.blue()),
        byte(color.alpha()),
    );
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// A palette chip: clicking it writes that theme colour into the entry.
fn swatch_button(
    name: &str,
    value: &str,
    row: &adw::EntryRow,
    popover: &gtk::Popover,
) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.set_halign(gtk::Align::Fill);
    button.set_tooltip_text(Some(&format!("{name} — {value}")));
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let swatch = gtk::DrawingArea::new();
    swatch.set_content_width(18);
    swatch.set_content_height(18);
    let color = parse_color(value).unwrap_or(gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
    swatch.set_draw_func(move |_, context, width, height| {
        context.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            color.alpha() as f64,
        );
        context.rectangle(0.0, 0.0, f64::from(width), f64::from(height));
        let _ = context.fill();
    });
    let label = gtk::Label::new(Some(name));
    label.set_xalign(0.0);
    body.append(&swatch);
    body.append(&label);
    button.set_child(Some(&body));
    let entry = row.clone();
    let popover = popover.clone();
    let value = value.to_owned();
    button.connect_clicked(move |_| {
        if let Some(color) = parse_color(&value) {
            entry.set_text(&color_hex(&color));
        }
        popover.popdown();
    });
    button
}

/// Adds a GTK color picker beside the hex/CSS entry.
fn add_color_picker(row: &adw::EntryRow, value: Option<&str>) {
    let dialog = gtk::ColorDialog::builder()
        .title("Choose a color")
        .with_alpha(true)
        .build();
    let button = gtk::ColorDialogButton::new(Some(dialog));
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some("Pick a color, or type a CSS color such as #rrggbbaa."));
    if let Some(text) = value
        && let Some(color) = parse_color(text)
    {
        button.set_rgba(&color);
    }
    row.add_suffix(&button);

    let swatches = crate::gui::theme::swatches();
    if !swatches.is_empty() {
        let popover = gtk::Popover::new();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
        list.set_margin_top(8);
        list.set_margin_bottom(8);
        list.set_margin_start(8);
        list.set_margin_end(8);
        let heading = gtk::Label::new(Some("Theme colours"));
        heading.add_css_class("heading");
        heading.set_halign(gtk::Align::Start);
        list.append(&heading);
        for (name, value) in swatches {
            let swatch = swatch_button(&name, &value, row, &popover);
            list.append(&swatch);
        }
        popover.set_child(Some(&list));
        let menu = gtk::MenuButton::new();
        menu.set_popover(Some(&popover));
        menu.set_icon_name("applications-graphics-symbolic");
        menu.add_css_class("flat");
        menu.set_valign(gtk::Align::Center);
        menu.set_tooltip_text(Some("Apply a colour from the Noctalia theme"));
        row.add_suffix(&menu);
    }

    let guard = std::rc::Rc::new(std::cell::Cell::new(false));
    {
        let entry = row.clone();
        let guard = guard.clone();
        button.connect_rgba_notify(move |button| {
            if guard.get() {
                return;
            }
            guard.set(true);
            let hex = color_hex(&button.rgba());
            if entry.text() != hex {
                entry.set_text(&hex);
            }
            guard.set(false);
        });
    }
    {
        let button = button.clone();
        let guard = guard.clone();
        row.connect_changed(move |entry| {
            if guard.get() {
                return;
            }
            if let Some(color) = parse_color(entry.text().as_str()) {
                guard.set(true);
                button.set_rgba(&color);
                guard.set(false);
            }
        });
    }
}

/// The effective value for a row: paired switches fold their `off` key in.
pub fn effective_value(config: &ConfigSet, path: &str) -> Option<String> {
    config.switch_value(path).ok().flatten()
}

/// Renumbers entry rows after an add or a remove.
fn retitle_repeatable(entries: &Rc<RefCell<Vec<adw::EntryRow>>>) {
    for (index, entry) in entries.borrow().iter().enumerate() {
        entry.set_title(&format!("Entry {}", index + 1));
    }
}

/// One row of a repeatable list, with buttons that move it up or down (by
/// swapping the two texts, since an expander appends only) or remove it.
///
/// The handlers hold weak references: a button captured by its own entry row
/// must not keep that row alive, or the row and its handlers form a cycle.
fn repeatable_entry(
    expander: &adw::ExpanderRow,
    entries: &Rc<RefCell<Vec<adw::EntryRow>>>,
    value: &str,
) -> adw::EntryRow {
    let entry = adw::EntryRow::new();
    entry.set_text(value);
    entry.set_show_apply_button(false);

    let up = gtk::Button::from_icon_name("go-up-symbolic");
    up.set_valign(gtk::Align::Center);
    up.set_tooltip_text(Some("Move this entry up"));
    {
        let entries = Rc::downgrade(entries);
        let entry = entry.downgrade();
        up.connect_clicked(move |_| {
            let (Some(entries), Some(entry)) = (entries.upgrade(), entry.upgrade()) else {
                return;
            };
            let entries = entries.borrow();
            let Some(index) = entries.iter().position(|row| *row == entry) else {
                return;
            };
            if index > 0 {
                let text = entry.text();
                entry.set_text(entries[index - 1].text().as_str());
                entries[index - 1].set_text(&text);
            }
        });
    }
    entry.add_suffix(&up);

    let down = gtk::Button::from_icon_name("go-down-symbolic");
    down.set_valign(gtk::Align::Center);
    down.set_tooltip_text(Some("Move this entry down"));
    {
        let entries = Rc::downgrade(entries);
        let entry = entry.downgrade();
        down.connect_clicked(move |_| {
            let (Some(entries), Some(entry)) = (entries.upgrade(), entry.upgrade()) else {
                return;
            };
            let entries = entries.borrow();
            let Some(index) = entries.iter().position(|row| *row == entry) else {
                return;
            };
            if index + 1 < entries.len() {
                let text = entry.text();
                entry.set_text(entries[index + 1].text().as_str());
                entries[index + 1].set_text(&text);
            }
        });
    }
    entry.add_suffix(&down);

    let remove = gtk::Button::with_label("Remove");
    remove.set_valign(gtk::Align::Center);
    {
        let entries = Rc::downgrade(entries);
        let entry = entry.downgrade();
        let expander = expander.downgrade();
        remove.connect_clicked(move |_| {
            let (Some(entries), Some(entry), Some(expander)) =
                (entries.upgrade(), entry.upgrade(), expander.upgrade())
            else {
                return;
            };
            let index = entries.borrow().iter().position(|row| *row == entry);
            if let Some(index) = index {
                entries.borrow_mut().remove(index);
                expander.remove(&entry);
                retitle_repeatable(&entries);
            }
        });
    }
    entry.add_suffix(&remove);

    entry
}

/// The result of collecting dirty rows, mirroring the header Save button.
pub struct PendingEdits {
    pub edits: Vec<Edit>,
    pub errors: Vec<String>,
    pub changed: usize,
}

/// Builds a preference row for one catalog entry.
///
/// `value` is the effective value from the whole config tree, not just the
/// file currently open in the viewer.
pub fn build_row(spec: OwnedSetting, value: Option<&str>) -> CatalogRow {
    // An absent key shows niri's effective default, not the control's zero: a
    // default-true switch must look on and a number must not read as its
    // minimum. `initial` is still what the widget shows, so an untouched row
    // writes nothing.
    let original = value.map(str::to_owned);
    let effective = value
        .map(str::to_owned)
        .or_else(|| spec.kind.default_value());
    let value = effective.as_deref();
    let (control, widget): (Control, gtk::Widget) = match spec.kind {
        Kind::Bool { .. } | Kind::Flag => {
            let row = adw::SwitchRow::new();
            row.set_title(&spec.label);
            row.set_subtitle(spec.help);
            // A flag with properties (`variable-refresh-rate on-demand=true`)
            // still counts as enabled.
            row.set_active(matches!(value, Some(value) if value != "false"));
            (Control::Switch(row.clone()), row.upcast())
        }
        Kind::Choice(choices) => {
            let row = adw::ComboRow::new();
            row.set_title(&spec.label);
            row.set_subtitle(spec.help);
            let model = gtk::StringList::new(choices);
            row.set_model(Some(&model));
            // A multi-token value (`cubic-bezier 0.4 0 0.2 1`) belongs to the
            // choice its first token names, not to the first choice.
            let index = value
                .and_then(|value| {
                    choices
                        .iter()
                        .position(|choice| *choice == value)
                        .or_else(|| {
                            let first = value.split_whitespace().next()?;
                            choices.iter().position(|choice| *choice == first)
                        })
                })
                .unwrap_or(0);
            row.set_selected(index as u32);
            let choices = choices.iter().map(|choice| (*choice).to_owned()).collect();
            (Control::Combo(row.clone(), choices), row.upcast())
        }
        Kind::OneOfInt(allowed) => {
            let row = adw::ComboRow::new();
            row.set_title(&spec.label);
            row.set_subtitle(spec.help);
            let mut choices: Vec<String> = allowed.iter().map(i64::to_string).collect();
            let index = match value {
                Some(value) => choices
                    .iter()
                    .position(|choice| choice == value.trim())
                    .unwrap_or_else(|| {
                        // An out-of-set stored value is shown as it is, not as
                        // the first allowed one: an untouched row keeps it.
                        choices.insert(0, value.trim().to_owned());
                        0
                    }),
                None => 0,
            };
            let labels: Vec<&str> = choices.iter().map(String::as_str).collect();
            let model = gtk::StringList::new(&labels);
            row.set_model(Some(&model));
            row.set_selected(index as u32);
            (Control::Combo(row.clone(), choices), row.upcast())
        }
        Kind::Int { min, max, .. } => {
            let row = adw::SpinRow::with_range(min as f64, max as f64, 1.0);
            row.set_title(&spec.label);
            row.set_subtitle(spec.help);
            row.set_digits(0);
            row.set_numeric(true);
            row.set_value(
                value
                    .and_then(|value| value.trim().parse::<f64>().ok())
                    .unwrap_or(min as f64),
            );
            (Control::Spin(row.clone()), row.upcast())
        }
        Kind::Float { min, max, .. } => {
            let row = adw::SpinRow::with_range(min, max, 0.1);
            row.set_title(&spec.label);
            row.set_subtitle(spec.help);
            row.set_digits(2);
            row.set_numeric(true);
            row.set_value(
                value
                    .and_then(|value| value.trim().parse::<f64>().ok())
                    .unwrap_or(min.max(0.0)),
            );
            (Control::Spin(row.clone()), row.upcast())
        }
        Kind::Text | Kind::Raw => {
            let row = adw::EntryRow::new();
            row.set_title(&spec.label);
            row.set_text(value.unwrap_or_default());
            row.set_show_apply_button(false);
            row.set_tooltip_text(Some(spec.help));
            if spec.kind == Kind::Text && is_color_path(&spec.path) {
                add_color_picker(&row, value);
            }
            (Control::Entry(row.clone()), row.upcast())
        }
        Kind::Multiline => {
            let row = adw::ExpanderRow::new();
            row.set_title(&spec.label);
            row.set_subtitle(spec.help);
            let view = gtk::TextView::new();
            view.set_monospace(true);
            view.set_wrap_mode(gtk::WrapMode::None);
            view.set_left_margin(12);
            view.set_right_margin(12);
            view.set_top_margin(6);
            view.set_bottom_margin(6);
            view.buffer().set_text(value.unwrap_or_default());
            let scrolled = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .min_content_height(140)
                .child(&view)
                .build();
            row.add_row(&scrolled);
            (Control::Multiline(view), row.upcast())
        }
        Kind::Repeatable => {
            let row = adw::ExpanderRow::new();
            row.set_title(&spec.label);
            row.set_subtitle(spec.help);
            row.set_expanded(true);
            let entries: Rc<RefCell<Vec<adw::EntryRow>>> = Rc::new(RefCell::new(Vec::new()));
            for entry in value
                .unwrap_or_default()
                .lines()
                .filter(|line| !line.is_empty())
            {
                let widget = repeatable_entry(&row, &entries, entry);
                row.add_row(&widget);
                entries.borrow_mut().push(widget);
            }
            retitle_repeatable(&entries);

            let add_row = adw::ActionRow::new();
            add_row.set_title("Add");
            add_row.set_subtitle("Append another entry to the list");
            let add = gtk::Button::with_label("Add entry");
            add.set_valign(gtk::Align::Center);
            add.add_css_class("suggested-action");
            {
                let expander = row.downgrade();
                let entries = Rc::downgrade(&entries);
                add.connect_clicked(move |_| {
                    let (Some(expander), Some(entries)) = (expander.upgrade(), entries.upgrade())
                    else {
                        return;
                    };
                    let widget = repeatable_entry(&expander, &entries, "");
                    expander.add_row(&widget);
                    entries.borrow_mut().push(widget);
                    retitle_repeatable(&entries);
                });
            }
            add_row.add_suffix(&add);
            row.add_row(&add_row);
            (Control::Repeatable(entries), row.upcast())
        }
    };

    let mut row = CatalogRow {
        spec,
        control,
        initial: String::new(),
        original,
        widget,
    };
    // The initial value is what the widget actually shows: an absent flag is
    // `false`, an absent choice falls back to its first entry and an absent
    // number starts at the control's minimum. Otherwise Save would silently
    // write defaults for every unconfigured setting.
    row.initial = value_of(&row);
    row
}

/// The current widget value as KDL text, before [`normalize`] validates it.
pub fn value_of(row: &CatalogRow) -> String {
    match &row.control {
        Control::Switch(switch) => switch.is_active().to_string(),
        Control::Combo(combo, choices) => {
            let chosen = choices
                .get(combo.selected() as usize)
                .cloned()
                .unwrap_or_default();
            // Keep a multi-token value verbatim while its leading choice is
            // still selected: the combo cannot represent the extra tokens.
            match &row.original {
                Some(original)
                    if original != &chosen
                        && original.split_whitespace().next() == Some(chosen.as_str()) =>
                {
                    original.clone()
                }
                _ => chosen,
            }
        }
        Control::Spin(spin) => match row.spec.kind {
            Kind::Int { .. } => (spin.value().round() as i64).to_string(),
            _ => format!("{}", spin.value()),
        },
        Control::Entry(entry) => entry.text().to_string(),
        Control::Multiline(view) => {
            let buffer = view.buffer();
            buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string()
        }
        Control::Repeatable(entries) => entries
            .borrow()
            .iter()
            .map(|entry| entry.text().to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// Collects changed rows and turns them into patcher edits.
pub fn pending_edits(rows: &[CatalogRow]) -> PendingEdits {
    let mut pending = PendingEdits {
        edits: Vec::new(),
        errors: Vec::new(),
        changed: 0,
    };
    for row in rows {
        let raw = value_of(row);
        if raw == row.initial {
            continue;
        }
        if let Some(edits) = loom_settings::switch_edits(&row.spec.path, raw == "true") {
            pending.edits.extend(edits);
            pending.changed += 1;
            continue;
        }
        let edit = match row.spec.kind {
            Kind::Flag => match normalize(Kind::Flag, &raw) {
                Ok(value) => Some(Edit::flag(row.spec.path.clone(), value == "true")),
                Err(err) => {
                    pending.errors.push(format!("{}: {err}", row.spec.label));
                    None
                }
            },
            Kind::Raw => Some(Edit::raw(row.spec.path.clone(), raw.trim())),
            Kind::Multiline => Some(Edit::raw(row.spec.path.clone(), raw)),
            Kind::Repeatable => Some(Edit::list(
                row.spec.path.clone(),
                raw.lines().map(str::trim).filter(|line| !line.is_empty()),
            )),
            Kind::Text | Kind::Choice(_) => {
                if row.spec.kind == Kind::Text
                    && is_color_path(&row.spec.path)
                    && parse_color(raw.trim()).is_none()
                {
                    pending.errors.push(format!(
                        "{}: enter a CSS color such as #rrggbb or transparent",
                        row.spec.label
                    ));
                    continue;
                }
                match normalize(row.spec.kind, &raw) {
                    Ok(value) => Some(Edit::string(row.spec.path.clone(), value)),
                    Err(err) => {
                        pending.errors.push(format!("{}: {err}", row.spec.label));
                        None
                    }
                }
            }
            kind => match normalize(kind, &raw) {
                Ok(value) => Some(Edit::new(row.spec.path.clone(), value)),
                Err(err) => {
                    pending.errors.push(format!("{}: {err}", row.spec.label));
                    None
                }
            },
        };
        if let Some(edit) = edit {
            pending.edits.push(edit);
            pending.changed += 1;
        }
    }
    pending
}

/// One filterable group on a searchable page.
struct FilterGroup {
    container: gtk::Widget,
    rows: Vec<(gtk::Widget, String)>,
}

/// Hides rows and groups that do not match the search query.
#[derive(Default)]
pub struct SearchIndex {
    groups: std::cell::RefCell<Vec<FilterGroup>>,
}

impl SearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a preferences group and returns its index.
    pub fn group(&self, group: &impl IsA<gtk::Widget>) -> usize {
        let mut groups = self.groups.borrow_mut();
        groups.push(FilterGroup {
            container: group.clone().upcast(),
            rows: Vec::new(),
        });
        groups.len() - 1
    }

    /// Registers a row inside a group with the text used for matching.
    pub fn row(&self, group: usize, row: &impl IsA<gtk::Widget>, haystack: impl Into<String>) {
        if let Some(entry) = self.groups.borrow_mut().get_mut(group) {
            entry.rows.push((row.clone().upcast(), haystack.into()));
        }
    }

    /// Applies a query and returns the number of matching rows.
    pub fn apply(&self, query: &str) -> usize {
        let query = query.trim().to_lowercase();
        let mut visible = 0;
        for group in self.groups.borrow().iter() {
            let mut any = false;
            for (row, haystack) in &group.rows {
                let show = query.is_empty() || haystack.to_lowercase().contains(&query);
                row.set_visible(show);
                any |= show;
                visible += usize::from(show);
            }
            // A group with no registered rows is structural (notes, buttons).
            group
                .container
                .set_visible(query.is_empty() || any || group.rows.is_empty());
        }
        visible
    }
}

/// A compact action row used for read-only summaries.
pub fn summary_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_subtitle_lines(2);
    row.set_activatable(false);
    row
}
