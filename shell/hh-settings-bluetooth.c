/*
 * Ubuntu Handheld Shell - Settings: Bluetooth page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings-bluetooth.h"

#include "hh-bluetooth-manager.h"

typedef struct
{
  GtkWidget          *root;
  HhBluetoothManager *bt;  /* owned */

  GtkWidget *status_label;
  GtkWidget *power_button;
  GtkWidget *device_list;
} HhSettingsBluetooth;

/* Transfer full: g_variant_get_string()'s return value points into the
 * GVariant itself, which does not outlive this function, so the caller
 * needs its own copy rather than a borrowed pointer. */
static char *
device_label (GDBusProxy *device)
{
  g_autoptr (GVariant) alias = g_dbus_proxy_get_cached_property (device, "Alias");

  /* BlueZ's own Alias property already falls back to the address when a
   * device has not announced a friendly name, so this is never empty for
   * a real device. */
  return g_strdup (alias != NULL ? g_variant_get_string (alias, NULL) : "Unknown device");
}

static gboolean
device_get_bool (GDBusProxy *device, const char *property)
{
  g_autoptr (GVariant) value = g_dbus_proxy_get_cached_property (device, property);

  return value != NULL && g_variant_get_boolean (value);
}

static void
on_device_row_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsBluetooth *self = user_data;
  const char *path = g_object_get_data (G_OBJECT (button), "hh-settings-bt-path");
  gboolean paired = GPOINTER_TO_INT (g_object_get_data (G_OBJECT (button), "hh-settings-bt-paired"));

  if (path == NULL)
    return;

  if (paired)
    hh_bluetooth_manager_connect_device (self->bt, path);
  else
    hh_bluetooth_manager_pair (self->bt, path);
}

static void
on_forget_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsBluetooth *self = user_data;
  const char *path = g_object_get_data (G_OBJECT (button), "hh-settings-bt-path");

  if (path != NULL)
    hh_bluetooth_manager_forget (self->bt, path);
}

static GtkWidget *
build_device_row (HhSettingsBluetooth *self, const char *path, GDBusProxy *device)
{
  gboolean paired = device_get_bool (device, "Paired");
  gboolean connected = device_get_bool (device, "Connected");
  g_autofree char *name = device_label (device);
  GtkWidget *wrapper = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 10);
  GtkWidget *button = gtk_button_new ();
  GtkWidget *row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 14);
  GtkWidget *label = gtk_label_new (name);
  GtkWidget *status = gtk_label_new (connected ? "Connected" : paired ? "Paired" : "Available");

  gtk_widget_set_halign (label, GTK_ALIGN_START);
  gtk_widget_set_hexpand (label, TRUE);
  gtk_widget_add_css_class (status, "settings-option-description");
  gtk_box_append (GTK_BOX (row), label);
  gtk_box_append (GTK_BOX (row), status);

  gtk_button_set_child (GTK_BUTTON (button), row);
  gtk_widget_add_css_class (button, "settings-option-row");
  gtk_widget_set_hexpand (button, TRUE);
  if (connected)
    {
      gtk_widget_add_css_class (button, "current");
      gtk_widget_set_tooltip_text (button, "Already connected");
    }
  else if (paired)
    {
      gtk_widget_set_tooltip_text (button, "Connect");
    }
  else
    {
      gtk_widget_set_tooltip_text (button, "Pair");
    }

  g_object_set_data_full (G_OBJECT (button), "hh-settings-bt-path", g_strdup (path), g_free);
  g_object_set_data (G_OBJECT (button), "hh-settings-bt-paired", GINT_TO_POINTER (paired));
  g_signal_connect (button, "clicked", G_CALLBACK (on_device_row_clicked), self);

  gtk_box_append (GTK_BOX (wrapper), button);

  /* Forgetting used to only be reachable by tapping an already-connected
   * row, which meant a device stuck Paired but never able to reconnect
   * (e.g. a stale link key after being re-paired to a different host) had
   * no way to be cleared - tapping it just kept retrying the same broken
   * connection. A dedicated control fixes that: available for any paired
   * device, connected or not. */
  if (paired)
    {
      GtkWidget *forget_button = gtk_button_new_from_icon_name ("user-trash-symbolic");

      gtk_widget_add_css_class (forget_button, "bt-forget-button");
      gtk_widget_set_valign (forget_button, GTK_ALIGN_CENTER);
      gtk_widget_set_tooltip_text (forget_button, "Forget this device");
      g_object_set_data_full (G_OBJECT (forget_button), "hh-settings-bt-path", g_strdup (path), g_free);
      g_signal_connect (forget_button, "clicked", G_CALLBACK (on_forget_clicked), self);
      gtk_box_append (GTK_BOX (wrapper), forget_button);
    }

  return wrapper;
}

