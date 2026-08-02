// Ubuntu Handheld Shell - Settings: Time page (GTK widget)
//
// Direct port of shell/hh-settings-time.c, backed by hh_shell::timedate_manager.
// Degrades to an "unavailable" state if timedated is not reachable.
//
// Owns its own on-screen keyboard, embedded inline and hidden until a text
// field (manual date/time) is activated - same pattern as
// settings_network_ui.rs (see that module's doc comment for the full
// reasoning): the shared gamepad router (hh-settings.c's Rust port) is what
// shows/targets it, this page never does either itself.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use hh_shell::osk;
use hh_shell::timedate_manager::{TimedateEvent, TimedateManagerClient};

use crate::{build_osk_grid, CHANNEL_POLL};

struct TimePageState {
    timedate: TimedateManagerClient,

    status_label: gtk::Label,

    current_label: gtk::Label,
    ntp_button: gtk::Button,

    manual_box: gtk::Widget,
    date_entry: gtk::Entry,
    time_entry: gtk::Entry,
    set_button: gtk::Button,

    change_tz_button: gtk::Button,
    tz_section: gtk::Widget,
    tz_list: gtk::Box,

    osk_widget: gtk::Widget,
    osk_first_key: gtk::Widget,
    osk_shift_button: gtk::Button,
    osk_shift_active: Cell<bool>,
    osk_local_entry: RefCell<Option<gtk::Editable>>,
}

/// Handle for the shared settings gamepad router (settings_ui.rs) to drive
/// this page's embedded OSK - see settings_network_ui.rs's identical
/// `NetworkOskHandle` for the full reasoning.
#[derive(Clone)]
pub struct TimeOskHandle(Rc<TimePageState>);

impl TimeOskHandle {
    pub fn widget(&self) -> gtk::Widget {
        self.0.osk_widget.clone()
    }

    pub fn is_visible(&self) -> bool {
        self.0.osk_widget.is_visible()
    }

    pub fn reset(&self) {
        set_osk_shift(&self.0, false);
        self.0.osk_first_key.grab_focus();
    }

    pub fn hide(&self) {
        hide_osk(&self.0);
    }

    pub fn backspace(&self) {
        osk_backspace(&self.0);
    }

    pub fn toggle_shift(&self) {
        set_osk_shift(&self.0, !self.0.osk_shift_active.get());
    }

    pub fn show_for_editable(&self, entry: gtk::Editable) {
        set_osk_entry(&self.0, Some(entry));
        self.reset();
        self.0.osk_widget.set_visible(true);
    }
}

// --------------------------------------------------------------- osk

fn hide_osk(state: &Rc<TimePageState>) {
    state.osk_widget.set_visible(false);
    set_osk_entry(state, None);
}

fn set_osk_entry(state: &Rc<TimePageState>, entry: Option<gtk::Editable>) {
    *state.osk_local_entry.borrow_mut() = entry;
}

fn set_osk_shift(state: &Rc<TimePageState>, active: bool) {
    state.osk_shift_active.set(active);
    if active {
        state.osk_shift_button.add_css_class("active");
    } else {
        state.osk_shift_button.remove_css_class("active");
    }
}

fn osk_backspace(state: &Rc<TimePageState>) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let pos = entry.position();
    if pos > 0 {
        entry.delete_text(pos - 1, pos);
    }
}

fn osk_insert(state: &Rc<TimePageState>, text: &str) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let mut pos = entry.position();
    entry.insert_text(text, &mut pos);
    entry.set_position(pos);
}

/// Direct port of press_key(), minus the HhVkbd branches: this page's OSK
/// never has one, same as settings_network_ui.rs's.
fn press_osk_key(state: &Rc<TimePageState>, kind: osk::KeyKind, ch: char) {
    match kind {
        osk::KeyKind::Shift => set_osk_shift(state, !state.osk_shift_active.get()),
        osk::KeyKind::Backspace => osk_backspace(state),
        osk::KeyKind::Enter => {
            if let Some(entry) = state.osk_local_entry.borrow().as_ref() {
                entry.activate();
            }
        }
        osk::KeyKind::Space => osk_insert(state, " "),
        osk::KeyKind::Char => {
            let typed = if state.osk_shift_active.get() { ch.to_ascii_uppercase() } else { ch };
            osk_insert(state, &typed.to_string());

            if state.osk_shift_active.get() {
                set_osk_shift(state, false);
            }
        }
    }
}

// --------------------------------------------------------------- state

