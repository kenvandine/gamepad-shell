// Ubuntu Handheld Shell - library crate
//
// Pure-logic modules land here first, each with unit tests mirroring the
// corresponding C GTest cases in tests/unit/*.c, so behavior is pinned
// before the surrounding GTK4 UI is built. See RUST-MIGRATION.md.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod app_catalog;
pub mod bluetooth_manager;
pub mod gamepad;
pub mod ipc;
pub mod native_gamepad;
pub mod network_info;
pub mod network_manager;
pub mod osk;
pub mod power;
pub mod settings_display;
pub mod status;
pub mod status_client;
pub mod system_info;
pub mod timedate_manager;
pub mod toplevels;
pub mod vkbd;
pub mod vpointer;

#[cfg(test)]
mod test_support;
