// Gamepad Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one thing btinputd remembers across reboots: on a handheld, whether
//! the user turned Bluetooth on (the default there is off - see
//! `formfactor`). Someone using Bluetooth audio expects it to still be on
//! after a restart. Stored as a one-word file in the daemon's state
//! directory (`STATE_DIRECTORY` from systemd, or `BTINPUTD_STATE_DIR` as
//! set by the snap launch wrapper); with neither set nothing is persisted.

use std::path::PathBuf;

const FILE: &str = "bluetooth-powered";

fn path() -> Option<PathBuf> {
    let dir = std::env::var_os("BTINPUTD_STATE_DIR").or_else(|| std::env::var_os("STATE_DIRECTORY"))?;
    // systemd may list several directories, colon separated.
    let dir = dir.to_string_lossy().split(':').next()?.to_string();
    (!dir.is_empty()).then(|| PathBuf::from(dir).join(FILE))
}

fn parse(contents: &str) -> Option<bool> {
    match contents.trim() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// The remembered choice, if one was ever saved.
pub fn load_powered() -> Option<bool> {
    parse(&std::fs::read_to_string(path()?).ok()?)
}

pub fn save_powered(on: bool) {
    let Some(path) = path() else { return };
    if let Err(error) = std::fs::write(&path, if on { "on\n" } else { "off\n" }) {
        tracing::warn!(%error, path = %path.display(), "could not remember the Bluetooth power setting");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_saved_values() {
        assert_eq!(parse("on\n"), Some(true));
        assert_eq!(parse("off"), Some(false));
        assert_eq!(parse(""), None);
        assert_eq!(parse("maybe"), None);
    }
}
