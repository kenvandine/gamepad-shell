// Gamepad Shell - power daemon: battery charge limit
//
// Writes the kernel's standard `charge_control_end_threshold` power_supply
// class attribute (a plain 0-100 percentage, exposed by several battery
// drivers - ideapad_laptop, thinkpad_acpi, and others) so the battery
// stops charging past a chosen limit, extending its usable lifespan on a
// device that spends most of its time docked/plugged in. Ported from
// HHD - Handheld Daemon's own `adjustor/drivers/battery` plugin
// (github.com/hhd-dev/adjustor), which does exactly this write and
// nothing more - see that module for where this idea came from.
//
// **Not confirmed on real hardware.** The MSI Claw this project has been
// tested against does not expose this attribute at all - checked live,
// `/sys/class/power_supply/BAT1/` has `charge_full`/`charge_full_design`/
// `charge_now` but no `charge_control_end_threshold` - so `detect()`
// returning `None` there is the expected, honest answer on this specific
// unit, not a bug (same reasoning gpu.rs's own module doc comment gives
// for `XeGpu::detect()`). This is still worth having: the attribute is
// common enough across other laptops/handhelds (notably many Lenovo and
// ASUS models - directly relevant if this project ever runs on a Legion
// Go S) that `detect()` returning `Some` elsewhere is a real, likely
// outcome, not a hypothetical one.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::PathBuf;

const POWER_SUPPLY_CLASS_DIR: &str = "/sys/class/power_supply";
const CHARGE_CONTROL_END_THRESHOLD_FILE: &str = "charge_control_end_threshold";

pub struct Battery {
    path: PathBuf,
}

impl Battery {
    /// Finds the first `/sys/class/power_supply/BAT*` node exposing
    /// `charge_control_end_threshold`. Deliberately does not fail if more
    /// than one battery is present (some devices with hot-swappable
    /// controllers, e.g. Lenovo Legion Go's detachable joy-cons, expose
    /// extra battery-shaped power_supply nodes) - the first match is good
    /// enough for a single-battery handheld, which is what every
    /// currently-supported device actually is.
    pub fn detect() -> Option<Self> {
        let entries = fs::read_dir(POWER_SUPPLY_CLASS_DIR).ok()?;
        for entry in entries.filter_map(|entry| entry.ok()) {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !name.starts_with("BAT") {
                continue;
            }

            let path = entry.path().join(CHARGE_CONTROL_END_THRESHOLD_FILE);
            if path.exists() {
                return Some(Battery { path });
            }
        }
        None
    }

    /// `None` if the file cannot be read or does not contain a plain
    /// integer - the caller should show "unknown" rather than guessing,
    /// same convention as `XeGpu::current_profile()`.
    pub fn charge_limit_percent(&self) -> Option<u8> {
        fs::read_to_string(&self.path).ok()?.trim().parse().ok()
    }

    /// Writes the requested percentage as-is; the kernel driver itself
    /// validates and rejects out-of-range values (`EINVAL`) - not worth
    /// duplicating that range logic here, and different drivers accept
    /// different floors (commonly 50-100), so there is no one correct
    /// range to hardcode.
    pub fn set_charge_limit_percent(&self, percent: u8) -> std::io::Result<()> {
        fs::write(&self.path, percent.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keyed by test name, not just process id - tests in this module run
    // concurrently in the same process, so a shared path (gpu.rs's own
    // test helper avoids this the same way) would race between them.
    fn test_battery(name: &str) -> Battery {
        let dir = std::env::temp_dir().join(format!("gp-powerd-battery-rs-test-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Battery { path: dir.join(CHARGE_CONTROL_END_THRESHOLD_FILE) }
    }

    #[test]
    fn charge_limit_percent_reads_back_a_written_value() {
        let battery = test_battery("reads-back-written-value");
        fs::write(&battery.path, "80").unwrap();
        assert_eq!(battery.charge_limit_percent(), Some(80));
    }

    #[test]
    fn charge_limit_percent_is_none_for_malformed_content() {
        let battery = test_battery("malformed-content");
        fs::write(&battery.path, "not-a-number").unwrap();
        assert_eq!(battery.charge_limit_percent(), None);
    }

    #[test]
    fn set_charge_limit_percent_round_trips() {
        let battery = test_battery("round-trips");
        battery.set_charge_limit_percent(70).unwrap();
        assert_eq!(battery.charge_limit_percent(), Some(70));
    }
}
