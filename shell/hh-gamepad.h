/*
 * Ubuntu Handheld Shell - game controller input
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <glib-object.h>

G_BEGIN_DECLS

typedef enum
{
  HH_PAD_NONE = 0,

  HH_PAD_UP,
  HH_PAD_DOWN,
  HH_PAD_LEFT,
  HH_PAD_RIGHT,

  HH_PAD_A,        /* south: accept */
  HH_PAD_B,        /* east:  back   */
  HH_PAD_X,        /* west:  close  */
  HH_PAD_Y,        /* north: all apps */

  HH_PAD_L1,
  HH_PAD_R1,

  HH_PAD_START,
  HH_PAD_SELECT,
  HH_PAD_GUIDE,

  HH_PAD_STICK_CLICK,  /* left stick pressed in: a pointer click */
} HhPadButton;

const char *hh_pad_button_to_string (HhPadButton button);

#define HH_TYPE_GAMEPAD (hh_gamepad_get_type ())
G_DECLARE_FINAL_TYPE (HhGamepad, hh_gamepad, HH, GAMEPAD, GObject)

/**
 * hh_gamepad_new:
 *
 * Watches /dev/input for game controllers and turns them into logical
 * button events.
 *
 * Reading evdev directly rather than going through Wayland is deliberate:
 * Wayland has no game controller protocol, and the shell must react to the
 * guide button even while a fullscreen game holds keyboard focus.
 */
HhGamepad *hh_gamepad_new (void);

/**
 * hh_gamepad_set_grabbed:
 *
 * Takes an exclusive (EVIOCGRAB) grab of every controller. Used while the
 * launcher or switcher is on screen so that navigating the shell does not
 * also press buttons in the game running underneath.
 */
void       hh_gamepad_set_grabbed (HhGamepad *self,
                                   gboolean   grabbed);

gboolean   hh_gamepad_get_grabbed (HhGamepad *self);

/* Number of controllers currently open. */
guint      hh_gamepad_get_n_devices (HhGamepad *self);

G_END_DECLS
