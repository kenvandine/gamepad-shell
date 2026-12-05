// Gamepad Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! The private `com.ubuntu.Gamepad.BtInput1` API the shell's Settings >
//! Bluetooth page talks to instead of `org.bluez` directly - this daemon
//! is now bluez's sole client, so there is no longer a second process that
//! can race it (a `StartDiscovery`/`Pair` from the shell landing at the
//! same moment this daemon's own `reconnect.rs` is independently poking
//! the same device, for example). Also owns the hands-off auto-pair scan
//! (see `autopair_loop()`) that used to live in the shell's own
//! `bluetooth_manager.rs` - moved here for the same reason `reconnect.rs`
//! already lives here rather than in the shell: this has to keep working
//! regardless of whether the GTK shell process is even running, let alone
//! crash-free (an earlier version of the shell's autopair timer took the
//! whole shell UI down with no automatic recovery every time a scan ran to
//! completion - see the removed `bluetooth_manager.rs` code this replaces).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tokio_stream::StreamExt;
use zbus::interface;
use zbus::object_server::{InterfaceRef, SignalEmitter};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Type};

use crate::bluez::{self, Adapter1Proxy, Device1Proxy};
use crate::formfactor::FormFactor;
use crate::state;

const BUS_NAME: &str = "com.ubuntu.Gamepad.BtInput";
const OBJECT_PATH: &str = "/com/ubuntu/Gamepad/BtInput";
/// How long to wait between `register()` retries at startup - see
/// `run()`'s doc comment for why this needs retrying at all.
const REGISTER_RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// One bluez `Device1` object's worth of state, simplified to exactly what
/// `settings_bluetooth_ui.rs` needs to render a device row - the shell no
/// longer talks to bluez's own `Device1` proxies directly, so this is the
/// entire cross-process contract for "what does a device look like."
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[zvariant(crate = "zbus::zvariant")]
pub struct DeviceInfo {
    pub path: String,
    pub alias: String,
    pub paired: bool,
    pub connected: bool,
    pub icon: String,
}

/// Same `icon == "input-gaming"` signal `bluetooth_manager.rs` used to
/// derive from BlueZ's own class-of-device -> icon mapping - moved here
/// verbatim (with its unit tests) along with the rest of auto-pair.
fn device_is_unpaired_controller(paired: bool, icon: &str) -> bool {
    !paired && icon == "input-gaming"
}

/// The opposite question: is there already a working controller connected,
/// such that starting a scan would be pointless (and just burn power)
/// until it disconnects again?
fn any_controller_connected(devices: &[DeviceInfo]) -> bool {
    devices.iter().any(|d| d.connected && d.icon == "input-gaming")
}

/// A controller that has been paired before (a bond already exists) but is
/// not currently connected - the case `reconnect.rs`'s own bounded nudge
/// budget can end up permanently passive for: it only re-arms on a
/// `Paired`/`Connected` property change on that specific device, and
/// putting a controller back into pairing/discoverable mode does not
/// touch either property on its existing (already-bonded) `Device1`
/// object - nothing else would ever notice it is back in range. This scan
/// (already running whenever no controller is connected, see
/// `autopair_loop()`) is a natural, already-bounded place to also retry
/// `Connect()` on exactly this case.
fn device_is_reconnectable_controller(paired: bool, connected: bool, icon: &str) -> bool {
    paired && !connected && icon == "input-gaming"
}

#[derive(Debug, Default)]
struct SharedState {
    available: bool,
    powered: bool,
    discovering: bool,
    autopairing: bool,
    /// Handheld: a user's power choice is saved so it survives a reboot.
    remember_power: bool,
    adapter_path: Option<OwnedObjectPath>,
    devices: Vec<DeviceInfo>,
}

pub struct BtInputApi {
    conn: zbus::Connection,
    state: Arc<RwLock<SharedState>>,
}

#[interface(name = "com.ubuntu.Gamepad.BtInput1")]
impl BtInputApi {
    #[zbus(property)]
    async fn available(&self) -> bool {
        self.state.read().await.available
    }

