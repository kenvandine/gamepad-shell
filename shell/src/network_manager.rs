// Gamepad Shell - NetworkManager control (Wi-Fi + Ethernet)
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

use gio::prelude::*;

const NM_BUS_NAME: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_IFACE: &str = "org.freedesktop.NetworkManager";
const NM_DEVICE_IFACE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIRELESS_IFACE: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_AP_IFACE: &str = "org.freedesktop.NetworkManager.AccessPoint";
const NM_SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const NM_SETTINGS_IFACE: &str = "org.freedesktop.NetworkManager.Settings";
const NM_SETTINGS_CONNECTION_IFACE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const NM_IP4_CONFIG_IFACE: &str = "org.freedesktop.NetworkManager.IP4Config";

const NM_DEVICE_TYPE_ETHERNET: u32 = 1;
const NM_DEVICE_TYPE_WIFI: u32 = 2;

const NM_DEVICE_STATE_UNMANAGED: u32 = 10;
const NM_DEVICE_STATE_UNAVAILABLE: u32 = 20;
const NM_DEVICE_STATE_DISCONNECTED: u32 = 30;
const NM_DEVICE_STATE_ACTIVATED: u32 = 100;

const NM_802_11_AP_FLAGS_PRIVACY: u32 = 0x1;

// --------------------------------------------------------------- pure logic

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    Activated,
    /// Covers UNMANAGED (no netplan/NM config claims this interface - the
    /// steady state for, e.g., a wired port with no netplan ethernet
    /// stanza under the NetworkManager renderer, not a transient one),
    /// UNAVAILABLE (no cable/adapter off), and DISCONNECTED (cable
    /// unplugged) - rebuild_ethernet() shows the same "Cable unplugged"
    /// text for all three, so there is nothing a caller would do
    /// differently between them.
    Unavailable,
    Connecting,
}

pub fn device_state_from_wire(raw: u32) -> DeviceState {
    match raw {
        NM_DEVICE_STATE_ACTIVATED => DeviceState::Activated,
        NM_DEVICE_STATE_UNMANAGED | NM_DEVICE_STATE_UNAVAILABLE | NM_DEVICE_STATE_DISCONNECTED => DeviceState::Unavailable,
        _ => DeviceState::Connecting,
    }
}

pub fn ap_is_secured(flags: u32, wpa_flags: u32, rsn_flags: u32) -> bool {
    (flags & NM_802_11_AP_FLAGS_PRIVACY) != 0 || wpa_flags != 0 || rsn_flags != 0
}

pub fn strength_icon_name(strength: u8) -> &'static str {
    if strength >= 80 {
        "network-wireless-signal-excellent-symbolic"
    } else if strength >= 55 {
        "network-wireless-signal-good-symbolic"
    } else if strength >= 30 {
        "network-wireless-signal-ok-symbolic"
    } else {
        "network-wireless-signal-weak-symbolic"
    }
}

/// Lossy UTF-8 decode for display, matching nm_utils_ssid_to_utf8()'s
/// intent (an SSID is arbitrary bytes; this is only ever used for showing
/// it to a human, never for the wire protocol - see `ssid` vs `ssid_bytes`
/// on AccessPointInfo).
pub fn decode_ssid(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// NetworkManager reports one AccessPoint per BSSID, so a single network
/// with several routers/mesh nodes shows up as several rows with the same
/// SSID - pure clutter for "find my network" scrolling. Collapses each
/// non-hidden SSID down to its strongest sighting (or its active one, if
/// one of its BSSIDs is the connection in use), and sorts the result
/// connected-first, then strongest signal first, so the network actually
/// worth tapping is never buried under a long, unordered scan dump.
/// Hidden networks (empty SSID) are never merged with each other - an
/// empty SSID does not mean "the same network".
pub fn dedupe_and_sort_access_points(mut access_points: Vec<AccessPointInfo>) -> Vec<AccessPointInfo> {
    let mut by_ssid: Vec<AccessPointInfo> = Vec::with_capacity(access_points.len());

    access_points.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)));

    'ap: for ap in access_points {
        if !ap.ssid_bytes.is_empty() {
            for existing in &by_ssid {
                if existing.ssid_bytes == ap.ssid_bytes {
                    continue 'ap;
                }
            }
        }
        by_ssid.push(ap);
    }

    by_ssid.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)).then_with(|| a.ssid.cmp(&b.ssid)));
    by_ssid
}

