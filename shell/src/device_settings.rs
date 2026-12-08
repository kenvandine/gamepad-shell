// Gamepad Shell - device-wide settings
//
// The few settings that belong to the device rather than to whichever
// player is on it: the display layout, the UI scale, whether the time zone and network
// time were set by hand, and whether first-boot setup is done. With
// player profiles each player is a separate account with its own state
// directory, so these can no longer live there. gamepadd keeps them in
// one root-owned, world-readable file (gamepadd/src/device_settings.rs);
// this module reads that file directly and writes through gamepadd's
// SetDeviceSetting.
//
// Each setting used to be a file in this account's own
// `$XDG_STATE_HOME/gamepad-shell/` (a marker, or the layout name), and
// those are still honoured: a value in the device file wins, and when
// there is none the old per-user file is used, exactly as before. That
// also keeps a desktop or nested run without gamepadd working. Writes go
// to gamepadd when it is reachable and to the old per-user file
// otherwise. `migrate_to_daemon()` copies the old per-user values into
// the device file once, at startup.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;
use std::path::PathBuf;

use glib::prelude::ToVariant;

const DAEMON_BUS_NAME: &str = "com.ubuntu.Gamepad.Daemon";
const DAEMON_PATH: &str = "/com/ubuntu/Gamepad/Daemon";
const DAEMON_IFACE: &str = "com.ubuntu.Gamepad.Daemon1";

pub const DISPLAY_LAYOUT: &str = "display-layout";
pub const UI_SCALE: &str = "ui-scale";
pub const TIMEZONE_SET_MANUALLY: &str = "timezone-set-manually";
pub const NTP_SET_MANUALLY: &str = "ntp-set-manually";
pub const SETUP_COMPLETE: &str = "setup-complete";

/// The flags whose old per-user form is a marker file of the same name.
const MARKER_FLAGS: &[&str] = &[TIMEZONE_SET_MANUALLY, NTP_SET_MANUALLY];

/// `$GAMEPAD_DEVICE_SETTINGS` (tests, development), else
/// `$SNAP_COMMON/device-settings`, else `/var/lib/gamepadd/device-settings`
/// - wherever gamepadd writes it.
pub fn device_file() -> PathBuf {
    if let Some(path) = std::env::var_os("GAMEPAD_DEVICE_SETTINGS") {
        return PathBuf::from(path);
    }
    std::env::var_os("SNAP_COMMON")
        .map(|dir| PathBuf::from(dir).join("device-settings"))
        .unwrap_or_else(|| PathBuf::from("/var/lib/gamepadd/device-settings"))
}

/// This account's own state directory, where the old per-user copies
/// live.
pub fn legacy_dir() -> PathBuf {
    glib::user_state_dir().join("gamepad-shell")
}

fn parse(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.trim().split_once('='))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// The device file's value for `key`, if it has one.
pub fn device_value(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(device_file()).ok()?;
    parse(&text).remove(key).filter(|value| !value.is_empty())
}

/// Writes `key=value` through gamepadd.
pub fn set_device_value(key: &str, value: &str) -> Result<(), glib::Error> {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)?;
    connection
        .call_sync(
            Some(DAEMON_BUS_NAME),
            DAEMON_PATH,
            DAEMON_IFACE,
            "SetDeviceSetting",
            Some(&(key, value).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            5_000,
            gio::Cancellable::NONE,
        )
        .map(|_| ())
}

fn write_legacy(name: &str, contents: &str) -> std::io::Result<()> {
    let dir = legacy_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(name), contents)
}

/// A device-wide yes/no: the device file's value, else whether the old
/// per-user marker file exists.
pub fn flag(key: &str) -> bool {
    match device_value(key).as_deref() {
        Some("true") => true,
        Some(_) => false,
        None => legacy_dir().join(key).exists(),
    }
}

/// Sets a device-wide flag. Falls back to the old per-user marker (only
/// for setting it: a marker can't say "false") when gamepadd can't be
/// reached.
pub fn set_flag(key: &str, on: bool) -> std::io::Result<()> {
    match set_device_value(key, if on { "true" } else { "false" }) {
        Ok(()) => Ok(()),
        Err(error) => {
            tracing::debug!(%error, key, "gamepadd SetDeviceSetting unavailable; using the per-user file");
            if on {
                write_legacy(key, "")
            } else {
                match std::fs::remove_file(legacy_dir().join(key)) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                    _ => Ok(()),
                }
            }
        }
    }
}

/// The display layout picked in Settings > Display, if any.
pub fn display_layout() -> Option<String> {
    device_value(DISPLAY_LAYOUT).or_else(|| {
        std::fs::read_to_string(legacy_dir().join(DISPLAY_LAYOUT))
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    })
}