/* Connected-and-paired first, then paired, then everything discovery
 * turned up but nobody has paired yet - so the controller you actually
 * use stays at the top instead of scrolling off under whatever nearby
 * devices discovery happens to find. */
static int
device_rank (GDBusProxy *device)
{
  if (device_get_bool (device, "Connected"))
    return 0;
  if (device_get_bool (device, "Paired"))
    return 1;
  return 2;
}

static int
compare_device_objects (gconstpointer a, gconstpointer b, gpointer user_data)
{
  GDBusObject *oa = *(GDBusObject * const *) a;
  GDBusObject *ob = *(GDBusObject * const *) b;
  g_autoptr (GDBusInterface) ia = g_dbus_object_get_interface (oa, "org.bluez.Device1");
  g_autoptr (GDBusInterface) ib = g_dbus_object_get_interface (ob, "org.bluez.Device1");
  int ra = device_rank (G_DBUS_PROXY (ia));
  int rb = device_rank (G_DBUS_PROXY (ib));
  g_autofree char *name_a = NULL;
  g_autofree char *name_b = NULL;

  if (ra != rb)
    return ra - rb;

  name_a = device_label (G_DBUS_PROXY (ia));
  name_b = device_label (G_DBUS_PROXY (ib));
  return g_strcmp0 (name_a, name_b);
}

static void
rebuild_devices (HhSettingsBluetooth *self)
{
  GDBusObjectManager *objects = hh_bluetooth_manager_get_objects (self->bt);
  g_autolist (GDBusObject) all = NULL;
  GPtrArray *rows;
  GtkWidget *child;

  while ((child = gtk_widget_get_first_child (self->device_list)) != NULL)
    gtk_box_remove (GTK_BOX (self->device_list), child);

  if (objects == NULL)
    return;

  all = g_dbus_object_manager_get_objects (objects);
  rows = g_ptr_array_new ();

  for (GList *l = all; l != NULL; l = l->next)
    {
      GDBusObject *object = l->data;
      g_autoptr (GDBusInterface) iface = g_dbus_object_get_interface (object, "org.bluez.Device1");

      if (iface != NULL)
        g_ptr_array_add (rows, object);
    }

  g_ptr_array_sort_with_data (rows, compare_device_objects, NULL);

  if (rows->len == 0)
    {
      GtkWidget *label = gtk_label_new ("No devices found yet.");

      gtk_widget_add_css_class (label, "settings-status-label");
      gtk_box_append (GTK_BOX (self->device_list), label);
    }

  for (guint i = 0; i < rows->len; i++)
    {
      GDBusObject *object = g_ptr_array_index (rows, i);
      g_autoptr (GDBusInterface) iface = g_dbus_object_get_interface (object, "org.bluez.Device1");

      gtk_box_append (GTK_BOX (self->device_list),
                      build_device_row (self, g_dbus_object_get_object_path (object),
                                        G_DBUS_PROXY (iface)));
    }

  g_ptr_array_free (rows, TRUE);
}

static void
refresh_power_button (HhSettingsBluetooth *self)
{
  gboolean powered = hh_bluetooth_manager_get_powered (self->bt);

  gtk_button_set_label (GTK_BUTTON (self->power_button), powered ? "Bluetooth: On" : "Bluetooth: Off");
  if (powered)
    gtk_widget_add_css_class (self->power_button, "current");
  else
    gtk_widget_remove_css_class (self->power_button, "current");
}

