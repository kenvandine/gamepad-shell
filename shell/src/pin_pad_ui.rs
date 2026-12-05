// Gamepad Shell - numeric PIN pad (GTK widget)
//
// A phone-style 3x4 keypad (1-9, then Backspace, 0, OK) under a row of
// dots, one per digit typed - the lock screen, first-boot setup and
// Settings > Security all use it rather than the full on-screen keyboard,
// since a PIN is only ever digits.
//
// Gamepad: the D-pad moves between keys (tracked here by grid position
// rather than left to GTK's child_focus(), so it wraps predictably), A
// presses the focused key, X is Backspace and Start submits - whoever
// owns the pad forwards presses to `handle_button()`. Touch and a
// physical keyboard's digits/Backspace/Enter work too.
//
// `start_set_pin()` drives the "choose a PIN, then type it again" flow
// (device_pin::PinSetupFlow) on a pad, for first-boot setup and Settings.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::device_pin::{self, PinSetupFlow, PinStore, SetupError, SetupStage, MAX_DIGITS, MIN_DIGITS};
use crate::gamepad::PadButton;
use crate::i18n::{fmt, gettext, ngettext, pgettext};

const COLUMNS: usize = 3;
const ROWS: usize = 4;
const BACKSPACE: usize = 9;
const ZERO: usize = 10;
const OK: usize = 11;
const CENTER: usize = 4;

type SubmitHandler = Box<dyn Fn(String)>;

pub struct PinPad {
    root: gtk::Box,
    title: gtk::Label,
    message: gtk::Label,
    dots: Vec<gtk::Label>,
    keys: Vec<gtk::Button>,
    grid: gtk::Grid,
    entry: RefCell<String>,
    busy: Cell<bool>,
    /// A new PIN is being written; hosts keep their way out (Skip,
    /// Cancel, B) shut until it's done.
    saving: Cell<bool>,
    on_saving_changed: RefCell<Vec<Box<dyn Fn(bool)>>>,
    on_submit: RefCell<Option<SubmitHandler>>,
    /// Set while `start_set_pin()` drives this pad.
    setup_flow: RefCell<Option<Rc<RefCell<PinSetupFlow>>>>,
}

