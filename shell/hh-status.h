/*
 * Ubuntu Handheld Shell - status area (clock, battery, network)
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-bluetooth-manager.h"

#include <gtk/gtk.h>

G_BEGIN_DECLS

#define HH_TYPE_STATUS (hh_status_get_type ())
G_DECLARE_FINAL_TYPE (HhStatus, hh_status, HH, STATUS, GtkBox)

/**
 * hh_status_new:
 * @bluetooth: shared manager instance, also used by Settings > Bluetooth
 *   (see hh_settings_bluetooth_new()'s doc comment for why this must be
 *   shared rather than constructed per-widget) - watched only to show a
 *   small connected-device indicator, never to pair or forget anything.
 *
 * The right hand side of the top bar. Reads the clock format from
 * org.gnome.desktop.interface, the battery from UPower and the connection
 * type from NetworkManager, degrading quietly when any of them is absent.
 */
GtkWidget *hh_status_new (HhBluetoothManager *bluetooth);

G_END_DECLS
