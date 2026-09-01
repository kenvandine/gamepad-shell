// Gamepad Shell - status area live data (battery, network, bluetooth)
//
// A thin UPower proxy (the same lighter-weight "just read the device
// properties" style network_manager.rs uses), the full
// `NetworkManagerClient` (needed for per-device Wi-Fi/Ethernet state -
// see compute_network_display()'s doc comment for why the root object's
// PrimaryConnectionType alone is not enough), and a second, independent
// BluetoothManagerClient, deliberately not shared with Settings >
// Bluetooth's own instance.
//
// Unlike this codebase's other live clients, `poll()` drains every
// upstream channel (UPower property changes, NetworkManager device/AP
// changes, Bluetooth object-tree changes) internally rather than handing
// the caller a `Receiver` to drain itself - three sources feeding one
// "did anything change" boolean reads more simply as a single method
// than as three receivers the caller has to remember to drain every
// tick.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

use gio::prelude::*;

use crate::bluetooth_manager::{BluetoothEvent, BluetoothManagerClient};
use crate::network_manager::{DeviceState, NetworkManagerClient, NetworkSnapshot};
use crate::status::{
    compute_battery_display, compute_network_display, BatteryDisplay, NetworkDisplay,
    UPOWER_STATE_CHARGING, UPOWER_STATE_FULLY_CHARGED,
};

const UPOWER_BUS_NAME: &str = "org.freedesktop.UPower";
const UPOWER_IFACE: &str = "org.freedesktop.UPower.Device";
const UPOWER_DISPLAY_DEVICE_PATH: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
/// Fallback battery paths tried in order when DisplayDevice has no Percentage.
/// BAT0 is the most common; BAT1 appears on some Lenovo Legion devices and
/// dual-battery ThinkPads; CMB0 is used by several ASUS / MSI designs.
const UPOWER_BATTERY_PATHS: &[&str] = &[
    "/org/freedesktop/UPower/devices/battery_BAT0",
    "/org/freedesktop/UPower/devices/battery_BAT1",
    "/org/freedesktop/UPower/devices/battery_CMB0",
];
/// `Device.Type` == Battery, matching UPower's own enum value - used for
/// both the D-Bus and sysfs-fallback battery reads below.
const UPOWER_TYPE_BATTERY: u32 = 2;
/// Kernel `power_supply` class - read directly when nothing owns
/// `org.freedesktop.UPower` at all (see `sysfs_battery()`'s own doc
/// comment).
const SYSFS_POWER_SUPPLY_DIR: &str = "/sys/class/power_supply";

fn new_proxy_sync(connection: &gio::DBusConnection, bus_name: &str, path: &str, iface: &str) -> Option<gio::DBusProxy> {
    gio::DBusProxy::new_sync(
        connection,
        // DO_NOT_AUTO_START, not _AT_CONSTRUCTION: UPower/NetworkManager
        // are always-running system services here, so blocking activation
        // entirely (rather than just at construction) matches the C
        // version's flag and costs nothing - see connect_system_services().
        gio::DBusProxyFlags::DO_NOT_AUTO_START,
        None,
        Some(bus_name),
        path,
        iface,
        gio::Cancellable::NONE,
    )
    .inspect_err(|error| tracing::debug!(%error, bus_name, path, "cannot create D-Bus proxy"))
    .ok()
}

fn get_bool(proxy: &gio::DBusProxy, name: &str) -> Option<bool> {
    proxy.cached_property(name).and_then(|v| v.get::<bool>())
}

fn get_u32(proxy: &gio::DBusProxy, name: &str) -> Option<u32> {
    proxy.cached_property(name).and_then(|v| v.get::<u32>())
}

fn get_f64(proxy: &gio::DBusProxy, name: &str) -> Option<f64> {
    proxy.cached_property(name).and_then(|v| v.get::<f64>())
}

