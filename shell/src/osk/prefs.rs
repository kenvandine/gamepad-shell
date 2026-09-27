// Gamepad Shell - on-screen keyboard preferences
//
// Which layouts are enabled (and which one is current), whether word
// suggestions and swipe typing are on, and where the system-wide
// keyboard docks. Stored in com.ubuntu.Gamepad's osk-* keys (see
// data/com.ubuntu.Gamepad.gschema.xml) so an OEM can preset them per
// market with a schema override, and changed from Settings > Keyboard or
// the keyboard's own layout button.
//
// Read and written through a keyfile backend in the shell's own state
// directory (~/.local/state/gamepad-shell/keyboard.ini), not the default
// dconf one: under the snap's strict confinement dconf writes go over the
// session bus to dconf-service and are denied, and dconf applies a write
// optimistically and then quietly reverts it - a toggle in Settings >
// Keyboard would flip and immediately flip back. The same reason
// settings_display.rs persists the UI scale to a plain file there. The
// schema still supplies every default (and an OEM's vendor override of
// it); only the user's changes live in the keyfile.
//
// Guarded the same way hud.rs guards its schema lookup:
// gio::Settings::new() aborts the process if the schema is missing, so
// without it (tests, the visual harness, a `cargo run` with no installed
// schema) this falls back to in-memory values that behave the same but
// are forgotten on exit.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;

use super::layout::{self, Layout};

const SCHEMA: &str = "com.ubuntu.Gamepad";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dock {
    Bottom,
    Top,
}

struct Memory {
    layouts: Vec<String>,
    current: String,
    suggestions: bool,
    swipe: bool,
    dock: Dock,
}

pub struct Prefs {
    settings: Option<gio::Settings>,
    memory: RefCell<Memory>,
    listeners: RefCell<Vec<Box<dyn Fn()>>>,
}

/// A GSettings write that is refused (key not writable, backend
/// failure) must not vanish silently - see this module's doc comment for
/// the one that did.
fn logged(result: Result<(), glib::BoolError>) {
    if let Err(error) = result {
        tracing::warn!(%error, "failed to save on-screen keyboard setting");
    }
}

thread_local! {
    static PREFS: Rc<Prefs> = Prefs::load();
}

/// The process-wide instance - every keyboard (the system-wide one and
/// each settings page's) shares it, so switching layout on one switches
/// all of them.
pub fn prefs() -> Rc<Prefs> {
    PREFS.with(Rc::clone)
}

/// The layout matching the session's language, if there is one - the
/// automatic default when nothing has been chosen yet.
fn locale_layout() -> Option<&'static Layout> {
    glib::language_names().iter().find_map(|name| layout::for_locale(name))
}