#[derive(Debug, Clone)]
pub struct AccessPointInfo {
    /// D-Bus object path - stable for as long as the AP stays in range,
    /// used only as a list key (`connect_wifi()`'s `specific_object` hint).
    pub path: String,
    /// Lossy-decoded, for display.
    pub ssid: String,
    /// Raw bytes, for connect_wifi()/forget_wifi() - an SSID is not
    /// guaranteed to be valid UTF-8.
    pub ssid_bytes: Vec<u8>,
    pub strength: u8,
    pub secured: bool,
    pub active: bool,
}

#[derive(Default)]
pub struct NetworkSnapshot {
    pub wifi_available: bool,
    pub wifi_state: Option<DeviceState>,
    /// SSID of the currently-active access point, if any - a copy of
    /// whichever `access_points` entry has `active == true`, kept
    /// separately so callers that only care about "what am I connected
    /// to" (About page, top-bar icon) don't need to scan the list.
    pub wifi_ssid: Option<String>,
    pub wifi_strength: Option<u8>,
    /// Numeric IPv4 address, from the device's NetworkManager IP4Config -
    /// `None` when not activated (mirrors `find_ip_addresses()` in
    /// network_info.rs, but scoped to one interface rather than every
    /// up interface at once).
    pub wifi_ip: Option<String>,
    pub access_points: Vec<AccessPointInfo>,
    pub ethernet_available: bool,
    pub ethernet_state: Option<DeviceState>,
    pub ethernet_ip: Option<String>,
}

// -------------------------------------------------------------- live client

fn get_u32(proxy: &gio::DBusProxy, name: &str) -> Option<u32> {
    proxy.cached_property(name).and_then(|v| v.get::<u32>())
}

/// AccessPoint.Strength is a D-Bus byte ("y"), not a uint32 ("u") -
/// `glib::Variant::get::<u32>()` returns `None` for it, unlike C/libnm
/// where `nm_access_point_get_strength()` hides the type entirely.
fn get_u8(proxy: &gio::DBusProxy, name: &str) -> Option<u8> {
    proxy.cached_property(name).and_then(|v| v.get::<u8>())
}

fn get_object_paths(proxy: &gio::DBusProxy, name: &str) -> Vec<String> {
    proxy.cached_property(name).and_then(|v| v.get::<Vec<String>>()).unwrap_or_default()
}

fn get_object_path(proxy: &gio::DBusProxy, name: &str) -> Option<String> {
    proxy.cached_property(name).and_then(|v| v.get::<String>()).filter(|p| p != "/")
}

fn get_bytes(proxy: &gio::DBusProxy, name: &str) -> Vec<u8> {
    proxy.cached_property(name).map(|v| v.data_as_bytes().to_vec()).unwrap_or_default()
}

fn get_string(proxy: &gio::DBusProxy, name: &str) -> Option<String> {
    proxy.cached_property(name).and_then(|v| v.get::<String>())
}

/// Ubuntu Core's default netplan config renders the wired interface
/// through systemd-networkd, not NetworkManager (Wi-Fi is the one NM
/// actually manages there) - so a wired Device sits at
/// NM_DEVICE_STATE_UNMANAGED *permanently* on that platform, even with a
/// live cable and a real DHCP lease already handed out, and its
/// Ip4Config is never populated. Confirmed against a real device: `ip
/// addr` already showed a working DHCP lease while NM's own Device.State
/// stayed at 10 (unmanaged). So Ethernet connectivity is read straight
/// from the kernel instead of trusted from NM: an IPv4 address from
/// `getifaddrs()` means genuinely connected; failing that, the sysfs
/// carrier file distinguishes "cable in, still negotiating" from "no
/// cable" - Wi-Fi, still NM-managed here, keeps using
/// `device_state_from_wire()`/Ip4Config as before.
fn ethernet_link_state(interface: &str) -> (DeviceState, Option<String>) {
    if let Some(ip) = interface_ipv4_address(interface) {
        return (DeviceState::Activated, Some(ip));
    }
    let has_carrier = std::fs::read_to_string(format!("/sys/class/net/{interface}/carrier")).is_ok_and(|raw| raw.trim() == "1");
    (if has_carrier { DeviceState::Connecting } else { DeviceState::Unavailable }, None)
}

