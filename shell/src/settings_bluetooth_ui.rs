// Gamepad Shell - Settings: Bluetooth page (GTK widget)
//
// The Bluetooth settings page: pairing, connecting, and forgetting
// devices, driven through bluetooth_manager.rs.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::bluetooth_manager::BluetoothManagerClient;
use gp_shell::osk::{self, build_osk_grid};
use gp_shell::CHANNEL_POLL;

struct BluetoothPageState {
    bt: BluetoothManagerClient,
    status_label: gtk::Label,
    power_button: gtk::Button,
    filter_entry: gtk::Entry,
    device_list: gtk::Box,
    /// The last-seen device rows, unfiltered - `device_list`'s rows are
    /// rebuilt from this each time `filter_entry` changes, the same
    /// throwaway-and-rebuild approach as the Time/Network pages' filters.
    latest_rows: RefCell<Vec<(String, gio::DBusProxy)>>,

    osk_widget: gtk::Widget,
    osk_first_key: gtk::Widget,
    osk_shift_button: gtk::Button,
    osk_shift_active: Cell<bool>,
    osk_local_entry: RefCell<Option<gtk::Editable>>,
}

/// Handle for the shared settings gamepad router (settings_ui.rs) to drive
/// this page's embedded OSK - see settings_network_ui.rs's identical
/// `NetworkOskHandle` for the full reasoning. This page's OSK only ever
/// targets `filter_entry`, unlike Network/Time's multi-field pages, but
/// the shape is kept the same for the router to treat all three
/// uniformly.
#[derive(Clone)]
pub struct BluetoothOskHandle(Rc<BluetoothPageState>);

impl BluetoothOskHandle {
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

fn hide_osk(state: &Rc<BluetoothPageState>) {
    state.osk_widget.set_visible(false);
    set_osk_entry(state, None);
}

fn set_osk_entry(state: &Rc<BluetoothPageState>, entry: Option<gtk::Editable>) {
    *state.osk_local_entry.borrow_mut() = entry;
}

fn set_osk_shift(state: &Rc<BluetoothPageState>, active: bool) {
    state.osk_shift_active.set(active);
    if active {
        state.osk_shift_button.add_css_class("active");
    } else {
        state.osk_shift_button.remove_css_class("active");
    }
}

fn osk_backspace(state: &Rc<BluetoothPageState>) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let pos = entry.position();
    if pos > 0 {
        entry.delete_text(pos - 1, pos);
    }
}

fn osk_insert(state: &Rc<BluetoothPageState>, text: &str) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let mut pos = entry.position();
    entry.insert_text(text, &mut pos);
    entry.set_position(pos);
}

