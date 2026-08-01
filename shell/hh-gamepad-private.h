/*
 * Ubuntu Handheld Shell - game controller input: internal test seams
 *
 * A handful of otherwise-static pure functions, exposed only for unit
 * tests (see tests/unit/test-hh-gamepad.c). Not part of the public API in
 * hh-gamepad.h.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-gamepad.h"

#include <linux/input.h>

G_BEGIN_DECLS

/* Deadzone-adjusted, rescaled analog stick reading; see axis_analog(). */
double      axis_analog          (const struct input_absinfo *info, int value);

/* evdev key code -> logical pad button; see button_for_key(). */
HhPadButton button_for_key       (guint16 code);

/* Hat (d-pad) position -> logical direction, vertical-wins-ties; see
 * hat_direction(). */
HhPadButton hat_direction        (int x, int y);

/* EVIOCGBIT results -> "this looks like a gamepad"; see
 * bits_look_like_gamepad(). Arrays sized as ioctl(EVIOCGBIT) would fill
 * them: NBITS(KEY_MAX) and NBITS(ABS_MAX) unsigned longs respectively. */
gboolean    bits_look_like_gamepad (const unsigned long *keys, const unsigned long *abs);

G_END_DECLS
