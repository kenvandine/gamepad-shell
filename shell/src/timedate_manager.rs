// Gamepad Shell - date/time and timezone control
//
// A thin client for `org.freedesktop.timedate1`, the same style as
// network_manager.rs and bluetooth_manager.rs (plain gio, no client
// library exists for this service). Property-change notifications and
// async call results are both
// forwarded through an `mpsc::SyncSender` rather than connected directly to
// a closure, for the same reason as those two modules: GDBusProxy's signal
// connections require `Send + Sync` closures that this codebase's
// `Rc`-based UI state cannot satisfy.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

use gio::prelude::*;

use crate::i18n::{fmt, gettext, pgettext};

const TIMEDATE_BUS_NAME: &str = "org.freedesktop.timedate1";
const TIMEDATE_PATH: &str = "/org/freedesktop/timedate1";
const TIMEDATE_IFACE: &str = "org.freedesktop.timedate1";

#[derive(Debug)]
pub enum TimedateEvent {
    /// A cached property changed (Timezone/NTP/NTPSynchronized) - the
    /// handler is expected to just re-read current state, same as every
    /// other live client in this codebase.
    Changed,
    /// A requested operation (SetTimezone/SetNTP/SetTime/ListTimezones)
    /// failed; carries a human-readable message for the page to show.
    Error(String),
    /// `list_timezones()`'s result.
    TimezonesReady(Vec<String>),
}

/// Live handle to `systemd-timedated`. `is_available()` is `false` (rather
/// than this whole type being `Option`-wrapped) when it is not reachable on
/// the system bus, matching every other live client in this codebase's
/// "the page shows this rather than treats it as an error" framing.
pub struct TimedateManagerClient {
    proxy: Option<gio::DBusProxy>,
    events_tx: SyncSender<TimedateEvent>,
}

impl TimedateManagerClient {
    /// Connecting to the system bus and constructing the proxy are both
    /// done synchronously, matching the other live clients' precedent for a
    /// local system service.
    pub fn new() -> (Self, Receiver<TimedateEvent>) {
        let (events_tx, events_rx) = sync_channel(64);

        let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
            .inspect_err(|error| tracing::debug!(%error, "cannot reach the system bus"))
            .ok();

        // Unlike UPower/NetworkManager (always-running services where
        // DO_NOT_AUTO_START never mattered), systemd-timedated is
        // D-Bus-activated on demand and stops itself after a short idle
        // timeout. Plain DO_NOT_AUTO_START blocks *any* call through the
        // proxy from activating it - not just at construction - so every
        // call here would fail as soon as it had been idle (see the
        // dbus-proxy-auto-start-flag memory / PLAN.md #4.9).
        //
        // A prior fix swapped that for DO_NOT_AUTO_START_AT_CONSTRUCTION,
        // reasoning that "opening the page doesn't need to wake the
        // service up" - but that flag also skips the initial GetAll that
        // populates timezone()/ntp_enabled()/ntp_synchronized()'s cached
        // properties, and nothing ever repeats that GetAll later (only a
        // PropertiesChanged signal refreshes the cache, which idle
        // timedated never emits on its own). Whenever this proxy happened
        // to be constructed while timedated was stopped - the common case,
        // given its idle timeout - Settings > Time got stuck showing
        // "Unknown timezone - network time off" forever, regardless of the
        // service's real state, until something else (e.g. the user
        // manually toggling Network Time) incidentally triggered a
        // PropertiesChanged. Every caller of this constructor only ever
        // does so because it is about to read or act on current
        // timezone/NTP state, so there is no "needlessly" here - plain
        // `NONE` lets that initial GetAll autostart the service like any
        // other call already does, fixing the stale display without
        // reintroducing DO_NOT_AUTO_START's every-future-call problem.
        let proxy = connection.and_then(|connection| {
            gio::DBusProxy::new_sync(
                &connection,
                gio::DBusProxyFlags::NONE,
                None,
                Some(TIMEDATE_BUS_NAME),
                TIMEDATE_PATH,
                TIMEDATE_IFACE,
                gio::Cancellable::NONE,
            )
            .inspect_err(|error| tracing::debug!(%error, "no org.freedesktop.timedate1 (timedated not available?)"))
            .ok()
        });

        if let Some(proxy) = &proxy {
            let tx = events_tx.clone();
            proxy.connect_g_properties_changed(move |_, _, _| {
                let _ = tx.try_send(TimedateEvent::Changed);
            });
        }

        (Self { proxy, events_tx }, events_rx)
    }

