// Gamepad Shell - on-screen keyboard
//
// A gamepad-navigable key grid: hand-maintained key-row tables plus the
// live GTK4 widget (grid, focus handling, shift latch) built on top of
// them.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Char,
    Shift,
    Backspace,
    Enter,
    Space,
    /// Dismisses the keyboard without typing anything - the on-grid
    /// equivalent of the B-button hint every OSK already shows, for
    /// whoever is driving it by pointer/touch rather than a controller.
    Close,
}

#[derive(Debug, Clone, Copy)]
pub struct KeySpec {
    pub label: &'static str,
    pub kind: KeyKind,
    pub ch: char,
}

const fn key(label: &'static str, ch: char) -> KeySpec {
    KeySpec { label, kind: KeyKind::Char, ch }
}

pub const ROW_DIGITS: &[KeySpec] = &[
    key("1", '1'),
    key("2", '2'),
    key("3", '3'),
    key("4", '4'),
    key("5", '5'),
    key("6", '6'),
    key("7", '7'),
    key("8", '8'),
    key("9", '9'),
    key("0", '0'),
];

// Letter labels are lower case by default, like every mobile keyboard -
// `set_char_button_labels()` below is what flips them to upper case while
// shift is armed, and back down again once it isn't.
pub const ROW_QWERTY: &[KeySpec] = &[
    key("q", 'q'),
    key("w", 'w'),
    key("e", 'e'),
    key("r", 'r'),
    key("t", 't'),
    key("y", 'y'),
    key("u", 'u'),
    key("i", 'i'),
    key("o", 'o'),
    key("p", 'p'),
];

pub const ROW_HOME: &[KeySpec] = &[
    key("a", 'a'),
    key("s", 's'),
    key("d", 'd'),
    key("f", 'f'),
    key("g", 'g'),
    key("h", 'h'),
    key("j", 'j'),
    key("k", 'k'),
    key("l", 'l'),
];

pub const ROW_BOTTOM: &[KeySpec] = &[
    KeySpec { label: "\u{21e7}", kind: KeyKind::Shift, ch: '\0' }, // ⇧
    key("z", 'z'),
    key("x", 'x'),
    key("c", 'c'),
    key("v", 'v'),
    key("b", 'b'),
    key("n", 'n'),
    key("m", 'm'),
    KeySpec { label: "\u{232b}", kind: KeyKind::Backspace, ch: '\0' }, // ⌫
];

pub const ROW_SPACE: &[KeySpec] = &[
    key("@", '@'),
    key("-", '-'),
    key("_", '_'),
    key(".", '.'),
    KeySpec { label: "Space", kind: KeyKind::Space, ch: '\0' },
    KeySpec { label: "Enter", kind: KeyKind::Enter, ch: '\0' },
    KeySpec { label: "Hide", kind: KeyKind::Close, ch: '\0' },
];

pub const ALL_ROWS: &[&[KeySpec]] = &[ROW_DIGITS, ROW_QWERTY, ROW_HOME, ROW_BOTTOM, ROW_SPACE];

// ----------------------------------------------------------------- widget
//
// The GTK4 key grid, shared by main.rs's own OSK window and every
// settings page that embeds a local one (settings_network_ui.rs,
// settings_time_ui.rs) - moved here (rather than staying bin-private in
// main.rs) so a separate binary, like tests/visual's harness, can also
// build it without duplicating the layout.

use gtk4 as gtk;
use gtk::prelude::*;

pub fn build_osk_row(keys: &[KeySpec]) -> (gtk::Widget, Vec<(gtk::Button, KeyKind, char)>) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::Center);

    let mut buttons = Vec::with_capacity(keys.len());
    for spec in keys {
        let button = gtk::Button::with_label(spec.label);
        button.add_css_class("osk-key");
        if matches!(spec.kind, KeyKind::Space | KeyKind::Enter) {
            button.add_css_class("osk-key-wide");
        }

        row.append(&button);
        buttons.push((button, spec.kind, spec.ch));
    }

    (row.into(), buttons)
}

pub fn build_osk_grid() -> (gtk::Widget, gtk::Widget, gtk::Button, Vec<(gtk::Button, KeyKind, char)>) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.add_css_class("osk");

    let mut all_buttons = Vec::new();
    for row_keys in ALL_ROWS {
        let (row, buttons) = build_osk_row(row_keys);
        root.append(&row);
        all_buttons.extend(buttons);
    }

    let first_key = all_buttons.first().expect("osk has keys").0.clone().upcast::<gtk::Widget>();
    let shift_button =
        all_buttons.iter().find(|(_, kind, _)| *kind == KeyKind::Shift).expect("osk has a shift key").0.clone();

    (root.into(), first_key, shift_button, all_buttons)
}

