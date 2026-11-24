// Whether more than one app may run at once.
//
// Set per device by the OEM: `snap set gamepad-shell multi-app=true|false`
// on Core (data/gamepad-session.in reads it through `snapctl` and exports
// it as GAMEPAD_MULTI_APP), or GAMEPAD_MULTI_APP in
// /etc/gamepad-shell/session.conf on classic. The compositor reads the same
// variable (compositor/window_manager.cpp) to drop its own switcher
// shortcuts.
//
// Off (the default) is a single-app console experience: the task switcher
// is unreachable by every route (Guide hold, Alt-Tab, left-edge swipe,
// Start/Select), and launching a second app from Home first asks to close
// the one already running.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::OnceLock;

pub const ENV_VAR: &str = "GAMEPAD_MULTI_APP";

/// Accepts the usual boolean spellings; anything else, including unset,
/// means single-app.
pub fn parse(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on"
        )
    })
}

/// Read once: the setting only takes effect on the next session start.
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| parse(std::env::var(ENV_VAR).ok().as_deref()))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn defaults_to_single_app() {
        assert!(!parse(None));
        assert!(!parse(Some("")));
        assert!(!parse(Some("garbage")));
        assert!(!parse(Some("false")));
    }

    #[test]
    fn accepts_true_spellings() {
        for value in ["true", "TRUE", " 1 ", "yes", "on"] {
            assert!(parse(Some(value)), "{value:?}");
        }
    }
}
