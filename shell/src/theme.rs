// Gamepad Shell - OEM theming
//
// A theme is a directory holding a theme.conf (and optionally a wallpaper).
// Themes are provided by a content snap, e.g. gamepad-shell-acme, whose
// content slot (interface: content, content: gamepad-shell-theme) exposes a
// directory with theme.conf at its root. It is mounted at runtime at
// $SNAP/gamepad-theme through gamepad-shell's `theme` content plug, so there
// is no theme option to set: the theme is whatever the connected snap
// provides. Without one the built-in "ubuntu" theme applies.
//
// For development, GAMEPAD_THEME=<name> selects <pkgdatadir>/themes/<name>
// (or data/themes/<name> in the source tree) and GAMEPAD_THEME_DIR=<dir>
// selects an arbitrary theme directory. Both are read at startup only.
//
// theme.conf is a minimal INI-style file:
//
//   ; comments start with ';' or '# ' (a bare '#' starts a colour key)
//   brand = Acme                  (replaces "Ubuntu" in user-visible text)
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
/// Mount point of the theme content snap, relative to $SNAP; keep in sync
/// with the `theme` plug in snap/snapcraft.yaml.
const CONTENT_THEME_SUBDIR: &str = "gamepad-theme";
const CONTENT_THEME_NAME: &str = "content";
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

/// Directory a content snap's theme is mounted at inside this snap.
fn content_theme_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("GAMEPAD_THEME_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let snap = std::env::var_os("SNAP")?;
    Some(PathBuf::from(snap).join(CONTENT_THEME_SUBDIR))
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

fn load_dir(dir: &Path) -> Option<Theme> {
    let text = std::fs::read_to_string(dir.join("theme.conf")).ok()?;
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or(CONTENT_THEME_NAME);
    Some(parse(name, &text, dir))
}

fn load() -> Theme {
    let default = || load_named(DEFAULT_THEME).unwrap_or_default();
    if let Ok(name) = std::env::var("GAMEPAD_THEME") {
        let name = name.trim();
        if !name.is_empty() {
            return load_named(name).unwrap_or_else(|| {
                eprintln!("gamepad-shell: unknown theme {name:?}, using {DEFAULT_THEME}");
                default()
            });
        }
    }
    content_theme_dir().and_then(|dir| load_dir(&dir)).unwrap_or_else(default)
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
            "# c\n; d\nbrand = Acme\nwallpaper = w.png\n[colors]\n#e95420 = #0076ce\n#2C001E=#001A33\n",
            Path::new("/t/x"),
        );
        assert_eq!(t.brand, "Acme");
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
    fn loads_theme_from_directory() {
        let dir = std::env::temp_dir().join(format!("gp-theme-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("theme.conf"), "brand = Acme\n").unwrap();
        let t = load_dir(&dir).unwrap();
        assert_eq!(t.brand, "Acme");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(load_dir(&dir).is_none());
    }

    #[test]
    fn rejects_path_like_theme_names() {
        assert!(valid_name("acme"));
        assert!(!valid_name("../x"));
        assert!(!valid_name(""));
    }
}
