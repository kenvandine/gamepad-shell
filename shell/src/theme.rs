// Gamepad Shell - OEM theming
//
// A theme is a directory <pkgdatadir>/themes/<name>/ holding a theme.conf
// (and optionally a wallpaper). The active theme is chosen at startup, never
// from the running shell, so an OEM can pick it from the gadget snap:
//
//   defaults:
//     <gamepad-shell snap id>:
//       theme: dell
//
// (or `snap set gamepad-shell theme=dell`). Outside a snap, or for
// development, the GAMEPAD_THEME environment variable takes precedence.
// Unknown/invalid names fall back to the "ubuntu" default.
//
// theme.conf is a minimal INI-style file:
//
//   ; comments start with ';' or '# ' (a bare '#' starts a colour key)
//   brand = Dell                  (replaces "Ubuntu" in user-visible text)
//   wallpaper = wallpaper.png     (relative to the theme directory)
//   [colors]
//   #E95420 = #0076CE             (style.css hex colour -> theme colour)
//
// Colours are rewritten in style.css before GTK parses it, so every
// hard-coded palette value (and @define-color) can be re-skinned without
// the stylesheet knowing about themes.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const PKGDATADIR: &str = "/usr/share/gamepad-shell";
pub const DEFAULT_THEME: &str = "ubuntu";
const DEFAULT_BRAND: &str = "Ubuntu";

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub brand: String,
    pub wallpaper: Option<PathBuf>,
    pub colors: HashMap<String, String>,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            name: DEFAULT_THEME.into(),
            brand: DEFAULT_BRAND.into(),
            wallpaper: None,
            colors: HashMap::new(),
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn normalize_hex(value: &str) -> Option<String> {
    let v = value.trim();
    let digits = v.strip_prefix('#')?;
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", digits.to_ascii_uppercase()))
}

/// Parses theme.conf text; `dir` resolves the relative wallpaper path.
pub fn parse(name: &str, text: &str, dir: &Path) -> Theme {
    let mut theme = Theme { name: name.into(), ..Theme::default() };
    let mut in_colors = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with("# ") || line == "#" {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_colors = section.trim() == "colors";
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        if in_colors {
            if let (Some(from), Some(to)) = (normalize_hex(key), normalize_hex(value)) {
                theme.colors.insert(from, to);
            }
        } else if key == "brand" && !value.is_empty() {
            theme.brand = value.into();
        } else if key == "wallpaper" && !value.is_empty() {
            theme.wallpaper = Some(dir.join(value));
        }
    }
    theme
}

/// Replaces every `#RRGGBB` in `css` that the theme remaps.
pub fn apply_colors(css: &str, colors: &HashMap<String, String>) -> String {
    if colors.is_empty() {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(pos) = rest.find('#') {
        out.push_str(&rest[..pos]);
        let candidate = rest.get(pos..pos + 7);
        let after_ok = rest
            .get(pos + 7..)
            .and_then(|r| r.chars().next())
            .map_or(true, |c| !c.is_ascii_hexdigit());
        match candidate.and_then(normalize_hex).filter(|_| after_ok).and_then(|k| colors.get(&k)) {
            Some(to) => {
                out.push_str(to);
                rest = &rest[pos + 7..];
            }
            None => {
                out.push('#');
                rest = &rest[pos + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn pkgdatadir() -> PathBuf {
    std::env::var_os("GAMEPAD_PKGDATADIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(PKGDATADIR))
}

fn themes_dirs() -> Vec<PathBuf> {
    vec![
        pkgdatadir().join("themes"),
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../data/themes")),
    ]
}

/// GAMEPAD_THEME, else the snap's `theme` config option.
fn requested_name() -> Option<String> {
    if let Ok(name) = std::env::var("GAMEPAD_THEME") {
        if !name.trim().is_empty() {
            return Some(name.trim().to_string());
        }
    }
    std::env::var_os("SNAP_NAME")?;
    let output = std::process::Command::new("snapctl").args(["get", "theme"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn load_named(name: &str) -> Option<Theme> {
    if !valid_name(name) {
        return None;
    }
    for base in themes_dirs() {
        let dir = base.join(name);
        if let Ok(text) = std::fs::read_to_string(dir.join("theme.conf")) {
            return Some(parse(name, &text, &dir));
        }
    }
    None
}

fn load() -> Theme {
    let Some(name) = requested_name() else { return load_named(DEFAULT_THEME).unwrap_or_default() };
    load_named(&name).unwrap_or_else(|| {
        eprintln!("gamepad-shell: unknown theme {name:?}, using {DEFAULT_THEME}");
        load_named(DEFAULT_THEME).unwrap_or_default()
    })
}

/// The active theme, resolved once per process.
pub fn current() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(load)
}

/// Swaps the Ubuntu brand name in an (already translated) string for the
/// active theme's brand.
pub fn brand(text: &str) -> String {
    let brand = &current().brand;
    if brand == DEFAULT_BRAND {
        text.to_string()
    } else {
        text.replace(DEFAULT_BRAND, brand)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_brand_wallpaper_and_colors() {
        let t = parse(
            "x",
            "# c\n; d\nbrand = Dell\nwallpaper = w.png\n[colors]\n#e95420 = #0076ce\n#2C001E=#001A33\n",
            Path::new("/t/x"),
        );
        assert_eq!(t.brand, "Dell");
        assert_eq!(t.wallpaper, Some(PathBuf::from("/t/x/w.png")));
        assert_eq!(t.colors["#E95420"], "#0076CE");
        assert_eq!(t.colors["#2C001E"], "#001A33");
    }

    #[test]
    fn recolors_only_whole_mapped_hex_values() {
        let colors = HashMap::from([("#E95420".to_string(), "#0076CE".to_string())]);
        let css = "a { color: #E95420; b: #E954201; c: #FFFFFF; } #id { }";
        assert_eq!(
            apply_colors(css, &colors),
            "a { color: #0076CE; b: #E954201; c: #FFFFFF; } #id { }"
        );
    }

    #[test]
    fn rejects_path_like_theme_names() {
        assert!(valid_name("dell"));
        assert!(!valid_name("../x"));
        assert!(!valid_name(""));
    }
}
