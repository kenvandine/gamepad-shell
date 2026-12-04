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
// With more than one player profile (profiles.rs) it is also where
// players switch: a row of player tiles above the pad, LB/RB to pick
// one. The right PIN for this account's own player unlocks as before;
// the right PIN for another player (or A on "Play as ..." for a player
// with no PIN) asks gamepadd to hand the device over, which ends this
// session and starts theirs, already unlocked. main.rs also opens it
// from the power menu's "Switch player", where B goes back.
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
use gp_shell::profiles::{self, ProfileInfo};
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
    tiles: gtk::Box,
    play_button: gtk::Button,
    /// The "Next player" hint, shown only with more than one player.
    player_hint: Option<gtk::Widget>,
    /// The "Back" hint, shown only when opened from the power menu.
    back_hint: Option<gtk::Widget>,
    profiles: RefCell<Vec<ProfileInfo>>,
    selected: Cell<usize>,
    /// Opened from the power menu, by a player who is already unlocked:
    /// B closes it again.
    cancellable: Cell<bool>,
    /// A switch is under way; this session is about to end.
    switching: Cell<bool>,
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

    let tiles = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    tiles.add_css_class("lock-players");
    tiles.set_halign(gtk::Align::Center);
    tiles.set_visible(false);
    content.append(&tiles);

    let pad = PinPad::new();
    pad.set_title(&gettext("Enter your PIN"));
    content.append(&pad.widget());

    let play_button = gtk::Button::with_label("");
    play_button.add_css_class("lock-play-button");
    play_button.set_halign(gtk::Align::Center);
    play_button.set_visible(false);
    content.append(&play_button);
    root.append(&content);

    let hints = build_hint_bar(
        &PadKind::fallback(),
        &[
            (PadButton::R1, pgettext("hint bar", "Next player")),
            (PadButton::A, pgettext("hint bar", "Select")),
            (PadButton::X, pgettext("hint bar", "Delete")),
            (PadButton::B, pgettext("hint bar", "Back")),
        ],
    );
    let hint_for = |wanted: PadButton| hints.glyphs.iter().find(|(_, b)| *b == wanted).and_then(|(glyph, _)| glyph.parent());
    let player_hint = hint_for(PadButton::R1);
    let back_hint = hint_for(PadButton::B);
    for hint in [&player_hint, &back_hint].into_iter().flatten() {
        hint.set_visible(false);
    }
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
        tiles,
        play_button,
        player_hint,
        back_hint,
        profiles: RefCell::new(Vec::new()),
        selected: Cell::new(0),
        cancellable: Cell::new(false),
        switching: Cell::new(false),
    });

    let weak = Rc::downgrade(&lock);
    lock.pad.connect_submit(move |pin| {
        let Some(lock) = weak.upgrade() else { return };
        let target = lock.selected_profile().filter(|p| !p.is_me());
        let weak = Rc::downgrade(&lock);
        let store = target.as_ref().map(|p| PinStore::for_profile(&p.id)).unwrap_or_default();
        let target_id = target.map(|p| p.id);
        let check_weak = weak.clone();
        let expected = target_id.clone();
        // Moved to another player while the check ran: drop the result.
        let still_current = move || {
            check_weak.upgrade().is_some_and(|lock| lock.selected_profile().filter(|p| !p.is_me()).map(|p| p.id) == expected)
        };
        pin_pad_ui::check_pin_with(&lock.pad, store, pin, still_current, move |attempt| {
            let Some(lock) = weak.upgrade() else { return };
            match (attempt, &target_id) {
                (Attempt::Correct | Attempt::NoPin, Some(id)) => lock.switch_to(id),
                (Attempt::Correct | Attempt::NoPin, None) => lock.unlock(),
                (Attempt::Wrong { wait_secs, .. } | Attempt::TooSoon { wait_secs }, _) if wait_secs > 0 => lock.start_wait(),
                _ => lock.pad.focus_default(),
            }
        });
    });
    let weak = Rc::downgrade(&lock);
    lock.play_button.connect_clicked(move |_| {
        let Some(lock) = weak.upgrade() else { return };
        match lock.selected_profile() {
            Some(p) if p.is_me() => lock.unlock(),
            Some(p) => lock.switch_to(&p.id),
            None => {}
        }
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
        self.cancellable.set(false);
        self.show(None);
        true
    }

    /// At startup with several players: the player tiles first, even
    /// where no PIN is set. `false` with a single player.
    pub fn show_player_picker(self: &Rc<Self>) -> bool {
        if profiles::list().len() < 2 {
            return false;
        }
        self.cancellable.set(false);
        self.show(None);
        true
    }

    /// The power menu's "Switch player": the same screen, with the next
    /// player picked and B to go back. `false` with only one player.
    pub fn open_switcher(self: &Rc<Self>) -> bool {
        if profiles::list().len() < 2 {
            return false;
        }
        self.cancellable.set(true);
        self.show(Some(1));
        true
    }

    /// Whether to offer "Switch player" at all.
    pub fn can_switch() -> bool {
        profiles::list().len() >= 2
    }

    /// `offset`: which player to pick, counted on from this account's own.
    fn show(self: &Rc<Self>, offset: Option<usize>) {
        self.load_profiles(offset.unwrap_or(0));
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
        self.select(self.selected.get());
        if let Some(hint) = &self.back_hint {
            hint.set_visible(self.cancellable.get());
        }
    }

    fn load_profiles(&self, offset: usize) {
        let all = profiles::list();
        let me = all.iter().position(ProfileInfo::is_me).unwrap_or(0);
        let selected = if all.is_empty() { 0 } else { (me + offset) % all.len() };
        while let Some(child) = self.tiles.first_child() {
            self.tiles.remove(&child);
        }
        let several = all.len() > 1;
        if several {
            for profile in &all {
                let tile = gtk::Box::new(gtk::Orientation::Vertical, 8);
                tile.add_css_class("lock-player");
                tile.append(&profiles::avatar(profile, 72));
                let name = gtk::Label::new(Some(&profile.name));
                name.add_css_class("lock-player-name");
                name.set_max_width_chars(12);
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                tile.append(&name);
                self.tiles.append(&tile);
            }
        }
        self.tiles.set_visible(several);
        if let Some(hint) = &self.player_hint {
            hint.set_visible(several);
        }
        *self.profiles.borrow_mut() = all;
        self.selected.set(selected);
    }

    /// The picked player, `None` on a single-player device (or without
    /// gamepadd), where the pad is this account's own as always.
    fn selected_profile(&self) -> Option<ProfileInfo> {
        let all = self.profiles.borrow();
        (all.len() > 1).then(|| all.get(self.selected.get()).cloned()).flatten()
    }

    fn select(self: &Rc<Self>, index: usize) {
        if self.switching.get() {
            return;
        }
        self.selected.set(index);
        let mut child = self.tiles.first_child();
        let mut i = 0;
        while let Some(tile) = child {
            if i == index {
                tile.add_css_class("selected");
            } else {
                tile.remove_css_class("selected");
            }
            child = tile.next_sibling();
            i += 1;
        }
        if let Some(source) = self.wait_source.take() {
            source.remove();
        }
        self.pad.clear();
        self.pad.set_busy(false);
        self.pad.set_message("", false);
        match self.selected_profile() {
            None => {
                self.pad.set_title(&gettext("Enter your PIN"));
                self.show_pad(true);
            }
            Some(p) if p.is_me() => {
                self.pad.set_title(&gettext("Enter your PIN"));
                // No PIN of our own (only reachable from the power menu,
                // already unlocked): just a way back.
                if p.has_pin() {
                    self.show_pad(true);
                } else {
                    self.play_button.set_label(&gettext("Keep playing"));
                    self.show_pad(false);
                }
            }
            Some(p) if p.pin == "none" => {
                self.play_button.set_label(&gettext("Play as {name}").replace("{name}", &p.name));
                self.show_pad(false);
            }
            Some(p) => {
                self.pad.set_title(&gettext("Enter {name}'s PIN").replace("{name}", &p.name));
                self.show_pad(true);
                if p.pin == "damaged" {
                    self.pad.set_message(&gettext("This player's PIN can't be read. The device owner can remove it in Settings > Players."), true);
                }
            }
        }
        self.start_wait();
    }

    fn show_pad(&self, pad: bool) {
        self.pad.widget().set_visible(pad);
        self.play_button.set_visible(!pad);
        if pad {
            self.pad.focus_default();
        } else {
            self.play_button.grab_focus();
        }
    }

    fn step(self: &Rc<Self>, delta: isize) {
        let count = self.profiles.borrow().len();
        if count < 2 {
            return;
        }
        let next = (self.selected.get() as isize + delta).rem_euclid(count as isize) as usize;
        self.select(next);
    }

    /// The store behind the pad right now.
    fn selected_store(&self) -> PinStore {
        self.selected_profile().filter(|p| !p.is_me()).map(|p| PinStore::for_profile(&p.id)).unwrap_or_default()
    }

    /// Asks gamepadd to hand the device to `id` (its PIN, if any, has
    /// just been given to CheckPin). This session ends soon after.
    fn switch_to(self: &Rc<Self>, id: &str) {
        let name = self.profiles.borrow().iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        self.switching.set(true);
        self.pad.set_busy(true);
        self.play_button.set_sensitive(false);
        let weak = Rc::downgrade(self);
        let target = id.to_string();
        device_pin::run_in_background(
            move || profiles::switch_to(&target),
            move |result| {
                let Some(lock) = weak.upgrade() else { return };
                match result {
                    Ok(()) => {
                        tracing::info!("handing the device to another player");
                        // No PIN pad left on screen while the session changes
                        // over, whether or not a PIN was involved.
                        lock.pad.widget().set_visible(false);
                        lock.play_button.set_label(&gettext("Switching to {name}\u{2026}").replace("{name}", &name));
                        lock.play_button.set_visible(true);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not switch player");
                        lock.switching.set(false);
                        lock.play_button.set_sensitive(true);
                        let index = lock.selected.get();
                        lock.select(index);
                        lock.pad.set_message(&gettext("Couldn't switch players. Try again in a moment."), true);
                    }
                }
            },
        );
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
        let store = self.selected_store();
        let remaining = store.wait_secs(device_pin::now_secs());
        if remaining == 0 {
            return;
        }
        self.pad.set_busy(true);
        self.pad.set_message(&pin_pad_ui::wait_message(remaining), true);
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_seconds_local(1, move || {
            let Some(lock) = weak.upgrade() else { return glib::ControlFlow::Break };
            let remaining = store.wait_secs(device_pin::now_secs());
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
    pub fn handle_button(self: &Rc<Self>, button: PadButton) {
        if self.switching.get() {
            return;
        }
        match button {
            PadButton::L1 => return self.step(-1),
            PadButton::R1 => return self.step(1),
            PadButton::B if self.cancellable.get() && !self.pad.is_busy() => {
                self.cancellable.set(false);
                return self.unlock();
            }
            _ => {}
        }
        if self.play_button.is_visible() {
            if button == PadButton::A {
                self.play_button.emit_clicked();
            }
            return;
        }
        if !self.pad.contains_focus() {
            self.pad.focus_default();
        }
        self.pad.handle_button(button);
    }
}
