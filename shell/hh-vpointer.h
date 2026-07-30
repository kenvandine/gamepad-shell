/*
 * Ubuntu Handheld Shell - synthetic pointer input
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <glib-object.h>

G_BEGIN_DECLS

#define HH_TYPE_VPOINTER (hh_vpointer_get_type ())
G_DECLARE_FINAL_TYPE (HhVpointer, hh_vpointer, HH, VPOINTER, GObject)

/* NULL if the compositor does not offer zwlr_virtual_pointer_manager_v1
 * (e.g. when the shell is not running under our own compositor). */
HhVpointer *hh_vpointer_new (void);

/* Moves the pointer to an absolute position within a width x height frame
 * (typically the output's logical size). */
void hh_vpointer_send_motion_absolute (HhVpointer *self,
                                       double      x,
                                       double      y,
                                       int         width,
                                       int         height);

/* Presses or releases a button, e.g. BTN_LEFT from linux/input-event-codes.h. */
void hh_vpointer_send_button (HhVpointer *self, guint32 button, gboolean pressed);

G_END_DECLS
