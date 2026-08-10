// Gamepad Shell - Bluetooth control (pairing, connecting, forgetting)
//
// A thin client of `gamepad-btinputd`'s private `com.ubuntu.Gamepad.BtInput1`
// D-Bus API (see btinputd/src/api.rs) rather than a direct `org.bluez`
// client - btinputd is now bluez's sole client (adapter power, the pairing
// agent, host-initiated reconnect *and* pairing/forgetting/discovery,
// including the hands-off auto-pair scan that used to live in this file),
// so two processes can no longer race bluez's own state machine, and
// auto-pair keeps working even if this shell process is not. Plain gio, the
// same style timedate_manager.rs/network_manager.rs use for their own
// system-bus proxies.
//
// Like those two, change notifications are forwarded through an
// `mpsc::SyncSender` rather than connected directly to a closure:
// DBusProxyExtManual's `g-properties-changed`/`g-signal` connections
// require `Send + Sync` closures that this codebase's `Rc`-based UI state
// cannot satisfy. See network_manager.rs's doc comment for the full
// reasoning - this is the same tradeoff.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::{Duration, Instant};

use gio::prelude::*;

const BTINPUT_BUS_NAME: &str = "com.ubuntu.Gamepad.BtInput";
const BTINPUT_PATH: &str = "/com/ubuntu/Gamepad/BtInput";
const BTINPUT_IFACE: &str = "com.ubuntu.Gamepad.BtInput1";

/// Mirrors `btinputd::api::DeviceInfo` - the entire cross-process contract
/// for "what does a device look like" now that this client no longer talks
/// to bluez's own `Device1` objects directly.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub path: String,
    pub alias: String,
    pub paired: bool,
    pub connected: bool,
    pub icon: String,
}

#[derive(Debug)]
pub enum BluetoothEvent {
    /// The device list changed (add/remove/property change), or
    /// Powered/Discovering changed - the handler is expected to just
    /// re-read current state rather than track a diff, same as every
    /// other live client in this codebase.
    Changed,
    /// A requested operation (pair, connect, forget, discovery) failed;
    /// carries a human-readable message for the page to show as feedback.
    Error(String),
}

/// Connects to btinputd's `com.ubuntu.Gamepad.BtInput1` object and wires
/// its property-change and custom-signal notifications to `events_tx` -
/// shared by `new()` and `try_reconnect()`, since both need to do exactly
/// this, just at different times.
fn connect_proxy(events_tx: &SyncSender<BluetoothEvent>) -> Option<gio::DBusProxy> {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .inspect_err(|error| tracing::debug!(%error, "no system bus"))
        .ok()?;

    let proxy = gio::DBusProxy::new_sync(
        &connection,
        gio::DBusProxyFlags::NONE,
        None,
        Some(BTINPUT_BUS_NAME),
        BTINPUT_PATH,
        BTINPUT_IFACE,
        gio::Cancellable::NONE,
    )
    .inspect_err(|error| tracing::debug!(%error, "no com.ubuntu.Gamepad.BtInput (btinputd not running?)"))
    .ok()?;

    let tx = events_tx.clone();
    proxy.connect_g_properties_changed(move |_, _, _| {
        let _ = tx.try_send(BluetoothEvent::Changed);
    });

    let tx = events_tx.clone();
    proxy.connect_g_signal(move |_, _, signal_name, parameters| match signal_name {
        "DeviceListChanged" => {
            let _ = tx.try_send(BluetoothEvent::Changed);
        }
        "Error" => {
            let message = parameters.child_value(0).get::<String>().unwrap_or_default();
            let _ = tx.try_send(BluetoothEvent::Error(message));
        }
        _ => {}
    });

    Some(proxy)
}

/// Live handle to btinputd's Bluetooth API. `is_available()` is `false`
/// (rather than this whole type being `Option`-wrapped) when either
/// btinputd itself is not reachable on the system bus, or it is reachable
/// but reports its own `Available` property (its view of whether bluez
/// itself is up) as false - the page shows either case the same way rather
/// than treating it as an error.
pub struct BluetoothManagerClient {
    /// `RefCell`, not a plain field: there is a real, observed-live
    /// startup race between this shell's own session and btinputd's own
    /// (a separate snap service) - if this client was constructed first,
    /// `proxy` is permanently `None` with nothing to ever populate it,
    /// leaving Settings > Bluetooth stuck on "Bluetooth is not available"
    /// for the rest of the session even after btinputd comes up moments
    /// later. `try_reconnect()` (called every time the Bluetooth page is
    /// shown, same as the Network/Time pages' own re-query-on-map) needs
    /// to be able to fill this in later.
    proxy: RefCell<Option<gio::DBusProxy>>,
    /// Rate-gates `try_reconnect()` (see that method) so a caller can poll
    /// it unconditionally and often - settings_bluetooth_ui.rs does, both
    /// on every page re-map and every `CHANNEL_POLL` tick, so a retry
    /// does not depend on the gamepad happening to navigate away and
    /// back - without this it would otherwise re-attempt the real
    /// (bus_get_sync + DBusProxy::new_sync) connection on every single
    /// tick for as long as btinputd stayed unavailable.
    last_reconnect_attempt: Cell<Option<Instant>>,
    events_tx: SyncSender<BluetoothEvent>,
}

/// How often `try_reconnect()` will actually retry the underlying D-Bus
/// connection once unavailable - frequent enough that a real gamepad
/// session (open Settings, glance at Bluetooth) is very unlikely to still
/// see a stale "not available" from a startup race, without hammering the
/// system bus indefinitely on a device that genuinely has no adapter.
const RECONNECT_RETRY_INTERVAL: Duration = Duration::from_secs(2);

