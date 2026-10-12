// Gamepad Shell - Ubuntu Store client (gamepadd's private snapd API)
//
// A thin client of gamepadd's `com.ubuntu.Gamepad.Daemon1` API (system
// bus) - same reasoning as tdp_manager.rs/bluetooth_manager.rs being
// thin clients of the same daemon/btinputd: the actual `/run/snapd.socket`
// HTTP calls live in `gamepadd/src/snapd_client.rs` now, not here.
//
// This used to talk to `/run/snapd.socket` directly, from this app's own
// unprivileged, `daemon-scope: user` process, trusting that the
// `snapd-control` interface alone was enough to get install/remove
// requests authorized with no polkit/sudo prompt. Confirmed live against
// a real device that this does not work: a plain `player`-uid request
// gets a flat `401 {"message":"access denied","kind":"login-required"}`
// back from snapd's own request authorizer
// (`daemon/access.go`'s `authenticatedAccess`, which is what
// `POST /v2/snaps/{name}` install/remove actually uses) - `snapd-control`
// only grants the AppArmor rule to open the socket file at all, it does
// not make snapd treat a non-root confined process as pre-authorized.
// The identical request run as root gets past that check entirely, so
// the real calls now happen in gamepadd (already real root, for RAPL/
// MSR/hidraw access - see that crate's own `data/gamepadd.service`) and
// this module just asks it to do them over D-Bus, the same trust
// boundary the shell already crosses for TDP control and Bluetooth. See
// `gamepadd/src/snapd_client.rs`'s own module doc comment for the full
// story and the raw-request proof.
//
// Every call here opens its own short-lived proxy rather than caching
// one (same "no state to get out of sync" reasoning
// `bluetooth_manager.rs`'s `list_devices()` uses for its own
// single-shot calls) - simpler than threading a shared, reconnect-aware
// client through `app_store.rs`'s background install/remove thread,
// which is not the GTK main thread and so cannot rely on any shared
// GLib main-context state anyway. `gio::DBusProxy::new_sync()`/
// `call_sync()` block the calling thread but do not require a running
// main loop, so this is safe to call from that background thread
// exactly the way the previous direct-socket version was.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;

use crate::i18n::{fmt, gettext};

const DAEMON_BUS_NAME: &str = "com.ubuntu.Gamepad.Daemon";
const DAEMON_PATH: &str = "/com/ubuntu/Gamepad/Daemon";
const DAEMON_IFACE: &str = "com.ubuntu.Gamepad.Daemon1";

/// Everything that can go wrong talking to gamepadd's Store API -
/// deliberately flat (not per-endpoint) since every caller in
/// app_store.rs handles failure the same way: show an error banner and
/// let the user retry. `Connect` now covers "gamepadd itself is
/// unreachable" (the system-bus equivalent of the old direct-socket
/// client's own `Connect` variant, which meant "no /run/snapd.socket").
#[derive(Debug)]
pub enum SnapdError {
    Connect(String),
    /// gamepadd's own D-Bus method call failed - the wrapped string is
    /// whatever `zbus`/snapd_client.rs's own error `Display` produced on
    /// gamepadd's side (see that module for what those look like, e.g.
    /// a raw snapd `result.message`).
    Call(String),
}

impl std::fmt::Display for SnapdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapdError::Connect(e) => write!(f, "{}", fmt(&gettext("could not reach gamepadd: {error}"), &[("error", e)])),
            SnapdError::Call(e) => write!(f, "{e}"),
        }
    }
}

/// One task inside an in-flight snapd "change" (install/remove), as
/// reported by gamepadd's `PollChange` method - see `poll_change()`.
#[derive(Debug, Clone)]
pub struct ChangeProgress {
    /// Human-readable task summary, e.g. "Download snap
    /// \"antsy-alien-attack-pico\" (123) from channel \"stable\"" - shown
    /// as-is under the progress bar (see app_store_ui.rs's
    /// `build_install_progress()`).
    pub label: String,
    pub done: u64,
    pub total: u64,
    pub ready: bool,
    pub err: Option<String>,
}

