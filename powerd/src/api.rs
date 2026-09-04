// Gamepad Shell - power daemon: D-Bus API
//
// The private `com.ubuntu.Gamepad.Power1` API the shell's Settings >
// Performance page and Quick Access Menu talk to for TDP control - see
// backend.rs for the Intel RAPL / AMD ryzenadj split this hides behind
// a single vendor-agnostic surface.
//
// Unlike btinputd's BtInput1 API, there is no external state to watch:
// nothing else on this system changes the TDP limit out from under this
// daemon (same "single writer" assumption the shell's own
// volume_manager.rs/backlight_manager.rs already make), so this is a
// plain synchronous-under-the-hood read/write surface with no
// background watch loop or change signal.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::interface;

use crate::backend::{Backend, Vendor};
use crate::gpu::{GpuProfile, XeGpu};

const BUS_NAME: &str = "com.ubuntu.Gamepad.Power";
const OBJECT_PATH: &str = "/com/ubuntu/Gamepad/Power";

/// Same retry reasoning as btinputd's own register(): this daemon can
/// start before gamepad-connect-setup.sh (see gamepad-model/build.sh)
/// has written the matching dbus policy file and reloaded dbus.service,
/// so an early request_name() is expected to fail at least once on a
/// fresh boot.
const REGISTER_RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// Refuses a second SetTdpWatts call within this long of the last one -
/// nothing on this appliance needs to change TDP faster than a human can
/// press a button, and rapid re-writes are exactly the pattern most
/// likely to upset a power controller with no debounce of its own (the
/// ryzenadj backend especially - see that module's doc comment on why
/// its own safety margin is thinner than RAPL's).
const MIN_SET_INTERVAL: Duration = Duration::from_millis(500);

pub struct PowerApi {
    backend: Arc<Backend>,
    vendor: Vendor,
    last_set: Arc<Mutex<Option<Instant>>>,
    /// `None` on anything but the verified xe path - see gpu.rs's module
    /// doc comment.
    gpu: Option<Arc<XeGpu>>,
    last_gpu_set: Arc<Mutex<Option<Instant>>>,
    /// The same system-bus connection `run()` registers this object on -
    /// cheap to clone (an `Arc` under the hood, per zbus's own docs), kept
    /// here so `fix_controller_mode()` can call `org.freedesktop.login1`
    /// directly rather than opening a second connection just for that.
    conn: zbus::Connection,
}

#[interface(name = "com.ubuntu.Gamepad.Power1")]
impl PowerApi {
    #[zbus(property)]
    fn vendor(&self) -> String {
        self.vendor.as_str().to_string()
    }

    #[zbus(property)]
    fn available(&self) -> bool {
        !matches!(*self.backend, Backend::Unavailable)
    }

    #[zbus(property)]
    fn min_watts(&self) -> u32 {
        self.backend.bounds_watts().map(|(min, _)| min).unwrap_or(0)
    }

    #[zbus(property)]
    fn max_watts(&self) -> u32 {
        self.backend.bounds_watts().map(|(_, max)| max).unwrap_or(0)
    }

    #[zbus(property)]
    fn tdp_watts(&self) -> u32 {
        self.backend.current_watts().unwrap_or(0)
    }

    fn set_tdp_watts(&self, watts: u32) -> zbus::fdo::Result<()> {
        {
            let mut last_set = self.last_set.lock().expect("last_set mutex poisoned");
            if let Some(last) = *last_set {
                if last.elapsed() < MIN_SET_INTERVAL {
                    return Err(zbus::fdo::Error::LimitsExceeded("TDP changes are rate-limited".to_string()));
                }
            }
            *last_set = Some(Instant::now());
        }

        tracing::info!(watts, vendor = self.vendor.as_str(), "setting TDP");
        self.backend.set_watts(watts).map_err(zbus::fdo::Error::Failed)
    }

    #[zbus(property)]
    fn gpu_available(&self) -> bool {
        self.gpu.is_some()
    }

    /// One of GpuProfile's nicks, or "unknown" - see
    /// XeGpu::current_profile()'s own doc comment for when that happens
    /// (not just "no backend"), and gpu.rs's module doc comment for why
    /// there is no equivalent property at all on non-xe hardware.
    #[zbus(property)]
    fn gpu_profile(&self) -> String {
        self.gpu
            .as_ref()
            .and_then(|gpu| gpu.current_profile())
            .map(|profile| profile.as_str().to_string())
            .unwrap_or_else(|| "unknown".to_string())
    }

