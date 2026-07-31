/*
 * Ubuntu Handheld Shell - Settings: Network page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gtk/gtk.h>

G_BEGIN_DECLS

/**
 * hh_settings_network_new:
 *
 * Wi-Fi scan/connect/forget and Ethernet DHCP/static IPv4, backed by
 * NetworkManager via libnm (see hh-network-manager.c). Degrades to an
 * "unavailable" state if NetworkManager is not running.
 *
 * Owns its own on-screen keyboard, embedded inline and hidden until a text
 * field (Wi-Fi password, static IP fields) is activated - see hh-settings.c
 * for how the shared gamepad router finds and drives it (the
 * "hh-settings-osk" object data set on the widget this returns).
 */
GtkWidget *hh_settings_network_new (void);

G_END_DECLS