/// A snap entry as gamepadd's `ListInstalledSnaps` reports it - only the
/// fields app_store.rs's reconciliation actually needs.
#[derive(Debug, Clone)]
pub struct InstalledSnap {
    pub name: String,
    pub version: String,
    pub revision: String,
}

fn connect_proxy() -> Result<gio::DBusProxy, SnapdError> {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .map_err(|e| SnapdError::Connect(e.to_string()))?;

    gio::DBusProxy::new_sync(
        &connection,
        gio::DBusProxyFlags::NONE,
        None,
        Some(DAEMON_BUS_NAME),
        DAEMON_PATH,
        DAEMON_IFACE,
        gio::Cancellable::NONE,
    )
    .map_err(|e| SnapdError::Connect(e.to_string()))
}

fn call(proxy: &gio::DBusProxy, method: &str, args: Option<&glib::Variant>) -> Result<glib::Variant, SnapdError> {
    proxy
        .call_sync(method, args, gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE)
        .map_err(|e| SnapdError::Call(e.to_string()))
}

/// True once gamepadd itself is reachable *and* reports its own
/// `/run/snapd.socket` as reachable - used to decide whether the Store
/// view should offer install/remove at all (e.g. the nested development
/// mode PLAN.md describes has no gamepadd underneath either), same
/// "probe, don't assume" shape as bluetooth_manager.rs's own
/// `connect_proxy()`.
pub fn is_available() -> bool {
    let Ok(proxy) = connect_proxy() else { return false };
    // gamepadd's `IsSnapdAvailable` has a single `bool` out-arg in its
    // Rust signature, but every D-Bus method reply body is a tuple of
    // its out-args regardless of count, so the actual reply GVariant
    // type is `(b)`, not bare `b` - `get::<(bool,)>()` is the correct
    // match here, not `get::<bool>()` (which would silently fail to
    // parse and this would always report unavailable).
    call(&proxy, "IsSnapdAvailable", None)
        .ok()
        .and_then(|v| v.get::<(bool,)>())
        .map(|(available,)| available)
        .unwrap_or(false)
}

/// gamepadd's `ListInstalledSnaps` - every currently-installed snap,
/// used by app_store.rs to mark catalog entries "Installed" and to gate
/// the "Remove" action on `removable` catalog games that are actually
/// present.
pub fn list_installed() -> Result<Vec<InstalledSnap>, SnapdError> {
    let proxy = connect_proxy()?;
    let reply = call(&proxy, "ListInstalledSnaps", None)?;
    let (snaps,) = reply
        .get::<(Vec<(String, String, String)>,)>()
        .ok_or_else(|| SnapdError::Call(gettext("unexpected ListInstalledSnaps reply shape")))?;
    Ok(snaps
        .into_iter()
        .map(|(name, version, revision)| InstalledSnap { name, version, revision })
        .collect())
}

/// gamepadd's `ListModelSnaps` - every snap name the device's model
/// assertion requires, used by app_store.rs as the authoritative
/// "not removable" signal instead of the catalog's own `removable` flag
/// (see gamepadd/src/snapd_client.rs::model_snap_names()'s doc comment
/// for why: a side-loaded build of a model snap keeps its name but not
/// its revision, so name is still the right comparison key, same as
/// `is_installed()` above).
pub fn list_model_snaps() -> Result<Vec<String>, SnapdError> {
    let proxy = connect_proxy()?;
    let reply = call(&proxy, "ListModelSnaps", None)?;
    let (names,) = reply
        .get::<(Vec<String>,)>()
        .ok_or_else(|| SnapdError::Call(gettext("unexpected ListModelSnaps reply shape")))?;
    Ok(names)
}

