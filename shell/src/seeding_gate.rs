// Gamepad Shell - snapd first-boot seeding check
//
// Ubuntu Core's graphical session is not ordered after
// `snapd.seeded.service` - see PLAN.md's `gamepad-install-snaps.service`
// entry for the same gap on the systemd side, worked around there by
// giving that unit its own `After=`/`Wants=snapd.seeded.service`. This
// shell has no such ordering (it starts as a login-session app, not a
// oneshot unit sequenced against seeding), so on a slow first boot it can
// - and reliably does, confirmed on real hardware - start minutes before
// snapd has even connected the Bluetooth/network snaps' interfaces,
// showing "Bluetooth not available" and "Wired Network: Connecting..."
// for a state that is still installing, not broken. main.rs's
// wait_for_seeding_then_activate() polls this to hold the real UI behind
// a "Setting up your device..." window until seeding finishes.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;

const SYSTEMD_BUS_NAME: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const SYSTEMD_MANAGER_IFACE: &str = "org.freedesktop.systemd1.Manager";
const SYSTEMD_UNIT_IFACE: &str = "org.freedesktop.systemd1.Unit";
const SEEDED_UNIT: &str = "snapd.seeded.service";

/// True once `snapd.seeded.service` - the same condition the `snap wait
/// system seed.loaded` CLI command blocks on - has reached ActiveState
/// "active". Queried directly over the system bus instead of shelling
/// out to that command, which requires root and this shell only ever
/// runs as a regular user session (confirmed live: `snap wait` as the
/// unprivileged session user fails with "access denied", while
/// `systemctl is-active snapd.seeded.service` and the equivalent D-Bus
/// call both work unprivileged).
///
/// Fails open (returns `true`) on any D-Bus error - systemd unreachable,
/// or `GetUnit` coming back empty because no such unit exists (e.g. a
/// non-Core dev environment) - so a machine this check cannot make sense
/// of is never stuck behind a gate that can never clear.
pub fn is_snapd_seeded(connection: &gio::DBusConnection) -> bool {
    let Ok(reply) = connection.call_sync(
        Some(SYSTEMD_BUS_NAME),
        SYSTEMD_PATH,
        SYSTEMD_MANAGER_IFACE,
        "GetUnit",
        Some(&(SEEDED_UNIT,).to_variant()),
        Some(glib::VariantTy::new("(o)").expect("valid signature")),
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    ) else {
        return true;
    };
    let Some(unit_path) = reply.child_value(0).get::<String>() else {
        return true;
    };

    let Ok(reply) = connection.call_sync(
        Some(SYSTEMD_BUS_NAME),
        &unit_path,
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&(SYSTEMD_UNIT_IFACE, "ActiveState").to_variant()),
        Some(glib::VariantTy::new("(v)").expect("valid signature")),
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    ) else {
        return true;
    };

    let active_state = reply.child_value(0).as_variant().and_then(|value| value.get::<String>());
    active_state.as_deref() == Some("active")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not part of the normal suite (needs a real system bus + systemd):
    /// a quick live sanity check, run manually with `cargo test --lib
    /// seeding_gate::tests::live_smoke_test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_smoke_test() {
        let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).unwrap();
        println!("is_snapd_seeded: {}", is_snapd_seeded(&connection));
    }
}
