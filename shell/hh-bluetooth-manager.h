/*
 * Ubuntu Handheld Shell - Bluetooth control (pairing, connecting, forgetting)
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gio/gio.h>

G_BEGIN_DECLS

#define HH_TYPE_BLUETOOTH_MANAGER (hh_bluetooth_manager_get_type ())
G_DECLARE_FINAL_TYPE (HhBluetoothManager, hh_bluetooth_manager, HH, BLUETOOTH_MANAGER, GObject)

/**
 * hh_bluetooth_manager_new:
 *
 * Talks to `bluetoothd` over its `org.bluez` D-Bus API - there is no
 * client library for Bluetooth the way libnm exists for NetworkManager, so
 * this is plain #GDBusObjectManager/#GDBusProxy, the same style already
 * used for the simpler system-bus proxies in hh-status.c and
 * hh-settings-time.c.
 *
 * Also registers this shell as the system's Bluetooth pairing agent with
 * "NoInputNoOutput" capability: every pairing request is accepted without
 * prompting, since there is no PIN-entry UI here and none of the
 * controllers this page is meant for (Xbox One, PS5 DualSense, Steam
 * Controller) need one - all three pair via Just Works / Secure Simple
 * Pairing. A device that genuinely requires a displayed PIN (some older
 * headsets, keyboards) will not be pairable from this page.
 *
 * Degrades to hh_bluetooth_manager_is_available() == %FALSE if
 * `bluetoothd` is not reachable on the system bus, same as the other
 * Settings pages when their backing service is absent.
 */
HhBluetoothManager *hh_bluetooth_manager_new (void);

gboolean hh_bluetooth_manager_is_available (HhBluetoothManager *self);

/**
 * hh_bluetooth_manager_get_objects:
 *
 * The raw `org.bluez` object tree (unowned - do not unref), for the
 * Bluetooth page to enumerate `org.bluez.Device1` objects directly rather
 * than this wrapper duplicating a device list. Connect to its own
 * "object-added"/"object-removed"/"interface-proxy-properties-changed"
 * signals to notice changes, or just listen for this object's ::changed,
 * which already forwards all three.
 */
GDBusObjectManager *hh_bluetooth_manager_get_objects (HhBluetoothManager *self);

gboolean hh_bluetooth_manager_get_powered (HhBluetoothManager *self);
void     hh_bluetooth_manager_set_powered (HhBluetoothManager *self, gboolean powered);

gboolean hh_bluetooth_manager_get_discovering (HhBluetoothManager *self);
void     hh_bluetooth_manager_start_discovery (HhBluetoothManager *self);
void     hh_bluetooth_manager_stop_discovery (HhBluetoothManager *self);

/* Pairs, marks the device Trusted (so it reconnects on its own next time
 * it powers on, without needing to be re-paired) and connects it. */
void hh_bluetooth_manager_pair (HhBluetoothManager *self, const char *device_path);

void hh_bluetooth_manager_connect_device (HhBluetoothManager *self, const char *device_path);

/* Unpairs and removes the device from the adapter entirely. */
void hh_bluetooth_manager_forget (HhBluetoothManager *self, const char *device_path);

/**
 * hh_bluetooth_manager_start_autopair_scan:
 *
 * For the out-of-the-box case: a controller that has never been paired to
 * this device before has no bond to reconnect with, so nothing short of a
 * scan will ever find it. Starts discovery and pairs the first device seen
 * that looks like a game controller (BlueZ's own "input-gaming" Icon,
 * which it derives from the Bluetooth class of device - the same signal
 * a real Bluetooth panel would use) and is not already paired. Stops
 * itself once it pairs something, or after a bounded timeout if nothing
 * shows up. A no-op if a scan is already running.
 *
 * Deliberately does not touch already-paired-but-disconnected devices -
 * that is normal reconnection, not first-time setup, and forcing a
 * Connect() on one here would have the same paging-collision problem a
 * background reconnect sweep did (see git history).
 */
void hh_bluetooth_manager_start_autopair_scan (HhBluetoothManager *self);

/* Cancels a scan started by hh_bluetooth_manager_start_autopair_scan(),
 * e.g. because a controller showed up some other way (USB) in the
 * meantime. Harmless to call when no scan is running. */
void hh_bluetooth_manager_stop_autopair_scan (HhBluetoothManager *self);

G_END_DECLS