fn interface_ipv4_address(interface: &str) -> Option<String> {
    let addrs = nix::ifaddrs::getifaddrs().ok()?;
    addrs.filter(|addr| addr.interface_name == interface).find_map(|addr| addr.address.as_ref().and_then(|a| a.as_sockaddr_in()).map(|sin| sin.ip().to_string()))
}

/// First IPv4 address NetworkManager has configured on `device`'s
/// IP4Config, or `None` if the device has none (not activated, IPv4
/// disabled, etc.) - "AddressData" is the modern `aa{sv}` property (an
/// array of `{"address": s, "prefix": u}` dicts), same one
/// `apply_ethernet_ip4()` writes back when setting a static address.
fn device_ip4_address(connection: &gio::DBusConnection, device: &gio::DBusProxy) -> Option<String> {
    let config_path = get_object_path(device, "Ip4Config")?;
    let config = new_proxy_sync(connection, &config_path, NM_IP4_CONFIG_IFACE)?;
    let address_data = config.cached_property("AddressData").and_then(|v| v.get::<Vec<HashMap<String, glib::Variant>>>())?;
    address_data.first()?.get("address")?.get::<String>()
}

fn new_proxy_sync(connection: &gio::DBusConnection, path: &str, iface: &str) -> Option<gio::DBusProxy> {
    gio::DBusProxy::new_sync(
        connection,
        gio::DBusProxyFlags::NONE,
        None,
        Some(NM_BUS_NAME),
        path,
        iface,
        gio::Cancellable::NONE,
    )
    .inspect_err(|error| tracing::debug!(%error, path, iface, "cannot create D-Bus proxy"))
    .ok()
}

/// Live handle to NetworkManager. `is_available()` is `false` (rather than
/// this whole type being `Option`-wrapped) when NetworkManager is not
/// running, so the page shows that rather than treating it as an error.
pub struct NetworkManagerClient {
    connection: Option<gio::DBusConnection>,
    root: Option<gio::DBusProxy>,
    /// Signal handler IDs for whatever we are currently subscribed to, so
    /// `refresh()` can disconnect stale ones before resubscribing to
    /// possibly-different device/AP proxies each time.
    subscriptions: Vec<(gio::DBusProxy, glib::SignalHandlerId)>,
    changed_tx: SyncSender<()>,
}

impl NetworkManagerClient {
    /// Connecting to the system bus and constructing the root proxy are
    /// both done synchronously - this is a local, already-running system
    /// service, not a network round trip.
    /// `changed_rx`'s messages carry no payload; every one just means "call
    /// refresh() again", since a GDBusProxy's "g-properties-changed" signal
    /// requires `Send + Sync` closures (DBusProxyExtManual's bound) that a
    /// plain `Rc`-based UI closure cannot satisfy - forwarding through an
    /// `mpsc::Sender<()>` (which is `Send`) and draining it on the GTK main
    /// loop's existing 16ms poll (see main.rs's wire_channels) sidesteps
    /// that without pulling in a second, thread-unsafe callback style.
    pub fn new() -> (Self, Receiver<()>) {
        let (changed_tx, changed_rx) = sync_channel(64);

        let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
            .inspect_err(|error| tracing::debug!(%error, "cannot reach the system bus"))
            .ok();

        let root = connection.as_ref().and_then(|connection| new_proxy_sync(connection, NM_PATH, NM_IFACE));

        let mut client = Self { connection, root, subscriptions: Vec::new(), changed_tx };
        if client.root.is_some() {
            client.watch(client.root.clone().expect("just checked"));
        }

        (client, changed_rx)
    }

