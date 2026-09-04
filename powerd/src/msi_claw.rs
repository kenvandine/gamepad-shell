// Gamepad Shell - MSI Claw controller mode fixup
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Forces the MSI Claw's built-in controller back into "Desktop Mode" -
//! see DPAD_DEBUG_NOTES.md in the source tree root for the debugging
//! history this exists to fix: gamepad-shell's own MsiClaw-specific
//! input handling was written and confirmed against the controller
//! running in that mode, and this unit has been observed drifting into
//! another mode occasionally, previously only recoverable by hand
//! (writing the same vendor HID command this module sends, straight to
//! the matching hidraw node).
//!
//! **Not called automatically anywhere in this crate**, after three
//! separate live incidents across as many different automation
//! strategies - read this before adding a fourth. In order:
//! 1. Unconditional at every `gamepad-powerd` startup - broke input
//!    when a `snap refresh` restarted this daemon while the compositor
//!    already had the controller's evdev nodes grabbed.
//! 2. Only on what looked like a genuine cold boot (a `/proc/uptime`
//!    guard) - broke input even on a clean cold boot with nothing
//!    racing it.
//! 3. Not automatic at all - reachable only through `api.rs`'s
//!    `FixControllerMode` (the shell's L1+L2+R1+R2 chord) and
//!    `gamepad-shell.msi-mode-reset`. Investigating incident 2 found a
//!    real bug - `switch_to_desktop_mode_report()` was sending a short,
//!    unpadded write against a field this device's own HID descriptor
//!    declares as 64 bytes (see that function's own doc comment) - and
//!    a live test with the fix survived incident 1's exact scenario
//!    (resend while the compositor already held the device). On that
//!    strength, tried unconditional-at-startup again - and hit a
//!    *third* live incident, a plain reboot leaving the controller dead
//!    with no snap refresh, no live resend, nothing racing it. Reverted
//!    to manual-only again, here, for good this time unless someone has
//!    real evidence the underlying cause (still not understood - the
//!    report-size fix stays, since it demonstrably helped incident 1's
//!    scenario, but it was not the whole story) is actually fixed.
//!
//! See DPAD_DEBUG_NOTES.md's chord-trigger entry and the two after it
//! for the full history of all three incidents.
//!
//! **Still not called automatically at process startup** - that specific
//! shape (resend once when `gamepad-powerd` starts) is what failed all
//! three times above and stays retired. A fourth, structurally different
//! caller was added later, though: `api.rs`'s `fix_controller_mode_live()`,
//! triggered by `gamepad-shell`'s own continuous evdev-based drift
//! detector (`shell/src/gamepad.rs`'s `record_msi_claw_drift_signal()`)
//! rather than by anything happening at daemon startup - see
//! DPAD_DEBUG_NOTES.md's continuous-drift-detection entry for the full
//! reasoning on why that shape was judged safe to try where the startup
//! shape was not (it reproduces the one scenario tonight's testing did
//! confirm safe: a live resend, mid-session, no reboot), and its own
//! rate limits/attempt cap for why it still can't turn into a fourth
//! unbounded-resend incident even if the detector's signal turns out to
//! be noisier than hoped.
//!
//! `send_switch_to_desktop_mode()` is reachable through `api.rs`'s
//! `FixControllerMode` D-Bus method (the shell's chord, always reboots),
//! `fix_controller_mode_live()` (the drift detector, never reboots), and
//! directly via `gamepad-shell.msi-mode-reset` (see that binary's own
//! doc comment) - the first and third are manual, on-demand, run by a
//! person who can see whether it actually helped; the second is the one
//! exception, rate-limited and capped specifically because nobody is
//! watching it fire.
//!
//! Lives here rather than in gamepad-shell itself because `/dev/hidraw*`
//! nodes are root:root 0600 by default, with no udev rule granting the
//! logged-in session user access the way there is for joystick-class
//! `/dev/input/event*` nodes (`ID_INPUT_JOYSTICK` -> `uaccess`, see
//! `70-uaccess.rules`) - gamepad-shell's own app runs as that session
//! user (`daemon-scope: user`), not root, so it would hit `EACCES`
//! regardless of snap interface/AppArmor grants. `gamepad-powerd`
//! already runs as real root for RAPL/MSR access (see this crate's own
//! top-level doc comment), so it has no such dependency.

use std::io::Write;
use std::path::Path;

