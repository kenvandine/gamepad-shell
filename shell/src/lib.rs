// Gamepad Shell - library crate
//
// Most modules here are pure logic and/or live D-Bus/Wayland-protocol
// clients, kept free of GTK widget-building so they stay testable without
// a display.
//
// The settings_*_ui modules are the exception: they build real GTK4
// widgets, but live here (rather than bin-private in
// shell/src/main.rs, alongside settings_ui.rs, their sidebar container)
// specifically so a second binary - tests/visual's harness - can build
// each settings page standalone for a screenshot without duplicating it.
// The osk module is here for the same reason: the harness's own "osk"
// page, and every settings page's embedded keyboard, both need it.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::Duration;

// Lets settings_*_ui.rs's `use gp_shell::foo` imports resolve whether
// they are compiled as part of this crate (their normal home) or as
// bin-private modules under shell/src/main.rs.
extern crate self as gp_shell;

pub mod app_catalog;
pub mod app_store;
pub mod aux_hid;
pub mod backlight_manager;
pub mod bluetooth_manager;
pub mod device_pin;
pub mod device_settings;
pub mod device_profile;
pub mod gamepad;
pub mod gamepad_settings;
pub mod geoip_manager;
pub mod i18n;
pub mod language;
pub mod ipc;
pub mod multi_app;
pub mod native_gamepad;
pub mod network_info;
pub mod network_manager;
pub mod oobe;
pub mod osk;
pub mod pin_pad_ui;
pub mod power;
pub mod profiles;
pub mod qr;
pub mod seeding_gate;
pub mod settings_about_ui;
pub mod settings_audio_ui;
pub mod settings_bluetooth_ui;
pub mod settings_display;
pub mod settings_display_ui;
pub mod settings_keyboard_ui;
pub mod settings_language_ui;
pub mod settings_network_ui;
pub mod settings_perf_ui;
pub mod settings_players_ui;
pub mod settings_security_ui;
pub mod settings_time_ui;
pub mod snapd_client;
pub mod status;
pub mod status_client;
pub mod style;
pub mod theme;
pub mod system_info;
pub mod tdp_manager;
pub mod timedate_manager;
pub mod toplevels;
pub mod vkbd;
pub mod volume_manager;
pub mod vpointer;

/// How often the GTK main loop drains a live client's background-thread
/// change-notification channel. Shared by main.rs and every settings_*_ui
/// module's own poll loop.
pub const CHANNEL_POLL: Duration = Duration::from_millis(16);

#[cfg(test)]
mod test_support;
