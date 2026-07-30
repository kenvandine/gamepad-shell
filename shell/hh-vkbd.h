/*
 * Ubuntu Handheld Shell - synthetic keyboard input
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <glib-object.h>

G_BEGIN_DECLS

#define HH_TYPE_VKBD (hh_vkbd_get_type ())
G_DECLARE_FINAL_TYPE (HhVkbd, hh_vkbd, HH, VKBD, GObject)

/* NULL if the compositor does not offer zwp_virtual_keyboard_manager_v1
 * (e.g. when the shell is not running under our own compositor). */
HhVkbd *hh_vkbd_new (void);

/* Presses and releases the key that types @ch on a US layout, applying
 * Shift for anything that needs it (letters, and @ - _ etc). Only ASCII
 * printable characters are supported; anything else is ignored. */
void hh_vkbd_send_char (HhVkbd *self, gunichar ch);

void hh_vkbd_send_backspace (HhVkbd *self);
void hh_vkbd_send_enter (HhVkbd *self);
void hh_vkbd_send_space (HhVkbd *self);

/* Presses or releases a single evdev keycode (e.g. KEY_UP), without pairing
 * it with the opposite state the way hh_vkbd_send_char() does. For holding a
 * key down, such as forwarding a gamepad direction for as long as it is held. */
void hh_vkbd_send_key_state (HhVkbd *self, guint16 keycode, gboolean pressed);

G_END_DECLS
