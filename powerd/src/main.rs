// Gamepad Shell - TDP/power-limit control daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! gamepad-powerd - hosts the privileged `com.ubuntu.Gamepad.Power1`
//! D-Bus API for TDP control, so the sysfs/MSR-level hardware access
//! this needs stays out of gamepad-shell's own process (which also
//! renders whatever a running game draws) - same privilege-separation
//! reasoning `gamepad-btinputd` already established for Bluetooth. See
//! `backend.rs` for the Intel RAPL / AMD ryzenadj split this hides
//! behind one vendor-agnostic API, and that module's own doc comment
//! (plus `ryzenadj.rs`'s) for which half of this has actually been
//! confirmed on real hardware and which has not.

mod api;
mod backend;
mod gpu;
mod msi_claw;
mod rapl;
mod ryzenadj;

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
    tracing::info!("gamepad-powerd starting");

    // Blocking sysfs/hidraw I/O, done once before the async D-Bus API
    // starts - see msi_claw.rs's own doc comment for why this lives
    // here rather than in gamepad-shell itself.
    msi_claw::ensure_desktop_mode();

    let conn = zbus::Connection::system().await?;

    let api_task = tokio::spawn(api::run(conn.clone()));

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    tokio::select! {
        _ = sigterm.recv() => {
            tracing::info!("received SIGTERM, shutting down");
        }
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("received Ctrl-C, shutting down");
        }
    }

    api_task.abort();

    Ok(())
}
