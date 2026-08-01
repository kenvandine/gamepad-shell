// Ubuntu Handheld Shell - synthetic keyboard input
//
// Wraps zwp_virtual_keyboard_manager_v1, which lets the shell type into
// whatever surface currently holds keyboard focus. This module currently
// covers the pure char -> evdev keycode mapping that
// tests/unit/test-hh-vkbd.c exercised in the C version; the live Wayland
// protocol client (keymap upload, key press/release requests) is wired in
// later, once a real wl_display is available (see RUST-MIGRATION.md).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use evdev::KeyCode;

/// Evdev scan codes are keyboard *positions*, not alphabetical, so this
/// has to be a lookup table rather than an offset from KEY_A.
const LETTER_KEYCODE: [KeyCode; 26] = [
    KeyCode::KEY_A,
    KeyCode::KEY_B,
    KeyCode::KEY_C,
    KeyCode::KEY_D,
    KeyCode::KEY_E,
    KeyCode::KEY_F,
    KeyCode::KEY_G,
    KeyCode::KEY_H,
    KeyCode::KEY_I,
    KeyCode::KEY_J,
    KeyCode::KEY_K,
    KeyCode::KEY_L,
    KeyCode::KEY_M,
    KeyCode::KEY_N,
    KeyCode::KEY_O,
    KeyCode::KEY_P,
    KeyCode::KEY_Q,
    KeyCode::KEY_R,
    KeyCode::KEY_S,
    KeyCode::KEY_T,
    KeyCode::KEY_U,
    KeyCode::KEY_V,
    KeyCode::KEY_W,
    KeyCode::KEY_X,
    KeyCode::KEY_Y,
    KeyCode::KEY_Z,
];

const DIGIT_KEYCODE: [KeyCode; 10] = [
    KeyCode::KEY_0,
    KeyCode::KEY_1,
    KeyCode::KEY_2,
    KeyCode::KEY_3,
    KeyCode::KEY_4,
    KeyCode::KEY_5,
    KeyCode::KEY_6,
    KeyCode::KEY_7,
    KeyCode::KEY_8,
    KeyCode::KEY_9,
];

/// Character -> (evdev keycode, needs-shift). `None` for anything not
/// supported: enough for a username, an email address and most
/// passwords - anything fancier belongs on a real keyboard.
pub fn char_to_keycode(ch: char) -> Option<(KeyCode, bool)> {
    if ch.is_ascii_lowercase() {
        return Some((LETTER_KEYCODE[(ch as u8 - b'a') as usize], false));
    }
    if ch.is_ascii_uppercase() {
        return Some((LETTER_KEYCODE[(ch as u8 - b'A') as usize], true));
    }
    if ch.is_ascii_digit() {
        return Some((DIGIT_KEYCODE[(ch as u8 - b'0') as usize], false));
    }

    match ch {
        '@' => Some((KeyCode::KEY_2, true)),
        '-' => Some((KeyCode::KEY_MINUS, false)),
        '_' => Some((KeyCode::KEY_MINUS, true)),
        '.' => Some((KeyCode::KEY_DOT, false)),
        ' ' => Some((KeyCode::KEY_SPACE, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_maps_to(ch: char, expected_keycode: KeyCode, expected_shift: bool) {
        let (keycode, shift) = char_to_keycode(ch).expect("should map");
        assert_eq!(keycode, expected_keycode);
        assert_eq!(shift, expected_shift);
    }

    #[test]
    fn lowercase_letters() {
        assert_maps_to('a', KeyCode::KEY_A, false);
        assert_maps_to('z', KeyCode::KEY_Z, false);
        assert_maps_to('m', KeyCode::KEY_M, false);
    }

    #[test]
    fn uppercase_letters_set_shift() {
        assert_maps_to('A', KeyCode::KEY_A, true);
        assert_maps_to('Z', KeyCode::KEY_Z, true);
    }

    #[test]
    fn digits() {
        assert_maps_to('0', KeyCode::KEY_0, false);
        assert_maps_to('9', KeyCode::KEY_9, false);
        assert_maps_to('5', KeyCode::KEY_5, false);
    }

    #[test]
    fn punctuation() {
        assert_maps_to('@', KeyCode::KEY_2, true);
        assert_maps_to('-', KeyCode::KEY_MINUS, false);
        assert_maps_to('_', KeyCode::KEY_MINUS, true);
        assert_maps_to('.', KeyCode::KEY_DOT, false);
        assert_maps_to(' ', KeyCode::KEY_SPACE, false);
    }

    #[test]
    fn unmapped_character_fails() {
        assert_eq!(char_to_keycode('!'), None);
        assert_eq!(char_to_keycode('\t'), None);
        assert_eq!(char_to_keycode('\u{00e9}' /* LATIN SMALL LETTER E WITH ACUTE */), None);
    }
}
