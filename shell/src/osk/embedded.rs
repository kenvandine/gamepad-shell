// Gamepad Shell - on-screen keyboard for the shell's own text fields
//
// What the Settings pages (Network, Bluetooth, Time) and the Store embed:
// a `Keyboard` typing into a local GtkEditable, plus the show/hide and
// tap-to-open plumbing every one of those pages used to duplicate. Each
// page builds one `EmbeddedOsk`, calls `attach()` on its entries, and
// hands `widget()` to whatever overlay floats it (settings_ui.rs's
// whole-page overlay, or the Store's own); gamepad input reaches it
// through `handle_button()`/`handle_stick()` from that page's router.
//
// The text field keeps real GTK focus while the keyboard is up (the keys
// are never focusable - see keyboard.rs's module comment), so its caret
// stays visible and hiding the keyboard needs no focus juggling to hand
// the gamepad back to the page.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use super::keyboard::{InputHint, Keyboard, Options, Target};
use super::layout::{Shortcut, Special};
use crate::gamepad::PadButton;
use crate::vkbd::Mods;

/// Types into one GtkEditable at a time.
#[derive(Default)]
pub struct EditableTarget {
    editable: RefCell<Option<gtk::Editable>>,
    /// Enter emits the entry's "activate" and then closes the keyboard -
    /// for a live-filtering search field (the Store), where there is
    /// nothing more to submit.
    hide_on_enter: bool,
    on_hide: RefCell<Option<Rc<dyn Fn()>>>,
}

impl EditableTarget {
    fn editable(&self) -> Option<gtk::Editable> {
        self.editable.borrow().clone()
    }

    /// The GtkText inside an Entry - where the clipboard/undo actions live.
    fn text_widget(&self) -> Option<gtk::Widget> {
        let editable = self.editable()?;
        Some(editable.delegate().map(|d| d.upcast::<gtk::Widget>()).unwrap_or_else(|| editable.upcast()))
    }

    fn delete_selection(editable: &gtk::Editable) -> bool {
        match editable.selection_bounds() {
            Some((start, end)) if start != end => {
                editable.delete_text(start, end);
                editable.set_position(start);
                true
            }
            _ => false,
        }
    }

    fn move_cursor(editable: &gtk::Editable, to: i32, extend: bool) {
        let len = editable.text().chars().count() as i32;
        let to = to.clamp(0, len);
        if extend {
            let anchor = match editable.selection_bounds() {
                Some((start, end)) if editable.position() == start => end,
                Some((start, _)) => start,
                None => editable.position(),
            };
            editable.select_region(anchor, to);
        } else {
            editable.select_region(to, to);
            editable.set_position(to);
        }
    }

    fn action(&self, name: &str) {
        if let Some(widget) = self.text_widget() {
            let _ = widget.activate_action(name, None);
        }
    }
}

impl Target for EditableTarget {
    fn commit_char(&self, ch: char, mods: Mods) {
        if mods.ctrl {
            let shortcut = match ch.to_ascii_lowercase() {
                'a' => Some(Shortcut::SelectAll),
                'c' => Some(Shortcut::Copy),
                'x' => Some(Shortcut::Cut),
                'v' => Some(Shortcut::Paste),
                'z' => Some(Shortcut::Undo),
                'y' => Some(Shortcut::Redo),
                _ => None,
            };
            if let Some(shortcut) = shortcut {
                self.shortcut(shortcut);
            }
            return;
        }
        if mods.alt {
            return;
        }
        self.commit_text(&ch.to_string());
    }

    fn commit_text(&self, text: &str) {
        let Some(editable) = self.editable() else { return };
        Self::delete_selection(&editable);
        let mut pos = editable.position();
        editable.insert_text(text, &mut pos);
        editable.set_position(pos);
    }

    fn delete_before(&self, count: usize) {
        let Some(editable) = self.editable() else { return };
        let pos = editable.position();
        let start = (pos - count as i32).max(0);
        if start < pos {
            editable.delete_text(start, pos);
        }
    }

