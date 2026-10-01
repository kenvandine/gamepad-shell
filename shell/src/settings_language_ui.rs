// Gamepad Shell - Settings: Language page (GTK widget)
//
// Picks the interface language (see language.rs): one row per language
// in LANGUAGES, plus "System default". Each language is listed under its
// own name, so it can be found even when the current language is one
// the user cannot read. Choosing one stores it, enables and selects its
// on-screen keyboard layout, and offers "Restart now": the shell only
// reads its language at startup, so the change takes effect by
// re-executing it (language::restart_shell()). Before restarting, the
// choice is handed to gamepadd so games and apps launched afterwards get
// the same locale.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::Cell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n::gettext;
use crate::language::{self, Language, LANGUAGES};
use crate::osk::prefs;

struct LanguagePageState {
    /// `""` for the system default, else a `Language::tag`.
    rows: Vec<(&'static str, gtk::Button, gtk::Image)>,
    /// The language this shell is actually running in - what the page
    /// compares against to decide whether a restart is pending.
    running: Option<&'static Language>,
    restart_box: gtk::Box,
    restart_button: gtk::Button,
    restart_status: gtk::Label,
    restarting: Cell<bool>,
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

pub fn row(badge: &str, name: &str) -> (gtk::Button, gtk::Image) {
    let button = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    let badge = gtk::Label::new(Some(badge));
    badge.add_css_class("osk-layout-badge");
    row.append(&badge);
    let name = gtk::Label::new(Some(name));
    name.set_halign(gtk::Align::Start);
    name.set_hexpand(true);
    row.append(&name);
    let check = gtk::Image::from_icon_name("object-select-symbolic");
    row.append(&check);
    button.set_child(Some(&row));
    button.add_css_class("settings-option-row");
    button.add_css_class("settings-list-row");
    button.set_hexpand(true);
    (button, check)
}

fn refresh(state: &LanguagePageState) {
    let stored = language::current();
    let stored_tag = stored.map_or("", |l| l.tag);
    for (tag, button, check) in &state.rows {
        let on = *tag == stored_tag;
        check.set_opacity(if on { 1.0 } else { 0.0 });
        if on {
            button.add_css_class("current");
        } else {
            button.remove_css_class("current");
        }
    }
    let pending = stored.map(|l| l.tag) != state.running.map(|l| l.tag);
    state.restart_box.set_visible(pending || state.restarting.get());
    state.restart_button.set_sensitive(!state.restarting.get());
}

/// Stores `tag` as the interface language and makes its keyboard layout
/// current; `false` if the language could not be stored.
pub fn choose(tag: &str) -> bool {
    if !language::set(tag) {
        tracing::warn!(tag, "could not store the interface language");
        return false;
    }
    if let Some(chosen) = language::by_tag(tag) {
        let prefs = prefs::prefs();
        prefs.set_enabled(chosen.layout, true);
        prefs.set_current_layout(chosen.layout);
    }
    true
}

fn restart(state: &Rc<LanguagePageState>) {
    if state.restarting.replace(true) {
        return;
    }
    state.restart_status.set_text(&gettext("Restarting\u{2026}"));
    refresh(state);
    let weak = Rc::downgrade(state);
    let requested = language::current();
    language::apply_session_locale(requested, move |outcome| {
        if requested.is_none() && outcome == language::SessionLocaleOutcome::Failed {
            // Without gamepadd's answer the shell only knows the locale
            // it was started in - after a reboot, possibly the explicit
            // one being undone - so restarting could not change anything.
            tracing::warn!("system default not applied; not restarting the shell");
            if let Some(state) = weak.upgrade() {
                state.restarting.set(false);
                state.restart_status.set_text(&gettext("Could not switch to the system default language. Try again in a moment."));
                refresh(&state);
            }
            return;
        }
        tracing::info!(?outcome, "session locale updated; restarting the shell");
        let error = language::restart_shell();
        tracing::error!(%error, "could not restart the shell");
        if let Some(state) = weak.upgrade() {
            state.restarting.set(false);
            state.restart_status.set_text(&gettext("Could not restart. The new language will be used next time the device starts."));
            refresh(&state);
        }
    });
}

pub fn build_language_settings_page() -> gtk::Widget {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    content.append(&section_title(&gettext("Language")));
    content.append(&description(&gettext(
        "The language used by the shell and by games and apps started from it. The on-screen keyboard switches to a matching layout.",
    )));

    // Shown first when a change is pending, so it is the next thing
    // focus reaches after picking a language.
    let restart_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let restart_button = gtk::Button::with_label(&gettext("Restart Now"));
    restart_button.add_css_class("settings-option-row");
    restart_button.add_css_class("suggested-action");
    let restart_status = description(&gettext(
        "The new language is used once the shell restarts. Open games are not closed, but keep their current language until they are started again.",
    ));
    restart_box.append(&restart_button);
    restart_box.append(&restart_status);
    content.append(&restart_box);

    let mut rows = Vec::new();
    // Same boxed-list card as Wi-Fi/time zone - see style.css's
    // `.settings-boxed-list` comment.
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list.add_css_class("settings-boxed-list");
    let (button, check) = row("\u{2699}", &gettext("System Default"));
    list.append(&button);
    rows.push(("", button, check));
    for language in LANGUAGES {
        let (button, check) = row(language.badge, language.name);
        list.append(&button);
        rows.push((language.tag, button, check));
    }
    content.append(&list);

    content.append(&description(&gettext(
        "Translations are machine-generated drafts and may contain mistakes.",
    )));

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("language-page");
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    // See settings_perf_ui.rs's identical fix.
    scroller.set_min_content_height(0);
    root.append(&scroller);

    let state = Rc::new(LanguagePageState {
        rows,
        running: language::current(),
        restart_box,
        restart_button,
        restart_status,
        restarting: Cell::new(false),
    });

    for (tag, button, _) in &state.rows {
        let tag = *tag;
        let weak = Rc::downgrade(&state);
        button.connect_clicked(move |_| {
            choose(tag);
            if let Some(state) = weak.upgrade() {
                refresh(&state);
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        state.restart_button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                restart(&state);
            }
        });
    }
    {
        let state = state.clone();
        root.connect_map(move |_| refresh(&state));
    }
    refresh(&state);

    root.into()
}
