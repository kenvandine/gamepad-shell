/*
 * Ubuntu Handheld Shell - IP address display for remote debugging
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gtk/gtk.h>

G_BEGIN_DECLS

#define HH_TYPE_NETWORK_INFO (hh_network_info_get_type ())
G_DECLARE_FINAL_TYPE (HhNetworkInfo, hh_network_info, HH, NETWORK_INFO, GtkBox)

/**
 * hh_network_info_new:
 *
 * A label showing this device's IP address(es), so a device booted for
 * remote debugging shows what to ssh to. Returns %NULL (nothing to add to
 * the top bar) unless /proc/cmdline carries the "ubuntu-handheld-debug"
 * token - present only when a --developer-debug build's "Ubuntu Debug" GRUB
 * entry was chosen at boot, never on an ordinary boot of the same image.
 */
GtkWidget *hh_network_info_new (void);

G_END_DECLS
