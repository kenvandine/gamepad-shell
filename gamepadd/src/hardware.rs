// Gamepad Shell - power daemon: per-device power limits
//
// A small data table (hardware/devices.toml, embedded at build time)
// mapping DMI identity to TDP range and presets, so backends with no
// limits of their own (ryzenadj.rs) don't have to guess one range for
// every handheld. Lives here, not in the shell's controller profiles:
// the TDP range belongs to the machine, not to whichever controller
// revision it ships with.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use serde::Deserialize;

const DEVICES_TOML: &str = include_str!("../hardware/devices.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Presets {
    pub quiet: u32,
    pub balanced: u32,
    pub performance: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceLimits {
    pub name: String,
    sys_vendor: String,
    product_prefixes: Vec<String>,
    pub tdp_min: u32,
    pub tdp_max: u32,
    pub presets: Presets,
}

#[derive(Deserialize)]
struct Table {
    device: Vec<DeviceLimits>,
}

impl DeviceLimits {
    /// Entries that are inconsistent (inverted range, preset outside it)
    /// are rejected so a typo can never widen or invert a safety clamp.
    fn is_sane(&self) -> bool {
        let in_range = |watts: u32| (self.tdp_min..=self.tdp_max).contains(&watts);
        self.tdp_min > 0
            && self.tdp_min <= self.tdp_max
            && in_range(self.presets.quiet)
            && in_range(self.presets.balanced)
            && in_range(self.presets.performance)
    }

    fn matches(&self, sys_vendor: &str, product_name: &str) -> bool {
        sys_vendor.to_ascii_lowercase().contains(&self.sys_vendor.to_ascii_lowercase())
            && self.product_prefixes.iter().any(|prefix| {
                product_name.to_ascii_lowercase().starts_with(&prefix.to_ascii_lowercase())
            })
    }
}

fn lookup_in(table: &str, sys_vendor: &str, product_name: &str) -> Option<DeviceLimits> {
    let table: Table = toml::from_str(table).ok()?;
    table.device.into_iter().filter(DeviceLimits::is_sane).find(|d| d.matches(sys_vendor, product_name))
}

fn read_dmi(leaf: &str) -> String {
    std::fs::read_to_string(format!("/sys/class/dmi/id/{leaf}")).unwrap_or_default().trim().to_string()
}

/// Limits for the machine this daemon is running on, if it's listed.
pub fn detect() -> Option<DeviceLimits> {
    lookup_in(DEVICES_TOML, &read_dmi("sys_vendor"), &read_dmi("product_name"))
}

/// `detect()`, read once - DMI identity can't change while running.
pub fn current() -> Option<&'static DeviceLimits> {
    static CURRENT: std::sync::OnceLock<Option<DeviceLimits>> = std::sync::OnceLock::new();
    CURRENT.get_or_init(detect).as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_table_parses_and_is_sane() {
        let table: Table = toml::from_str(DEVICES_TOML).expect("devices.toml parses");
        assert!(!table.device.is_empty());
        for device in &table.device {
            assert!(device.is_sane(), "{} has an inconsistent range", device.name);
        }
    }

    #[test]
    fn matches_by_vendor_and_product_prefix() {
        let found = lookup_in(DEVICES_TOML, "LENOVO", "83L3").expect("Legion Go S");
        assert_eq!(found.name, "Lenovo Legion Go S");
        assert_eq!(lookup_in(DEVICES_TOML, "lenovo", "83l3").map(|d| d.tdp_max), Some(found.tdp_max));
        assert!(lookup_in(DEVICES_TOML, "Dell Inc.", "83L3").is_none());
        assert!(lookup_in(DEVICES_TOML, "LENOVO", "unknown").is_none());
    }

    #[test]
    fn insane_entries_are_skipped() {
        let bad = r#"
[[device]]
name = "bad"
sys_vendor = "X"
product_prefixes = ["Y"]
tdp_min = 30
tdp_max = 10
presets = { quiet = 10, balanced = 15, performance = 30 }
"#;
        assert!(lookup_in(bad, "X", "Y1").is_none());
    }
}
