// Ubuntu Handheld Shell - Settings: Display page
//
// Lists the named display layouts the compositor's own display-config
// file offers and lets the user pick one via a "display-select"
// control-socket message. This module currently covers the pure
// label/description lookup and persisted-choice logic that
// tests/unit/test-hh-settings-display.c pinned in the C version; the
// live GTK4 widget is wired in later.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

/// Layout names are the technical keys from the compositor's own config
/// file (data/ubuntu-handheld-compositor.display); this is purely
/// cosmetic so the picker does not just show raw YAML keys. Anything not
/// listed here still shows up, titlecased, so a layout added later
/// without a matching entry here degrades instead of disappearing.
const KNOWN_LAYOUTS: &[(&str, &str, &str)] = &[
    ("default", "Recommended", "Native resolution, 150% scale"),
    ("compact", "Compact", "Native resolution, 100% scale"),
    ("performance", "Performance", "1280\u{d7}800, 100% scale"),
];

pub fn layout_label(name: &str) -> &str {
    KNOWN_LAYOUTS
        .iter()
        .find(|(known, _, _)| *known == name)
        .map(|(_, label, _)| *label)
        .unwrap_or(name)
}

pub fn layout_description(name: &str) -> Option<&'static str> {
    KNOWN_LAYOUTS.iter().find(|(known, _, _)| *known == name).map(|(_, _, description)| *description)
}

/// `known_layouts`'s names, for tests/tooling that check this table stays
/// in sync with data/ubuntu-handheld-compositor.display.
pub fn known_layout_names() -> impl Iterator<Item = &'static str> {
    KNOWN_LAYOUTS.iter().map(|(name, _, _)| *name)
}

/// Writes `name` to `$XDG_STATE_HOME/ubuntu-handheld-shell/display-layout`.
pub fn persist_choice(name: &str) -> std::io::Result<()> {
    let dir = glib::user_state_dir().join("ubuntu-handheld-shell");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("display-layout"), name)
}

#[cfg(test)]
fn persisted_choice_path() -> std::path::PathBuf {
    glib::user_state_dir().join("ubuntu-handheld-shell/display-layout")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_label_known_names() {
        assert_eq!(layout_label("default"), "Recommended");
        assert_eq!(layout_label("compact"), "Compact");
        assert_eq!(layout_label("performance"), "Performance");
    }

    #[test]
    fn layout_label_unknown_name_falls_back_to_raw_name() {
        assert_eq!(layout_label("some-future-layout"), "some-future-layout");
    }

    #[test]
    fn layout_description_known_and_unknown_names() {
        assert!(layout_description("default").is_some());
        assert!(layout_description("compact").is_some());
        assert!(layout_description("performance").is_some());
        assert!(layout_description("some-future-layout").is_none());
    }

    #[test]
    fn persist_choice_round_trip() {
        let root = std::env::temp_dir().join(format!("hh-settings-display-rs-test-{}", std::process::id()));
        std::env::set_var("XDG_STATE_HOME", &root);

        persist_choice("performance").unwrap();
        assert_eq!(std::fs::read_to_string(persisted_choice_path()).unwrap(), "performance");

        // A later choice overwrites, it does not append.
        persist_choice("default").unwrap();
        assert_eq!(std::fs::read_to_string(persisted_choice_path()).unwrap(), "default");
    }

    #[test]
    fn known_layouts_matches_display_config() {
        let display_config_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/ubuntu-handheld-compositor.display");
        let contents = std::fs::read_to_string(display_config_path).unwrap();

        let mut config_names = Vec::new();
        let mut in_layouts = false;
        for line in contents.lines() {
            if line == "layouts:" {
                in_layouts = true;
                continue;
            }
            if !in_layouts {
                continue;
            }
            if !line.is_empty() && !line.starts_with(' ') {
                break;
            }
            if line.starts_with("  ") && !line.starts_with("   ") {
                if let Some(name) = line.trim().strip_suffix(':') {
                    config_names.push(name.to_string());
                }
            }
        }

        let known: Vec<&str> = known_layout_names().collect();

        // Deliberately a strict match, not just "known subset of config":
        // known_layouts exists so the picker has cosmetic label/
        // description text for every layout the compositor actually
        // offers, and a config layout with no matching entry would show
        // up with a raw YAML key as its title (see layout_label()'s
        // fallback) - the drift this check exists to catch.
        assert_eq!(config_names.len(), known.len());
        for name in &config_names {
            assert!(known.contains(&name.as_str()), "known_layouts missing {name:?}");
        }
    }
}
