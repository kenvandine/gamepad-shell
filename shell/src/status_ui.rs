// Gamepad Shell - status area widget (clock, battery, network, bluetooth)
//
// The status bar widget (clock, battery, network, bluetooth), backed by
// gp_shell::status_client::StatusClient (see that module's doc comment for
// why it owns a second, independent Bluetooth watcher rather than sharing
// Settings > Bluetooth's).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::status::{clock_text, twelve_hour_preference};
use gp_shell::status_client::StatusClient;
use gp_shell::volume_manager;

use crate::CHANNEL_POLL;

pub struct StatusWidgets {
    pub widget: gtk::Widget,
    network_icon: gtk::Image,
    /// Returned (not kept private like the other icons) so main.rs's
    /// build_top_bar() can parent the volume popover to it and wire
    /// gamepad routing the same way it already does for the power
    /// button - the popover itself is not built here, to keep every
    /// top-bar popover's construction and routing in one place.
    pub volume_button: gtk::Button,
    bluetooth_icon: gtk::Image,
    battery_box: gtk::Widget,
    battery_icon: gtk::Image,
    battery_label: gtk::Label,
    clock_label: gtk::Label,
    interface_settings: Option<gio::Settings>,
    gamepad_settings: Option<gio::Settings>,
}

fn make_icon(icon_name: &str) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(icon_name);
    // Matches the -gtk-icon-size of the circular top-bar buttons' emblems
    // (style.css) so the status icons and button emblems line up in size.
    icon.set_pixel_size(26);
    icon
}

fn update_clock(clock_label: &gtk::Label, interface_settings: Option<&gio::Settings>, gamepad_settings: Option<&gio::Settings>) {
    let twelve_hour = twelve_hour_preference(interface_settings, gamepad_settings);
    clock_label.set_text(&clock_text(chrono::Local::now(), twelve_hour));
}

/// Aligns to the top of the minute, then ticks once a minute, so the
/// display is never more than a second behind the real time.
fn start_clock(clock_label: gtk::Label, interface_settings: Option<gio::Settings>, gamepad_settings: Option<gio::Settings>) {
    use chrono::Timelike;

    update_clock(&clock_label, interface_settings.as_ref(), gamepad_settings.as_ref());

    if let Some(settings) = &gamepad_settings {
        let clock_label = clock_label.clone();
        let interface_settings = interface_settings.clone();
        settings.connect_changed(Some("clock-format"), move |settings, _| {
            update_clock(&clock_label, interface_settings.as_ref(), Some(settings));
        });
    }

    let seconds_to_next_minute = 60 - chrono::Local::now().second();
    glib::source::timeout_add_seconds_local_once(seconds_to_next_minute, move || {
        update_clock(&clock_label, interface_settings.as_ref(), gamepad_settings.as_ref());
        glib::source::timeout_add_seconds_local(60, move || {
            update_clock(&clock_label, interface_settings.as_ref(), gamepad_settings.as_ref());
            glib::ControlFlow::Continue
        });
    });
}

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

fn update_network(widgets: &StatusWidgets, client: &StatusClient) {
    if !client.network_available() {
        widgets.network_icon.set_visible(false);
        return;
    }

    widgets.network_icon.set_icon_name(Some(client.network().icon_name));
    widgets.network_icon.set_visible(true);
}

fn update_bluetooth(widgets: &StatusWidgets, client: &StatusClient) {
    widgets.bluetooth_icon.set_visible(client.bluetooth_connected());
}

/// Reflects the current level/mute state on the button's own icon - the
/// only other place this ever changes is build_top_bar()'s popover
/// button handlers, which call this again after every action rather
/// than duplicating the icon-selection logic. Hides the button entirely
/// if pactl can't reach a sink at all (no PipeWire session, the socket
/// this snap expects is not there, etc.) - same "hide instead of
/// showing a broken control" pattern as update_network()'s unavailable
/// case.
pub fn update_volume(volume_button: &gtk::Button) {
    let Some(state) = volume_manager::current() else {
        volume_button.set_visible(false);
        return;
    };
    volume_button.set_visible(true);
    volume_button.set_icon_name(volume_manager::icon_name(&state));
}

pub fn build_status_widget() -> StatusWidgets {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    root.add_css_class("status-area");

    let network_icon = make_icon("network-offline-symbolic");
    root.append(&network_icon);

    let volume_button = gtk::Button::from_icon_name("audio-volume-high-symbolic");
    volume_button.add_css_class("volume-button");
    volume_button.set_tooltip_text(Some("Volume"));
    volume_button.set_valign(gtk::Align::Center);
    root.append(&volume_button);
    update_volume(&volume_button);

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
    // minimal image where gsettings-desktop-schemas is absent - Ubuntu
    // Core, notably, which is exactly when gamepad_settings' own
    // clock-format below becomes the only way to ever get a 12-hour clock.
    let interface_settings = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
        .map(|_| gio::Settings::new("org.gnome.desktop.interface"));

    let gamepad_settings = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("com.ubuntu.Gamepad", true))
        .map(|_| gio::Settings::new("com.ubuntu.Gamepad"));

    StatusWidgets {
        widget: root.into(),
        network_icon,
        volume_button,
        bluetooth_icon,
        battery_box: battery_box.into(),
        battery_icon,
        battery_label,
        clock_label,
        interface_settings,
        gamepad_settings,
    }
}

/// Wires the widget to its live data sources. Split from
/// `build_status_widget()` because the caller needs the plain widget
/// available immediately (for top-bar layout) but the client's first
/// `poll()`-worthy read only makes sense once everything is in the
/// window tree.
///
/// `StatusClient::new()` itself is deferred to the next idle main-loop
/// tick rather than constructed here in-line: it opens a second,
/// independent `BluetoothManagerClient` (see status_client.rs), whose
/// `DBusObjectManagerClient::new_sync()` synchronously enumerates BlueZ's
/// whole object tree - real, observed latency, not a hypothetical one.
/// Called from build_top_bar(), itself called before any window in
/// main.rs's connect_activate has actually been composited, that cost
/// otherwise lands squarely on the gap between the compositor starting
/// and the shell's first visible frame. The clock has no D-Bus dependency
/// so it still starts immediately rather than waiting on the same tick.
pub fn start(widgets: StatusWidgets) {
    start_clock(widgets.clock_label.clone(), widgets.interface_settings.clone(), widgets.gamepad_settings.clone());

    glib::source::idle_add_local_once(move || {
        let client = StatusClient::new();

        // Deferred to this same idle tick as StatusClient::new() (a D-Bus
        // round trip too) for the reason given at this function's doc
        // comment - and re-drawn immediately rather than left for
        // start_clock()'s next scheduled tick (up to a minute away), so
        // the clock doesn't sit showing UTC-as-if-local until then. See
        // gp_shell::timedate_manager::sync_process_timezone()'s doc
        // comment for why this is needed at all.
        gp_shell::timedate_manager::sync_process_timezone();
        update_clock(&widgets.clock_label, widgets.interface_settings.as_ref(), widgets.gamepad_settings.as_ref());

        update_battery(&widgets, &client);
        update_network(&widgets, &client);
        update_bluetooth(&widgets, &client);

        glib::source::timeout_add_local(CHANNEL_POLL, move || {
            if client.poll() {
                update_battery(&widgets, &client);
                update_network(&widgets, &client);
                update_bluetooth(&widgets, &client);
            }
            glib::ControlFlow::Continue
        });
    });
}
