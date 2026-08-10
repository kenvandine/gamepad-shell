// Gamepad Shell - Bluetooth control (pairing, connecting, forgetting)
//
// Talks to `bluetoothd` over its `org.bluez` D-Bus API with a
// `gio::DBusObjectManagerClient` - there is no client library for
// Bluetooth the way libnm exists for NetworkManager (and see
// network_manager.rs for why that one was not used anyway), so this is
// plain gio, the same style status_client.rs uses for its simpler
// system-bus proxies.
//
// A thin client only: powering the radio on, making it connectable, and
// registering the system's Bluetooth pairing agent are all owned by the
// standalone gamepad-btinputd daemon (see btinputd/ and the
// bluetooth-feature memory), so they happen independently of whether this
// shell process is even running. This client assumes that daemon is
// already doing its job.
//
// Like network_manager.rs, change notifications are forwarded through an
// `mpsc::SyncSender` rather than connected directly to a closure:
// DBusObjectManagerClientExtManual's signals (and DBusProxyExtManual's)
// require `Send + Sync` closures that this codebase's `Rc`-based UI state
// cannot satisfy. See network_manager.rs's doc comment for the full
// reasoning - this is the same tradeoff.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

use gio::prelude::*;

const BLUEZ_BUS_NAME: &str = "org.bluez";
const BLUEZ_ADAPTER_IFACE: &str = "org.bluez.Adapter1";
const BLUEZ_DEVICE_IFACE: &str = "org.bluez.Device1";

const AUTOPAIR_SCAN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

// --------------------------------------------------------------- pure logic

/// BlueZ derives `icon`
/// from the device's Bluetooth class of device: any Peripheral-major-class
/// device whose minor class is Joystick or Gamepad gets "input-gaming" -
/// the same signal a real Bluetooth settings panel uses to group
/// controllers, so no need to decode class bits ourselves.
pub fn device_is_unpaired_controller(paired: bool, icon: Option<&str>) -> bool {
    !paired && icon == Some("input-gaming")
}

#[derive(Debug)]
pub enum BluetoothEvent {
    /// Something in the object tree changed - device add/remove/property
    /// change. The handler is expected to just re-read current state
    /// rather than track a diff.
    Changed,
    /// A requested operation (pair, connect, forget) failed; carries a
    /// human-readable message for the page to show as feedback.
    Error(String),
    /// An autopair scan's bounded timeout fired with nothing found - the
    /// caller should call `stop_autopair_scan()`. A dedicated event
    /// rather than folded into `Changed` because a glib timeout closure
    /// here cannot borrow `&self` to call it directly (see
    /// start_autopair_scan()'s doc comment).
    AutopairTimedOut,
}

fn get_bool_property(proxy: &gio::DBusProxy, name: &str) -> bool {
    proxy.cached_property(name).and_then(|v| v.get::<bool>()).unwrap_or(false)
}

fn get_string_property(proxy: &gio::DBusProxy, name: &str) -> Option<String> {
    proxy.cached_property(name).and_then(|v| v.get::<String>())
}

fn device_proxy(iface: gio::DBusInterface) -> Option<gio::DBusProxy> {
    iface.downcast::<gio::DBusProxy>().ok()
}

/// Connects to `org.bluez`'s root object manager and wires its
/// add/remove/property-change signals to `events_tx` - shared by `new()`
/// and `try_reconnect()`, since both need to do exactly this, just at
/// different times.
fn connect_objects(events_tx: &SyncSender<BluetoothEvent>) -> Option<gio::DBusObjectManagerClient> {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .inspect_err(|error| tracing::debug!(%error, "no system bus"))
        .ok()?;

    let objects = gio::DBusObjectManagerClient::new_sync(
        &connection,
        gio::DBusObjectManagerClientFlags::NONE,
        Some(BLUEZ_BUS_NAME),
        "/",
        gio::Cancellable::NONE,
    )
    .inspect_err(|error| tracing::debug!(%error, "no org.bluez (bluetoothd not running?)"))
    .ok()?;

    let tx = events_tx.clone();
    objects.connect_object_added(move |_, _| {
        let _ = tx.try_send(BluetoothEvent::Changed);
    });
    let tx = events_tx.clone();
    objects.connect_object_removed(move |_, _| {
        let _ = tx.try_send(BluetoothEvent::Changed);
    });
    let tx = events_tx.clone();
    objects.connect_interface_proxy_properties_changed(move |_, _, _, _, _| {
        let _ = tx.try_send(BluetoothEvent::Changed);
    });

    Some(objects)
}