impl BluetoothManagerClient {
    /// Connecting to the system bus and constructing the proxy are both
    /// done synchronously - see network_manager.rs's doc comment on why
    /// that is an acceptable tradeoff for a local system service.
    pub fn new() -> (Self, Receiver<BluetoothEvent>) {
        let (events_tx, events_rx) = sync_channel(64);

        let proxy = connect_proxy(&events_tx);

        (Self { proxy: RefCell::new(proxy), last_reconnect_attempt: Cell::new(None), events_tx }, events_rx)
    }

    fn available_property(&self) -> bool {
        self.proxy.borrow().as_ref().is_some_and(|proxy| {
            proxy.cached_property("Available").and_then(|v| v.get::<bool>()).unwrap_or(false)
        })
    }

    pub fn is_available(&self) -> bool {
        self.available_property()
    }

    /// If btinputd's API was not reachable at construction (or the last
    /// reconnect attempt), tries again - see the `proxy` field's doc
    /// comment for why this matters. A no-op once already connected:
    /// unlike bluez itself, btinputd is a plain always-running system
    /// daemon, not something that disappears and reappears, so there is
    /// nothing to re-check once the initial race has resolved one way or
    /// the other (its own `Available` property, not this connection,
    /// tracks bluez's own up/down state from here on). Safe to call
    /// unconditionally and often (see `last_reconnect_attempt`'s doc
    /// comment) - callers do not need to gate this on anything
    /// themselves.
    pub fn try_reconnect(&self) {
        if self.proxy.borrow().is_some() {
            return;
        }
        if self.last_reconnect_attempt.get().is_some_and(|last| last.elapsed() < RECONNECT_RETRY_INTERVAL) {
            return;
        }
        self.last_reconnect_attempt.set(Some(Instant::now()));
        *self.proxy.borrow_mut() = connect_proxy(&self.events_tx);
    }

    pub fn powered(&self) -> bool {
        self.proxy.borrow().as_ref().is_some_and(|proxy| proxy.cached_property("Powered").and_then(|v| v.get::<bool>()).unwrap_or(false))
    }

    pub fn set_powered(&self, powered: bool) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        let tx = self.events_tx.clone();
        proxy.call(
            "org.freedesktop.DBus.Properties.Set",
            Some(&(BTINPUT_IFACE, "Powered", powered.to_variant()).to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            move |result| {
                if let Err(error) = result {
                    let _ = tx.try_send(BluetoothEvent::Error(error.to_string()));
                }
            },
        );
    }

    pub fn discovering(&self) -> bool {
        self.proxy.borrow().as_ref().is_some_and(|proxy| proxy.cached_property("Discovering").and_then(|v| v.get::<bool>()).unwrap_or(false))
    }

    fn call(&self, method: &str, parameters: Option<&glib::Variant>) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        let tx = self.events_tx.clone();
        proxy.call(method, parameters, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, move |result| {
            if let Err(error) = result {
                let _ = tx.try_send(BluetoothEvent::Error(error.to_string()));
            }
        });
    }

    pub fn start_discovery(&self) {
        self.call("StartDiscovery", None);
    }

    /// Fire-and-forget: stopping discovery failing is not worth surfacing
    /// an error banner for (it usually just means discovery had already
    /// stopped on its own after bluetoothd's own timeout).
    pub fn stop_discovery(&self) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        proxy.call("StopDiscovery", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, |_| {});
    }

    /// Pairs, marks the device Trusted and connects it - all three steps
    /// now happen inside btinputd (see `api::pair_device()`), so this is
    /// just the one method call.
    pub fn pair(&self, device_path: &str) {
        let Ok(path) = glib::variant::ObjectPath::try_from(device_path) else { return };
        self.call("Pair", Some(&(path,).to_variant()));
    }

    pub fn connect_device(&self, device_path: &str) {
        let Ok(path) = glib::variant::ObjectPath::try_from(device_path) else { return };
        self.call("Connect", Some(&(path,).to_variant()));
    }

    /// Unpairs and removes the device from the adapter entirely.
    pub fn forget(&self, device_path: &str) {
        let Ok(path) = glib::variant::ObjectPath::try_from(device_path) else { return };
        self.call("Forget", Some(&(path,).to_variant()));
    }

    /// The current device list, fetched fresh from btinputd - pull-based,
    /// called once up front and again on every `BluetoothEvent::Changed`,
    /// same "re-read state, don't diff" idiom the rest of this codebase's
    /// live clients already use. A real (if small and local) D-Bus round
    /// trip, unlike the old `objects()`'s free/cached read - btinputd
    /// maintains the authoritative list itself now, this client keeps
    /// none of its own.
    pub fn list_devices(&self) -> Vec<DeviceInfo> {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return Vec::new() };
        let Ok(reply) = proxy.call_sync("ListDevices", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE) else {
            return Vec::new();
        };
        reply
            .child_value(0)
            .iter()
            .filter_map(|item| item.get::<(String, String, bool, bool, String)>())
            .map(|(path, alias, paired, connected, icon)| DeviceInfo { path, alias, paired, connected, icon })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not part of the normal suite (needs a real system bus +
    /// gamepad-btinputd running): a quick live sanity check, run manually
    /// with `cargo test --lib bluetooth_manager::tests::live_smoke_test --
    /// --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_smoke_test() {
        let (client, _rx) = BluetoothManagerClient::new();
        println!("available: {}", client.is_available());
        println!("powered: {}", client.powered());
        println!("discovering: {}", client.discovering());
        for device in client.list_devices() {
            println!("  device: {device:?}");
        }
    }
}