    pub fn is_available(&self) -> bool {
        self.proxy.is_some()
    }

    /// Force-refetches Timezone/NTP/NTPSynchronized directly via
    /// `org.freedesktop.DBus.Properties.GetAll` (a fully interface-
    /// qualified method name bypasses this proxy's own configured
    /// `org.freedesktop.timedate1` interface, confirmed live) and writes
    /// the results back into this proxy's own cache, so
    /// timezone()/ntp_enabled()/ntp_synchronized() reflect them
    /// afterward same as always.
    ///
    /// This exists because `cached_property()` alone goes stale in a way
    /// nothing else here recovers from: systemd-timedated is D-Bus-
    /// activated and exits after a short idle timeout (confirmed live,
    /// repeated start/"Deactivated successfully" cycles - see
    /// `TimedateManagerClient::new()`'s doc comment on the same fact),
    /// and once its bus owner disappears GDBusProxy invalidates its
    /// property cache with no automatic re-fetch of its own - the next
    /// `g-properties-changed` this session happens to observe (which does
    /// fire on that invalidation) then finds an empty cache and reports
    /// "Unknown timezone - network time off" even though the system's
    /// real state never actually changed. Call this whenever a caller is
    /// about to read that state after potentially having been away for a
    /// while, before trusting it - settings_time_ui.rs does so every time
    /// the page becomes visible again.
    pub fn refresh(&self) {
        let Some(proxy) = &self.proxy else { return };
        let Ok(reply) = proxy.call_sync(
            "org.freedesktop.DBus.Properties.GetAll",
            Some(&(TIMEDATE_IFACE,).to_variant()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
        ) else {
            return;
        };
        let Some(props) = reply.child_value(0).get::<HashMap<String, glib::Variant>>() else { return };
        for (name, value) in props {
            proxy.set_cached_property(&name, Some(&value));
        }
    }

    pub fn timezone(&self) -> Option<String> {
        self.proxy.as_ref()?.cached_property("Timezone").and_then(|v| v.get::<String>())
    }

    /// Points `chrono::Local` (used by the topbar clock and anything else
    /// that wants wall-clock local time) at this D-Bus-reported zone via
    /// the `TZ` environment variable.
    ///
    /// This process cannot rely on `chrono::Local` reading `/etc/localtime`
    /// itself and picking up changes to it later. `chrono::Local`'s Unix
    /// cache decides whether to re-resolve the zone by comparing
    /// `fs::symlink_metadata("/etc/localtime")`'s mtime to what it saw
    /// last time - i.e. the mtime of the `/etc/localtime` symlink dirent
    /// itself, not of whatever it (possibly transitively) resolves to.
    /// On this image `/etc/localtime` is a *permanent* symlink to
    /// `writable/localtime` (Ubuntu Core's writable-overlay redirection
    /// for `/etc`), baked in at image build and never touched again -
    /// `systemd-timedated`'s `SetTimezone` only ever rewrites what that
    /// second symlink resolves to, confirmed live (the top symlink's
    /// mtime stayed at image-build time while the resolved zoneinfo data
    /// changed under it). So the first `chrono::Local::now()` this
    /// process ever calls caches whatever zone was in effect at that
    /// moment - typically still the image default, before this shell's
    /// own timezone autodetect/NTP-derived `SetTimezone` calls land - and
    /// then never re-resolves for the rest of the process's life, however
    /// many times `SetTimezone` runs after that. `TZ=<IANA name>` sidesteps
    /// this entirely: chrono re-checks its *value* (not any file's mtime)
    /// on every call more than a second old, so this stays live no matter
    /// how the underlying symlink chain behaves.
    pub fn sync_process_tz(&self) {
        if let Some(tz) = self.timezone() {
            std::env::set_var("TZ", tz);
        }
    }

    pub fn ntp_enabled(&self) -> bool {
        self.proxy.as_ref().and_then(|proxy| proxy.cached_property("NTP")).and_then(|v| v.get::<bool>()).unwrap_or(false)
    }

    pub fn ntp_synchronized(&self) -> bool {
        self.proxy
            .as_ref()
            .and_then(|proxy| proxy.cached_property("NTPSynchronized"))
            .and_then(|v| v.get::<bool>())
            .unwrap_or(false)
    }

    fn call(&self, method: &str, parameters: Option<&glib::Variant>) {
        let Some(proxy) = &self.proxy else { return };
        let tx = self.events_tx.clone();
        proxy.call(method, parameters, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, move |result| {
            if let Err(error) = result {
                let _ = tx.try_send(TimedateEvent::Error(error.to_string()));
            }
        });
    }

    /// `true` requests interactive polkit auth.
    pub fn set_timezone(&self, name: &str) {
        self.call("SetTimezone", Some(&(name, true).to_variant()));
    }

    pub fn set_ntp(&self, enabled: bool) {
        self.call("SetNTP", Some(&(enabled, true).to_variant()));
    }

    /// `usec` is Unix microseconds. `relative` is always `false`
    /// (absolute time).
    pub fn set_time(&self, usec: i64) {
        self.call("SetTime", Some(&(usec, false, true).to_variant()));
    }

    /// Async: ~400 entries, fetched lazily rather than up front. Result
    /// arrives as `TimedateEvent::TimezonesReady`/
    /// `TimedateEvent::Error` through the same channel as everything else,
    /// since `DBusProxy::call`'s completion closure has the same
    /// `Send + Sync`-incompatibility as property-change signals.
    pub fn list_timezones(&self) {
        let Some(proxy) = &self.proxy else { return };
        let tx = self.events_tx.clone();
        proxy.call("ListTimezones", None, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE, move |result| {
            match result {
                Ok(reply) => {
                    let zones = reply.child_value(0).get::<Vec<String>>().unwrap_or_default();
                    let _ = tx.try_send(TimedateEvent::TimezonesReady(zones));
                }
                Err(error) => {
                    let _ = tx.try_send(TimedateEvent::Error(error.to_string()));
                }
            }
        });
    }
}

/// Convenience for callers that just need this process's `TZ` brought up
/// to date and have no other reason to hold a live client - see
/// status_ui.rs's start(), which calls this once at startup so the
/// topbar clock (which has no D-Bus dependency of its own otherwise)
/// picks up the real local time instead of `chrono::Local`'s silent UTC
/// fallback.
pub fn sync_process_timezone() {
    let (client, _events) = TimedateManagerClient::new();
    if !client.is_available() {
        return;
    }
    client.refresh();
    client.sync_process_tz();
}

// --------------------------------------------------------------- pure logic

/// Pulled out as a pure function (rather than left inline in
/// settings_time_ui.rs) so it is unit-testable without a display, and
/// reusable by
/// bin/settings_time_probe.rs, which exercises the same D-Bus round trip
/// tests/dbus/test_gp_settings_time_dbus.py's C predecessor did but reads
/// this text directly instead of walking a built GtkLabel.
pub fn current_text(tz: Option<&str>, ntp_enabled: bool, ntp_synchronized: bool) -> String {
    let sync_word = if ntp_enabled {
        if ntp_synchronized { gettext("synchronized") } else { gettext("syncing\u{2026}") }
    } else {
        gettext("network time off")
    };
    let timezone = tz.map(str::to_string).unwrap_or_else(|| gettext("Unknown timezone"));
    fmt(&gettext("{timezone} \u{2014} {state}"), &[("timezone", &timezone), ("state", &sync_word)])
}

/// Whether the user has ever explicitly picked a timezone from Settings >
/// Time - gates geoip_manager's network-based auto-guess (see that
/// module's doc comment). A plain marker file under
/// $XDG_STATE_HOME/gamepad-shell rather than a GSettings key: confirmed
/// on a real boot that dconf cannot initialize under this snap's strict
/// confinement (AppArmor denies `mkdir` on /run/user/<uid>/dconf, which
/// is outside the snap's own writable area, so every GSettings *write*
/// silently fails to persist even though reads still work fine against
/// the compiled schema defaults). Same directory settings_display.rs's
/// persist_choice() already uses successfully for the same reason.
fn manual_timezone_marker_path() -> std::path::PathBuf {
    glib::user_state_dir().join("gamepad-shell/timezone-set-manually")
}

pub fn timezone_set_manually() -> bool {
    manual_timezone_marker_path().exists()
}

pub fn mark_timezone_set_manually() -> std::io::Result<()> {
    let path = manual_timezone_marker_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, "")
}