    #[zbus(property)]
    async fn powered(&self) -> bool {
        self.state.read().await.powered
    }

    #[zbus(property)]
    async fn set_powered(&self, value: bool) -> zbus::fdo::Result<()> {
        let adapter = self.adapter_proxy().await?;
        adapter.set_powered(value).await.map_err(proxy_error)?;
        // Saved right away rather than waiting out adapter.rs's debounce,
        // so a reboot just after toggling still keeps the choice.
        if self.state.read().await.remember_power {
            state::save_powered(value);
        }
        Ok(())
    }

    #[zbus(property)]
    async fn discovering(&self) -> bool {
        self.state.read().await.discovering
    }

    async fn start_discovery(&self) -> zbus::fdo::Result<()> {
        let adapter = self.adapter_proxy().await?;
        adapter.start_discovery().await.map_err(proxy_error)
    }

    async fn stop_discovery(&self) -> zbus::fdo::Result<()> {
        let adapter = self.adapter_proxy().await?;
        adapter.stop_discovery().await.map_err(proxy_error)
    }

    async fn pair(&self, path: ObjectPath<'_>) -> zbus::fdo::Result<()> {
        pair_device(&self.conn, path.as_str()).await.map_err(proxy_error)
    }

    async fn connect(&self, path: ObjectPath<'_>) -> zbus::fdo::Result<()> {
        connect_device(&self.conn, path.as_str()).await.map_err(proxy_error)
    }

    async fn forget(&self, path: ObjectPath<'_>) -> zbus::fdo::Result<()> {
        let adapter = self.adapter_proxy().await?;
        adapter.remove_device(&path).await.map_err(proxy_error)
    }

    async fn list_devices(&self) -> Vec<DeviceInfo> {
        self.state.read().await.devices.clone()
    }

    #[zbus(signal)]
    async fn device_list_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// A requested operation (pair/connect/forget/discovery) failed;
    /// carries a human-readable message, same shape as the shell's old
    /// `BluetoothEvent::Error(String)` so its status-label error banner
    /// barely changes.
    #[zbus(signal)]
    async fn error(emitter: &SignalEmitter<'_>, message: String) -> zbus::Result<()>;
}

impl BtInputApi {
    async fn adapter_proxy(&self) -> zbus::fdo::Result<Adapter1Proxy<'_>> {
        let Some(path) = self.state.read().await.adapter_path.clone() else {
            return Err(zbus::fdo::Error::Failed("no Bluetooth adapter".to_string()));
        };
        Adapter1Proxy::builder(&self.conn).path(path).map_err(proxy_error)?.build().await.map_err(proxy_error)
    }
}

fn proxy_error(error: zbus::Error) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(error.to_string())
}

/// Pairs, marks the device Trusted (so it reconnects on its own next time
/// it powers on, without needing to be re-paired) and connects it - same
/// three-step shape `bluetooth_manager.rs::pair()` used to implement
/// client-side. Shared by the `Pair` method (a manual tap in Settings >
/// Bluetooth) and `autopair_loop()` (the hands-off path), so there is
/// exactly one place this sequence is implemented.
async fn pair_device(conn: &zbus::Connection, path: &str) -> zbus::Result<()> {
    let object_path = ObjectPath::try_from(path)?;
    let device = Device1Proxy::builder(conn).path(object_path)?.build().await?;

    device.pair().await?;

    if let Err(error) = device.set_trusted(true).await {
        tracing::debug!(%error, %path, "could not mark newly paired device trusted");
    }

    // Pairing itself already succeeded by this point - a failure here just
    // means the device did not bring its HID profile up automatically and
    // needs a manual "Connect" later, not that pairing itself failed.
    if let Err(error) = device.connect().await {
        tracing::debug!(%error, %path, "post-pair connect failed");
    }

    Ok(())
}