/// Live handle to `bluetoothd`. `is_available()` is `false` (rather than
/// this whole type being `Option`-wrapped) when it is not reachable on the
/// system bus, so the page shows that rather than treating it as an error.
pub struct BluetoothManagerClient {
    /// `RefCell`, not a plain field: unlike NetworkManager/timedated,
    /// `org.bluez` is a separate long-running snap service (not D-Bus-
    /// activatable), so there is a real, observed-live startup race
    /// between this shell's own session and the bluez snap's - if this
    /// client was constructed first, `objects` is permanently `None` with
    /// nothing to ever populate it, leaving Settings > Bluetooth stuck on
    /// "Bluetooth is not available" for the rest of the session even
    /// after bluez comes up moments later. `try_reconnect()` (called every
    /// time the Bluetooth page is shown, same as the Network/Time pages'
    /// own re-query-on-map) needs to be able to fill this in later.
    objects: RefCell<Option<gio::DBusObjectManagerClient>>,
    adapter_path: RefCell<Option<String>>,

    autopairing: Cell<bool>,
    autopair_timeout: RefCell<Option<glib::SourceId>>,

    events_tx: SyncSender<BluetoothEvent>,
}

impl BluetoothManagerClient {
    /// Connecting to the system bus and constructing the object manager
    /// are both done synchronously - see network_manager.rs's doc comment
    /// on why that is an acceptable tradeoff for a local system service.
    pub fn new() -> (Self, Receiver<BluetoothEvent>) {
        let (events_tx, events_rx) = sync_channel(64);

        let objects = connect_objects(&events_tx);
        let adapter_path = objects.as_ref().and_then(find_adapter_path);

        (
            Self {
                objects: RefCell::new(objects),
                adapter_path: RefCell::new(adapter_path),
                autopairing: Cell::new(false),
                autopair_timeout: RefCell::new(None),
                events_tx,
            },
            events_rx,
        )
    }

    pub fn is_available(&self) -> bool {
        self.objects.borrow().is_some()
    }

    /// If `org.bluez` was not reachable at construction (or the last
    /// reconnect attempt), tries again - see the `objects` field's doc
    /// comment for why this matters. A no-op once already available:
    /// bluez does not itself disappear and reappear the way
    /// systemd-timedated idling out does, so there is nothing to
    /// re-check once the initial race has resolved one way or the other.
    pub fn try_reconnect(&self) {
        if self.objects.borrow().is_some() {
            return;
        }
        let objects = connect_objects(&self.events_tx);
        *self.adapter_path.borrow_mut() = objects.as_ref().and_then(find_adapter_path);
        *self.objects.borrow_mut() = objects;
    }

    /// The raw `org.bluez` object tree (for the Bluetooth page to
    /// enumerate `org.bluez.Device1` objects directly rather than this
    /// wrapper duplicating a device list). Returns an owned clone (cheap -
    /// `DBusObjectManagerClient` is a GObject, so this is just a refcount
    /// bump) rather than a reference, since a reference would otherwise
    /// have to outlive the `Ref` guard from a field that is now a
    /// `RefCell` (see that field's own doc comment for why).
    pub fn objects(&self) -> Option<gio::DBusObjectManagerClient> {
        self.objects.borrow().clone()
    }

    /// Re-finds the adapter if it was not present yet (bluetoothd startup
    /// can race the object manager's initial sync) - call on every
    /// `BluetoothEvent::Changed`, matches update_adapter_path().
    pub fn update_adapter_path(&self) {
        if self.adapter_path.borrow().is_some() {
            return;
        }
        *self.adapter_path.borrow_mut() = self.objects.borrow().as_ref().and_then(find_adapter_path);
    }

    fn adapter_proxy(&self) -> Option<gio::DBusProxy> {
        let path = self.adapter_path.borrow().clone()?;
        let objects = self.objects.borrow();
        gio::prelude::DBusObjectManagerExt::interface(objects.as_ref()?, &path, BLUEZ_ADAPTER_IFACE).and_then(device_proxy)
    }

