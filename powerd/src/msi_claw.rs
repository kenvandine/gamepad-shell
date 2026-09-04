// Gamepad Shell - MSI Claw controller mode fixup
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Forces the MSI Claw's built-in controller back into "Desktop Mode"
//! at startup - see DPAD_DEBUG_NOTES.md in the source tree root for the
//! debugging history this is fixing: gamepad-shell's own MsiClaw-
//! specific input handling was written and confirmed against the
//! controller running in that mode, and this unit has been observed
//! drifting into another mode occasionally, previously only recoverable
//! by hand (writing the same vendor HID command this module sends,
//! straight to the matching hidraw node).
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

/// MSI Claw vendor "switch controller mode" feature report - byte-for-
/// byte the protocol the in-progress `hid-msi-claw` kernel driver
/// (github.com/SteamFork/hid-msi-claw, referenced in DPAD_DEBUG_NOTES.md)
/// uses: report ID `0x0F`, a fixed `00 00 3c` header, command byte
/// `0x24` (that driver's `MSI_CLAW_COMMAND_TYPE_SWITCH_MODE`), then the
/// target mode (`0x04` = that driver's `MSI_CLAW_GAMEPAD_MODE_DESKTOP`)
/// and the "mkeys function" byte (`0x00` = its `MSI_CLAW_MKEY_FUNCTION_MACRO`
/// default). Report ID and command byte match what was already
/// confirmed live against this exact hardware in an earlier debugging
/// session (see DPAD_DEBUG_NOTES.md) - only the target mode/mkeys bytes
/// are new here.
const SWITCH_TO_DESKTOP_MODE: [u8; 8] = [0x0f, 0x00, 0x00, 0x3c, 0x24, 0x04, 0x00, 0x00];

/// Reads `/sys/class/dmi/id/sys_vendor` and `/sys/class/dmi/id/product_name`
/// to check whether this machine is an MSI Claw - same match rule as
/// `shell/src/handheld.rs`'s `detect_from_strings()`.
fn running_on_msi_claw() -> bool {
    let read = |leaf: &str| std::fs::read_to_string(format!("/sys/class/dmi/id/{leaf}")).unwrap_or_default();
    let vendor = read("sys_vendor").to_ascii_lowercase();
    let product = read("product_name").to_ascii_lowercase();
    (vendor.contains("micro-star") || vendor.contains("msi")) && product.trim().starts_with("claw")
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

/// Writes the switch-to-Desktop-Mode command to every hidraw node the
/// MSI Claw's built-in controller exposes, if this machine is one.
/// Idempotent and safe to call unconditionally on every startup: a
/// harmless no-op resend on the common case (this unit has been
/// observed coming up in Desktop Mode on every normal cold boot), and
/// the actual fix on the rare one where it has drifted into another
/// mode. A hidraw node that does not accept this report (e.g. a
/// different HID interface of the same composite USB device) just
/// fails the write harmlessly; every attempt is logged, never treated
/// as fatal.
pub fn ensure_desktop_mode() {
    if !running_on_msi_claw() {
        // Confirmed live this early return can also fire on real MSI
        // Claw hardware, not just other machines: running_on_msi_claw()
        // silently reads as "" on an AppArmor DENIED (unwrap_or_default()
        // in the read closure), which is indistinguishable from an
        // actually-non-Claw machine without this line - the whole rest
        // of this function's fixup was skipped with zero log output for
        // that reason on a real device (powerd's own plugs: list in
        // snap/snapcraft.yaml was missing hardware-observe, needed to
        // read /sys/devices/virtual/dmi/id/*). debug, not warn: this is
        // the expected, silent path on every non-Claw machine.
        tracing::debug!("not running on an MSI Claw (DMI vendor/product mismatch, or DMI read denied); skipping mode check");
        return;
    }

    let Ok(entries) = std::fs::read_dir(HIDRAW_CLASS_DIR) else {
        tracing::warn!(dir = HIDRAW_CLASS_DIR, "cannot list hidraw devices; skipping MSI Claw mode check");
        return;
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
            Ok(mut node) => match node.write_all(&SWITCH_TO_DESKTOP_MODE) {
                Ok(()) => tracing::info!(path = %node_path.display(), "sent MSI Claw switch-to-Desktop-Mode command"),
                Err(error) => tracing::warn!(path = %node_path.display(), %error, "MSI Claw hidraw node did not accept switch-mode command"),
            },
            Err(error) => tracing::warn!(path = %node_path.display(), %error, "cannot open MSI Claw hidraw node"),
        }
    }

    if !matched_any {
        tracing::warn!("MSI Claw detected via DMI but no matching hidraw node was found");
    }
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
}
