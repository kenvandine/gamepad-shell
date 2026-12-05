// Gamepad Shell - system helper daemon (TDP/power-limit control,
// GPU clock scaling, MSI Claw controller-mode fixup)
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! `gamepadd` - hosts the privileged `com.ubuntu.Gamepad.Daemon1` D-Bus
//! API, so the sysfs/MSR/hidraw-level hardware access this needs stays
//! out of gamepad-shell's own process (which also renders whatever a
//! running game draws) - same privilege-separation reasoning
//! `gamepad-btinputd` already established for Bluetooth. Named
//! `gamepadd` rather than the earlier `gamepad-powerd` because TDP/GPU
//! is no longer its only job - `msi_claw.rs`'s controller-mode fixup
//! lives here purely because it also needs root (hidraw nodes are
//! root:root 0600, same reason RAPL/MSR access needs root), not because
//! it has anything to do with power. See `backend.rs` for the Intel
//! RAPL / AMD ryzenadj split the TDP half hides behind one vendor-
//! agnostic API, and that module's own doc comment (plus `ryzenadj.rs`'s)
//! for which half of that has actually been confirmed on real hardware
//! and which has not.

mod api;
mod backend;
mod battery;
mod gpu;
mod hardware;
mod lenovo_wmi;
mod locale;
mod platform_profile;
mod rapl;
mod ryzenadj;
mod snapd_client;

// msi_claw is a lib.rs module now (gamepadd::msi_claw), not a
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

fn reset_pin(profile: Option<&str>) -> i32 {
    let profile = profile.unwrap_or(gamepadd::pins::OWNER_PROFILE);
    if !gamepadd::pins::is_valid_profile(profile) {
        eprintln!("Not a profile id: {profile:?}");
        return 2;
    }
    let store = gamepadd::pins::PinStore::system();
    match store.remove(profile) {
        Ok(()) => {
            println!("PIN for profile {profile:?} removed ({}).", store.dir().display());
            0
        }
        Err(error) => {
            eprintln!("Could not remove the PIN for profile {profile:?} ({}): {error}", store.dir().display());
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                eprintln!("Run this with sudo.");
            }
            1
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Forgotten-PIN recovery (docs/device-pin.md): `sudo gamepad-shell.
    // reset-pin [profile]` under the snap, `sudo /usr/libexec/gamepadd
    // --reset-pin [profile]` otherwise. Root only, since the PINs are.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--reset-pin") {
        std::process::exit(reset_pin(args.get(1).map(String::as_str)));
    }

    init_logging();
    tracing::info!("gamepadd starting");

    // No automatic MSI Claw mode-fixup call here - see msi_claw.rs's own
    // top-level doc comment for the full back-and-forth. Briefly
    // restored after the 64-byte report-size fix looked like it had
    // solved the underlying problem (confirmed live: a resend survived
    // the exact live, already-in-use scenario that broke things twice
    // before) - reverted again after a *third* live incident, a plain
    // reboot leaving the controller dead, recovered only by running
    // gamepad-shell.msi-mode-reset by hand. Whatever is actually going
    // on here, the report-size fix was not the whole story, and
    // automatic-on-every-startup has now failed three separate ways.
    // send_switch_to_xinput_mode() stays reachable through api.rs's
    // FixControllerMode (the shell's chord) and gamepad-shell.
    // msi-mode-reset - manual, on-demand only, until this is understood
    // better than "sometimes works."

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
