// Ubuntu Handheld Shell - curated application catalog
//
// The launcher shows a list curated by the OEM (or the user), expressed as
// freedesktop desktop-file IDs in a plain text file. Entries that are not
// installed are skipped silently so one list can be shipped across SKUs.
//
// Direct port of shell/hh-app-catalog.c. Uses `gio_unix::DesktopAppInfo`
// (the same underlying GIO library the C version calls) rather than
// reimplementing desktop-file parsing, so app resolution behaves
// identically.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gio::prelude::*;
use gio_unix::DesktopAppInfo;

use crate::native_gamepad;

/// Compile-time default; see main.rs's identical constant. Never present
/// in a test environment, so the pkgdatadir fallback naturally resolves to
/// nothing there, matching the C version's HH_PKGDATADIR.
const PKGDATADIR: &str = "/usr/share/ubuntu-handheld-shell";

#[derive(Clone)]
pub struct App {
    id: String,
    info: DesktopAppInfo,
    launches: u32,
    last_used: i64,
}

impl App {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> glib::GString {
        self.info.name()
    }

    pub fn icon(&self) -> Option<gio::Icon> {
        self.info.icon()
    }

    pub fn info(&self) -> &DesktopAppInfo {
        &self.info
    }

    pub fn launches(&self) -> u32 {
        self.launches
    }

    pub fn last_used(&self) -> i64 {
        self.last_used
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Curated,
    Alphabetical,
    Recent,
}

pub struct AppCatalog {
    apps: Vec<App>,
    usage: glib::KeyFile,
    usage_path: PathBuf,
    list_path: Option<PathBuf>,
    show_all: bool,
    sort_order: SortOrder,
    /// Desktop-file IDs the user pinned from the "show all" view, on top of
    /// whatever the curated list already has - see `set_favorite()`.
    favorites: HashSet<String>,
}

/// Search the standard XDG config path for the curated list, most specific
/// first, so a user override beats /etc/xdg which beats our shipped default.
fn find_curated_list() -> Option<PathBuf> {
    let candidate = glib::user_config_dir().join("ubuntu-handheld-shell/apps.list");
    if candidate.exists() {
        return Some(candidate);
    }

    for dir in glib::system_config_dirs() {
        let candidate = dir.join("ubuntu-handheld-shell/apps.list");
        if candidate.exists() {
            return Some(candidate);
        }
    }

    let candidate = PathBuf::from(PKGDATADIR).join("apps.list");
    if candidate.exists() {
        return Some(candidate);
    }

    None
}

fn load_usage() -> (glib::KeyFile, PathBuf, HashSet<String>) {
    let usage_path = glib::user_data_dir().join("ubuntu-handheld-shell/usage.ini");
    let keyfile = glib::KeyFile::new();
    let _ = keyfile.load_from_file(&usage_path, glib::KeyFileFlags::NONE);

    let mut favorites = HashSet::new();
    if let Ok(value) = keyfile.value("Favorites", "ids") {
        for id in value.split(';') {
            if !id.is_empty() {
                favorites.insert(id.to_string());
            }
        }
    }

    (keyfile, usage_path, favorites)
}

fn apply_usage(usage: &glib::KeyFile, id: &str) -> (u32, i64) {
    let launches = usage.integer(id, "launches").unwrap_or(0).max(0) as u32;
    let last_used = usage.int64(id, "last-used").unwrap_or(0);
    (launches, last_used)
}

/// Terminal-only programs have no place in a controller-driven launcher.
fn should_show(info: &DesktopAppInfo) -> bool {
    if !info.should_show() {
        return false;
    }
    if info.boolean("Terminal") {
        return false;
    }
    true
}

/// See `native_gamepad::steam_uri_from_exec()` - identifies a `.desktop`
/// entry Steam wrote for one of its installed games.
fn is_steam_game(info: &DesktopAppInfo) -> bool {
    info.string("Exec").is_some_and(|exec| native_gamepad::steam_uri_from_exec(&exec).is_some())
}

fn compare_apps(order: SortOrder, a: &App, b: &App) -> std::cmp::Ordering {
    match order {
        SortOrder::Curated => std::cmp::Ordering::Equal,
        SortOrder::Alphabetical => {
            a.name().as_str().to_lowercase().cmp(&b.name().as_str().to_lowercase())
        }
        SortOrder::Recent => {
            if a.last_used != b.last_used {
                // Most recent first.
                b.last_used.cmp(&a.last_used)
            } else {
                a.name().as_str().to_lowercase().cmp(&b.name().as_str().to_lowercase())
            }
        }
    }
}

impl AppCatalog {
    pub fn new() -> Self {
        let (usage, usage_path, favorites) = load_usage();
        let list_path = find_curated_list();

        let mut catalog = Self {
            apps: Vec::new(),
            usage,
            usage_path,
            list_path,
            show_all: false,
            sort_order: SortOrder::Curated,
            favorites,
        };
        catalog.reload();
        catalog
    }

