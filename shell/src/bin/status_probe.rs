// Ubuntu Handheld Shell - test probe for hh_shell::status_client against a
// mock D-Bus
//
// Rust port of tests/dbus/hh-status-probe.c. Constructs a real
// StatusClient (the same live UPower/NetworkManager client status_ui.rs
// builds the status bar widget on top of) against whatever UPower/
// NetworkManager mock is on the system bus this process sees
// (DBUS_SYSTEM_BUS_ADDRESS, set by the Python dbusmock driver in
// tests/dbus/test_hh_status_dbus.py), then prints the resulting state as
// simple key=value lines for the driver to assert on. No GTK/display
// needed - status_client.rs is a pure D-Bus client, unlike the widget the
// C probe had to build to reach the same properties.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, Instant};

use hh_shell::status_client::StatusClient;

fn print_bool(key: &str, value: bool) {
    println!("{key}={}", if value { "true" } else { "false" });
}

/// Matches the C probe's pump_for_a_moment(): gives the proxies' initial
/// property cache a moment to settle.
fn pump_for_a_moment() {
    let until = Instant::now() + Duration::from_millis(300);
    let context = glib::MainContext::default();
    while Instant::now() < until {
        context.iteration(false);
    }
}

fn main() {
    let client = StatusClient::new();
    pump_for_a_moment();

    print_bool("network_visible", client.network_available());
    println!("network_icon_name={}", client.network().icon_name);

    let battery = client.battery();
    print_bool("battery_visible", battery.visible);
    if battery.visible {
        println!("battery_icon_name={}", battery.icon_name);
        // Matches status_ui.rs's update_battery(): format!("{:.0}%", level).
        println!("battery_text={:.0}%", battery.level);
        print_bool("battery_critical", battery.critical);
    }
}
