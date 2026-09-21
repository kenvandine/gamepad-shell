// Gamepad Shell - curated application catalog
//
// The launcher shows a list curated by the OEM (or the user), expressed as
// freedesktop desktop-file IDs in a plain text file. Entries that are not
// installed are skipped silently so one list can be shipped across SKUs.
//
// Uses `gio_unix::DesktopAppInfo` rather than reimplementing desktop-file
// parsing, so app resolution matches what any other GIO-based launcher
// would show - except for store-written per-game shortcuts (Steam today;
// see `store_shortcuts_dir()`'s doc comment), which GDesktopAppInfo
// refuses to construct at all under this snap's confinement, confirmed
// live, regardless of read access. Those are hand-parsed instead - see
// `AppSource`/`append_store_shortcuts()`.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gio::prelude::*;
use gio_unix::DesktopAppInfo;

use crate::app_store;
use crate::native_gamepad;

/// Compile-time default; see main.rs's identical constant. Never present
/// in a test environment, so the pkgdatadir fallback naturally resolves to
/// nothing there.
const PKGDATADIR: &str = "/usr/share/gamepad-shell";

/// Everything the catalog needs about an app, however it was discovered -
/// see `AppSource`.
#[derive(Clone)]
pub struct App {
    id: String,
    source: AppSource,
    launches: u32,
    last_used: i64,
}

#[derive(Clone)]
enum AppSource {
    Gio(DesktopAppInfo),
    /// See `store_shortcuts_dir()`'s doc comment.
    StoreShortcut(StoreShortcut),
}

#[derive(Clone)]
struct StoreShortcut {
    name: String,
    icon: Option<String>,
    exec: String,
}

impl App {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> glib::GString {
        match &self.source {
            AppSource::Gio(info) => info.name(),
            AppSource::StoreShortcut(shortcut) => glib::GString::from(shortcut.name.as_str()),
        }
    }

    pub fn icon(&self) -> Option<gio::Icon> {
        match &self.source {
            AppSource::Gio(info) => info.icon(),
            AppSource::StoreShortcut(shortcut) => resolve_store_icon(shortcut.icon.as_deref()?),
        }
    }

    /// `Exec=` value regardless of source - `launch_app()` uses this to
    /// recognize a known store-launcher pattern (see
    /// `native_gamepad::steam_uri_from_exec()`) uniformly for both a
    /// GIO-backed entry and a hand-parsed store shortcut.
    pub fn exec(&self) -> Option<String> {
        match &self.source {
            AppSource::Gio(info) => info.string("Exec").map(|s| s.to_string()),
            AppSource::StoreShortcut(shortcut) => Some(shortcut.exec.clone()),
        }
    }