    pub fn is_available(&self) -> bool {
        self.root.is_some()
    }

    /// Subscribes `proxy` to a `changed_tx` notification on every property
    /// change, and keeps it in `subscriptions` so `refresh()` can tear the
    /// subscription down once that object is no longer relevant (e.g. an
    /// access point that scrolled out of range).
    fn watch(&mut self, proxy: gio::DBusProxy) {
        let tx = self.changed_tx.clone();
        let id = proxy.connect_g_signal(move |_, _, signal, _| {
            if signal == "PropertiesChanged" {
                let _ = tx.try_send(());
            }
        });
        self.subscriptions.push((proxy, id));
    }

    /// Re-reads devices and access points from scratch and returns a
    /// snapshot; there is no incremental-diff state to maintain here (see
    /// this module's doc comment).
    pub fn refresh(&mut self) -> NetworkSnapshot {
        for (proxy, id) in self.subscriptions.drain(..) {
            proxy.disconnect(id);
        }

        let mut snapshot = NetworkSnapshot::default();

        let (Some(connection), Some(root)) = (self.connection.clone(), self.root.clone()) else {
            return snapshot;
        };
        self.watch(root.clone());

        let mut wifi_device = None;
        let mut ethernet_device = None;

        for path in get_object_paths(&root, "Devices") {
            let Some(device) = new_proxy_sync(&connection, &path, NM_DEVICE_IFACE) else { continue };
            match get_u32(&device, "DeviceType") {
                Some(NM_DEVICE_TYPE_WIFI) if wifi_device.is_none() => wifi_device = Some((path, device)),
                Some(NM_DEVICE_TYPE_ETHERNET) if ethernet_device.is_none() => ethernet_device = Some((path, device)),
                _ => {}
            }
        }

        if let Some((path, device)) = wifi_device {
            snapshot.wifi_available = true;
            self.watch(device.clone());
            snapshot.wifi_state = get_u32(&device, "State").map(device_state_from_wire);
            snapshot.wifi_ip = device_ip4_address(&connection, &device);

            let Some(wireless) = new_proxy_sync(&connection, &path, NM_WIRELESS_IFACE) else {
                return snapshot;
            };
            self.watch(wireless.clone());

            let active_ap_path = get_object_path(&wireless, "ActiveAccessPoint");

            for ap_path in get_object_paths(&wireless, "AccessPoints") {
                let Some(ap) = new_proxy_sync(&connection, &ap_path, NM_AP_IFACE) else { continue };
                self.watch(ap.clone());

                let ssid_bytes = get_bytes(&ap, "Ssid");
                let flags = get_u32(&ap, "Flags").unwrap_or(0);
                let wpa_flags = get_u32(&ap, "WpaFlags").unwrap_or(0);
                let rsn_flags = get_u32(&ap, "RsnFlags").unwrap_or(0);

                snapshot.access_points.push(AccessPointInfo {
                    active: active_ap_path.as_deref() == Some(ap_path.as_str()),
                    path: ap_path,
                    ssid: decode_ssid(&ssid_bytes),
                    ssid_bytes,
                    strength: get_u8(&ap, "Strength").unwrap_or(0),
                    secured: ap_is_secured(flags, wpa_flags, rsn_flags),
                });
            }

            snapshot.access_points = dedupe_and_sort_access_points(snapshot.access_points);
            if let Some(active) = snapshot.access_points.iter().find(|ap| ap.active) {
                snapshot.wifi_ssid = Some(active.ssid.clone());
                snapshot.wifi_strength = Some(active.strength);
            }
        }

        if let Some((_, device)) = ethernet_device {
            snapshot.ethernet_available = true;
            self.watch(device.clone());
            if let Some(interface) = get_string(&device, "Interface") {
                let (state, ip) = ethernet_link_state(&interface);
                snapshot.ethernet_state = Some(state);
                snapshot.ethernet_ip = ip;
            }
        }

        snapshot
    }

