// Gamepad Shell - Settings: Keyboard page (GTK widget)
//
// On-screen keyboard preferences: which layouts the keyboard's layout
// button cycles through, word suggestions, swipe typing - all stored
// through osk::prefs (com.ubuntu.Gamepad's osk-* keys), so every keyboard
// in the shell picks a change up immediately. Also the one place the
// controller mapping is written out in full, and a field to try it all
// in without leaving Settings.
//
// Like the Network/Bluetooth/Time pages, returns its embedded keyboard
// alongside the widget for settings_ui.rs to float and feed input to.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::i18n::{fmt, gettext, pgettext, N_};
use gp_shell::osk::{layout, prefs, EmbeddedOsk};

struct KeyboardPageState {
    layout_rows: Vec<(&'static str, gtk::Button, gtk::Image)>,
    suggestions_button: gtk::Button,
    swipe_button: gtk::Button,
}

fn section_title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-section-title");
    label.set_halign(gtk::Align::Start);
    label
}

fn description(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-option-description");
    label.set_halign(gtk::Align::Start);
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}

fn toggle_label(name: &str, on: bool) -> String {
    fmt(&gettext("{name}: {state}"), &[("name", &name), ("state", &if on { pgettext("switch state", "On") } else { pgettext("switch state", "Off") })])
}

fn refresh(state: &KeyboardPageState) {
    let prefs = prefs::prefs();
    let current = prefs.current_layout().id;
    let enabled = prefs.enabled_layouts();
    for (id, button, check) in &state.layout_rows {
        let on = enabled.iter().any(|l| l.id == *id);
        check.set_opacity(if on { 1.0 } else { 0.0 });
        if on {
            button.add_css_class("current");
        } else {
            button.remove_css_class("current");
        }
        // The last enabled layout can't be switched off (see
        // Prefs::set_enabled) - say why tapping it does nothing.
        let tooltip = match (on, enabled.len() == 1, *id == current) {
            (true, true, _) => gettext("At least one layout must stay enabled"),
            (true, _, true) => gettext("Enabled (in use now)"),
            (true, _, _) => pgettext("layout state", "Enabled"),
            (false, _, _) => pgettext("layout state", "Disabled"),
        };
        button.set_tooltip_text(Some(&tooltip));
    }
    let suggestions = prefs.suggestions();
    state.suggestions_button.set_label(&toggle_label(&gettext("Word suggestions"), suggestions));
    set_current(&state.suggestions_button, suggestions);
    let swipe = prefs.swipe();
    state.swipe_button.set_label(&toggle_label(&gettext("Swipe typing"), swipe));
    set_current(&state.swipe_button, swipe);
}

fn set_current(button: &gtk::Button, on: bool) {
    if on {
        button.add_css_class("current");
    } else {
        button.remove_css_class("current");
    }
}

const CONTROLLER_HELP: &[(&str, &str)] = &[
    (N_("D-pad / left stick"), N_("Move between keys (hold to repeat)")),
    (N_("A / \u{2715}"), N_("Type the key \u{2022} hold for accents (é, ñ, ß\u{2026})")),
    (N_("B / \u{25cb}"), N_("Close the keyboard")),
    (N_("X / \u{25a1}"), N_("Backspace")),
    (N_("Y / \u{25b3}"), N_("Space")),
    (N_("LB RB / L1 R1"), N_("Move the text cursor")),
    (N_("LT / L2"), N_("Shift \u{2022} double-press for Caps Lock")),
    (N_("RT / R2"), N_("Enter")),
    (N_("View / Create"), N_("Switch between letters, symbols and F-keys")),
    (N_("Right stick press"), N_("Next layout")),
    (N_("Up from the top row"), N_("Word suggestions")),
];