/// Same "has the user ever touched this from Settings" gate as
/// `timezone_set_manually()`, for Network Time. Nothing in this codebase
/// or the gadget/model repos actually forces NTP on at image-build or
/// first-boot time - it has only ever been whatever `systemd-timedated`
/// itself defaults to (NTP=true when `systemd-timesyncd.service` is
/// enabled, which it normally is) - so gate an explicit `SetNTP(true)`
/// the same way as the timezone auto-guess: apply it once at every
/// startup, but only until the user has ever pressed the Network Time
/// button in Settings > Time, manually turning it off included.
fn manual_ntp_marker_path() -> std::path::PathBuf {
    glib::user_state_dir().join("gamepad-shell/ntp-set-manually")
}

pub fn ntp_set_manually() -> bool {
    manual_ntp_marker_path().exists()
}

pub fn mark_ntp_set_manually() -> std::io::Result<()> {
    let path = manual_ntp_marker_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, "")
}

pub fn ntp_button_label(ntp_enabled: bool) -> String {
    fmt(
        &gettext("Network Time: {state}"),
        &[("state", &if ntp_enabled { pgettext("switch state", "On") } else { pgettext("switch state", "Off") })],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not part of the normal suite (needs a real system bus, and
    /// timedated to be reachable - it is D-Bus-activatable so this also
    /// exercises that activation path): a quick live sanity check, run
    /// manually with `cargo test --lib timedate_manager::tests::
    /// live_smoke_test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_smoke_test() {
        let (client, _rx) = TimedateManagerClient::new();
        println!("available: {}", client.is_available());
        println!("timezone: {:?}", client.timezone());
        println!("ntp_enabled: {}", client.ntp_enabled());
        println!("ntp_synchronized: {}", client.ntp_synchronized());
    }

    #[test]
    fn current_text_synced() {
        assert_eq!(current_text(Some("Europe/London"), true, true), "Europe/London \u{2014} synchronized");
    }

    #[test]
    fn current_text_syncing() {
        assert_eq!(current_text(Some("Europe/London"), true, false), "Europe/London \u{2014} syncing\u{2026}");
    }

    #[test]
    fn current_text_ntp_off() {
        assert_eq!(current_text(Some("Europe/London"), false, false), "Europe/London \u{2014} network time off");
    }

    #[test]
    fn timezone_set_manually_round_trip() {
        let root = std::env::temp_dir().join(format!("gp-timedate-manager-rs-test-{}", std::process::id()));
        std::env::set_var("XDG_STATE_HOME", &root);

        assert!(!timezone_set_manually());
        mark_timezone_set_manually().unwrap();
        assert!(timezone_set_manually());
    }

    #[test]
    fn ntp_set_manually_round_trip() {
        let root = std::env::temp_dir().join(format!("gp-timedate-manager-rs-test-ntp-{}", std::process::id()));
        std::env::set_var("XDG_STATE_HOME", &root);

        assert!(!ntp_set_manually());
        mark_ntp_set_manually().unwrap();
        assert!(ntp_set_manually());
    }

    #[test]
    fn current_text_unknown_timezone_falls_back() {
        assert_eq!(current_text(None, false, false), "Unknown timezone \u{2014} network time off");
    }

    #[test]
    fn ntp_button_label_text() {
        assert_eq!(ntp_button_label(true), "Network Time: On");
        assert_eq!(ntp_button_label(false), "Network Time: Off");
    }
}
