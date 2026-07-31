/*
 * Ubuntu Handheld Shell - Settings: Bluetooth page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gtk/gtk.h>

G_BEGIN_DECLS

/**
 * hh_settings_bluetooth_new:
 *
 * Pairing and management for Bluetooth devices - primarily game
 * controllers (Xbox One, PS5 DualSense, Steam Controller all pair over
 * Bluetooth without needing a PIN, see hh-bluetooth-manager.c), but this
 * is a general Bluetooth device list, not filtered to a "controller"
 * device class - anything nearby shows up here the same way a real
 * Bluetooth settings panel would list it.
 *
 * Degrades to an "unavailable" state if `bluetoothd` is not running.
 */
GtkWidget *hh_settings_bluetooth_new (void);

G_END_DECLS
