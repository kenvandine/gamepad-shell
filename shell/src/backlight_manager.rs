// Gamepad Shell - display brightness control (sysfs backlight)
//
// Direct sysfs reads/writes rather than a D-Bus service (there is no
// equivalent of upowerd/NetworkManager for backlight on most distros) -
// `/sys/class/backlight/<device>/brightness` is the standard kernel
// interface every handheld's GPU driver already exposes (amdgpu, i915,
// intel_backlight, etc.), so this needs no distro-specific glue.
//
// Under this shell's strict-confinement snap packaging, writing here
// needs a matching AppArmor grant - unlike volume (PipeWire, reached via
// an interface-granted socket) or the D-Bus-backed managers, snapd has
// no ready-made "backlight-control" interface as of this writing.
// snap/snapcraft.yaml's `backlight-control` plug (a `system-files` grant
// naming the parent directory, since the device name underneath it is
// hardware-specific) covers this - but unlike the rest of that file's
// interface grants, it has not been confirmed on a real boot yet; see
// its own comment before trusting it blindly.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::PathBuf;

const BACKLIGHT_ROOT: &str = "/sys/class/backlight";

/// Never write a raw value below this fraction of `max_brightness` - a
/// gamepad has no mouse/touch fallback, so a brightness slider that can
/// reach 0% risks leaving the screen unreadably dark with no way to see
/// the control that would fix it.
const MIN_PERCENT: u32 = 5;

fn device_dir() -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(BACKLIGHT_ROOT).ok()?.filter_map(|entry| entry.ok()).map(|entry| entry.path()).collect();
    // Stable pick across calls (readdir order is not guaranteed) - not
    // that this shell's target handhelds ever expose more than one.
    entries.sort();
    entries.into_iter().next()
}

fn read_u32(path: &PathBuf, file: &str) -> Option<u32> {
    fs::read_to_string(path.join(file)).ok()?.trim().parse().ok()
}

pub fn is_available() -> bool {
    device_dir().is_some()
}

/// Current brightness as a percentage of `max_brightness`, rounded to
/// the nearest integer - `None` when there is no backlight device at all
/// (e.g. an external monitor with no kernel-visible backlight control).
pub fn current_percent() -> Option<u32> {
    let dir = device_dir()?;
    let brightness = read_u32(&dir, "brightness")?;
    let max = read_u32(&dir, "max_brightness")?;
    if max == 0 {
        return None;
    }
    Some(((brightness as u64 * 100) / max as u64) as u32)
}

/// Sets brightness to `percent` (clamped to `[MIN_PERCENT, 100]`) and
/// returns what was actually set - mirrors volume_manager's
/// current()-after-write pattern, so callers always show what really
/// happened rather than the value they asked for.
pub fn set_percent(percent: u32) -> Option<u32> {
    let dir = device_dir()?;
    let max = read_u32(&dir, "max_brightness")?;
    if max == 0 {
        return None;
    }
    let clamped = percent.clamp(MIN_PERCENT, 100);
    let raw = ((clamped as u64 * max as u64) / 100).max(1);
    fs::write(dir.join("brightness"), raw.to_string()).ok()?;
    current_percent()
}

/// Relative step, same shape as volume_manager::adjust() - `delta_percent`
/// may be negative.
pub fn adjust(delta_percent: i32) -> Option<u32> {
    let current = current_percent()? as i32;
    set_percent((current + delta_percent).max(0) as u32)
}
