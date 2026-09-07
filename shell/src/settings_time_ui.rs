// Gamepad Shell - Settings: Time page (GTK widget)
//
// Backed by gp_shell::timedate_manager. Degrades to an "unavailable" state
// if timedated is not reachable.
//
// Owns its own on-screen keyboard, embedded inline and hidden until a text
// field (manual date/time) is activated - same pattern as
// settings_network_ui.rs (see that module's doc comment for the full
// reasoning): the shared gamepad router is what shows/targets it, this page
// never does either itself.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::osk::{self, build_osk_grid};
use gp_shell::timedate_manager::{self, TimedateEvent, TimedateManagerClient};
use gp_shell::CHANNEL_POLL;

struct TimePageState {
    timedate: TimedateManagerClient,

    status_label: gtk::Label,
    /// The page's scrollable content - not its outer root. Needed by
    /// osk::set_overlay_visible() to reserve room for the OSK popover;
    /// see that function's doc comment.
    content: gtk::Widget,

    current_label: gtk::Label,
    ntp_button: gtk::Button,

    manual_box: gtk::Widget,
    date_entry: gtk::Entry,
    time_entry: gtk::Entry,
    set_button: gtk::Button,

    clock_format_button: gtk::Button,
    interface_settings: Option<gio::Settings>,
    gamepad_settings: Option<gio::Settings>,

    change_tz_button: gtk::Button,
    tz_section: gtk::Widget,
    tz_filter_entry: gtk::Entry,
    tz_list: gtk::Box,
    /// Every zone ListTimezones returned, unfiltered - `tz_list`'s rows are
    /// rebuilt from this each time `tz_filter_entry` changes, since ~400
    /// buttons is cheap enough to just throw away and rebuild rather than
    /// track visibility per row.
    all_timezones: RefCell<Vec<String>>,

    osk_widget: gtk::Widget,
    osk_first_key: gtk::Widget,
    osk_shift_button: gtk::Button,
    /// Letter/digit/punctuation key buttons only - what `set_osk_shift()`
    /// redraws (lower/upper case) on every shift toggle.
    osk_char_buttons: Vec<(gtk::Button, char)>,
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

    /// Visible before reset()'s grab_focus(), not after - see
    /// settings_network_ui.rs's identical `show_for_editable()` for why.
    pub fn show_for_editable(&self, entry: gtk::Editable) {
        set_osk_entry(&self.0, Some(entry));
        osk::set_overlay_visible(&self.0.osk_widget, &self.0.content, true);
        self.reset();
    }
}

// --------------------------------------------------------------- osk

fn hide_osk(state: &Rc<TimePageState>) {
    osk::set_overlay_visible(&state.osk_widget, &state.content, false);
    set_osk_entry(state, None);
}

fn set_osk_entry(state: &Rc<TimePageState>, entry: Option<gtk::Editable>) {
    *state.osk_local_entry.borrow_mut() = entry;
}

/// See `settings_network_ui.rs`'s `attach_osk_on_tap()` for the full
/// reasoning - same fix, same shape, this page's own OSK state instead.
fn attach_osk_on_tap(state: &Rc<TimePageState>, entry: &gtk::Entry) {
    let gesture = gtk::GestureClick::new();
    let state = state.clone();
    let entry_for_closure = entry.clone();
    gesture.connect_pressed(move |_, _, _, _| {
        set_osk_entry(&state, Some(entry_for_closure.clone().upcast()));
        // Visible before grab_focus() - see settings_network_ui.rs's
        // identical fix for why the other order silently drops the focus
        // grab.
        osk::set_overlay_visible(&state.osk_widget, &state.content, true);
        set_osk_shift(&state, false);
        state.osk_first_key.grab_focus();
    });
    entry.add_controller(gesture);
}

