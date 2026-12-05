// Gamepad Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! gamepad-btinputd - keeps Bluetooth game controller reconnection
//! bulletproof, independent of whether the GTK shell is even running.
//!
//! This device is a gaming console whose only input, in the worst case, is
//! the Bluetooth controller itself, so this cannot be a shell-process
//! concern: it needs to work before, during, and after the shell's own
//! lifecycle. Three jobs, run concurrently for as long as the process is
//! alive:
//!
//!   - `adapter`: power the radio on (console form factor only, see
//!     `formfactor`; a handheld defaults to off) and make it connectable (necessary,
//!     but confirmed on real hardware NOT sufficient on its own: a Sony
//!     DualShock 4 does not page the host on wake at all - waking it with
//!     no host-side Connect() produces zero trace in bluetoothd's log,
//!     even with a healthy bond and Connectable already true).
//!   - `agent`: register as the system's Bluetooth pairing agent, so
//!     `Pair()` calls from the shell's Settings page have somewhere to go.
//!   - `reconnect`: the host-initiated `Connect()` this actually needs for
//!     a controller like that - bounded and backed off (see that module),
//!     specifically to avoid double-connecting the same device with
//!     overlapping calls (its own attempts colliding with each other
//!     produced "Operation already in progress" from bluetoothd during
//!     testing, which briefly looked like it was racing the device's own
//!     paging - it was not; the device does not page at all).
//!   - `api`: hosts the private `com.ubuntu.Gamepad.BtInput1` D-Bus API
//!     the shell's Settings > Bluetooth page uses instead of talking to
//!     `org.bluez` itself, so this daemon stays bluez's sole client. Also
//!     owns the hands-off auto-pair scan, for the same "must work even if
//!     the shell isn't running" reason the other three jobs live here.
//!
//! All four independently wait for `org.bluez` and re-arm themselves if
//! `bluetoothd` restarts, so a daemon restart is not required to recover.

mod adapter;
mod agent;
mod api;
mod bluez;
mod formfactor;
mod reconnect;
mod state;

fn init_logging() {
    use tracing_subscriber::prelude::*;

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    let registry = tracing_subscriber::registry().with(env_filter);

    match tracing_journald::layer() {
        Ok(journald) => registry.with(journald).init(),
        Err(_) => registry.with(tracing_subscriber::fmt::layer()).init(),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();
    tracing::info!("gamepad-btinputd starting");

    let conn = zbus::Connection::system().await?;

    let form_factor = formfactor::detect();
    tracing::info!(?form_factor, "detected form factor");

    let adapter_task = tokio::spawn(adapter::run(conn.clone(), form_factor));
    let agent_task = tokio::spawn(agent::run(conn.clone()));
    let reconnect_task = tokio::spawn(reconnect::run(conn.clone()));
    let api_task = tokio::spawn(api::run(conn.clone(), form_factor));

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    tokio::select! {
        _ = sigterm.recv() => {
            tracing::info!("received SIGTERM, shutting down");
        }
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("received Ctrl-C, shutting down");
        }
    }

    adapter_task.abort();
    agent_task.abort();
    reconnect_task.abort();
    api_task.abort();

    Ok(())
}
