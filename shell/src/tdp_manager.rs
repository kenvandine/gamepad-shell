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
use std::rc::Rc;
use std::time::{Duration, Instant};

use gio::prelude::*;

const DAEMON_BUS_NAME: &str = "com.ubuntu.Gamepad.Daemon";
const DAEMON_PATH: &str = "/com/ubuntu/Gamepad/Daemon";
const DAEMON_IFACE: &str = "com.ubuntu.Gamepad.Daemon1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TdpState {
    pub watts: u32,
    pub min_watts: u32,
    pub max_watts: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::mpsc;

    fn session_connection() -> gio::DBusConnection {
        gio::DBusConnection::for_address_sync(
            &std::env::var("DBUS_SESSION_BUS_ADDRESS").expect("run under dbus-run-session"),
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        )
        .unwrap()
    }

    #[test]
    fn writes_reject_read_started_before_or_during_write_even_after_callback() {
        let writes = WriteBarrier::default();
        let before = writes.generation.get();
        writes.begin();
        let during = writes.generation.get();
        assert!(!writes.accepts(before));
        assert!(!writes.accepts(during));
        writes.finish();
        assert!(!writes.accepts(before));
        assert!(!writes.accepts(during));
        assert!(writes.accepts(writes.generation.get()));
    }

    #[test]
    #[ignore = "run under dbus-run-session; actual delayed D-Bus replies"]
    fn delayed_dbus_keeps_input_and_ui_nonblocking_and_preserves_write_cache() {
        let (started, ready) = mpsc::channel();
        let (quit, stop) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let context = glib::MainContext::new();
            context.with_thread_default(|| {
                let connection = session_connection();
                connection.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus",
                    "org.freedesktop.DBus", "RequestName",
                    Some(&(DAEMON_BUS_NAME, 4u32).to_variant()), None,
                    gio::DBusCallFlags::NONE, 1000, gio::Cancellable::NONE).unwrap();
                let watts = Rc::new(Cell::new(15u32));
                let node = gio::DBusNodeInfo::for_xml(
                    "<node><interface name='org.freedesktop.DBus.Properties'><method name='GetAll'><arg type='s' direction='in'/><arg type='a{sv}' direction='out'/></method></interface><interface name='com.ubuntu.Gamepad.Daemon1'><method name='CompositeSnapshot'><arg type='s' direction='out'/></method><method name='SetTdpWatts'><arg type='u' direction='in'/></method></interface></node>"
                ).unwrap();
                let values = watts.clone();
                let properties = connection.register_object(DAEMON_PATH, &node.lookup_interface("org.freedesktop.DBus.Properties").unwrap())
                    .method_call(move |_, _, _, _, _, _, invocation| {
                        let properties = HashMap::from([
                            ("Available".to_string(), true.to_variant()),
                            ("TdpWatts".into(), values.get().to_variant()),
                            ("MinWatts".into(), 5u32.to_variant()),
                            ("MaxWatts".into(), 30u32.to_variant()),
                            ("TdpBackend".into(), "rapl".to_variant()),
                        ]);
                        glib::MainContext::ref_thread_default().spawn_local(async move {
                            glib::timeout_future(Duration::from_millis(500)).await;
                            invocation.return_value(Some(&(properties,).to_variant()));
                        });
                    }).build().unwrap();
                let methods = connection.register_object(DAEMON_PATH, &node.lookup_interface(DAEMON_IFACE).unwrap())
                    .method_call(move |_, _, _, _, method, parameters, invocation| {
                        if method == "CompositeSnapshot" {
                            glib::MainContext::ref_thread_default().spawn_local(async move {
                                glib::timeout_future(Duration::from_millis(500)).await;
                                let json = r#"{"version":1,"boot_id":"test","sources":["/dev/input/event4"],"target_types":["xb360"],"error":null}"#;
                                invocation.return_value(Some(&(json,).to_variant()));
                            });
                        } else {
                            let (requested,) = parameters.get::<(u32,)>().unwrap();
                            let watts = watts.clone();
                            glib::MainContext::ref_thread_default().spawn_local(async move {
                                glib::timeout_future(Duration::from_millis(300)).await;
                                watts.set(requested);
                                invocation.return_value(Some(&().to_variant()));
                            });
                        }
                    }).build().unwrap();
                started.send(()).unwrap();
                while stop.try_recv().is_err() {
                    context.iteration(false);
                    std::thread::sleep(Duration::from_millis(1));
                }
                connection.unregister_object(properties).unwrap();
                connection.unregister_object(methods).unwrap();
            }).unwrap();
        });
        ready.recv().unwrap();
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let connection = session_connection();
                let power_connection = connection.clone();
                let power = TdpManagerClient::with_reader(move || {
                    let proxy = gio::DBusProxy::new_sync(
                        &power_connection,
                        gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS,
                        None,
                        Some(DAEMON_BUS_NAME),
                        DAEMON_PATH,
                        DAEMON_IFACE,
                        gio::Cancellable::NONE,
                    )
                    .map_err(|error| error.to_string())?;
                    TdpManagerClient::read_proxy(proxy)
                });
                let mut input = crate::inputplumber::Client::test_host(connection);
                let begin = Instant::now();
                for _ in 0..1000 {
                    input.refresh();
                    assert!(power.state().is_none());
                }
                assert!(
                    begin.elapsed() < Duration::from_millis(100),
                    "caller must not wait for 500ms D-Bus"
                );
                let deadline = Instant::now() + Duration::from_secs(4);
                while !input.ownership.ready || power.state().is_none() {
                    input.refresh();
                    context.iteration(false);
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert_eq!(power.state().unwrap().watts, 15);
                // Launch a read of the old hardware state, then set while it waits.
                std::thread::sleep(Duration::from_millis(1050));
                power.state();
                std::thread::sleep(Duration::from_millis(50));
                power.set_watts(20);
                let deadline = Instant::now() + Duration::from_secs(4);
                while power.last_set_watts.get().is_some() {
                    assert_eq!(power.state().unwrap().watts, 20, "stale reply erased optimistic write");
                    context.iteration(false);
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert_eq!(power.state().unwrap().watts, 20);
                quit.send(()).unwrap();
                let deadline = Instant::now() + Duration::from_secs(4);
                while input.ownership.ready {
                    input.refresh();
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert!(
                    input
                        .ownership
                        .snapshot
                        .sources
                        .contains(std::path::Path::new("/dev/input/event4")),
                    "service failure must retain physical-source exclusions"
                );
                let begin = Instant::now();
                for _ in 0..1000 {
                    input.refresh();
                    power.state();
                }
                assert!(begin.elapsed() < Duration::from_millis(100));
            })
            .unwrap();
        server.join().unwrap();
    }
}