pub struct StatusClient {
    upower: Option<gio::DBusProxy>,
    /// Populated only when `upower` is `None` (org.freedesktop.UPower has
    /// no owner at all) - see `sysfs_battery()`'s own doc comment. Cached
    /// rather than re-read inline in `battery()` so `poll()` can diff
    /// against the previous read to decide whether to signal a change,
    /// matching every other source this client tracks.
    sysfs_battery_cache: RefCell<Option<(bool, u32, f64, u32)>>,
    changed_rx: Receiver<()>,
    nm: RefCell<NetworkManagerClient>,
    nm_rx: Receiver<()>,
    /// Re-populated only when `nm_rx` actually fires (see `poll()`), not
    /// on every call - `NetworkManagerClient::refresh()` re-enumerates
    /// every device and access point, real D-Bus work worth skipping on
    /// battery/bluetooth-only ticks.
    nm_snapshot: RefCell<NetworkSnapshot>,
    bluetooth: BluetoothManagerClient,
    bluetooth_rx: Receiver<BluetoothEvent>,
}

impl StatusClient {
    pub fn new() -> Self {
        let (changed_tx, changed_rx) = sync_channel::<()>(64);

        let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
            .inspect_err(|error| tracing::debug!(%error, "cannot reach the system bus"))
            .ok();

        let upower = connection.as_ref().and_then(|connection| find_upower_device(connection));
        watch(&upower, &changed_tx);

        // No org.freedesktop.UPower owner at all (confirmed on real MSI
        // Claw hardware running an Ubuntu Core-based image, which does not
        // ship upower.service) - seed the sysfs fallback cache up front so
        // the very first `battery()` call already has a reading, not just
        // ones after the next `poll()`.
        let sysfs_battery_cache = RefCell::new(if upower.is_none() { sysfs_battery() } else { None });

        let (mut nm, nm_rx) = NetworkManagerClient::new();
        let nm_snapshot = nm.refresh();

        let (bluetooth, bluetooth_rx) = BluetoothManagerClient::new();

        Self {
            upower,
            sysfs_battery_cache,
            changed_rx,
            nm: RefCell::new(nm),
            nm_rx,
            nm_snapshot: RefCell::new(nm_snapshot),
            bluetooth,
            bluetooth_rx,
        }
    }

    /// Drains every pending change notification; `true` means the caller
    /// should re-read `battery()`/`network()`/`bluetooth_connected()`,
    /// matching every other live client in this codebase's "just re-read
    /// current state" idiom.
    pub fn poll(&self) -> bool {
        let mut changed = false;
        while self.changed_rx.try_recv().is_ok() {
            changed = true;
        }
        let mut nm_changed = false;
        while self.nm_rx.try_recv().is_ok() {
            nm_changed = true;
        }
        if nm_changed {
            *self.nm_snapshot.borrow_mut() = self.nm.borrow_mut().refresh();
            changed = true;
        }
        while self.bluetooth_rx.try_recv().is_ok() {
            changed = true;
        }
        // The sysfs fallback has no change-notification signal of its own
        // (unlike UPower's PropertiesChanged) - re-read and diff against
        // the last known value instead, same "just re-read current state"
        // idiom as everything else here.
        if self.upower.is_none() {
            let fresh = sysfs_battery();
            if fresh != *self.sysfs_battery_cache.borrow() {
                *self.sysfs_battery_cache.borrow_mut() = fresh;
                changed = true;
            }
        }
        changed
    }

    pub fn battery(&self) -> BatteryDisplay {
        let Some(upower) = &self.upower else {
            let cached = self.sysfs_battery_cache.borrow();
            let Some((present, device_type, percentage, state)) = *cached else {
                return compute_battery_display(None, None, None, None);
            };
            return compute_battery_display(Some(present), Some(device_type), Some(percentage), Some(state));
        };

        compute_battery_display(get_bool(upower, "IsPresent"), get_u32(upower, "Type"), get_f64(upower, "Percentage"), get_u32(upower, "State"))
    }

    pub fn network_available(&self) -> bool {
        self.nm.borrow().is_available()
    }

    pub fn network(&self) -> NetworkDisplay {
        let snapshot = self.nm_snapshot.borrow();
        let wifi_connected = snapshot.wifi_state == Some(DeviceState::Activated);
        let ethernet_connected = snapshot.ethernet_state == Some(DeviceState::Activated);
        compute_network_display(wifi_connected, snapshot.wifi_strength, ethernet_connected)
    }

    pub fn bluetooth_connected(&self) -> bool {
        self.bluetooth.list_devices().iter().any(|device| device.connected)
    }
}

