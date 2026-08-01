// Ubuntu Handheld Shell - shared test-only XDG environment setup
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
    pub usage_ini: PathBuf,
}

/// Sets XDG_CONFIG_HOME/XDG_CONFIG_DIRS/XDG_DATA_HOME/XDG_DATA_DIRS,
/// exactly once per process, and returns the paths every test module
/// should use. Directories are fixed; test cases vary file *contents*
/// within them (see each module's tests), never the env vars themselves.
pub fn xdg_paths() -> &'static XdgPaths {
    static INIT: OnceLock<XdgPaths> = OnceLock::new();
    INIT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("hh-shell-rs-test-{}", std::process::id()));
        let config_home = root.join("config-home");
        let config_dirs = root.join("config-dirs");
        let data_home = root.join("data-home");
        let fixtures = std::fs::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures"))
            .expect("tests/fixtures dir must exist");

        std::env::set_var("XDG_CONFIG_HOME", &config_home);
        std::env::set_var("XDG_CONFIG_DIRS", &config_dirs);
        std::env::set_var("XDG_DATA_HOME", &data_home);
        std::env::set_var("XDG_DATA_DIRS", fixtures.join("desktop-data"));

        XdgPaths {
            user_apps_list: config_home.join("ubuntu-handheld-shell/apps.list"),
            system_apps_list: config_dirs.join("ubuntu-handheld-shell/apps.list"),
            usage_ini: data_home.join("ubuntu-handheld-shell/usage.ini"),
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
