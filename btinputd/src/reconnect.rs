// Gamepad Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Bounded, backed-off host-initiated reconnect nudge for already-bonded
//! devices - required, not just defense in depth, for controllers (a Sony
//! DualShock 4, confirmed on real hardware) that never page the host on
//! their own at all, `Connectable` notwithstanding. The `Connectable` fix
//! in `adapter.rs` is a prerequisite - it is what lets the kernel even
//! acknowledge an incoming page - but for a controller that never sends
//! one, something still has to call `Connect()`.
//!
//! This is deliberately *not* the tight polling loop an earlier version of
//! the shell's own code did, which caused HCI page timeouts on real
//! hardware. The actual failure mode observed here was subtly different
//! from what that history suggested: it was never a genuine collision with
//! the *device's* own paging (this device doesn't page at all) - it was
//! this module's own successive `Connect()` calls overlapping each other
//! while `bluetoothd` was still internally finishing a previous attempt's
//! HID profile negotiation in the background (`bluetoothd` logged
//! "Operation already in progress" from exactly that). The fix is the same
//! shape regardless of which side the overlap is with: back off (8s, 20s,
//! 45s, 90s) and hard-stop after 4 attempts per disconnect cycle rather
//! than retrying indefinitely - see `watch_device`'s `nudge_exhausted`
//! handling, which is what actually enforces the cap (an earlier version
//! of this file computed the backoff correctly but re-entered a fresh
//! 4-attempt cycle forever, which is not bounded in practice).

use std::collections::HashMap;
use std::time::Duration;

use tokio_stream::StreamExt;
use zbus::zvariant::OwnedObjectPath;

use crate::bluez::{self, Adapter1Proxy, Device1Proxy};

const ATTEMPT_DELAYS_SECS: [u64; 4] = [8, 20, 45, 90];

async fn wait_for_property(stream: &mut (impl tokio_stream::Stream<Item = impl HasBoolValue> + Unpin), want: bool) -> bool {
    while let Some(change) = stream.next().await {
        if change.value().await == Some(want) {
            return true;
        }
    }
    false
}

/// Small seam so `wait_for_property` can work for both `Paired` and
/// `Connected` property-change streams without duplicating the loop.
trait HasBoolValue {
    async fn value(&self) -> Option<bool>;
}

impl HasBoolValue for zbus::proxy::PropertyChanged<'_, bool> {
    async fn value(&self) -> Option<bool> {
        self.get().await.ok()
    }
}

/// Runs the bounded nudge sequence for one already-paired, disconnected
/// device. Returns `true` if it connected (passively or via a nudge),
/// `false` if the attempt budget was exhausted without success - the
/// caller must NOT simply call this again immediately in that case (see
/// `watch_device`'s `nudge_exhausted` handling below), or the "bounded"
/// budget becomes unbounded in practice, repeatedly colliding with the
/// device's own paging exactly like the regression this was designed to
/// avoid. (Confirmed on real hardware: without that guard, bluetoothd
/// logged repeated `profiles/input/device.c:control_connect_cb() ...
/// Host is down` - the same collision, just delayed by the backoff
/// instead of prevented.)
async fn nudge_until_connected_or_exhausted(
    device: &Device1Proxy<'_>,
    path: &OwnedObjectPath,
    connected_changes: &mut zbus::proxy::PropertyStream<'_, bool>,
) -> bool {
    for &delay in ATTEMPT_DELAYS_SECS.iter() {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            reconnected = wait_for_property(connected_changes, true) => {
                if reconnected {
                    tracing::debug!(device = %path, "reconnected on its own, no nudge needed");
                    return true;
                }
            }
        }

        if device.connected().await.unwrap_or(false) {
            return true;
        }

        tracing::info!(device = %path, "nudging reconnect with a host-initiated Connect()");
        if let Err(error) = device.connect().await {
            tracing::debug!(device = %path, %error, "nudge Connect() failed (often harmless)");
        }

        if device.connected().await.unwrap_or(false) {
            return true;
        }
    }

    tracing::debug!(device = %path, "gave up nudging after the attempt budget; still watching passively");
    false
}