/// Direct port of mark_timezone_selected().
fn mark_timezone_selected(state: &Rc<TimePageState>, tz: Option<&str>) {
    let ntp = state.timedate.ntp_enabled();
    let sync_word = if ntp {
        if state.timedate.ntp_synchronized() { "synchronized" } else { "syncing\u{2026}" }
    } else {
        "network time off"
    };
    state.current_label.set_text(&format!("{} \u{2014} {}", tz.unwrap_or("Unknown timezone"), sync_word));

    let mut child = state.tz_list.first_child();
    while let Some(row) = child {
        child = row.next_sibling();
        let matches = row.widget_name() == tz.unwrap_or("");
        if matches {
            row.add_css_class("current");
        } else {
            row.remove_css_class("current");
        }
    }
}

/// Direct port of refresh_state().
fn refresh_state(state: &Rc<TimePageState>) {
    let tz = state.timedate.timezone();
    let ntp = state.timedate.ntp_enabled();

    mark_timezone_selected(state, tz.as_deref());

    state.ntp_button.set_label(if ntp { "Network Time: On" } else { "Network Time: Off" });
    if ntp {
        state.ntp_button.add_css_class("current");
    } else {
        state.ntp_button.remove_css_class("current");
    }

    state.manual_box.set_visible(!ntp);
}

/// Direct port of on_timezones_ready().
fn rebuild_timezones(state: &Rc<TimePageState>, zones: &[String]) {
    while let Some(child) = state.tz_list.first_child() {
        state.tz_list.remove(&child);
    }

    if zones.is_empty() {
        let label = gtk::Label::new(Some("Could not list timezones."));
        label.add_css_class("settings-status-label");
        state.tz_list.append(&label);
        return;
    }

    for name in zones {
        let button = gtk::Button::with_label(name);
        button.add_css_class("settings-option-row");
        button.set_halign(gtk::Align::Fill);
        // Doubles as the "which row is this" lookup mark_timezone_selected()
        // walks - the C version keeps the name as attached object data
        // instead; GtkWidget's name serves the same purpose here without
        // needing a side table.
        button.set_widget_name(name);

        let click_state = state.clone();
        let tz_name = name.clone();
        button.connect_clicked(move |_| {
            // Applies immediately - marks the row selected right away
            // rather than waiting on the SetTimezone round trip and the
            // properties-changed event it triggers, so the click reads as
            // instant. Direct port of on_tz_row_clicked().
            mark_timezone_selected(&click_state, Some(&tz_name));
            click_state.tz_section.set_visible(false);
            click_state.timedate.set_timezone(&tz_name);
        });

        state.tz_list.append(&button);
    }
}

// ------------------------------------------------------------- building

fn build_manual_entry(placeholder: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry.add_css_class("settings-entry");
    entry
}

