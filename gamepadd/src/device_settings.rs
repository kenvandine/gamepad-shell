// Gamepad Shell - gamepadd: device-wide settings
//
// With player profiles every player is a separate account, and the shell
// keeps its settings in that account's own state directory. A few of
// them are not a player's to have, though: they describe the device, and
// must not change, or come undone, when a different player is on it -
// the display layout the compositor starts with, the shell's UI scale
// (it suits the screen, not the player), whether the time zone
// and network time were set by hand (they gate writes to the system
// clock settings), and whether the device's first-boot setup has been
// done. Those live here instead, in one small file that this root daemon
// writes and every player's shell reads directly:
//
//   $SNAP_COMMON/device-settings   (/var/lib/gamepadd/device-settings
//                                    outside the snap)
//
// `key=value` lines, 0644, written atomically. Only the keys in `KEYS`
// are accepted, each with its own check on the value, since this is a
// root daemon writing a file on behalf of an unprivileged caller. The
// shell side is shell/src/device_settings.rs.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "device-settings";

/// The shell's CSS scale factor: a plain decimal in a sane range.
fn is_scale(value: &str) -> bool {
    value.len() <= 6 && value.bytes().all(|b| b.is_ascii_digit() || b == b'.') && value.parse::<f64>().is_ok_and(|v| (0.5..=4.0).contains(&v))
}

fn is_flag(value: &str) -> bool {
    value == "true" || value == "false"
}

fn is_slug(value: &str) -> bool {
    (1..=32).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Every key this store accepts, with the check its value must pass.
pub const KEYS: &[(&str, fn(&str) -> bool)] = &[
    // A layout name from the compositor's display config.
    ("display-layout", is_slug),
    // The shell's own CSS scale (Settings > Display), e.g. "1.5".
    ("ui-scale", is_scale),
    ("timezone-set-manually", is_flag),
    ("ntp-set-manually", is_flag),
    // The device's first-boot setup (language, network, time zone...).
    ("setup-complete", is_flag),
];

pub fn is_valid(key: &str, value: &str) -> bool {
    KEYS.iter().any(|(name, check)| *name == key && check(value))
}

#[derive(Debug, Clone)]
pub struct DeviceSettings {
    path: PathBuf,
}

impl DeviceSettings {
    /// `$GAMEPADD_STATE_DIR`, else `$SNAP_COMMON`, else
    /// `/var/lib/gamepadd` - the same base as the PIN store.
    pub fn system() -> Self {
        let base = std::env::var_os("GAMEPADD_STATE_DIR")
            .or_else(|| std::env::var_os("SNAP_COMMON"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/var/lib/gamepadd"));
        Self::at(base.join(FILE_NAME))
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every valid entry in the file; anything else in it is ignored.
    pub fn load(&self) -> BTreeMap<String, String> {
        parse(&fs::read_to_string(&self.path).unwrap_or_default())
    }

    pub fn set(&self, key: &str, value: &str) -> std::io::Result<()> {
        if !is_valid(key, value) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("not a device setting: {key}={value}")));
        }
        let mut all = self.load();
        all.insert(key.to_string(), value.to_string());
        write_public(&self.path, &serialize(&all))
    }
}

pub fn parse(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.trim().split_once('='))
        .filter(|(key, value)| is_valid(key, value))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

fn serialize(all: &BTreeMap<String, String>) -> String {
    all.iter().map(|(key, value)| format!("{key}={value}\n")).collect()
}

fn write_public(path: &Path, contents: &str) -> std::io::Result<()> {
    let dir = path.parent().expect("settings path has a parent");
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_keys_and_values() {
        assert!(is_valid("display-layout", "performance"));
        assert!(!is_valid("display-layout", ""));
        assert!(!is_valid("display-layout", "a b"));
        assert!(!is_valid("display-layout", "../../etc"));
        assert!(is_valid("ui-scale", "1.75"));
        assert!(is_valid("ui-scale", "2"));
        assert!(!is_valid("ui-scale", "0"));
        assert!(!is_valid("ui-scale", "9"));
        assert!(!is_valid("ui-scale", "1.5x"));
        assert!(!is_valid("ui-scale", ""));
        assert!(is_valid("setup-complete", "true"));
        assert!(!is_valid("setup-complete", "yes"));
        assert!(!is_valid("language", "fr"));
    }

    #[test]
    fn set_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("gamepadd-device-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = DeviceSettings::at(dir.join(FILE_NAME));
        assert!(store.load().is_empty());
        store.set("display-layout", "performance").unwrap();
        store.set("setup-complete", "true").unwrap();
        store.set("display-layout", "default").unwrap();
        assert!(store.set("display-layout", "x\ny=1").is_err());
        let all = store.load();
        assert_eq!(all.get("display-layout").map(String::as_str), Some("default"));
        assert_eq!(all.get("setup-complete").map(String::as_str), Some("true"));
        assert_eq!(all.len(), 2);
        let mode = fs::metadata(store.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_skips_junk() {
        let all = parse("display-layout=performance\nnonsense\nlanguage=fr\nsetup-complete=maybe\n");
        assert_eq!(all.len(), 1);
    }
}