/// This page's OSK never has a vkbd of its own, same as
/// settings_network_ui.rs's.
fn press_osk_key(state: &Rc<BluetoothPageState>, kind: osk::KeyKind, ch: char) {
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

/// BlueZ's own Alias property already falls back to the address when a
/// device has not announced a friendly name, so this is never empty for
/// a real device.
fn device_label(device: &gio::DBusProxy) -> String {
    device.cached_property("Alias").and_then(|v| v.get::<String>()).unwrap_or_else(|| "Unknown device".to_string())
}

fn device_bool(device: &gio::DBusProxy, property: &str) -> bool {
    device.cached_property(property).and_then(|v| v.get::<bool>()).unwrap_or(false)
}

/// Connected-and-paired first, then paired, then everything discovery
/// turned up but nobody has paired yet - so the controller you actually
/// use stays at the top instead of scrolling off under whatever nearby
/// devices discovery happens to find.
fn device_rank(connected: bool, paired: bool) -> i32 {
    if connected {
        0
    } else if paired {
        1
    } else {
        2
    }
}

fn build_device_row(state: &Rc<BluetoothPageState>, path: &str, device: &gio::DBusProxy) -> gtk::Widget {
    let paired = device_bool(device, "Paired");
    let connected = device_bool(device, "Connected");
    let name = device_label(device);

    let wrapper = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let button = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);

    let label = gtk::Label::new(Some(&name));
    label.set_halign(gtk::Align::Start);
    label.set_hexpand(true);
    row.append(&label);

    let status = gtk::Label::new(Some(if connected { "Connected" } else if paired { "Paired" } else { "Available" }));
    status.add_css_class("settings-option-description");
    row.append(&status);

    button.set_child(Some(&row));
    button.add_css_class("settings-option-row");
    button.set_hexpand(true);
    if connected {
        button.add_css_class("current");
        button.set_tooltip_text(Some("Already connected"));
    } else if paired {
        button.set_tooltip_text(Some("Connect"));
    } else {
        button.set_tooltip_text(Some("Pair"));
    }

    let click_state = state.clone();
    let click_path = path.to_string();
    button.connect_clicked(move |_| {
        if paired {
            click_state.bt.connect_device(&click_path);
        } else {
            click_state.bt.pair(&click_path);
        }
    });

    wrapper.append(&button);

    // Forgetting used to only be reachable by tapping an already-connected
    // row, which meant a device stuck Paired but never able to reconnect
    // (e.g. a stale link key after being re-paired to a different host)
    // had no way to be cleared - tapping it just kept retrying the same
    // broken connection. A dedicated control fixes that: available for
    // any paired device, connected or not.
    if paired {
        let forget_button = gtk::Button::from_icon_name("user-trash-symbolic");
        forget_button.add_css_class("bt-forget-button");
        forget_button.set_valign(gtk::Align::Center);
        forget_button.set_tooltip_text(Some("Forget this device"));

        let forget_state = state.clone();
        let forget_path = path.to_string();
        forget_button.connect_clicked(move |_| forget_state.bt.forget(&forget_path));

        wrapper.append(&forget_button);
    }

    wrapper.into()
}

fn apply_bt_filter(state: &Rc<BluetoothPageState>) {
    while let Some(child) = state.device_list.first_child() {
        state.device_list.remove(&child);
    }

    let rows = state.latest_rows.borrow();
    if rows.is_empty() {
        let label = gtk::Label::new(Some("No devices found yet."));
        label.add_css_class("settings-status-label");
        state.device_list.append(&label);
        return;
    }

    let filter = state.filter_entry.text().to_lowercase();
    let matches: Vec<&(String, gio::DBusProxy)> =
        rows.iter().filter(|(_, device)| filter.is_empty() || device_label(device).to_lowercase().contains(&filter)).collect();

    if matches.is_empty() {
        let label = gtk::Label::new(Some("No devices match."));
        label.add_css_class("settings-status-label");
        state.device_list.append(&label);
        return;
    }

    for (path, device) in matches {
        state.device_list.append(&build_device_row(state, path, device));
    }
}

fn rebuild_devices(state: &Rc<BluetoothPageState>) {
    let Some(objects) = state.bt.objects() else { return };

    let mut rows: Vec<(String, gio::DBusProxy)> = objects
        .objects()
        .into_iter()
        .filter_map(|object| {
            let iface = gio::prelude::DBusObjectExt::interface(&object, "org.bluez.Device1")?;
            let proxy = iface.downcast::<gio::DBusProxy>().ok()?;
            Some((object.object_path().to_string(), proxy))
        })
        .collect();

    rows.sort_by(|(_, a), (_, b)| {
        let rank_a = device_rank(device_bool(a, "Connected"), device_bool(a, "Paired"));
        let rank_b = device_rank(device_bool(b, "Connected"), device_bool(b, "Paired"));
        rank_a.cmp(&rank_b).then_with(|| device_label(a).cmp(&device_label(b)))
    });

    *state.latest_rows.borrow_mut() = rows;
    apply_bt_filter(state);
}

