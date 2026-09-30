// Gamepad Shell - lock screen
//
// A full-screen layer-shell surface on the Overlay layer with exclusive
// keyboard focus - above games, the launcher and every other shell
// surface - that only goes away once the device PIN (device_pin.rs) is
// typed on its PinPad. main.rs raises it when the device is about to
// sleep (so the screen that comes back on resume is already the lock
// screen), and at startup when a PIN is set.
//
// While it is up, main.rs routes every gamepad press here and keeps the
// gamepad grabbed (EVIOCGRAB), so neither the launcher underneath nor a
// game reading the evdev nodes sees them. That covers keyboards (the
// exclusive layer-shell focus) and evdev gamepads; a game that reads a
// controller through hidraw instead (e.g. Steam Input) still gets its
// input - it cannot see the screen, but see docs/device-pin.md.
//
// Wrong PINs go through PinStore::attempt(), whose backoff is persisted,
// so restarting the shell does not reset it. If the PIN file vanishes
// while locked (the documented recovery path), the next submit unlocks.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use gp_shell::device_pin::{self, Attempt, PinStore};
use gp_shell::gamepad::{PadButton, PadKind};
use gp_shell::i18n::{gettext, pgettext};
use gp_shell::pin_pad_ui::{self, PinPad};
use gp_shell::status::{clock_text, twelve_hour_preference};

use crate::build_hint_bar;

pub struct LockScreen {
    window: gtk::Window,
    pad: Rc<PinPad>,
    clock: gtk::Label,
    date: gtk::Label,
    interface_settings: Option<gio::Settings>,
    gamepad_settings: Option<gio::Settings>,
    locked: Cell<bool>,
    clock_source: RefCell<Option<glib::SourceId>>,
    wait_source: RefCell<Option<glib::SourceId>>,
    on_unlock: RefCell<Option<Box<dyn Fn()>>>,
    glyphs: Vec<(gtk::Label, PadButton)>,
}

pub fn build(app: &adw::Application) -> Rc<LockScreen> {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-shell-lock"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.add_css_class("lock-window");

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_valign(gtk::Align::Center);
    content.set_halign(gtk::Align::Center);
    content.set_vexpand(true);

    let clock = gtk::Label::new(None);
    clock.add_css_class("lock-clock");
    content.append(&clock);
    let date = gtk::Label::new(None);
    date.add_css_class("lock-date");
    content.append(&date);

    let pad = PinPad::new();
    pad.set_title(&gettext("Enter your PIN"));
    content.append(&pad.widget());
    root.append(&content);

    let hints = build_hint_bar(
        &PadKind::fallback(),
        &[(PadButton::A, pgettext("hint bar", "Select")), (PadButton::X, pgettext("hint bar", "Delete"))],
    );
    root.append(&hints.widget);
    window.set_child(Some(&root));
    app.add_window(&window);

    let lock = Rc::new(LockScreen {
        window,
        pad,
        clock,
        date,
        interface_settings: gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
            .map(|_| gio::Settings::new("org.gnome.desktop.interface")),
        gamepad_settings: gp_shell::gamepad_settings::settings(),
        locked: Cell::new(false),
        clock_source: RefCell::new(None),
        wait_source: RefCell::new(None),
        on_unlock: RefCell::new(None),
        glyphs: hints.glyphs,
    });

    let weak = Rc::downgrade(&lock);
    lock.pad.connect_submit(move |pin| {
        let Some(lock) = weak.upgrade() else { return };
        let weak = Rc::downgrade(&lock);
        pin_pad_ui::check_pin(&lock.pad, pin, move |attempt| {
            let Some(lock) = weak.upgrade() else { return };
            match attempt {
                Attempt::Correct | Attempt::NoPin => lock.unlock(),
                Attempt::Wrong { wait_secs, .. } | Attempt::TooSoon { wait_secs } if wait_secs > 0 => lock.start_wait(),
                _ => lock.pad.focus_default(),
            }
        });
    });

    lock
}

impl LockScreen {
    pub fn hint_glyphs(&self) -> Vec<(gtk::Label, PadButton)> {
        self.glyphs.clone()
    }

    pub fn is_locked(&self) -> bool {
        self.locked.get()
    }

    /// Called once the right PIN has been typed.
    pub fn set_on_unlock(&self, handler: impl Fn() + 'static) {
        *self.on_unlock.borrow_mut() = Some(Box::new(handler));
    }

    /// Shows the lock screen if a PIN is set. `false` if there is none
    /// (nothing was shown).
    pub fn lock(self: &Rc<Self>) -> bool {
        if !PinStore::default().is_set() {
            return false;
        }
        if !self.locked.replace(true) {
            self.pad.clear();
            self.pad.set_message("", false);
            self.update_clock();
            let weak = Rc::downgrade(self);
            let source = glib::timeout_add_seconds_local(1, move || {
                let Some(lock) = weak.upgrade() else { return glib::ControlFlow::Break };
                lock.update_clock();
                glib::ControlFlow::Continue
            });
            if let Some(old) = self.clock_source.replace(Some(source)) {
                old.remove();
            }
        }
        self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        self.window.present();
        self.pad.focus_default();
        self.start_wait();
        true
    }

    fn unlock(&self) {
        if !self.locked.replace(false) {
            return;
        }
        if let Some(source) = self.clock_source.take() {
            source.remove();
        }
        if let Some(source) = self.wait_source.take() {
            source.remove();
        }
        self.pad.clear();
        self.window.set_keyboard_mode(KeyboardMode::None);
        self.window.set_visible(false);
        if let Some(handler) = self.on_unlock.borrow().as_ref() {
            handler();
        }
    }

    fn update_clock(&self) {
        // Same 12h/24h preference (gamepad schema, falling back to the
        // desktop's) as the top bar's clock - see status.rs's
        // twelve_hour_preference() doc comment.
        let twelve_hour = twelve_hour_preference(self.interface_settings.as_ref(), self.gamepad_settings.as_ref());
        self.clock.set_text(&clock_text(chrono::Local::now(), twelve_hour));

        let Ok(now) = glib::DateTime::now_local() else { return };
        // Localised by the C library's own strftime tables.
        if let Ok(text) = now.format("%A %x") {
            self.date.set_text(&text);
        }
    }

    /// Blocks the pad for as long as the persisted backoff says, with a
    /// live countdown; a no-op when there is no wait.
    fn start_wait(self: &Rc<Self>) {
        let remaining = PinStore::default().wait_secs(device_pin::now_secs());
        if remaining == 0 {
            return;
        }
        self.pad.set_busy(true);
        self.pad.set_message(&pin_pad_ui::wait_message(remaining), true);
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_seconds_local(1, move || {
            let Some(lock) = weak.upgrade() else { return glib::ControlFlow::Break };
            let remaining = PinStore::default().wait_secs(device_pin::now_secs());
            if remaining == 0 || !lock.locked.get() {
                lock.wait_source.take();
                lock.pad.set_busy(false);
                lock.pad.set_message("", false);
                lock.pad.focus_default();
                return glib::ControlFlow::Break;
            }
            lock.pad.set_message(&pin_pad_ui::wait_message(remaining), true);
            glib::ControlFlow::Continue
        });
        if let Some(old) = self.wait_source.replace(Some(source)) {
            old.remove();
        }
    }

    /// Gamepad presses while locked. Everything else (Guide, chords,
    /// B, ...) is swallowed.
    pub fn handle_button(&self, button: PadButton) {
        if !self.pad.contains_focus() {
            self.pad.focus_default();
        }
        self.pad.handle_button(button);
    }
}
