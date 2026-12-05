// Gamepad Shell - gamepadd: D-Bus API
//
// The private `com.ubuntu.Gamepad.Daemon1` API the shell's Settings >
// Performance page and Quick Access Menu talk to for TDP control (and,
// since the controller-mode fixup landed, the L1+L2+R1+R2 chord and the
// live drift detector talk to for that) - see backend.rs for the Intel
// RAPL / AMD ryzenadj split the TDP half hides behind a single vendor-
// agnostic surface. Named `Daemon1`, not `Power1` (its name until this
// crate was `gamepad-powerd`) - see main.rs's own doc comment for why:
// this API covers more than power now.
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

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::interface;
use zbus::object_server::SignalEmitter;

use crate::backend::{Backend, Vendor};
use crate::battery::Battery;
use crate::gpu::{GpuProfile, XeGpu};
use crate::platform_profile::PlatformProfile;
use crate::snapd_client;
use gamepadd::device_settings::DeviceSettings;
use gamepadd::phone_setup;
use gamepadd::pins::{self, PinState, PinStore};
use gamepadd::profiles::{self, Profile, ProfileError, Registry, Role, Session};

const BUS_NAME: &str = "com.ubuntu.Gamepad.Daemon";
const OBJECT_PATH: &str = "/com/ubuntu/Gamepad/Daemon";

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

/// Refuses a second `FixControllerModeLive` call within this long of the
/// last one - much longer than `MIN_SET_INTERVAL` deliberately: unlike a
/// routine TDP/GPU write, this is a corrective action with real
/// historical risk (see `msi_claw.rs`'s own doc comment for the three
/// live incidents already caused by resending this command
/// automatically) - a caller hammering this method is exactly the
/// pattern most likely to turn a real drift into another live incident,
/// not a benign rapid-click the way `MIN_SET_INTERVAL` guards against.
const MIN_AUTO_FIX_INTERVAL: Duration = Duration::from_secs(300);

/// How long a correct CheckPin lets the same caller (by its unique bus
/// name) change or remove that profile's PIN - Settings > Security asks
/// for the current PIN first, then the new one twice.
const PIN_GRANT: Duration = Duration::from_secs(120);

pub struct PowerApi {
    backend: Arc<Backend>,
    vendor: Vendor,
    last_set: Arc<Mutex<Option<Instant>>>,
    /// `None` on anything but the verified xe path - see gpu.rs's module
    /// doc comment.
    gpu: Option<Arc<XeGpu>>,
    last_gpu_set: Arc<Mutex<Option<Instant>>>,
    /// `None` on hardware with no `charge_control_end_threshold` sysfs
    /// attribute - see battery.rs's module doc comment (not present on
    /// this project's own MSI Claw test unit).
    battery: Option<Arc<Battery>>,
    last_battery_set: Arc<Mutex<Option<Instant>>>,
    /// `None` on hardware with no `/sys/firmware/acpi/platform_profile` -
    /// see platform_profile.rs's module doc comment (not present on this
    /// project's own MSI Claw test unit).
    platform_profile: Option<Arc<PlatformProfile>>,
    last_platform_profile_set: Arc<Mutex<Option<Instant>>>,
    /// Rate limit for `fix_controller_mode_live()` - independent of
    /// `fix_controller_mode()`'s own lack of one (that method is gated
    /// by the shell's 20-second chord hold instead, a human already
    /// having waited that long; this one can be called automatically by
    /// `gamepad-shell`'s own drift detector with no human pacing it at
    /// all, so the rate limit has to live here too, not just shell-side -
    /// defense in depth, see that client's own `MSI_DRIFT_FIX_MIN_
    /// INTERVAL` doc comment).
    last_auto_fix: Arc<Mutex<Option<Instant>>>,
    /// The same system-bus connection `run()` registers this object on -
    /// cheap to clone (an `Arc` under the hood, per zbus's own docs), kept
    /// here so `fix_controller_mode()` can call `org.freedesktop.login1`
    /// directly rather than opening a second connection just for that.
    conn: zbus::Connection,
    last_locale_set: Arc<Mutex<Option<Instant>>>,
    pins: PinStore,
    /// Serialises every PIN check and change, so parallel guesses cannot
    /// race the wrong-guess counter.
    pin_lock: Arc<Mutex<()>>,
    /// (caller's unique name, profile) -> when it last gave the right PIN.
    pin_grants: Arc<Mutex<HashMap<(String, String), Instant>>>,
    device_settings: DeviceSettings,
    /// Serialises read-modify-write of the device settings file.
    device_settings_lock: Arc<Mutex<()>>,
    profiles: Registry,
    session: Session,
    /// Serialises every change to the profile registry.
    profile_lock: Arc<Mutex<()>>,
    /// The account a SwitchTo just unlocked, and when: its shell, starting
    /// up, takes this with ConsumeUnlock instead of asking for the PIN
    /// the player already gave on the old player's lock screen.
    pending_unlock: Arc<Mutex<Option<(String, Instant)>>>,
    /// The phone setup session, if one was opened (see phone_setup.rs).
    phone: Arc<Mutex<Option<phone_setup::Session>>>,
    setupd: phone_setup::Service,
}

/// The account gamepad-setupd runs as (snapd's shared snap_daemon).
const SNAP_DAEMON_UID: u32 = 584788;

fn setupd_uid() -> u32 {
    std::env::var("GAMEPADD_SETUPD_UID").ok().and_then(|uid| uid.parse().ok()).unwrap_or(SNAP_DAEMON_UID)
}

/// How long a SwitchTo's unlock waits for the new player's shell.
const UNLOCK_HANDOVER: Duration = Duration::from_secs(120);

fn profile_error(error: ProfileError) -> zbus::fdo::Error {
    match error {
        ProfileError::NotFound => zbus::fdo::Error::InvalidArgs("no such profile".to_string()),
        ProfileError::Io(error) => zbus::fdo::Error::Failed(format!("could not save the profile: {error}")),
        ProfileError::IsOwner => zbus::fdo::Error::AccessDenied(error.to_string()),
        other => zbus::fdo::Error::InvalidArgs(other.to_string()),
    }
}

fn denied(what: &str) -> zbus::fdo::Error {
    zbus::fdo::Error::AccessDenied(what.to_string())
}