    fn wifi_device_path(&self) -> Option<String> {
        let root = self.root.as_ref()?;
        get_object_paths(root, "Devices").into_iter().find(|path| {
            self.connection
                .as_ref()
                .and_then(|connection| new_proxy_sync(connection, path, NM_DEVICE_IFACE))
                .and_then(|device| get_u32(&device, "DeviceType"))
                == Some(NM_DEVICE_TYPE_WIFI)
        })
    }

    fn ethernet_device_path(&self) -> Option<String> {
        let root = self.root.as_ref()?;
        get_object_paths(root, "Devices").into_iter().find(|path| {
            self.connection
                .as_ref()
                .and_then(|connection| new_proxy_sync(connection, path, NM_DEVICE_IFACE))
                .and_then(|device| get_u32(&device, "DeviceType"))
                == Some(NM_DEVICE_TYPE_ETHERNET)
        })
    }

    pub fn scan_wifi(&self) {
        let (Some(connection), Some(device_path)) = (&self.connection, self.wifi_device_path()) else { return };
        let Some(wireless) = new_proxy_sync(connection, &device_path, NM_WIRELESS_IFACE) else { return };

        let options: HashMap<String, glib::Variant> = HashMap::new();
        wireless.call(
            "RequestScan",
            Some(&(options,).to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    tracing::debug!(%error, "wifi scan request failed");
                }
            },
        );
    }

    /// `on_result` fires exactly once, on the main loop, once
    /// AddAndActivateConnection's reply (or failure) comes back - the
    /// caller's only way to know a connect attempt actually finished,
    /// since a successful one is otherwise silent until the next
    /// `changed_tx` refresh happens to show the AP as active.
    pub fn connect_wifi(&self, ap_path: &str, ssid: &[u8], psk: Option<&str>, on_result: impl FnOnce(Result<(), String>) + 'static) {
        let (Some(_connection), Some(root), Some(device_path)) = (&self.connection, &self.root, self.wifi_device_path()) else {
            on_result(Err("Wi-Fi is not available.".to_string()));
            return;
        };

        let mut wireless: HashMap<String, glib::Variant> = HashMap::new();
        wireless.insert("ssid".to_string(), ssid.to_variant());

        let mut settings: HashMap<String, HashMap<String, glib::Variant>> = HashMap::new();
        settings.insert("802-11-wireless".to_string(), wireless);

        if let Some(psk) = psk.filter(|psk| !psk.is_empty()) {
            let mut security: HashMap<String, glib::Variant> = HashMap::new();
            security.insert("key-mgmt".to_string(), "wpa-psk".to_variant());
            security.insert("psk".to_string(), psk.to_variant());
            settings.insert("802-11-wireless-security".to_string(), security);
        }

        let parameters = (settings, glib::variant::ObjectPath::try_from(device_path).unwrap(), glib::variant::ObjectPath::try_from(ap_path).unwrap());

        let tx = self.changed_tx.clone();
        root.call(
            "AddAndActivateConnection",
            Some(&parameters.to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            move |result| match result {
                Ok(_) => {
                    let _ = tx.try_send(());
                    on_result(Ok(()));
                }
                Err(error) => {
                    tracing::warn!(%error, "could not connect to that network");
                    on_result(Err(error.to_string()));
                }
            },
        );
    }

    /// Finds the saved connection profile whose `802-11-wireless.ssid`
    /// matches and deletes it - a no-op if there is none.
    pub fn forget_wifi(&self, ssid: &[u8]) {
        let Some(connection) = &self.connection else { return };
        let Some(settings_service) = new_proxy_sync(connection, NM_SETTINGS_PATH, NM_SETTINGS_IFACE) else { return };

        for path in get_object_paths(&settings_service, "Connections") {
            let Some(candidate) = new_proxy_sync(connection, &path, NM_SETTINGS_CONNECTION_IFACE) else { continue };

            let Ok(reply) =
                candidate.call_sync("GetSettings", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE)
            else {
                continue;
            };
            let Some(settings) = reply.child_value(0).get::<HashMap<String, HashMap<String, glib::Variant>>>() else {
                continue;
            };
            let Some(candidate_ssid) =
                settings.get("802-11-wireless").and_then(|wireless| wireless.get("ssid")).map(|v| v.data_as_bytes().to_vec())
            else {
                continue;
            };

            if candidate_ssid == ssid {
                candidate.call(
                    "Delete",
                    None,
                    gio::DBusCallFlags::NONE,
                    -1,
                    gio::Cancellable::NONE,
                    |result| {
                        if let Err(error) = result {
                            tracing::warn!(%error, "could not forget that network");
                        }
                    },
                );
                return;
            }
        }
    }

    fn apply_ethernet_ip4(&self, method: &str, address: Option<&str>, prefix: u32, gateway: Option<&str>, dns: Option<&str>) {
        let (Some(_connection), Some(root), Some(device_path)) = (&self.connection, &self.root, self.ethernet_device_path()) else {
            return;
        };

        let mut ip4: HashMap<String, glib::Variant> = HashMap::new();
        ip4.insert("method".to_string(), method.to_variant());

        if method == "manual" {
            if let Some(address) = address {
                // Modern NetworkManager's "address-data" property: an
                // array of {"address": s, "prefix": u} dicts - simpler to
                // build correctly than the legacy "addresses" aau
                // (network-byte-order-u32) format libnm also still emits.
                let mut entry: HashMap<String, glib::Variant> = HashMap::new();
                entry.insert("address".to_string(), address.to_variant());
                entry.insert("prefix".to_string(), prefix.to_variant());
                ip4.insert("address-data".to_string(), vec![entry].to_variant());
            }
            if let Some(gateway) = gateway.filter(|gateway| !gateway.is_empty()) {
                ip4.insert("gateway".to_string(), gateway.to_variant());
            }
            if let Some(dns) = dns.filter(|dns| !dns.is_empty()) {
                let servers: Vec<String> = dns.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
                if !servers.is_empty() {
                    ip4.insert("dns".to_string(), servers.to_variant());
                }
            }
        }

        let mut connection_setting: HashMap<String, glib::Variant> = HashMap::new();
        connection_setting.insert("id".to_string(), "Wired connection".to_variant());
        connection_setting.insert("type".to_string(), "802-3-ethernet".to_variant());

        let mut settings: HashMap<String, HashMap<String, glib::Variant>> = HashMap::new();
        settings.insert("connection".to_string(), connection_setting);
        settings.insert("802-3-ethernet".to_string(), HashMap::new());
        settings.insert("ipv4".to_string(), ip4);

        let parameters = (
            settings,
            glib::variant::ObjectPath::try_from(device_path).unwrap(),
            glib::variant::ObjectPath::try_from("/").unwrap(),
        );

        let tx = self.changed_tx.clone();
        root.call(
            "AddAndActivateConnection",
            Some(&parameters.to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            move |result| match result {
                Ok(_) => {
                    let _ = tx.try_send(());
                }
                Err(error) => tracing::warn!(%error, "could not apply the wired connection"),
            },
        );
    }

    pub fn set_ethernet_dhcp(&self) {
        self.apply_ethernet_ip4("auto", None, 0, None, None);
    }

    pub fn set_ethernet_static(&self, address: &str, prefix: u32, gateway: Option<&str>, dns: Option<&str>) {
        self.apply_ethernet_ip4("manual", Some(address), prefix, gateway, dns);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not part of the normal suite (needs a real system bus + NetworkManager,
    /// and prints rather than asserts much): a quick live sanity check, run
    /// manually with `cargo test --lib network_manager::tests::live_smoke_test
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_smoke_test() {
        let (mut client, _rx) = NetworkManagerClient::new();
        println!("available: {}", client.is_available());
        let snapshot = client.refresh();
        println!("wifi_available: {}", snapshot.wifi_available);
        println!("ethernet_available: {}", snapshot.ethernet_available);
        println!("ethernet_state: {:?}", snapshot.ethernet_state);
        for ap in &snapshot.access_points {
            println!("  ap: ssid={:?} strength={} secured={} active={}", ap.ssid, ap.strength, ap.secured, ap.active);
        }
    }

    #[test]
    fn device_state_mapping() {
        assert_eq!(device_state_from_wire(100), DeviceState::Activated);
        assert_eq!(device_state_from_wire(10), DeviceState::Unavailable);
        assert_eq!(device_state_from_wire(20), DeviceState::Unavailable);
        assert_eq!(device_state_from_wire(30), DeviceState::Unavailable);
        assert_eq!(device_state_from_wire(40), DeviceState::Connecting);
        assert_eq!(device_state_from_wire(0), DeviceState::Connecting);
    }

    fn ap(ssid: &str, strength: u8, active: bool) -> AccessPointInfo {
        AccessPointInfo {
            path: format!("/ap/{ssid}/{strength}"),
            ssid: ssid.to_string(),
            ssid_bytes: ssid.as_bytes().to_vec(),
            strength,
            secured: false,
            active,
        }
    }

    #[test]
    fn dedupe_keeps_strongest_bssid_per_ssid() {
        let result = dedupe_and_sort_access_points(vec![ap("Home", 40, false), ap("Home", 90, false), ap("Home", 60, false)]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].strength, 90);
    }

    #[test]
    fn dedupe_prefers_active_bssid_even_if_weaker() {
        let result = dedupe_and_sort_access_points(vec![ap("Home", 95, false), ap("Home", 40, true)]);
        assert_eq!(result.len(), 1);
        assert!(result[0].active);
        assert_eq!(result[0].strength, 40);
    }

    #[test]
    fn dedupe_never_merges_hidden_networks() {
        let result = dedupe_and_sort_access_points(vec![ap("", 40, false), ap("", 90, false)]);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn sort_is_active_then_strength_then_alphabetical() {
        let result = dedupe_and_sort_access_points(vec![ap("Zebra", 50, false), ap("Alpha", 50, false), ap("Coffee", 90, false), ap("Office", 30, true)]);
        let names: Vec<&str> = result.iter().map(|ap| ap.ssid.as_str()).collect();
        assert_eq!(names, vec!["Office", "Coffee", "Alpha", "Zebra"]);
    }

    #[test]
    fn secured_detection() {
        assert!(!ap_is_secured(0, 0, 0));
        assert!(ap_is_secured(0x1, 0, 0)); // NM_802_11_AP_FLAGS_PRIVACY
        assert!(ap_is_secured(0, 0x100, 0)); // any nonzero WpaFlags
        assert!(ap_is_secured(0, 0, 0x100)); // any nonzero RsnFlags
    }

    #[test]
    fn strength_thresholds() {
        assert_eq!(strength_icon_name(100), "network-wireless-signal-excellent-symbolic");
        assert_eq!(strength_icon_name(80), "network-wireless-signal-excellent-symbolic");
        assert_eq!(strength_icon_name(79), "network-wireless-signal-good-symbolic");
        assert_eq!(strength_icon_name(55), "network-wireless-signal-good-symbolic");
        assert_eq!(strength_icon_name(54), "network-wireless-signal-ok-symbolic");
        assert_eq!(strength_icon_name(30), "network-wireless-signal-ok-symbolic");
        assert_eq!(strength_icon_name(29), "network-wireless-signal-weak-symbolic");
        assert_eq!(strength_icon_name(0), "network-wireless-signal-weak-symbolic");
    }

    #[test]
    fn ssid_decoding() {
        assert_eq!(decode_ssid(b"MyNetwork"), "MyNetwork");
        assert_eq!(decode_ssid(b""), "");
        // Not valid UTF-8: lossy-decodes rather than panicking.
        assert_eq!(decode_ssid(&[0xff, 0xfe]), "\u{fffd}\u{fffd}");
    }
}
