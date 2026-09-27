// Gamepad Shell - synthetic keyboard input
//
// Wraps zwp_virtual_keyboard_manager_v1, which lets the shell type into
// whatever surface currently holds keyboard focus - the game or app the
// on-screen keyboard was opened over, not the shell's own (non-focusable)
// keyboard panel. The compositor only offers this protocol to the shell
// binary itself, the same way it gates layer-shell and foreign-toplevel.
// The live client borrows GDK's Wayland connection the same way
// toplevels.rs's ToplevelClient does - see that module's doc comment for
// why, and shell/src/main.rs's
// ensure_layer_shell_preloaded() for the gtk4-layer-shell interaction that
// borrowing requires.
//
// The virtual keyboard carries its own keymap, independent of whatever
// layout the target app thinks it has, and apps turn our keycodes back
// into text through *that* keymap. So `VirtualKeymap::build()` compiles a
// US keymap (real evdev positions for every ASCII key, so games reading
// raw scancodes still see WASD where they expect it) and then overrides a
// pool of keycodes nothing on a handheld ever sends (F13-F24 and the
// XF86 launcher/media range) with one keysym per extra character the
// on-screen keyboard can type - accented letters, €, «», and so on, from
// every layout in `osk::layout`. It is uploaded once at startup: no
// runtime keymap swaps for the compositor or XWayland to race. The
// compositor's own global shortcuts match on keysyms, not keycodes (see
// compositor/window_manager.cpp's handle_global_event()), so repurposing
// those keycodes cannot trip one.
//
// The character -> keycode table is read back out of the compiled keymap
// through a real xkb_state rather than maintained by hand, so it always
// agrees with what an app will decode - see `tests::every_layout_char_
// round_trips`.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeSet, HashMap};
use std::os::fd::AsFd;

use evdev::KeyCode;
use gdk4_wayland::gdk::prelude::*;
use gdk4_wayland::{gdk, WaylandDisplay};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use xkbcommon::xkb;

use crate::osk::layout::Special;

/// Wire values for the "physical state of the key" argument of the `key`
/// request - the XML declares it as a plain `uint`, not a typed enum (it
/// just documents that the values match wl_keyboard's key_state), so
/// there is no generated Rust enum to import.
const KEY_STATE_RELEASED: u32 = 0;
const KEY_STATE_PRESSED: u32 = 1;

/// evdev keycodes are xkb keycodes minus this.
const EVDEV_OFFSET: u32 = 8;

/// Modifiers held for one synthetic key press.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { shift: false, ctrl: false, alt: false };

    pub fn any(self) -> bool {
        self.shift || self.ctrl || self.alt
    }
}

/// Never let the on-screen keyboard send Ctrl+Alt+Backspace/Delete: the
/// compositor treats that as "quit the whole session" (see
/// compositor/window_manager.cpp's emergency exit), and with sticky
/// Ctrl/Alt latches it would otherwise take exactly three taps to do by
/// accident. Ctrl and Alt are dropped; the key itself still goes through.
pub fn sanitize_mods(special: Special, mods: Mods) -> Mods {
    if mods.ctrl && mods.alt && matches!(special, Special::Backspace | Special::Delete) {
        tracing::info!(?special, "dropping Ctrl+Alt from on-screen keyboard key (session-quit shortcut)");
        return Mods { ctrl: false, alt: false, ..mods };
    }
    mods
}

pub fn special_keycode(special: Special) -> KeyCode {
    match special {
        Special::Escape => KeyCode::KEY_ESC,
        Special::Tab => KeyCode::KEY_TAB,
        Special::Enter => KeyCode::KEY_ENTER,
        Special::Backspace => KeyCode::KEY_BACKSPACE,
        Special::Delete => KeyCode::KEY_DELETE,
        Special::Insert => KeyCode::KEY_INSERT,
        Special::Home => KeyCode::KEY_HOME,
        Special::End => KeyCode::KEY_END,
        Special::PageUp => KeyCode::KEY_PAGEUP,
        Special::PageDown => KeyCode::KEY_PAGEDOWN,
        Special::Left => KeyCode::KEY_LEFT,
        Special::Right => KeyCode::KEY_RIGHT,
        Special::Up => KeyCode::KEY_UP,
        Special::Down => KeyCode::KEY_DOWN,
        Special::PrintScreen => KeyCode::KEY_SYSRQ,
        Special::ScrollLock => KeyCode::KEY_SCROLLLOCK,
        Special::Pause => KeyCode::KEY_PAUSE,
        Special::Menu => KeyCode::KEY_COMPOSE,
        Special::F(n) => match n {
            1 => KeyCode::KEY_F1,
            2 => KeyCode::KEY_F2,
            3 => KeyCode::KEY_F3,
            4 => KeyCode::KEY_F4,
            5 => KeyCode::KEY_F5,
            6 => KeyCode::KEY_F6,
            7 => KeyCode::KEY_F7,
            8 => KeyCode::KEY_F8,
            9 => KeyCode::KEY_F9,
            10 => KeyCode::KEY_F10,
            11 => KeyCode::KEY_F11,
            _ => KeyCode::KEY_F12,
        },
    }
}