/// Just the `Connect()` call, no pairing - for a device that already has a
/// bond. Shared by the `Connect` method (a manual tap in Settings >
/// Bluetooth) and `autopair_loop()`'s reconnect-while-scanning path (see
/// `device_is_reconnectable_controller()`'s doc comment for why the
/// latter exists).
async fn connect_device(conn: &zbus::Connection, path: &str) -> zbus::Result<()> {
    let object_path = ObjectPath::try_from(path)?;
    let device = Device1Proxy::builder(conn).path(object_path)?.build().await?;
    device.connect().await
}

async fn device_info(device: &Device1Proxy<'_>, path: &OwnedObjectPath) -> DeviceInfo {
    DeviceInfo {
        path: path.to_string(),
        alias: device.alias().await.unwrap_or_default(),
        paired: device.paired().await.unwrap_or(false),
        connected: device.connected().await.unwrap_or(false),
        icon: device.icon().await.unwrap_or_default(),
    }
}

async fn refresh_device(state: &Arc<RwLock<SharedState>>, conn: &zbus::Connection, path: &OwnedObjectPath) {
    let Ok(builder) = Device1Proxy::builder(conn).path(path.clone()) else { return };
    let Ok(device) = builder.build().await else { return };
    let info = device_info(&device, path).await;

    let mut s = state.write().await;
    if let Some(existing) = s.devices.iter_mut().find(|d| d.path == info.path) {
        *existing = info;
    } else {
        s.devices.push(info);
    }
}

/// Watches one device's Paired/Connected/Alias/Icon for as long as it
/// exists, keeping `SharedState.devices` (and therefore what
/// `ListDevices()` returns) current - separate from `reconnect.rs`'s own
/// per-device watcher, which exists to *nudge* reconnects, not to mirror
/// state for this API; the two run concurrently, each against their own
/// `Device1Proxy`.
async fn watch_device_properties(conn: zbus::Connection, state: Arc<RwLock<SharedState>>, iface: InterfaceRef<BtInputApi>, path: OwnedObjectPath) {
    let Ok(builder) = Device1Proxy::builder(&conn).path(path.clone()) else { return };
    let Ok(device) = builder.build().await else { return };

    refresh_device(&state, &conn, &path).await;
    let _ = iface.device_list_changed().await;

    let mut paired_changes = device.receive_paired_changed().await;
    let mut connected_changes = device.receive_connected_changed().await;
    let mut alias_changes = device.receive_alias_changed().await;

    loop {
        tokio::select! {
            change = paired_changes.next() => { if change.is_none() { return; } }
            change = connected_changes.next() => { if change.is_none() { return; } }
            change = alias_changes.next() => { if change.is_none() { return; } }
        }
        refresh_device(&state, &conn, &path).await;
        let _ = iface.device_list_changed().await;
    }
}

async fn set_powered_state(state: &Arc<RwLock<SharedState>>, iface: &InterfaceRef<BtInputApi>, powered: bool) {
    let changed = {
        let mut s = state.write().await;
        let changed = s.powered != powered;
        s.powered = powered;
        changed
    };
    if changed {
        let _ = iface.get().await.powered_changed(iface.signal_emitter()).await;
    }
}

async fn set_discovering_state(state: &Arc<RwLock<SharedState>>, iface: &InterfaceRef<BtInputApi>, discovering: bool) {
    let changed = {
        let mut s = state.write().await;
        let changed = s.discovering != discovering;
        s.discovering = discovering;
        changed
    };
    if changed {
        let _ = iface.get().await.discovering_changed(iface.signal_emitter()).await;
    }
}