    fn special(&self, special: Special, mods: Mods) {
        let Some(editable) = self.editable() else { return };
        let pos = editable.position();
        let len = editable.text().chars().count() as i32;
        match special {
            Special::Backspace => {
                if !Self::delete_selection(&editable) && pos > 0 {
                    editable.delete_text(pos - 1, pos);
                }
            }
            Special::Delete => {
                if !Self::delete_selection(&editable) && pos < len {
                    editable.delete_text(pos, pos + 1);
                }
            }
            Special::Left => Self::move_cursor(&editable, pos - 1, mods.shift),
            Special::Right => Self::move_cursor(&editable, pos + 1, mods.shift),
            Special::Home | Special::Up | Special::PageUp => Self::move_cursor(&editable, 0, mods.shift),
            Special::End | Special::Down | Special::PageDown => Self::move_cursor(&editable, len, mods.shift),
            Special::Enter => {
                // Not editable.activate() - gtk_widget_activate() is a
                // no-op for GtkEntry in this GTK version (its class
                // registers no activate-signal); emitting "activate"
                // directly still reaches every connect_activate() handler
                // (e.g. the Wi-Fi password field's connect attempt).
                if editable.is::<gtk::Entry>() || editable.is::<gtk::Text>() {
                    editable.emit_by_name::<()>("activate", &[]);
                }
                if self.hide_on_enter {
                    if let Some(on_hide) = self.on_hide.borrow().clone() {
                        on_hide();
                    }
                }
            }
            // Nothing sensible to do in a one-line field.
            _ => {}
        }
    }

    fn shortcut(&self, shortcut: Shortcut) {
        match shortcut {
            Shortcut::Copy => self.action("clipboard.copy"),
            Shortcut::Cut => self.action("clipboard.cut"),
            Shortcut::Paste => self.action("clipboard.paste"),
            Shortcut::SelectAll => self.action("selection.select-all"),
            Shortcut::Undo => self.action("text.undo"),
            Shortcut::Redo => self.action("text.redo"),
            Shortcut::Find | Shortcut::Save | Shortcut::AltTab => {}
        }
    }

    fn text_before_cursor(&self) -> Option<String> {
        let editable = self.editable()?;
        if self.hint() == InputHint::Sensitive {
            // Never read a password back, not even to suggest words.
            return Some(String::new());
        }
        let pos = editable.position().max(0) as usize;
        Some(editable.text().chars().take(pos).collect())
    }

    fn hint(&self) -> InputHint {
        let Some(editable) = self.editable() else { return InputHint::Text };
        let (purpose, hints, visible) = if let Some(entry) = editable.downcast_ref::<gtk::Entry>() {
            // The "visibility" property (password dots), not widget
            // visibility - gtk4-rs names its getter is_visible() too.
            (entry.input_purpose(), entry.input_hints(), entry.property::<bool>("visibility"))
        } else if let Some(text) = editable.downcast_ref::<gtk::Text>() {
            (text.input_purpose(), text.input_hints(), text.property::<bool>("visibility"))
        } else {
            (gtk::InputPurpose::FreeForm, gtk::InputHints::NONE, true)
        };
        match purpose {
            _ if !visible => InputHint::Sensitive,
            gtk::InputPurpose::Password | gtk::InputPurpose::Pin => InputHint::Sensitive,
            gtk::InputPurpose::Number | gtk::InputPurpose::Digits | gtk::InputPurpose::Phone => InputHint::Number,
            _ if hints.contains(gtk::InputHints::NO_SPELLCHECK) => InputHint::Plain,
            _ => InputHint::Text,
        }
    }

    fn is_local(&self) -> bool {
        true
    }
}

struct Inner {
    keyboard: Rc<Keyboard>,
    target: Rc<EditableTarget>,
    /// Scrollable page content given bottom margin while shown - see
    /// `super::set_overlay_visible()`.
    content: RefCell<Option<gtk::Widget>>,
}

/// A page's keyboard. Cheap to clone (shared inside).
#[derive(Clone)]
pub struct EmbeddedOsk(Rc<Inner>);