// ----------------------------------------------------------------- keymap

/// xkb keycode names (from xkeyboard-config's keycodes/evdev) given over to
/// extra characters, two per keycode (plain and Shift level). All at or
/// below 255 - XWayland cannot represent anything higher. F13-F24 first,
/// then the XF86 media/launcher range: keys a handheld has no physical
/// equivalent of and nothing here otherwise sends.
fn scratch_keycode_names() -> Vec<String> {
    let mut names: Vec<String> = (13..=24).map(|n| format!("FK{n}")).collect();
    names.extend((208..=255).map(|n| format!("I{n}")));
    names.extend((147..=190).map(|n| format!("I{n}")));
    names
}

const KEYMAP_HEAD: &str = r#"xkb_keymap {
  xkb_keycodes { include "evdev+aliases(qwerty)" };
  xkb_types { include "complete" };
  xkb_compat { include "complete" };
  xkb_symbols { include "pc+us+inet(evdev)"
"#;

const KEYMAP_TAIL: &str = "  };\n};\n";

/// A compiled keymap plus everything needed to type with it.
pub struct VirtualKeymap {
    /// NUL-free xkb text, as uploaded to the compositor.
    pub text: String,
    chars: HashMap<char, (KeyCode, bool)>,
    shift_mask: u32,
    ctrl_mask: u32,
    alt_mask: u32,
}

impl VirtualKeymap {
    /// US keymap plus scratch keycodes for every character in `extra`
    /// that US cannot already type. Characters with no keysym, or beyond
    /// the scratch pool, are logged and left untypeable rather than
    /// failing the whole keymap.
    pub fn build(extra: &BTreeSet<char>) -> Option<VirtualKeymap> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);

        let base = compile(&context, "")?;
        let us = scan_chars(&base);

        let mut needed: Vec<char> = Vec::new();
        for &c in extra {
            if !us.contains_key(&c) && !c.is_control() {
                needed.push(c);
            }
        }
        // Pair each lower case letter with its own upper case on the same
        // keycode where possible - purely cosmetic (the keymap reads like
        // a real one when debugging), the table below doesn't care.
        needed.sort_by_key(|&c| (c.to_lowercase().next().unwrap_or(c), c.is_lowercase()));
        needed.reverse();
        let mut ordered = Vec::new();
        while let Some(c) = needed.pop() {
            ordered.push(c);
        }

        let names = scratch_keycode_names();
        let mut overrides = String::new();
        let mut slots = ordered.chunks(2);
        for name in &names {
            let Some(pair) = slots.next() else { break };
            let syms: Vec<String> = pair
                .iter()
                .map(|&c| xkb::utf32_to_keysym(c as u32))
                .filter(|sym| sym.raw() != 0)
                .map(xkb::keysym_get_name)
                .collect();
            if syms.is_empty() {
                continue;
            }
            overrides.push_str(&format!(
                "    override key <{name}> {{ type[Group1] = \"TWO_LEVEL\", symbols[Group1] = [ {} ] }};\n",
                syms.join(", ")
            ));
        }
        if slots.next().is_some() {
            tracing::warn!("virtual keymap scratch pool exhausted; some on-screen keyboard characters are untypeable");
        }

        let keymap = compile(&context, &overrides)?;
        let chars = scan_chars(&keymap);
        for &c in extra {
            if !chars.contains_key(&c) && !c.is_control() {
                tracing::warn!(ch = %c, "on-screen keyboard character has no keycode in the virtual keymap");
            }
        }

        Some(VirtualKeymap {
            text: keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1),
            chars,
            shift_mask: 1u32 << keymap.mod_get_index(xkb::MOD_NAME_SHIFT),
            ctrl_mask: 1u32 << keymap.mod_get_index(xkb::MOD_NAME_CTRL),
            alt_mask: 1u32 << keymap.mod_get_index(xkb::MOD_NAME_ALT),
        })
    }

    /// Character -> (evdev keycode, needs Shift).
    pub fn lookup(&self, ch: char) -> Option<(KeyCode, bool)> {
        self.chars.get(&ch).copied()
    }

    pub fn mask(&self, mods: Mods) -> u32 {
        (if mods.shift { self.shift_mask } else { 0 })
            | (if mods.ctrl { self.ctrl_mask } else { 0 })
            | (if mods.alt { self.alt_mask } else { 0 })
    }
}