    pub fn apps(&self) -> &[App] {
        &self.apps
    }

    /// Path of the curated list actually in use, for diagnostics. `None`
    /// when showing everything, or when the catalog fell back to
    /// enumerating every installed application.
    pub fn list_path(&self) -> Option<&Path> {
        if self.show_all {
            None
        } else {
            self.list_path.as_deref()
        }
    }

    /// Same underlying path as `list_path()`, but always present
    /// regardless of `show_all` - `find_curated_list()` only ever runs
    /// once, in `new()`, so this is stable for the catalog's lifetime.
    /// For main.rs's file-watch setup, which needs a fixed path to watch
    /// even while the "all apps" view is showing.
    pub fn watch_path(&self) -> Option<&Path> {
        self.list_path.as_deref()
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.contains(id)
    }

    /// Apps pinned from the "show all" view, layered on top of the curated
    /// list (which stays OEM/user-file-owned and is never rewritten).
    pub fn set_favorite(&mut self, id: &str, favorite: bool) {
        if self.favorites.contains(id) == favorite {
            return;
        }

        if favorite {
            self.favorites.insert(id.to_string());
        } else {
            self.favorites.remove(id);
        }

        self.save_usage();
        self.reload();
    }

    pub fn show_all(&self) -> bool {
        self.show_all
    }

    pub fn set_show_all(&mut self, show_all: bool) {
        if self.show_all == show_all {
            return;
        }
        self.show_all = show_all;
        self.reload();
    }

    pub fn sort_order(&self) -> SortOrder {
        self.sort_order
    }

    pub fn set_sort_order(&mut self, order: SortOrder) {
        if self.sort_order == order {
            return;
        }
        self.sort_order = order;
        self.reload();
    }

    /// Records a launch so `SortOrder::Recent` has something to work with,
    /// and persists it to `$XDG_DATA_HOME`.
    pub fn note_launch(&mut self, id: &str) {
        let now_secs = glib::real_time() / 1_000_000;

        let launches = {
            let Some(app) = self.apps.iter_mut().find(|app| app.id == id) else { return };
            app.launches += 1;
            app.last_used = now_secs;
            app.launches
        };

        self.usage.set_integer(id, "launches", launches as i32);
        self.usage.set_int64(id, "last-used", now_secs);
        self.save_usage();
    }

    fn save_usage(&self) {
        let Some(dir) = self.usage_path.parent() else { return };
        if let Err(error) = std::fs::create_dir_all(dir) {
            tracing::warn!(%error, dir = %dir.display(), "cannot create directory");
            return;
        }

        let favorites: Vec<&str> = self.favorites.iter().map(String::as_str).collect();
        self.usage.set_value("Favorites", "ids", &favorites.join(";"));

        if let Err(error) = self.usage.save_to_file(&self.usage_path) {
            tracing::warn!(%error, path = %self.usage_path.display(), "cannot write usage.ini");
        }
    }

    fn append_all_installed(&mut self) {
        for info in gio::AppInfo::all() {
            let Some(desktop_info) = info.downcast_ref::<DesktopAppInfo>() else { continue };
            if !should_show(desktop_info) {
                continue;
            }
            let Some(id) = AppInfoExt::id(desktop_info) else { continue };

            let (launches, last_used) = apply_usage(&self.usage, &id);
            self.apps.push(App { id: id.to_string(), info: desktop_info.clone(), launches, last_used });
        }
    }

    /// Returns `true` if at least one entry was added.
    fn append_curated(&mut self) -> bool {
        let Some(list_path) = self.list_path.clone() else { return false };
        let Ok(contents) = std::fs::read_to_string(&list_path) else {
            tracing::warn!(path = %list_path.display(), "cannot read curated list");
            return false;
        };

        let mut seen = HashSet::new();
        let mut added = 0u32;

        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            let id = if line.ends_with(".desktop") { line.to_string() } else { format!("{line}.desktop") };

            let Some(info) = DesktopAppInfo::new(&id) else {
                // Expected: one curated list is shared across devices that
                // do not all have the same software installed.
                tracing::debug!(id, "curated entry not installed, skipping");
                continue;
            };

            let (launches, last_used) = apply_usage(&self.usage, &id);
            self.apps.push(App { id: id.clone(), info, launches, last_used });
            seen.insert(id);
            added += 1;
        }

        // Apps pinned from the "show all" view are additive on top of the
        // curated file, not a replacement for it.
        for id in self.favorites.clone() {
            if seen.contains(&id) {
                continue;
            }
            let Some(info) = DesktopAppInfo::new(&id) else { continue };
            let (launches, last_used) = apply_usage(&self.usage, &id);
            self.apps.push(App { id, info, launches, last_used });
            added += 1;
        }