/// One-shot battery reading for callers that don't want a live
/// `StatusClient` of their own - the QAM's System tab
/// (qam_ui.rs's refresh_system()), which only ever re-reads on open, not
/// continuously (see on_show()'s own doc comment there). Builds and
/// drops its own UPower connection/proxy per call rather than caching
/// one like `StatusClient` does - acceptable on an open-triggered
/// cadence, unlike battery_discharge_watts() above which is deliberately
/// D-Bus-free because the HUD polls it every 500ms.
pub fn battery_snapshot() -> BatteryDisplay {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok();
    let upower = connection.as_ref().and_then(find_upower_device);

    if let Some(upower) = &upower {
        return compute_battery_display(get_bool(upower, "IsPresent"), get_u32(upower, "Type"), get_f64(upower, "Percentage"), get_u32(upower, "State"));
    }

    match sysfs_battery() {
        Some((present, device_type, percentage, state)) => {
            compute_battery_display(Some(present), Some(device_type), Some(percentage), Some(state))
        }
        None => compute_battery_display(None, None, None, None),
    }
}

fn watch(proxy: &Option<gio::DBusProxy>, changed_tx: &SyncSender<()>) {
    let Some(proxy) = proxy else { return };
    let tx = changed_tx.clone();
    proxy.connect_g_properties_changed(move |_, _, _| {
        let _ = tx.try_send(());
    });
}

/// DisplayDevice is the aggregate UPower publishes for exactly this "one
/// battery icon" use case, but some systems do not populate its
/// Percentage - fall back to the first real battery device that reports a
/// Percentage when that happens.  Multiple paths are tried in order so
/// that handheld devices that register their battery under BAT1 or CMB0
/// (rather than the most common BAT0) are still found.
fn find_upower_device(connection: &gio::DBusConnection) -> Option<gio::DBusProxy> {
    if let Some(proxy) = new_proxy_sync(connection, UPOWER_BUS_NAME, UPOWER_DISPLAY_DEVICE_PATH, UPOWER_IFACE) {
        if proxy.cached_property("Percentage").is_some() {
            return Some(proxy);
        }
    }

    for path in UPOWER_BATTERY_PATHS {
        if let Some(proxy) = new_proxy_sync(connection, UPOWER_BUS_NAME, path, UPOWER_IFACE) {
            if proxy.cached_property("Percentage").is_some() {
                return Some(proxy);
            }
        }
    }

    None
}

/// Reads the kernel's own `power_supply` class directly, entirely
/// bypassing D-Bus - used when `find_upower_device()` above comes back
/// empty, i.e. nothing owns `org.freedesktop.UPower` at all. Confirmed on
/// real MSI Claw hardware: its Ubuntu Core-based image has no
/// `upower.service` (no deb-packaged system services on Core), so the
/// shell's top bar showed no battery indicator whatsoever even though
/// `/sys/class/power_supply/BAT1` reports capacity/status just fine.
/// Returns `(present, device_type, percentage, state)` in the same shape
/// `compute_battery_display()` already expects from the D-Bus path, so
/// both feed the exact same decision logic.
fn sysfs_battery() -> Option<(bool, u32, f64, u32)> {
    let entries = std::fs::read_dir(SYSFS_POWER_SUPPLY_DIR).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let read = |leaf: &str| -> Option<String> {
            std::fs::read_to_string(path.join(leaf)).ok().map(|s| s.trim().to_string())
        };

        if read("type").as_deref() != Some("Battery") {
            continue;
        }
        let Some(capacity) = read("capacity").and_then(|s| s.parse::<f64>().ok()) else {
            continue;
        };

        let present = read("present").map(|s| s == "1").unwrap_or(true);
        let state = parse_power_supply_status(read("status").as_deref());
        return Some((present, UPOWER_TYPE_BATTERY, capacity, state));
    }
    None
}

