// Gamepad Shell - UI language
//
// The languages Settings > Language offers, and the one stored in
// com.ubuntu.Gamepad's `language` key ('' = the system default). The
// choice drives three things:
// * this process's own locale environment, applied by main() at startup
//   before any widget exists (apply_to_env()) - so a change takes effect
//   by re-executing the shell (restart_shell()), the same way main.rs
//   already re-execs itself for LD_PRELOAD;
// * the locale of every game and app launched afterwards. Direct
//   launches (the .deb) inherit this process's environment, but snap
//   launches go through snapd's userd and systemd-run, which use the
//   systemd user manager's environment instead - so the choice is also
//   sent to gamepadd's SetSessionLocale, which persists it system-wide
//   (localed) and pushes it into the running user manager where it can;
// * the on-screen keyboard: choosing a language enables and selects its
//   layout (and so its prediction dictionary), without disabling any
//   other layout.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::ffi::OsString;

use gio::prelude::*;

pub const KEY: &str = "language";

pub struct Language {
    /// The stored value and the gettext catalog name (po/LINGUAS).
    pub tag: &'static str,
    /// The language's own name for itself - never translated.
    pub name: &'static str,
    pub badge: &'static str,
    /// osk::layout id enabled and selected when this language is chosen.
    pub layout: &'static str,
    /// `LANG` for this process and everything launched from it.
    pub lang: &'static str,
    /// `LANGUAGE`: gettext's fallback chain, most specific first.
    pub language: &'static str,
}

pub const LANGUAGES: &[Language] = &[
    Language { tag: "en_US", name: "English (United States)", badge: "US", layout: "us", lang: "en_US.UTF-8", language: "en_US:en" },
    Language { tag: "en_GB", name: "English (United Kingdom)", badge: "GB", layout: "gb", lang: "en_GB.UTF-8", language: "en_GB:en" },
    Language { tag: "de", name: "Deutsch", badge: "DE", layout: "de", lang: "de_DE.UTF-8", language: "de_DE:de" },
    Language { tag: "es", name: "Español", badge: "ES", layout: "es", lang: "es_ES.UTF-8", language: "es_ES:es" },
    Language { tag: "fr", name: "Français", badge: "FR", layout: "fr", lang: "fr_FR.UTF-8", language: "fr_FR:fr" },
    Language { tag: "pt_BR", name: "Português (Brasil)", badge: "BR", layout: "br", lang: "pt_BR.UTF-8", language: "pt_BR:pt" },
];

pub fn by_tag(tag: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|language| language.tag == tag)
}

/// Every `LC_*` category, unset whenever a language is applied so a stale
/// value can never override `LANG`.
const LC_VARS: &[&str] = &[
    "LC_ALL",
    "LC_CTYPE",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_COLLATE",
    "LC_MONETARY",
    "LC_MESSAGES",
    "LC_PAPER",
    "LC_NAME",
    "LC_ADDRESS",
    "LC_TELEPHONE",
    "LC_MEASUREMENT",
    "LC_IDENTIFICATION",
];

/// Every variable a language choice touches: `LANG`, `LANGUAGE`, then
/// the `LC_*` categories.
fn locale_vars() -> impl Iterator<Item = &'static str> {
    ["LANG", "LANGUAGE"].into_iter().chain(LC_VARS.iter().copied())
}

/// Where apply_to_env() keeps each locale variable this process
/// inherited (GAMEPAD_ORIGINAL_LANG, ..._LC_TIME, ...), so a later
/// re-exec for "System default" can restore it rather than keep the
/// previous choice.
fn original_var(var: &str) -> String {
    format!("GAMEPAD_ORIGINAL_{var}")
}
const NONE_MARKER: &str = "\u{1}unset";

fn settings() -> Option<gio::Settings> {
    crate::gamepad_settings::settings().filter(|s| s.settings_schema().is_some_and(|schema| schema.has_key(KEY)))
}

thread_local! {
    /// Stands in for the key without an installed schema (development
    /// runs), like osk::prefs' in-memory fallback. Not persisted.
    static MEMORY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The stored choice, or `None` for the system default.
pub fn current() -> Option<&'static Language> {
    match settings() {
        Some(settings) => by_tag(&settings.string(KEY)),
        None => MEMORY.with(|memory| by_tag(&memory.borrow())),
    }
}