/// Narrows `build_osk_grid()`'s full button list down to just the
/// letter/digit/punctuation keys - the ones whose case `set_char_button_labels()`
/// redraws on every shift toggle. Every page that owns an OSK grid keeps
/// this list around (see e.g. `settings_network_ui.rs`'s `osk_char_buttons`)
/// since `set_osk_shift()` needs it every time shift latches or drops.
pub fn char_buttons(all: &[(gtk::Button, KeyKind, char)]) -> Vec<(gtk::Button, char)> {
    all.iter().filter(|(_, kind, _)| *kind == KeyKind::Char).map(|(button, _, ch)| (button.clone(), *ch)).collect()
}

/// Shows or hides a settings page's embedded OSK, presented as a
/// popover floating over the page rather than a widget in its own
/// document flow - each page wraps its own root in a `gtk::Overlay` and
/// adds `osk_root` via `add_overlay()`, anchored to the bottom (see
/// e.g. settings_network_ui.rs's `build_network_settings_page()`), so it
/// always renders in full instead of being clipped by - or needing to be
/// scrolled to within - a `GtkScrolledWindow` the way an in-flow OSK was
/// before this existed.
///
/// A floating overlay has no effect on its own on the page's layout, so
/// it can cover whatever field is being typed into. This reserves
/// `osk_root`'s own measured height as bottom margin on `content` (the
/// page's *scrollable* content, not its outer root) while shown, giving
/// `GtkScrolledWindow`'s own "scroll the focused widget into view"
/// behaviour - already relied on for the AP/device/timezone lists in
/// these same pages - genuine extra room to scroll the focused entry
/// clear of the popover. That mechanism has no idea an overlay sibling
/// is visually covering part of its viewport, so without this reserved
/// margin it can stop scrolling right at the popover's covered edge.
pub fn set_overlay_visible(osk_root: &gtk::Widget, content: &gtk::Widget, visible: bool) {
    if visible {
        let (_, natural, _, _) = osk_root.measure(gtk::Orientation::Vertical, -1);
        content.set_margin_bottom(natural);
    } else {
        content.set_margin_bottom(0);
    }
    osk_root.set_visible(visible);
}

/// Redraws every `Char` key's label for the given shift state - lower
/// case unshifted, upper case while shift is armed, then back down once a
/// letter is typed (shift is single-shot, like a mobile keyboard - see
/// each page's `press_osk_key()`). Digits and punctuation are unaffected:
/// `to_ascii_uppercase()` is a no-op for them, so their label just doesn't
/// change.
pub fn set_char_button_labels(buttons: &[(gtk::Button, char)], shift_active: bool) {
    for (button, ch) in buttons {
        let shown = if shift_active { ch.to_ascii_uppercase() } else { *ch };
        button.set_label(&shown.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct Counts {
        chars: HashSet<char>,
        shifts: u32,
        backspaces: u32,
        enters: u32,
        spaces: u32,
        closes: u32,
    }

    fn count() -> Counts {
        let mut counts = Counts {
            chars: HashSet::new(),
            shifts: 0,
            backspaces: 0,
            enters: 0,
            spaces: 0,
            closes: 0,
        };

        for row in ALL_ROWS {
            for spec in *row {
                match spec.kind {
                    KeyKind::Char => {
                        assert!(!counts.chars.contains(&spec.ch), "duplicate char key {:?}", spec.ch);
                        counts.chars.insert(spec.ch);
                    }
                    KeyKind::Shift => counts.shifts += 1,
                    KeyKind::Backspace => counts.backspaces += 1,
                    KeyKind::Enter => counts.enters += 1,
                    KeyKind::Space => counts.spaces += 1,
                    KeyKind::Close => counts.closes += 1,
                }
            }
        }

        counts
    }

    #[test]
    fn every_letter_and_digit_present_exactly_once() {
        let counts = count();

        for c in 'a'..='z' {
            assert!(counts.chars.contains(&c), "missing letter {c}");
        }
        for c in '0'..='9' {
            assert!(counts.chars.contains(&c), "missing digit {c}");
        }

        // 26 letters + 10 digits + @ - _ . = 40 Char keys total.
        assert_eq!(counts.chars.len(), 40);
    }

    #[test]
    fn special_keys_present_exactly_once() {
        let counts = count();

        assert_eq!(counts.shifts, 1);
        assert_eq!(counts.backspaces, 1);
        assert_eq!(counts.enters, 1);
        assert_eq!(counts.spaces, 1);
        assert_eq!(counts.closes, 1);
    }
}
