// Ubuntu Handheld Shell - test probe for hh_shell::bluetooth_manager
// against a mock org.bluez
//
// Rust port of tests/dbus/hh-bluetooth-manager-probe.c. Prints the
// manager's state as key=value lines. An optional argument
// ("start-discovery" or "set-powered-off") also drives the matching
// action before re-printing the relevant property, pumping the main
// context briefly so the round trip (call -> mock -> PropertiesChanged ->
// GDBusObjectManagerClient's own proxy cache) has time to land - see
// tests/dbus/test_hh_bluetooth_manager_dbus.py.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, Instant};

use hh_shell::bluetooth_manager::BluetoothManagerClient;

fn print_bool(key: &str, value: bool) {
    println!("{key}={}", if value { "true" } else { "false" });
}

fn pump_for_a_moment() {
    let until = Instant::now() + Duration::from_millis(300);
    let context = glib::MainContext::default();
    while Instant::now() < until {
        context.iteration(false);
    }
}

fn main() {
    let (client, _events) = BluetoothManagerClient::new();

    // Object-tree sync happens on construction via
    // DBusObjectManagerClient::new_sync(), but the adapter itself may
    // need one more context iteration to settle its own initial property
    // cache.
    pump_for_a_moment();

    print_bool("available", client.is_available());
    print_bool("powered", client.powered());
    print_bool("discovering", client.discovering());

    match std::env::args().nth(1).as_deref() {
        Some("start-discovery") => {
            client.start_discovery();
            pump_for_a_moment();
            print_bool("discovering_after_start", client.discovering());
        }
        Some("set-powered-off") => {
            client.set_powered(false);
            pump_for_a_moment();
            print_bool("powered_after_set", client.powered());
        }
        _ => {}
    }
}