async fn watch_device(conn: zbus::Connection, path: OwnedObjectPath) -> zbus::Result<()> {
    let device = Device1Proxy::builder(&conn).path(path.clone())?.build().await?;
    let mut paired_changes = device.receive_paired_changed().await;
    let mut connected_changes = device.receive_connected_changed().await;
    let mut nudge_exhausted = false;

    loop {
        if !device.paired().await.unwrap_or(false) {
            nudge_exhausted = false; // fresh budget if/when it gets paired again
            if !wait_for_property(&mut paired_changes, true).await {
                return Ok(()); // device removed/forgotten
            }
            continue;
        }

        if device.connected().await.unwrap_or(false) {
            nudge_exhausted = false; // fresh budget next time it drops
            if !wait_for_property(&mut connected_changes, false).await {
                return Ok(());
            }
            continue;
        }

        if nudge_exhausted {
            // Budget already spent for this disconnect - stop calling
            // Connect() and just wait passively for it to reconnect on its
            // own rather than continuing to fight the device's own paging.
            if !wait_for_property(&mut connected_changes, true).await {
                return Ok(());
            }
            nudge_exhausted = false;
            continue;
        }

        let connected = nudge_until_connected_or_exhausted(&device, &path, &mut connected_changes).await;
        nudge_exhausted = !connected;
    }
}

async fn watch_generation(conn: &zbus::Connection) -> zbus::Result<()> {
    let manager = bluez::object_manager(conn).await?;
    let mut tasks: HashMap<OwnedObjectPath, tokio::task::JoinHandle<()>> = HashMap::new();

    let spawn = |tasks: &mut HashMap<OwnedObjectPath, tokio::task::JoinHandle<()>>,
                 path: OwnedObjectPath| {
        if tasks.contains_key(&path) {
            return;
        }
        let conn = conn.clone();
        let task_path = path.clone();
        let handle = tokio::spawn(async move {
            if let Err(error) = watch_device(conn, task_path.clone()).await {
                tracing::debug!(device = %task_path, %error, "device reconnect watch ended");
            }
        });
        tasks.insert(path, handle);
    };

    for (path, ifaces) in manager.get_managed_objects().await? {
        if ifaces.contains_key("org.bluez.Device1") {
            spawn(&mut tasks, path);
        }
    }

    let mut added = manager.receive_interfaces_added().await?;
    let mut removed = manager.receive_interfaces_removed().await?;

    // The attempt budget can be spent while the radio is off (a handheld
    // defaults to off), so powering it on starts every device's budget over.
    let adapter = match bluez::find_adapter(&manager).await? {
        Some(path) => Some(Adapter1Proxy::builder(conn).path(path)?.build().await?),
        None => None,
    };
    let mut powered_changes = match &adapter {
        Some(adapter) => Some(adapter.receive_powered_changed().await),
        None => None,
    };

    loop {
        tokio::select! {
            change = async {
                match powered_changes.as_mut() {
                    Some(stream) => stream.next().await,
                    None => std::future::pending().await,
                }
            } => {
                let Some(change) = change else { powered_changes = None; continue };
                if change.get().await.unwrap_or(false) {
                    for (_, handle) in tasks.drain() {
                        handle.abort();
                    }
                    for (path, ifaces) in manager.get_managed_objects().await? {
                        if ifaces.contains_key("org.bluez.Device1") {
                            spawn(&mut tasks, path);
                        }
                    }
                }
            }
            signal = added.next() => {
                let Some(signal) = signal else { break };
                let args = signal.args()?;
                if args.interfaces_and_properties().contains_key("org.bluez.Device1") {
                    spawn(&mut tasks, args.object_path().to_owned().into());
                }
            }
            signal = removed.next() => {
                let Some(signal) = signal else { break };
                let args = signal.args()?;
                if args.interfaces().iter().any(|i| *i == "org.bluez.Device1") {
                    if let Some(handle) = tasks.remove(&OwnedObjectPath::from(args.object_path().to_owned())) {
                        handle.abort();
                    }
                }
            }
        }
    }

    for (_, handle) in tasks.drain() {
        handle.abort();
    }

    Ok(())
}

pub async fn run(conn: zbus::Connection) {
    loop {
        if let Err(error) = bluez::wait_for_bluez(&conn).await {
            tracing::warn!(%error, "lost track of org.bluez, retrying");
            continue;
        }

        if let Err(error) = watch_generation(&conn).await {
            tracing::warn!(%error, "reconnect watch failed, will re-arm once org.bluez is back");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ATTEMPT_DELAYS_SECS;

    /// Pins the bounded-backoff cadence this module's own doc comment
    /// describes: four attempts, strictly increasing, capped rather than
    /// retried indefinitely - the exact shape of the regression this was
    /// written to fix (see the module doc comment for the "Operation
    /// already in progress" history).
    #[test]
    fn four_attempts_strictly_increasing() {
        assert_eq!(ATTEMPT_DELAYS_SECS.len(), 4);
        assert_eq!(ATTEMPT_DELAYS_SECS, [8, 20, 45, 90]);

        for pair in ATTEMPT_DELAYS_SECS.windows(2) {
            assert!(pair[0] < pair[1], "backoff delays must strictly increase");
        }
    }
}