        added > 0
    }

    /// Layers in every installed Steam game (see `is_steam_game()`) not
    /// already present - the same additive idea as favorites on top of the
    /// curated list, except these are never added to `favorites`: the user
    /// did not pin them, Steam's own install did, so `is_favorite()` stays
    /// false and no pin badge shows for them (see `pin_badge` in main.rs).
    /// Skipped in "show all" mode, where `append_all_installed()` already
    /// covers every installed app including these.
    fn append_steam_games(&mut self, seen: &mut HashSet<String>) {
        for info in gio::AppInfo::all() {
            let Some(desktop_info) = info.downcast_ref::<DesktopAppInfo>() else { continue };
            if !should_show(desktop_info) {
                continue;
            }
            let Some(id) = AppInfoExt::id(desktop_info) else { continue };
            if seen.contains(id.as_str()) || !is_steam_game(desktop_info) {
                continue;
            }

            let (launches, last_used) = apply_usage(&self.usage, &id);
            self.apps.push(App { id: id.to_string(), info: desktop_info.clone(), launches, last_used });
            seen.insert(id.to_string());
        }
    }

    /// Re-reads the curated list (or re-enumerates every installed app, in
    /// "show all" mode) from scratch. Every setter above already calls this
    /// itself after changing what it affects; the one external caller is
    /// main.rs's file-watch reload, which needs to pick up an on-disk edit
    /// to `list_path` without any of those settings having changed.
    pub fn reload(&mut self) {
        self.apps.clear();

        if self.show_all {
            self.append_all_installed();
        } else if !self.append_curated() {
            // An empty or missing curated list would leave the user with a
            // launcher they cannot launch anything from. Showing
            // everything is the safer failure mode.
            tracing::info!("no usable curated list; showing all installed applications");
            self.append_all_installed();
        }

        if !self.show_all {
            let mut seen: HashSet<String> = self.apps.iter().map(|app| app.id.clone()).collect();
            self.append_steam_games(&mut seen);
        }

        if self.sort_order != SortOrder::Curated || self.show_all {
            let order = self.sort_order;
            self.apps.sort_by(|a, b| compare_apps(order, a, b));
        }
    }
}

impl Default for AppCatalog {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{test_lock, xdg_paths, XdgPaths};

