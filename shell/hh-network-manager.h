/*
 * Ubuntu Handheld Shell - NetworkManager control (Wi-Fi + Ethernet)
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <NetworkManager.h>
#include <glib-object.h>

G_BEGIN_DECLS

#define HH_TYPE_NETWORK_MANAGER (hh_network_manager_get_type ())
G_DECLARE_FINAL_TYPE (HhNetworkManager, hh_network_manager, HH, NETWORK_MANAGER, GObject)

/**
 * hh_network_manager_new:
 *
 * Connects to NetworkManager over D-Bus (via libnm's #NMClient) for the
 * Settings > Network page. This is a separate connection from the
 * lightweight status proxy in hh-status.c, which only ever reads the
 * global connectivity state for the top-bar icon; this one drives Wi-Fi
 * scanning/connecting and Ethernet configuration.
 *
 * Connecting is asynchronous; emits ::ready exactly once, whether or not
 * it succeeded (hh_network_manager_is_available() tells you which - NM may
 * simply not be installed, which the page shows rather than treats as an
 * error).
 *
 * ::changed fires whenever anything the Network page would want to redraw
 * changes - device list, access points, connection state - the handler is
 * expected to just re-read current state rather than track a diff.
 *
 * ::error carries a human-readable message when a requested operation
 * (connect, forget, apply) fails, for the page to show as feedback.
 */
HhNetworkManager *hh_network_manager_new (void);

gboolean hh_network_manager_is_available (HhNetworkManager *self);

/* First Wi-Fi / wired device found, or %NULL. A handheld has exactly one of
 * each that matters; multi-adapter docks are not a scenario this page
 * covers. */
NMDeviceWifi     *hh_network_manager_get_wifi_device (HhNetworkManager *self);
NMDeviceEthernet *hh_network_manager_get_ethernet_device (HhNetworkManager *self);

void hh_network_manager_scan_wifi (HhNetworkManager *self);

/* @psk: (nullable): the pre-shared key, or %NULL/empty for an open network. */
void hh_network_manager_connect_wifi (HhNetworkManager *self,
                                      NMAccessPoint    *ap,
                                      const char       *psk);

/* Deletes any saved connection profile matching @ap's SSID. A no-op if
 * there is no saved profile for it. */
void hh_network_manager_forget_wifi (HhNetworkManager *self, NMAccessPoint *ap);

void hh_network_manager_set_ethernet_dhcp (HhNetworkManager *self);

/* @dns: (nullable): comma-separated IPv4 addresses, or %NULL for none. */
void hh_network_manager_set_ethernet_static (HhNetworkManager *self,
                                             const char       *address,
                                             guint             prefix,
                                             const char       *gateway,
                                             const char       *dns);

G_END_DECLS