impl EmbeddedOsk {
    pub fn new(hide_on_enter: bool) -> EmbeddedOsk {
        let target = Rc::new(EditableTarget { hide_on_enter, ..Default::default() });
        let keyboard = Keyboard::new(target.clone(), Options::default());
        keyboard.widget().set_visible(false);
        let osk = EmbeddedOsk(Rc::new(Inner { keyboard, target, content: RefCell::new(None) }));

        let weak = Rc::downgrade(&osk.0);
        let hide: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(inner) = weak.upgrade() {
                EmbeddedOsk(inner).hide();
            }
        });
        *osk.0.target.on_hide.borrow_mut() = Some(hide.clone());
        osk.0.keyboard.set_on_hide(move || hide());
        osk
    }

    /// The page's scrollable content, so it can make room while the
    /// keyboard floats over it. Optional.
    pub fn set_content(&self, content: &impl IsA<gtk::Widget>) {
        *self.0.content.borrow_mut() = Some(content.clone().upcast());
    }

    pub fn widget(&self) -> gtk::Widget {
        self.0.keyboard.widget()
    }

    pub fn is_visible(&self) -> bool {
        self.widget().is_visible()
    }

    fn set_visible(&self, visible: bool) {
        match self.0.content.borrow().as_ref() {
            Some(content) => super::set_overlay_visible(&self.widget(), content, visible),
            None => self.widget().set_visible(visible),
        }
    }

    /// Targets `editable`, shows the keyboard, and resets it for a new
    /// typing session. The field takes (and keeps) GTK focus, which also
    /// scrolls it into view above the keyboard.
    pub fn show_for(&self, editable: gtk::Editable) {
        *self.0.target.editable.borrow_mut() = Some(editable.clone());
        self.set_visible(true);
        if !editable.has_focus() {
            editable.grab_focus();
        }
        self.0.keyboard.reset();
    }

    /// Hides the keyboard. Focus stays on (or returns to) the field it
    /// was typing into, so the gamepad picks up right where it left off.
    pub fn hide(&self) {
        if !self.is_visible() {
            return;
        }
        self.set_visible(false);
        if let Some(editable) = self.0.target.editable.borrow_mut().take() {
            editable.grab_focus();
        }
    }

    /// Opens the keyboard when `entry` is actually tapped or clicked -
    /// not merely when d-pad navigation passes focus through it on the
    /// way somewhere else (that used to hijack the next Down press - see
    /// settings_network_ui.rs's history). A controller's A on a focused
    /// entry reaches `show_for()` through the page's router instead.
    ///
    /// `Capture`, not GTK's default `Bubble`: an `Entry`/`Text` already
    /// runs its own built-in click gesture (placing the caret, starting a
    /// selection drag) at target/bubble phase, and on a real touchscreen
    /// that one reliably wins the sequence before a same-phase gesture
    /// added later - via `add_controller()`, same as this - ever sees the
    /// press (confirmed live: A/mouse-click opened the keyboard, a finger
    /// tap on the same field did nothing). Capture phase runs top-down,
    /// before target/bubble, so this always gets first look at the press
    /// regardless; it only reads the event to show the keyboard and
    /// never claims or denies the sequence, so the entry's own caret/
    /// selection handling afterward is unaffected.
    pub fn attach(&self, entry: &impl IsA<gtk::Editable>) {
        let gesture = gtk::GestureClick::new();
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&self.0);
        let editable: gtk::Editable = entry.clone().upcast();
        let target = editable.clone();
        gesture.connect_pressed(move |_, _, _, _| {
            if let Some(inner) = weak.upgrade() {
                EmbeddedOsk(inner).show_for(target.clone());
            }
        });
        editable.add_controller(gesture);
    }

    pub fn handle_button(&self, button: PadButton, pressed: bool) -> bool {
        self.0.keyboard.handle_button(button, pressed)
    }

    pub fn handle_stick(&self, x: f64, y: f64) {
        self.0.keyboard.handle_stick(x, y);
    }
}