/// Watches the adapter's Powered/Discovering for as long as it exists.
async fn watch_adapter(conn: zbus::Connection, state: Arc<RwLock<SharedState>>, iface: InterfaceRef<BtInputApi>, path: OwnedObjectPath) {
    let Ok(builder) = Adapter1Proxy::builder(&conn).path(path) else { return };
    let Ok(adapter) = builder.build().await else { return };

    set_powered_state(&state, &iface, adapter.powered().await.unwrap_or(false)).await;
    set_discovering_state(&state, &iface, adapter.discovering().await.unwrap_or(false)).await;

    let mut powered_changes = adapter.receive_powered_changed().await;
    let mut discovering_changes = adapter.receive_discovering_changed().await;

    loop {
        tokio::select! {
            change = powered_changes.next() => {
                let Some(change) = change else { return };
                if let Ok(value) = change.get().await {
                    set_powered_state(&state, &iface, value).await;
                }
            }
            change = discovering_changes.next() => {
                let Some(change) = change else { return };
                if let Ok(value) = change.get().await {
                    set_discovering_state(&state, &iface, value).await;
                }
            }
        }
    }
}

const AUTOPAIR_SCAN_TIMEOUT: Duration = Duration::from_secs(30);
const AUTOPAIR_RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// What a scan found that needs attention - either a first-time
/// controller (needs `Pair()`) or one already bonded but not currently
/// connected (needs only `Connect()` - see
/// `device_is_reconnectable_controller()`'s doc comment for why the scan
/// checks for this case too).
enum AutopairTarget {
    NeedsPairing(String),
    NeedsConnect(String),
}

async fn wait_for_controller_needing_attention(state: &Arc<RwLock<SharedState>>) -> AutopairTarget {
    let mut ticker = tokio::time::interval(Duration::from_millis(750));
    loop {
        ticker.tick().await;
        let s = state.read().await;
        if let Some(device) = s.devices.iter().find(|d| device_is_unpaired_controller(d.paired, &d.icon)) {
            return AutopairTarget::NeedsPairing(device.path.clone());
        }
        if let Some(device) = s.devices.iter().find(|d| device_is_reconnectable_controller(d.paired, d.connected, &d.icon)) {
            return AutopairTarget::NeedsConnect(device.path.clone());
        }
    }
}

/// The hands-off entry point: for as long as there is no connected
/// controller, starts a bounded discovery scan and either pairs the first
/// unpaired gaming-icon device it finds, or reconnects the first already-
/// paired-but-disconnected one (see `device_is_reconnectable_controller()`),
/// retrying every `AUTOPAIR_RETRY_INTERVAL` while that stays true. Runs
/// for the whole daemon lifetime, independent of `org.bluez` restarts
/// (each iteration just no-ops if `Available` is currently false).
async fn autopair_loop(conn: zbus::Connection, state: Arc<RwLock<SharedState>>, iface: InterfaceRef<BtInputApi>) {
    loop {
        let should_scan = {
            let s = state.read().await;
            s.available && !s.autopairing && s.adapter_path.is_some() && !any_controller_connected(&s.devices)
        };

        if should_scan {
            state.write().await.autopairing = true;

            let adapter_path = state.read().await.adapter_path.clone();
            if let Some(adapter_path) = adapter_path {
                if let Ok(adapter) = Adapter1Proxy::builder(&conn).path(adapter_path) {
                    if let Ok(adapter) = adapter.build().await {
                        let _ = adapter.start_discovery().await;
                        let found = tokio::time::timeout(AUTOPAIR_SCAN_TIMEOUT, wait_for_controller_needing_attention(&state)).await;
                        let _ = adapter.stop_discovery().await;

                        if let Ok(target) = found {
                            let (path, result) = match &target {
                                AutopairTarget::NeedsPairing(path) => {
                                    tracing::info!(%path, "auto-pair: pairing first-time controller");
                                    (path, pair_device(&conn, path).await)
                                }
                                AutopairTarget::NeedsConnect(path) => {
                                    tracing::info!(%path, "auto-pair: reconnecting a previously-paired controller seen while scanning");
                                    (path, connect_device(&conn, path).await)
                                }
                            };
                            if let Err(error) = result {
                                tracing::warn!(%error, %path, "auto-pair failed");
                                let _ = iface.error(error.to_string()).await;
                            }
                        }
                    }
                }
            }

            state.write().await.autopairing = false;
        }

        tokio::time::sleep(AUTOPAIR_RETRY_INTERVAL).await;
    }
}

