// Gamepad Shell - manual MSI Claw controller-mode reset (SSH/CLI tool)
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! `gamepad-shell.msi-mode-reset` - a plain command-line equivalent of
//! `gamepad-powerd`'s `FixControllerMode` D-Bus method (see `api.rs`),
//! for when the controller is dead enough that the shell's own
//! L1+L2+R1+R2 chord (`shell/src/main.rs`'s
//! `track_controller_fix_chord()`) cannot be reached either - see
//! DPAD_DEBUG_NOTES.md's chord-trigger entry for the live incident that
//! showed even that chord's own fallback path (shoulder buttons through
//! a separate evdev interface, assumed independent of whatever HID
//! interface handles the dpad) is not always enough: that session found
//! the controller could stop sending *any* HID input at all, on every
//! interface at once, at which point the only way back in is over SSH,
//! running this directly as root.
//!
//! Deliberately does **not** reboot on its own, unlike `FixControllerMode`
//! - this is run by a person already at an SSH prompt who can see the
//! outcome for themselves and decide whether/when to `sudo reboot`,
//! unlike the chord's own case (someone stuck holding a controller with
//! no other feedback channel, for whom "maybe it worked, who knows" is
//! not an acceptable outcome to leave them in).
//!
//! Needs root for `/dev/hidraw*` access (root:root 0600, no
//! uaccess-style udev rule - see `msi_claw.rs`'s own doc comment) - run
//! via `sudo snap run gamepad-shell.msi-mode-reset` or the equivalent
//! `/snap/bin/gamepad-shell.msi-mode-reset` alias.

fn main() {
    // Plain stderr, not init_logging()'s journald-or-fmt fallback in
    // main.rs - this always runs interactively at an SSH prompt, never
    // under systemd, so there is no journal to prefer over the terminal
    // that is already right there.
    tracing_subscriber::fmt::init();

    let found = gamepad_powerd::msi_claw::send_switch_to_desktop_mode();
    if found {
        println!("Sent the switch-to-Desktop-Mode command to the MSI Claw's hidraw node(s) - see the log lines above for which one(s) accepted it.");
        println!("A reboot is very likely still needed for this to actually take effect - see DPAD_DEBUG_NOTES.md's chord-trigger entry.");
    } else {
        eprintln!("No MSI Claw hidraw node was found on this device - wrong hardware, or the controller is not enumerating at all right now.");
        std::process::exit(1);
    }
}
