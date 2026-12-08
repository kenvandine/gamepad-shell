// Gamepad Shell - status area (clock, battery, network)
//
// Pure UPower/NetworkManager property -> display decision logic
// (compute_battery_display()/compute_network_display()).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;

use crate::i18n::{fmt, pgettext};
use crate::network_manager::strength_icon_name;

/// org.freedesktop.UPower.Device.State. `pub(crate)`, not private: reused
/// by status_client.rs's sysfs battery fallback (see its own doc comment)
/// so both paths agree on the same charging/fully-charged codes.
pub(crate) const UPOWER_STATE_CHARGING: u32 = 1;
pub(crate) const UPOWER_STATE_FULLY_CHARGED: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryDisplay {
    /// `false` hides the whole battery indicator.
    pub visible: bool,
    /// Only meaningful when `visible`.
    pub level: f64,
    pub battery_state: u32,
    pub icon_name: &'static str,
    pub critical: bool,
    /// `battery_state` decoded against UPower's charging/fully-charged
    /// codes - exposed as its own field (rather than making
    /// `UPOWER_STATE_CHARGING` itself `pub`) so callers outside this
    /// crate, like the QAM's System tab (qam_ui.rs's refresh_system()),
    /// don't need to know UPower's raw state encoding at all.
    pub charging: bool,
}

impl BatteryDisplay {
    const HIDDEN: Self =
        Self { visible: false, level: 0.0, battery_state: 0, icon_name: "", critical: false, charging: false };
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

    let Some(level) = percentage.filter(|_| is_battery_device).map(|p| p.clamp(0.0, 100.0)) else {
        // A desktop or a dev laptop on AC with no battery: show nothing
        // rather than a permanently wrong icon.
        return BatteryDisplay::HIDDEN;
    };

    let battery_state = state.unwrap_or(0);
    let charging = battery_state == UPOWER_STATE_CHARGING || battery_state == UPOWER_STATE_FULLY_CHARGED;

    let icon_name = if charging {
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

    BatteryDisplay { visible: true, level, battery_state, icon_name, critical, charging }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkDisplay {
    pub icon_name: &'static str,
}

/// Wi-Fi wins whenever it is actually connected, even alongside a live
/// Ethernet link - Ethernet only gets the icon when Wi-Fi is not
/// connected, and the disconnected Wi-Fi glyph is the fallback for "no
/// network at all", never shown while either is up.
/// `wifi_connected`/`ethernet_connected` are each device's
/// `NetworkManager.Device.State == NM_DEVICE_STATE_ACTIVATED` (see
/// `network_manager::DeviceState`); `wifi_strength` is the active access
/// point's `Strength`, ignored unless `wifi_connected`.
pub fn compute_network_display(wifi_connected: bool, wifi_strength: Option<u8>, ethernet_connected: bool) -> NetworkDisplay {
    let icon_name = if wifi_connected {
        strength_icon_name(wifi_strength.unwrap_or(0))
    } else if ethernet_connected {
        "network-wired-symbolic"
    } else {
        "network-wireless-signal-none-symbolic"
    };

    NetworkDisplay { icon_name }
}

/// The gamepad schema's own `clock-format` (settable from Settings > Time,
/// and the only option at all on Ubuntu Core - see that key's doc comment
/// in the schema) wins when set; otherwise falls back to the desktop's
/// org.gnome.desktop.interface, and then to 24-hour. The single source of
/// truth for "what does the clock actually show right now" - both the top
/// bar (status_ui.rs) and Settings > Time's "Clock: 12/24-hour" button
/// (settings_time_ui.rs) call this, so the button's label always agrees
/// with what the top bar is doing instead of just reflecting the gamepad
/// schema's raw (possibly-unset) value.
pub fn twelve_hour_preference(interface_settings: Option<&gio::Settings>, gamepad_settings: Option<&gio::Settings>) -> bool {
    match gamepad_settings.map(|settings| settings.string("clock-format")) {
        Some(format) if format == "12h" => return true,
        Some(format) if format == "24h" => return false,
        _ => {}
    }

    interface_settings.is_some_and(|settings| settings.string("clock-format") == "12h")
}

/// `%-I:%M` drops the leading zero, which is what a 12-hour clock
/// should look like; `%R` is the locale-independent 24-hour form.
/// chrono's `%p` is always English, so the AM/PM marker (and where it
/// goes) comes from the translation instead.
pub fn clock_text(now: chrono::DateTime<chrono::Local>, twelve_hour: bool) -> String {
    use chrono::Timelike;
    if twelve_hour {
        let time = now.format("%-I:%M").to_string();
        let template = if now.hour() < 12 {
            // TRANSLATORS: 12-hour clock in the top bar, before noon; {time} is e.g. "9:05".
            pgettext("clock", "{time} AM")
        } else {
            // TRANSLATORS: 12-hour clock in the top bar, from noon; {time} is e.g. "9:05".
            pgettext("clock", "{time} PM")
        };
        fmt(&template, &[("time", &time)])
    } else {
        now.format("%R").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPOWER_STATE_DISCHARGING: u32 = 2;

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
    fn battery_level_is_clamped_to_100() {
        // Some firmware (ONEXPLAYER 3) reports 101-104% while full.
        let display = compute_battery_display(Some(true), None, Some(104.0), Some(UPOWER_STATE_FULLY_CHARGED));
        assert_eq!(display.level, 100.0);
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
    fn network_nothing_connected_is_disconnected_wifi() {
        assert_eq!(compute_network_display(false, None, false).icon_name, "network-wireless-signal-none-symbolic");
    }

    #[test]
    fn network_ethernet_only_is_wired_icon() {
        assert_eq!(compute_network_display(false, None, true).icon_name, "network-wired-symbolic");
    }

    #[test]
    fn network_wifi_only_uses_strength_icon() {
        assert_eq!(compute_network_display(true, Some(90), false).icon_name, "network-wireless-signal-excellent-symbolic");
        assert_eq!(compute_network_display(true, Some(10), false).icon_name, "network-wireless-signal-weak-symbolic");
    }

    #[test]
    fn network_both_connected_prefers_wifi_icon() {
        assert_eq!(compute_network_display(true, Some(90), true).icon_name, "network-wireless-signal-excellent-symbolic");
    }

    #[test]
    fn network_wifi_connected_without_strength_reading_is_weak() {
        assert_eq!(compute_network_display(true, None, false).icon_name, "network-wireless-signal-weak-symbolic");
    }

    #[test]
    fn clock_text_twelve_hour_drops_leading_zero() {
        use chrono::TimeZone;
        let morning = chrono::Local.with_ymd_and_hms(2026, 1, 1, 9, 5, 0).single().unwrap();
        assert_eq!(clock_text(morning, true), "9:05 AM");
        let afternoon = chrono::Local.with_ymd_and_hms(2026, 1, 1, 12, 30, 0).single().unwrap();
        assert_eq!(clock_text(afternoon, true), "12:30 PM");
    }

    #[test]
    fn clock_text_twenty_four_hour() {
        use chrono::TimeZone;
        let evening = chrono::Local.with_ymd_and_hms(2026, 1, 1, 21, 5, 0).single().unwrap();
        assert_eq!(clock_text(evening, false), "21:05");
    }
}