/// One "generation" = one lifetime of a live `org.bluez` connection - same
/// framing as `reconnect.rs::watch_generation()`. Finds the adapter,
/// populates the initial device list, then spawns a property-watcher per
/// device (and one for the adapter itself), tracking new/removed devices
/// via the object manager's own add/remove signals until `org.bluez`
/// disappears.
async fn watch_generation(conn: &zbus::Connection, state: &Arc<RwLock<SharedState>>, iface: &InterfaceRef<BtInputApi>) -> zbus::Result<()> {
    let manager = bluez::object_manager(conn).await?;
    let mut device_tasks: HashMap<OwnedObjectPath, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut adapter_task: Option<tokio::task::JoinHandle<()>> = None;

    let objects = manager.get_managed_objects().await?;

    let adapter_path = objects.iter().find(|(_, ifaces)| ifaces.contains_key("org.bluez.Adapter1")).map(|(path, _)| path.clone());
    state.write().await.adapter_path = adapter_path.clone();
    if let Some(path) = adapter_path {
        adapter_task = Some(tokio::spawn(watch_adapter(conn.clone(), state.clone(), iface.clone(), path)));
    }

    for (path, ifaces) in &objects {
        if ifaces.contains_key("org.bluez.Device1") {
            let handle = tokio::spawn(watch_device_properties(conn.clone(), state.clone(), iface.clone(), path.clone()));
            device_tasks.insert(path.clone(), handle);
        }
    }

    state.write().await.available = true;
    let _ = iface.get().await.available_changed(iface.signal_emitter()).await;
    let _ = iface.device_list_changed().await;

    let mut added = manager.receive_interfaces_added().await?;
    let mut removed = manager.receive_interfaces_removed().await?;

    loop {
        tokio::select! {
            signal = added.next() => {
                let Some(signal) = signal else { break };
                let args = signal.args()?;
                let path: OwnedObjectPath = args.object_path().to_owned().into();
                if args.interfaces_and_properties().contains_key("org.bluez.Adapter1") {
                    state.write().await.adapter_path = Some(path.clone());
                    if let Some(old) = adapter_task.take() { old.abort(); }
                    adapter_task = Some(tokio::spawn(watch_adapter(conn.clone(), state.clone(), iface.clone(), path.clone())));
                }
                if args.interfaces_and_properties().contains_key("org.bluez.Device1") && !device_tasks.contains_key(&path) {
                    let handle = tokio::spawn(watch_device_properties(conn.clone(), state.clone(), iface.clone(), path.clone()));
                    device_tasks.insert(path, handle);
                }
            }
            signal = removed.next() => {
                let Some(signal) = signal else { break };
                let args = signal.args()?;
                let path: OwnedObjectPath = args.object_path().to_owned().into();
                if args.interfaces().iter().any(|i| *i == "org.bluez.Device1") {
                    if let Some(handle) = device_tasks.remove(&path) {
                        handle.abort();
                    }
                    state.write().await.devices.retain(|d| d.path != path.to_string());
                    let _ = iface.device_list_changed().await;
                }
            }
        }
    }

    if let Some(handle) = adapter_task {
        handle.abort();
    }
    for (_, handle) in device_tasks.drain() {
        handle.abort();
    }

    Ok(())
}

async fn register(conn: &zbus::Connection, state: Arc<RwLock<SharedState>>) -> zbus::Result<InterfaceRef<BtInputApi>> {
    conn.object_server().at(OBJECT_PATH, BtInputApi { conn: conn.clone(), state }).await?;
    conn.request_name(BUS_NAME).await?;
    tracing::info!(bus_name = BUS_NAME, path = OBJECT_PATH, "registered BtInput1 API");
    conn.object_server().interface(OBJECT_PATH).await
}

