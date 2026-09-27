// Gamepad Shell - the shell's own settings (com.ubuntu.Gamepad)
//
// Every read and write of com.ubuntu.Gamepad goes through the one shared
// gio::Settings this returns, backed by a keyfile in the shell's own
// state directory (~/.local/state/gamepad-shell/settings.ini) rather than
// the default dconf backend.
//
// Why not dconf: under the snap's strict confinement a dconf write goes
// over the session bus to dconf-service, which nothing grants (there is
// no gsettings plug, and Ubuntu Core may not have a dconf stack at all -
// see snap/snapcraft.yaml). dconf applies a write optimistically and then
// quietly reverts it when the call is refused, so every setting the shell
// changes - HUD position and level, clock format, the on-screen keyboard's
// options - flipped back the moment it was set. Confirmed on a device:
// tapping a HUD position in Settings > Performance did nothing. The
// keyfile lives where settings_display.rs already keeps the UI scale, for
// the same reason. The schema still supplies every default, including an
// OEM's vendor override; only user changes land in the file. (So
// `gsettings set com.ubuntu.Gamepad ...` from a terminal no longer
// reaches the shell - edit settings.ini, or ship a schema override.)
//
// One instance for the whole process, not one per caller: listeners on
// it (the HUD following a corner picked in Settings, every on-screen
// keyboard following a layout change) hear about a write immediately,
// where separate keyfile-backed instances would only find out when a
// file monitor fired.
//
// `None` when the schema is not installed - gio::Settings::new() aborts
// the process outright for a missing schema, so every caller keeps its
// existing "no schema, use the built-in default" fallback.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;

pub const SCHEMA_ID: &str = "com.ubuntu.Gamepad";
const SCHEMA_PATH: &str = "/com/ubuntu/Gamepad/";
const KEYFILE_GROUP: &str = "gamepad";

thread_local! {
    static SETTINGS: Option<gio::Settings> = load();
}

/// The shell's settings, or `None` without an installed schema.
pub fn settings() -> Option<gio::Settings> {
    SETTINGS.with(Clone::clone)
}

fn load() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA_ID, true)?;

    let dir = glib::user_state_dir().join("gamepad-shell");
    if let Err(error) = std::fs::create_dir_all(&dir) {
        tracing::warn!(%error, dir = %dir.display(), "cannot create settings directory");
    }
    let file = dir.join("settings.ini");
    let first_run = !file.exists();

    let backend = gio::keyfile_settings_backend_new(&file.to_string_lossy(), SCHEMA_PATH, Some(KEYFILE_GROUP));
    let settings = gio::Settings::with_backend(SCHEMA_ID, &backend);

    if first_run {
        migrate_from_default_backend(&schema, &settings);
    }
    Some(settings)
}

/// Carries over anything already set through the default backend - on a
/// .deb install, where dconf writes did work, a user's HUD corner and
/// clock format survive the switch. Runs once, when the keyfile does not
/// exist yet. Reading dconf needs no bus access, so this is safe under
/// confinement too (there is simply nothing to carry over there).
fn migrate_from_default_backend(schema: &gio::SettingsSchema, settings: &gio::Settings) {
    let old = gio::Settings::new(SCHEMA_ID);
    for key in schema.list_keys() {
        if let Some(value) = old.user_value(&key) {
            if let Err(error) = settings.set_value(&key, &value) {
                tracing::warn!(%error, %key, "could not migrate setting");
            }
        }
    }
}

/// A write that is refused must not vanish silently - see this module's
/// doc comment for the ones that did.
pub fn logged(result: Result<(), glib::BoolError>) {
    if let Err(error) = result {
        tracing::warn!(%error, "failed to save a setting");
    }
}
