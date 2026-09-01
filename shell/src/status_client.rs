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
use crate::status::{compute_battery_display, compute_network_display, BatteryDisplay, NetworkDisplay};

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

        let (mut nm, nm_rx) = NetworkManagerClient::new();
        let nm_snapshot = nm.refresh();

        let (bluetooth, bluetooth_rx) = BluetoothManagerClient::new();

        Self { upower, changed_rx, nm: RefCell::new(nm), nm_rx, nm_snapshot: RefCell::new(nm_snapshot), bluetooth, bluetooth_rx }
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
        changed
    }

    pub fn battery(&self) -> BatteryDisplay {
        let Some(upower) = &self.upower else { return compute_battery_display(None, None, None, None) };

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
