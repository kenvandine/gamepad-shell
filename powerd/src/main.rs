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
mod rapl;
mod ryzenadj;

// msi_claw is a lib.rs module now (gamepad_powerd::msi_claw), not a
// private mod here - see lib.rs's own doc comment for why: src/bin/
// msi-mode-reset.rs needs to reuse it too, and a plain `mod` in this
// binary's own crate root is invisible to a separate binary crate.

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

    // No automatic MSI Claw mode-fixup call here any more - see
    // msi_claw.rs's own top-level doc comment for why: two separate live
    // incidents of an automatic resend (unconditional, then cold-boot-
    // gated) making dpad/stick-as-pointer input worse, not better.
    // send_switch_to_desktop_mode() is only ever called from api.rs's
    // FixControllerMode method now, itself only reachable via the
    // shell's own deliberate hold-chord.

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