pub fn build_time_settings_page() -> (gtk::Widget, TimeOskHandle) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("time-page");

    let (timedate, events_rx) = TimedateManagerClient::new();

    let status_label = gtk::Label::new(Some(""));
    status_label.add_css_class("settings-status-label");
    status_label.set_visible(!timedate.is_available());
    if !timedate.is_available() {
        status_label.set_text("timedated is not available.");
    }
    root.append(&status_label);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 20);

    let current_label = gtk::Label::new(Some(""));
    current_label.add_css_class("settings-option-title");
    current_label.set_halign(gtk::Align::Start);
    content.append(&current_label);

    let ntp_button = gtk::Button::with_label("Network Time");
    ntp_button.add_css_class("settings-option-row");
    content.append(&ntp_button);

    let manual_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let date_entry = build_manual_entry("Date, e.g. 2026-07-31");
    let time_entry = build_manual_entry("Time (24h), e.g. 14:30");
    manual_box.append(&date_entry);
    manual_box.append(&time_entry);

    let manual_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let set_button = gtk::Button::with_label("Set");
    set_button.add_css_class("settings-option-row");
    manual_buttons.append(&set_button);
    manual_box.append(&manual_buttons);

    content.append(&manual_box);

    let change_tz_button = gtk::Button::with_label("Change Timezone");
    change_tz_button.add_css_class("settings-option-row");
    content.append(&change_tz_button);

    // Collapsed by default: ~400 timezones is a lot to put on screen (and a
    // lot of d-pad travel) just to glance at the current one, which
    // current_label above already shows.
    let tz_section = gtk::Box::new(gtk::Orientation::Vertical, 10);
    tz_section.set_visible(false);

    let tz_heading = gtk::Label::new(Some("Choose a Timezone"));
    tz_heading.add_css_class("settings-section-title");
    tz_heading.set_halign(gtk::Align::Start);
    tz_section.append(&tz_heading);

    let tz_hint = gtk::Label::new(Some("Selecting a timezone applies it immediately."));
    tz_hint.add_css_class("settings-option-description");
    tz_hint.set_halign(gtk::Align::Start);
    tz_section.append(&tz_hint);

    let tz_list = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tz_section.append(&tz_list);

    content.append(&tz_section);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    root.append(&scroller);

    let (osk_root, osk_first_key, osk_shift_button, osk_key_buttons) = build_osk_grid();
    osk_root.set_visible(false);
    root.append(&osk_root);

    let state = Rc::new(TimePageState {
        timedate,
        status_label,
        current_label,
        ntp_button,
        manual_box: manual_box.into(),
        date_entry,
        time_entry,
        set_button,
        change_tz_button,
        tz_section: tz_section.into(),
        tz_list,
        osk_widget: osk_root,
        osk_first_key,
        osk_shift_button,
        osk_shift_active: Cell::new(false),
        osk_local_entry: RefCell::new(None),
    });

    for (button, kind, ch) in osk_key_buttons {
        let state = state.clone();
        button.connect_clicked(move |_| press_osk_key(&state, kind, ch));
    }

    {
        let ntp_button = state.ntp_button.clone();
        let state = state.clone();
        ntp_button.connect_clicked(move |_| {
            state.timedate.set_ntp(!state.timedate.ntp_enabled());
        });
    }

    {
        let set_button = state.set_button.clone();
        let state = state.clone();
        set_button.connect_clicked(move |_| {
            let date_text = state.date_entry.text();
            let time_text = state.time_entry.text();

            let Some(local) = parse_local_datetime(&date_text, &time_text) else {
                state.status_label.set_visible(true);
                state.status_label.set_text("Enter the date as YYYY-MM-DD and time as HH:MM.");
                return;
            };

            state.timedate.set_time(local.timestamp() * 1_000_000);
        });
    }

    {
        let change_tz_button = state.change_tz_button.clone();
        let state = state.clone();
        change_tz_button.connect_clicked(move |_| {
            let showing = !state.tz_section.is_visible();
            state.tz_section.set_visible(showing);

            // Fetched fresh each time it's opened rather than once up
            // front - the list is long and nobody needs it just to glance
            // at the current timezone, so there is no point paying for it
            // until someone actually wants to change it.
            if showing {
                state.timedate.list_timezones();
            }
        });
    }

    {
        let state = state.clone();
        glib::source::timeout_add_local(CHANNEL_POLL, move || {
            while let Ok(event) = events_rx.try_recv() {
                match event {
                    TimedateEvent::Changed => refresh_state(&state),
                    TimedateEvent::Error(message) => {
                        state.status_label.set_visible(true);
                        state.status_label.set_text(&message);
                    }
                    TimedateEvent::TimezonesReady(zones) => {
                        rebuild_timezones(&state, &zones);
                        refresh_state(&state);
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    if state.timedate.is_available() {
        refresh_state(&state);
    } else {
        state.ntp_button.set_sensitive(false);
        state.set_button.set_sensitive(false);
        state.change_tz_button.set_sensitive(false);
    }

    let osk_handle = TimeOskHandle(state);
    (root.into(), osk_handle)
}

/// Direct port of on_manual_set_clicked()'s parsing half:
/// `sscanf("%d-%d-%d")`/`sscanf("%d:%d:%d")` (seconds optional) then
/// `g_date_time_new_local()`.
fn parse_local_datetime(date_text: &str, time_text: &str) -> Option<chrono::DateTime<chrono::Local>> {
    let mut date_parts = date_text.splitn(3, '-');
    let year: i32 = date_parts.next()?.trim().parse().ok()?;
    let month: u32 = date_parts.next()?.trim().parse().ok()?;
    let day: u32 = date_parts.next()?.trim().parse().ok()?;

    let mut time_parts = time_text.splitn(3, ':');
    let hour: u32 = time_parts.next()?.trim().parse().ok()?;
    let minute: u32 = time_parts.next()?.trim().parse().ok()?;
    let second: u32 = time_parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);

    use chrono::TimeZone;
    chrono::Local.with_ymd_and_hms(year, month, day, hour, minute, second).single()
}
