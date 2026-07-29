/*
 * Ubuntu Handheld Shell - status area (clock, battery, network)
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gtk/gtk.h>

G_BEGIN_DECLS

#define HH_TYPE_STATUS (hh_status_get_type ())
G_DECLARE_FINAL_TYPE (HhStatus, hh_status, HH, STATUS, GtkBox)

/**
 * hh_status_new:
 *
 * The right hand side of the top bar. Reads the clock format from
 * org.gnome.desktop.interface, the battery from UPower and the connection
 * type from NetworkManager, degrading quietly when any of them is absent.
 */
GtkWidget *hh_status_new (void);

G_END_DECLS