/// MSI Claw built-in gamepad's USB vendor/product IDs - same values
/// gamepad-shell's own `shell/src/gamepad.rs` uses for evdev matching
/// (`VENDOR_MSI`/`PRODUCT_MSI_CLAW_A`/`PRODUCT_MSI_CLAW_B`). Duplicated
/// rather than shared: this crate is built standalone (not a member of
/// the shell's cargo workspace - see this repo's top-level Cargo.toml),
/// and it is only these three constants, not worth restructuring the
/// workspace over.
const VENDOR_MSI: u16 = 0x0db0;
const PRODUCT_MSI_CLAW_A: u16 = 0x1901;
const PRODUCT_MSI_CLAW_B: u16 = 0x1902;

/// Where the kernel exposes one character device + sysfs directory per
/// HID interface (`hidraw0`, `hidraw1`, ...), each carrying a
/// `device/uevent` file with a `HID_ID=<bus>:<vendor>:<product>` line
/// (all three fields 8 hex digits, zero-padded) - confirmed against a
/// real machine's own hidraw nodes, e.g. `HID_ID=0003:0000046D:0000C349`
/// for a Logitech keyboard.
const HIDRAW_CLASS_DIR: &str = "/sys/class/hidraw";

/// MSI Claw vendor "switch controller mode" command - report ID `0x0F`,
/// a fixed `00 00 3c` header, command byte `0x24` ("switch mode"), then
/// the target mode (`0x04` = Desktop Mode) and a trailing "mkeys
/// function" byte (`0x00` = macro, the default). Cross-checked against
/// **two** independent sources, not just the one this project started
/// from: the in-progress `hid-msi-claw` kernel driver
/// (github.com/SteamFork/hid-msi-claw) and, more importantly, HHD -
/// Handheld Daemon (github.com/hhd-dev/hhd,
/// `src/hhd/device/claw/base.py`'s `CLAW_SET_DESKTOP`) - a real,
/// actively maintained project people run this exact command against in
/// production, unlike the kernel driver (which this module's own git
/// history already found has a real bug in its own read-mode path).
///
/// HHD's version of this command is 7 bytes, one shorter than what this
/// module sent before - see `HID_REPORT_SIZE`'s doc comment for why
/// that discrepancy (and the missing padding) turned out to matter.
const SWITCH_TO_DESKTOP_MODE_PREFIX: [u8; 7] = [0x0f, 0x00, 0x00, 0x3c, 0x24, 0x04, 0x00];

/// This device's own HID report descriptor (dumped live via
/// `HIDIOCGRDESC` - see DPAD_DEBUG_NOTES.md's chord-trigger entry)
/// declares report ID `0x0f` as a 63-byte Output report (`95 3f` Report
/// Count, `75 08` Report Size) - 64 bytes total with the leading report
/// ID byte. This module sent only `SWITCH_TO_DESKTOP_MODE_PREFIX`'s 7
/// (previously 8) bytes for the entire history of this file, a short
/// write against a report the device's own descriptor declares as 64
/// bytes - the same size HHD independently pads every one of its
/// commands to (`self.dev.write(cmd + bytes([0x00] * (64 - len(cmd))))`
/// in its own `ClawDInputHidraw.write()`). A short/malformed report is
/// a highly plausible explanation for everything this session's entries
/// above struggled with: the command consistently being "accepted" (no
/// I/O error - hidraw does not reject a short write outright) while
/// leaving the device needing a reboot to recover, sometimes not even
/// then. Not yet re-confirmed live against a real recurrence (see
/// DPAD_DEBUG_NOTES.md's newest entry) - if a future session finds this
/// *still* needs a reboot even at the correct size, the size was not
/// the whole story and this comment should be revisited.
const HID_REPORT_SIZE: usize = 64;

fn switch_to_desktop_mode_report() -> [u8; HID_REPORT_SIZE] {
    let mut report = [0u8; HID_REPORT_SIZE];
    report[..SWITCH_TO_DESKTOP_MODE_PREFIX.len()].copy_from_slice(&SWITCH_TO_DESKTOP_MODE_PREFIX);
    report
}

/// Parses a hidraw `device/uevent` file's `HID_ID=` line into
/// `(vendor, product)`. Returns `None` if the line is missing or
/// malformed.
fn hid_id_from_uevent(uevent: &str) -> Option<(u16, u16)> {
    let line = uevent.lines().find(|line| line.starts_with("HID_ID="))?;
    let mut fields = line.trim_start_matches("HID_ID=").split(':');
    fields.next()?; // bus type - not needed, every match below is USB anyway.
    let vendor = u16::from_str_radix(fields.next()?, 16).ok()?;
    let product = u16::from_str_radix(fields.next()?, 16).ok()?;
    Some((vendor, product))
}