    fn set_gpu_profile(&self, profile: String) -> zbus::fdo::Result<()> {
        let Some(gpu) = &self.gpu else {
            return Err(zbus::fdo::Error::Failed("no GPU clock scaling backend on this hardware".to_string()));
        };
        let Some(profile) = GpuProfile::from_str(&profile) else {
            return Err(zbus::fdo::Error::InvalidArgs(format!("unknown GPU profile {profile:?}")));
        };

        {
            let mut last_set = self.last_gpu_set.lock().expect("last_gpu_set mutex poisoned");
            if let Some(last) = *last_set {
                if last.elapsed() < MIN_SET_INTERVAL {
                    return Err(zbus::fdo::Error::LimitsExceeded("GPU profile changes are rate-limited".to_string()));
                }
            }
            *last_set = Some(Instant::now());
        }

        tracing::info!(profile = profile.as_str(), "setting GPU clock profile");
        gpu.set_profile(profile).map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// The MSI Claw controller-mode fix, only ever called from the
    /// shell's own L1+L2+R1+R2-held-for-20s chord
    /// (`shell/src/main.rs`'s `track_controller_fix_chord()`) via
    /// `TdpManagerClient::fix_controller_mode()` - see msi_claw.rs's
    /// module doc comment for why this is deliberately not something
    /// that runs on its own any more, and DPAD_DEBUG_NOTES.md's
    /// chord-trigger entry for the two live incidents that led here.
    ///
    /// Always reboots, whether or not
    /// `msi_claw::send_switch_to_desktop_mode()` found a matching hidraw
    /// node - there is no reliable way to read the controller's actual
    /// mode to decide whether the reboot is actually necessary (see that
    /// function's own doc comment), and this is only ever reached after
    /// someone has already deliberately held the chord for a full 20
    /// seconds specifically because something is visibly wrong, so a
    /// "did nothing, but rebooted anyway" outcome is an acceptable cost
    /// next to leaving them stuck.
    async fn fix_controller_mode(&self) -> zbus::fdo::Result<()> {
        tracing::info!("FixControllerMode requested (chord-triggered)");
        gamepad_powerd::msi_claw::send_switch_to_desktop_mode();

        self.conn
            .call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"), "Reboot", &(true,))
            .await
            .map_err(|error| {
                tracing::warn!(%error, "FixControllerMode: logind Reboot call failed");
                zbus::fdo::Error::Failed(format!("reboot request failed: {error}"))
            })?;

        Ok(())
    }
}

async fn register(conn: &zbus::Connection, api: PowerApi) -> zbus::Result<()> {
    conn.object_server().at(OBJECT_PATH, api).await?;
    conn.request_name(BUS_NAME).await?;
    tracing::info!(bus_name = BUS_NAME, path = OBJECT_PATH, "registered Power1 API");
    Ok(())
}

/// Detects the backend once (hardware does not change at runtime) and
/// retries registration until it succeeds - see REGISTER_RETRY_INTERVAL's
/// doc comment for why a one-shot attempt is not enough on a fresh boot.
pub async fn run(conn: zbus::Connection) {
    let (vendor, backend) = Backend::detect();
    tracing::info!(vendor = vendor.as_str(), available = !matches!(backend, Backend::Unavailable), "TDP backend detected");

    let backend = Arc::new(backend);
    let last_set = Arc::new(Mutex::new(None));

    let gpu = XeGpu::detect().map(Arc::new);
    tracing::info!(gpu_available = gpu.is_some(), "GPU clock scaling backend detected");
    let last_gpu_set = Arc::new(Mutex::new(None));

    loop {
        let api = PowerApi {
            backend: backend.clone(),
            vendor,
            last_set: last_set.clone(),
            gpu: gpu.clone(),
            last_gpu_set: last_gpu_set.clone(),
            conn: conn.clone(),
        };
        match register(&conn, api).await {
            Ok(()) => break,
            Err(error) => {
                tracing::warn!(%error, "failed to register Power1 API, retrying");
                tokio::time::sleep(REGISTER_RETRY_INTERVAL).await;
            }
        }
    }
}