fn set_osk_shift(state: &Rc<TimePageState>, active: bool) {
    state.osk_shift_active.set(active);
    if active {
        state.osk_shift_button.add_css_class("active");
    } else {
        state.osk_shift_button.remove_css_class("active");
    }
    osk::set_char_button_labels(&state.osk_char_buttons, active);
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

/// This page's OSK never has a vkbd of its own, same as
/// settings_network_ui.rs's.
fn press_osk_key(state: &Rc<TimePageState>, kind: osk::KeyKind, ch: char) {
    match kind {
        osk::KeyKind::Shift => set_osk_shift(state, !state.osk_shift_active.get()),
        osk::KeyKind::Backspace => osk_backspace(state),
        osk::KeyKind::Enter => {
            if let Some(entry) = state.osk_local_entry.borrow().as_ref() {
                // Not entry.activate() - see settings_network_ui.rs's
                // identical Enter handling for why gtk_widget_activate()
                // is a no-op for GtkEntry in this GTK version.
                entry.emit_by_name::<()>("activate", &[]);
            }
        }
        osk::KeyKind::Space => osk_insert(state, " "),
        osk::KeyKind::Close => hide_osk(state),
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

fn mark_timezone_selected(state: &Rc<TimePageState>, tz: Option<&str>) {
    let ntp = state.timedate.ntp_enabled();
    let text = timedate_manager::current_text(tz, ntp, state.timedate.ntp_synchronized());
    state.current_label.set_text(&text);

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

/// The "current effective format" the button's label shows - only the
/// explicit "12h"/"24h" states are ever written back, never the empty
/// "follow system" default, so touching this once always makes the choice
/// explicit and durable. Shares status_ui.rs's exact fallback chain (via
/// `gp_shell::status::twelve_hour_preference`) so this button's label
/// never disagrees with what the top bar is actually showing.
fn twelve_hour_now(state: &Rc<TimePageState>) -> bool {
    gp_shell::status::twelve_hour_preference(state.interface_settings.as_ref(), state.gamepad_settings.as_ref())
}

fn refresh_clock_format_button(state: &Rc<TimePageState>) {
    let label = if twelve_hour_now(state) { "Clock: 12-hour" } else { "Clock: 24-hour" };
    state.clock_format_button.set_label(label);
    state.clock_format_button.set_sensitive(state.gamepad_settings.is_some());
}

fn refresh_state(state: &Rc<TimePageState>) {
    let tz = state.timedate.timezone();
    let ntp = state.timedate.ntp_enabled();

    // Keeps the topbar clock's local-time display in sync with whatever
    // this page just displayed as the current zone - see
    // TimedateManagerClient::sync_process_tz()'s doc comment.
    if let Some(zone) = &tz {
        std::env::set_var("TZ", zone);
    }

    mark_timezone_selected(state, tz.as_deref());

    state.ntp_button.set_label(timedate_manager::ntp_button_label(ntp));
    if ntp {
        state.ntp_button.add_css_class("current");
    } else {
        state.ntp_button.remove_css_class("current");
    }

    state.manual_box.set_visible(!ntp);
}

fn apply_tz_filter(state: &Rc<TimePageState>) {
    while let Some(child) = state.tz_list.first_child() {
        state.tz_list.remove(&child);
    }

    let all_zones = state.all_timezones.borrow();
    if all_zones.is_empty() {
        let label = gtk::Label::new(Some("Could not list timezones."));
        label.add_css_class("settings-status-label");
        state.tz_list.append(&label);
        return;
    }

    let filter = state.tz_filter_entry.text().to_lowercase();
    let matches: Vec<&String> = all_zones.iter().filter(|name| filter.is_empty() || name.to_lowercase().contains(&filter)).collect();

    if matches.is_empty() {
        let label = gtk::Label::new(Some("No timezones match."));
        label.add_css_class("settings-status-label");
        state.tz_list.append(&label);
        return;
    }

    for name in matches {
        let button = gtk::Button::with_label(name);
        button.add_css_class("settings-option-row");
        button.set_halign(gtk::Align::Fill);
        // Doubles as the "which row is this" lookup mark_timezone_selected()
        // walks; GtkWidget's name serves that purpose without needing a
        // side table.
        button.set_widget_name(name);

        let click_state = state.clone();
        let tz_name = name.clone();
        button.connect_clicked(move |_| {
            // Applies immediately - marks the row selected right away
            // rather than waiting on the SetTimezone round trip and the
            // properties-changed event it triggers, so the click reads as
            // instant.
            mark_timezone_selected(&click_state, Some(&tz_name));
            click_state.tz_section.set_visible(false);
            click_state.timedate.set_timezone(&tz_name);

            // A manual pick permanently opts out of the network-based
            // auto-guess at startup (see geoip_manager) - otherwise the
            // next boot would silently overwrite this choice. A marker
            // file, not a GSettings key - see
            // timedate_manager::mark_timezone_set_manually()'s doc
            // comment for why.
            let _ = timedate_manager::mark_timezone_set_manually();
        });

        state.tz_list.append(&button);
    }
}

fn rebuild_timezones(state: &Rc<TimePageState>, zones: &[String]) {
    *state.all_timezones.borrow_mut() = zones.to_vec();
    apply_tz_filter(state);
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

    let clock_format_button = gtk::Button::with_label("Clock: 24-hour");
    clock_format_button.add_css_class("settings-option-row");
    content.append(&clock_format_button);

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

    let tz_filter_entry = gtk::Entry::new();
    tz_filter_entry.set_placeholder_text(Some("Type to filter, e.g. \u{201c}denver\u{201d} or \u{201c}europe\u{201d}\u{2026}"));
    tz_filter_entry.add_css_class("settings-entry");
    tz_section.append(&tz_filter_entry);

    let tz_list = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tz_section.append(&tz_list);

    content.append(&tz_section);

    let (osk_root, osk_first_key, osk_shift_button, osk_key_buttons) = build_osk_grid();
    osk_root.set_visible(false);
    let osk_char_buttons = osk::char_buttons(&osk_key_buttons);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    // Without this, GtkScrolledWindow reports its own minimum height as
    // its child's minimum height (a scrollbar only ever covers the gap
    // between available space and *natural* size, never below the
    // child's minimum) - so on a short screen the timezone list could
    // refuse to shrink at all, leaving no slack for
    // osk::set_overlay_visible() to work with either.
    scroller.set_min_content_height(0);
    root.append(&scroller);

    // `osk_root` is deliberately left unparented here - see
    // settings_network_ui.rs's identical `build_network_settings_page()`
    // for why settings_ui.rs's `build_settings_page()` adopts it into an
    // overlay of the whole settings page instead.
    let interface_settings = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
        .map(|_| gio::Settings::new("org.gnome.desktop.interface"));

    let gamepad_settings = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("com.ubuntu.Gamepad", true))
        .map(|_| gio::Settings::new("com.ubuntu.Gamepad"));

    let state = Rc::new(TimePageState {
        timedate,
        status_label,
        content: content.into(),
        current_label,
        ntp_button,
        clock_format_button,
        interface_settings,
        gamepad_settings,
        manual_box: manual_box.into(),
        date_entry,
        time_entry,
        set_button,
        change_tz_button,
        tz_section: tz_section.into(),
        tz_filter_entry,
        tz_list,
        all_timezones: RefCell::new(Vec::new()),
        osk_widget: osk_root,
        osk_first_key,
        osk_shift_button,
        osk_char_buttons,
        osk_shift_active: Cell::new(false),
        osk_local_entry: RefCell::new(None),
    });

    for (button, kind, ch) in osk_key_buttons {
        let state = state.clone();
        button.connect_clicked(move |_| press_osk_key(&state, kind, ch));
    }

    attach_osk_on_tap(&state, &state.date_entry.clone());
    attach_osk_on_tap(&state, &state.time_entry.clone());
    attach_osk_on_tap(&state, &state.tz_filter_entry.clone());

    {
        let ntp_button = state.ntp_button.clone();
        let state = state.clone();
        ntp_button.connect_clicked(move |_| {
            state.timedate.set_ntp(!state.timedate.ntp_enabled());

            // A manual choice (on or off) permanently opts out of the
            // startup auto-enable in main.rs's maybe_enable_ntp() - same
            // "don't silently override what the user picked" reasoning as
            // mark_timezone_set_manually() above.
            let _ = timedate_manager::mark_ntp_set_manually();
        });
    }

    {
        let clock_format_button = state.clock_format_button.clone();
        let state = state.clone();
        clock_format_button.connect_clicked(move |_| {
            if let Some(settings) = &state.gamepad_settings {
                let next = if twelve_hour_now(&state) { "24h" } else { "12h" };
                let _ = settings.set_string("clock-format", next);
            }
            refresh_clock_format_button(&state);
        });
    }

    {
        let tz_filter_entry = state.tz_filter_entry.clone();
        let state = state.clone();
        tz_filter_entry.connect_changed(move |_| apply_tz_filter(&state));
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
                    TimedateEvent::Changed => {
                        // g-properties-changed also fires when timedated's
                        // cache gets invalidated by the service going idle
                        // (see TimedateManagerClient::refresh()'s doc
                        // comment), not just on a real property change.
                        // Force a GetAll first so a stale/empty cache from
                        // that idle-exit doesn't get displayed as "Unknown
                        // timezone - network time off".
                        state.timedate.refresh();
                        refresh_state(&state);
                    }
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

    refresh_clock_format_button(&state);

    if state.timedate.is_available() {
        refresh_state(&state);
    } else {
        state.ntp_button.set_sensitive(false);
        state.set_button.set_sensitive(false);
        state.change_tz_button.set_sensitive(false);
    }

    // Re-fetch every time this page is shown again, same reasoning as the
    // Network page's re-scan on map: this page is built once and left
    // alive for the settings overlay's whole lifetime, so without this,
    // navigating away and back would just keep showing whatever
    // refresh_state() last saw - stale, and potentially flat-out wrong,
    // once systemd-timedated has gone idle in between (see
    // TimedateManagerClient::refresh()'s doc comment for why
    // cached_property() alone cannot be trusted after that).
    {
        let state = state.clone();
        root.connect_map(move |_| {
            if state.timedate.is_available() {
                state.timedate.refresh();
                refresh_state(&state);
            }
        });
    }

    let osk_handle = TimeOskHandle(state);
    (root.into(), osk_handle)
}

/// Parses "YYYY-MM-DD" and "HH:MM[:SS]" (seconds optional) into a local
/// datetime.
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