pub fn build_keyboard_settings_page() -> (gtk::Widget, EmbeddedOsk) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    // ---- try it
    content.append(&section_title(&gettext("Try It")));
    let try_entry = gtk::Entry::new();
    try_entry.set_placeholder_text(Some(&gettext("Press A or tap here to type\u{2026}")));
    try_entry.add_css_class("settings-entry");
    content.append(&try_entry);

    // ---- typing
    content.append(&section_title(&gettext("Typing")));
    let suggestions_button = gtk::Button::with_label("");
    suggestions_button.add_css_class("settings-option-row");
    content.append(&suggestions_button);
    content.append(&description(&gettext(
        "Completes and corrects words above the keys. Nothing you type is learned or saved, and the shell's own password fields never show suggestions.",
    )));
    let swipe_button = gtk::Button::with_label("");
    swipe_button.add_css_class("settings-option-row");
    content.append(&swipe_button);
    content.append(&description(&gettext(
        "Slide a finger across the letters to type a whole word; lift to finish. If it guessed wrong, pick the right word above the keys, or press Backspace once to remove it. Tapping keys works as usual either way.",
    )));

    // ---- layouts
    content.append(&section_title(&gettext("Layouts")));
    content.append(&description(&gettext(
        "The keyboard's layout button (or pressing the right stick) switches between the layouts enabled here.",
    )));
    let mut layout_rows = Vec::new();
    // Same boxed-list card as Wi-Fi/time zone - see style.css's
    // `.settings-boxed-list` comment.
    let layouts_list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    layouts_list.add_css_class("settings-boxed-list");
    for layout in layout::all() {
        let button = gtk::Button::new();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let badge = gtk::Label::new(Some(layout.short));
        badge.add_css_class("osk-layout-badge");
        row.append(&badge);
        let layout_name = gettext(layout.name);
        let name = gtk::Label::new(Some(&layout_name));
        name.set_halign(gtk::Align::Start);
        name.set_hexpand(true);
        row.append(&name);
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        row.append(&check);
        button.set_child(Some(&row));
        button.add_css_class("settings-option-row");
        button.add_css_class("settings-list-row");
        button.set_hexpand(true);
        layouts_list.append(&button);
        layout_rows.push((layout.id, button, check));
    }
    content.append(&layouts_list);

    // ---- controller help
    content.append(&section_title(&gettext("Controller")));
    let help = gtk::Grid::new();
    help.set_column_spacing(24);
    help.set_row_spacing(6);
    for (row, (button, action)) in CONTROLLER_HELP.iter().enumerate() {
        let b_text = gettext(button);
        let b = gtk::Label::new(Some(&b_text));
        b.add_css_class("osk-help-button");
        b.set_halign(gtk::Align::Start);
        let action_text = gettext(action);
        let a = description(&action_text);
        help.attach(&b, 0, row as i32, 1, 1);
        help.attach(&a, 1, row as i32, 1, 1);
    }
    content.append(&help);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("keyboard-page");
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    // See settings_perf_ui.rs's identical fix for why this needs pinning
    // to 0 at higher compositor display scales.
    scroller.set_min_content_height(0);
    root.append(&scroller);

    let osk = EmbeddedOsk::new(false);
    osk.set_content(&content);
    osk.attach(&try_entry);

    let state = Rc::new(KeyboardPageState { layout_rows, suggestions_button, swipe_button });

    // Each handler re-reads what was actually stored afterwards rather
    // than trusting the change notification alone, so the page always
    // shows the real state - even if a write was refused.
    for (id, button, _) in &state.layout_rows {
        let id = *id;
        let weak = Rc::downgrade(&state);
        button.connect_clicked(move |_| {
            let prefs = prefs::prefs();
            prefs.set_enabled(id, !prefs.is_enabled(id));
            if let Some(state) = weak.upgrade() {
                refresh(&state);
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        state.suggestions_button.connect_clicked(move |_| {
            let prefs = prefs::prefs();
            prefs.set_suggestions(!prefs.suggestions());
            if let Some(state) = weak.upgrade() {
                refresh(&state);
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        state.swipe_button.connect_clicked(move |_| {
            let prefs = prefs::prefs();
            prefs.set_swipe(!prefs.swipe());
            if let Some(state) = weak.upgrade() {
                refresh(&state);
            }
        });
    }

    {
        let weak = Rc::downgrade(&state);
        prefs::prefs().connect_changed(move || {
            if let Some(state) = weak.upgrade() {
                refresh(&state);
            }
        });
    }
    {
        // Keeps `state` alive for the page's lifetime (the prefs
        // listener only holds it weakly) and re-syncs on every visit.
        let state = state.clone();
        root.connect_map(move |_| refresh(&state));
    }
    refresh(&state);

    (root.into(), osk)
}
