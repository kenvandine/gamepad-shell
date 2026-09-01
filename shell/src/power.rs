// Gamepad Shell - system power control (reboot, power off)
//
// Fire-and-forget: an `org.freedesktop.login1.Manager` call over the
// system bus, falling back to a `systemctl` subprocess only if the bus
// itself is unreachable. Shared by the top bar's power popover and
// settings_display_ui.rs's "Apply Settings" reboot.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;

fn call_login1(method: &str, fallback_command: &str) {
    match gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
        Ok(connection) => {
            let method_owned = method.to_string();
            connection.call(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                method,
                Some(&(true,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                move |result| {
                    if let Err(error) = result {
                        tracing::warn!(%error, method = method_owned, "logind request failed");
                    }
                },
            );
        }
        Err(error) => {
            tracing::debug!(%error, fallback_command, "system bus unreachable, falling back to systemctl");
            let mut parts = fallback_command.split_whitespace();
            let Some(program) = parts.next() else { return };
            if let Err(error) = std::process::Command::new(program).args(parts).spawn() {
                tracing::warn!(%error, fallback_command, "systemctl fallback failed");
            }
        }
    }
}

pub fn reboot() {
    call_login1("Reboot", "systemctl reboot");
}

pub fn poweroff() {
    call_login1("PowerOff", "systemctl poweroff");
}

/// Suspends to RAM. Same `shutdown` snap plug as reboot/poweroff above
/// already covers logind's `Suspend` method too (checked snapd's own
/// `shutdown` interface source: its AppArmor rule lists Suspend alongside
/// Reboot/PowerOff/Halt on the same `org.freedesktop.login1.Manager`
/// path) - no snapcraft.yaml change needed.
pub fn suspend() {
    call_login1("Suspend", "systemctl suspend");
}