/// Instantaneous battery power draw in Watts, read straight from the
/// kernel's `power_supply` sysfs class - deliberately not routed through
/// UPower like `battery()` above. The OSD HUD's Detailed tier (see
/// hud.rs) polls this every 500ms while visible, and standing up a
/// second D-Bus proxy just for one property on that cadence is not
/// worth it when the kernel ABI itself is already what UPower reads
/// from underneath. `power_now` (µW) is used when the platform exposes
/// it directly; falls back to `current_now` (µA) * `voltage_now` (µV)
/// for batteries that only expose that pair - confirmed true of this
/// Claw's own BAT1 via a real `ssh` session (no `power_now` file, but
/// `current_now`/`voltage_now` both present and sane: ~0.68A * ~12.1V
/// while idle-discharging). `None` while charging/full/unknown, or on
/// any platform exposing neither.
pub fn battery_discharge_watts() -> Option<f64> {
    let entries = std::fs::read_dir(SYSFS_POWER_SUPPLY_DIR).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let read = |leaf: &str| -> Option<String> {
            std::fs::read_to_string(path.join(leaf)).ok().map(|s| s.trim().to_string())
        };
        if read("type").as_deref() != Some("Battery") {
            continue;
        }
        return parse_battery_discharge_watts(
            read("status").as_deref(),
            read("power_now").as_deref(),
            read("current_now").as_deref(),
            read("voltage_now").as_deref(),
        );
    }
    None
}

fn parse_battery_discharge_watts(status: Option<&str>, power_now: Option<&str>, current_now: Option<&str>, voltage_now: Option<&str>) -> Option<f64> {
    if status != Some("Discharging") {
        return None;
    }
    if let Some(power_now) = power_now.and_then(|s| s.parse::<f64>().ok()) {
        return Some(power_now / 1_000_000.0);
    }
    let current = current_now?.parse::<f64>().ok()?;
    let voltage = voltage_now?.parse::<f64>().ok()?;
    Some((current * voltage) / 1_000_000_000_000.0)
}

/// Maps the kernel `power_supply` class's plain-text `status` attribute
/// (`Charging`/`Discharging`/`Full`/`Not charging`/`Unknown`) onto
/// UPower's own `Device.State` codes, so `compute_battery_display()` -
/// which only ever compares against `UPOWER_STATE_CHARGING`/
/// `UPOWER_STATE_FULLY_CHARGED` - treats a sysfs-sourced reading exactly
/// like a real UPower one. The exact numeric value used for
/// "Discharging"/"Not charging"/unknown does not matter to that function,
/// only that it is neither of the two charging-related codes.
fn parse_power_supply_status(status: Option<&str>) -> u32 {
    match status {
        Some("Charging") => UPOWER_STATE_CHARGING,
        Some("Full") => UPOWER_STATE_FULLY_CHARGED,
        Some("Discharging") => 2,
        Some("Not charging") => 3,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_charging_and_full_to_upower_codes() {
        assert_eq!(parse_power_supply_status(Some("Charging")), UPOWER_STATE_CHARGING);
        assert_eq!(parse_power_supply_status(Some("Full")), UPOWER_STATE_FULLY_CHARGED);
    }

    #[test]
    fn discharging_and_unknown_are_neither_charging_code() {
        for status in [Some("Discharging"), Some("Not charging"), Some("Unknown"), None] {
            let state = parse_power_supply_status(status);
            assert_ne!(state, UPOWER_STATE_CHARGING);
            assert_ne!(state, UPOWER_STATE_FULLY_CHARGED);
        }
    }

    #[test]
    fn discharge_watts_prefers_power_now_when_present() {
        assert_eq!(parse_battery_discharge_watts(Some("Discharging"), Some("8500000"), None, None), Some(8.5));
    }

    #[test]
    fn discharge_watts_falls_back_to_current_times_voltage() {
        // Real values read from this Claw's own BAT1, which has no power_now.
        let watts = parse_battery_discharge_watts(Some("Discharging"), None, Some("678000"), Some("12133000")).unwrap();
        assert!((watts - 8.226).abs() < 0.001, "watts = {watts}");
    }

    #[test]
    fn discharge_watts_none_while_charging_or_missing_fields() {
        assert_eq!(parse_battery_discharge_watts(Some("Charging"), Some("8500000"), None, None), None);
        assert_eq!(parse_battery_discharge_watts(Some("Discharging"), None, None, None), None);
        assert_eq!(parse_battery_discharge_watts(Some("Discharging"), None, Some("678000"), None), None);
    }
}
