// Gamepad Shell - TDP control (via gamepad-powerd's private D-Bus API)
//
// A thin client of gamepad-powerd's `com.ubuntu.Gamepad.Power1` API
// (system bus) - same reasoning as bluetooth_manager.rs being a thin
// client of btinputd: the daemon owns the actual privileged hardware
// access (RAPL on Intel, ryzenadj on AMD - see powerd/src/backend.rs),
// this just reads its properties and calls SetTdpWatts. See
// powerd/src/ryzenadj.rs's doc comment before trusting anything this
// reports on AMD hardware - that backend is unverified against real
// silicon.
//
// Unlike bluetooth_manager.rs, there is no live-change subscription:
// nothing else on this system changes the TDP limit out from under the
// shell (same "single writer" assumption volume_manager.rs and
// backlight_manager.rs already make), so this just re-reads fresh on
// demand rather than watching for external changes over a signal.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use gio::prelude::*;

const POWER_BUS_NAME: &str = "com.ubuntu.Gamepad.Power";
const POWER_PATH: &str = "/com/ubuntu/Gamepad/Power";
const POWER_IFACE: &str = "com.ubuntu.Gamepad.Power1";

/// Same retry cadence as bluetooth_manager.rs's RECONNECT_RETRY_INTERVAL,
/// for the identical reason: a real, observed-live startup race between
/// this shell's own session and gamepad-powerd's (a separate system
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
        Some(POWER_BUS_NAME),
        POWER_PATH,
        POWER_IFACE,
        gio::Cancellable::NONE,
    )
    .inspect_err(|error| tracing::debug!(%error, "no com.ubuntu.Gamepad.Power (gamepad-powerd not running?)"))
    .ok()
}

/// Live handle to gamepad-powerd's TDP API. `is_available()` is `false`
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
}

impl TdpManagerClient {
    pub fn new() -> Self {
        Self { proxy: RefCell::new(connect_proxy()), last_reconnect_attempt: Cell::new(None) }
    }

    fn available_property(&self) -> bool {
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
        let watts = proxy.cached_property("TdpWatts")?.get::<u32>()?;
        let min_watts = proxy.cached_property("MinWatts")?.get::<u32>()?;
        let max_watts = proxy.cached_property("MaxWatts")?.get::<u32>()?;
        Some(TdpState { watts, min_watts, max_watts })
    }

    pub fn set_watts(&self, watts: u32) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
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

    /// `false` on anything but the powerd's verified xe backend - see
    /// powerd/src/gpu.rs's module doc comment for why i915/amdgpu are not
    /// implemented there yet.
    pub fn gpu_available(&self) -> bool {
        self.proxy.borrow().as_ref().is_some_and(|proxy| proxy.cached_property("GpuAvailable").and_then(|v| v.get::<bool>()).unwrap_or(false))
    }

    /// One of "battery-saver"/"balanced"/"performance"/"unknown" - see
    /// powerd's GpuProfile::as_str()/XeGpu::current_profile().
    pub fn gpu_profile(&self) -> String {
        self.proxy
            .borrow()
            .as_ref()
            .and_then(|proxy| proxy.cached_property("GpuProfile"))
            .and_then(|v| v.get::<String>())
            .unwrap_or_else(|| "unknown".to_string())
    }

    pub fn set_gpu_profile(&self, profile: &str) {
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

    /// Fires gamepad-powerd's `FixControllerMode` - see that method's own
    /// doc comment in powerd/src/api.rs for what it actually does
    /// (resend the MSI Claw's switch-to-Desktop-Mode command, then reboot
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

    /// Fires gamepad-powerd's `FixControllerModeLive` - the same
    /// switch-to-Desktop-Mode resend as `fix_controller_mode()`, but
    /// **no reboot** and independently rate-limited on the daemon side
    /// (see `FixControllerModeLive`'s own doc comment in
    /// powerd/src/api.rs). Only ever called from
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