impl Prefs {
    fn load() -> Rc<Prefs> {
        let settings = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(SCHEMA, true))
            .filter(|schema| schema.has_key("osk-layouts"))
            .map(|_| {
                let dir = glib::user_state_dir().join("gamepad-shell");
                if let Err(error) = std::fs::create_dir_all(&dir) {
                    tracing::warn!(%error, dir = %dir.display(), "cannot create on-screen keyboard settings directory");
                }
                let file = dir.join("keyboard.ini");
                let backend = gio::keyfile_settings_backend_new(&file.to_string_lossy(), "/com/ubuntu/Gamepad/", Some("gamepad"));
                gio::Settings::with_backend(SCHEMA, &backend)
            });
        Prefs::with_settings(settings)
    }

    fn with_settings(settings: Option<gio::Settings>) -> Rc<Prefs> {
        let prefs = Rc::new(Prefs {
            settings,
            memory: RefCell::new(Memory {
                layouts: Vec::new(),
                current: String::new(),
                suggestions: true,
                swipe: false,
                dock: Dock::Bottom,
            }),
            listeners: RefCell::new(Vec::new()),
        });

        if let Some(settings) = &prefs.settings {
            let weak = Rc::downgrade(&prefs);
            settings.connect_changed(None, move |_, key| {
                if key.starts_with("osk-") {
                    if let Some(prefs) = weak.upgrade() {
                        prefs.notify();
                    }
                }
            });
        }
        prefs
    }

    fn notify(&self) {
        for listener in self.listeners.borrow().iter() {
            listener();
        }
    }

    /// Runs `f` whenever any keyboard preference changes, from anywhere.
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    /// Enabled layouts, in switching order. Never empty: an unset (or
    /// entirely unknown) list means "automatic" - the session language's
    /// layout, then US English.
    pub fn enabled_layouts(&self) -> Vec<&'static Layout> {
        let ids: Vec<String> = match &self.settings {
            Some(settings) => settings.strv("osk-layouts").iter().map(|s| s.to_string()).collect(),
            None => self.memory.borrow().layouts.clone(),
        };
        let mut layouts: Vec<&'static Layout> = ids.iter().filter_map(|id| layout::by_id(id)).collect();
        if layouts.is_empty() {
            if let Some(local) = locale_layout() {
                layouts.push(local);
            }
            let us = layout::default_layout();
            if !layouts.iter().any(|l| l.id == us.id) {
                layouts.push(us);
            }
        }
        layouts
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled_layouts().iter().any(|l| l.id == id)
    }

    /// Adds or removes a layout. Refuses to remove the last one.
    pub fn set_enabled(&self, id: &str, enabled: bool) {
        let mut ids: Vec<String> = self.enabled_layouts().iter().map(|l| l.id.to_string()).collect();
        if enabled && !ids.iter().any(|i| i == id) {
            ids.push(id.to_string());
        } else if !enabled {
            if ids.len() <= 1 {
                return;
            }
            ids.retain(|i| i != id);
        }
        match &self.settings {
            Some(settings) => {
                let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                logged(settings.set_strv("osk-layouts", refs.as_slice()));
            }
            None => {
                self.memory.borrow_mut().layouts = ids;
                self.notify();
            }
        }
    }

    pub fn current_layout(&self) -> &'static Layout {
        let id = match &self.settings {
            Some(settings) => settings.string("osk-layout").to_string(),
            None => self.memory.borrow().current.clone(),
        };
        let enabled = self.enabled_layouts();
        enabled.iter().copied().find(|l| l.id == id).unwrap_or(enabled[0])
    }

    pub fn set_current_layout(&self, id: &str) {
        match &self.settings {
            Some(settings) => {
                logged(settings.set_string("osk-layout", id));
            }
            None => {
                self.memory.borrow_mut().current = id.to_string();
                self.notify();
            }
        }
    }

    /// The enabled layout after the current one, wrapping.
    pub fn next_layout(&self) -> &'static Layout {
        let enabled = self.enabled_layouts();
        let current = self.current_layout();
        let index = enabled.iter().position(|l| l.id == current.id).unwrap_or(0);
        enabled[(index + 1) % enabled.len()]
    }

    fn bool_pref(&self, key: &str, memory: impl Fn(&Memory) -> bool) -> bool {
        match &self.settings {
            Some(settings) => settings.boolean(key),
            None => memory(&self.memory.borrow()),
        }
    }

    fn set_bool_pref(&self, key: &str, value: bool, memory: impl Fn(&mut Memory)) {
        match &self.settings {
            Some(settings) => {
                logged(settings.set_boolean(key, value));
            }
            None => {
                memory(&mut self.memory.borrow_mut());
                self.notify();
            }
        }
    }

    pub fn suggestions(&self) -> bool {
        self.bool_pref("osk-suggestions", |m| m.suggestions)
    }

    pub fn set_suggestions(&self, on: bool) {
        self.set_bool_pref("osk-suggestions", on, |m| m.suggestions = on);
    }

    pub fn swipe(&self) -> bool {
        self.bool_pref("osk-swipe", |m| m.swipe)
    }

    pub fn set_swipe(&self, on: bool) {
        self.set_bool_pref("osk-swipe", on, |m| m.swipe = on);
    }

    pub fn dock(&self) -> Dock {
        let top = match &self.settings {
            Some(settings) => settings.string("osk-position") == "top",
            None => self.memory.borrow().dock == Dock::Top,
        };
        if top {
            Dock::Top
        } else {
            Dock::Bottom
        }
    }

    pub fn set_dock(&self, dock: Dock) {
        match &self.settings {
            Some(settings) => {
                logged(settings.set_string("osk-position", if dock == Dock::Top { "top" } else { "bottom" }));
            }
            None => {
                self.memory.borrow_mut().dock = dock;
                self.notify();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The in-memory fallback - the same logic the GSettings path shares.
    // Deliberately not Prefs::load(): looking up the schema source makes
    // GLib cache XDG_DATA_DIRS, which other tests in this process
    // (toplevels.rs) repoint at temporary directories.
    fn in_memory() -> Rc<Prefs> {
        Prefs::with_settings(None)
    }

    #[test]
    fn defaults_are_never_empty_and_include_us() {
        let prefs = in_memory();
        let enabled = prefs.enabled_layouts();
        assert!(!enabled.is_empty());
        assert!(enabled.iter().any(|l| l.id == "us"));
        assert!(prefs.suggestions());
        assert!(!prefs.swipe(), "swipe typing is opt-in");
        assert_eq!(prefs.dock(), Dock::Bottom);
    }

    #[test]
    fn enabling_and_cycling_layouts() {
        let prefs = in_memory();
        prefs.set_enabled("us", true);
        prefs.set_enabled("de", true);
        prefs.set_current_layout("us");
        assert_eq!(prefs.current_layout().id, "us");
        let next = prefs.next_layout();
        prefs.set_current_layout(next.id);
        assert_ne!(prefs.current_layout().id, "us");

        // The last enabled layout cannot be removed.
        for layout in prefs.enabled_layouts() {
            prefs.set_enabled(layout.id, false);
        }
        assert_eq!(prefs.enabled_layouts().len(), 1);
    }

    #[test]
    fn current_falls_back_to_an_enabled_layout() {
        let prefs = in_memory();
        prefs.set_current_layout("no-such-layout");
        assert!(prefs.is_enabled(prefs.current_layout().id));
    }

    #[test]
    fn listeners_fire_on_change() {
        let prefs = in_memory();
        let fired = Rc::new(std::cell::Cell::new(0));
        let counter = fired.clone();
        prefs.connect_changed(move || counter.set(counter.get() + 1));
        prefs.set_swipe(true);
        assert!(prefs.swipe());
        assert!(fired.get() >= 1);
    }
}