/// Syncs status_label/power_button (and, once newly available, the device
/// list) to `bt.is_available()` - called once at construction and again
/// every time the page is shown (see build_bluetooth_settings_page()'s
/// `connect_map` hook), since `try_reconnect()` may have just turned
/// "unavailable" into available. See `BluetoothManagerClient`'s `objects`
/// field doc comment for why this can change after construction at all -
/// a real, observed-live startup race against the separate bluez snap
/// service, not something that fixes itself without a caller retrying.
fn refresh_availability(state: &Rc<BluetoothPageState>) {
    let available = state.bt.is_available();
    state.status_label.set_visible(!available);
    if !available {
        state.status_label.set_text("Bluetooth is not available.");
    }
    state.power_button.set_sensitive(available);
    if available {
        refresh_power_button(state);
        rebuild_devices(state);
    }
}

fn refresh_power_button(state: &Rc<BluetoothPageState>) {
    let powered = state.bt.powered();
    state.power_button.set_label(if powered { "Bluetooth: On" } else { "Bluetooth: Off" });
    if powered {
        state.power_button.add_css_class("current");
    } else {
        state.power_button.remove_css_class("current");
    }
}

pub fn build_bluetooth_settings_page() -> (gtk::Widget, BluetoothOskHandle) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("bluetooth-page");

    let (bt, events_rx) = BluetoothManagerClient::new();

    let status_label = gtk::Label::new(Some(""));
    status_label.add_css_class("settings-status-label");
    root.append(&status_label);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    let power_button = gtk::Button::with_label("Bluetooth");
    power_button.add_css_class("settings-option-row");
    content.append(&power_button);

    let filter_entry = gtk::Entry::new();
    filter_entry.set_placeholder_text(Some("Type to filter devices\u{2026}"));
    filter_entry.add_css_class("settings-entry");
    content.append(&filter_entry);

    let device_list = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&device_list);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    root.append(&scroller);

    let (osk_root, osk_first_key, osk_shift_button, osk_key_buttons) = build_osk_grid();
    osk_root.set_visible(false);
    root.append(&osk_root);

    let state = Rc::new(BluetoothPageState {
        bt,
        status_label,
        power_button,
        filter_entry,
        device_list,
        latest_rows: RefCell::new(Vec::new()),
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
        let power_button = state.power_button.clone();
        let state = state.clone();
        power_button.connect_clicked(move |_| state.bt.set_powered(!state.bt.powered()));
    }

    {
        let filter_entry = state.filter_entry.clone();
        let state = state.clone();
        filter_entry.connect_changed(move |_| apply_bt_filter(&state));
    }

    {
        let state = state.clone();
        glib::source::timeout_add_local(CHANNEL_POLL, move || {
            let mut changed = false;
            while let Ok(event) = events_rx.try_recv() {
                match event {
                    gp_shell::bluetooth_manager::BluetoothEvent::Changed => {
                        state.bt.update_adapter_path();
                        state.bt.check_autopair();
                        changed = true;
                    }
                    gp_shell::bluetooth_manager::BluetoothEvent::Error(message) => {
                        state.status_label.set_visible(true);
                        state.status_label.set_text(&message);
                    }
                    gp_shell::bluetooth_manager::BluetoothEvent::AutopairTimedOut => {
                        state.bt.stop_autopair_scan();
                    }
                }
            }
            if changed {
                refresh_power_button(&state);
                rebuild_devices(&state);
            }
            glib::ControlFlow::Continue
        });
    }

    // Discovery has its own bluetoothd-side timeout, so there is nothing
    // to stop when the page is left - and re-requesting it every time the
    // page is shown keeps the list fresh, the same reasoning as the
    // Display and Network pages' own re-query-on-map. try_reconnect()
    // first, same reasoning as refresh_availability()'s doc comment - if
    // bluez was not up yet the last time this ran, this is the retry.
    {
        let state = state.clone();
        root.connect_map(move |_| {
            state.bt.try_reconnect();
            refresh_availability(&state);
            if state.bt.powered() {
                state.bt.start_discovery();
            }
        });
    }

    refresh_availability(&state);

    let osk_handle = BluetoothOskHandle(state);
    (root.into(), osk_handle)
}