impl PinPad {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 18);
        root.add_css_class("pin-pad");
        root.set_halign(gtk::Align::Center);

        let title = gtk::Label::new(None);
        title.add_css_class("pin-pad-title");
        title.set_wrap(true);
        title.set_justify(gtk::Justification::Center);
        root.append(&title);

        let dots_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        dots_row.set_halign(gtk::Align::Center);
        dots_row.add_css_class("pin-pad-dots");
        let dots: Vec<gtk::Label> = (0..MAX_DIGITS)
            .map(|_| {
                // Empty: the CSS draws the hollow and filled circles.
                let dot = gtk::Label::new(None);
                dot.add_css_class("pin-pad-dot");
                dots_row.append(&dot);
                dot
            })
            .collect();
        root.append(&dots_row);

        let message = gtk::Label::new(None);
        message.add_css_class("pin-pad-message");
        message.set_wrap(true);
        message.set_justify(gtk::Justification::Center);
        root.append(&message);

        let grid = gtk::Grid::new();
        grid.set_row_spacing(12);
        grid.set_column_spacing(12);
        grid.set_halign(gtk::Align::Center);
        grid.add_css_class("pin-pad-grid");
        let mut keys = Vec::with_capacity(COLUMNS * ROWS);
        for index in 0..COLUMNS * ROWS {
            let button = match index {
                BACKSPACE => {
                    let button = gtk::Button::from_icon_name("edit-clear-symbolic");
                    button.set_tooltip_text(Some(&pgettext("PIN pad key", "Delete")));
                    button.update_property(&[gtk::accessible::Property::Label(&pgettext("PIN pad key", "Delete"))]);
                    button
                }
                OK => gtk::Button::with_label(&pgettext("PIN pad key", "OK")),
                ZERO => gtk::Button::with_label("0"),
                digit => gtk::Button::with_label(&(digit + 1).to_string()),
            };
            button.add_css_class("pin-pad-key");
            if index == OK {
                button.add_css_class("suggested-action");
            }
            grid.attach(&button, (index % COLUMNS) as i32, (index / COLUMNS) as i32, 1, 1);
            keys.push(button);
        }
        root.append(&grid);

        let pad = Rc::new(Self {
            root,
            title,
            message,
            dots,
            keys,
            grid,
            entry: RefCell::new(String::new()),
            busy: Cell::new(false),
            saving: Cell::new(false),
            on_saving_changed: RefCell::new(Vec::new()),
            on_submit: RefCell::new(None),
            setup_flow: RefCell::new(None),
        });

        for (index, button) in pad.keys.iter().enumerate() {
            let weak = Rc::downgrade(&pad);
            button.connect_clicked(move |_| {
                let Some(pad) = weak.upgrade() else { return };
                match index {
                    BACKSPACE => pad.backspace(),
                    OK => pad.submit(),
                    ZERO => pad.push_digit('0'),
                    digit => pad.push_digit(char::from(b'1' + digit as u8)),
                }
            });
        }

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&pad);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(pad) = weak.upgrade() else { return glib::Propagation::Proceed };
            if let Some(digit) = key.to_unicode().filter(char::is_ascii_digit) {
                pad.push_digit(digit);
                return glib::Propagation::Stop;
            }
            match key {
                gtk::gdk::Key::BackSpace => pad.backspace(),
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => pad.submit(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        pad.root.add_controller(keys);

        pad.refresh_dots();
        pad
    }

    pub fn widget(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    pub fn set_title(&self, text: &str) {
        self.title.set_text(text);
    }

    /// A line under the dots; `error` shows it in the warning style.
    pub fn set_message(&self, text: &str, error: bool) {
        self.message.set_text(text);
        if error {
            self.message.add_css_class("error");
        } else {
            self.message.remove_css_class("error");
        }
    }

    pub fn clear(&self) {
        self.entry.borrow_mut().clear();
        self.refresh_dots();
    }

    /// While busy (a slow hash is running, or a wrong-PIN wait) keys
    /// do nothing.
    pub fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        for key in &self.keys {
            key.set_sensitive(!busy);
        }
        if !busy && !self.keys.iter().any(|key| key.has_focus()) && self.root.is_mapped() {
            self.keys[CENTER].grab_focus();
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.get()
    }

    pub fn is_saving(&self) -> bool {
        self.saving.get()
    }

    pub fn connect_saving_changed(&self, handler: impl Fn(bool) + 'static) {
        self.on_saving_changed.borrow_mut().push(Box::new(handler));
    }

    fn set_saving(&self, saving: bool) {
        self.saving.set(saving);
        self.set_busy(saving);
        for handler in self.on_saving_changed.borrow().iter() {
            handler(saving);
        }
    }

    /// Replaces whatever handled OK before.
    pub fn connect_submit(&self, handler: impl Fn(String) + 'static) {
        self.setup_flow.borrow_mut().take();
        *self.on_submit.borrow_mut() = Some(Box::new(handler));
    }

    /// Focuses the centre key (the shortest D-pad trip to any other)
    /// but hides the cursor, so a freshly shown pad doesn't look as if
    /// "5" were already chosen. The first D-pad or A press reveals it
    /// without moving or typing.
    pub fn focus_default(&self) {
        self.keys[CENTER].grab_focus();
        self.grid.add_css_class("cursor-hidden");
    }

    /// Focuses the centre key with the cursor showing, for moving onto the
    /// pad from a control next to it.
    pub fn focus_cursor(&self) {
        self.keys[CENTER].grab_focus();
        self.reveal_cursor();
    }

    fn cursor_hidden(&self) -> bool {
        self.grid.has_css_class("cursor-hidden")
    }

    fn reveal_cursor(&self) {
        self.grid.remove_css_class("cursor-hidden");
    }

    pub fn contains_focus(&self) -> bool {
        self.focused_index().is_some()
    }

    fn focused_index(&self) -> Option<usize> {
        self.keys.iter().position(|key| key.has_focus())
    }

    fn push_digit(&self, digit: char) {
        if self.busy.get() {
            return;
        }
        let mut entry = self.entry.borrow_mut();
        if entry.len() < MAX_DIGITS {
            entry.push(digit);
        }
        drop(entry);
        self.refresh_dots();
    }

    fn backspace(&self) {
        if self.busy.get() {
            return;
        }
        self.entry.borrow_mut().pop();
        self.refresh_dots();
    }

    fn submit(&self) {
        if self.busy.get() {
            return;
        }
        let entry = self.entry.borrow().clone();
        if entry.len() < MIN_DIGITS {
            self.set_message(&min_digits_message(), true);
            return;
        }
        if let Some(handler) = self.on_submit.borrow().as_ref() {
            handler(entry);
        }
    }

    fn refresh_dots(&self) {
        let typed = self.entry.borrow().len();
        for (index, dot) in self.dots.iter().enumerate() {
            dot.set_visible(index < typed.max(MIN_DIGITS));
            if index < typed {
                dot.add_css_class("filled");
            } else {
                dot.remove_css_class("filled");
            }
        }
    }

    /// Gamepad input while the pad is showing. `false` for anything it
    /// does not use (and for a D-pad press that would leave the grid, so
    /// the caller can move focus elsewhere - e.g. a Skip button).
    pub fn handle_button(&self, button: PadButton) -> bool {
        let Some(index) = self.focused_index() else {
            if matches!(button, PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right) {
                return false;
            }
            return self.handle_action_button(button);
        };
        if self.cursor_hidden() && matches!(button, PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right | PadButton::A) {
            self.reveal_cursor();
            return true;
        }
        let (row, column) = (index / COLUMNS, index % COLUMNS);
        let target = match button {
            PadButton::Up if row > 0 => Some(index - COLUMNS),
            PadButton::Down if row + 1 < ROWS => Some(index + COLUMNS),
            PadButton::Left if column > 0 => Some(index - 1),
            PadButton::Right if column + 1 < COLUMNS => Some(index + 1),
            PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right => return false,
            PadButton::A => {
                self.keys[index].emit_clicked();
                return true;
            }
            _ => return self.handle_action_button(button),
        };
        if let Some(target) = target {
            self.keys[target].grab_focus();
        }
        true
    }

    fn handle_action_button(&self, button: PadButton) -> bool {
        match button {
            PadButton::X => self.backspace(),
            PadButton::Start => self.submit(),
            _ => return false,
        }
        true
    }
}

fn min_digits_message() -> String {
    fmt(&gettext("A PIN has at least {count} digits"), &[("count", &MIN_DIGITS)])
}

/// Walks `pad` through choosing a new PIN - enter, confirm, store (the
/// slow hash runs off the main thread) - then calls `done(true)`, or
/// `done(false)` if it could not be saved.
pub fn start_set_pin(pad: &Rc<PinPad>, done: impl Fn(bool) + 'static) {
    let flow = Rc::new(RefCell::new(PinSetupFlow::default()));
    let done = Rc::new(done);
    pad.clear();
    show_setup_stage(pad, &flow.borrow());
    pad.set_message(&fmt(&gettext("Choose a {count}-digit PIN"), &[("count", &MAX_DIGITS)]), false);

    let weak = Rc::downgrade(pad);
    let flow_for_submit = flow.clone();
    pad.connect_submit(move |entry| {
        let flow = &flow_for_submit;
        let Some(pad) = weak.upgrade() else { return };
        pad.clear();
        let result = flow.borrow_mut().submit(&entry).cloned();
        match result {
            Err(SetupError::TooShort) => pad.set_message(&min_digits_message(), true),
            Err(SetupError::Mismatch) => {
                show_setup_stage(&pad, &flow.borrow());
                pad.set_message(&gettext("The PINs didn't match. Try again."), true);
            }
            Ok(SetupStage::Confirm { .. }) => {
                show_setup_stage(&pad, &flow.borrow());
                pad.set_message("", false);
            }
            Ok(SetupStage::Done { pin }) => {
                // The worker gets the only copy of the plaintext PIN.
                flow.borrow_mut().reset();
                pad.set_saving(true);
                pad.set_message(&gettext("Saving\u{2026}"), false);
                let done = done.clone();
                let pad = pad.clone();
                device_pin::run_in_background(
                    move || PinStore::default().set(&pin),
                    move |result| {
                        pad.set_saving(false);
                        match result {
                            Ok(()) => {
                                pad.set_message("", false);
                                // Finished: nothing left to submit to.
                                pad.setup_flow.borrow_mut().take();
                                pad.on_submit.borrow_mut().take();
                                done(true);
                            }
                            Err(error) => {
                                // Back to Enter (the flow was reset) to try again.
                                show_setup_stage(&pad, &PinSetupFlow::default());
                                tracing::warn!(%error, "could not save the device PIN");
                                pad.set_message(&gettext("Couldn't save the PIN"), true);
                                done(false);
                            }
                        }
                    },
                );
            }
            Ok(SetupStage::Enter) => {}
        }
    });
    *pad.setup_flow.borrow_mut() = Some(flow);
}

/// Steps a pad running `start_set_pin()` back from Confirm to Enter -
/// `false` if it was already at Enter (the caller then leaves the flow).
pub fn set_pin_back(pad: &Rc<PinPad>) -> bool {
    let Some(flow) = pad.setup_flow.borrow().clone() else { return false };
    if !flow.borrow_mut().back() {
        return false;
    }
    pad.clear();
    show_setup_stage(pad, &flow.borrow());
    pad.set_message("", false);
    true
}

fn show_setup_stage(pad: &PinPad, flow: &PinSetupFlow) {
    match flow.stage() {
        SetupStage::Enter => pad.set_title(&gettext("Choose a PIN")),
        SetupStage::Confirm { .. } => pad.set_title(&gettext("Enter the PIN again")),
        SetupStage::Done { .. } => {}
    }
}

/// "Try again in N seconds" / "N minutes".
pub fn wait_message(wait_secs: u64) -> String {
    if wait_secs >= 120 {
        let minutes = wait_secs.div_ceil(60);
        fmt(&ngettext("Too many wrong PINs. Try again in {n} minute.", "Too many wrong PINs. Try again in {n} minutes.", minutes), &[("n", &minutes)])
    } else {
        fmt(&ngettext("Too many wrong PINs. Try again in {n} second.", "Too many wrong PINs. Try again in {n} seconds.", wait_secs), &[("n", &wait_secs)])
    }
}

/// What to tell the player after a wrong or too-early attempt; `None`
/// for Correct/NoPin.
pub fn attempt_message(attempt: device_pin::Attempt) -> Option<String> {
    match attempt {
        device_pin::Attempt::Wrong { wait_secs: 0, failures } => {
            let left = device_pin::FREE_ATTEMPTS.saturating_sub(failures);
            Some(if left > 0 {
                fmt(&ngettext("Wrong PIN. {n} try left before a wait.", "Wrong PIN. {n} tries left before a wait.", left.into()), &[("n", &left)])
            } else {
                gettext("Wrong PIN")
            })
        }
        device_pin::Attempt::Wrong { wait_secs, .. } | device_pin::Attempt::TooSoon { wait_secs } => Some(wait_message(wait_secs)),
        device_pin::Attempt::Damaged => Some(gettext(
            "The saved PIN is damaged, so it can't be checked. See \"I forgot my device PIN\" in the user guide.",
        )),
        device_pin::Attempt::Unavailable => Some(gettext("Can't check the PIN right now. Try again in a moment.")),
        device_pin::Attempt::Correct | device_pin::Attempt::NoPin => None,
    }
}

/// Checks `pin` off the main thread (with the persisted backoff) and
/// hands the outcome to `done`, keeping `pad` busy meanwhile.
pub fn check_pin(pad: &Rc<PinPad>, pin: String, done: impl FnOnce(device_pin::Attempt) + 'static) {
    check_pin_if(pad, pin, || true, done);
}

/// `check_pin()` for callers whose flow can be abandoned while the check
/// runs: if `still_current()` is false by the time it finishes, the pad
/// is left alone and `done` is not called.
pub fn check_pin_if(
    pad: &Rc<PinPad>,
    pin: String,
    still_current: impl FnOnce() -> bool + 'static,
    done: impl FnOnce(device_pin::Attempt) + 'static,
) {
    check_pin_with(pad, PinStore::default(), pin, still_current, done);
}

/// `check_pin_if()` against `store` - another player's PIN, on the lock
/// screen's player picker.
pub fn check_pin_with(
    pad: &Rc<PinPad>,
    store: PinStore,
    pin: String,
    still_current: impl FnOnce() -> bool + 'static,
    done: impl FnOnce(device_pin::Attempt) + 'static,
) {
    pad.set_busy(true);
    pad.set_message(&gettext("Checking\u{2026}"), false);
    let pad = pad.clone();
    device_pin::run_in_background(
        move || store.attempt(&pin, device_pin::now_secs()),
        move |attempt| {
            if !still_current() {
                return;
            }
            pad.set_busy(false);
            pad.clear();
            pad.set_message(&attempt_message(attempt).unwrap_or_default(), attempt_message(attempt).is_some());
            done(attempt);
        },
    );
}
