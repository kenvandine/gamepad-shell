// Ubuntu Handheld Shell - apps with native gamepad support
//
// Desktop-file IDs of apps that handle raw gamepad input themselves (such
// as Steam) and should NOT receive the shell's keyboard/pointer emulation
// (D-pad -> arrow keys, A -> Enter, left stick -> pointer motion). All
// other apps default to receiving it. Direct port of the
// load_native_gamepad_list()/app_wants_keyboard_passthrough() half of
// shell/main.c - checks both native-gamepad.list and the older
// keyboard-passthrough.list name for the same file.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashSet;
use std::path::PathBuf;

/// Compile-time default; see app_catalog.rs's identical constant.
const PKGDATADIR: &str = "/usr/share/ubuntu-handheld-shell";

const LIST_NAMES: &[&str] = &["native-gamepad.list", "keyboard-passthrough.list"];

/// Direct port of load_native_gamepad_list()'s per-line parsing: blank
/// lines and `#`-comments are skipped, and every id is normalized to end
/// in `.desktop`.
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
    let candidate = glib::user_config_dir().join("ubuntu-handheld-shell").join(filename);
    if candidate.exists() {
        return Some(candidate);
    }

    for dir in glib::system_config_dirs() {
        let candidate = dir.join("ubuntu-handheld-shell").join(filename);
        if candidate.exists() {
            return Some(candidate);
        }
    }

    let candidate = PathBuf::from(PKGDATADIR).join(filename);
    if candidate.exists() {
        return Some(candidate);
    }

    None
}

/// Direct port of load_native_gamepad_list().
pub fn load_native_gamepad_ids() -> HashSet<String> {
    let mut ids = HashSet::new();

    for name in LIST_NAMES {
        let Some(path) = find_data_list(name) else { continue };
        let Ok(contents) = std::fs::read_to_string(&path) else { continue };
        ids.extend(parse_gamepad_list(&contents));
    }

    ids
}

/// Direct port of app_wants_keyboard_passthrough(): `app_id` is a desktop
/// file id (e.g. `"steam.desktop"`); apps in `ids` handle gamepad input
/// natively and do not want the emulation, everything else does. Matches
/// the C version's "no app id -> TRUE" default for a toplevel with no
/// resolvable `.desktop` entry.
pub fn wants_keyboard_passthrough(ids: &HashSet<String>, app_id: Option<&str>) -> bool {
    match app_id {
        Some(id) => !ids.contains(id),
        None => true,
    }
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
