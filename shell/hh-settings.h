/*
 * Ubuntu Handheld Shell - integrated Settings page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-bluetooth-manager.h"
#include "hh-gamepad.h"
#include "hh-ipc.h"

#include <gtk/gtk.h>

G_BEGIN_DECLS

#define HH_TYPE_SETTINGS (hh_settings_get_type ())
G_DECLARE_FINAL_TYPE (HhSettings, hh_settings, HH, SETTINGS, GtkBox)

/**
 * hh_settings_new:
 * @ipc: the compositor control channel, passed down to the pages (Display)
 *   that need it; unowned, must outlive the returned widget.
 * @bluetooth: shared manager instance, passed down to the Bluetooth page -
 *   see hh_settings_bluetooth_new()'s own doc comment for why this must be
 *   shared rather than constructed per-page.
 *
 * The in-process replacement for launching an external Settings app: a
 * sidebar (About / Network / Display / Time) plus a content pane for the
 * selected category, navigable the same way as the rest of the shell.
 */
GtkWidget *hh_settings_new (HhIpc *ipc, HhBluetoothManager *bluetooth);

/* Selects the first category and focuses its sidebar entry. Call before
 * showing the page fresh (mirrors hh_osk_reset()). */
void hh_settings_focus_default (HhSettings *self);

/**
 * hh_settings_handle_button:
 *
 * Routes one gamepad button: d-pad moves focus between the sidebar and the
 * selected category's content, A activates whatever is focused, B backs out
 * one level (content -> sidebar) or, from the sidebar, emits ::closed so the
 * caller decides what leaving Settings means (the same split OSK uses for B).
 */
void hh_settings_handle_button (HhSettings *self, HhPadButton button);

G_END_DECLS
