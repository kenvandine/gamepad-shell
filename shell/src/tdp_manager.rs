// Gamepad Shell - TDP control (via gamepadd's private D-Bus API)
//
// A thin client of gamepadd's `com.ubuntu.Gamepad.Daemon1` API (system
// bus) - same reasoning as bluetooth_manager.rs being a thin client of
// btinputd: the daemon owns the actual privileged hardware access (RAPL
// on Intel, ryzenadj on AMD - see gamepadd/src/backend.rs), this just
// reads its properties and calls SetTdpWatts. See
// gamepadd/src/ryzenadj.rs's doc comment before trusting anything this
// reports on AMD hardware - that backend is unverified against real
// silicon.
//
// The optional Steam bridge/profile worker is another writer. Refresh
// properties on demand (at most once per second) until gamepadd provides
// live property-change signals.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use gio::prelude::*;

const DAEMON_BUS_NAME: &str = "com.ubuntu.Gamepad.Daemon";
const DAEMON_PATH: &str = "/com/ubuntu/Gamepad/Daemon";
const DAEMON_IFACE: &str = "com.ubuntu.Gamepad.Daemon1";

/// Same retry cadence as bluetooth_manager.rs's RECONNECT_RETRY_INTERVAL,
/// for the identical reason: a real, observed-live startup race between
/// this shell's own session and gamepadd's (a separate system
/// service).
const RECONNECT_RETRY_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TdpState {
    pub watts: u32,
    pub min_watts: u32,
    pub max_watts: u32,
}

fn connect_proxy() -> Option<gio::DBusProxy> {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .inspect_err(|error| tracing::debug!(%error, "no system bus"))
        .ok()?;

    gio::DBusProxy::new_sync(
        &connection,
        gio::DBusProxyFlags::NONE,
        None,
        Some(DAEMON_BUS_NAME),
        DAEMON_PATH,
        DAEMON_IFACE,
        gio::Cancellable::NONE,
    )
    .inspect_err(|error| tracing::debug!(%error, "no com.ubuntu.Gamepad.Daemon (gamepadd not running?)"))
    .ok()
}

/// Live handle to gamepadd's TDP API. `is_available()` is `false`
/// (rather than this whole type being `Option`-wrapped) both when the
/// daemon itself is not reachable on the system bus, and when it is
/// reachable but reports its own `Available` property (no RAPL zone or
/// ryzenadj binary found) as false - callers show both cases the same
/// way rather than treating either as an error.
pub struct TdpManagerClient {
    /// `RefCell`, not a plain field - see bluetooth_manager.rs's
    /// identical `proxy` field doc comment for the startup-race this
    /// exists to recover from.
    proxy: RefCell<Option<gio::DBusProxy>>,
    last_reconnect_attempt: Cell<Option<Instant>>,
    last_set_watts: Cell<Option<u32>>,
    last_set_gpu_profile: RefCell<Option<String>>,
    last_set_platform_profile: RefCell<Option<String>>,
    last_set_charge_limit: Cell<Option<u8>>,
    last_refresh: Cell<Option<Instant>>,
}

impl TdpManagerClient {
    pub fn new() -> Self {
        Self {
            proxy: RefCell::new(connect_proxy()),
            last_reconnect_attempt: Cell::new(None),
            last_set_watts: Cell::new(None),
            last_set_gpu_profile: RefCell::new(None),
            last_set_platform_profile: RefCell::new(None),
            last_set_charge_limit: Cell::new(None),
            last_refresh: Cell::new(None),
        }
    }

    fn refresh_properties(&self) -> bool {
        if self.last_refresh.get().is_some_and(|last| last.elapsed() < Duration::from_secs(1)) {
            return self.proxy.borrow().is_some();
        }
        let result = {
            let borrowed = self.proxy.borrow();
            let Some(proxy) = borrowed.as_ref() else { return false };
            proxy.connection().call_sync(
                Some(DAEMON_BUS_NAME), DAEMON_PATH, "org.freedesktop.DBus.Properties",
                "GetAll", Some(&(DAEMON_IFACE,).to_variant()), None,
                gio::DBusCallFlags::NONE, 1000, gio::Cancellable::NONE,
            )
        };
        match result {
            Ok(reply) => {
                let Some((properties,)) = reply.get::<(std::collections::HashMap<String, glib::Variant>,)>() else {
                    tracing::warn!("invalid gamepadd GetAll reply");
                    *self.proxy.borrow_mut() = None;
                    return false;
                };
                if let Some(proxy) = self.proxy.borrow().as_ref() {
                    for (name, value) in properties {
                        proxy.set_cached_property(&name, Some(&value));
                    }
                }
                self.last_set_watts.set(None);
                self.last_set_charge_limit.set(None);
                self.last_set_gpu_profile.borrow_mut().take();
                self.last_set_platform_profile.borrow_mut().take();
                self.last_refresh.set(Some(Instant::now()));
                true
            }
            Err(error) => {
                tracing::debug!(%error, "cannot refresh gamepadd properties; reconnecting");
                *self.proxy.borrow_mut() = None;
                self.last_refresh.set(None);
                false
            }
        }
    }

