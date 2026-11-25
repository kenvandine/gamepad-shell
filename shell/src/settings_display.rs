// Gamepad Shell - Settings: Display page
//
// Lists the named display layouts the compositor's own display-config
// file offers and lets the user pick one via a "display-select"
// control-socket message. This module covers the pure label/description
// lookup and persisted-choice logic; the live GTK4 widget built on top
// of it lives in settings_display_ui.rs.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::i18n::N_;

/// Layout names are the technical keys from the compositor's own config
/// file (data/gamepad-compositor.display); this is purely
/// cosmetic so the picker does not just show raw YAML keys. Anything not
/// listed here still shows up, titlecased, so a layout added later
/// without a matching entry here degrades instead of disappearing.
///
/// Every layout is native-resolution, scale 1 now (see SCALE_PRESETS'
/// own doc comment for why) - these descriptions used to also carry each
/// layout's Mir-level scale, which is no longer a meaningful distinction
/// between them.
const KNOWN_LAYOUTS: &[(&str, &str, &str)] = &[
    ("default", N_("Recommended"), N_("Native resolution")),
    ("performance", N_("Performance"), "1280\u{d7}800"),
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
/// in sync with data/gamepad-compositor.display.
pub fn known_layout_names() -> impl Iterator<Item = &'static str> {
    KNOWN_LAYOUTS.iter().map(|(name, _, _)| *name)
}

/// Remembers `name` as the device's display layout - device-wide since
/// player profiles (device_settings.rs), falling back to
/// `$XDG_STATE_HOME/gamepad-shell/display-layout` without gamepadd.
/// gamepad-session reads it back at the next session start.
pub fn persist_choice(name: &str) -> std::io::Result<()> {
    crate::device_settings::set_display_layout(name)
}

/// The Settings > Display scale picker's fixed choices: literal scale
/// factor paired with its percentage label.
///
/// This used to rewrite the compositor's own per-output `scale:` (Mir's
/// wl_output scale, broadcast identically to every client on that
/// output) - but that is exactly what compositor/main.cpp's
/// MIR_SERVER_BYPASS optimization needs pinned at native/1 to have any
/// chance of engaging for a fullscreen game (see that var's own comment,
/// and data/gamepad-compositor.display's header): bypass requires a
/// client's buffer to be an exact, unscaled match for the display's own
/// pixel rectangle, so scaling the *output* scales every client's
/// buffer, games included, and makes them all bypass-ineligible.
///
/// Wayland's output-scale model has no per-client equivalent, so keeping
/// games native while keeping the shell legible on a handheld panel held
/// at arm's length has to happen client-side instead: this now persists
/// a scale the shell applies only to its own CSS (main.rs's
/// load_style()/scale_css()), leaving the compositor's output scale, and
/// every other client's buffers, alone.
pub const SCALE_PRESETS: &[(&str, &str)] = &[("1", "100%"), ("1.5", "150%"), ("1.75", "175%"), ("2", "200%")];

/// Matches the old compositor-scale default (data/gamepad-compositor.display's
/// former header comment: Lenovo ships the Legion Go S at 200% Windows
/// scaling out of the box and recommends 150%) - without this, a fresh
/// install with no ui-scale file yet would render at 100% out of the box
/// until someone visits Settings > Display, a real legibility regression
/// from what the compositor-scale default used to give for free.
const DEFAULT_UI_SCALE: &str = "1.5";

fn ui_scale_path() -> std::path::PathBuf {
    glib::user_state_dir().join("gamepad-shell").join("ui-scale")
}

/// The shell's own persisted CSS scale factor, or `DEFAULT_UI_SCALE` if
/// none has been picked yet or the state file is unreadable.
pub fn current_ui_scale() -> String {
    std::fs::read_to_string(ui_scale_path())
        .ok()
        .map(|content| content.trim().to_string())
        .filter(|content| !content.is_empty())
        .unwrap_or_else(|| DEFAULT_UI_SCALE.to_string())
}

/// Persists `scale` as the shell's own CSS scale factor - takes effect
/// once the caller also re-runs main.rs's load_style().
pub fn persist_ui_scale(scale: &str) -> std::io::Result<()> {
    let path = ui_scale_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, scale)
}

#[cfg(test)]
fn persisted_choice_path() -> std::path::PathBuf {
    glib::user_state_dir().join("gamepad-shell/display-layout")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_label_known_names() {
        assert_eq!(layout_label("default"), "Recommended");
        assert_eq!(layout_label("performance"), "Performance");
    }

    #[test]
    fn layout_label_unknown_name_falls_back_to_raw_name() {
        assert_eq!(layout_label("some-future-layout"), "some-future-layout");
    }

    #[test]
    fn layout_description_known_and_unknown_names() {
        assert!(layout_description("default").is_some());
        assert!(layout_description("performance").is_some());
        assert!(layout_description("some-future-layout").is_none());
    }

    #[test]
    fn persist_choice_round_trip() {
        let root = std::env::temp_dir().join(format!("gp-settings-display-rs-test-{}", std::process::id()));
        std::env::set_var("XDG_STATE_HOME", &root);

        persist_choice("performance").unwrap();
        assert_eq!(std::fs::read_to_string(persisted_choice_path()).unwrap(), "performance");

        // A later choice overwrites, it does not append.
        persist_choice("default").unwrap();
        assert_eq!(std::fs::read_to_string(persisted_choice_path()).unwrap(), "default");
    }

    #[test]
    fn known_layouts_matches_display_config() {
        let display_config_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/gamepad-compositor.display");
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

    #[test]
    fn ui_scale_round_trip() {
        let root = std::env::temp_dir().join(format!("gp-settings-display-rs-scale-test-{}", std::process::id()));
        std::env::set_var("XDG_STATE_HOME", &root);

        // No state file yet: falls back to the default.
        assert_eq!(current_ui_scale(), DEFAULT_UI_SCALE);

        persist_ui_scale("1.5").unwrap();
        assert_eq!(current_ui_scale(), "1.5");

        // A later choice overwrites, it does not append.
        persist_ui_scale("2").unwrap();
        assert_eq!(current_ui_scale(), "2");
    }
}
