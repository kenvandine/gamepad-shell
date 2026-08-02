// Ubuntu Handheld Shell - test probe for the Settings > Time page's D-Bus
// behavior against a mock org.freedesktop.timedate1
//
// Rust port of tests/dbus/hh-settings-time-probe.c. Unlike the C probe,
// this does not build the actual GTK widget (settings_time_ui.rs is
// intentionally bin-private, per this codebase's UI-code-stays-in-the-
// binary convention, and building it here would mean duplicating it into
// a second binary) - instead it drives hh_shell::timedate_manager
// directly and derives the same displayed text/sensitivity
// settings_time_ui.rs's refresh_state()/mark_timezone_selected() would,
// via the pure timedate_manager::current_text()/ntp_button_label()
// helpers those functions themselves call. Same observable contract
// (key=value lines), same tests/dbus/test_hh_settings_time_dbus.py.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, Instant};

use hh_shell::timedate_manager::{self, TimedateManagerClient};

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

fn print_state(client: &TimedateManagerClient) {
    let available = client.is_available();
    let ntp = client.ntp_enabled();

    print_bool("status_visible", !available);
    println!("current_text={}", timedate_manager::current_text(client.timezone().as_deref(), ntp, client.ntp_synchronized()));
    println!("ntp_button_label={}", timedate_manager::ntp_button_label(ntp));
    print_bool("ntp_button_current", ntp);
    print_bool("manual_box_visible", !ntp);
    print_bool("ntp_button_sensitive", available);
    print_bool("change_tz_sensitive", available);
}

fn main() {
    let (client, _events) = TimedateManagerClient::new();
    pump_for_a_moment();

    if std::env::args().nth(1).as_deref() == Some("click-ntp") {
        // Direct port of on_ntp_clicked(): SetNTP(!ntp_enabled).
        client.set_ntp(!client.ntp_enabled());
        pump_for_a_moment();
    }

    print_state(&client);
}