    /// `None` for a store shortcut - those never go through
    /// `open_desktop_entry()`/`launch_app_direct()`, only the
    /// store-launcher path `exec()` above exists to identify.
    pub fn gio_info(&self) -> Option<&DesktopAppInfo> {
        match &self.source {
            AppSource::Gio(info) => Some(info),
            AppSource::StoreShortcut(_) => None,
        }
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
    let candidate = glib::user_config_dir().join("gamepad-shell/apps.list");
    if candidate.exists() {
        return Some(candidate);
    }

    for dir in glib::system_config_dirs() {
        let candidate = dir.join("gamepad-shell/apps.list");
        if candidate.exists() {
            return Some(candidate);
        }
    }

    let pkgdatadir = std::env::var_os("GAMEPAD_PKGDATADIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(PKGDATADIR));
    let candidate = pkgdatadir.join("apps.list");
    if candidate.exists() {
        return Some(candidate);
    }

    None
}

/// Deliberately `user_state_dir()`, not `user_data_dir()` - this file is
/// our own writable state (favorites, launch counts), not data shared
/// with anything outside this snap, and needs the same redirect
/// settings_display.rs's `persist_choice()` already relies on
/// (`XDG_STATE_HOME` -> `$SNAP_USER_COMMON/.local/state`, snapcraft.yaml's
/// `gamepad-shell:environment`). `user_data_dir()` (`XDG_DATA_HOME`) is
/// deliberately left unredirected there instead, since
/// `store_shortcuts_dir()`/`resolve_store_icon()` need it to keep
/// resolving to the real, bare $HOME/.local/share Steam actually writes
/// its per-game shortcuts and icons into (confirmed on a real boot -
/// remapping it here to $SNAP_USER_COMMON along with this file would have
/// broken both of those instead, silently: no AppArmor denial, just an
/// empty directory to scan). Using that same unredirected dir for this
/// file's own writes was the actual bug: saving a favorite there hit the
/// real, hidden $HOME/.local/share/gamepad-shell/, which nothing grants
/// this snap write access to (the `steam-shortcuts` personal-files plug
/// only grants *read* on two specific existing subdirs, not write to a
/// new one) - the write silently failed (logged via `tracing::warn!` in
/// `save_usage()`, never surfaced to the user), so every pinned launcher
/// lived in memory only and was gone on the next restart/reboot.
fn load_usage() -> (glib::KeyFile, PathBuf, HashSet<String>) {
    let usage_path = glib::user_state_dir().join("gamepad-shell/usage.ini");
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

/// snapd names every desktop file it writes `<snap>_<app>.desktop` (see
/// `/var/lib/snapd/desktop/applications/`, confirmed live - e.g.
/// `blender_blender.desktop`) - splitting on the first underscore recovers
/// the snap name a given desktop-file id belongs to.
fn snap_name_from_desktop_id(id: &str) -> Option<&str> {
    id.split_once('_').map(|(snap, _rest)| snap)
}

/// Names of every game in this shell's own curated Snap Store catalog
/// (see app_store.rs), read from the on-disk cache of the last successful
/// fetch - no network call here, so this stays cheap enough to run on
/// every `reload()`. Empty (not an error) before the Store has ever been
/// opened once, or if the cache file is missing/unparseable.
fn snap_store_game_names() -> HashSet<String> {
    app_store::load_cached().map(|games| games.into_iter().map(|g| g.name).collect()).unwrap_or_default()
}

/// Whether `id` names a `.desktop` entry snapd wrote for a snap that is a
/// known game in this shell's Store catalog - see
/// `snap_name_from_desktop_id()`/`snap_store_game_names()`.
fn is_snap_store_game(id: &str, game_names: &HashSet<String>) -> bool {
    snap_name_from_desktop_id(id).is_some_and(|snap| game_names.contains(snap))
}

/// Resolves a store shortcut's bare `Icon=` name (Steam writes e.g.
/// `steam_icon_1572920`, no path or extension) to an actual displayable
/// icon, by searching Steam's own hicolor-theme layout under
/// `$XDG_DATA_HOME/icons/hicolor/<size>/apps/<name>.<ext>` directly
/// (largest size first) and wrapping whichever file exists first in a
/// `gio::FileIcon`, rather than asking GTK's icon theme to resolve the
/// bare name as a `ThemedIcon` itself.
///
/// Steam's icons genuinely are laid out in standard hicolor structure
/// (confirmed on a real device: `~/.local/share/icons/hicolor/256x256/
/// apps/steam_icon_<id>.png` and several smaller sizes alongside it) -
/// this doesn't work around a malformed layout, only around going
/// through GTK's own theme-search-path lookup for it, the same class of
/// indirection that turned out to be unreliable for GDesktopAppInfo
/// under this snap's confinement (see `AppCatalog::store_shortcuts_dir()`'s
/// doc comment) and is avoided here for consistency without needing to
/// re-confirm whether icon-theme lookup specifically shares that exact
/// cause.
fn resolve_store_icon(name: &str) -> Option<gio::Icon> {
    const SIZES: &[&str] = &["256x256", "128x128", "96x96", "64x64", "48x48", "32x32", "24x24", "16x16"];
    const EXTENSIONS: &[&str] = &["png", "svg", "xpm"];

    let base = glib::user_data_dir().join("icons/hicolor");
    for size in SIZES {
        for ext in EXTENSIONS {
            let candidate = base.join(size).join("apps").join(format!("{name}.{ext}"));
            if candidate.is_file() {
                return Some(gio::FileIcon::new(&gio::File::for_path(&candidate)).upcast());
            }
        }
    }

    // Fall back to a plain themed-icon lookup in case some future store
    // lays its icons out differently than Steam's hicolor buckets.
    gio::Icon::for_string(name).ok()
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
    /// and persists it to `$XDG_STATE_HOME` (see `load_usage()`'s doc
    /// comment).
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
            self.apps.push(App { id: id.to_string(), source: AppSource::Gio(desktop_info.clone()), launches, last_used });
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
            self.apps.push(App { id: id.clone(), source: AppSource::Gio(info), launches, last_used });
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
            self.apps.push(App { id, source: AppSource::Gio(info), launches, last_used });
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
            self.apps.push(App { id: id.to_string(), source: AppSource::Gio(desktop_info.clone()), launches, last_used });
            seen.insert(id.to_string());
        }
    }

    /// Layers in every installed game from this shell's own curated Snap
    /// Store catalog (see `is_snap_store_game()`) not already present -
    /// the same additive idea as `append_steam_games()` right above, and
    /// for the same reason: a game the user just installed from the Store
    /// should show up in the default launcher view without them also
    /// having to favorite it (see `app_store_ui::set_on_changed()`'s
    /// `reload()` call in main.rs, which runs right after an install
    /// completes). Never added to `favorites`, so `is_favorite()` stays
    /// false and no pin badge shows, same as a Steam game. Skipped in
    /// "show all" mode, where `append_all_installed()` already covers
    /// every installed app including these.
    fn append_snap_games(&mut self, seen: &mut HashSet<String>) {
        let game_names = snap_store_game_names();
        if game_names.is_empty() {
            return;
        }

        for info in gio::AppInfo::all() {
            let Some(desktop_info) = info.downcast_ref::<DesktopAppInfo>() else { continue };
            if !should_show(desktop_info) {
                continue;
            }
            let Some(id) = AppInfoExt::id(desktop_info) else { continue };
            if seen.contains(id.as_str()) || !is_snap_store_game(&id, &game_names) {
                continue;
            }

            let (launches, last_used) = apply_usage(&self.usage, &id);
            self.apps.push(App { id: id.to_string(), source: AppSource::Gio(desktop_info.clone()), launches, last_used });
            seen.insert(id.to_string());
        }
    }

    /// Directory Steam (and, later, other stores that write their own
    /// per-game shortcuts - GOG/Epic/etc.) puts its `.desktop` files in.
    ///
    /// GDesktopAppInfo cannot be used for anything in here: confirmed
    /// live that under this snap's strict confinement,
    /// `DesktopAppInfo::new()`/`::from_filename()` both return `None` for
    /// every file in this directory, and `gio::AppInfo::all()` never
    /// includes them either - even though the files are fully readable
    /// (`std::fs::read_to_string()` on the exact same path GIO rejected
    /// returns the correct content). The only two entries that *do*
    /// enumerate via GIO (`steam_steam.desktop`, the curated Steam
    /// launcher itself, and gamepad-2048's) both live under
    /// `/var/lib/snapd/desktop/applications/` instead - GDesktopAppInfo
    /// appears to only trust its own snap-owned search prefixes under
    /// confinement, regardless of what this process otherwise has read
    /// access to via the `steam-shortcuts` (personal-files) plug.
    /// `append_store_shortcuts()` below hand-parses these files with
    /// `glib::KeyFile` instead - a generic INI parser with no such gate -
    /// bypassing GDesktopAppInfo for this one data source entirely.
    fn store_shortcuts_dir() -> PathBuf {
        glib::user_data_dir().join("applications")
    }

    /// Minimal `.desktop`-file parser for `store_shortcuts_dir()` - see
    /// its doc comment for why GDesktopAppInfo can't be used here
    /// instead. Only reads the handful of keys this shell needs; `None`
    /// for a file missing `Name`/`Exec`, or explicitly marked not to be
    /// shown.
    fn parse_store_shortcut(path: &Path) -> Option<(String, StoreShortcut)> {
        let keyfile = glib::KeyFile::new();
        keyfile.load_from_file(path, glib::KeyFileFlags::NONE).ok()?;

        const GROUP: &str = "Desktop Entry";

        if keyfile.boolean(GROUP, "Hidden").unwrap_or(false) {
            return None;
        }
        if keyfile.boolean(GROUP, "NoDisplay").unwrap_or(false) {
            return None;
        }
        if keyfile.boolean(GROUP, "Terminal").unwrap_or(false) {
            return None;
        }

        let name = keyfile.string(GROUP, "Name").ok()?.to_string();
        let exec = keyfile.string(GROUP, "Exec").ok()?.to_string();
        let icon = keyfile.string(GROUP, "Icon").ok().map(|s| s.to_string());

        let id = path.file_name()?.to_str()?.to_string();
        Some((id, StoreShortcut { name, icon, exec }))
    }

    /// Layers in store-written per-game shortcuts (see
    /// `store_shortcuts_dir()`'s doc comment) not already present, the
    /// same additive idea as `append_steam_games()` above - except this
    /// runs in *every* mode, including "show all", since
    /// `append_all_installed()` can never pick these up itself (that's
    /// the whole reason this function exists). Only Steam's `steam <uri>`
    /// `Exec=` shape is recognized so far (via
    /// `native_gamepad::steam_uri_from_exec()`, the same helper
    /// `launch_app()` uses to actually launch one) - a shortcut from an
    /// unrecognized launcher is skipped rather than added as a dead,
    /// unlaunchable card, so this can grow to cover other stores later
    /// without a working launch path yet.
    fn append_store_shortcuts(&mut self, seen: &mut HashSet<String>) {
        let Ok(entries) = std::fs::read_dir(Self::store_shortcuts_dir()) else { return };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
                continue;
            }

            let Some((id, shortcut)) = Self::parse_store_shortcut(&path) else { continue };
            if seen.contains(&id) {
                continue;
            }
            if native_gamepad::steam_uri_from_exec(&shortcut.exec).is_none() {
                continue;
            }

            let (launches, last_used) = apply_usage(&self.usage, &id);
            self.apps.push(App { id: id.clone(), source: AppSource::StoreShortcut(shortcut), launches, last_used });
            seen.insert(id);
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

        let mut seen: HashSet<String> = self.apps.iter().map(|app| app.id.clone()).collect();
        if !self.show_all {
            self.append_steam_games(&mut seen);
            self.append_snap_games(&mut seen);
        }
        // Runs in every mode - see append_store_shortcuts()'s doc comment
        // on why append_all_installed() can never cover this on its own.
        self.append_store_shortcuts(&mut seen);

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
        remove_if_present(&cached_catalog_path(paths));
        let _ = std::fs::remove_dir_all(store_shortcuts_dir_for_test(paths));
    }

