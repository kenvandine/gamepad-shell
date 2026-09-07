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

/// Layout names are the technical keys from the compositor's own config
/// file (data/gamepad-compositor.display); this is purely
/// cosmetic so the picker does not just show raw YAML keys. Anything not
/// listed here still shows up, titlecased, so a layout added later
/// without a matching entry here degrades instead of disappearing.
///
/// "default"'s description deliberately does not name a scale percentage
/// - the Display Scale picker above (SCALE_PRESETS/apply_scale()) rewrites
/// this layout's actual scale independently of which layout tile is
/// "current" here, so a hardcoded number would go stale the moment
/// someone picks anything but 150%.
const KNOWN_LAYOUTS: &[(&str, &str, &str)] = &[
    ("default", "Recommended", "Native resolution \u{2014} scale set above"),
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
/// in sync with data/gamepad-compositor.display.
pub fn known_layout_names() -> impl Iterator<Item = &'static str> {
    KNOWN_LAYOUTS.iter().map(|(name, _, _)| *name)
}

/// Writes `name` to `$XDG_STATE_HOME/gamepad-shell/display-layout`.
pub fn persist_choice(name: &str) -> std::io::Result<()> {
    let dir = glib::user_state_dir().join("gamepad-shell");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("display-layout"), name)
}

/// The Settings > Display scale picker's fixed choices: literal `scale:`
/// value paired with its percentage label. A scale change never goes
/// through a "display-select"-style control-socket message the way a
/// layout choice does - only the layout literally named "default" is
/// known to actually enable the panel on real hardware (see
/// [[display-layout-decision]] and data/gamepad-compositor.display's own
/// header), so switching to a differently-named scale-only layout was
/// already tried once and reverted. Instead this rewrites the `scale:`
/// value inside whichever layout is already active, in place, in the
/// live per-user config file - the same file-watch mechanism that file's
/// header documents Mir using for live mode changes.
pub const SCALE_PRESETS: &[(&str, &str)] = &[("1", "100%"), ("1.5", "150%"), ("1.75", "175%"), ("2", "200%")];

/// Where miral's own DisplayConfiguration reads/writes the per-user
/// override - not exposed by its API (only list_layouts()/select_layout()/
/// layout_option()), so this mirrors data/gamepad-session.in's identical
/// resolution by hand. glib::user_config_dir() already applies the same
/// XDG_CONFIG_HOME-with-$HOME/.config-fallback rule that script uses.
pub fn display_config_path() -> std::path::PathBuf {
    glib::user_config_dir().join("gamepad-compositor.display")
}

/// Finds `layout`'s YAML block: `lines[start]` is the "  <layout>:" key
/// line itself, `[start+1, end)` is everything nested under it (interior
/// lines are indented >= 4 spaces; the block ends at the next non-blank
/// line indented less than that, i.e. a sibling layout key, or EOF).
fn layout_block(lines: &[&str], layout: &str) -> Option<(usize, usize)> {
    let key = format!("  {layout}:");
    let start = lines.iter().position(|line| *line == key)?;

    let end = lines[start + 1..]
        .iter()
        .position(|line| {
            let indent = line.len() - line.trim_start_matches(' ').len();
            !line.trim().is_empty() && indent < 4
        })
        .map(|offset| start + 1 + offset)
        .unwrap_or(lines.len());

    Some((start, end))
}

/// Rewrites every "scale: <n>" line inside `layout`'s YAML block to
/// `scale`, preserving each line's own indentation and anything after the
/// numeric value (a trailing comment, mainly). Returns `None` if `layout`
/// isn't present in `content` at all. A same-shaped, independently-tested
/// twin of this lives in compositor/main.cpp's rewrite_layout_scale(), for
/// the first-boot default-scale seed - duplicated rather than shared
/// since nothing else in this project links C++ and Rust code together.
pub fn rewrite_layout_scale(content: &str, layout: &str, scale: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().collect();
    let (start, end) = layout_block(&lines, layout)?;

    let mut out: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
    for line in out.iter_mut().take(end).skip(start + 1) {
        let trimmed = line.trim_start();
        let indent_len = line.len() - trimmed.len();
        let Some(rest) = trimmed.strip_prefix("scale:") else { continue };

        let after = rest.trim_start();
        let value_len = after.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(after.len());
        let trailing = &after[value_len..];
        let indent = &line[..indent_len];
        *line = format!("{indent}scale: {scale}{trailing}");
    }

    Some(out.join("\n"))
}

