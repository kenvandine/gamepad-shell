// Ubuntu Handheld Shell - library crate
//
// Most modules here are pure logic and/or live D-Bus/Wayland-protocol
// clients, kept free of GTK widget-building so they stay testable without
// a display - each with `#[test]`s mirroring the C GTest cases the module
// it replaced used to have (see git history for the corresponding
// tests/unit/*.c, now deleted).
//
// The settings_*_ui modules are the exception: they build real GTK4
// widgets, but live here (rather than bin-private in
// shell/src/main.rs, alongside settings_ui.rs, their sidebar container)
// specifically so a second binary - tests/visual's harness - can build
// each settings page standalone for a screenshot without duplicating it.
// osk::build_osk_grid()/build_osk_row() are here for the same reason: the
// harness's own "osk" page, and every settings page's embedded OSK, both
// need it.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::Duration;

// Lets settings_*_ui.rs's `use hh_shell::foo` imports resolve whether
// they are compiled as part of this crate (their normal home) or, before
// this move, as bin-private modules under shell/src/main.rs that already
// reached back into this same lib crate by its external name - keeping
// that style uniform meant not having to rewrite every such import to
// `crate::` when the modules moved.
extern crate self as hh_shell;

pub mod app_catalog;
pub mod bluetooth_manager;
pub mod gamepad;
pub mod ipc;
pub mod native_gamepad;
pub mod network_info;
pub mod network_manager;
pub mod osk;
pub mod power;
pub mod settings_about_ui;
pub mod settings_bluetooth_ui;
pub mod settings_display;
pub mod settings_display_ui;
pub mod settings_network_ui;
pub mod settings_perf_ui;
pub mod settings_time_ui;
pub mod status;
pub mod status_client;
pub mod system_info;
pub mod timedate_manager;
pub mod toplevels;
pub mod vkbd;
pub mod vpointer;

/// How often the GTK main loop drains a live client's background-thread
/// change-notification channel. Shared by main.rs and every settings_*_ui
/// module's own poll loop.
pub const CHANNEL_POLL: Duration = Duration::from_millis(16);

#[cfg(test)]
mod test_support;
