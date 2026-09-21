// Gamepad Shell - shared test-only XDG environment setup
//
// `cargo test` runs test functions concurrently within one process by
// default. Several modules' tests (app_catalog, toplevels, ...) need a
// hermetic XDG_DATA_DIRS pointing at tests/fixtures/desktop-data - glib
// caches these directories on first call for the life of the process, so
// they can only be set once, and every module has to agree on the exact
// same values rather than each independently guessing a path. This module
// is that single source of truth.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(test)]

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub struct XdgPaths {
    pub user_apps_list: PathBuf,
    pub system_apps_list: PathBuf,
    /// Base for anything that must resolve like the real, unredirected
    /// `$HOME/.local/share` under the snap (Steam's shortcuts/icons) -
    /// see `AppCatalog::store_shortcuts_dir()`/`resolve_store_icon()`.
    pub data_home: PathBuf,
    /// `$XDG_STATE_HOME/gamepad-shell/usage.ini` - this snap's own
    /// writable state (favorites, launch counts), deliberately a
    /// different base than `data_home` above. See `load_usage()`'s doc
    /// comment in app_catalog.rs for why the two must not share one.
    pub usage_ini: PathBuf,
    /// Base for `$XDG_CACHE_HOME` - `app_store::cache_path()`'s
    /// `store-catalog.json` lives under here, so app_catalog.rs's
    /// snap-store-game tests can seed a fake cached catalog without
    /// touching the real, unredirected user cache dir.
    pub cache_home: PathBuf,
}

/// Sets XDG_CONFIG_HOME/XDG_CONFIG_DIRS/XDG_DATA_HOME/XDG_DATA_DIRS/
/// XDG_STATE_HOME/XDG_CACHE_HOME, exactly once per process, and returns
/// the paths every test module should use. Directories are fixed; test
/// cases vary file *contents* within them (see each module's tests),
/// never the env vars themselves.
pub fn xdg_paths() -> &'static XdgPaths {
    static INIT: OnceLock<XdgPaths> = OnceLock::new();
    INIT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("gp-shell-rs-test-{}", std::process::id()));
        let config_home = root.join("config-home");
        let config_dirs = root.join("config-dirs");
        let data_home = root.join("data-home");
        let state_home = root.join("state-home");
        let cache_home = root.join("cache-home");
        let fixtures = std::fs::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures"))
            .expect("tests/fixtures dir must exist");

        std::env::set_var("XDG_CONFIG_HOME", &config_home);
        std::env::set_var("XDG_CONFIG_DIRS", &config_dirs);
        std::env::set_var("XDG_DATA_HOME", &data_home);
        std::env::set_var("XDG_DATA_DIRS", fixtures.join("desktop-data"));
        std::env::set_var("XDG_STATE_HOME", &state_home);
        std::env::set_var("XDG_CACHE_HOME", &cache_home);

        XdgPaths {
            user_apps_list: config_home.join("gamepad-shell/apps.list"),
            system_apps_list: config_dirs.join("gamepad-shell/apps.list"),
            usage_ini: state_home.join("gamepad-shell/usage.ini"),
            data_home,
            cache_home,
        }
    })
}

/// Serializes every test that touches the shared XDG fixture files -
/// `cargo test`'s default concurrent execution would otherwise race on
/// them (see the module doc comment).
pub fn test_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}