/// The first "scale:" value found inside `layout`'s YAML block, if any -
/// used to mark which Settings > Display scale tile is "current" without
/// needing the compositor to track or report scale itself.
pub fn read_layout_scale(content: &str, layout: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().collect();
    let (start, end) = layout_block(&lines, layout)?;

    lines[start + 1..end].iter().find_map(|line| {
        let rest = line.trim_start().strip_prefix("scale:")?;
        let after = rest.trim_start();
        let value_len = after.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(after.len());
        Some(after[..value_len].to_string())
    })
}

/// Reads the live per-user display config and returns `layout`'s current
/// scale, or `None` if the file is unreadable or doesn't have that layout
/// yet (e.g. the compositor hasn't reported a "display-current" for it).
pub fn current_scale(layout: &str) -> Option<String> {
    let content = std::fs::read_to_string(display_config_path()).ok()?;
    read_layout_scale(&content, layout)
}

/// Rewrites `layout`'s scale to `scale` in the live per-user display
/// config and saves it - takes effect immediately, no restart, since Mir
/// watches this file while running (see that file's own header comment).
/// Errors if the file can't be read/written, or `layout` isn't in it.
pub fn apply_scale(layout: &str, scale: &str) -> std::io::Result<()> {
    let path = display_config_path();
    let content = std::fs::read_to_string(&path)?;
    let rewritten = rewrite_layout_scale(&content, layout, scale).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, format!("layout {layout:?} not found in {}", path.display()))
    })?;
    std::fs::write(&path, rewritten)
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

    /// Shaped like the packaged data/gamepad-compositor.display: two
    /// layouts, one output each, no disconnected placeholders.
    const PACKAGED_STYLE: &str = "\
layouts:
  default:
    cards:
    - card-id: 0
      Virtual-1:
        state: enabled
        mode: 1920x1200@59.9
        position: [0, 0]
        orientation: normal
        scale: 1.5
        group: 0

  compact:
    cards:
    - card-id: 0
      Virtual-1:
        state: enabled
        mode: 1920x1200@59.9
        position: [0, 0]
        orientation: normal
        scale: 1
        group: 0";

    /// Shaped like a real device's miral-auto-generated file: a
    /// `default` layout with one enabled real connector plus disconnected
    /// placeholders that have no `scale:` line at all, and a second
    /// `side_by_side` layout after it.
    const DEVICE_STYLE: &str = "\
layouts:
  default:
    cards:
    - card-id: 0
      eDP-1:
        state: enabled
        mode: 1920x1080@120.0
        position: [0, 0]
        orientation: normal
        scale: 1
        group: 0

      DisplayPort-1:
        # (disconnected)

      DisplayPort-2:
        # (disconnected)


  side_by_side:
    cards:
    - card-id: 0
      eDP-1:
        state: enabled
        mode: 1920x1080@120.0
        position: [0, 0]
        orientation: normal
        scale: 1
        group: 0";

    #[test]
    fn rewrite_layout_scale_changes_only_the_named_layout() {
        let rewritten = rewrite_layout_scale(PACKAGED_STYLE, "default", "2").unwrap();
        assert_eq!(read_layout_scale(&rewritten, "default").as_deref(), Some("2"));
        // `compact` must be untouched.
        assert_eq!(read_layout_scale(&rewritten, "compact").as_deref(), Some("1"));
    }

    #[test]
    fn rewrite_layout_scale_last_layout_in_file() {
        let rewritten = rewrite_layout_scale(PACKAGED_STYLE, "compact", "1.75").unwrap();
        assert_eq!(read_layout_scale(&rewritten, "compact").as_deref(), Some("1.75"));
        assert_eq!(read_layout_scale(&rewritten, "default").as_deref(), Some("1.5"));
    }

    #[test]
    fn rewrite_layout_scale_unknown_layout_returns_none() {
        assert!(rewrite_layout_scale(PACKAGED_STYLE, "nonexistent", "2").is_none());
    }

    #[test]
    fn rewrite_layout_scale_skips_disconnected_outputs_and_sibling_layout() {
        let rewritten = rewrite_layout_scale(DEVICE_STYLE, "default", "1.5").unwrap();
        assert_eq!(read_layout_scale(&rewritten, "default").as_deref(), Some("1.5"));
        // side_by_side is a sibling layout and must stay at its own value.
        assert_eq!(read_layout_scale(&rewritten, "side_by_side").as_deref(), Some("1"));
        // Disconnected placeholders have no scale line to begin with, and
        // must not gain one.
        assert!(!rewritten.contains("DisplayPort-1:\n        scale"));
    }

    #[test]
    fn read_layout_scale_unknown_layout_returns_none() {
        assert!(read_layout_scale(PACKAGED_STYLE, "nonexistent").is_none());
    }
}
