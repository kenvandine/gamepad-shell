/*
 * Ubuntu Handheld Shell - on-screen keyboard
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-gamepad.h"
#include "hh-vkbd.h"

#include <gtk/gtk.h>

G_BEGIN_DECLS

#define HH_TYPE_OSK (hh_osk_get_type ())
G_DECLARE_FINAL_TYPE (HhOsk, hh_osk, HH, OSK, GtkBox)

/**
 * hh_osk_new:
 * @vkbd: (nullable): where key presses are injected. May be %NULL if the
 *   compositor did not offer the virtual-keyboard protocol, in which case
 *   the keyboard is still navigable but typing does nothing.
 */
GtkWidget *hh_osk_new (HhVkbd *vkbd);

/* Clears the Shift latch and focuses the first key. Call before showing. */
void hh_osk_reset (HhOsk *self);

/**
 * hh_osk_set_entry:
 * @entry: (nullable): a widget inside the shell's own process to type into
 *   directly, or %NULL to go back to injecting via #HhVkbd.
 *
 * By default the keyboard injects synthetic key events via #HhVkbd, which
 * the compositor delivers to whatever *other* Wayland surface currently has
 * keyboard focus (a game, a login prompt) - the keyboard panel itself never
 * takes focus. That is wrong for typing into a widget that lives in this
 * same process, such as a Wi-Fi password field in the Settings pages: there
 * is no other surface to receive the injected keys. When @entry is set,
 * key presses are applied directly to it with the GtkEditable API instead.
 */
void hh_osk_set_entry (HhOsk *self, GtkEditable *entry);

/**
 * hh_osk_handle_button:
 *
 * Routes one gamepad button to the keyboard: d-pad moves the highlight, A
 * activates the focused key, Y toggles Shift, X is a shortcut for
 * Backspace. B emits ::closed rather than acting directly, so the shell
 * decides what "close" means (put the controller back with the app).
 */
void hh_osk_handle_button (HhOsk *self, HhPadButton button);

G_END_DECLS
