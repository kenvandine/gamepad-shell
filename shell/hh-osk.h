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
 * hh_osk_handle_button:
 *
 * Routes one gamepad button to the keyboard: d-pad moves the highlight, A
 * activates the focused key, Y toggles Shift, X is a shortcut for
 * Backspace. B emits ::closed rather than acting directly, so the shell
 * decides what "close" means (put the controller back with the app).
 */
void hh_osk_handle_button (HhOsk *self, HhPadButton button);

G_END_DECLS
