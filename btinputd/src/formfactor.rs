// Gamepad Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Handheld vs. console (PC) form factor, which decides Bluetooth policy:
//!
//!   - Handheld: has its own built-in controller, so the radio defaults to
//!     off (saves power, nothing needs it) and the first controller seen
//!     is never auto-paired - it is more likely a neighbour's than the
//!     user's. Pairing stays available manually from Settings > Bluetooth.
//!   - Console: a PC-class box whose only input may well be a Bluetooth
//!     controller, so the radio defaults to on and the first controller
//!     found is paired automatically.
//!
//! `GAMEPAD_FORM_FACTOR=handheld|console` overrides detection. Otherwise
//! it is a handheld if DMI reports the SMBIOS "Handheld" chassis type or
//! the machine is one of `HANDHELDS` (many handhelds report a generic
//! laptop/notebook chassis). Anything else, including an unreadable DMI,
//! is a console.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormFactor {
    Handheld,
    Console,
}

impl FormFactor {
    /// Whether the radio should be powered on at boot.
    pub fn bluetooth_default_on(self) -> bool {
        self == FormFactor::Console
    }

    /// Whether the first unpaired controller found should be paired
    /// without the user asking.
    pub fn autopair(self) -> bool {
        self == FormFactor::Console
    }
}

const SMBIOS_CHASSIS_HANDHELD: u32 = 11;

/// (sys_vendor substring, product_name prefixes), case-insensitive. Keep
/// in sync with gamepadd/hardware/devices.toml.
const HANDHELDS: &[(&str, &[&str])] = &[
    ("lenovo", &["83l3", "83n6", "83q2", "83q3", "83e1"]),
    ("asustek", &["rc71l", "rc72la"]),
    ("micro-star", &["claw a1m", "claw a8"]),
];

fn parse_override(value: &str) -> Option<FormFactor> {
    match value.trim().to_ascii_lowercase().as_str() {
        "handheld" => Some(FormFactor::Handheld),
        "console" | "pc" => Some(FormFactor::Console),
        _ => None,
    }
}

fn classify(chassis_type: Option<u32>, sys_vendor: &str, product_name: &str) -> FormFactor {
    if chassis_type == Some(SMBIOS_CHASSIS_HANDHELD) {
        return FormFactor::Handheld;
    }
    let vendor = sys_vendor.to_ascii_lowercase();
    let product = product_name.to_ascii_lowercase();
    let known = HANDHELDS.iter().any(|(v, prefixes)| vendor.contains(v) && prefixes.iter().any(|p| product.starts_with(p)));
    if known {
        FormFactor::Handheld
    } else {
        FormFactor::Console
    }
}

fn read_dmi(leaf: &str) -> String {
    std::fs::read_to_string(format!("/sys/class/dmi/id/{leaf}")).unwrap_or_default().trim().to_string()
}

pub fn detect() -> FormFactor {
    if let Some(forced) = std::env::var("GAMEPAD_FORM_FACTOR").ok().as_deref().and_then(parse_override) {
        return forced;
    }
    classify(read_dmi("chassis_type").parse().ok(), &read_dmi("sys_vendor"), &read_dmi("product_name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handheld_chassis_type_wins() {
        assert_eq!(classify(Some(11), "Anyone", "Anything"), FormFactor::Handheld);
    }

    #[test]
    fn known_handheld_with_laptop_chassis() {
        assert_eq!(classify(Some(10), "LENOVO", "83L3"), FormFactor::Handheld);
        assert_eq!(classify(Some(31), "Micro-Star International", "Claw A8 BZ2EM"), FormFactor::Handheld);
    }

    #[test]
    fn pc_and_unknown_are_console() {
        assert_eq!(classify(Some(3), "ASRock", "B650"), FormFactor::Console);
        assert_eq!(classify(None, "", ""), FormFactor::Console);
        assert_eq!(classify(Some(10), "LENOVO", "21HD"), FormFactor::Console);
    }

    #[test]
    fn override_parsing() {
        assert_eq!(parse_override("Handheld"), Some(FormFactor::Handheld));
        assert_eq!(parse_override(" console "), Some(FormFactor::Console));
        assert_eq!(parse_override("tv"), None);
    }

    #[test]
    fn policy() {
        assert!(!FormFactor::Handheld.autopair() && !FormFactor::Handheld.bluetooth_default_on());
        assert!(FormFactor::Console.autopair() && FormFactor::Console.bluetooth_default_on());
    }
}