    fn device_proxy(&self, device_path: &str) -> Option<gio::DBusProxy> {
        let objects = self.objects.borrow();
        gio::prelude::DBusObjectManagerExt::interface(objects.as_ref()?, device_path, BLUEZ_DEVICE_IFACE).and_then(device_proxy)
    }

    pub fn powered(&self) -> bool {
        self.adapter_proxy().is_some_and(|adapter| get_bool_property(&adapter, "Powered"))
    }

    fn set_property(&self, proxy: &gio::DBusProxy, interface_name: &str, property_name: &str, value: glib::Variant) {
        let tx = self.events_tx.clone();
        proxy.call(
            "org.freedesktop.DBus.Properties.Set",
            Some(&(interface_name, property_name, value).to_variant()),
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

    pub fn set_powered(&self, powered: bool) {
        let Some(adapter) = self.adapter_proxy() else { return };
        self.set_property(&adapter, BLUEZ_ADAPTER_IFACE, "Powered", powered.to_variant());
    }

    pub fn discovering(&self) -> bool {
        self.adapter_proxy().is_some_and(|adapter| get_bool_property(&adapter, "Discovering"))
    }

    pub fn start_discovery(&self) {
        let Some(adapter) = self.adapter_proxy() else { return };
        let tx = self.events_tx.clone();
        adapter.call("StartDiscovery", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, move |result| {
            if let Err(error) = result {
                let _ = tx.try_send(BluetoothEvent::Error(error.to_string()));
            }
        });
    }

    /// Fire-and-forget: stopping discovery failing is not worth surfacing
    /// an error banner for (it usually just means discovery had already
    /// stopped on its own after bluetoothd's own timeout).
    pub fn stop_discovery(&self) {
        let Some(adapter) = self.adapter_proxy() else { return };
        adapter.call("StopDiscovery", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, |_| {});
    }

    /// Pairs, marks the device Trusted (so it reconnects on its own next
    /// time it powers on, without needing to be re-paired) and connects
    /// it.
    pub fn pair(&self, device_path: &str) {
        let Some(device) = self.device_proxy(device_path) else { return };

        let tx = self.events_tx.clone();
        let events_tx = self.events_tx.clone();
        let pair_device = device.clone();
        // Pairing waits on the agent exchange (instant for btinputd's
        // auto-accepting NoInputNoOutput agent, but the remote side still
        // has to answer) - default timeouts are tuned for ordinary method
        // calls, not this, hence the explicit 60s.
        pair_device.call("Pair", None, gio::DBusCallFlags::NONE, 60_000, gio::Cancellable::NONE, move |result| {
            if let Err(error) = result {
                let _ = tx.try_send(BluetoothEvent::Error(error.to_string()));
                return;
            }

            device.call(
                "org.freedesktop.DBus.Properties.Set",
                Some(&(BLUEZ_DEVICE_IFACE, "Trusted", true.to_variant()).to_variant()),
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                |_| {},
            );

            // Pairing itself already succeeded by this point - a failure
            // here just means the device did not bring its HID profile up
            // automatically and needs a manual "Connect" later, not that
            // the pairing needs to be reported as failed, so this result
            // is deliberately dropped rather than forwarded as an error.
            device.call("Connect", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, move |result| {
                if let Err(error) = result {
                    tracing::debug!(%error, "post-pair connect failed");
                }
                let _ = events_tx.try_send(BluetoothEvent::Changed);
            });
        });
    }

    pub fn connect_device(&self, device_path: &str) {
        let Some(device) = self.device_proxy(device_path) else { return };
        let tx = self.events_tx.clone();
        device.call("Connect", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, move |result| {
            if let Err(error) = result {
                let _ = tx.try_send(BluetoothEvent::Error(error.to_string()));
            }
        });
    }

    /// Unpairs and removes the device from the adapter entirely.
    pub fn forget(&self, device_path: &str) {
        let Some(adapter) = self.adapter_proxy() else { return };
        let tx = self.events_tx.clone();
        adapter.call(
            "RemoveDevice",
            Some(&(glib::variant::ObjectPath::try_from(device_path).unwrap(),).to_variant()),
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

    // ------------------------------------------------------------ autopair

    /// For the out-of-the-box case: a controller that has never been
    /// paired to this device before has no bond to reconnect with, so
    /// nothing short of a scan will ever find it. Starts discovery; the
    /// caller must call `check_autopair()` on every `BluetoothEvent::Changed`
    /// (see that method's doc comment for why this is the caller's job
    /// here rather than wired to our own signal).
    pub fn start_autopair_scan(&self) {
        if self.autopairing.get() || !self.is_available() || self.adapter_path.borrow().is_none() {
            return;
        }

        self.autopairing.set(true);
        self.start_discovery();

        let tx = self.events_tx.clone();
        let source = glib::source::timeout_add_local_once(AUTOPAIR_SCAN_TIMEOUT, move || {
            tracing::debug!("auto-pair scan timed out with no first-time controller found");
            let _ = tx.try_send(BluetoothEvent::AutopairTimedOut);
        });
        *self.autopair_timeout.borrow_mut() = Some(source);

        // Catches a controller that was already sitting in the object
        // tree (e.g. still discoverable from a moment ago) before this
        // scan's own Changed events start arriving.
        self.check_autopair();
    }

    pub fn stop_autopair_scan(&self) {
        if !self.autopairing.get() {
            return;
        }

        self.autopairing.set(false);
        if let Some(source) = self.autopair_timeout.borrow_mut().take() {
            source.remove();
        }
        self.stop_discovery();
    }

    /// Runs on every `BluetoothEvent::Changed` the caller sees while a
    /// scan is active - i.e. every device add/remove/property change
    /// bluetoothd reports, which is exactly when a newly-visible
    /// controller would show up. Called explicitly by the consumer
    /// rather than self-connected to a signal: this client emits events
    /// through a plain channel (see the module doc comment), not a
    /// GObject signal, so there is nothing to connect to itself.
    pub fn check_autopair(&self) {
        if !self.autopairing.get() {
            return;
        }
        let Some(objects) = self.objects() else { return };

        for object in objects.objects() {
            let Some(iface) = gio::prelude::DBusObjectExt::interface(&object, BLUEZ_DEVICE_IFACE) else { continue };
            let Some(device) = device_proxy(iface) else { continue };

            let paired = get_bool_property(&device, "Paired");
            let icon = get_string_property(&device, "Icon");
            if !device_is_unpaired_controller(paired, icon.as_deref()) {
                continue;
            }

            let path = object.object_path();
            tracing::debug!(%path, "auto-pair: pairing first-time controller");

            // Stop the scan before pairing, not after: pair() is itself
            // async, and leaving discovery running while it is in flight
            // serves no purpose.
            self.stop_autopair_scan();
            self.pair(&path);
            return;
        }
    }
}

fn find_adapter_path(objects: &gio::DBusObjectManagerClient) -> Option<String> {
    objects.objects().into_iter().find(|object| gio::prelude::DBusObjectExt::interface(object, BLUEZ_ADAPTER_IFACE).is_some()).map(|object| object.object_path().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not part of the normal suite (needs a real system bus +
    /// bluetoothd): a quick live sanity check, run manually with
    /// `cargo test --lib bluetooth_manager::tests::live_smoke_test --
    /// --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_smoke_test() {
        let (client, _rx) = BluetoothManagerClient::new();
        println!("available: {}", client.is_available());
        println!("powered: {}", client.powered());
        println!("discovering: {}", client.discovering());
        if let Some(objects) = client.objects() {
            for object in objects.objects() {
                if let Some(iface) = gio::prelude::DBusObjectExt::interface(&object, BLUEZ_DEVICE_IFACE) {
                    let device = device_proxy(iface).unwrap();
                    println!(
                        "  device: {} alias={:?} paired={} connected={} icon={:?}",
                        object.object_path(),
                        get_string_property(&device, "Alias"),
                        get_bool_property(&device, "Paired"),
                        get_bool_property(&device, "Connected"),
                        get_string_property(&device, "Icon"),
                    );
                }
            }
        }
    }

    #[test]
    fn unpaired_gaming_controller_is_detected() {
        assert!(device_is_unpaired_controller(false, Some("input-gaming")));
    }

    #[test]
    fn already_paired_is_not_autopaired() {
        assert!(!device_is_unpaired_controller(true, Some("input-gaming")));
    }

    #[test]
    fn non_gaming_device_is_not_autopaired() {
        assert!(!device_is_unpaired_controller(false, Some("audio-headset")));
        assert!(!device_is_unpaired_controller(false, None));
    }
}
