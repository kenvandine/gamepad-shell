// Ubuntu Handheld Shell - running application tracking
//
// Wraps zwlr_foreign_toplevel_management_v1, which is how the shell learns
// what is running without being the compositor. This module currently
// covers the pure MRU-ordering and app-id-resolution logic that
// tests/unit/test-hh-toplevels.c exercised in the C version; the live
// Wayland protocol client (needs a real wl_display, via GDK once the GTK4
// application is assembled - see RUST-MIGRATION.md) is wired in later.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;
use gio_unix::DesktopAppInfo;

#[derive(Clone, Debug)]
pub struct Toplevel {
    pub id: u64,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub activated: bool,
    pub closed: bool,
}

impl Toplevel {
    pub fn new(id: u64) -> Self {
        Self { id, title: None, app_id: None, activated: false, closed: false }
    }
}

/// MRU reordering: moves the toplevel with the given `id` to the front of
/// `items`, a no-op if it is already there or not found. Keeping the
/// model in most-recently-used order is what lets the switcher default to
/// "the app you were just in".
pub fn move_to_front(items: &mut Vec<Toplevel>, id: u64) {
    let Some(position) = items.iter().position(|t| t.id == id) else { return };
    if position == 0 {
        return;
    }
    let item = items.remove(position);
    items.insert(0, item);
}

/// Toolkits set app_id from a few different places, so try the obvious
/// spellings before falling back to a StartupWMClass scan.
pub fn resolve_app_info(app_id: Option<&str>) -> Option<gio::AppInfo> {
    let app_id = app_id.filter(|id| !id.is_empty())?;

    let desktop_id = format!("{app_id}.desktop");
    if let Some(info) = DesktopAppInfo::new(&desktop_id) {
        return Some(info.upcast());
    }

    let lowered = desktop_id.to_lowercase();
    if let Some(info) = DesktopAppInfo::new(&lowered) {
        return Some(info.upcast());
    }

    for info in gio::AppInfo::all() {
        let Some(desktop_info) = info.downcast_ref::<DesktopAppInfo>() else { continue };
        let Some(wm_class) = desktop_info.startup_wm_class() else { continue };
        if wm_class.as_str().eq_ignore_ascii_case(app_id) {
            return Some(info);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{test_lock, xdg_paths};

    #[test]
    fn move_to_front_already_first_is_a_no_op() {
        let mut items = vec![Toplevel::new(1), Toplevel::new(2)];
        move_to_front(&mut items, 1);
        assert_eq!(items[0].id, 1);
    }

    #[test]
    fn move_to_front_moves_middle_item_to_front() {
        let mut items = vec![Toplevel::new(1), Toplevel::new(2), Toplevel::new(3)];
        move_to_front(&mut items, 3);
        assert_eq!(items.iter().map(|t| t.id).collect::<Vec<_>>(), vec![3, 1, 2]);
    }

    #[test]
    fn move_to_front_item_not_in_model_is_a_no_op() {
        let mut items = vec![Toplevel::new(1)];
        move_to_front(&mut items, 999); // must not panic
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, 1);
    }

    #[test]
    fn resolve_app_info_null_and_empty() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        assert!(resolve_app_info(None).is_none());
        assert!(resolve_app_info(Some("")).is_none());
    }

    #[test]
    fn resolve_app_info_exact_id_match() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("normal-one")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("normal-one.desktop"));
    }

    #[test]
    fn resolve_app_info_lowercased_fallback() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("Normal-One")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("normal-one.desktop"));
    }

    #[test]
    fn resolve_app_info_startup_wm_class_fallback() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("foo.bar")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("wm-class-app.desktop"));
    }

    #[test]
    fn resolve_app_info_wm_class_match_is_case_insensitive() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("FOO.BAR")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("wm-class-app.desktop"));
    }

    #[test]
    fn resolve_app_info_no_match_is_null() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        assert!(resolve_app_info(Some("nothing-matches-this")).is_none());
    }
}
