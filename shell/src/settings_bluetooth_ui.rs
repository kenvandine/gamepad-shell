// Ubuntu Handheld Shell - Settings: Bluetooth page (GTK widget)
//
// Direct port of shell/hh-settings-bluetooth.c.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::rc::Rc;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use hh_shell::bluetooth_manager::BluetoothManagerClient;
use hh_shell::CHANNEL_POLL;

struct BluetoothPageState {
    bt: BluetoothManagerClient,
    status_label: gtk::Label,
    power_button: gtk::Button,
    device_list: gtk::Box,
}

/// Transfer of `nm_utils_ssid_to_utf8()`-style "always something to show"
/// behaviour: BlueZ's own Alias property already falls back to the
/// address when a device has not announced a friendly name, so this is
/// never empty for a real device - direct port of device_label().
fn device_label(device: &gio::DBusProxy) -> String {
    device.cached_property("Alias").and_then(|v| v.get::<String>()).unwrap_or_else(|| "Unknown device".to_string())
}

fn device_bool(device: &gio::DBusProxy, property: &str) -> bool {
    device.cached_property(property).and_then(|v| v.get::<bool>()).unwrap_or(false)
}

/// Connected-and-paired first, then paired, then everything discovery
/// turned up but nobody has paired yet - so the controller you actually
/// use stays at the top instead of scrolling off under whatever nearby
/// devices discovery happens to find. Direct port of device_rank().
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

/// Direct port of rebuild_devices().
fn rebuild_devices(state: &Rc<BluetoothPageState>) {
    while let Some(child) = state.device_list.first_child() {
        state.device_list.remove(&child);
    }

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

    if rows.is_empty() {
        let label = gtk::Label::new(Some("No devices found yet."));
        label.add_css_class("settings-status-label");
        state.device_list.append(&label);
        return;
    }

    for (path, device) in &rows {
        state.device_list.append(&build_device_row(state, path, device));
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

pub fn build_bluetooth_settings_page() -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("bluetooth-page");

    let (bt, events_rx) = BluetoothManagerClient::new();

    let status_label = gtk::Label::new(Some(""));
    status_label.add_css_class("settings-status-label");
    status_label.set_visible(!bt.is_available());
    if !bt.is_available() {
        status_label.set_text("Bluetooth is not available.");
    }
    root.append(&status_label);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    let power_button = gtk::Button::with_label("Bluetooth");
    power_button.add_css_class("settings-option-row");
    power_button.set_sensitive(bt.is_available());
    content.append(&power_button);

    let device_list = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&device_list);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    root.append(&scroller);

    let state = Rc::new(BluetoothPageState { bt, status_label, power_button, device_list });

    {
        let power_button = state.power_button.clone();
        let state = state.clone();
        power_button.connect_clicked(move |_| state.bt.set_powered(!state.bt.powered()));
    }

    {
        let state = state.clone();
        glib::source::timeout_add_local(CHANNEL_POLL, move || {
            let mut changed = false;
            while let Ok(event) = events_rx.try_recv() {
                match event {
                    hh_shell::bluetooth_manager::BluetoothEvent::Changed => {
                        state.bt.update_adapter_path();
                        state.bt.check_autopair();
                        changed = true;
                    }
                    hh_shell::bluetooth_manager::BluetoothEvent::Error(message) => {
                        state.status_label.set_visible(true);
                        state.status_label.set_text(&message);
                    }
                    hh_shell::bluetooth_manager::BluetoothEvent::AutopairTimedOut => {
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
    // Display and Network pages' own re-query-on-map.
    {
        let state = state.clone();
        root.connect_map(move |_| {
            if state.bt.powered() {
                state.bt.start_discovery();
            }
        });
    }

    if state.bt.is_available() {
        refresh_power_button(&state);
        rebuild_devices(&state);
    }

    root.into()
}