/// Registers the API object and well-known name once (unlike the pairing
/// agent, this object's lifetime is the daemon's own process, not tied to
/// re-registering after every bluez restart - clients reach it the same
/// way regardless of whether bluez itself is currently up), then loops
/// `watch_generation()` for as long as the process lives, re-arming after
/// every bluez restart the same way every other module here does.
///
/// `register()` itself is retried rather than attempted once: confirmed
/// on a real first boot this daemon starts before gamepad-connect-
/// setup.sh (see gamepad-model's build.sh) has written
/// /etc/dbus-1/system.d/com.ubuntu.Gamepad.BtInput.conf and reloaded
/// dbus.service, so `request_name()` hits dbus-daemon's default `<deny
/// own="*"/>` and fails - a one-shot "give up" here (the old behavior)
/// left Settings > Bluetooth permanently unusable for the rest of that
/// boot even once the policy file landed moments later, since nothing
/// else in this process ever calls `register()` again.
pub async fn run(conn: zbus::Connection, form_factor: FormFactor) {
    let state = Arc::new(RwLock::new(SharedState {
        remember_power: !form_factor.bluetooth_default_on(),
        ..SharedState::default()
    }));

    let iface = loop {
        match register(&conn, state.clone()).await {
            Ok(iface) => break iface,
            Err(error) => {
                tracing::warn!(%error, "failed to register BtInput1 API, retrying");
                tokio::time::sleep(REGISTER_RETRY_INTERVAL).await;
            }
        }
    };

    if form_factor.autopair() {
        tokio::spawn(autopair_loop(conn.clone(), state.clone(), iface.clone()));
    } else {
        tracing::info!("auto-pair disabled: this form factor has a built-in controller");
    }

    loop {
        if let Err(error) = bluez::wait_for_bluez(&conn).await {
            tracing::warn!(%error, "lost track of org.bluez, retrying");
            continue;
        }

        if let Err(error) = watch_generation(&conn, &state, &iface).await {
            tracing::warn!(%error, "BtInput1 watch failed, will re-arm once org.bluez is back");
        }

        state.write().await.available = false;
        let _ = iface.get().await.available_changed(iface.signal_emitter()).await;
        let _ = iface.device_list_changed().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpaired_gaming_controller_is_detected() {
        assert!(device_is_unpaired_controller(false, "input-gaming"));
    }

    #[test]
    fn already_paired_is_not_autopaired() {
        assert!(!device_is_unpaired_controller(true, "input-gaming"));
    }

    #[test]
    fn non_gaming_device_is_not_autopaired() {
        assert!(!device_is_unpaired_controller(false, "audio-headset"));
        assert!(!device_is_unpaired_controller(false, ""));
    }

    fn device(connected: bool, icon: &str) -> DeviceInfo {
        DeviceInfo { path: "/x".to_string(), alias: "x".to_string(), paired: true, connected, icon: icon.to_string() }
    }

    #[test]
    fn connected_gaming_controller_counts_as_connected() {
        assert!(any_controller_connected(&[device(true, "input-gaming")]));
    }

    #[test]
    fn disconnected_or_non_gaming_device_does_not_count_as_connected() {
        assert!(!any_controller_connected(&[device(false, "input-gaming")]));
        assert!(!any_controller_connected(&[device(true, "audio-headset")]));
        assert!(!any_controller_connected(&[]));
    }

    #[test]
    fn paired_and_disconnected_gaming_controller_is_reconnectable() {
        assert!(device_is_reconnectable_controller(true, false, "input-gaming"));
    }

    #[test]
    fn already_connected_is_not_reconnectable() {
        assert!(!device_is_reconnectable_controller(true, true, "input-gaming"));
    }

    #[test]
    fn unpaired_is_not_reconnectable() {
        assert!(!device_is_reconnectable_controller(false, false, "input-gaming"));
    }

    #[test]
    fn non_gaming_disconnected_device_is_not_reconnectable() {
        assert!(!device_is_reconnectable_controller(true, false, "audio-headset"));
    }
}
