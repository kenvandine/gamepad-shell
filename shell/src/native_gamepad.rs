// Gamepad Shell - apps with native gamepad support
//
// Desktop-file IDs of apps that handle raw gamepad input themselves (such
// as Steam) and should NOT receive the shell's keyboard/pointer emulation
// (D-pad -> arrow keys, A -> Enter, left stick -> pointer motion). Snaps
// with the `joystick` interface connected read the pad themselves too and
// are left alone the same way (see wants_emulation()). All other apps
// default to receiving it. Checks both native-gamepad.list and the older
// keyboard-passthrough.list name for the same file.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashSet;
use std::path::PathBuf;

/// Compile-time default; see app_catalog.rs's identical constant.
const PKGDATADIR: &str = "/usr/share/gamepad-shell";

const LIST_NAMES: &[&str] = &["native-gamepad.list", "keyboard-passthrough.list"];

/// Per-line parsing: blank lines and `#`-comments are skipped, and every
/// id is normalized to end in `.desktop`.
pub fn parse_gamepad_list(contents: &str) -> Vec<String> {
    contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| if line.ends_with(".desktop") { line.to_string() } else { format!("{line}.desktop") })
        .collect()
}

/// Same XDG search order as app_catalog.rs's find_curated_list(), just
/// generalized to an arbitrary filename since this checks two.
fn find_data_list(filename: &str) -> Option<PathBuf> {
    let candidate = glib::user_config_dir().join("gamepad-shell").join(filename);
    if candidate.exists() {
        return Some(candidate);
    }

    for dir in glib::system_config_dirs() {
        let candidate = dir.join("gamepad-shell").join(filename);
        if candidate.exists() {
            return Some(candidate);
        }
    }

    let pkgdatadir = std::env::var_os("GAMEPAD_PKGDATADIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(PKGDATADIR));
    let candidate = pkgdatadir.join(filename);
    if candidate.exists() {
        return Some(candidate);
    }

    None
}

pub fn load_native_gamepad_ids() -> HashSet<String> {
    let mut ids = HashSet::new();

    for name in LIST_NAMES {
        let Some(path) = find_data_list(name) else { continue };
        let Ok(contents) = std::fs::read_to_string(&path) else { continue };
        ids.extend(parse_gamepad_list(&contents));
    }

    ids
}

/// `app_id` is a desktop file id (e.g. `"steam.desktop"`); apps in `ids`
/// handle gamepad input natively and do not want the emulation,
/// everything else does. Defaults to `true` (emulation wanted) for a
/// toplevel with no resolvable `.desktop` entry.
pub fn wants_keyboard_passthrough(ids: &HashSet<String>, app_id: Option<&str>) -> bool {
    match app_id {
        Some(id) => !ids.contains(id),
        None => true,
    }
}

/// Whether the app should get the keyboard/pointer emulation: not when
/// native-gamepad.list names it (see `wants_keyboard_passthrough()`), and
/// not when it is a snap (`snap`, its desktop entry's
/// `X-SnapInstanceName`) with the `joystick` interface connected - that
/// snap reads the pad itself, so the emulation would double its input: a
/// game's own left stick also moving the pointer, which a game that
/// captures the mouse turns into looking around, and A arriving as Enter
/// too.
pub fn wants_emulation(
    ids: &HashSet<String>,
    joystick_snaps: &HashSet<String>,
    app_id: Option<&str>,
    snap: Option<&str>,
) -> bool {
    wants_keyboard_passthrough(ids, app_id) && !snap.is_some_and(|snap| joystick_snaps.contains(snap))
}

/// Steam writes a `.desktop` shortcut for every game it installs whose
/// `Exec` just runs `steam steam://rungameid/<id>` (or the older
/// `steam://launch/<id>/...` form) - detecting that pattern identifies a
/// Steam game even though individual games are never listed by name in
/// native-gamepad.list themselves. Shared by app_catalog.rs (to
/// auto-surface installed Steam games in the grid) and main.rs (to route
/// a cold Steam launch through gamepadui mode, and to keep the Guide
/// button's plain tap out of our own Home toggle while one is running).
pub fn steam_uri_from_exec(exec: &str) -> Option<String> {
    exec.split_whitespace().find(|token| token.starts_with("steam://")).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ids_and_normalizes_suffix() {
        let contents = "steam.desktop\nretroarch\n";
        assert_eq!(parse_gamepad_list(contents), vec!["steam.desktop", "retroarch.desktop"]);
    }

    #[test]
    fn skips_blank_lines_and_comments() {
        let contents = "\n# a comment\n  \nsteam.desktop\n";
        assert_eq!(parse_gamepad_list(contents), vec!["steam.desktop"]);
    }

    #[test]
    fn trims_whitespace() {
        assert_eq!(parse_gamepad_list("  steam.desktop  \n"), vec!["steam.desktop"]);
    }

    #[test]
    fn listed_app_does_not_want_passthrough() {
        let mut ids = HashSet::new();
        ids.insert("steam.desktop".to_string());
        assert!(!wants_keyboard_passthrough(&ids, Some("steam.desktop")));
    }

    #[test]
    fn unlisted_app_wants_passthrough() {
        let ids = HashSet::new();
        assert!(wants_keyboard_passthrough(&ids, Some("firefox.desktop")));
    }

    #[test]
    fn no_app_id_wants_passthrough() {
        let ids = HashSet::new();
        assert!(wants_keyboard_passthrough(&ids, None));
    }

    #[test]
    fn snap_with_joystick_connected_does_not_want_emulation() {
        let ids = HashSet::new();
        let joystick_snaps = HashSet::from(["verdigris-protocol".to_string()]);
        assert!(!wants_emulation(
            &ids,
            &joystick_snaps,
            Some("verdigris-protocol_verdigris-protocol.desktop"),
            Some("verdigris-protocol")
        ));
    }

    #[test]
    fn snap_without_joystick_wants_emulation() {
        let ids = HashSet::new();
        let joystick_snaps = HashSet::from(["verdigris-protocol".to_string()]);
        assert!(wants_emulation(&ids, &joystick_snaps, Some("gamepad-2048_gamepad-2048.desktop"), Some("gamepad-2048")));
    }

    #[test]
    fn listed_app_does_not_want_emulation() {
        let ids = HashSet::from(["steam_steam.desktop".to_string()]);
        assert!(!wants_emulation(&ids, &HashSet::new(), Some("steam_steam.desktop"), Some("steam")));
    }

    #[test]
    fn app_that_is_not_a_snap_wants_emulation() {
        let joystick_snaps = HashSet::from(["firefox".to_string()]);
        assert!(wants_emulation(&HashSet::new(), &joystick_snaps, Some("firefox.desktop"), None));
    }

    #[test]
    fn detects_rungameid_exec() {
        assert_eq!(steam_uri_from_exec("steam steam://rungameid/220"), Some("steam://rungameid/220".to_string()));
    }

    #[test]
    fn detects_launch_exec_with_env_prefix() {
        assert_eq!(
            steam_uri_from_exec("env SteamDeck=1 /snap/bin/steam steam://launch/220/Dialog"),
            Some("steam://launch/220/Dialog".to_string())
        );
    }

    #[test]
    fn non_steam_exec_does_not_match() {
        assert_eq!(steam_uri_from_exec("firefox %U"), None);
    }
}