fn compile(context: &xkb::Context, overrides: &str) -> Option<xkb::Keymap> {
    let text = format!("{KEYMAP_HEAD}{overrides}{KEYMAP_TAIL}");
    let keymap = xkb::Keymap::new_from_string(context, text, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS);
    if keymap.is_none() {
        tracing::warn!("failed to compile virtual keyboard keymap (is xkb-data installed?)");
    }
    keymap
}

/// Every character the keymap types, unshifted first, then shifted - read
/// through a real xkb_state so key types (keypad NumLock levels, and so
/// on) are honoured exactly as an app would decode them. Lower keycodes
/// win ties, which is what keeps `1` on the number row rather than the
/// keypad and puts the scratch keycodes (all high) strictly last.
/// Keypad keysyms are skipped outright: games treat KP_Add as a separate
/// key from `+`.
fn scan_chars(keymap: &xkb::Keymap) -> HashMap<char, (KeyCode, bool)> {
    let shift_mask = 1u32 << keymap.mod_get_index(xkb::MOD_NAME_SHIFT);
    let mut state = xkb::State::new(keymap);
    let min = keymap.min_keycode().raw().max(EVDEV_OFFSET);
    let max = keymap.max_keycode().raw().min(255);

    let mut chars = HashMap::new();
    for (shifted, mask) in [(false, 0), (true, shift_mask)] {
        state.update_mask(mask, 0, 0, 0, 0, 0);
        for raw in min..=max {
            let keycode = xkb::Keycode::new(raw);
            let sym = state.key_get_one_sym(keycode);
            if (0xff80..=0xffbd).contains(&sym.raw()) {
                continue; // KP_*
            }
            let text = state.key_get_utf8(keycode);
            let mut it = text.chars();
            let (Some(c), None) = (it.next(), it.next()) else { continue };
            if c.is_control() {
                continue;
            }
            chars.entry(c).or_insert((KeyCode::new((raw - EVDEV_OFFSET) as u16), shifted));
        }
    }
    chars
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

/// Hands `keymap` to the compositor over a memfd.
fn upload_keymap(connection: &Connection, keyboard: &ZwpVirtualKeyboardV1, keymap: &VirtualKeymap) -> Option<()> {
    let bytes = keymap.text.as_bytes();
    // The keymap must be NUL-terminated in the shared memory.
    let size = bytes.len() + 1;

    let fd = nix::sys::memfd::memfd_create(c"gp-vkbd-keymap", nix::sys::memfd::MemFdCreateFlag::MFD_CLOEXEC).ok()?;
    nix::unistd::ftruncate(&fd, size as i64).ok()?;

    {
        let file = std::fs::File::from(fd.try_clone().ok()?);
        let mut map = unsafe { memmap2::MmapMut::map_mut(&file).ok()? };
        map[..bytes.len()].copy_from_slice(bytes);
        map[bytes.len()] = 0;
    }

    keyboard.keymap(1 /* WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1 */, fd.as_fd(), size as u32);
    // Flushed while `fd` is still open. libwayland (the backend in use -
    // we share GDK's connection) dups it at marshal time anyway, but a
    // backend that only dups on flush would otherwise send a closed fd.
    let _ = connection.flush();
    Some(())
}

/// Live handle to the compositor's virtual keyboard. `None` both off-
/// Wayland and when the compositor does not offer the protocol.
pub struct VkbdClient {
    /// Kept alive so the reconstructed connection outlives the keyboard
    /// object; every send flushes through it explicitly since nothing
    /// else pumps it (mirrors ToplevelClient's same field).
    connection: Connection,
    keyboard: ZwpVirtualKeyboardV1,
    keymap: VirtualKeymap,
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

        let keymap = VirtualKeymap::build(&crate::osk::layout::all_typable_chars())?;
        upload_keymap(&connection, &keyboard, &keymap)?;

        Some(Self { connection, keyboard, keymap })
    }

    /// Presses the real modifier keys too, not just the modifier mask:
    /// plenty of games (SDL's keyboard-state array, for one) track
    /// Ctrl/Shift by their own key events and never look at the mask.
    fn send_keycode(&self, keycode: KeyCode, mods: Mods) {
        let t = current_time_ms();
        let held: Vec<KeyCode> = [
            (mods.ctrl, KeyCode::KEY_LEFTCTRL),
            (mods.alt, KeyCode::KEY_LEFTALT),
            (mods.shift, KeyCode::KEY_LEFTSHIFT),
        ]
        .into_iter()
        .filter_map(|(on, code)| on.then_some(code))
        .collect();

        for code in &held {
            self.keyboard.key(t, code.0 as u32, KEY_STATE_PRESSED);
        }
        if mods.any() {
            self.keyboard.modifiers(self.keymap.mask(mods), 0, 0, 0);
        }

        self.keyboard.key(t, keycode.0 as u32, KEY_STATE_PRESSED);
        self.keyboard.key(t, keycode.0 as u32, KEY_STATE_RELEASED);

        if mods.any() {
            self.keyboard.modifiers(0, 0, 0, 0);
        }
        for code in held.iter().rev() {
            self.keyboard.key(t, code.0 as u32, KEY_STATE_RELEASED);
        }

        let _ = self.connection.flush();
    }

    /// Types `ch`, adding Shift if the keymap needs it on top of `mods`.
    /// Returns false for a character the keymap cannot type.
    pub fn send_char(&self, ch: char, mods: Mods) -> bool {
        let Some((keycode, shift)) = self.keymap.lookup(ch) else {
            return false;
        };
        self.send_keycode(keycode, Mods { shift: mods.shift || shift, ..mods });
        true
    }

    pub fn send_text(&self, text: &str) {
        for ch in text.chars() {
            self.send_char(ch, Mods::NONE);
        }
    }

    pub fn send_special(&self, special: Special, mods: Mods) {
        self.send_keycode(special_keycode(special), sanitize_mods(special, mods));
    }

    pub fn send_key_state(&self, keycode: KeyCode, pressed: bool) {
        self.keyboard.key(current_time_ms(), keycode.0 as u32, if pressed { KEY_STATE_PRESSED } else { KEY_STATE_RELEASED });
        let _ = self.connection.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// None when this machine has no xkb data to compile against - the
    /// keymap is built from the system's xkeyboard-config at runtime, the
    /// same as on a device, so there is nothing meaningful to test
    /// without it.
    fn keymap() -> Option<VirtualKeymap> {
        if !std::path::Path::new("/usr/share/X11/xkb/keycodes/evdev").exists() {
            eprintln!("skipping: no xkb data installed");
            return None;
        }
        Some(VirtualKeymap::build(&crate::osk::layout::all_typable_chars()).expect("keymap compiles"))
    }

    fn assert_maps_to(keymap: &VirtualKeymap, ch: char, expected_keycode: KeyCode, expected_shift: bool) {
        let (keycode, shift) = keymap.lookup(ch).unwrap_or_else(|| panic!("{ch:?} should map"));
        assert_eq!(keycode, expected_keycode, "{ch:?}");
        assert_eq!(shift, expected_shift, "{ch:?}");
    }

    #[test]
    fn ascii_uses_real_us_positions() {
        let Some(keymap) = keymap() else { return };
        assert_maps_to(&keymap, 'a', KeyCode::KEY_A, false);
        assert_maps_to(&keymap, 'Z', KeyCode::KEY_Z, true);
        assert_maps_to(&keymap, '0', KeyCode::KEY_0, false);
        assert_maps_to(&keymap, '9', KeyCode::KEY_9, false);
        assert_maps_to(&keymap, '@', KeyCode::KEY_2, true);
        assert_maps_to(&keymap, '-', KeyCode::KEY_MINUS, false);
        assert_maps_to(&keymap, '_', KeyCode::KEY_MINUS, true);
        assert_maps_to(&keymap, '+', KeyCode::KEY_EQUAL, true);
        assert_maps_to(&keymap, '.', KeyCode::KEY_DOT, false);
        assert_maps_to(&keymap, '/', KeyCode::KEY_SLASH, false);
        assert_maps_to(&keymap, '*', KeyCode::KEY_8, true);
        assert_maps_to(&keymap, '`', KeyCode::KEY_GRAVE, false);
        assert_maps_to(&keymap, '~', KeyCode::KEY_GRAVE, true);
        assert_maps_to(&keymap, ' ', KeyCode::KEY_SPACE, false);
    }

    #[test]
    fn every_layout_char_round_trips() {
        // The real guarantee: for every character any layout (or any
        // long-press alternate) can type, pressing the keycode we'd send,
        // with the Shift state we'd send, decodes back to exactly that
        // character through the keymap an app would receive.
        let Some(vk) = keymap() else { return };
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let compiled = xkb::Keymap::new_from_string(&context, vk.text.clone(), xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .expect("uploaded keymap text recompiles");
        let mut state = xkb::State::new(&compiled);

        for ch in crate::osk::layout::all_typable_chars() {
            let (keycode, shift) = vk.lookup(ch).unwrap_or_else(|| panic!("no keycode for {ch:?} (U+{:04X})", ch as u32));
            assert!(keycode.0 as u32 + EVDEV_OFFSET <= 255, "{ch:?} is beyond XWayland's keycode range");
            state.update_mask(if shift { vk.shift_mask } else { 0 }, 0, 0, 0, 0, 0);
            let typed = state.key_get_utf8(xkb::Keycode::new(keycode.0 as u32 + EVDEV_OFFSET));
            assert_eq!(typed, ch.to_string(), "keycode {keycode:?} shift={shift} decodes to {typed:?}, not {ch:?}");
        }
    }

    #[test]
    fn accented_and_currency_characters_are_typable() {
        let Some(keymap) = keymap() else { return };
        for ch in ['é', 'É', 'ü', 'ß', 'ñ', 'ç', 'å', 'ø', '€', '£', '«', '¿'] {
            assert!(keymap.lookup(ch).is_some(), "{ch:?}");
        }
    }

    #[test]
    fn modifier_masks_are_distinct() {
        let Some(keymap) = keymap() else { return };
        let masks = [keymap.shift_mask, keymap.ctrl_mask, keymap.alt_mask];
        for (i, a) in masks.iter().enumerate() {
            assert_eq!(a.count_ones(), 1);
            for b in &masks[i + 1..] {
                assert_ne!(a, b);
            }
        }
        assert_eq!(keymap.mask(Mods { shift: true, ctrl: true, alt: false }), keymap.shift_mask | keymap.ctrl_mask);
    }

    #[test]
    fn menu_key_is_the_pc_context_menu_key() {
        // KEY_COMPOSE, not KEY_MENU: xkb names evdev 127 <COMP>/<MENU>
        // and gives it the Menu keysym, while KEY_MENU (139) is
        // XF86MenuKB - and is in the scratch pool, so it carries an
        // accented character here anyway.
        let Some(vk) = keymap() else { return };
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let compiled = xkb::Keymap::new_from_string(&context, vk.text.clone(), xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .expect("uploaded keymap text recompiles");
        let state = xkb::State::new(&compiled);
        let code = special_keycode(Special::Menu);
        let sym = state.key_get_one_sym(xkb::Keycode::new(code.0 as u32 + EVDEV_OFFSET));
        assert_eq!(xkb::keysym_get_name(sym), "Menu");
    }

    #[test]
    fn session_quit_chord_is_never_sent() {
        let both = Mods { shift: false, ctrl: true, alt: true };
        assert_eq!(sanitize_mods(Special::Backspace, both), Mods::NONE);
        assert_eq!(sanitize_mods(Special::Delete, both), Mods::NONE);
        // Everything else with Ctrl+Alt passes through untouched.
        assert_eq!(sanitize_mods(Special::F(4), both), both);
        let ctrl_only = Mods { ctrl: true, ..Mods::NONE };
        assert_eq!(sanitize_mods(Special::Backspace, ctrl_only), ctrl_only);
    }

    #[test]
    fn scratch_pool_has_headroom() {
        // Budget check for adding languages: every extra character needs
        // half a scratch keycode. Fails well before the pool is actually
        // exhausted so there's room to notice.
        let Some(keymap) = keymap() else { return };
        let _ = keymap;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let us = scan_chars(&compile(&context, "").unwrap());
        let extra = crate::osk::layout::all_typable_chars().into_iter().filter(|c| !us.contains_key(c)).count();
        let capacity = scratch_keycode_names().len() * 2;
        assert!(extra * 4 <= capacity * 3, "{extra} extra characters use more than 75% of {capacity} scratch slots");
    }
}
