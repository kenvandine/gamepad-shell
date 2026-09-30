// Gamepad Shell - translation helpers
//
// GNU gettext catalogs (po/*.po, compiled to
// <localedir>/<lang>/LC_MESSAGES/gamepad-shell.mo), looked up through
// GLib's g_dgettext family - already linked, so this needs no extra
// crate (the build is offline from vendor/, see .cargo/config.toml).
// Only bindtextdomain()/bind_textdomain_codeset() come straight from
// glibc's built-in libintl, declared by hand below since the libc crate
// does not bind them.
//
// Conventions (checked by tools/check-i18n.py, extracted by po/meson.build):
// * gettext("...") for plain strings, pgettext("ctx", "...") where the
//   same English word needs different translations (OSK keycaps use
//   the "keycap" context), ngettext("...", "...", n) for counts.
// * N_("...") marks a string in a `const`/`static` table for
//   extraction without translating it - call gettext() on it where the
//   widget is built.
// * Never format!() user-visible text: translators need to reorder
//   words. Use named placeholders with fmt():
//   fmt(&gettext("Connected to {name}"), &[("name", &ssid)]).
// * Put a "// TRANSLATORS:" comment right above a call whose meaning is
//   not obvious from the English alone.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::ffi::CString;
use std::fmt::Display;
use std::os::raw::c_char;
use std::path::PathBuf;

pub const DOMAIN: &str = "gamepad-shell";

extern "C" {
    fn bindtextdomain(domainname: *const c_char, dirname: *const c_char) -> *mut c_char;
    fn bind_textdomain_codeset(domainname: *const c_char, codeset: *const c_char) -> *mut c_char;
}

/// Where the compiled catalogs live: `GAMEPAD_LOCALEDIR` (set by
/// tools/run-nested.sh-style dev setups pointing at a build tree), then
/// the snap's own copy, then the system one.
pub fn locale_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("GAMEPAD_LOCALEDIR").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(snap) = std::env::var_os("SNAP").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(snap).join("usr/share/locale");
    }
    PathBuf::from("/usr/share/locale")
}

/// Binds the text domain to `locale_dir()`. Call once from main(),
/// after the locale environment is final and before any widget is
/// built. Harmless to skip (tests, the visual harness): every lookup
/// then just returns the English source string.
pub fn init() {
    let domain = CString::new(DOMAIN).expect("no NUL in domain");
    let Ok(dir) = CString::new(locale_dir().into_os_string().into_encoded_bytes()) else {
        return;
    };
    let codeset = CString::new("UTF-8").expect("no NUL in codeset");
    // SAFETY: all three are valid NUL-terminated strings that outlive
    // the calls; glibc copies them.
    unsafe {
        bindtextdomain(domain.as_ptr(), dir.as_ptr());
        bind_textdomain_codeset(domain.as_ptr(), codeset.as_ptr());
    }
}

/// Selects the locale from the environment for every category.
///
/// If the requested locale's data is not installed (common on Ubuntu
/// Core, which ships only C.UTF-8), glibc leaves the process in the
/// plain "C" locale - and GNU gettext ignores `LANGUAGE` entirely
/// under "C". Falling back to C.UTF-8 keeps `LANGUAGE`-driven UI
/// translation working even then; only number/date formatting stays
/// untranslated.
pub fn set_locale_from_env() {
    // SAFETY: setlocale is called on the main thread before any other
    // thread exists (see main()), with valid NUL-terminated strings.
    unsafe {
        let empty = CString::default();
        if nix::libc::setlocale(nix::libc::LC_ALL, empty.as_ptr()).is_null() {
            let fallback = CString::new("C.UTF-8").expect("no NUL");
            nix::libc::setlocale(nix::libc::LC_ALL, fallback.as_ptr());
            tracing::info!(lang = ?std::env::var_os("LANG"), "locale data not installed; UI translation only");
        }
    }
}

pub fn gettext(msgid: &str) -> String {
    glib::dgettext(Some(DOMAIN), msgid).into()
}

/// A string whose meaning depends on `context`, e.g.
/// `pgettext("keycap", "Enter")` for the key versus the verb.
pub fn pgettext(context: &str, msgid: &str) -> String {
    glib::dpgettext2(Some(DOMAIN), context, msgid).into()
}

/// The singular or plural form for `n`, per the target language's own
/// plural rules. Both forms usually contain a `{count}` placeholder for
/// fmt().
pub fn ngettext(singular: &str, plural: &str, n: u64) -> String {
    let n = std::os::raw::c_ulong::try_from(n).unwrap_or(std::os::raw::c_ulong::MAX);
    glib::dngettext(Some(DOMAIN), singular, plural, n).into()
}

/// Marks a string in a `const` table for extraction without
/// translating it - translate with gettext() where it is displayed.
#[allow(non_snake_case)]
pub const fn N_(msgid: &'static str) -> &'static str {
    msgid
}

/// Replaces each `{name}` in `template` with its value from `args`.
/// Named rather than positional so a translation can reorder them.
/// Unknown placeholders are left as they are, and `{{`/`}}` produce
/// literal braces.
pub fn fmt(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find(['{', '}']) {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if tail.starts_with('{') {
            if let Some(end) = tail.find('}') {
                let name = &tail[1..end];
                if let Some((_, value)) = args.iter().find(|(key, _)| *key == name) {
                    out.push_str(&value.to_string());
                    rest = &tail[end + 1..];
                    continue;
                }
            }
        }
        out.push_str(&tail[..1]);
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_substitutes_named_placeholders_in_any_order() {
        assert_eq!(fmt("Connected to {name}", &[("name", &"Home")]), "Connected to Home");
        assert_eq!(fmt("{b} then {a}", &[("a", &1), ("b", &2)]), "2 then 1");
        assert_eq!(fmt("{n} and {n}", &[("n", &"x")]), "x and x");
    }

    #[test]
    fn fmt_leaves_unknown_placeholders_and_escapes_braces() {
        assert_eq!(fmt("{missing} ok", &[]), "{missing} ok");
        assert_eq!(fmt("{{literal}} {v}", &[("v", &3)]), "{literal} 3");
        assert_eq!(fmt("unclosed {v", &[("v", &3)]), "unclosed {v");
        assert_eq!(fmt("ümlaut {v}…", &[("v", &"é")]), "ümlaut é…");
    }

    #[test]
    fn untranslated_lookups_return_the_source_string() {
        assert_eq!(gettext("Settings"), "Settings");
        assert_eq!(pgettext("keycap", "Enter"), "Enter");
        assert_eq!(ngettext("{count} app", "{count} apps", 1), "{count} app");
        assert_eq!(ngettext("{count} app", "{count} apps", 2), "{count} apps");
        assert_eq!(N_("About"), "About");
    }
}
