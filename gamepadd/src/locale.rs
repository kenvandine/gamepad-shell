// Gamepad Shell - gamepadd: session locale
//
// Backs `SetSessionLocale` (see api.rs): the shell's Settings > Language
// choice has to reach every game and app launched afterwards, not just
// the shell itself. Snap launches go through snapd's userd and
// systemd-run, so they get the systemd *user manager's* environment, not
// the shell's - and changing that (or the system locale it starts from)
// needs privileges the strictly confined shell does not have. This
// daemon already runs as root, so it:
// 1. persists the choice system-wide through systemd-localed
//    (`SetLocale`), so the next boot's user manager (and every process
//    it starts) begins in it;
// 2. pushes it into the caller's running user manager
//    (`UnsetAndSetEnvironment` over `/run/user/<uid>/systemd/private`,
//    which accepts root) so launches in this session pick it up
//    without a reboot. Best effort: whether that socket is reachable
//    under this snap's confinement is still to be verified on a device,
//    so its outcome is what SetSessionLocale reports back.
//
// Only the locales the shell actually offers are accepted - this is a
// root daemon writing system configuration on behalf of an unprivileged
// caller, so nothing arbitrary gets through.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

/// `(LANG, LANGUAGE)` pairs the shell offers - shell/src/language.rs's
/// LANGUAGES table, which a test there keeps in step with this one.
pub const ALLOWED: &[(&str, &str)] = &[
    ("en_US.UTF-8", "en_US:en"),
    ("en_GB.UTF-8", "en_GB:en"),
    ("de_DE.UTF-8", "de_DE:de"),
    ("es_ES.UTF-8", "es_ES:es"),
    ("fr_FR.UTF-8", "fr_FR:fr"),
    ("pt_BR.UTF-8", "pt_BR:pt"),
];

