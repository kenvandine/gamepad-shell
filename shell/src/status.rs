// Ubuntu Handheld Shell - status area (clock, battery, network)
//
// This module currently covers the pure UPower/NetworkManager property ->
// display decision logic that tests/unit/test-hh-status-display.c pinned
// in the C version (compute_battery_display()/compute_network_display()).
// The live D-Bus proxies and GTK4 status bar widget are wired in later,
// once the GTK4 application is assembled (see RUST-MIGRATION.md).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

/// org.freedesktop.UPower.Device.State
const UPOWER_STATE_CHARGING: u32 = 1;
const UPOWER_STATE_FULLY_CHARGED: u32 = 4;

/// org.freedesktop.NetworkManager.State
const NM_STATE_CONNECTED_GLOBAL: u32 = 70;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryDisplay {
    /// `false` hides the whole battery indicator.
    pub visible: bool,
    /// Only meaningful when `visible`.
    pub level: f64,
    pub battery_state: u32,
    pub icon_name: &'static str,
    pub critical: bool,
}

impl BatteryDisplay {
    const HIDDEN: Self =
        Self { visible: false, level: 0.0, battery_state: 0, icon_name: "", critical: false };
}

/// `present`, `device_type`, `percentage`, `state` are UPower's
/// Device.IsPresent, .Type, .Percentage, .State properties (`None` means
/// "not cached yet" - see the real proxy wiring, added later).
pub fn compute_battery_display(
    present: Option<bool>,
    device_type: Option<u32>,
    percentage: Option<f64>,
    state: Option<u32>,
) -> BatteryDisplay {
    let is_battery_device = if let Some(present) = present {
        present
    } else if let Some(device_type) = device_type {
        device_type == 2 // 2 = Battery
    } else {
        percentage.is_some()
    };

    let Some(level) = percentage.filter(|_| is_battery_device) else {
        // A desktop or a dev laptop on AC with no battery: show nothing
        // rather than a permanently wrong icon.
        return BatteryDisplay::HIDDEN;
    };

    let battery_state = state.unwrap_or(0);

    let icon_name = if battery_state == UPOWER_STATE_CHARGING || battery_state == UPOWER_STATE_FULLY_CHARGED {
        "battery-full-charging-symbolic"
    } else if level >= 80.0 {
        "battery-full-symbolic"
    } else if level >= 55.0 {
        "battery-good-symbolic"
    } else if level >= 30.0 {
        "battery-low-symbolic"
    } else if level >= 10.0 {
        "battery-caution-symbolic"
    } else {
        "battery-empty-symbolic"
    };

    let critical = level <= 15.0 && battery_state != UPOWER_STATE_CHARGING;

    BatteryDisplay { visible: true, level, battery_state, icon_name, critical }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkDisplay {
    pub icon_name: &'static str,
}

/// `state`, `connection_type` are NetworkManager's root object's .State
/// and .PrimaryConnectionType properties. Always visible when there is a
/// NetworkManager proxy at all - see the real proxy wiring, added later.
pub fn compute_network_display(state: Option<u32>, connection_type: Option<&str>) -> NetworkDisplay {
    let nm_state = state.unwrap_or(0);

    let icon_name = match (nm_state >= NM_STATE_CONNECTED_GLOBAL, connection_type) {
        (true, Some(connection_type)) if connection_type.starts_with("802-11-wireless") => {
            "network-wireless-signal-excellent-symbolic"
        }
        (true, Some(connection_type)) if connection_type.starts_with("802-3-ethernet") => {
            "network-wired-symbolic"
        }
        (true, Some(connection_type))
            if connection_type.starts_with("gsm") || connection_type.starts_with("cdma") =>
        {
            "network-cellular-signal-excellent-symbolic"
        }
        (true, Some(_)) => "network-transmit-receive-symbolic",
        _ => "network-offline-symbolic",
    };

    NetworkDisplay { icon_name }
}

/// Direct port of update_clock()'s formatting half. `%-I:%M %p` drops the
/// leading zero, which is what a 12-hour clock should look like; `%R` is
/// the locale-independent 24-hour form.
pub fn clock_text(now: chrono::DateTime<chrono::Local>, twelve_hour: bool) -> String {
    if twelve_hour {
        now.format("%-I:%M %p").to_string()
    } else {
        now.format("%R").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPOWER_STATE_DISCHARGING: u32 = 2;
    const NM_STATE_CONNECTED_LOCAL: u32 = 50;

    #[test]
    fn battery_no_properties_is_hidden() {
        assert!(!compute_battery_display(None, None, None, None).visible);
    }

    #[test]
    fn battery_present_false_is_hidden() {
        assert!(!compute_battery_display(Some(false), None, Some(50.0), None).visible);
    }

    #[test]
    fn battery_present_true_without_percentage_is_hidden() {
        assert!(!compute_battery_display(Some(true), None, None, None).visible);
    }

    #[test]
    fn battery_type_fallback_line_power_is_hidden() {
        assert!(!compute_battery_display(None, Some(1), Some(50.0), None).visible);
    }

    #[test]
    fn battery_type_fallback_battery_is_shown() {
        let display = compute_battery_display(None, Some(2), Some(50.0), None);
        assert!(display.visible);
        assert_eq!(display.level, 50.0);
    }

    #[test]
    fn battery_percentage_only_fallback_is_shown() {
        assert!(compute_battery_display(None, None, Some(33.0), None).visible);
    }

    #[test]
    fn battery_icon_thresholds() {
        let cases: &[(f64, &str)] = &[
            (95.0, "battery-full-symbolic"),
            (80.0, "battery-full-symbolic"),
            (70.0, "battery-good-symbolic"),
            (55.0, "battery-good-symbolic"),
            (40.0, "battery-low-symbolic"),
            (30.0, "battery-low-symbolic"),
            (20.0, "battery-caution-symbolic"),
            (10.0, "battery-caution-symbolic"),
            (5.0, "battery-empty-symbolic"),
        ];

        for &(level, icon) in cases {
            let display = compute_battery_display(Some(true), None, Some(level), None);
            assert!(display.visible);
            assert_eq!(display.icon_name, icon, "level {level}");
        }
    }

    #[test]
    fn battery_charging_overrides_level_icon() {
        // Would be "caution" alone.
        let charging = compute_battery_display(Some(true), None, Some(20.0), Some(UPOWER_STATE_CHARGING));
        assert_eq!(charging.icon_name, "battery-full-charging-symbolic");
        assert!(!charging.critical); // charging is never "critical", regardless of level

        let full = compute_battery_display(Some(true), None, Some(20.0), Some(UPOWER_STATE_FULLY_CHARGED));
        assert_eq!(full.icon_name, "battery-full-charging-symbolic");
    }

    #[test]
    fn battery_critical_at_or_below_15_percent_while_discharging() {
        let critical = compute_battery_display(Some(true), None, Some(15.0), Some(UPOWER_STATE_DISCHARGING));
        let not_critical = compute_battery_display(Some(true), None, Some(16.0), Some(UPOWER_STATE_DISCHARGING));

        assert!(critical.critical);
        assert!(!not_critical.critical);
    }

    #[test]
    fn network_no_properties_is_offline() {
        assert_eq!(compute_network_display(None, None).icon_name, "network-offline-symbolic");
    }

    #[test]
    fn network_connected_without_type_is_offline() {
        assert_eq!(
            compute_network_display(Some(NM_STATE_CONNECTED_GLOBAL), None).icon_name,
            "network-offline-symbolic"
        );
    }

    #[test]
    fn network_below_global_threshold_is_offline() {
        assert_eq!(
            compute_network_display(Some(NM_STATE_CONNECTED_LOCAL), Some("802-11-wireless")).icon_name,
            "network-offline-symbolic"
        );
    }

    #[test]
    fn network_connection_type_icons() {
        let cases: &[(&str, &str)] = &[
            ("802-11-wireless", "network-wireless-signal-excellent-symbolic"),
            ("802-3-ethernet", "network-wired-symbolic"),
            ("gsm", "network-cellular-signal-excellent-symbolic"),
            ("cdma", "network-cellular-signal-excellent-symbolic"),
            ("some-future-bearer", "network-transmit-receive-symbolic"),
        ];

        for &(connection_type, icon) in cases {
            let display = compute_network_display(Some(NM_STATE_CONNECTED_GLOBAL), Some(connection_type));
            assert_eq!(display.icon_name, icon, "type {connection_type}");
        }
    }

    #[test]
    fn clock_text_twelve_hour_drops_leading_zero() {
        use chrono::TimeZone;
        let morning = chrono::Local.with_ymd_and_hms(2026, 1, 1, 9, 5, 0).single().unwrap();
        assert_eq!(clock_text(morning, true), "9:05 AM");
    }

    #[test]
    fn clock_text_twenty_four_hour() {
        use chrono::TimeZone;
        let evening = chrono::Local.with_ymd_and_hms(2026, 1, 1, 21, 5, 0).single().unwrap();
        assert_eq!(clock_text(evening, false), "21:05");
    }
}