static void
on_power_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsBluetooth *self = user_data;

  hh_bluetooth_manager_set_powered (self->bt, !hh_bluetooth_manager_get_powered (self->bt));
}

static void
on_bt_changed (HhBluetoothManager *bt, gpointer user_data)
{
  HhSettingsBluetooth *self = user_data;

  refresh_power_button (self);
  rebuild_devices (self);
}

static void
on_bt_error (HhBluetoothManager *bt, const char *message, gpointer user_data)
{
  HhSettingsBluetooth *self = user_data;

  gtk_widget_set_visible (self->status_label, TRUE);
  gtk_label_set_text (GTK_LABEL (self->status_label), message);
}

/* Discovery has its own bluetoothd-side timeout, so there is nothing to
 * stop when the page is left - and re-requesting it every time the page
 * is shown keeps the list fresh, the same reasoning as the Display and
 * Network pages' own re-query-on-map. */
static void
on_page_mapped (GtkWidget *widget, gpointer user_data)
{
  HhSettingsBluetooth *self = user_data;

  if (hh_bluetooth_manager_get_powered (self->bt))
    hh_bluetooth_manager_start_discovery (self->bt);
}

static void
free_bluetooth (gpointer data)
{
  HhSettingsBluetooth *self = data;

  g_signal_handlers_disconnect_by_data (self->bt, self);
  g_object_unref (self->bt);
  g_free (self);
}

GtkWidget *
hh_settings_bluetooth_new (HhBluetoothManager *bluetooth)
{
  HhSettingsBluetooth *self = g_new0 (HhSettingsBluetooth, 1);
  GtkWidget *scroller;
  GtkWidget *content;

  self->bt = g_object_ref (bluetooth);

  self->root = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  gtk_widget_add_css_class (self->root, "bluetooth-page");

  self->status_label = gtk_label_new ("");
  gtk_widget_add_css_class (self->status_label, "settings-status-label");
  gtk_widget_set_visible (self->status_label, !hh_bluetooth_manager_is_available (self->bt));
  if (!hh_bluetooth_manager_is_available (self->bt))
    gtk_label_set_text (GTK_LABEL (self->status_label), "Bluetooth is not available.");
  gtk_box_append (GTK_BOX (self->root), self->status_label);

  content = gtk_box_new (GTK_ORIENTATION_VERTICAL, 14);

  self->power_button = gtk_button_new_with_label ("Bluetooth");
  gtk_widget_add_css_class (self->power_button, "settings-option-row");
  gtk_widget_set_sensitive (self->power_button, hh_bluetooth_manager_is_available (self->bt));
  g_signal_connect (self->power_button, "clicked", G_CALLBACK (on_power_clicked), self);
  gtk_box_append (GTK_BOX (content), self->power_button);

  self->device_list = gtk_box_new (GTK_ORIENTATION_VERTICAL, 8);
  gtk_box_append (GTK_BOX (content), self->device_list);

  scroller = gtk_scrolled_window_new ();
  gtk_scrolled_window_set_policy (GTK_SCROLLED_WINDOW (scroller),
                                  GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
  gtk_scrolled_window_set_child (GTK_SCROLLED_WINDOW (scroller), content);
  gtk_widget_set_vexpand (scroller, TRUE);
  gtk_box_append (GTK_BOX (self->root), scroller);

  g_signal_connect (self->bt, "changed", G_CALLBACK (on_bt_changed), self);
  g_signal_connect (self->bt, "error", G_CALLBACK (on_bt_error), self);
  g_signal_connect (self->root, "map", G_CALLBACK (on_page_mapped), self);

  if (hh_bluetooth_manager_is_available (self->bt))
    {
      refresh_power_button (self);
      rebuild_devices (self);
    }

  g_object_set_data_full (G_OBJECT (self->root), "hh-settings-bluetooth", self, free_bluetooth);

  return self->root;
}