/// Writes the switch-to-Desktop-Mode command to every hidraw node
/// exposing the MSI Claw's built-in controller's vendor/product IDs.
/// Returns whether any such node was found at all (not whether the
/// write itself succeeded on every one of them - a hidraw node that
/// does not accept this report, e.g. a different HID interface of the
/// same composite USB device, just fails the write harmlessly; every
/// attempt is logged either way). Two manual call sites, each with a
/// different idea of what to do with that return value: `api.rs`'s
/// `FixControllerMode` reboots unconditionally regardless of this
/// return value (see that method's own doc comment for why), and
/// `msi-mode-reset` just reports it to whoever is at the terminal to
/// decide for themselves. No automatic caller any more - see this
/// module's own top-level doc comment for the three separate live
/// incidents that led here.
///
/// No DMI vendor/model gate - the shell's own chord already knows this
/// is an MSI Claw (`PadKind::MsiClaw`-gated), and `msi-mode-reset` is
/// fine running unconditionally on any hardware since a person is
/// choosing to run it - the hidraw vendor/product match below is itself
/// already a strict enough gate that nothing on non-Claw hardware would
/// ever match it regardless.
pub fn send_switch_to_desktop_mode() -> bool {
    let Ok(entries) = std::fs::read_dir(HIDRAW_CLASS_DIR) else {
        tracing::warn!(dir = HIDRAW_CLASS_DIR, "cannot list hidraw devices; skipping MSI Claw mode fix");
        return false;
    };

    let mut matched_any = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Ok(uevent) = std::fs::read_to_string(entry.path().join("device/uevent")) else {
            continue;
        };
        let Some((vendor, product)) = hid_id_from_uevent(&uevent) else {
            continue;
        };
        if vendor != VENDOR_MSI || (product != PRODUCT_MSI_CLAW_A && product != PRODUCT_MSI_CLAW_B) {
            continue;
        }
        matched_any = true;

        let node_path = Path::new("/dev").join(&name);
        match std::fs::OpenOptions::new().write(true).open(&node_path) {
            Ok(mut node) => match node.write_all(&switch_to_desktop_mode_report()) {
                Ok(()) => tracing::info!(path = %node_path.display(), "sent MSI Claw switch-to-Desktop-Mode command"),
                Err(error) => tracing::warn!(path = %node_path.display(), %error, "MSI Claw hidraw node did not accept switch-mode command"),
            },
            Err(error) => tracing::warn!(path = %node_path.display(), %error, "cannot open MSI Claw hidraw node"),
        }
    }

    if !matched_any {
        tracing::warn!("FixControllerMode requested but no MSI Claw hidraw node was found");
    }

    matched_any
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_id_from_uevent_parses_msi_claw_a() {
        let uevent = "DRIVER=hid-generic\nHID_ID=0003:00000DB0:00001901\nHID_NAME=Xbox360 Controller for Windows\n";
        assert_eq!(hid_id_from_uevent(uevent), Some((VENDOR_MSI, PRODUCT_MSI_CLAW_A)));
    }

    #[test]
    fn hid_id_from_uevent_parses_msi_claw_b() {
        let uevent = "HID_ID=0003:00000DB0:00001902\n";
        assert_eq!(hid_id_from_uevent(uevent), Some((VENDOR_MSI, PRODUCT_MSI_CLAW_B)));
    }

    #[test]
    fn hid_id_from_uevent_parses_unrelated_device() {
        let uevent = "DRIVER=hid-generic\nHID_ID=0003:0000046D:0000C349\n";
        assert_eq!(hid_id_from_uevent(uevent), Some((0x046d, 0xc349)));
    }

    #[test]
    fn hid_id_from_uevent_missing_line_is_none() {
        assert_eq!(hid_id_from_uevent("DRIVER=hid-multitouch\n"), None);
    }

    #[test]
    fn hid_id_from_uevent_malformed_line_is_none() {
        assert_eq!(hid_id_from_uevent("HID_ID=not-a-real-id\n"), None);
    }

    #[test]
    fn switch_to_desktop_mode_report_is_64_bytes() {
        assert_eq!(switch_to_desktop_mode_report().len(), HID_REPORT_SIZE);
    }

    #[test]
    fn switch_to_desktop_mode_report_starts_with_hhd_prefix() {
        // Matches HHD's CLAW_SET_DESKTOP byte-for-byte - see
        // SWITCH_TO_DESKTOP_MODE_PREFIX's own doc comment.
        let report = switch_to_desktop_mode_report();
        assert_eq!(&report[..7], &[0x0f, 0x00, 0x00, 0x3c, 0x24, 0x04, 0x00]);
    }

    #[test]
    fn switch_to_desktop_mode_report_is_zero_padded() {
        let report = switch_to_desktop_mode_report();
        assert!(report[7..].iter().all(|&b| b == 0));
    }
}