    fn available_property(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| proxy.cached_property("Available").and_then(|v| v.get::<bool>()).unwrap_or(false))
    }

    pub fn is_available(&self) -> bool {
        self.available_property()
    }

    /// Same shape as bluetooth_manager.rs's `try_reconnect()` - safe to
    /// call unconditionally and often, a no-op once already connected.
    pub fn try_reconnect(&self) {
        if self.proxy.borrow().is_some() {
            return;
        }
        if self.last_reconnect_attempt.get().is_some_and(|last| last.elapsed() < RECONNECT_RETRY_INTERVAL) {
            return;
        }
        self.last_reconnect_attempt.set(Some(Instant::now()));
        *self.proxy.borrow_mut() = connect_proxy();
    }

    pub fn vendor(&self) -> Option<String> {
        self.proxy.borrow().as_ref()?.cached_property("Vendor")?.get::<String>()
    }

    pub fn state(&self) -> Option<TdpState> {
        if !self.available_property() {
            return None;
        }
        let borrowed = self.proxy.borrow();
        let proxy = borrowed.as_ref()?;
        let min_watts = proxy.cached_property("MinWatts")?.get::<u32>()?;
        let max_watts = proxy.cached_property("MaxWatts")?.get::<u32>()?;
        let dbus_watts = proxy.cached_property("TdpWatts")?.get::<u32>()?;

        // If we have locally set a value this session, prefer it (since gamepadd's D-Bus
        // interface does not emit PropertiesChanged signals on writes).
        // If D-Bus reports 0 (which AMD ryzenadj returns prior to the first write),
        // initialize to a sensible baseline (15W clamped within bounds) rather than 0W.
        let watts = if let Some(local) = self.last_set_watts.get() {
            local.clamp(min_watts, max_watts)
        } else if dbus_watts > 0 {
            dbus_watts.clamp(min_watts, max_watts)
        } else {
            15u32.clamp(min_watts, max_watts)
        };
        Some(TdpState { watts, min_watts, max_watts })
    }

    pub fn set_watts(&self, watts: u32) {
        self.last_set_watts.set(Some(watts));
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        // gamepadd's lenovo-wmi backend can only apply a TDP in the
        // firmware's "custom" platform profile and switches to it itself -
        // mirror that locally so the Power Profile row doesn't keep
        // showing the preset the write just left (no PropertiesChanged
        // comes back, see state()).
        if proxy.cached_property("TdpBackend").and_then(|v| v.get::<String>()).as_deref() == Some("lenovo-wmi") {
            *self.last_set_platform_profile.borrow_mut() = Some("custom".to_string());
        }
        proxy.call(
            "SetTdpWatts",
            Some(&(watts,).to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    tracing::warn!(%error, "SetTdpWatts failed");
                }
            },
        );
    }

    /// `false` on anything but gamepadd's verified xe backend - see
    /// gamepadd/src/gpu.rs's module doc comment for why i915/amdgpu are not
    /// implemented there yet.
    pub fn gpu_available(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| proxy.cached_property("GpuAvailable").and_then(|v| v.get::<bool>()).unwrap_or(false))
    }

    /// One of "battery-saver"/"balanced"/"performance"/"unknown" - see
    /// gamepadd's GpuProfile::as_str()/XeGpu::current_profile().
    pub fn gpu_profile(&self) -> String {
        if !self.refresh_properties() {
            return "unknown".into();
        }
        if let Some(local) = self.last_set_gpu_profile.borrow().as_ref() {
            return local.clone();
        }
        self.proxy
            .borrow()
            .as_ref()
            .and_then(|proxy| proxy.cached_property("GpuProfile"))
            .and_then(|v| v.get::<String>())
            .unwrap_or_else(|| "unknown".to_string())
    }

    pub fn set_gpu_profile(&self, profile: &str) {
        *self.last_set_gpu_profile.borrow_mut() = Some(profile.to_string());
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        proxy.call(
            "SetGpuProfile",
            Some(&(profile,).to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    tracing::warn!(%error, "SetGpuProfile failed");
                }
            },
        );
    }

    /// `false` on hardware with no `charge_control_end_threshold` sysfs
    /// attribute - see gamepadd/src/battery.rs's module doc comment (not
    /// present on this project's own MSI Claw test unit).
    pub fn battery_charge_limit_available(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| {
            proxy.cached_property("BatteryChargeLimitAvailable").and_then(|v| v.get::<bool>()).unwrap_or(false)
        })
    }

    /// `None` if unavailable - see `battery_charge_limit_available()`.
    pub fn battery_charge_limit_percent(&self) -> Option<u8> {
        if !self.battery_charge_limit_available() {
            return None;
        }
        if let Some(local) = self.last_set_charge_limit.get() {
            return Some(local);
        }
        self.proxy.borrow().as_ref()?.cached_property("BatteryChargeLimitPercent")?.get::<u8>()
    }

    pub fn set_battery_charge_limit_percent(&self, percent: u8) {
        self.last_set_charge_limit.set(Some(percent));
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        proxy.call(
            "SetBatteryChargeLimitPercent",
            Some(&(percent,).to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    tracing::warn!(%error, "SetBatteryChargeLimitPercent failed");
                }
            },
        );
    }

    /// `false` on hardware with no `/sys/firmware/acpi/platform_profile` -
    /// see gamepadd/src/platform_profile.rs's module doc comment (not
    /// present on this project's own MSI Claw test unit).
    pub fn platform_profile_available(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| {
            proxy.cached_property("PlatformProfileAvailable").and_then(|v| v.get::<bool>()).unwrap_or(false)
        })
    }

    /// This device's valid `set_platform_profile()` values - empty if
    /// unavailable, see `PlatformProfile::choices()`'s own doc comment in
    /// gamepadd for why there is no fixed vocabulary to assume instead.
    pub fn platform_profile_choices(&self) -> Vec<String> {
        if !self.refresh_properties() {
            return Vec::new();
        }
        self.proxy
            .borrow()
            .as_ref()
            .and_then(|proxy| proxy.cached_property("PlatformProfileChoices"))
            .and_then(|v| v.get::<Vec<String>>())
            .unwrap_or_default()
    }

    /// One of `platform_profile_choices()`'s values, or "unknown" - same
    /// convention `gpu_profile()` uses.
    pub fn platform_profile(&self) -> String {
        if !self.refresh_properties() {
            return "unknown".into();
        }
        if let Some(local) = self.last_set_platform_profile.borrow().as_ref() {
            return local.clone();
        }
        self.proxy
            .borrow()
            .as_ref()
            .and_then(|proxy| proxy.cached_property("PlatformProfile"))
            .and_then(|v| v.get::<String>())
            .unwrap_or_else(|| "unknown".to_string())
    }

    pub fn set_platform_profile(&self, profile: &str) {
        *self.last_set_platform_profile.borrow_mut() = Some(profile.to_string());
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        proxy.call(
            "SetPlatformProfile",
            Some(&(profile,).to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    tracing::warn!(%error, "SetPlatformProfile failed");
                }
            },
        );
    }

    /// Fires gamepadd's `FixControllerMode` - see that method's own
    /// doc comment in gamepadd/src/api.rs for what it actually does
    /// (resend the MSI Claw's switch-to-XInput-Mode command, then reboot
    /// unconditionally). Only ever called from
    /// `main.rs::track_controller_fix_chord()`'s 20-second hold timer -
    /// see DPAD_DEBUG_NOTES.md's chord-trigger entry for why this exists
    /// as a deliberate, rarely-reached action rather than something run
    /// automatically.
    pub fn fix_controller_mode(&self) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        tracing::info!("requesting FixControllerMode (chord-triggered)");
        proxy.call("FixControllerMode", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, |result| {
            if let Err(error) = result {
                tracing::warn!(%error, "FixControllerMode failed");
            }
        });
    }

    /// Fires gamepadd's `FixControllerModeLive` - the same
    /// switch-to-Desktop-Mode resend as `fix_controller_mode()`, but
    /// **no reboot** and independently rate-limited on the daemon side
    /// (see `FixControllerModeLive`'s own doc comment in
    /// gamepadd/src/api.rs). Only ever called from
    /// `main.rs::handle_msi_claw_drift_detected()`, itself gated behind
    /// `GAMEPAD_MSI_DRIFT_AUTOFIX` and its own cooldown/attempt cap - see
    /// that function's doc comment. Expected to run unattended (unlike
    /// the chord), so failures here just log at `warn!`; the caller owns
    /// any further consequence.
    pub fn fix_controller_mode_live(&self) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        tracing::info!("requesting FixControllerModeLive (drift-detector-triggered)");
        proxy.call("FixControllerModeLive", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, |result| {
            if let Err(error) = result {
                tracing::warn!(%error, "FixControllerModeLive failed");
            }
        });
    }
}
