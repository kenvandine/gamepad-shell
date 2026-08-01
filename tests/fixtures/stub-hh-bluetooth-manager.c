/*
 * Ubuntu Handheld Shell - test-only stub for hh-bluetooth-manager.c
 *
 * hh-status.c references hh_bluetooth_manager_get_objects() (from
 * update_bluetooth(), reached only via hh_status_new(), which these tests
 * never call - HH_TYPE_STATUS is constructed directly instead so no real
 * HhBluetoothManager/org.bluez connection is needed). The reference still
 * has to resolve at link time, so this provides just that one symbol
 * instead of pulling in hh-bluetooth-manager.c's own org.bluez
 * GDBusObjectManagerClient setup.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-bluetooth-manager.h"

GDBusObjectManager *
hh_bluetooth_manager_get_objects (HhBluetoothManager *self)
{
  return NULL;
}