    /// Mirrors `app_store::cache_path()`'s own derivation
    /// (`$XDG_CACHE_HOME/gamepad-shell/store-catalog.json`) using
    /// `paths.cache_home` rather than calling `glib::user_cache_dir()` a
    /// second time - same reasoning as `store_shortcuts_dir_for_test()`.
    fn cached_catalog_path(paths: &XdgPaths) -> PathBuf {
        paths.cache_home.join("gamepad-shell/store-catalog.json")
    }

    /// Seeds a fake `store-catalog.json`, as if the Store view had already
    /// fetched it once (see `app_store::fetch_blocking()`), so
    /// `append_snap_games()` has catalog names to match against.
    fn write_cached_catalog(paths: &XdgPaths, game_names: &[&str]) {
        let games: Vec<String> = game_names
            .iter()
            .map(|name| format!(r#"{{"name":"{name}","title":"{name}","summary":""}}"#))
            .collect();
        write(&cached_catalog_path(paths), &format!(r#"{{"games":[{}]}}"#, games.join(",")));
    }

    /// Mirrors `AppCatalog::store_shortcuts_dir()`'s own derivation
    /// (`$XDG_DATA_HOME/applications`) using `paths.data_home` rather than
    /// calling `glib::user_data_dir()` a second time, so a test asserting
    /// on this path can't silently drift from the real function if
    /// XDG_DATA_HOME ever changes.
    fn store_shortcuts_dir_for_test(paths: &XdgPaths) -> PathBuf {
        paths.data_home.join("applications")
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

        assert_eq!(ids.len(), 5);
        assert!(ids.contains(&"normal-one.desktop".to_string()));
        assert!(ids.contains(&"normal-two.desktop".to_string()));
        assert!(ids.contains(&"wm-class-app.desktop".to_string()));
        assert!(ids.contains(&"steam-game.desktop".to_string()));
        assert!(ids.contains(&"snap-game_snap-game.desktop".to_string()));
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
    fn snap_store_game_auto_surfaces_without_being_favorited() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");
        write_cached_catalog(&paths, &["snap-game"]);

        let catalog = AppCatalog::new();

        assert!(ids(&catalog).contains(&"snap-game_snap-game.desktop".to_string()));
        assert!(!catalog.is_favorite("snap-game_snap-game.desktop"));
    }

    #[test]
    fn snap_store_game_not_in_catalog_does_not_surface() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");
        // Cached catalog exists but does not mention "snap-game" - only a
        // known game snap should auto-surface, not every snap-named
        // desktop entry.
        write_cached_catalog(&paths, &["some-other-game"]);

        let catalog = AppCatalog::new();

        assert!(!ids(&catalog).contains(&"snap-game_snap-game.desktop".to_string()));
    }

    #[test]
    fn snap_store_game_already_curated_is_not_duplicated() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\nsnap-game_snap-game.desktop\n");
        write_cached_catalog(&paths, &["snap-game"]);

        let catalog = AppCatalog::new();

        assert_eq!(
            ids(&catalog).iter().filter(|id| id.as_str() == "snap-game_snap-game.desktop").count(),
            1
        );
    }

    #[test]
    fn show_all_does_not_duplicate_snap_store_game() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");
        write_cached_catalog(&paths, &["snap-game"]);

        let mut catalog = AppCatalog::new();
        catalog.set_show_all(true);

        assert_eq!(
            ids(&catalog).iter().filter(|id| id.as_str() == "snap-game_snap-game.desktop").count(),
            1
        );
    }

    /// `parse_store_shortcut()` in isolation, independent of whether
    /// `gio::AppInfo::all()` also happens to see the same file - it does,
    /// unconfined (`cargo test` runs with no snap sandbox at all), unlike
    /// on a real device (see `store_shortcuts_dir()`'s doc comment), so
    /// asserting *only* the hand-parser's own output here avoids that
    /// environment mismatch entirely.
    #[test]
    fn parse_store_shortcut_reads_name_exec_and_icon() {
        let dir = std::env::temp_dir().join(format!("gp-shell-rs-test-parse-{}", std::process::id()));
        write(&dir.join("SuperTux.desktop"), "[Desktop Entry]\nName=SuperTux\nExec=steam steam://rungameid/1572920\nIcon=steam_icon_1572920\nType=Application\n");

        let (id, shortcut) = AppCatalog::parse_store_shortcut(&dir.join("SuperTux.desktop")).unwrap();
        assert_eq!(id, "SuperTux.desktop");
        assert_eq!(shortcut.name, "SuperTux");
        assert_eq!(shortcut.exec, "steam steam://rungameid/1572920");
        assert_eq!(shortcut.icon.as_deref(), Some("steam_icon_1572920"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_store_shortcut_skips_hidden_no_display_and_terminal() {
        let dir = std::env::temp_dir().join(format!("gp-shell-rs-test-parse-filters-{}", std::process::id()));
        write(&dir.join("Hidden.desktop"), "[Desktop Entry]\nName=H\nExec=steam steam://rungameid/1\nHidden=true\n");
        write(&dir.join("NoDisplay.desktop"), "[Desktop Entry]\nName=N\nExec=steam steam://rungameid/2\nNoDisplay=true\n");
        write(&dir.join("Terminal.desktop"), "[Desktop Entry]\nName=T\nExec=steam steam://rungameid/3\nTerminal=true\n");

        assert!(AppCatalog::parse_store_shortcut(&dir.join("Hidden.desktop")).is_none());
        assert!(AppCatalog::parse_store_shortcut(&dir.join("NoDisplay.desktop")).is_none());
        assert!(AppCatalog::parse_store_shortcut(&dir.join("Terminal.desktop")).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// resolve_store_icon() must find a hicolor-laid-out icon by
    /// searching the filesystem directly - see its own doc comment on why
    /// this doesn't just hand the bare name to GTK's icon theme lookup.
    /// Uses xdg_paths()'s shared XDG_DATA_HOME (like every other test
    /// here, glib caches g_get_user_data_dir() for the life of the
    /// process, so this can't use its own directory).
    #[test]
    fn resolve_store_icon_finds_largest_available_size_first() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        let icons_base = paths.data_home.join("icons/hicolor");
        let _ = std::fs::remove_dir_all(&icons_base);

        // Only the smaller size exists at first - resolve_store_icon()
        // must still find it, not just the largest.
        write(&icons_base.join("48x48/apps/steam_icon_1572920.png"), "not a real png, content unused");
        let icon = resolve_store_icon("steam_icon_1572920").expect("should resolve the 48x48 file");
        let file_icon = icon.downcast::<gio::FileIcon>().expect("should be a FileIcon, not a themed fallback");
        assert!(file_icon.file().path().unwrap().ends_with("48x48/apps/steam_icon_1572920.png"));

        // Once a larger size also exists, that one wins (searched largest
        // first) even though the smaller one is still there too.
        write(&icons_base.join("256x256/apps/steam_icon_1572920.png"), "not a real png, content unused");
        let icon = resolve_store_icon("steam_icon_1572920").expect("should resolve the 256x256 file");
        let file_icon = icon.downcast::<gio::FileIcon>().expect("should be a FileIcon, not a themed fallback");
        assert!(file_icon.file().path().unwrap().ends_with("256x256/apps/steam_icon_1572920.png"));

        let _ = std::fs::remove_dir_all(&icons_base);
    }

    #[test]
    fn resolve_store_icon_missing_file_falls_back_to_themed_lookup() {
        let _guard = test_lock().lock().unwrap();
        let _paths = init_xdg();

        // No file anywhere under XDG_DATA_HOME/icons/hicolor for this
        // name - falls back to gio::Icon::for_string(), which always
        // succeeds in constructing a ThemedIcon (resolution to an actual
        // displayed icon happens later, in GTK, and is allowed to miss).
        let icon = resolve_store_icon("nonexistent_icon_name_xyz");
        assert!(icon.is_some());
        assert!(icon.unwrap().downcast::<gio::FileIcon>().is_err());
    }

    /// Regression test for the actual bug this feature exists to fix:
    /// GDesktopAppInfo/gio::AppInfo::all() cannot see a store's per-game
    /// shortcut under this snap's confinement at all (confirmed live -
    /// see store_shortcuts_dir()'s doc comment), so append_store_shortcuts()
    /// hand-parses it instead. Covers both curated (default) and "show
    /// all" views, since - unlike append_steam_games() - this one is not
    /// skipped in "show all" mode. Does not assert `gio_info().is_none()`:
    /// unconfined (this test binary), gio::AppInfo::all() legitimately
    /// finds this same file too, unlike on a real confined device - which
    /// entry "wins" the `seen` id first is an implementation detail this
    /// test does not depend on, only that the id shows up with the right
    /// exec either way.
    #[test]
    fn store_shortcut_surfaces_in_both_curated_and_all_views() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");
        write(
            &store_shortcuts_dir_for_test(&paths).join("SuperTux.desktop"),
            "[Desktop Entry]\nName=SuperTux\nExec=steam steam://rungameid/1572920\nIcon=steam_icon_1572920\nType=Application\n",
        );

        let mut catalog = AppCatalog::new();
        assert!(ids(&catalog).contains(&"SuperTux.desktop".to_string()));
        let app = catalog.apps().iter().find(|app| app.id() == "SuperTux.desktop").unwrap();
        assert_eq!(app.name().as_str(), "SuperTux");
        assert_eq!(app.exec().as_deref(), Some("steam steam://rungameid/1572920"));

        catalog.set_show_all(true);
        assert_eq!(ids(&catalog).iter().filter(|id| id.as_str() == "SuperTux.desktop").count(), 1);
    }

    /// Uses a non-empty curated list so append_curated() succeeds and
    /// append_all_installed()'s "no usable curated list" fallback (which
    /// would independently pick this file up via GIO regardless of
    /// append_store_shortcuts()'s own filtering, unconfined - see this
    /// module's other doc comments on that environment mismatch) never
    /// triggers, keeping this test specific to what it means to check.
    #[test]
    fn store_shortcut_with_unrecognized_launcher_is_skipped() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        write(&paths.user_apps_list, "normal-one.desktop\n");
        write(
            &store_shortcuts_dir_for_test(&paths).join("NotAStore.desktop"),
            "[Desktop Entry]\nName=Not A Store\nExec=firefox %U\nType=Application\n",
        );

        let catalog = AppCatalog::new();
        assert!(!ids(&catalog).contains(&"NotAStore.desktop".to_string()));
    }

    #[test]
    fn store_shortcut_hidden_or_terminal_is_skipped() {
        let _guard = test_lock().lock().unwrap();
        let paths = init_xdg();
        reset(&paths);
        let dir = store_shortcuts_dir_for_test(&paths);
        write(
            &dir.join("Hidden.desktop"),
            "[Desktop Entry]\nName=Hidden\nExec=steam steam://rungameid/1\nHidden=true\nType=Application\n",
        );
        write(
            &dir.join("Terminal.desktop"),
            "[Desktop Entry]\nName=Terminal\nExec=steam steam://rungameid/2\nTerminal=true\nType=Application\n",
        );

        let catalog = AppCatalog::new();
        let ids = ids(&catalog);
        assert!(!ids.contains(&"Hidden.desktop".to_string()));
        assert!(!ids.contains(&"Terminal.desktop".to_string()));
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
