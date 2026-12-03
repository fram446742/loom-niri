//! Small libadwaita building blocks used by every page.

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;

/// A preferences page whose groups scroll with the window.
pub fn preferences_page() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_vexpand(true);
    page.set_hexpand(true);
    page
}

/// A titled group with an optional description.
pub fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(title);
    if let Some(description) = description {
        group.set_description(Some(description));
    }
    group
}

/// A compact status badge.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Ok,
    Warn,
    Error,
}

pub fn pill(text: &str, tone: Tone) -> gtk::Label {
    let pill = gtk::Label::new(Some(text));
    pill.add_css_class("status-pill");
    pill.set_valign(gtk::Align::Center);
    match tone {
        Tone::Neutral => {}
        Tone::Ok => pill.add_css_class("ok"),
        Tone::Warn => pill.add_css_class("warn"),
        Tone::Error => pill.add_css_class("error"),
    }
    pill
}

/// A read-only row with a status badge on the right.
pub fn status_row(title: &str, subtitle: &str, status: &str, tone: Tone) -> adw::ActionRow {
    let row = info_row(title, subtitle);
    row.add_suffix(&pill(status, tone));
    row
}

/// An activatable row that goes somewhere or runs a command, with a chevron.
pub fn action_row<F>(title: &str, subtitle: &str, icon: &str, action: F) -> adw::ActionRow
where
    F: Fn() + 'static,
{
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_activatable(true);

    let image = gtk::Image::from_icon_name(icon);
    row.add_prefix(&image);
    let chevron = gtk::Image::from_icon_name("go-next-symbolic");
    chevron.add_css_class("dim-label");
    row.add_suffix(&chevron);

    row.connect_activated(move |_| action());
    row
}

/// A read-only row.
pub fn info_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(&gtk::glib::markup_escape_text(subtitle));
    row.set_subtitle_lines(3);
    row.set_activatable(false);
    row
}

/// A row with a suffix button and an explicit callback.
pub fn button_row<F>(
    title: &str,
    subtitle: &str,
    label: &str,
    suggested: bool,
    action: F,
) -> adw::ActionRow
where
    F: Fn() + 'static,
{
    let row = info_row(title, subtitle);
    let button = gtk::Button::with_label(label);
    button.set_valign(gtk::Align::Center);
    if suggested {
        button.add_css_class("suggested-action");
    }
    button.connect_clicked(move |_| action());
    row.add_suffix(&button);
    row
}

/// A wrapping dim note, for page-level explanations.
pub fn note(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.add_css_class("dim-label");
    label.set_margin_top(6);
    label.set_margin_bottom(6);
    label
}

/// The text selected in a combo fed by [`selection_row`].
pub fn selected(combo: &adw::ComboRow, items: &[String]) -> Option<String> {
    items.get(combo.selected() as usize).cloned()
}

/// A tabbed set of preference pages, meant to sit inside one sidebar page.
///
/// Each entry is `(name, title, icon, page)`; the page is normally an
/// `AdwPreferencesPage` but any widget works.
pub fn tabs(items: Vec<(&'static str, &'static str, &'static str, gtk::Widget)>) -> gtk::Widget {
    let stack = adw::ViewStack::new();
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    for (name, title, icon, child) in items {
        stack.add_titled_with_icon(&child, Some(name), title, icon);
    }

    let switcher = adw::ViewSwitcher::new();
    switcher.set_stack(Some(&stack));
    switcher.set_policy(adw::ViewSwitcherPolicy::Wide);
    switcher.set_margin_top(6);
    switcher.set_margin_bottom(6);
    switcher.set_halign(gtk::Align::Center);

    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&switcher);
    body.append(&stack);
    body.upcast()
}
