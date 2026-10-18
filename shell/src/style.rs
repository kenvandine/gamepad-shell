// Gamepad Shell - CSS loading and the shell's own client-side UI scale
//
// The compositor's output scale is pinned at native/1 (see
// data/gamepad-compositor.display's header and
// settings_display::SCALE_PRESETS' doc comment) so a fullscreen game's
// buffer stays exactly the display's own pixel size - a requirement of
// compositor/main.cpp's MIR_SERVER_BYPASS optimization. That leaves the
// shell's own legibility on a handheld panel with nothing to provide it,
// since it used to come for free from the compositor scaling every
// client uniformly. scale_css() is the replacement: it rewrites style.css's
// own `px` values by settings_display::current_ui_scale() before handing
// it to GTK, so only the shell's chrome grows - every other client,
// games included, is untouched.
//
// In its own lib module (not main.rs) so settings_display_ui.rs's
// on_scale_clicked() can call reload_style() directly after persisting a
// new choice - main.rs and settings_display_ui.rs are separate crates
// (the binary and this lib), and only code in this lib is reachable from
// both.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gtk4 as gtk;

use crate::settings_display::current_ui_scale;

/// Compile-time default; see app_catalog.rs's identical constant for the
/// packaging-relocation reasoning (wrong inside a snap's mount
/// namespace, so GAMEPAD_PKGDATADIR always wins when set).
const PKGDATADIR: &str = "/usr/share/gamepad-shell";

/// Installed path first, falling back to the source tree so `cargo run`/
/// run-nested.sh keep working without an install step.
fn style_css_path() -> std::path::PathBuf {
    let pkgdatadir = match std::env::var_os("GAMEPAD_PKGDATADIR") {
        Some(dir) => std::path::PathBuf::from(dir),
        None => std::path::PathBuf::from(PKGDATADIR),
    };
    let installed = pkgdatadir.join("style.css");
    if installed.exists() {
        return installed;
    }
    std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/style.css"))
}

/// Rewrites every bare `<digits>[.<digits>]px` value in `css` by `scale`,
/// rounding to the nearest pixel. Hand-rolled instead of pulling in the
/// `regex` crate: this project vendors every Cargo dependency for
/// offline builds (see Cargo.toml/vendor/), so a new dependency means
/// also updating vendor/ - not worth it for one small text transform.
/// Anything not immediately followed by "px" (percentages, opacities,
/// font-weights, hex colours, ...) is left exactly as it was.
fn scale_css(css: &str, scale: f64) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if !c.is_ascii_digit() {
            out.push(c);
            continue;
        }

        let mut end = start + c.len_utf8();
        while let Some(&(idx, ch)) = chars.peek() {
            if ch.is_ascii_digit() || ch == '.' {
                end = idx + ch.len_utf8();
                chars.next();
            } else {
                break;
            }
        }

        if css[end..].starts_with("px") {
            let number: f64 = css[start..end].parse().unwrap_or(0.0);
            out.push_str(&((number * scale).round() as i64).to_string());
            out.push_str("px");
            chars.next(); // 'p'
            chars.next(); // 'x'
        } else {
            out.push_str(&css[start..end]);
        }
    }
    out
}

thread_local! {
    // GTK is single-threaded, so this is really just a plain static with
    // deferred initialisation (CssProvider::new() needs a GTK main loop
    // already running). Kept around so reload_style() can update it in
    // place - GtkCssProvider re-applies its styling to every widget using
    // it as soon as load_from_string() runs again, no remove/re-add
    // dance needed.
    static STYLE_PROVIDER: gtk::CssProvider = gtk::CssProvider::new();
}

fn apply_current_scale(provider: &gtk::CssProvider) {
    let scale: f64 = current_ui_scale().parse().unwrap_or(1.0);
    let css = std::fs::read_to_string(style_css_path()).unwrap_or_default();
    let css = crate::theme::apply_colors(&css, &crate::theme::current().colors);
    let css = if scale != 1.0 { scale_css(&css, scale) } else { css };
    provider.load_from_data(&css);
}

/// Loads style.css, scaled by the shell's own persisted UI scale, and
/// installs it as the application-priority style provider. Call once at
/// startup.
pub fn load_style() {
    STYLE_PROVIDER.with(|provider| {
        apply_current_scale(provider);
        gtk::style_context_add_provider_for_display(
            &gtk::gdk::Display::default().expect("no default display"),
            provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
}

/// Re-reads the shell's persisted UI scale and re-applies style.css -
/// call after settings_display::persist_ui_scale() so a Settings >
/// Display scale change is visible immediately, no restart.
pub fn reload_style() {
    STYLE_PROVIDER.with(apply_current_scale);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_css_leaves_default_scale_unchanged_in_spirit() {
        assert_eq!(scale_css("border: 2px solid red;", 1.0), "border: 2px solid red;");
    }

    #[test]
    fn scale_css_scales_px_values_only() {
        let input = "margin: 4px 8.5px; opacity: 0.5; border-radius: 50%; z-index: 2;";
        let scaled = scale_css(input, 2.0);
        assert_eq!(scaled, "margin: 8px 17px; opacity: 0.5; border-radius: 50%; z-index: 2;");
    }

    #[test]
    fn scale_css_rounds_to_nearest_pixel() {
        // 5px * 1.5 = 7.5, rounds to 8.
        assert_eq!(scale_css("width: 5px;", 1.5), "width: 8px;");
    }

    #[test]
    fn scale_css_handles_fractional_scale_down() {
        assert_eq!(scale_css("width: 10px;", 0.5), "width: 5px;");
    }
}