/// A profile as ListProfiles sends it.
fn profile_wire(profile: &Profile, pin: &str, active: bool) -> HashMap<String, String> {
    let mut map = HashMap::new();
    map.insert("id".to_string(), profile.id.clone());
    map.insert("account".to_string(), profile.account.clone());
    map.insert("name".to_string(), profile.name.clone());
    map.insert("colour".to_string(), profile.colour.clone());
    map.insert("role".to_string(), profile.role.name().to_string());
    map.insert("created".to_string(), profile.created.to_string());
    map.insert("avatar".to_string(), profile.avatar.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
    map.insert("pin".to_string(), pin.to_string());
    map.insert("active".to_string(), active.to_string());
    map
}

/// Who is calling, as far as profiles are concerned.
#[derive(Debug, Clone)]
struct Caller {
    uid: u32,
    /// The player account, when the caller runs as one.
    account: Option<String>,
}

impl Caller {
    fn is_root(&self) -> bool {
        self.uid == 0
    }

    /// The device owner (or root, for the command-line tools).
    fn is_owner(&self) -> bool {
        self.is_root() || self.account.as_deref() == Some(profiles::OWNER_ACCOUNT)
    }

    fn is_player(&self) -> bool {
        self.is_root() || self.account.is_some()
    }

    /// A player may change their own profile; the owner may change anyone's.
    fn may_edit(&self, profile: &Profile) -> bool {
        self.is_owner() || self.account.as_deref() == Some(profile.account.as_str())
    }

    /// Only the profile's own player sets or removes its PIN (the owner
    /// can clear it with ResetProfilePin).
    fn owns(&self, profile: &Profile) -> bool {
        self.is_root() || self.account.as_deref() == Some(profile.account.as_str())
    }
}

fn check_profile(profile: &str) -> zbus::fdo::Result<()> {
    if pins::is_valid_profile(profile) {
        Ok(())
    } else {
        Err(zbus::fdo::Error::InvalidArgs(format!("invalid profile id {profile:?}")))
    }
}

fn sender_name(header: &zbus::message::Header<'_>) -> zbus::fdo::Result<String> {
    header.sender().map(|s| s.to_string()).ok_or_else(|| zbus::fdo::Error::Failed("no sender".to_string()))
}

fn panicked(error: tokio::task::JoinError) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(format!("PIN worker panicked: {error}"))
}

impl PowerApi {
    async fn caller(&self, header: &zbus::message::Header<'_>) -> zbus::fdo::Result<Caller> {
        let sender = header.sender().ok_or_else(|| zbus::fdo::Error::Failed("no sender".to_string()))?.to_owned();
        let uid = zbus::fdo::DBusProxy::new(&self.conn)
            .await
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?
            .get_connection_unix_user(sender.into())
            .await?;
        let registry = self.profiles.clone();
        let account = tokio::task::spawn_blocking(move || registry.account_for_uid(uid)).await.map_err(panicked)?;
        Ok(Caller { uid, account })
    }

    async fn profile(&self, id: &str) -> zbus::fdo::Result<Profile> {
        check_profile(id)?;
        let (registry, id) = (self.profiles.clone(), id.to_string());
        tokio::task::spawn_blocking(move || registry.get(&id))
            .await
            .map_err(panicked)?
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("no such profile".to_string()))
    }

    /// Runs one registry change under the profile lock, off the executor.
    async fn change_profiles<T: Send + 'static>(
        &self,
        change: impl FnOnce(&Registry) -> Result<T, ProfileError> + Send + 'static,
    ) -> zbus::fdo::Result<T> {
        let (registry, lock) = (self.profiles.clone(), self.profile_lock.clone());
        tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            change(&registry)
        })
        .await
        .map_err(panicked)?
        .map_err(profile_error)
    }

    /// Only gamepad-setupd (or root) may speak for the phone.
    async fn check_setupd(&self, header: &zbus::message::Header<'_>) -> zbus::fdo::Result<()> {
        let caller = self.caller(header).await?;
        if caller.is_root() || caller.uid == setupd_uid() {
            Ok(())
        } else {
            Err(denied("only the phone setup service"))
        }
    }

    /// The profile of an open, approved phone session, for gamepad-setupd.
    async fn approved_phone_profile(&self, header: &zbus::message::Header<'_>) -> zbus::fdo::Result<String> {
        self.check_setupd(header).await?;
        let phone = self.phone.lock().unwrap_or_else(|e| e.into_inner());
        match phone.as_ref() {
            Some(s) if s.is_open() && s.stage == phone_setup::Stage::Approved => Ok(s.profile.clone()),
            _ => Err(denied("the device hasn't allowed this phone")),
        }
    }

    fn note_phone_change(&self, what: &str) {
        if let Some(session) = self.phone.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            session.last_change = what.to_string();
        }
        tracing::info!(what, "phone setup: profile changed from the phone");
    }

    async fn stop_setupd(&self) {
        let service = self.setupd.clone();
        let _ = tokio::task::spawn_blocking(move || service.stop()).await;
    }

    /// Whether `sender` gave `profile`'s right PIN within PIN_GRANT. Used
    /// up by the change it allows.
    fn take_pin_grant(&self, sender: &str, profile: &str) -> bool {
        let mut grants = self.pin_grants.lock().unwrap_or_else(|e| e.into_inner());
        grants.retain(|_, at| at.elapsed() < PIN_GRANT);
        grants.remove(&(sender.to_string(), profile.to_string())).is_some()
    }
}

#[interface(name = "com.ubuntu.Gamepad.Daemon1")]
impl PowerApi {
    #[zbus(property)]
    fn vendor(&self) -> String {
        self.vendor.as_str().to_string()
    }