/// Stores `tag` ('' for the system default). Returns false if it could
/// not be stored.
pub fn set(tag: &str) -> bool {
    if !tag.is_empty() && by_tag(tag).is_none() {
        return false;
    }
    match settings() {
        Some(settings) => settings.set_string(KEY, tag).is_ok(),
        None => {
            MEMORY.with(|memory| *memory.borrow_mut() = tag.to_string());
            true
        }
    }
}

fn saved_original(var: &str, lookup: &impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
    match lookup(&original_var(var)) {
        Some(value) if value == NONE_MARKER => None,
        Some(value) => Some(value),
        None => lookup(var),
    }
}

fn env_lookup(var: &str) -> Option<OsString> {
    std::env::var_os(var)
}

/// `LANG` as it was before this shell applied any choice of its own -
/// what "System default" means for this session.
pub fn inherited_lang() -> Option<OsString> {
    saved_original("LANG", &env_lookup)
}

/// The environment changes for `language` (`None` = restore what was
/// inherited): variables to set, then variables to remove.
fn env_changes(
    language: Option<&Language>,
    lookup: &impl Fn(&str) -> Option<OsString>,
) -> (Vec<(&'static str, OsString)>, Vec<&'static str>) {
    let mut set = Vec::new();
    let mut unset = Vec::new();
    match language {
        Some(language) => {
            set.push(("LANG", OsString::from(language.lang)));
            set.push(("LANGUAGE", OsString::from(language.language)));
            unset.extend_from_slice(LC_VARS);
        }
        None => {
            for var in locale_vars() {
                match saved_original(var, lookup) {
                    Some(value) => set.push((var, value)),
                    None => unset.push(var),
                }
            }
        }
    }
    (set, unset)
}

/// Applies the stored language to this process's environment. Must run
/// in main() before any thread is started (setting environment
/// variables is not thread-safe) and before GTK initializes.
pub fn apply_to_env() {
    // Remember what was inherited, once, so it survives re-execs.
    for var in locale_vars() {
        let original = original_var(var);
        if std::env::var_os(&original).is_none() {
            let value = std::env::var_os(var).unwrap_or_else(|| OsString::from(NONE_MARKER));
            std::env::set_var(original, value);
        }
    }
    let (set, unset) = env_changes(current(), &env_lookup);
    for var in unset {
        std::env::remove_var(var);
    }
    for (var, value) in set {
        std::env::set_var(var, value);
    }
}

/// Replaces this process with a fresh copy of itself, so the whole UI
/// is rebuilt in the newly stored language. Same executable and PID, so
/// the compositor keeps recognizing it as the shell (see
/// compositor/main.cpp's is_our_shell()). Only returns on failure.
pub fn restart_shell() -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => return error,
    };
    tracing::info!(language = ?current().map(|l| l.tag), "restarting the shell to change language");
    std::process::Command::new(exe).args(std::env::args_os().skip(1)).exec()
}

/// Makes `language` the session-wide locale for games and apps launched
/// from now on, through gamepadd (see the module doc comment).
/// `done(applied_now)` is called on the main loop: true if running
/// sessions already pick it up, false if it only takes full effect
/// after the next restart (or gamepadd could not be reached).
pub fn set_session_locale(language: Option<&Language>, done: impl FnOnce(bool) + 'static) {
    let (lang, language) = language.map_or(("", ""), |l| (l.lang, l.language));
    let args = (lang, language).to_variant();
    gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |connection| {
        let connection = match connection {
            Ok(connection) => connection,
            Err(error) => {
                tracing::warn!(%error, "cannot reach the system bus to set the session locale");
                done(false);
                return;
            }
        };
        connection.call(
            Some("com.ubuntu.Gamepad.Daemon"),
            "/com/ubuntu/Gamepad/Daemon",
            "com.ubuntu.Gamepad.Daemon1",
            "SetSessionLocale",
            Some(&args),
            Some(glib::VariantTy::new("(b)").expect("valid type")),
            gio::DBusCallFlags::NONE,
            30_000,
            gio::Cancellable::NONE,
            move |result| match result {
                Ok(reply) => done(reply.get::<(bool,)>().is_some_and(|(live,)| live)),
                Err(error) => {
                    tracing::warn!(%error, "gamepadd SetSessionLocale failed");
                    done(false);
                }
            },
        );
    });
}

