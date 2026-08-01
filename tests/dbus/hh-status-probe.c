/*
 * Ubuntu Handheld Shell - test probe for hh-status.c against a mock D-Bus
 *
 * Constructs a real HhStatus widget (bypassing hh_status_new()'s
 * HhBluetoothManager requirement - see stub-hh-bluetooth-manager.c) so its
 * real connect_system_services()/update_battery()/update_network() run
 * against whatever UPower/NetworkManager mock is on the system bus this
 * process sees (DBUS_SYSTEM_BUS_ADDRESS, set by the Python dbusmock driver
 * in test_hh_status_dbus.py), then prints the resulting widget state as
 * simple key=value lines for the driver to assert on.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-status.h"

#include <gtk/gtk.h>
#include <stdio.h>

static void
print_bool (const char *key, gboolean value)
{
  printf ("%s=%s\n", key, value ? "true" : "false");
}

int
main (void)
{
  GtkWidget *status;
  GtkWidget *network_icon, *bluetooth_icon, *battery_box, *battery_icon, *battery_label;

  if (!gtk_init_check ())
    {
      fprintf (stderr, "gtk_init_check failed - no display available for this probe\n");
      return 2;
    }

  /* g_object_new(), not hh_status_new(): the latter requires a real
   * HhBluetoothManager, which this probe does not need - see
   * stub-hh-bluetooth-manager.c. hh_status_init() alone already runs
   * connect_system_services() against whatever is on the bus. */
  status = g_object_new (HH_TYPE_STATUS, NULL);
  g_object_ref_sink (status);

  network_icon = gtk_widget_get_first_child (status);
  bluetooth_icon = gtk_widget_get_next_sibling (network_icon);
  battery_box = gtk_widget_get_next_sibling (bluetooth_icon);

  battery_icon = gtk_widget_get_first_child (battery_box);
  battery_label = gtk_widget_get_next_sibling (battery_icon);

  print_bool ("network_visible", gtk_widget_get_visible (network_icon));
  printf ("network_icon_name=%s\n", gtk_image_get_icon_name (GTK_IMAGE (network_icon)));

  print_bool ("battery_visible", gtk_widget_get_visible (battery_box));
  if (gtk_widget_get_visible (battery_box))
    {
      printf ("battery_icon_name=%s\n", gtk_image_get_icon_name (GTK_IMAGE (battery_icon)));
      printf ("battery_text=%s\n", gtk_label_get_text (GTK_LABEL (battery_label)));
      print_bool ("battery_critical", gtk_widget_has_css_class (battery_box, "critical"));
    }

  g_object_unref (status);

  return 0;
}