    /// "lenovo-wmi", "rapl", "ryzenadj" or "none" - see Backend::name().
    #[zbus(property)]
    fn tdp_backend(&self) -> String {
        self.backend.name().to_string()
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

    /// quiet/balanced/performance watts for this device, clamped into the
    /// active backend's range; empty when the device isn't in
    /// hardware/devices.toml or there is no backend.
    #[zbus(property)]
    fn tdp_presets(&self) -> std::collections::HashMap<String, u32> {
        let (Some(device), Some((min, max))) = (crate::hardware::current(), self.backend.bounds_watts()) else {
            return Default::default();
        };
        let presets = device.presets;
        [("quiet", presets.quiet), ("balanced", presets.balanced), ("performance", presets.performance)]
            .into_iter()
            .map(|(name, watts)| (name.to_string(), watts.clamp(min, max)))
            .collect()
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

    #[zbus(property)]
    fn battery_charge_limit_available(&self) -> bool {
        self.battery.is_some()
    }

    /// 0 if unavailable or unreadable - see `battery_charge_limit_available`
    /// for whether to trust this, same "0 means don't trust it" convention
    /// `min_watts()`/`max_watts()`/`tdp_watts()` already use.
    #[zbus(property)]
    fn battery_charge_limit_percent(&self) -> u8 {
        self.battery.as_ref().and_then(|battery| battery.charge_limit_percent()).unwrap_or(0)
    }

    fn set_battery_charge_limit_percent(&self, percent: u8) -> zbus::fdo::Result<()> {
        let Some(battery) = &self.battery else {
            return Err(zbus::fdo::Error::Failed("no battery charge-limit backend on this hardware".to_string()));
        };

        {
            let mut last_set = self.last_battery_set.lock().expect("last_battery_set mutex poisoned");
            if let Some(last) = *last_set {
                if last.elapsed() < MIN_SET_INTERVAL {
                    return Err(zbus::fdo::Error::LimitsExceeded("battery charge-limit changes are rate-limited".to_string()));
                }
            }
            *last_set = Some(Instant::now());
        }

        tracing::info!(percent, "setting battery charge limit");
        battery.set_charge_limit_percent(percent).map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    #[zbus(property)]
    fn platform_profile_available(&self) -> bool {
        self.platform_profile.is_some()
    }

    /// This device's valid `set_platform_profile()` values - empty if
    /// unavailable, see `PlatformProfile::choices()`'s own doc comment
    /// for why there is no fixed vocabulary to fall back on.
    #[zbus(property)]
    fn platform_profile_choices(&self) -> Vec<String> {
        self.platform_profile.as_ref().map(|profile| profile.choices()).unwrap_or_default()
    }

    /// "unknown" if unavailable or unreadable - same convention
    /// `gpu_profile()` uses.
    #[zbus(property)]
    fn platform_profile(&self) -> String {
        self.platform_profile
            .as_ref()
            .and_then(|profile| profile.current())
            .unwrap_or_else(|| "unknown".to_string())
    }

    fn set_platform_profile(&self, profile: String) -> zbus::fdo::Result<()> {
        let Some(platform_profile) = &self.platform_profile else {
            return Err(zbus::fdo::Error::Failed("no platform_profile backend on this hardware".to_string()));
        };

        {
            let mut last_set = self.last_platform_profile_set.lock().expect("last_platform_profile_set mutex poisoned");
            if let Some(last) = *last_set {
                if last.elapsed() < MIN_SET_INTERVAL {
                    return Err(zbus::fdo::Error::LimitsExceeded("platform_profile changes are rate-limited".to_string()));
                }
            }
            *last_set = Some(Instant::now());
        }

        tracing::info!(profile = profile.as_str(), "setting platform_profile");
        platform_profile.set(&profile).map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// The MSI Claw controller-mode fix, only ever called from the
    /// shell's own L1+L2+R1+R2-held-for-20s chord
    /// (`shell/src/main.rs`'s `track_controller_fix_chord()`) via
    /// `TdpManagerClient::fix_controller_mode()` - see msi_claw.rs's
    /// module doc comment for why this is deliberately not something
    /// that runs on its own any more, and DPAD_DEBUG_NOTES.md's
    /// chord-trigger entry for the two live incidents that led here.
    /// See `fix_controller_mode_live()` just below for this method's
    /// no-reboot sibling, called automatically by the shell's own
    /// continuous drift detector rather than a deliberate human hold -
    /// the two exist for callers with very different risk postures.
    ///
    /// Always reboots, whether or not
    /// `msi_claw::send_switch_to_xinput_mode()` found a matching hidraw
    /// node - there is no reliable way to read the controller's actual
    /// mode to decide whether the reboot is actually necessary (see that
    /// function's own doc comment), and this is only ever reached after
    /// someone has already deliberately held the chord for a full 20
    /// seconds specifically because something is visibly wrong, so a
    /// "did nothing, but rebooted anyway" outcome is an acceptable cost
    /// next to leaving them stuck.
    async fn fix_controller_mode(&self) -> zbus::fdo::Result<()> {
        tracing::info!("FixControllerMode requested (chord-triggered)");
        gamepadd::msi_claw::send_switch_to_xinput_mode();

        self.conn
            .call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"), "Reboot", &(true,))
            .await
            .map_err(|error| {
                tracing::warn!(%error, "FixControllerMode: logind Reboot call failed");
                zbus::fdo::Error::Failed(format!("reboot request failed: {error}"))
            })?;

        Ok(())
    }

    /// The no-reboot sibling of `fix_controller_mode()` - intended to be
    /// called automatically by `gamepad-shell`'s own continuous evdev-
    /// based drift detector (`shell/src/gamepad.rs`'s
    /// `record_msi_claw_drift_signal()`, via
    /// `shell/src/main.rs`'s `handle_msi_claw_drift_detected()` and
    /// `TdpManagerClient::fix_controller_mode_live()`), not a deliberate
    /// human action - see DPAD_DEBUG_NOTES.md's continuous-drift-
    /// detection entry for the full reasoning.
    ///
    /// **Currently unreachable in practice**: that detector's signal
    /// (a d-pad press reaching `update_direction()`) was built when this
    /// project's target mode was Desktop Mode, where such a press is
    /// genuinely anomalous - now that the target is XInput Mode (see
    /// `msi_claw.rs`'s 2026-09-05 doc comment), that exact press is the
    /// *expected*, correct-mode behavior, so the detector's own doc
    /// comment now disables it rather than have it fire constantly
    /// during completely normal play. This method is left in place,
    /// unchanged, for whatever XInput-Mode-appropriate signal eventually
    /// replaces it.
    ///
    /// Resends `msi_claw::send_switch_to_xinput_mode()` - the identical
    /// write `fix_controller_mode()` uses - but does **not** reboot:
    /// this may fire mid-session, possibly mid-game, where an
    /// unconditional reboot on a false-positive drift signal (the signal
    /// is explicitly flagged as unverified in `gamepad.rs`'s own doc
    /// comment) would be a serious regression, not an acceptable cost
    /// the way it is for the chord (where a human has already
    /// deliberately waited 20 seconds because something is visibly
    /// wrong). Rate-limited via `last_auto_fix`/`MIN_AUTO_FIX_INTERVAL`
    /// - much longer than `MIN_SET_INTERVAL`, since this is a corrective
    /// action with real historical risk (see `msi_claw.rs`'s own doc
    /// comment on the three live incidents already caused by automatic
    /// resends), not a routine settings write. The shell's own caller
    /// applies a second, independent cooldown plus a hard per-session
    /// attempt cap before ever reaching this method at all - see
    /// `handle_msi_claw_drift_detected()`'s doc comment - this daemon-
    /// side limit is defense in depth, not the only one.
    ///
    /// Returns whether `send_switch_to_xinput_mode()` found a matching
    /// hidraw node at all (not whether the write was actually accepted -
    /// see that function's own doc comment for why no more precise
    /// signal is available), so the caller can log the outcome.
    async fn fix_controller_mode_live(&self) -> zbus::fdo::Result<bool> {
        {
            let mut last_auto_fix = self.last_auto_fix.lock().expect("last_auto_fix mutex poisoned");
            if let Some(last) = *last_auto_fix {
                if last.elapsed() < MIN_AUTO_FIX_INTERVAL {
                    return Err(zbus::fdo::Error::LimitsExceeded("controller mode auto-fix is rate-limited".to_string()));
                }
            }
            *last_auto_fix = Some(Instant::now());
        }

        tracing::info!("FixControllerModeLive requested (drift-detector-triggered)");
        Ok(gamepadd::msi_claw::send_switch_to_xinput_mode())
    }

    /// Makes `lang`/`language` (`LANG`/`LANGUAGE` values, both empty for
    /// the system default) the locale for everything the caller's session
    /// launches from now on - see locale.rs's module doc comment. Only the
    /// locales the shell offers are accepted. Returns whether the running
    /// session already uses it (false: from the next boot), and the
    /// system-wide locale assignments (`VAR=value`) now in effect - for
    /// the system default, the locale that was restored.
    async fn set_session_locale(
        &self,
        lang: String,
        language: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<(bool, Vec<String>)> {
        let requested = crate::locale::assignments(&lang, &language)
            .map_err(|_| zbus::fdo::Error::InvalidArgs(format!("unsupported locale {lang:?} / {language:?}")))?;
        let sender = header.sender().ok_or_else(|| zbus::fdo::Error::Failed("no sender".to_string()))?.to_owned();
        let uid = zbus::fdo::DBusProxy::new(&self.conn)
            .await
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?
            .get_connection_unix_user(sender.into())
            .await?;
        {
            let mut last = self.last_locale_set.lock().expect("last_locale_set mutex poisoned");
            if last.is_some_and(|last| last.elapsed() < MIN_SET_INTERVAL) {
                return Err(zbus::fdo::Error::LimitsExceeded("session locale changes are rate-limited".to_string()));
            }
            *last = Some(Instant::now());
        }
        tracing::info!(lang = lang.as_str(), language = language.as_str(), uid, "SetSessionLocale requested");
        crate::locale::apply(&self.conn, uid, requested)
            .await
            .map_err(|error| zbus::fdo::Error::Failed(format!("could not set the system locale: {error}")))
    }

    // ------------------------------------------------------------------
    // Ubuntu Store (see snapd_client.rs's own module doc comment for why
    // these calls live here rather than in the shell's own process: only
    // a real root UID gets past snapd's own request authorizer for
    // install/remove, and this daemon is the one thing in this snap that
    // already runs as one). Every method below just runs the matching
    // snapd_client.rs call on a blocking-pool thread (`spawn_blocking` -
    // that module's HTTP-over-AF_UNIX client is entirely synchronous
    // std I/O, and would otherwise stall this daemon's whole tokio
    // executor for however long snapd takes) and maps its Result to a
    // zbus one, same shape as this API's existing hardware-backend
    // methods above. None of these are rate-limited the way
    // `set_tdp_watts()` etc. are: an install/remove is already a single,
    // deliberate, human-initiated action gated by the shell's own "one
    // at a time" install button state, not a value a caller could spam.

    /// Whether `/run/snapd.socket` is even reachable - the shell's own
    /// `snapd_available()`/Store-view gate now asks this over D-Bus
    /// instead of probing the socket itself, since it no longer has
    /// (and no longer needs) any direct access to it at all.
    async fn is_snapd_available(&self) -> bool {
        tokio::task::spawn_blocking(snapd_client::is_available).await.unwrap_or(false)
    }

    /// `GET /v2/snaps` - every currently-installed snap, as
    /// `(name, version, revision)` tuples (zbus has no direct analogue
    /// of snapd_client::InstalledSnap as a custom D-Bus type without a
    /// lot of extra ceremony for three fields used nowhere else).
    async fn list_installed_snaps(&self) -> zbus::fdo::Result<Vec<(String, String, String)>> {
        tokio::task::spawn_blocking(snapd_client::list_installed)
            .await
            .map_err(|error| zbus::fdo::Error::Failed(format!("snapd request panicked: {error}")))?
            .map(|snaps| snaps.into_iter().map(|s| (s.name, s.version, s.revision)).collect())
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// `GET /v2/model` - every snap name the device's model assertion
    /// itself requires (kernel/gadget/base/required-snaps, or the
    /// `snaps` stanza's non-optional entries on a grade dangerous/signed
    /// UC20+ model). The shell's app_store.rs uses this as the
    /// authoritative "not removable" signal in place of the curated
    /// catalog's own `removable` flag, since a side-loaded build of a
    /// model snap keeps its name but not its revision/store metadata -
    /// see snapd_client::model_snap_names()'s own doc comment.
    async fn list_model_snaps(&self) -> zbus::fdo::Result<Vec<String>> {
        tokio::task::spawn_blocking(snapd_client::model_snap_names)
            .await
            .map_err(|error| zbus::fdo::Error::Failed(format!("snapd request panicked: {error}")))?
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// `GET /v2/connections?interface=joystick` - the snaps whose
    /// `joystick` plug is connected. The shell gives their windows none of
    /// its pointer/arrow-key/Enter emulation, since they read the pad
    /// themselves - see snapd_client::joystick_snap_names().
    async fn list_joystick_snaps(&self) -> zbus::fdo::Result<Vec<String>> {
        tokio::task::spawn_blocking(snapd_client::joystick_snap_names)
            .await
            .map_err(|error| zbus::fdo::Error::Failed(format!("snapd request panicked: {error}")))?
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// `POST /v2/snaps/{name}` with `{"action": "install", ...}` -
    /// returns the change id for `poll_change()` below.
    async fn install_snap(&self, name: String, channel: String, classic: bool) -> zbus::fdo::Result<String> {
        tracing::info!(snap = name.as_str(), channel = channel.as_str(), classic, "Store: installing snap");
        tokio::task::spawn_blocking(move || snapd_client::start_install(&name, &channel, classic))
            .await
            .map_err(|error| zbus::fdo::Error::Failed(format!("snapd request panicked: {error}")))?
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// `POST /v2/snaps/{name}` with `{"action": "remove"}` - callers
    /// (the shell's app_store.rs) must have already checked
    /// `app_store::is_removable()` before ever offering this; nothing
    /// here re-checks that, matching snapd_client::start_remove()'s own
    /// doc comment on where that policy boundary lives.
    ///
    /// Player profiles: everyone may install, only the owner removes.
    async fn remove_snap(&self, name: String, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<String> {
        if !self.caller(&header).await?.is_owner() {
            return Err(denied("only the device owner can remove apps"));
        }
        tracing::info!(snap = name.as_str(), "Store: removing snap");
        tokio::task::spawn_blocking(move || snapd_client::start_remove(&name))
            .await
            .map_err(|error| zbus::fdo::Error::Failed(format!("snapd request panicked: {error}")))?
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// `GET /v2/changes/{id}` once - returns
    /// `(label, done, total, ready, err)`, `err` an empty string for
    /// "no error yet" (zbus has no direct `Option<String>` out
    /// parameter shorthand as clean as this). Called repeatedly by the
    /// shell's own background polling thread, same cadence as when this
    /// lived shell-side.
    async fn poll_change(&self, change_id: String) -> zbus::fdo::Result<(String, u64, u64, bool, String)> {
        tokio::task::spawn_blocking(move || snapd_client::poll_change(&change_id))
            .await
            .map_err(|error| zbus::fdo::Error::Failed(format!("snapd request panicked: {error}")))?
            .map(|p| (p.label, p.done, p.total, p.ready, p.err.unwrap_or_default()))
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    /// `POST /v2/interfaces` connecting `plug_snap:plug_name` to
    /// `slot_snap:slot_name` - used after a successful install to wire
    /// up `wayland` and `joystick`, see snapd_client::connect_interface()'s
    /// own doc comment for why this is best-effort from the shell's
    /// side (a game snap missing a given plug fails this harmlessly).
    async fn connect_interface(
        &self,
        plug_snap: String,
        plug_name: String,
        slot_snap: String,
        slot_name: String,
    ) -> zbus::fdo::Result<()> {
        tokio::task::spawn_blocking(move || {
            snapd_client::connect_interface(&plug_snap, &plug_name, &slot_snap, &slot_name)
        })
        .await
        .map_err(|error| zbus::fdo::Error::Failed(format!("snapd request panicked: {error}")))?
        .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }
    // ------------------------------------------------------------------
    // Player PINs (see pins.rs). The shell never reads a PIN record; it
    // asks here. Profile "owner" is today's single player account.

    /// `(state, wait_secs)`: state is "none", "set" or "damaged";
    /// wait_secs is how long before the next guess is accepted.
    async fn pin_status(&self, profile: String) -> zbus::fdo::Result<(String, u64)> {
        check_profile(&profile)?;
        let store = self.pins.clone();
        tokio::task::spawn_blocking(move || {
            (store.state(&profile).name().to_string(), store.wait_secs(&profile, pins::now_secs()))
        })
        .await
        .map_err(panicked)
    }

    /// One guess at `profile`'s PIN, counted against the backoff.
    /// Returns `(result, failures, wait_secs)`, result one of "correct",
    /// "wrong", "too-soon", "no-pin", "damaged". A correct guess lets the
    /// same caller change or remove that PIN for the next two minutes.
    async fn check_pin(
        &self,
        profile: String,
        pin: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<(String, u32, u64)> {
        check_profile(&profile)?;
        let sender = sender_name(&header)?;
        let (store, lock) = (self.pins.clone(), self.pin_lock.clone());
        let attempt_profile = profile.clone();
        let attempt = tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            store.attempt(&attempt_profile, &pin, pins::now_secs())
        })
        .await
        .map_err(panicked)?;
        match attempt {
            pins::Attempt::Correct => {
                self.pin_grants.lock().unwrap_or_else(|e| e.into_inner()).insert((sender, profile), Instant::now());
            }
            pins::Attempt::Wrong { failures, .. } => {
                tracing::warn!(profile = profile.as_str(), failures, "wrong PIN");
            }
            _ => {}
        }
        Ok(attempt.to_wire())
    }

    /// Sets `profile`'s PIN. Allowed when it has none yet (first-boot
    /// setup), or right after the same caller gave the current one to
    /// CheckPin. A damaged record can only be cleared with
    /// `gamepadd --reset-pin`.
    async fn set_pin(
        &self,
        profile: String,
        pin: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        check_profile(&profile)?;
        if !pins::is_valid_pin(&pin) {
            return Err(zbus::fdo::Error::InvalidArgs("a PIN is 4-8 digits".to_string()));
        }
        let sender = sender_name(&header)?;
        if !self.caller(&header).await?.owns(&self.profile(&profile).await?) {
            return Err(denied("only that player can set their PIN"));
        }
        let (store, lock) = (self.pins.clone(), self.pin_lock.clone());
        let state = {
            let (store, profile) = (store.clone(), profile.clone());
            tokio::task::spawn_blocking(move || store.state(&profile)).await.map_err(panicked)?
        };
        let allowed = match state {
            PinState::NotSet => true,
            PinState::Set(_) => self.take_pin_grant(&sender, &profile),
            PinState::Damaged => false,
        };
        if !allowed {
            return Err(zbus::fdo::Error::AccessDenied("give the current PIN to CheckPin first".to_string()));
        }
        tracing::info!(profile = profile.as_str(), "setting PIN");
        tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            store.set(&profile, &pin)
        })
        .await
        .map_err(panicked)?
        .map_err(|error| zbus::fdo::Error::Failed(format!("could not save the PIN: {error}")))
    }

    /// Removes `profile`'s PIN, right after the same caller gave it to
    /// CheckPin. A profile with no PIN is left as it is.
    async fn clear_pin(&self, profile: String, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<()> {
        check_profile(&profile)?;
        let sender = sender_name(&header)?;
        if !self.caller(&header).await?.owns(&self.profile(&profile).await?) {
            return Err(denied("only that player can remove their PIN"));
        }
        let (store, lock) = (self.pins.clone(), self.pin_lock.clone());
        let state = {
            let (store, profile) = (store.clone(), profile.clone());
            tokio::task::spawn_blocking(move || store.state(&profile)).await.map_err(panicked)?
        };
        match state {
            PinState::NotSet => return Ok(()),
            PinState::Set(_) if self.take_pin_grant(&sender, &profile) => {}
            _ => return Err(zbus::fdo::Error::AccessDenied("give the current PIN to CheckPin first".to_string())),
        }
        tracing::info!(profile = profile.as_str(), "removing PIN");
        tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            store.remove(&profile)
        })
        .await
        .map_err(panicked)?
        .map_err(|error| zbus::fdo::Error::Failed(format!("could not remove the PIN: {error}")))
    }

    /// Takes over a PIN record and lockout the shell's old per-user store
    /// wrote (device_pin.rs), so nobody has to choose their PIN again.
    /// Only into a profile with no PIN here: returns false, changing
    /// nothing, when one is already set (the caller should then drop its
    /// old copy anyway).
    async fn import_pin(
        &self,
        profile: String,
        record: String,
        lockout: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<bool> {
        check_profile(&profile)?;
        if !self.caller(&header).await?.owns(&self.profile(&profile).await?) {
            return Err(denied("only that player's shell can hand over their PIN"));
        }
        if record.len() > 4096 || lockout.len() > 4096 {
            return Err(zbus::fdo::Error::InvalidArgs("record too long".to_string()));
        }
        let (store, lock) = (self.pins.clone(), self.pin_lock.clone());
        let log_profile = profile.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            store.import(&profile, &record, &lockout)
        })
        .await
        .map_err(panicked)?;
        match result {
            Ok(()) => {
                tracing::info!(profile = log_profile.as_str(), "imported PIN from the shell's old store");
                Ok(true)
            }
            Err(pins::ImportError::AlreadySet) => Ok(false),
            Err(pins::ImportError::Invalid) => Err(zbus::fdo::Error::InvalidArgs("not a valid PIN record".to_string())),
            Err(pins::ImportError::Io(error)) => Err(zbus::fdo::Error::Failed(format!("could not save the PIN: {error}"))),
        }
    }
    // ------------------------------------------------------------------
    // Player profiles (see profiles.rs). Everyone's shell may list them;
    // a player edits their own profile, the owner edits anyone's and is
    // the only one who adds or removes them.

    /// Every profile, owner first. Each is a dict with: id, account,
    /// name, colour, role ("owner"/"player"), created, avatar (a path,
    /// or "" for none), pin ("none"/"set"/"damaged") and active
    /// ("true" for whoever is playing now).
    async fn list_profiles(&self) -> zbus::fdo::Result<Vec<HashMap<String, String>>> {
        let (registry, store, session) = (self.profiles.clone(), self.pins.clone(), self.session.clone());
        tokio::task::spawn_blocking(move || {
            let active = session.active_account();
            registry
                .list()
                .iter()
                .map(|p| profile_wire(p, store.state(&p.id).name(), p.account == active))
                .collect()
        })
        .await
        .map_err(panicked)
    }

    /// The calling account's profile id, or "" when it has none.
    async fn caller_profile(&self, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<String> {
        let Some(account) = self.caller(&header).await?.account else { return Ok(String::new()) };
        let registry = self.profiles.clone();
        Ok(tokio::task::spawn_blocking(move || registry.by_account(&account).map(|p| p.id))
            .await
            .map_err(panicked)?
            .unwrap_or_default())
    }

    /// The colours a profile can have.
    #[zbus(property)]
    fn profile_colours(&self) -> Vec<String> {
        profiles::COLOURS.iter().map(|c| c.to_string()).collect()
    }

    /// Adds a player in the next free account. Owner only. Returns the
    /// new profile's id.
    async fn create_profile(
        &self,
        name: String,
        colour: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<String> {
        if !self.caller(&header).await?.is_owner() {
            return Err(denied("only the device owner can add players"));
        }
        let profile = self.change_profiles(move |r| r.create(&name, &colour)).await?;
        tracing::info!(id = profile.id.as_str(), account = profile.account.as_str(), "added a player profile");
        let _ = Self::profiles_changed(&emitter).await;
        Ok(profile.id)
    }

    async fn rename_profile(
        &self,
        id: String,
        name: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if !self.caller(&header).await?.may_edit(&self.profile(&id).await?) {
            return Err(denied("not your profile"));
        }
        self.change_profiles(move |r| r.rename(&id, &name)).await?;
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    async fn set_profile_colour(
        &self,
        id: String,
        colour: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if !self.caller(&header).await?.may_edit(&self.profile(&id).await?) {
            return Err(denied("not your profile"));
        }
        self.change_profiles(move |r| r.set_colour(&id, &colour)).await?;
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    /// Sets the profile's photo: PNG bytes, at most 2 MB. Empty clears it.
    async fn set_profile_avatar(
        &self,
        id: String,
        png: Vec<u8>,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if !self.caller(&header).await?.may_edit(&self.profile(&id).await?) {
            return Err(denied("not your profile"));
        }
        if png.is_empty() {
            self.change_profiles(move |r| r.clear_avatar(&id)).await?;
        } else {
            self.change_profiles(move |r| r.set_avatar(&id, &png)).await?;
        }
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    /// Removes a player: their profile, PIN, and everything in their
    /// account (games' saves, sign-ins, settings). Owner only; never the
    /// owner's own profile, nor whoever is playing right now.
    async fn delete_profile(
        &self,
        id: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if !self.caller(&header).await?.is_owner() {
            return Err(denied("only the device owner can remove players"));
        }
        let profile = self.profile(&id).await?;
        if profile.role == Role::Owner {
            return Err(denied("the owner's profile can't be removed"));
        }
        let session = self.session.clone();
        if profile.account == session.active_account() || session.pending_switch().as_deref() == Some(profile.account.as_str()) {
            return Err(denied("switch to another player first"));
        }
        let store = self.pins.clone();
        let account = self
            .change_profiles(move |r| {
                let gone = r.delete(&id)?;
                if let Err(error) = store.remove(&gone.id) {
                    tracing::warn!(%error, "could not remove the PIN of a removed profile");
                }
                session.request_wipe(&gone.account)?;
                Ok(gone.account)
            })
            .await?;
        tracing::info!(account = account.as_str(), "removed a player profile; wiping its account");
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    /// Clears another player's PIN, for when they've forgotten it. Owner
    /// only, and not the owner's own (that needs the current PIN, or
    /// `sudo gamepad-shell.reset-pin`).
    async fn reset_profile_pin(
        &self,
        id: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if !self.caller(&header).await?.is_owner() {
            return Err(denied("only the device owner can reset a player's PIN"));
        }
        let profile = self.profile(&id).await?;
        if profile.role == Role::Owner {
            return Err(denied("the owner's own PIN can't be reset this way"));
        }
        let (store, lock) = (self.pins.clone(), self.pin_lock.clone());
        tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            store.remove(&id)
        })
        .await
        .map_err(panicked)?
        .map_err(|error| zbus::fdo::Error::Failed(format!("could not remove the PIN: {error}")))?;
        tracing::info!(profile = profile.id.as_str(), "owner reset a player's PIN");
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    /// The profile playing now.
    async fn active_profile(&self) -> zbus::fdo::Result<String> {
        let (registry, session) = (self.profiles.clone(), self.session.clone());
        tokio::task::spawn_blocking(move || registry.by_account(&session.active_account()).map(|p| p.id).unwrap_or_default())
            .await
            .map_err(panicked)
    }

    /// Hands the device to another player: ends the current player's
    /// session and starts theirs. A profile with a PIN needs it given
    /// to CheckPin by the same caller first. The new player's shell
    /// starts unlocked (see ConsumeUnlock).
    async fn switch_to(
        &self,
        id: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let sender = sender_name(&header)?;
        if !self.caller(&header).await?.is_player() {
            return Err(denied("not a player account"));
        }
        let profile = self.profile(&id).await?;
        let state = {
            let (store, id) = (self.pins.clone(), id.clone());
            tokio::task::spawn_blocking(move || store.state(&id)).await.map_err(panicked)?
        };
        let allowed = match state {
            PinState::NotSet => true,
            PinState::Set(_) => self.take_pin_grant(&sender, &id),
            PinState::Damaged => false,
        };
        if !allowed {
            return Err(denied("give this player's PIN to CheckPin first"));
        }
        *self.pending_unlock.lock().unwrap_or_else(|e| e.into_inner()) = Some((profile.account.clone(), Instant::now()));
        // A phone setup session belongs to the player leaving.
        if let Some(session) = self.phone.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            session.end("switched");
        }
        let (session, account) = (self.session.clone(), profile.account.clone());
        tokio::task::spawn_blocking(move || session.request_switch(&account))
            .await
            .map_err(panicked)?
            .map_err(|error| zbus::fdo::Error::Failed(format!("could not ask for the switch: {error}")))?;
        tracing::info!(profile = id.as_str(), account = profile.account.as_str(), "switching player");
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    /// Asked once by a shell as it starts: true when a SwitchTo in the
    /// last two minutes unlocked this caller's account, so it can skip
    /// its lock screen. Used up by the asking.
    async fn consume_unlock(&self, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<bool> {
        let Some(account) = self.caller(&header).await?.account else { return Ok(false) };
        let mut pending = self.pending_unlock.lock().unwrap_or_else(|e| e.into_inner());
        match pending.as_ref() {
            Some((unlocked, at)) if *unlocked == account && at.elapsed() < UNLOCK_HANDOVER => {
                *pending = None;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Sent after any change to the profiles or who is playing.
    #[zbus(signal)]
    async fn profiles_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    // ------------------------------------------------------------------
    // Phone setup (see phone_setup.rs): the device's shell opens and
    // closes a session and answers the Allow prompt; gamepad-setupd, the
    // web server the phone talks to, passes the phone's requests on.

    /// Opens a phone setup session for player `id` (the caller's own
    /// profile, or anyone's for the owner) and starts the web server.
    /// Returns the URL for the QR code and the code to type, "123 456".
    async fn start_phone_setup(
        &self,
        id: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<(String, String)> {
        if !self.caller(&header).await?.may_edit(&self.profile(&id).await?) {
            return Err(denied("not your profile"));
        }
        let address = tokio::task::spawn_blocking(phone_setup::local_address)
            .await
            .map_err(panicked)?
            .ok_or_else(|| zbus::fdo::Error::Failed("no-network".to_string()))?;
        let session = phone_setup::Session::new(&id, address)
            .map_err(|error| zbus::fdo::Error::Failed(format!("could not make a code: {error}")))?;
        let reply = (session.url(), session.code_for_display());
        *self.phone.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
        let service = self.setupd.clone();
        tokio::task::spawn_blocking(move || service.start())
            .await
            .map_err(panicked)?
            .map_err(|error| {
                tracing::warn!(%error, "could not start gamepad-setupd");
                zbus::fdo::Error::Failed(format!("could not start the phone setup service: {error}"))
            })?;
        tracing::info!(profile = id.as_str(), %address, "phone setup started");
        Ok(reply)
    }

    /// `(stage, profile, phone, last_change, ended_because)`; stage is
    /// "waiting", "paired" (show the Allow prompt), "approved", "ended",
    /// or "" when no session was ever opened.
    async fn phone_setup_status(&self) -> (String, String, String, String, String) {
        let mut phone = self.phone.lock().unwrap_or_else(|e| e.into_inner());
        match phone.as_mut() {
            Some(session) => {
                if !session.is_open() {
                    session.end("timeout");
                }
                (
                    session.stage.name().to_string(),
                    session.profile.clone(),
                    session.phone.clone(),
                    session.last_change.clone(),
                    session.ended_because.clone(),
                )
            }
            None => Default::default(),
        }
    }

    /// The device's Allow / Block answer for the phone that paired.
    async fn approve_phone(&self, allow: bool, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<()> {
        let profile = self.phone.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.profile.clone());
        let Some(profile) = profile else { return Err(denied("no phone setup session")) };
        if !self.caller(&header).await?.may_edit(&self.profile(&profile).await?) {
            return Err(denied("not your profile"));
        }
        let done = self.phone.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_some_and(|s| s.approve(allow));
        if !done {
            return Err(denied("no phone is waiting"));
        }
        tracing::info!(allow, "phone setup: device answered the Allow prompt");
        if !allow {
            self.stop_setupd().await;
        }
        Ok(())
    }

    /// Ends the session (the device left the page, locked, or switched
    /// player) and stops the web server.
    async fn stop_phone_setup(&self) {
        if let Some(session) = self.phone.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            session.end("closed");
        }
        self.stop_setupd().await;
    }

    /// gamepad-setupd: where to listen, `(address, port, open)`.
    async fn phone_setup_address(&self, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<(String, u16, bool)> {
        self.check_setupd(&header).await?;
        let phone = self.phone.lock().unwrap_or_else(|e| e.into_inner());
        Ok(match phone.as_ref() {
            Some(s) if s.is_open() => (s.address.to_string(), phone_setup::PORT, true),
            _ => (String::new(), 0, false),
        })
    }

    /// gamepad-setupd: the phone's pairing attempt, with the token from
    /// the QR code or the typed code. `(result, tries_left)`; result
    /// "paired", "wrong" or "closed".
    async fn phone_setup_pair(
        &self,
        secret: String,
        phone_name: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<(String, u32)> {
        self.check_setupd(&header).await?;
        if secret.len() > 128 || phone_name.len() > 512 {
            return Err(zbus::fdo::Error::InvalidArgs("too long".to_string()));
        }
        let result = match self.phone.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(session) => session.pair(&secret, &phone_name),
            None => phone_setup::PairResult::Closed,
        };
        Ok(match result {
            phone_setup::PairResult::Paired => {
                tracing::info!("phone setup: a phone paired, waiting for Allow");
                ("paired".to_string(), 0)
            }
            phone_setup::PairResult::Wrong { left } => {
                tracing::warn!(left, "phone setup: wrong code");
                ("wrong".to_string(), left)
            }
            phone_setup::PairResult::Closed => ("closed".to_string(), 0),
        })
    }

    /// gamepad-setupd: the session's stage (see PhoneSetupStatus).
    async fn phone_setup_state(&self, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<String> {
        self.check_setupd(&header).await?;
        let mut phone = self.phone.lock().unwrap_or_else(|e| e.into_inner());
        Ok(match phone.as_mut() {
            Some(session) => {
                if !session.is_open() {
                    session.end("timeout");
                }
                session.stage.name().to_string()
            }
            None => phone_setup::Stage::Ended.name().to_string(),
        })
    }

    /// gamepad-setupd: the player the phone may now change - name,
    /// colour, colours (comma-separated), avatar ("true"/"false").
    async fn phone_setup_profile(&self, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<HashMap<String, String>> {
        let id = self.approved_phone_profile(&header).await?;
        let profile = self.profile(&id).await?;
        let mut map = HashMap::new();
        map.insert("name".to_string(), profile.name.clone());
        map.insert("colour".to_string(), profile.colour.clone());
        map.insert("colours".to_string(), profiles::COLOURS.join(","));
        map.insert("avatar".to_string(), profile.avatar.is_some().to_string());
        Ok(map)
    }

    /// gamepad-setupd: a change from the phone, `key` "name" or "colour".
    async fn phone_setup_apply(
        &self,
        key: String,
        value: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let id = self.approved_phone_profile(&header).await?;
        let change = key.clone();
        match key.as_str() {
            "name" => self.change_profiles(move |r| r.rename(&id, &value)).await.map(|_| ())?,
            "colour" => self.change_profiles(move |r| r.set_colour(&id, &value)).await.map(|_| ())?,
            _ => return Err(zbus::fdo::Error::InvalidArgs(format!("can't change {key:?} from a phone"))),
        }
        self.note_phone_change(&change);
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    /// gamepad-setupd: the photo, already checked and re-encoded as a
    /// 512x512 PNG.
    async fn phone_setup_avatar(
        &self,
        png: Vec<u8>,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let id = self.approved_phone_profile(&header).await?;
        self.change_profiles(move |r| r.set_avatar(&id, &png)).await?;
        self.note_phone_change("photo");
        let _ = Self::profiles_changed(&emitter).await;
        Ok(())
    }

    /// gamepad-setupd: the session is over ("done" from the phone,
    /// "idle", "timeout", "error").
    async fn phone_setup_end(&self, reason: String, #[zbus(header)] header: zbus::message::Header<'_>) -> zbus::fdo::Result<()> {
        self.check_setupd(&header).await?;
        let reason: String = reason.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(32).collect();
        if let Some(session) = self.phone.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            session.end(&reason);
        }
        tracing::info!(reason = reason.as_str(), "phone setup ended by the web server");
        Ok(())
    }

    // ------------------------------------------------------------------
    // Device-wide settings (see device_settings.rs): the shell reads the
    // file itself; writes come through here, since it is root's.

    /// Every device-wide setting that has been set, as `key -> value`.
    async fn device_settings(&self) -> HashMap<String, String> {
        let store = self.device_settings.clone();
        tokio::task::spawn_blocking(move || store.load().into_iter().collect()).await.unwrap_or_default()
    }

    /// Sets one device-wide setting. Only the keys and values
    /// device_settings::KEYS allows.
    async fn set_device_setting(&self, key: String, value: String) -> zbus::fdo::Result<()> {
        if !gamepadd::device_settings::is_valid(&key, &value) {
            return Err(zbus::fdo::Error::InvalidArgs(format!("not a device setting: {key:?}={value:?}")));
        }
        tracing::info!(key = key.as_str(), value = value.as_str(), "SetDeviceSetting");
        let (store, lock) = (self.device_settings.clone(), self.device_settings_lock.clone());
        tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            store.set(&key, &value)
        })
        .await
        .map_err(|error| zbus::fdo::Error::Failed(format!("settings worker panicked: {error}")))?
        .map_err(|error| zbus::fdo::Error::Failed(format!("could not save the device setting: {error}")))
    }
}

async fn register(conn: &zbus::Connection, api: PowerApi) -> zbus::Result<()> {
    conn.object_server().at(OBJECT_PATH, api).await?;
    conn.request_name(BUS_NAME).await?;
    tracing::info!(bus_name = BUS_NAME, path = OBJECT_PATH, "registered Daemon1 API");
    Ok(())
}

/// Detects the backend once (hardware does not change at runtime) and
/// retries registration until it succeeds - see REGISTER_RETRY_INTERVAL's
/// doc comment for why a one-shot attempt is not enough on a fresh boot.
pub async fn run(conn: zbus::Connection) {
    let (vendor, backend) = Backend::detect();
    tracing::info!(vendor = vendor.as_str(), backend = backend.name(), available = !matches!(backend, Backend::Unavailable), "TDP backend detected");

    let backend = Arc::new(backend);
    let last_set = Arc::new(Mutex::new(None));

    let gpu = XeGpu::detect().map(Arc::new);
    tracing::info!(gpu_available = gpu.is_some(), "GPU clock scaling backend detected");
    let last_gpu_set = Arc::new(Mutex::new(None));
    let last_auto_fix = Arc::new(Mutex::new(None));

    let battery = Battery::detect().map(Arc::new);
    tracing::info!(battery_charge_limit_available = battery.is_some(), "battery charge-limit backend detected");
    let last_battery_set = Arc::new(Mutex::new(None));

    let platform_profile = PlatformProfile::detect().map(Arc::new);
    tracing::info!(platform_profile_available = platform_profile.is_some(), "platform_profile backend detected");
    let last_platform_profile_set = Arc::new(Mutex::new(None));
    let last_locale_set = Arc::new(Mutex::new(None));
    let pins = PinStore::system();
    tracing::info!(dir = %pins.dir().display(), "player PIN store");
    let pin_lock = Arc::new(Mutex::new(()));
    let pin_grants = Arc::new(Mutex::new(HashMap::new()));
    let device_settings = DeviceSettings::system();
    tracing::info!(path = %device_settings.path().display(), "device settings");
    let device_settings_lock = Arc::new(Mutex::new(()));
    let profile_registry = Registry::system();
    tracing::info!(dir = %profile_registry.dir().display(), "player profiles");
    let session = Session::system();
    let profile_lock = Arc::new(Mutex::new(()));
    let pending_unlock = Arc::new(Mutex::new(None));
    let phone = Arc::new(Mutex::new(None));
    let setupd = phone_setup::Service::default();

    loop {
        let api = PowerApi {
            backend: backend.clone(),
            vendor,
            last_set: last_set.clone(),
            gpu: gpu.clone(),
            last_gpu_set: last_gpu_set.clone(),
            battery: battery.clone(),
            last_battery_set: last_battery_set.clone(),
            platform_profile: platform_profile.clone(),
            last_platform_profile_set: last_platform_profile_set.clone(),
            last_auto_fix: last_auto_fix.clone(),
            conn: conn.clone(),
            last_locale_set: last_locale_set.clone(),
            pins: pins.clone(),
            pin_lock: pin_lock.clone(),
            pin_grants: pin_grants.clone(),
            device_settings: device_settings.clone(),
            device_settings_lock: device_settings_lock.clone(),
            profiles: profile_registry.clone(),
            session: session.clone(),
            profile_lock: profile_lock.clone(),
            pending_unlock: pending_unlock.clone(),
            phone: phone.clone(),
            setupd: setupd.clone(),
        };
        match register(&conn, api).await {
            Ok(()) => break,
            Err(error) => {
                tracing::warn!(%error, "failed to register Daemon1 API, retrying");
                tokio::time::sleep(REGISTER_RETRY_INTERVAL).await;
            }
        }
    }
}
