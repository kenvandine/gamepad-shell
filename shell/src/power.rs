// Gamepad Shell - system power control (reboot, power off, suspend) and sleep watch
//
// Fire-and-forget: an `org.freedesktop.login1.Manager` call over the
// system bus, falling back to a `systemctl` subprocess only if the bus
// itself is unreachable. Shared by the top bar's power popover and
// settings_display_ui.rs's "Apply Settings" reboot.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;

fn call_login1(method: &str, fallback_command: &str) {
    match gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
        Ok(connection) => {
            let method_owned = method.to_string();
            connection.call(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                method,
                Some(&(true,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                move |result| {
                    if let Err(error) = result {
                        tracing::warn!(%error, method = method_owned, "logind request failed");
                    }
                },
            );
        }
        Err(error) => {
            tracing::debug!(%error, fallback_command, "system bus unreachable, falling back to systemctl");
            let mut parts = fallback_command.split_whitespace();
            let Some(program) = parts.next() else { return };
            if let Err(error) = std::process::Command::new(program).args(parts).spawn() {
                tracing::warn!(%error, fallback_command, "systemctl fallback failed");
            }
        }
    }
}

pub fn reboot() {
    call_login1("Reboot", "systemctl reboot");
}

pub fn poweroff() {
    call_login1("PowerOff", "systemctl poweroff");
}

/// Suspends to RAM. Same `shutdown` snap plug as reboot/poweroff above
/// already covers logind's `Suspend` method too (checked snapd's own
/// `shutdown` interface source: its AppArmor rule lists Suspend alongside
/// Reboot/PowerOff/Halt on the same `org.freedesktop.login1.Manager`
/// path) - no snapcraft.yaml change needed.
pub fn suspend() {
    call_login1("Suspend", "systemctl suspend");
}

// ------------------------------------------------------------ sleep watch

/// Hears logind's `PrepareForSleep` and holds a "sleep" *delay* inhibitor
/// in between, so the shell gets a moment to put the lock screen up
/// before the system actually suspends - otherwise whatever was on screen
/// shows for a frame or two on resume before the lock covers it.
///
/// The inhibitor is released (`release_inhibitor()`) once the caller has
/// drawn what it needs to - logind waits at most InhibitDelayMaxSec (5 s
/// by default) regardless - and taken again on resume, ready for the next
/// suspend.
pub struct SleepWatcher {
    connection: gio::DBusConnection,
    inhibitor: std::cell::RefCell<Option<std::os::fd::OwnedFd>>,
    _subscription: std::cell::RefCell<Option<gio::SignalSubscription>>,
}

impl SleepWatcher {
    /// `on_sleep(true)` just before suspend, `on_sleep(false)` on resume.
    /// `None` without a system bus.
    pub fn new(on_sleep: impl Fn(bool) + 'static) -> Option<std::rc::Rc<Self>> {
        let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
            .inspect_err(|error| tracing::warn!(%error, "cannot reach the system bus to watch for sleep"))
            .ok()?;
        let watcher = std::rc::Rc::new(Self {
            connection: connection.clone(),
            inhibitor: std::cell::RefCell::new(None),
            _subscription: std::cell::RefCell::new(None),
        });
        watcher.take_inhibitor();

        let weak = std::rc::Rc::downgrade(&watcher);
        let subscription = connection.subscribe_to_signal(
            Some("org.freedesktop.login1"),
            Some("org.freedesktop.login1.Manager"),
            Some("PrepareForSleep"),
            Some("/org/freedesktop/login1"),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let Some((going_down,)) = signal.parameters.get::<(bool,)>() else { return };
                tracing::info!(going_down, "logind PrepareForSleep");
                if !going_down {
                    if let Some(watcher) = weak.upgrade() {
                        watcher.take_inhibitor();
                    }
                }
                on_sleep(going_down);
            },
        );
        *watcher._subscription.borrow_mut() = Some(subscription);
        Some(watcher)
    }

    fn take_inhibitor(&self) {
        if self.inhibitor.borrow().is_some() {
            return;
        }
        let fd = inhibit(&self.connection, "sleep", "Lock the screen before sleeping", "delay");
        *self.inhibitor.borrow_mut() = fd;
    }

    /// Lets a pending suspend go ahead.
    pub fn release_inhibitor(&self) {
        self.inhibitor.borrow_mut().take();
    }
}

/// logind `Inhibit()`; the lock lasts as long as the returned fd is open.
fn inhibit(connection: &gio::DBusConnection, what: &str, why: &str, mode: &str) -> Option<std::os::fd::OwnedFd> {
    let args = glib::Variant::from((what, "gamepad-shell", why, mode));
    let (reply, fd_list) = connection
        .call_with_unix_fd_list_sync(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "Inhibit",
            Some(&args),
            Some(glib::VariantTy::new("(h)").expect("valid type")),
            gio::DBusCallFlags::NONE,
            -1,
            gio::UnixFDList::NONE,
            gio::Cancellable::NONE,
        )
        .inspect_err(|error| tracing::warn!(%error, what, mode, "logind Inhibit failed"))
        .ok()?;
    let (handle,) = reply.get::<(glib::variant::Handle,)>()?;
    let idx: i32 = handle.into();
    fd_list?.get(idx).inspect_err(|error| tracing::warn!(%error, "no fd in the logind Inhibit reply")).ok()
}