fn connect_proxy() -> Option<gio::DBusProxy> {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .inspect_err(|error| tracing::debug!(%error, "no system bus"))
        .ok()?;

    gio::DBusProxy::new_sync(
        &connection,
        gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS,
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
    last_set_watts: Rc<Cell<Option<u32>>>,
    last_set_gpu_profile: Rc<RefCell<Option<String>>>,
    last_set_platform_profile: Rc<RefCell<Option<String>>>,
    last_set_charge_limit: Rc<Cell<Option<u8>>>,
    poll: RefCell<crate::background_poll::BackgroundPoll<PowerRead>>,
    writes: Rc<WriteBarrier>,
    refresh_generation: Cell<u64>,
    last_success: Cell<Option<Instant>>,
}

type PowerRead = (gio::DBusProxy, std::collections::HashMap<String, glib::Variant>);

#[derive(Default)]
struct WriteBarrier {
    generation: Cell<u64>,
    pending: Cell<usize>,
}

impl WriteBarrier {
    fn begin(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.pending.set(self.pending.get() + 1);
    }
    fn finish(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.pending.set(self.pending.get() - 1);
    }
    fn accepts(&self, generation: u64) -> bool {
        self.pending.get() == 0 && generation == self.generation.get()
    }
}

impl TdpManagerClient {
    pub fn new() -> Self {
        Self::with_reader(|| {
            let proxy = connect_proxy().ok_or("gamepadd connection unavailable")?;
            Self::read_proxy(proxy)
        })
    }

    fn read_proxy(proxy: gio::DBusProxy) -> Result<PowerRead, String> {
        let reply = proxy
            .connection()
            .call_sync(
                Some(DAEMON_BUS_NAME),
                DAEMON_PATH,
                "org.freedesktop.DBus.Properties",
                "GetAll",
                Some(&(DAEMON_IFACE,).to_variant()),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                1000,
                gio::Cancellable::NONE,
            )
            .map_err(|error| error.to_string())?;
        let (properties,) = reply
            .get::<(std::collections::HashMap<String, glib::Variant>,)>()
            .ok_or("invalid gamepadd GetAll reply")?;
        Ok((proxy, properties))
    }

    fn with_reader(read: impl FnMut() -> Result<PowerRead, String> + Send + 'static) -> Self {
        Self {
            proxy: RefCell::new(None),
            last_set_watts: Rc::new(Cell::new(None)),
            last_set_gpu_profile: Rc::new(RefCell::new(None)),
            last_set_platform_profile: Rc::new(RefCell::new(None)),
            last_set_charge_limit: Rc::new(Cell::new(None)),
            poll: RefCell::new(crate::background_poll::BackgroundPoll::new(read)),
            writes: Rc::new(WriteBarrier::default()),
            refresh_generation: Cell::new(0),
            last_success: Cell::new(None),
        }
    }

    fn refresh_properties(&self) -> bool {
        let mut poll = self.poll.borrow_mut();
        if let Some(result) = poll.take() {
            // A reply launched before/during a setter cannot erase its
            // optimistic value. Only a read after all write callbacks wins.
            if self.writes.accepts(self.refresh_generation.get()) {
                match result {
                    Ok((proxy, properties)) => {
                        for (name, value) in properties {
                            proxy.set_cached_property(&name, Some(&value));
                        }
                        *self.proxy.borrow_mut() = Some(proxy);
                        self.last_success.set(Some(Instant::now()));
                        self.clear_optimistic();
                    }
                    Err(error) => {
                        tracing::warn!(%error, "cannot refresh gamepadd properties; retrying in background");
                        *self.proxy.borrow_mut() = None;
                        self.clear_optimistic();
                    }
                }
            }
        }
        if self.writes.pending.get() == 0 && poll.start() {
            self.refresh_generation.set(self.writes.generation.get());
        }
        self.proxy.borrow().is_some()
            && self
                .last_success
                .get()
                .is_some_and(|last| last.elapsed() < Duration::from_secs(10))
    }

    fn clear_optimistic(&self) {
        self.last_set_watts.set(None);
        self.last_set_charge_limit.set(None);
        self.last_set_gpu_profile.borrow_mut().take();
        self.last_set_platform_profile.borrow_mut().take();
    }

    fn call_setter(&self, proxy: &gio::DBusProxy, method: &'static str, args: glib::Variant) {
        self.writes.begin();
        let writes = self.writes.clone();
        let watts = self.last_set_watts.clone();
        let charge = self.last_set_charge_limit.clone();
        let gpu = self.last_set_gpu_profile.clone();
        let platform = self.last_set_platform_profile.clone();
        proxy.call(
            method,
            Some(&args),
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
            move |result| {
                writes.finish();
                if let Err(error) = result {
                    watts.set(None);
                    charge.set(None);
                    gpu.borrow_mut().take();
                    platform.borrow_mut().take();
                    tracing::warn!(%error, method, "gamepadd write failed; invalidating optimistic state");
                }
            },
        );
    }

    fn available_property(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| {
            proxy
                .cached_property("Available")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false)
        })
    }

    pub fn is_available(&self) -> bool {
        self.available_property()
    }

    /// Same shape as bluetooth_manager.rs's `try_reconnect()` - safe to
    /// call unconditionally and often, a no-op once already connected.
    pub fn try_reconnect(&self) {
        self.refresh_properties();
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

        // Prefer a pending local write until a post-callback GetAll confirms
        // hardware state (gamepadd does not yet emit PropertiesChanged).
        // If D-Bus reports 0 (which AMD ryzenadj returns prior to the first write),
        // initialize to a sensible baseline (15W clamped within bounds) rather than 0W.
        let watts = if let Some(local) = self.last_set_watts.get() {
            local.clamp(min_watts, max_watts)
        } else if dbus_watts > 0 {
            dbus_watts.clamp(min_watts, max_watts)
        } else {
            15u32.clamp(min_watts, max_watts)
        };
        Some(TdpState {
            watts,
            min_watts,
            max_watts,
        })
    }

    pub fn set_watts(&self, watts: u32) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        self.last_set_watts.set(Some(watts));
        // gamepadd's lenovo-wmi backend can only apply a TDP in the
        // firmware's "custom" platform profile and switches to it itself -
        // mirror that locally so the Power Profile row doesn't keep
        // showing the preset the write just left (no PropertiesChanged
        // comes back, see state()).
        if proxy
            .cached_property("TdpBackend")
            .and_then(|v| v.get::<String>())
            .as_deref()
            == Some("lenovo-wmi")
        {
            *self.last_set_platform_profile.borrow_mut() = Some("custom".to_string());
        }
        self.call_setter(proxy, "SetTdpWatts", (watts,).to_variant());
    }

    /// `false` on anything but gamepadd's verified xe backend - see
    /// gamepadd/src/gpu.rs's module doc comment for why i915/amdgpu are not
    /// implemented there yet.
    pub fn gpu_available(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| {
            proxy
                .cached_property("GpuAvailable")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false)
        })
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
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        *self.last_set_gpu_profile.borrow_mut() = Some(profile.to_string());
        self.call_setter(proxy, "SetGpuProfile", (profile,).to_variant());
    }

    /// `false` on hardware with no `charge_control_end_threshold` sysfs
    /// attribute - see gamepadd/src/battery.rs's module doc comment (not
    /// present on this project's own MSI Claw test unit).
    pub fn battery_charge_limit_available(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| {
            proxy
                .cached_property("BatteryChargeLimitAvailable")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false)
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
        self.proxy
            .borrow()
            .as_ref()?
            .cached_property("BatteryChargeLimitPercent")?
            .get::<u8>()
    }

    pub fn set_battery_charge_limit_percent(&self, percent: u8) {
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        self.last_set_charge_limit.set(Some(percent));
        self.call_setter(proxy, "SetBatteryChargeLimitPercent", (percent,).to_variant());
    }

    /// `false` on hardware with no `/sys/firmware/acpi/platform_profile` -
    /// see gamepadd/src/platform_profile.rs's module doc comment (not
    /// present on this project's own MSI Claw test unit).
    pub fn platform_profile_available(&self) -> bool {
        if !self.refresh_properties() {
            return false;
        }
        self.proxy.borrow().as_ref().is_some_and(|proxy| {
            proxy
                .cached_property("PlatformProfileAvailable")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false)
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
        let borrowed = self.proxy.borrow();
        let Some(proxy) = borrowed.as_ref() else { return };
        *self.last_set_platform_profile.borrow_mut() = Some(profile.to_string());
        self.call_setter(proxy, "SetPlatformProfile", (profile,).to_variant());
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
        proxy.call(
            "FixControllerMode",
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    tracing::warn!(%error, "FixControllerMode failed");
                }
            },
        );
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
        proxy.call(
            "FixControllerModeLive",
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    tracing::warn!(%error, "FixControllerModeLive failed");
                }
            },
        );
    }
}
