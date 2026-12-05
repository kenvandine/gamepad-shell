// Gamepad Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeps the radio powered on and, critically, *connectable* - see the
//! module doc in `main.rs` for the root cause this exists to fix: after a
//! plain `Powered = true`, BlueZ's mgmt `connectable` setting stays off,
//! so the kernel never even acknowledges an already-bonded controller's
//! own incoming page. Confirmed on real hardware: a paired controller
//! that never reconnected on wake after a reboot, no matter how long it
//! kept trying, with zero HCI events logged host-side the whole time.
//!
//! `Powered` is bootstrapped once per adapter appearance (on for a console,
//! off for a handheld - see `formfactor`), same one-shot
//! semantics as the shell's old `ensure_adapter_ready()` - so a user
//! manually turning Bluetooth off from Settings still sticks for the rest
//! of that boot (and, on a handheld, across boots - see `state`). `Connectable` is enforced reactively instead: whenever
//! `Powered` is observed true, for any reason (this bootstrap, a manual
//! Settings toggle, or `bluetoothd` resetting it on its own), make sure
//! `Connectable` is also true. That one rule covers boot, manual toggles,
//! and a bare `bluetoothd` restart without special-casing each.

use tokio_stream::StreamExt;

use crate::bluez::{self, Adapter1Proxy};
use crate::formfactor::FormFactor;
use crate::state;

const PERSIST_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

async fn ensure_connectable(adapter: &Adapter1Proxy<'_>) {
    match adapter.connectable().await {
        Ok(true) => {}
        Ok(false) => match adapter.set_connectable(true).await {
            Ok(()) => tracing::info!("adapter set connectable"),
            Err(error) => tracing::warn!(%error, "failed to set Adapter1.Connectable"),
        },
        Err(error) => tracing::warn!(%error, "failed to read Adapter1.Connectable"),
    }
}

/// Runs until `org.bluez` drops off the bus (`bluetoothd` restarting), so
/// the caller knows to wait and call this again.
async fn watch_generation(conn: &zbus::Connection, form_factor: FormFactor) -> zbus::Result<()> {
    let manager = bluez::object_manager(conn).await?;
    let mut powered_once = false;

    loop {
        let Some(path) = bluez::find_adapter(&manager).await? else {
            // No adapter yet (e.g. USB dongle not plugged in) - wait for
            // one to show up rather than spinning.
            let mut added = manager.receive_interfaces_added().await?;
            while let Some(signal) = added.next().await {
                let args = signal.args()?;
                if args.interfaces_and_properties.contains_key("org.bluez.Adapter1") {
                    break;
                }
            }
            continue;
        };

        let adapter = Adapter1Proxy::builder(conn)
            .path(path.clone())?
            .build()
            .await?;

        if !powered_once {
            powered_once = true;
            let on = if form_factor.bluetooth_default_on() {
                true
            } else {
                // A handheld stays off unless the user turned it on before.
                state::load_powered().unwrap_or(false)
            };
            match adapter.set_powered(on).await {
                Ok(()) => tracing::info!(adapter = %path, on, "adapter default power state applied"),
                Err(error) => tracing::warn!(%error, on, "failed to apply default adapter power state"),
            }
        }

        // Covers the case where Powered is already true by the time we get
        // here (e.g. this daemon restarted mid-session, or the bootstrap
        // above raced bluetoothd already having it on).
        if adapter.powered().await.unwrap_or(false) {
            ensure_connectable(&adapter).await;
        }

        let mut changes = adapter.receive_powered_changed().await;
        // Remember a handheld's setting, but only once it has held for a
        // moment: bluetoothd powers the adapter off while the system shuts
        // down, which must not be mistaken for the user turning it off.
        let mut pending: Option<bool> = None;
        loop {
            tokio::select! {
                change = changes.next() => {
                    let Some(change) = change else { break };
                    if let Ok(value) = change.get().await {
                        if value {
                            ensure_connectable(&adapter).await;
                        }
                        if !form_factor.bluetooth_default_on() {
                            pending = Some(value);
                        }
                    }
                }
                _ = tokio::time::sleep(PERSIST_DELAY), if pending.is_some() => {
                    if let Some(value) = pending.take() {
                        state::save_powered(value);
                    }
                }
            }
        }

        // The property stream above only ends if the adapter object itself
        // goes away (e.g. a USB dongle unplugged) - loop back to wait for
        // it (or a replacement) to reappear.
        tracing::warn!(adapter = %path, "adapter disappeared, waiting for it to come back");
    }
}

pub async fn run(conn: zbus::Connection, form_factor: FormFactor) {
    loop {
        if let Err(error) = bluez::wait_for_bluez(&conn).await {
            tracing::warn!(%error, "lost track of org.bluez, retrying");
            continue;
        }

        if let Err(error) = watch_generation(&conn, form_factor).await {
            tracing::warn!(%error, "adapter watch failed, will re-arm once org.bluez is back");
        }
    }
}
