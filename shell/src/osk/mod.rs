// Gamepad Shell - on-screen keyboard
//
// A full PC-style keyboard for a handheld: every key a game or desktop
// app expects (Esc, Tab, Ctrl, Alt, arrows, F1-F12, the navigation
// cluster), one-tap symbol and editing-shortcut layers, long-press
// accents, several languages, word suggestions and optional swipe typing
// - driven equally well by a controller or a touchscreen.
//
//   layout    - what keys exist, per language (pure data)
//   nav       - where the controller cursor moves (pure logic)
//   predict   - word lists, completion and correction (pure logic)
//   swipe     - gesture-typing decoder (pure logic)
//   prefs     - enabled layouts, suggestions/swipe toggles (GSettings)
//   keyboard  - the widget/controller itself, typing into a `Target`
//   embedded  - the Settings/Store flavour, typing into a GtkEditable
//
// main.rs owns the system-wide keyboard (a `Keyboard` with a
// `VkbdTarget`, typing into games through the virtual keyboard);
// everything else uses `EmbeddedOsk`.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod embedded;
pub mod keyboard;
pub mod layout;
pub mod nav;
pub mod predict;
pub mod prefs;
pub mod swipe;

pub use embedded::EmbeddedOsk;
pub use keyboard::{set_pad_glyphs, InputHint, Keyboard, Options, Target, VkbdTarget};

use gtk::prelude::*;
use gtk4 as gtk;

/// Shows or hides a settings page's embedded OSK, presented as a
/// popover floating over the page rather than a widget in its own
/// document flow - each page adds `osk_root` to a `gtk::Overlay`
/// anchored to the bottom (see settings_ui.rs's `build_settings_page()`),
/// so it always renders in full instead of being clipped by - or needing
/// to be scrolled to within - a `GtkScrolledWindow` the way an in-flow
/// OSK was before this existed.
///
/// A floating overlay has no effect on its own on the page's layout, so
/// it can cover whatever field is being typed into. This reserves
/// `osk_root`'s own measured height as bottom margin on `content` (the
/// page's *scrollable* content, not its outer root) while shown, giving
/// `GtkScrolledWindow`'s own "scroll the focused widget into view"
/// behaviour genuine extra room to scroll the focused entry clear of the
/// popover. That mechanism has no idea an overlay sibling is visually
/// covering part of its viewport, so without this reserved margin it can
/// stop scrolling right at the popover's covered edge.
pub fn set_overlay_visible(osk_root: &gtk::Widget, content: &gtk::Widget, visible: bool) {
    if visible {
        let (_, natural, _, _) = osk_root.measure(gtk::Orientation::Vertical, -1);
        content.set_margin_bottom(natural);
    } else {
        content.set_margin_bottom(0);
    }
    osk_root.set_visible(visible);
}
