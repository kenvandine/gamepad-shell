// Gamepad Shell - Settings: Security page (GTK widget)
//
// Sets, changes or removes the device PIN (see device_pin.rs) that the
// lock screen asks for whenever the screen wakes up (including from a
// blanked/idle screen, not just a real suspend) or the device starts up.
// Changing or removing it first asks for the current one - through the
// same persisted wrong-attempt backoff as the lock screen, so this page
// is not a way around it on a device someone left unlocked.
//
// Two views in a stack: the overview (status and buttons) and the PIN
// pad. settings_ui.rs forwards gamepad presses to `handle_button()`
// first, so the pad gets its D-pad/X/Start and B backs out of the pad
// rather than out of the page.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::Cell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::device_pin::{Attempt, PinStore};
use crate::gamepad::PadButton;
use crate::i18n::gettext;
use crate::pin_pad_ui::{self, PinPad};

pub struct SecurityPageState {
    stack: gtk::Stack,
    status: gtk::Label,
    set_button: gtk::Button,
    change_button: gtk::Button,
    remove_button: gtk::Button,
    cancel_button: gtk::Button,
    pad: Rc<PinPad>,
    /// Bumped whenever a flow starts or is abandoned, so a PIN check still
    /// running in the background can tell it no longer applies.
    generation: Cell<u64>,
}

fn next_generation(state: &SecurityPageState) -> u64 {
    let generation = state.generation.get().wrapping_add(1);
    state.generation.set(generation);
    generation
}

fn section_title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-section-title");
    label.set_halign(gtk::Align::Start);
    label
}

fn description(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-option-description");
    label.set_halign(gtk::Align::Start);
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}

fn option_button(text: &str) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.add_css_class("settings-option-row");
    button.set_hexpand(true);
    if let Some(label) = button.child().and_downcast::<gtk::Label>() {
        label.set_halign(gtk::Align::Start);
    }
    button
}

fn refresh(state: &SecurityPageState) {
    let set = PinStore::default().is_set();
    state.status.set_text(&if set {
        gettext("A PIN is set. It is asked for whenever the screen wakes up or the device starts up.")
    } else {
        gettext("No PIN is set. Anyone holding the device can use it.")
    });
    state.set_button.set_visible(!set);
    state.change_button.set_visible(set);
    state.remove_button.set_visible(set);
}

fn show_overview(state: &Rc<SecurityPageState>) {
    // A confirmed new PIN is being written; its completion comes back here.
    if state.pad.is_saving() {
        return;
    }
    next_generation(state);
    state.pad.set_busy(false);
    state.pad.clear();
    refresh(state);
    state.stack.set_visible_child_name("overview");
    let target = if state.set_button.is_visible() { &state.set_button } else { &state.change_button };
    target.grab_focus();
}

fn show_pad(state: &Rc<SecurityPageState>) {
    state.stack.set_visible_child_name("pad");
    state.pad.focus_default();
}

fn start_set(state: &Rc<SecurityPageState>) {
    next_generation(state);
    let weak = Rc::downgrade(state);
    pin_pad_ui::start_set_pin(&state.pad, move |saved| {
        if let Some(state) = weak.upgrade() {
            if saved {
                show_overview(&state);
            }
        }
    });
    show_pad(state);
}

/// Asks for the current PIN, then runs `then` once it has been given.
fn confirm_current(state: &Rc<SecurityPageState>, then: impl Fn(&Rc<SecurityPageState>) + 'static) {
    state.pad.clear();
    state.pad.set_title(&gettext("Enter your current PIN"));
    state.pad.set_message("", false);
    let flow = next_generation(state);
    let then = Rc::new(then);
    let weak = Rc::downgrade(state);
    state.pad.connect_submit(move |pin| {
        let Some(state) = weak.upgrade() else { return };
        let then = then.clone();
        let weak = Rc::downgrade(&state);
        let check_weak = weak.clone();
        // Cancelled, left the page or started something else while the
        // (slow) check ran: leave the pad alone and don't carry on.
        let still_current = move || {
            check_weak.upgrade().is_some_and(|state| {
                state.generation.get() == flow && state.stack.visible_child_name().as_deref() == Some("pad")
            })
        };
        pin_pad_ui::check_pin_if(&state.pad, pin, still_current, move |attempt| {
            let Some(state) = weak.upgrade() else { return };
            if matches!(attempt, Attempt::Correct | Attempt::NoPin) {
                then(&state);
            }
        });
    });
    show_pad(state);
}