pub fn set_display_layout(name: &str) -> std::io::Result<()> {
    match set_device_value(DISPLAY_LAYOUT, name) {
        Ok(()) => Ok(()),
        Err(error) => {
            tracing::debug!(%error, "gamepadd SetDeviceSetting unavailable; using the per-user file");
            write_legacy(DISPLAY_LAYOUT, name)
        }
    }
}

/// The UI scale picked in Settings > Display, if any.
pub fn ui_scale() -> Option<String> {
    device_value(UI_SCALE).or_else(|| {
        std::fs::read_to_string(legacy_dir().join(UI_SCALE))
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    })
}

pub fn set_ui_scale(scale: &str) -> std::io::Result<()> {
    match set_device_value(UI_SCALE, scale) {
        Ok(()) => Ok(()),
        Err(error) => {
            tracing::debug!(%error, "gamepadd SetDeviceSetting unavailable; using the per-user file");
            write_legacy(UI_SCALE, scale)
        }
    }
}

/// What `migrate_to_daemon()` should copy: old per-user values the
/// device file doesn't have yet.
fn pending_migration(device: &BTreeMap<String, String>, legacy: &std::path::Path) -> Vec<(&'static str, String)> {
    let mut pending = Vec::new();
    for key in MARKER_FLAGS {
        if !device.contains_key(*key) && legacy.join(key).exists() {
            pending.push((*key, "true".to_string()));
        }
    }
    for key in [DISPLAY_LAYOUT, UI_SCALE] {
        if !device.contains_key(key) {
            if let Ok(text) = std::fs::read_to_string(legacy.join(key)) {
                let value = text.trim();
                if !value.is_empty() {
                    pending.push((key, value.to_string()));
                }
            }
        }
    }
    pending
}

/// Copies this account's old per-user values into the device file, for
/// any the device file doesn't have yet. Run once at shell start. Does
/// nothing without gamepadd. The old files stay, harmless: the device
/// value wins from now on.
pub fn migrate_to_daemon() {
    let device = std::fs::read_to_string(device_file()).map(|t| parse(&t)).unwrap_or_default();
    for (key, value) in pending_migration(&device, &legacy_dir()) {
        match set_device_value(key, &value) {
            Ok(()) => tracing::info!(key, value = value.as_str(), "moved setting to the device-wide store"),
            Err(error) => {
                tracing::debug!(%error, "gamepadd SetDeviceSetting unavailable; keeping per-user settings");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_copies_only_what_the_device_lacks() {
        let dir = std::env::temp_dir().join(format!("gp-device-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(TIMEZONE_SET_MANUALLY), "").unwrap();
        std::fs::write(dir.join(DISPLAY_LAYOUT), "performance\n").unwrap();
        std::fs::write(dir.join(UI_SCALE), "1\n").unwrap();
        let empty = BTreeMap::new();
        assert_eq!(
            pending_migration(&empty, &dir),
            vec![(TIMEZONE_SET_MANUALLY, "true".to_string()), (DISPLAY_LAYOUT, "performance".to_string()), (UI_SCALE, "1".to_string())]
        );
        let device = parse("timezone-set-manually=false\ndisplay-layout=default\nui-scale=1.5\n");
        assert!(pending_migration(&device, &dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Against a real gamepadd on DBUS_SYSTEM_BUS_ADDRESS, with
    /// GAMEPAD_DEVICE_SETTINGS pointing at the file it writes:
    /// `cargo test -p gamepad-shell device_settings_round_trip --
    /// --ignored`.
    #[test]
    #[ignore]
    fn device_settings_round_trip() {
        let root = std::env::temp_dir().join(format!("gp-device-settings-live-{}", std::process::id()));
        std::env::set_var("XDG_STATE_HOME", &root);
        let legacy = legacy_dir();
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join(NTP_SET_MANUALLY), "").unwrap();
        migrate_to_daemon();
        assert_eq!(device_value(NTP_SET_MANUALLY).as_deref(), Some("true"));
        set_display_layout("default").unwrap();
        assert_eq!(display_layout().as_deref(), Some("default"));
        set_flag(TIMEZONE_SET_MANUALLY, true).unwrap();
        assert!(flag(TIMEZONE_SET_MANUALLY));
        // Went to gamepadd, not to the per-user marker.
        assert!(!legacy.join(TIMEZONE_SET_MANUALLY).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_reads_key_value_lines() {
        let all = parse("display-layout=performance\n\nsetup-complete=true\n");
        assert_eq!(all.get(DISPLAY_LAYOUT).map(String::as_str), Some("performance"));
        assert_eq!(all.get(SETUP_COMPLETE).map(String::as_str), Some("true"));
    }
}