/// gamepadd's `ListJoystickSnaps` - every snap whose `joystick` plug is
/// connected, i.e. every snap that reads the gamepad itself. main.rs keeps
/// the stick-as-pointer, D-pad-as-arrows and A-as-Enter emulation away
/// from their windows (see native_gamepad::wants_emulation()).
pub fn list_joystick_snaps() -> Result<Vec<String>, SnapdError> {
    let proxy = connect_proxy()?;
    let reply = call(&proxy, "ListJoystickSnaps", None)?;
    // Not marked for translation like the Store's errors above: this one is
    // only ever logged, never shown.
    let (names,) = reply
        .get::<(Vec<String>,)>()
        .ok_or_else(|| SnapdError::Call("unexpected ListJoystickSnaps reply shape".to_string()))?;
    Ok(names)
}

/// gamepadd's `InstallSnap` - returns the change id to hand to
/// `poll_change()`. `classic` mirrors the catalog entry's own
/// `install_flags` containing `--classic` (see gamepad-game-store's
/// schema).
pub fn start_install(name: &str, channel: &str, classic: bool) -> Result<String, SnapdError> {
    let proxy = connect_proxy()?;
    let args = (name, channel, classic).to_variant();
    let reply = call(&proxy, "InstallSnap", Some(&args))?;
    let (change_id,) = reply
        .get::<(String,)>()
        .ok_or_else(|| SnapdError::Call(gettext("unexpected InstallSnap reply shape")))?;
    Ok(change_id)
}

/// gamepadd's `RemoveSnap` - callers must have already checked
/// `app_store::is_removable()` (the device model's own snap list, not the
/// catalog's `removable` flag) before offering this at all; nothing on
/// gamepadd's side enforces that policy, it is UI-level trust per this
/// feature's design.
pub fn start_remove(name: &str) -> Result<String, SnapdError> {
    let proxy = connect_proxy()?;
    let args = (name,).to_variant();
    let reply = call(&proxy, "RemoveSnap", Some(&args))?;
    let (change_id,) = reply
        .get::<(String,)>()
        .ok_or_else(|| SnapdError::Call(gettext("unexpected RemoveSnap reply shape")))?;
    Ok(change_id)
}

/// gamepadd's `ConnectInterface`, connecting `plug_snap:plug_name` to
/// `slot_snap:slot_name` - used after a successful install to connect
/// `wayland` (to `gamepad-shell:wayland`) and `joystick` (to the core
/// snap's slot), per this feature's post-install wiring. Intentionally
/// tolerant of failure on the caller's side: a game snap that does not
/// declare a given plug at all (e.g. no `joystick` plug) fails this call
/// harmlessly, so app_store.rs's `connect_game_interfaces()` logs and
/// moves on rather than treating it as fatal to the install.
pub fn connect_interface(
    plug_snap: &str,
    plug_name: &str,
    slot_snap: &str,
    slot_name: &str,
) -> Result<(), SnapdError> {
    let proxy = connect_proxy()?;
    let args = (plug_snap, plug_name, slot_snap, slot_name).to_variant();
    call(&proxy, "ConnectInterface", Some(&args))?;
    Ok(())
}

/// gamepadd's `PollChange` once - see `ChangeProgress`'s doc comment.
/// Called repeatedly from a background thread (spawned by
/// app_store.rs, since a real install/remove can take a while) without
/// this module owning any polling/threading policy itself - same
/// separation tdp_manager.rs draws between "read one value" and its
/// caller's own refresh cadence.
pub fn poll_change(change_id: &str) -> Result<ChangeProgress, SnapdError> {
    let proxy = connect_proxy()?;
    let args = (change_id,).to_variant();
    let reply = call(&proxy, "PollChange", Some(&args))?;
    let (label, done, total, ready, err) = reply
        .get::<(String, u64, u64, bool, String)>()
        .ok_or_else(|| SnapdError::Call(gettext("unexpected PollChange reply shape")))?;
    Ok(ChangeProgress { label, done, total, ready, err: (!err.is_empty()).then_some(err) })
}
