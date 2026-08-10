// Gamepad Shell - test probe for gp_shell::bluetooth_manager
// against a mock com.ubuntu.Gamepad.BtInput1 (btinputd's private API)
//
// Prints the manager's state as key=value lines. An optional argument
// ("start-discovery" or "set-powered-off") also drives the matching
// action before re-printing the relevant property, pumping the main
// context briefly so the round trip (call -> mock -> PropertiesChanged ->
// this proxy's own property cache) has time to land - see
// tests/dbus/test_gp_bluetooth_manager_dbus.py.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, Instant};

use gp_shell::bluetooth_manager::BluetoothManagerClient;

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

    // The proxy's initial property cache is populated synchronously by
    // DBusProxy::new_sync() itself, but give it one more context
    // iteration to settle just in case.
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
