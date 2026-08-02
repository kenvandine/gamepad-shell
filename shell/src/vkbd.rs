// Ubuntu Handheld Shell - synthetic keyboard input
//
// Wraps zwp_virtual_keyboard_manager_v1, which lets the shell type into
// whatever surface currently holds keyboard focus - the game or app the
// on-screen keyboard was opened over, not the shell's own (non-focusable)
// keyboard panel. The compositor only offers this protocol to the shell
// binary itself, the same way it gates layer-shell and foreign-toplevel.
// Direct port of shell/hh-vkbd.c; the live client borrows GDK's Wayland
// connection the same way toplevels.rs's ToplevelClient does - see that
// module's doc comment for why, and shell/src/main.rs's
// ensure_layer_shell_preloaded() for the gtk4-layer-shell interaction that
// borrowing requires.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::os::fd::AsFd;

use evdev::KeyCode;
use gdk4_wayland::gdk::prelude::*;
use gdk4_wayland::{gdk, WaylandDisplay};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;

/// Wire values for the "physical state of the key" argument of the `key`
/// request - the XML declares it as a plain `uint`, not a typed enum (it
/// just documents that the values match wl_keyboard's key_state), so
/// there is no generated Rust enum to import.
const KEY_STATE_RELEASED: u32 = 0;
const KEY_STATE_PRESSED: u32 = 1;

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

// -------------------------------------------------------------- live client

#[derive(Default)]
struct VkbdState {
    manager: Option<ZwpVirtualKeyboardManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for VkbdState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };

        if interface == ZwpVirtualKeyboardManagerV1::interface().name {
            state.manager = Some(registry.bind::<ZwpVirtualKeyboardManagerV1, _, _>(name, version.min(1), qh, ()));
        }
    }
}

wayland_client::delegate_noop!(VkbdState: ignore ZwpVirtualKeyboardManagerV1);
wayland_client::delegate_noop!(VkbdState: ignore ZwpVirtualKeyboardV1);

fn current_time_ms() -> u32 {
    let now = std::time::Duration::from(nix::time::clock_gettime(nix::time::ClockId::CLOCK_MONOTONIC).expect("clock_gettime"));
    now.as_millis() as u32
}

/// Compiles a plain US keymap and hands it to the compositor over a
/// memfd - direct port of upload_keymap(). Returns the modifier bitmask
/// for Shift, needed by every `key()` call that types an uppercase letter
/// or shifted symbol.
fn upload_keymap(keyboard: &ZwpVirtualKeyboardV1) -> Option<u32> {
    let context = xkbcommon::xkb::Context::new(xkbcommon::xkb::CONTEXT_NO_FLAGS);
    let keymap = xkbcommon::xkb::Keymap::new_from_names(
        &context,
        "evdev",
        "pc105",
        "us",
        "",
        None,
        xkbcommon::xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;

    let shift_mod_mask = 1u32 << keymap.mod_get_index(xkbcommon::xkb::MOD_NAME_SHIFT);

    let keymap_string = keymap.get_as_string(xkbcommon::xkb::KEYMAP_FORMAT_TEXT_V1);
    let bytes = keymap_string.as_bytes();
    // The keymap must be NUL-terminated in the shared memory, matching
    // upload_keymap()'s strlen() + 1.
    let size = bytes.len() + 1;

    let fd = nix::sys::memfd::memfd_create(c"hh-vkbd-keymap", nix::sys::memfd::MemFdCreateFlag::MFD_CLOEXEC).ok()?;
    nix::unistd::ftruncate(&fd, size as i64).ok()?;

    {
        let file = std::fs::File::from(fd.try_clone().ok()?);
        let mut map = unsafe { memmap2::MmapMut::map_mut(&file).ok()? };
        map[..bytes.len()].copy_from_slice(bytes);
        map[bytes.len()] = 0;
    }

    keyboard.keymap(1 /* WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1 */, fd.as_fd(), size as u32);

    Some(shift_mod_mask)
}

/// Live handle to the compositor's virtual keyboard. `None` both off-
/// Wayland and when the compositor does not offer the protocol - see
/// `hh_vkbd_new()`'s doc comment.
pub struct VkbdClient {
    /// Kept alive so the reconstructed connection outlives the keyboard
    /// object; every send flushes through it explicitly since nothing
    /// else pumps it (mirrors ToplevelClient's same field).
    connection: Connection,
    keyboard: ZwpVirtualKeyboardV1,
    shift_mod_mask: u32,
}

impl VkbdClient {
    pub fn new(display: &gdk::Display) -> Option<Self> {
        let wayland_display = display.downcast_ref::<WaylandDisplay>()?;
        let wl_display = wayland_display.wl_display()?;
        let seat = display
            .default_seat()
            .and_then(|seat| seat.downcast::<gdk4_wayland::WaylandSeat>().ok())
            .and_then(|seat| seat.wl_seat())?;

        let backend = wl_display.backend().upgrade()?;
        let connection = Connection::from_backend(backend);
        let mut event_queue = connection.new_event_queue::<VkbdState>();
        let qh = event_queue.handle();

        let mut state = VkbdState::default();
        wl_display.get_registry(&qh, ());
        event_queue.roundtrip(&mut state).ok()?;

        let manager = state.manager?;
        let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());

        let shift_mod_mask = upload_keymap(&keyboard)?;
        // The fd is queued for sending over the socket; flush it out
        // before our end (and the temporary mmap) goes away.
        let _ = connection.flush();

        Some(Self { connection, keyboard, shift_mod_mask })
    }

    fn send_keycode(&self, keycode: KeyCode, shift: bool) {
        let t = current_time_ms();

        if shift {
            self.keyboard.modifiers(self.shift_mod_mask, 0, 0, 0);
        }

        self.keyboard.key(t, keycode.0 as u32, KEY_STATE_PRESSED);
        self.keyboard.key(t, keycode.0 as u32, KEY_STATE_RELEASED);

        if shift {
            self.keyboard.modifiers(0, 0, 0, 0);
        }

        let _ = self.connection.flush();
    }

    pub fn send_char(&self, ch: char) {
        if let Some((keycode, shift)) = char_to_keycode(ch) {
            self.send_keycode(keycode, shift);
        }
    }

    pub fn send_key_state(&self, keycode: KeyCode, pressed: bool) {
        self.keyboard.key(current_time_ms(), keycode.0 as u32, if pressed { KEY_STATE_PRESSED } else { KEY_STATE_RELEASED });
        let _ = self.connection.flush();
    }

    pub fn send_backspace(&self) {
        self.send_keycode(KeyCode::KEY_BACKSPACE, false);
    }

    pub fn send_enter(&self) {
        self.send_keycode(KeyCode::KEY_ENTER, false);
    }

    pub fn send_space(&self) {
        self.send_keycode(KeyCode::KEY_SPACE, false);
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
