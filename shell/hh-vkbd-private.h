/*
 * Ubuntu Handheld Shell - synthetic keyboard input: internal test seams
 *
 * Exposed only for unit tests (see tests/unit/test-hh-vkbd.c). Not part of
 * the public API in hh-vkbd.h.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-vkbd.h"

G_BEGIN_DECLS

/* Character -> evdev keycode + shift state; see char_to_keycode(). Returns
 * FALSE for characters with no mapping. */
gboolean char_to_keycode (gunichar ch, guint16 *keycode, gboolean *shift);

G_END_DECLS