/// Every locale variable the user manager may carry; all are unset
/// before the new ones are set, so a stale `LC_*` can't override `LANG`.
const LOCALE_VARS: &[&str] = &[
    "LANG",
    "LANGUAGE",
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

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidLocale;

/// Validates a request: `("", "")` for the system default, or one of
/// ALLOWED. Returns the `VAR=value` assignments to apply (empty for the
/// system default, which the caller resolves separately).
pub fn assignments(lang: &str, language: &str) -> Result<Vec<String>, InvalidLocale> {
    if lang.is_empty() && language.is_empty() {
        return Ok(Vec::new());
    }
    if ALLOWED.contains(&(lang, language)) {
        Ok(vec![format!("LANG={lang}"), format!("LANGUAGE={language}")])
    } else {
        Err(InvalidLocale)
    }
}

/// The variables to unset in the user manager before `set` is applied:
/// every locale variable `set` does not itself assign.
pub fn unset_for(set: &[String]) -> Vec<String> {
    LOCALE_VARS
        .iter()
        .filter(|var| !set.iter().any(|assignment| assignment.split('=').next() == Some(**var)))
        .map(|var| var.to_string())
        .collect()
}

/// Only keeps locale assignments from a saved/localed list - never
/// passes anything else through to localed or the user manager.
pub fn locale_assignments_only(list: &[String]) -> Vec<String> {
    list.iter()
        .filter(|assignment| {
            assignment
                .split_once('=')
                .is_some_and(|(var, value)| LOCALE_VARS.contains(&var) && !value.is_empty() && !value.contains(['\n', '\0']))
        })
        .cloned()
        .collect()
}

/// Where the system locale from before the shell first changed it is
/// kept, so "System default" can put it back.
fn original_locale_path() -> PathBuf {
    let dir = std::env::var_os("SNAP_DATA").map_or_else(|| PathBuf::from("/var/lib/gamepadd"), PathBuf::from);
    dir.join("original-locale")
}

fn read_original() -> Option<Vec<String>> {
    let text = std::fs::read_to_string(original_locale_path()).ok()?;
    Some(locale_assignments_only(&text.lines().map(str::to_string).collect::<Vec<_>>()))
}

fn save_original_once(current: &[String]) {
    let path = original_locale_path();
    if path.exists() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut text = locale_assignments_only(current).join("\n");
    text.push('\n');
    if let Err(error) = std::fs::write(&path, text) {
        tracing::warn!(%error, path = %path.display(), "could not save the original system locale");
    }
}

async fn localed_locale(system: &zbus::Connection) -> zbus::Result<Vec<String>> {
    let reply = system
        .call_method(
            Some("org.freedesktop.locale1"),
            "/org/freedesktop/locale1",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.freedesktop.locale1", "Locale"),
        )
        .await?;
    let value: zbus::zvariant::OwnedValue = reply.body().deserialize()?;
    Ok(Vec::<String>::try_from(value)?)
}

async fn set_localed(system: &zbus::Connection, locale: &[String]) -> zbus::Result<()> {
    system
        .call_method(
            Some("org.freedesktop.locale1"),
            "/org/freedesktop/locale1",
            Some("org.freedesktop.locale1"),
            "SetLocale",
            &(locale, false),
        )
        .await?;
    Ok(())
}

async fn set_user_manager(uid: u32, set: &[String]) -> zbus::Result<()> {
    let socket = format!("/run/user/{uid}/systemd/private");
    let stream = tokio::net::UnixStream::connect(&socket).await.map_err(|error| zbus::Error::InputOutput(error.into()))?;
    let connection = zbus::connection::Builder::unix_stream(stream).p2p().build().await?;
    connection
        .call_method(
            None::<&str>,
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "UnsetAndSetEnvironment",
            &(unset_for(set), set),
        )
        .await?;
    Ok(())
}

/// Applies an already-validated request for the user `uid`. Returns
/// whether the running session picked it up (the user manager was
/// updated) and the locale assignments now in effect system-wide - for
/// the system default, what the shell restores its own environment to,
/// since only this daemon remembers it across reboots. A localed failure
/// is returned as an error.
pub async fn apply(system: &zbus::Connection, uid: u32, requested: Vec<String>) -> zbus::Result<(bool, Vec<String>)> {
    // Abort rather than guess: an unreadable locale must never be saved
    // as the "original" that System Default later restores.
    let current = localed_locale(system).await.inspect_err(|error| {
        tracing::warn!(%error, "could not read the system locale from localed");
    })?;
    let current = locale_assignments_only(&current);
    let target = if requested.is_empty() {
        match read_original() {
            Some(original) => original,
            // The shell asks for the system default at every start while
            // that is its setting; if no language was ever applied there
            // is nothing to undo.
            None => return Ok((true, current)),
        }
    } else {
        save_original_once(&current);
        requested
    };

    if current != target {
        set_localed(system, &target).await?;
    }

    // Even when localed already matches (e.g. the startup retry after a
    // System Default request whose user-manager update failed), the
    // running session may not: always update it.
    // The user manager needs a LANG even for an empty system default.
    let session: Vec<String> = if target.is_empty() { vec!["LANG=C.UTF-8".to_string()] } else { target.clone() };
    match set_user_manager(uid, &session).await {
        Ok(()) => Ok((true, target)),
        Err(error) => {
            tracing::warn!(%error, uid, "could not update the running user manager's locale; it applies from the next boot");
            Ok((false, target))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_offered_locales_or_the_system_default() {
        assert_eq!(assignments("", ""), Ok(vec![]));
        assert_eq!(assignments("pt_BR.UTF-8", "pt_BR:pt"), Ok(vec!["LANG=pt_BR.UTF-8".to_string(), "LANGUAGE=pt_BR:pt".to_string()]));
        assert_eq!(assignments("pt_BR.UTF-8", ""), Err(InvalidLocale));
        assert_eq!(assignments("xx_YY.UTF-8", "xx"), Err(InvalidLocale));
        assert_eq!(assignments("de_DE.UTF-8\nLD_PRELOAD=/x", "de_DE:de"), Err(InvalidLocale));
        assert_eq!(assignments("de_DE.UTF-8", "fr_FR:fr"), Err(InvalidLocale));
    }

    #[test]
    fn unsets_every_other_locale_variable() {
        let set = assignments("fr_FR.UTF-8", "fr_FR:fr").unwrap();
        let unset = unset_for(&set);
        assert!(!unset.contains(&"LANG".to_string()));
        assert!(!unset.contains(&"LANGUAGE".to_string()));
        assert!(unset.contains(&"LC_ALL".to_string()));
        assert!(unset.contains(&"LC_MESSAGES".to_string()));
        assert_eq!(unset.len(), LOCALE_VARS.len() - 2);
    }

    #[test]
    fn filters_non_locale_assignments() {
        let list = vec![
            "LANG=en_US.UTF-8".to_string(),
            "LD_PRELOAD=/evil.so".to_string(),
            "LC_TIME=".to_string(),
            "LC_TIME=en_GB.UTF-8".to_string(),
            "garbage".to_string(),
        ];
        assert_eq!(locale_assignments_only(&list), vec!["LANG=en_US.UTF-8".to_string(), "LC_TIME=en_GB.UTF-8".to_string()]);
    }
}
