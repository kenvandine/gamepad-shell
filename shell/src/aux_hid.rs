// Gamepad Shell - raw-HID auxiliary button channel
//
// Some controllers have buttons that never reach the kernel's generic
// joystick evdev interface at all - not misrouted, not a raw-code
// collision, just genuinely absent from that interface's report. The
// Legion Go S's Guide and Share buttons are the first confirmed case:
// exhaustive per-bit capture across every `/dev/input` node this
// hardware exposes showed nothing at all for them, but they *do* appear
// on a separate vendor-specific raw-HID channel (USB interface 6,
// usage page 0xffa0) - confirmed live by running hhd-dev/hhd's actual
// decode logic against the real hardware, not just reading its source.
//
// This module is a plain reader for that kind of channel: no
// `libhidapi` dependency needed (a raw `File::read()`/`write()` on the
// `/dev/hidraw*` node works fine, confirmed the same way) - just enough
// device enumeration (matching `AuxHidSpec`'s vendor/product/interface
// against `/sys/class/hidraw/*/device`) to find the right node, plus the
// same MSB-first bit-decode convention as hhd-dev/hhd's `get_button()`,
// documented on `AuxHidButton::bit_loc` in `device_profile.rs`.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use crate::device_profile::{AuxHidFrame, AuxHidSpec};
use crate::gamepad::GamepadEvent;

pub struct AuxHidState {
    path: PathBuf,
    file: File,
    spec: AuxHidSpec,
    /// Last-decoded value of each of `spec.buttons`, same order - used to
    /// only emit an event on change, same shape as the evdev path.
    prev: Vec<bool>,
}

impl AuxHidState {
    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }

    /// Reads one report and emits a `GamepadEvent::Button` for every
    /// decoded bit that changed since the last read. Returns `true` if
    /// the device appears to have been disconnected (caller should drop
    /// this state and let the next scan re-discover it, same as an
    /// evdev device's `fetch_events()` error).
    pub fn poll(&mut self, events: &Sender<GamepadEvent>) -> bool {
        let mut report = vec![0u8; self.spec.report_size];
        match self.file.read(&mut report) {
            Ok(0) => {
                tracing::info!(path = %self.path.display(), "auxiliary HID button channel disconnected");
                return true;
            }
            Ok(_) => {}
            Err(error) => {
                tracing::info!(path = %self.path.display(), %error, "auxiliary HID button channel disconnected");
                return true;
            }
        }

        for (i, button) in self.spec.buttons.iter().enumerate() {
            let value = match button.frame {
                Some(frame) => match decode_frame(&report, frame) {
                    Some(value) => value,
                    None => continue,
                },
                None => decode_bit(&report, button.bit_loc),
            };
            if self.prev[i] != value {
                self.prev[i] = value;
                let _ = events.send(GamepadEvent::Button { button: button.button, pressed: value });
            }
        }

        false
    }
}

/// hhd-dev/hhd's own MSB-first bit-offset convention (its `get_button()`,
/// confirmed against the real hardware this session): `bit_loc` counts
/// bits from the start of the report, most-significant-bit-of-each-byte
/// first, so it can be copied straight out of an hhd `const.py`'s
/// `BM(...)` calls with no conversion.
fn decode_bit(report: &[u8], bit_loc: u16) -> bool {
    let byte = (bit_loc / 8) as usize;
    let Some(&b) = report.get(byte) else { return false };
    let bit = 7 - (bit_loc % 8);
    b & (1 << bit) != 0
}

