// Ubuntu Handheld Shell - status area widget (clock, battery, network, bluetooth)
//
// Direct port of shell/hh-status.c's GTK4 widget, backed by
// hh_shell::status_client::StatusClient (see that module's doc comment for
// why it owns a second, independent Bluetooth watcher rather than sharing
// Settings > Bluetooth's).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gtk4 as gtk;
use gtk::prelude::*;

use hh_shell::status::clock_text;
use hh_shell::status_client::StatusClient;

use crate::CHANNEL_POLL;

pub struct StatusWidgets {
    pub widget: gtk::Widget,
    network_icon: gtk::Image,
    bluetooth_icon: gtk::Image,
    battery_box: gtk::Widget,
    battery_icon: gtk::Image,
    battery_label: gtk::Label,
    clock_label: gtk::Label,
    interface_settings: Option<gio::Settings>,
}

fn make_icon(icon_name: &str) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(20);
    icon
}

/// Direct port of update_clock().
fn update_clock(clock_label: &gtk::Label, interface_settings: Option<&gio::Settings>) {
    let twelve_hour = interface_settings.is_some_and(|settings| settings.string("clock-format") == "12h");

    clock_label.set_text(&clock_text(chrono::Local::now(), twelve_hour));
}

/// Direct port of start_clock(): aligns to the top of the minute, then
/// ticks once a minute, so the display is never more than a second
/// behind the real time.
fn start_clock(clock_label: gtk::Label, interface_settings: Option<gio::Settings>) {
    use chrono::Timelike;

    update_clock(&clock_label, interface_settings.as_ref());

    let seconds_to_next_minute = 60 - chrono::Local::now().second();
    glib::source::timeout_add_seconds_local_once(seconds_to_next_minute, move || {
        update_clock(&clock_label, interface_settings.as_ref());
        glib::source::timeout_add_seconds_local(60, move || {
            update_clock(&clock_label, interface_settings.as_ref());
            glib::ControlFlow::Continue
        });
    });
}

/// Direct port of update_battery().
fn update_battery(widgets: &StatusWidgets, client: &StatusClient) {
    let display = client.battery();

    widgets.battery_box.set_visible(display.visible);
    if !display.visible {
        return;
    }

    widgets.battery_label.set_text(&format!("{:.0}%", display.level));
    widgets.battery_icon.set_icon_name(Some(display.icon_name));

    if display.critical {
        widgets.battery_box.add_css_class("critical");
    } else {
        widgets.battery_box.remove_css_class("critical");
    }
}

/// Direct port of update_network().
fn update_network(widgets: &StatusWidgets, client: &StatusClient) {
    if !client.network_available() {
        widgets.network_icon.set_visible(false);
        return;
    }

    widgets.network_icon.set_icon_name(Some(client.network().icon_name));
    widgets.network_icon.set_visible(true);
}

/// Direct port of update_bluetooth().
fn update_bluetooth(widgets: &StatusWidgets, client: &StatusClient) {
    widgets.bluetooth_icon.set_visible(client.bluetooth_connected());
}

/// Direct port of hh_status_new()/hh_status_init().
pub fn build_status_widget() -> StatusWidgets {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    root.add_css_class("status-area");

    let network_icon = make_icon("network-offline-symbolic");
    root.append(&network_icon);

    // Hidden by default - shown only once a Bluetooth device is actually
    // Connected (see update_bluetooth()), not just powered/paired, so it
    // reads as "a controller is connected right now" rather than
    // "Bluetooth is on".
    let bluetooth_icon = make_icon("bluetooth-active-symbolic");
    bluetooth_icon.set_visible(false);
    root.append(&bluetooth_icon);

    let battery_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    battery_box.add_css_class("battery");
    let battery_icon = make_icon("battery-full-symbolic");
    let battery_label = gtk::Label::new(Some(""));
    battery_box.append(&battery_icon);
    battery_box.append(&battery_label);
    root.append(&battery_box);

    let clock_label = gtk::Label::new(Some(""));
    clock_label.add_css_class("clock");
    root.append(&clock_label);

    // Present on any Ubuntu install, but the shell must still start on a
    // minimal image where gsettings-desktop-schemas is absent.
    let interface_settings = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
        .map(|_| gio::Settings::new("org.gnome.desktop.interface"));

    StatusWidgets {
        widget: root.into(),
        network_icon,
        bluetooth_icon,
        battery_box: battery_box.into(),
        battery_icon,
        battery_label,
        clock_label,
        interface_settings,
    }
}

/// Wires the widget to its live data sources. Split from
/// `build_status_widget()` because the caller needs the plain widget
/// available immediately (for top-bar layout) but the client's first
/// `poll()`-worthy read only makes sense once everything is in the
/// window tree - matches the C constructor's own ordering
/// (`start_clock()`/`connect_system_services()` run at the end of
/// `hh_status_init()`).
pub fn start(widgets: StatusWidgets) {
    let client = StatusClient::new();

    update_battery(&widgets, &client);
    update_network(&widgets, &client);
    update_bluetooth(&widgets, &client);
    start_clock(widgets.clock_label.clone(), widgets.interface_settings.clone());

    glib::source::timeout_add_local(CHANNEL_POLL, move || {
        if client.poll() {
            update_battery(&widgets, &client);
            update_network(&widgets, &client);
            update_bluetooth(&widgets, &client);
        }
        glib::ControlFlow::Continue
    });
}
