/*
 * Ubuntu Handheld Shell - test probe for hh-bluetooth-manager.c against a
 * mock org.bluez
 *
 * Prints the manager's state as key=value lines. An optional argument
 * ("start-discovery" or "set-powered-off") also drives the matching
 * action before re-printing the relevant property, pumping the main
 * context briefly so the round trip (call -> mock -> PropertiesChanged ->
 * GDBusObjectManagerClient's own proxy cache) has time to land - see
 * test_hh_bluetooth_manager_dbus.py.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-bluetooth-manager.h"

#include <stdio.h>
#include <string.h>

static void
print_bool (const char *key, gboolean value)
{
  printf ("%s=%s\n", key, value ? "true" : "false");
}

static void
pump_for_a_moment (void)
{
  gint64 until = g_get_monotonic_time () + 300 * 1000;

  while (g_get_monotonic_time () < until)
    g_main_context_iteration (NULL, FALSE);
}

int
main (int argc, char *argv[])
{
  HhBluetoothManager *mgr = hh_bluetooth_manager_new ();

  /* Object-tree sync happens on construction via
   * g_dbus_object_manager_client_new_for_bus_sync(), but the adapter
   * itself may need one more context iteration to settle its own initial
   * property cache. */
  pump_for_a_moment ();

  print_bool ("available", hh_bluetooth_manager_is_available (mgr));
  print_bool ("powered", hh_bluetooth_manager_get_powered (mgr));
  print_bool ("discovering", hh_bluetooth_manager_get_discovering (mgr));

  if (argc > 1 && g_strcmp0 (argv[1], "start-discovery") == 0)
    {
      hh_bluetooth_manager_start_discovery (mgr);
      pump_for_a_moment ();
      print_bool ("discovering_after_start", hh_bluetooth_manager_get_discovering (mgr));
    }
  else if (argc > 1 && g_strcmp0 (argv[1], "set-powered-off") == 0)
    {
      hh_bluetooth_manager_set_powered (mgr, FALSE);
      pump_for_a_moment ();
      print_bool ("powered_after_set", hh_bluetooth_manager_get_powered (mgr));
    }

  g_object_unref (mgr);

  return 0;
}
