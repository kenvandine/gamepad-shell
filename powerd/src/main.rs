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

    // Automatic MSI Claw mode-fixup, restored - see msi_claw.rs's own
    // top-level doc comment for the full history: two earlier live
    // incidents (unconditional, then cold-boot-gated) made input worse,
    // not better, which turned out to be a real bug in the command this
    // was sending (a short, unpadded report against a field the
    // device's own HID descriptor declares as 64 bytes - see
    // switch_to_desktop_mode_report()), not a fundamental problem with
    // resending live. Confirmed live with the corrected report: a
    // resend while the compositor already had the controller's evdev
    // nodes grabbed (the exact scenario that broke things before) left
    // input working, no reboot needed. Unconditional again, no uptime
    // gate - that gate was compensating for the report-size bug, not a
    // separate real constraint, so it added complexity without an
    // ongoing reason to keep it now that the actual cause is fixed.
    gamepad_powerd::msi_claw::send_switch_to_desktop_mode();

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