    fn init_xdg() -> &'static XdgPaths {
        xdg_paths()
    }

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn remove_if_present(path: &Path) {
        let _ = std::fs::remove_file(path);
    }

    fn reset(paths: &XdgPaths) {
        remove_if_present(&paths.user_apps_list);
        remove_if_present(&paths.system_apps_list);
        remove_if_present(&paths.usage_ini);
    }

    fn ids(catalog: &AppCatalog) -> Vec<String> {
        catalog.apps().iter().map(|app| app.id().to_string()).collect()
    }

    #[test]
    fn curated_list_parsing() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);

        let fixture = std::fs::read_to_string(
            std::fs::canonicalize("../tests/fixtures").unwrap().join("apps.list"),
        )
        .unwrap();
        write(&paths.user_apps_list, &fixture);

        let catalog = AppCatalog::new();
        let ids = ids(&catalog);

        assert_eq!(ids, vec!["normal-one.desktop", "normal-two.desktop", "steam-game.desktop"]);
        assert_eq!(catalog.list_path(), Some(paths.user_apps_list.as_path()));
    }

    #[test]
    fn curated_list_duplicate_entries_are_not_deduplicated() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\nnormal-one.desktop\n");

        let catalog = AppCatalog::new();
        assert_eq!(ids(&catalog), vec!["normal-one.desktop", "normal-one.desktop", "steam-game.desktop"]);
    }

    #[test]
    fn missing_curated_list_falls_back_to_all_installed() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);

        let catalog = AppCatalog::new();
        let ids = ids(&catalog);

        assert_eq!(ids.len(), 4);
        assert!(ids.contains(&"normal-one.desktop".to_string()));
        assert!(ids.contains(&"normal-two.desktop".to_string()));
        assert!(ids.contains(&"wm-class-app.desktop".to_string()));
        assert!(ids.contains(&"steam-game.desktop".to_string()));
        assert!(!catalog.show_all());
    }

    #[test]
    fn steam_game_auto_surfaces_without_being_favorited() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");

        let catalog = AppCatalog::new();

        assert!(ids(&catalog).contains(&"steam-game.desktop".to_string()));
        assert!(!catalog.is_favorite("steam-game.desktop"));
    }

    #[test]
    fn steam_game_already_curated_is_not_duplicated() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\nsteam-game.desktop\n");

        let catalog = AppCatalog::new();

        assert_eq!(ids(&catalog).iter().filter(|id| id.as_str() == "steam-game.desktop").count(), 1);
    }

    #[test]
    fn show_all_does_not_duplicate_steam_game() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");

        let mut catalog = AppCatalog::new();
        catalog.set_show_all(true);

        assert_eq!(ids(&catalog).iter().filter(|id| id.as_str() == "steam-game.desktop").count(), 1);
    }

    #[test]
    fn xdg_precedence_user_over_system() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");
        write(&paths.system_apps_list, "normal-two.desktop\n");

        let catalog = AppCatalog::new();
        assert_eq!(ids(&catalog), vec!["normal-one.desktop", "steam-game.desktop"]);
        assert_eq!(catalog.list_path(), Some(paths.user_apps_list.as_path()));
    }

    #[test]
    fn xdg_precedence_falls_back_to_system_dir() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.system_apps_list, "normal-two.desktop\n");

        let catalog = AppCatalog::new();
        assert_eq!(ids(&catalog), vec!["normal-two.desktop", "steam-game.desktop"]);
        assert_eq!(catalog.list_path(), Some(paths.system_apps_list.as_path()));
    }

    #[test]
    fn show_all_filters_terminal_and_hidden_apps() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");

        let mut catalog = AppCatalog::new();
        catalog.set_show_all(true);
        let ids = ids(&catalog);

        assert!(catalog.show_all());
        assert_eq!(catalog.list_path(), None);
        assert!(ids.contains(&"normal-one.desktop".to_string()));
        assert!(ids.contains(&"normal-two.desktop".to_string()));
        assert!(!ids.contains(&"terminal-app.desktop".to_string()));
        assert!(!ids.contains(&"hidden-app.desktop".to_string()));
    }

    #[test]
    fn favorite_layered_on_top_of_curated_list() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");

        let mut catalog = AppCatalog::new();
        assert!(!catalog.is_favorite("normal-two.desktop"));

        catalog.set_favorite("normal-two.desktop", true);
        assert!(catalog.is_favorite("normal-two.desktop"));
        assert!(ids(&catalog).contains(&"normal-two.desktop".to_string()));

        catalog.set_favorite("normal-two.desktop", false);
        assert!(!catalog.is_favorite("normal-two.desktop"));
    }

    #[test]
    fn favorite_persists_across_catalog_instances() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");

        let mut first = AppCatalog::new();
        first.set_favorite("normal-two.desktop", true);

        let second = AppCatalog::new();
        assert!(second.is_favorite("normal-two.desktop"));
    }

    #[test]
    fn note_launch_tracks_count_and_persists() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");

        let mut first = AppCatalog::new();
        assert_eq!(first.apps()[0].launches(), 0);
        assert_eq!(first.apps()[0].last_used(), 0);

        first.note_launch("normal-one.desktop");
        first.note_launch("normal-one.desktop");

        assert_eq!(first.apps()[0].launches(), 2);
        assert!(first.apps()[0].last_used() > 0);

        let second = AppCatalog::new();
        assert_eq!(second.apps()[0].launches(), 2);
    }

    #[test]
    fn sort_alphabetical() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\nnormal-two.desktop\n");

        let mut catalog = AppCatalog::new();
        catalog.set_sort_order(SortOrder::Alphabetical);

        // "Alpha App Two" < "Normal App One" < "Steam Game".
        assert_eq!(ids(&catalog), vec!["normal-two.desktop", "normal-one.desktop", "steam-game.desktop"]);
    }

    #[test]
    fn sort_curated_preserves_file_order() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-two.desktop\nnormal-one.desktop\n");

        let catalog = AppCatalog::new();
        assert_eq!(ids(&catalog), vec!["normal-two.desktop", "normal-one.desktop", "steam-game.desktop"]);
    }

    #[test]
    fn sort_recent_ranks_launched_app_first() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\nnormal-two.desktop\n");

        let mut catalog = AppCatalog::new();
        assert_eq!(catalog.apps()[1].id(), "normal-two.desktop");
        catalog.note_launch("normal-two.desktop");

        catalog.set_sort_order(SortOrder::Recent);
        // The launched app sorts first; the untouched, tied-at-zero rest
        // fall back to alphabetical ("Normal App One" < "Steam Game").
        assert_eq!(ids(&catalog), vec!["normal-two.desktop", "normal-one.desktop", "steam-game.desktop"]);
    }

    #[test]
    fn sort_recent_ties_fall_back_to_alphabetical() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\nnormal-two.desktop\n");

        let mut catalog = AppCatalog::new();
        catalog.set_sort_order(SortOrder::Recent);

        assert_eq!(ids(&catalog), vec!["normal-two.desktop", "normal-one.desktop", "steam-game.desktop"]);
    }
}