/// `Some(pressed)` when `report` is this button's own frame (state byte
/// 1 = press, 2 = release), `None` for other buttons' frames and anything
/// else on the channel so they don't disturb this button's state.
fn decode_frame(report: &[u8], frame: AuxHidFrame) -> Option<bool> {
    if *report.get(frame.id_byte as usize)? != frame.id {
        return None;
    }
    match *report.get(frame.state_byte as usize)? {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Finds the `/dev/hidraw*` node matching `spec`'s vendor/product/
/// interface, by reading every hidraw device's own
/// `device/uevent` (for `HID_ID=bus:vendor:product`) and its resolved
/// sysfs path (for the USB interface number, embedded as the
/// `<bus>-<port>:<config>.<interface>` path component every USB HID
/// device has above its own instance directory).
fn find_hidraw_node(spec: &AuxHidSpec) -> Option<PathBuf> {
    let entries = std::fs::read_dir("/sys/class/hidraw").ok()?;
    for entry in entries.flatten() {
        let device_dir = entry.path().join("device");
        let Ok(uevent) = std::fs::read_to_string(device_dir.join("uevent")) else { continue };
        let Some(hid_id) = uevent.lines().find_map(|line| line.strip_prefix("HID_ID=")) else { continue };
        let mut parts = hid_id.split(':');
        let (Some(_bus), Some(vendor_hex), Some(product_hex)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (Ok(vendor), Ok(product)) = (u32::from_str_radix(vendor_hex, 16), u32::from_str_radix(product_hex, 16)) else { continue };
        if vendor as u16 != spec.vendor || !spec.product.contains(&(product as u16)) {
            continue;
        }

        let Ok(real_path) = std::fs::canonicalize(&device_dir) else { continue };
        if interface_number_from_path(&real_path) != Some(spec.interface) {
            continue;
        }

        return Some(PathBuf::from("/dev").join(entry.file_name()));
    }
    None
}

/// Picks the `<bus>-<port>:<config>.<interface>` component out of a
/// resolved USB device's sysfs path (distinguished from the HID
/// instance directory just below it, e.g. `0003:1A86:E310.0014`, by
/// requiring a `-` before the `:` - a HID instance ID never has one).
fn interface_number_from_path(path: &Path) -> Option<u32> {
    path.components().rev().find_map(|component| {
        let segment = component.as_os_str().to_str()?;
        let (bus_port, config_interface) = segment.split_once(':')?;
        if !bus_port.contains('-') {
            return None;
        }
        let (_config, interface) = config_interface.split_once('.')?;
        interface.parse().ok()
    })
}

/// Opens the raw-HID auxiliary channel `spec` describes, if the matching
/// hidraw node is currently present. Called alongside `try_open_device()`
/// for the same physical controller - see `gamepad.rs`'s `Runtime::scan()`.
pub fn try_open(spec: &AuxHidSpec) -> Option<AuxHidState> {
    let path = find_hidraw_node(spec)?;
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) => {
            // Most likely a missing group/mode grant on this specific
            // hidraw node (see shell/profiles/legion-go-s.toml's own doc
            // comment, and the udev rule in gamepad-model/build.sh and
            // pc-gamepad-gadget's install-device hook that fixes it) -
            // snapd's `hidraw` interface only grants AppArmor + device-
            // cgroup access, neither of which touches classic Unix file
            // permission bits. Confirmed live: `/dev/hidraw*` nodes are
            // root:root 0600 by kernel default, with no group option the
            // way `/dev/input/*`/`/dev/snd/*` have.
            tracing::warn!(path = %path.display(), %error, "auxiliary HID button channel found but could not be opened");
            return None;
        }
    };
    tracing::info!(path = %path.display(), interface = spec.interface, "auxiliary HID button channel opened");
    Some(AuxHidState { path, file, prev: vec![false; spec.buttons.len()], spec: spec.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_bit_matches_hhd_msb_first_convention() {
        // byte 0 = 0b1000_0000 - bit_loc 0 is byte0's MSB.
        let report = [0b1000_0000, 0, 0, 0];
        assert!(decode_bit(&report, 0));
        assert!(!decode_bit(&report, 1));

        // bit_loc 7 is byte0's LSB (matches Legion Go S's "Guide": BM(7)).
        let report = [0b0000_0001, 0, 0, 0];
        assert!(decode_bit(&report, 7));

        // bit_loc 6 is byte0's second-least-significant bit (Legion Go
        // S's "Share": BM(6)).
        let report = [0b0000_0010, 0, 0, 0];
        assert!(decode_bit(&report, 6));

        // byte 1, bit_loc 8 is byte1's MSB.
        let report = [0, 0b1000_0000, 0, 0];
        assert!(decode_bit(&report, 8));
    }

    #[test]
    fn decode_frame_matches_oxp3_paddle_reports() {
        let frame = AuxHidFrame { id_byte: 6, id: 0x22, state_byte: 12 };
        let mut report = [0u8; 64];
        report[..13].copy_from_slice(&[0xb2, 0x3f, 1, 1, 0x1f, 0x80, 0x22, 2, 1, 0x68, 0, 0, 1]);
        assert_eq!(decode_frame(&report, frame), Some(true));
        report[12] = 2;
        assert_eq!(decode_frame(&report, frame), Some(false));
        report[6] = 0x23;
        assert_eq!(decode_frame(&report, frame), None);
    }

    #[test]
    fn decode_bit_out_of_range_is_false() {
        let report = [0u8; 2];
        assert!(!decode_bit(&report, 100));
    }

    #[test]
    fn interface_number_from_path_finds_usb_interface_segment() {
        let path = Path::new("/sys/devices/pci0000:00/0000:00:08.3/0000:e3:00.0/usb5/5-1/5-1:1.6/0003:1A86:E310.0014");
        assert_eq!(interface_number_from_path(path), Some(6));
    }

    #[test]
    fn interface_number_from_path_missing_segment_is_none() {
        let path = Path::new("/sys/devices/platform/foo");
        assert_eq!(interface_number_from_path(path), None);
    }
}
