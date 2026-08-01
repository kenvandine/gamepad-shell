// Ubuntu Handheld Shell - on-screen keyboard
//
// A gamepad-navigable key grid. This module currently covers the
// hand-maintained key-row tables that tests/unit/test-hh-osk.c pinned in
// the C version; the live GTK4 widget (grid, focus handling, shift latch)
// is wired in later, once the GTK4 application is assembled.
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

pub const ROW_QWERTY: &[KeySpec] = &[
    key("Q", 'q'),
    key("W", 'w'),
    key("E", 'e'),
    key("R", 'r'),
    key("T", 't'),
    key("Y", 'y'),
    key("U", 'u'),
    key("I", 'i'),
    key("O", 'o'),
    key("P", 'p'),
];

pub const ROW_HOME: &[KeySpec] = &[
    key("A", 'a'),
    key("S", 's'),
    key("D", 'd'),
    key("F", 'f'),
    key("G", 'g'),
    key("H", 'h'),
    key("J", 'j'),
    key("K", 'k'),
    key("L", 'l'),
];

pub const ROW_BOTTOM: &[KeySpec] = &[
    KeySpec { label: "\u{21e7}", kind: KeyKind::Shift, ch: '\0' }, // ⇧
    key("Z", 'z'),
    key("X", 'x'),
    key("C", 'c'),
    key("V", 'v'),
    key("B", 'b'),
    key("N", 'n'),
    key("M", 'm'),
    KeySpec { label: "\u{232b}", kind: KeyKind::Backspace, ch: '\0' }, // ⌫
];

pub const ROW_SPACE: &[KeySpec] = &[
    key("@", '@'),
    key("-", '-'),
    key("_", '_'),
    key(".", '.'),
    KeySpec { label: "Space", kind: KeyKind::Space, ch: '\0' },
    KeySpec { label: "Enter", kind: KeyKind::Enter, ch: '\0' },
];

pub const ALL_ROWS: &[&[KeySpec]] = &[ROW_DIGITS, ROW_QWERTY, ROW_HOME, ROW_BOTTOM, ROW_SPACE];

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
    }

    fn count() -> Counts {
        let mut counts = Counts {
            chars: HashSet::new(),
            shifts: 0,
            backspaces: 0,
            enters: 0,
            spaces: 0,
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
    }
}