/// Called once at startup: if the stored choice is not what this session
/// was started with (the language was changed from a backup, an earlier
/// SetSessionLocale call failed, or "Restart Now" was skipped), sends it
/// to gamepadd again so the stored key stays the single source of truth.
/// The system default is always sent: the shell cannot tell whether an
/// explicit locale is still persisted system-wide, and gamepadd treats
/// the request as a no-op when nothing needs restoring.
pub fn sync_session_locale() {
    let language = current();
    if let Some(language) = language {
        if inherited_lang().is_some_and(|lang| lang == language.lang) {
            return;
        }
    }
    set_session_locale(language, |live| tracing::info!(live, "synchronized the session locale"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn table_is_consistent() {
        let mut tags = HashSet::new();
        let mut badges = HashSet::new();
        for language in LANGUAGES {
            assert!(tags.insert(language.tag), "duplicate tag {}", language.tag);
            assert!(badges.insert(language.badge), "duplicate badge {}", language.badge);
            assert!(crate::osk::layout::by_id(language.layout).is_some(), "{} names a missing layout {}", language.tag, language.layout);
            assert!(language.lang.ends_with(".UTF-8"), "{}", language.lang);
            let primary = language.tag.split('_').next().unwrap();
            assert!(language.language.split(':').any(|l| l == primary), "{} LANGUAGE lacks {primary}", language.tag);
            assert!(language.lang.starts_with(primary));
        }
    }

    #[test]
    fn every_language_has_a_prediction_dictionary() {
        for language in LANGUAGES {
            let layout = crate::osk::layout::by_id(language.layout).unwrap();
            assert!(crate::osk::predict::dictionary(layout.lang).is_some(), "no dictionary for {} ({})", language.tag, layout.lang);
        }
    }

    #[test]
    fn schema_choices_match_the_table() {
        let schema = include_str!("../../data/com.ubuntu.Gamepad.gschema.xml");
        let start = schema.find("<key name=\"language\"").expect("language key in schema");
        let key = &schema[start..start + schema[start..].find("</key>").unwrap()];
        for language in LANGUAGES {
            assert!(key.contains(&format!("<choice value=\"{}\"/>", language.tag)), "schema lacks {}", language.tag);
        }
        assert!(key.contains("<choice value=\"\"/>"));
    }

    #[test]
    fn gamepadd_accepts_every_offered_locale() {
        let daemon = include_str!("../../gamepadd/src/locale.rs");
        for language in LANGUAGES {
            let entry = format!("(\"{}\", \"{}\")", language.lang, language.language);
            assert!(daemon.contains(&entry), "gamepadd/src/locale.rs ALLOWED lacks {entry}");
        }
    }

    #[test]
    fn linguas_lists_every_translated_language() {
        let linguas = include_str!("../../po/LINGUAS");
        let listed: HashSet<&str> = linguas.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        for language in LANGUAGES.iter().filter(|l| l.tag != "en_US") {
            assert!(listed.contains(language.tag), "po/LINGUAS lacks {}", language.tag);
        }
    }

    #[test]
    fn choosing_a_language_sets_lang_and_language_and_clears_lc_vars() {
        let (set, unset) = env_changes(by_tag("pt_BR"), &|_| None);
        assert!(set.contains(&("LANG", OsString::from("pt_BR.UTF-8"))));
        assert!(set.contains(&("LANGUAGE", OsString::from("pt_BR:pt"))));
        assert!(unset.contains(&"LC_ALL") && unset.contains(&"LC_MESSAGES"));
    }

    #[test]
    fn system_default_restores_every_inherited_locale_variable() {
        let inherited = |var: &str| match var {
            "GAMEPAD_ORIGINAL_LANG" => Some(OsString::from("en_US.UTF-8")),
            "GAMEPAD_ORIGINAL_LC_TIME" => Some(OsString::from("en_GB.UTF-8")),
            "GAMEPAD_ORIGINAL_LANGUAGE" => Some(OsString::from(NONE_MARKER)),
            // A later choice's value must not be mistaken for the original.
            "LANG" => Some(OsString::from("de_DE.UTF-8")),
            _ => None,
        };
        let (set, unset) = env_changes(None, &inherited);
        assert!(set.contains(&("LANG", OsString::from("en_US.UTF-8"))));
        assert!(set.contains(&("LC_TIME", OsString::from("en_GB.UTF-8"))));
        assert!(unset.contains(&"LANGUAGE") && unset.contains(&"LC_ALL"));
        assert_eq!(set.len() + unset.len(), 2 + LC_VARS.len());
    }
}