fn remove_pin(state: &Rc<SecurityPageState>) {
    if let Err(error) = PinStore::default().remove() {
        tracing::warn!(%error, "could not remove the device PIN");
        state.pad.set_message(&gettext("Couldn't remove the PIN"), true);
        return;
    }
    show_overview(state);
}

pub fn build_security_settings_page() -> (gtk::Widget, Rc<SecurityPageState>) {
    let overview = gtk::Box::new(gtk::Orientation::Vertical, 14);
    overview.append(&section_title(&gettext("Device PIN")));
    let status = description("");
    overview.append(&status);
    let set_button = option_button(&gettext("Set a PIN"));
    let change_button = option_button(&gettext("Change PIN"));
    let remove_button = option_button(&gettext("Remove PIN"));
    overview.append(&set_button);
    overview.append(&change_button);
    overview.append(&remove_button);
    overview.append(&description(&gettext(
        "The lock screen covers games too, but a game keeps running underneath it. Forgot the PIN? See the troubleshooting chapter of the user guide.",
    )));

    let pad = PinPad::new();
    let pad_view = gtk::Box::new(gtk::Orientation::Vertical, 18);
    pad_view.set_valign(gtk::Align::Center);
    pad_view.append(&pad.widget());
    let cancel_button = gtk::Button::with_label(&gettext("Cancel"));
    cancel_button.add_css_class("settings-option-row");
    cancel_button.set_halign(gtk::Align::Center);
    pad_view.append(&cancel_button);

    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.add_named(&overview, Some("overview"));
    stack.add_named(&pad_view, Some("pad"));

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&stack));
    scroller.set_vexpand(true);
    scroller.set_min_content_height(0);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("security-page");
    root.append(&scroller);

    let state = Rc::new(SecurityPageState { stack, status, set_button, change_button, remove_button, cancel_button, pad, generation: Cell::new(0) });

    let connect = |button: &gtk::Button, action: fn(&Rc<SecurityPageState>)| {
        let weak = Rc::downgrade(&state);
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                action(&state);
            }
        });
    };
    connect(&state.set_button, start_set);
    connect(&state.change_button, |state| confirm_current(state, start_set));
    connect(&state.remove_button, |state| confirm_current(state, remove_pin));
    connect(&state.cancel_button, show_overview);
    {
        let weak = Rc::downgrade(&state);
        state.pad.connect_saving_changed(move |saving| {
            if let Some(state) = weak.upgrade() {
                state.cancel_button.set_sensitive(!saving);
            }
        });
    }

    {
        let weak = Rc::downgrade(&state);
        root.connect_map(move |_| {
            if let Some(state) = weak.upgrade() {
                if state.stack.visible_child_name().as_deref() != Some("pad") {
                    refresh(&state);
                }
            }
        });
    }
    {
        // Leaving the page mid-change starts over next time.
        let weak = Rc::downgrade(&state);
        root.connect_unmap(move |_| {
            if let Some(state) = weak.upgrade() {
                // Let a save in flight finish; it shows the overview.
                if state.pad.is_saving() {
                    return;
                }
                next_generation(&state);
                state.stack.set_visible_child_name("overview");
                state.pad.set_busy(false);
                state.pad.clear();
            }
        });
    }
    refresh(&state);

    (root.upcast(), state)
}

/// Gamepad input for this page, ahead of settings_ui.rs's own routing.
/// `true` if consumed.
pub fn handle_button(state: &Rc<SecurityPageState>, button: PadButton) -> bool {
    if state.stack.visible_child_name().as_deref() != Some("pad") {
        return false;
    }
    if state.pad.is_saving() {
        return true;
    }
    let on_pad = state.pad.contains_focus();
    match button {
        PadButton::B => {
            if !pin_pad_ui::set_pin_back(&state.pad) {
                show_overview(state);
            }
            true
        }
        PadButton::Down if on_pad => {
            if !state.pad.handle_button(button) {
                state.cancel_button.grab_focus();
            }
            true
        }
        PadButton::Up if state.cancel_button.has_focus() => {
            state.pad.focus_cursor();
            true
        }
        _ if on_pad => state.pad.handle_button(button),
        PadButton::X | PadButton::Start => state.pad.handle_button(button),
        _ => false,
    }
}
