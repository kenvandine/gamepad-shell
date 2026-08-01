/*
 * Ubuntu Handheld Shell - status area (clock, battery, network)
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-status.h"
#include "hh-status-private.h"

#include "hh-bluetooth-manager.h"

#include <gio/gio.h>

/* org.freedesktop.UPower.Device.State */
#define UPOWER_STATE_CHARGING       1
#define UPOWER_STATE_FULLY_CHARGED  4

/* org.freedesktop.NetworkManager.State */
#define NM_STATE_CONNECTED_GLOBAL  70

struct _HhStatus
{
  GtkBox parent_instance;

  GtkWidget *network_icon;
  GtkWidget *bluetooth_icon;
  GtkWidget *battery_icon;
  GtkWidget *battery_label;
  GtkWidget *battery_box;
  GtkWidget *clock_label;

  GSettings          *interface_settings;
  GDBusProxy         *upower;
  GDBusProxy         *network_manager;
  HhBluetoothManager *bluetooth;  /* owned; a second, independent watcher -
                                    * same reasoning as owning the NM/UPower
                                    * proxies directly rather than sharing
                                    * Settings > Bluetooth's instance. */

  guint clock_source;
};

G_DEFINE_FINAL_TYPE (HhStatus, hh_status, GTK_TYPE_BOX)

/* --------------------------------------------------------------- clock */

static void
update_clock (HhStatus *self)
{
  g_autoptr (GDateTime) now = g_date_time_new_now_local ();
  g_autofree char *text = NULL;
  gboolean twelve_hour = FALSE;

  if (self->interface_settings != NULL)
    {
      g_autofree char *format = g_settings_get_string (self->interface_settings, "clock-format");
      twelve_hour = g_strcmp0 (format, "12h") == 0;
    }

  /* %-I drops the leading zero, which is what a 12-hour clock should look
   * like; %R is the locale-independent 24-hour form. */
  text = twelve_hour ? g_date_time_format (now, "%-I:%M %p")
                     : g_date_time_format (now, "%R");

  gtk_label_set_text (GTK_LABEL (self->clock_label), text);
}

static gboolean
on_minute_tick (gpointer user_data)
{
  update_clock (HH_STATUS (user_data));

  return G_SOURCE_CONTINUE;
}

static gboolean
on_first_tick (gpointer user_data)
{
  HhStatus *self = user_data;

  update_clock (self);
  self->clock_source = g_timeout_add_seconds (60, on_minute_tick, self);

  return G_SOURCE_REMOVE;
}

static void
start_clock (HhStatus *self)
{
  g_autoptr (GDateTime) now = g_date_time_new_now_local ();
  guint seconds_to_next_minute = 60 - g_date_time_get_second (now);

  update_clock (self);

  /* Align to the top of the minute, then tick once a minute, so the display
   * is never more than a second behind the real time. */
  self->clock_source = g_timeout_add_seconds (seconds_to_next_minute, on_first_tick, self);
}

/* ------------------------------------------------------------- battery */

/* Pure decision logic, factored out of update_battery() so it can be unit
 * tested without a live D-Bus connection or GTK widgets - see
 * hh-status-private.h. Mirrors UPower's Device properties exactly. */
BatteryDisplay
compute_battery_display (GVariant *present, GVariant *type, GVariant *percentage, GVariant *state)
{
  BatteryDisplay result = { FALSE, 0, 0, NULL, FALSE };
  gboolean is_battery_device = FALSE;

  if (present != NULL)
    is_battery_device = g_variant_get_boolean (present);
  else if (type != NULL)
    is_battery_device = (g_variant_get_uint32 (type) == 2); /* 2 = Battery */
  else if (percentage != NULL)
    is_battery_device = TRUE;

  if (!is_battery_device || percentage == NULL)
    {
      /* A desktop or a dev laptop on AC with no battery: show nothing rather
       * than a permanently wrong icon. */
      return result;
    }

  result.visible = TRUE;
  result.level = g_variant_get_double (percentage);
  result.battery_state = state != NULL ? g_variant_get_uint32 (state) : 0;

  if (result.battery_state == UPOWER_STATE_CHARGING ||
      result.battery_state == UPOWER_STATE_FULLY_CHARGED)
    result.icon_name = "battery-full-charging-symbolic";
  else if (result.level >= 80)
    result.icon_name = "battery-full-symbolic";
  else if (result.level >= 55)
    result.icon_name = "battery-good-symbolic";
  else if (result.level >= 30)
    result.icon_name = "battery-low-symbolic";
  else if (result.level >= 10)
    result.icon_name = "battery-caution-symbolic";
  else
    result.icon_name = "battery-empty-symbolic";

  result.critical = result.level <= 15 && result.battery_state != UPOWER_STATE_CHARGING;

  return result;
}

static void
update_battery (HhStatus *self)
{
  g_autoptr (GVariant) percentage = NULL;
  g_autoptr (GVariant) state = NULL;
  g_autoptr (GVariant) present = NULL;
  g_autoptr (GVariant) type = NULL;
  g_autofree char *text = NULL;
  BatteryDisplay display;

  if (self->upower == NULL)
    {
      gtk_widget_set_visible (self->battery_box, FALSE);
      return;
    }

  present = g_dbus_proxy_get_cached_property (self->upower, "IsPresent");
  type = g_dbus_proxy_get_cached_property (self->upower, "Type");
  percentage = g_dbus_proxy_get_cached_property (self->upower, "Percentage");
  state = g_dbus_proxy_get_cached_property (self->upower, "State");

  display = compute_battery_display (present, type, percentage, state);

  gtk_widget_set_visible (self->battery_box, display.visible);
  if (!display.visible)
    return;

  text = g_strdup_printf ("%.0f%%", display.level);
  gtk_label_set_text (GTK_LABEL (self->battery_label), text);
  gtk_image_set_from_icon_name (GTK_IMAGE (self->battery_icon), display.icon_name);

  if (display.critical)
    gtk_widget_add_css_class (self->battery_box, "critical");
  else
    gtk_widget_remove_css_class (self->battery_box, "critical");
}

static void
on_upower_properties_changed (GDBusProxy *proxy, GVariant *changed, GStrv invalidated,
                              gpointer user_data)
{
  update_battery (HH_STATUS (user_data));
}

/* ------------------------------------------------------------- network */

/* Pure decision logic, factored out of update_network() so it can be unit
 * tested without a live D-Bus connection or GTK widgets - see
 * hh-status-private.h. Mirrors NetworkManager's root object properties. */
NetworkDisplay
compute_network_display (GVariant *state, GVariant *type)
{
  NetworkDisplay result = { "network-offline-symbolic" };
  const char *connection_type = NULL;
  guint32 nm_state = 0;

  if (state != NULL)
    nm_state = g_variant_get_uint32 (state);
  if (type != NULL)
    connection_type = g_variant_get_string (type, NULL);

  if (nm_state >= NM_STATE_CONNECTED_GLOBAL && connection_type != NULL)
    {
      if (g_str_has_prefix (connection_type, "802-11-wireless"))
        result.icon_name = "network-wireless-signal-excellent-symbolic";
      else if (g_str_has_prefix (connection_type, "802-3-ethernet"))
        result.icon_name = "network-wired-symbolic";
      else if (g_str_has_prefix (connection_type, "gsm") ||
               g_str_has_prefix (connection_type, "cdma"))
        result.icon_name = "network-cellular-signal-excellent-symbolic";
      else
        result.icon_name = "network-transmit-receive-symbolic";
    }

  return result;
}

static void
update_network (HhStatus *self)
{
  g_autoptr (GVariant) type = NULL;
  g_autoptr (GVariant) state = NULL;
  NetworkDisplay display;

  if (self->network_manager == NULL)
    {
      gtk_widget_set_visible (self->network_icon, FALSE);
      return;
    }

  state = g_dbus_proxy_get_cached_property (self->network_manager, "State");
  type = g_dbus_proxy_get_cached_property (self->network_manager, "PrimaryConnectionType");

  display = compute_network_display (state, type);

  gtk_image_set_from_icon_name (GTK_IMAGE (self->network_icon), display.icon_name);
  gtk_widget_set_visible (self->network_icon, TRUE);
}

static void
on_nm_properties_changed (GDBusProxy *proxy, GVariant *changed, GStrv invalidated,
                          gpointer user_data)
{
  update_network (HH_STATUS (user_data));
}

/* ----------------------------------------------------------- bluetooth */

static void
update_bluetooth (HhStatus *self)
{
  GDBusObjectManager *objects;
  g_autolist (GDBusObject) all = NULL;
  gboolean any_connected = FALSE;

  objects = self->bluetooth != NULL ? hh_bluetooth_manager_get_objects (self->bluetooth) : NULL;
  if (objects == NULL)
    {
      gtk_widget_set_visible (self->bluetooth_icon, FALSE);
      return;
    }

  all = g_dbus_object_manager_get_objects (objects);

  for (GList *l = all; l != NULL && !any_connected; l = l->next)
    {
      GDBusObject *object = l->data;
      g_autoptr (GDBusInterface) iface = g_dbus_object_get_interface (object, "org.bluez.Device1");
      g_autoptr (GVariant) connected = NULL;

      if (iface == NULL)
        continue;

      connected = g_dbus_proxy_get_cached_property (G_DBUS_PROXY (iface), "Connected");
      any_connected = connected != NULL && g_variant_get_boolean (connected);
    }

  gtk_widget_set_visible (self->bluetooth_icon, any_connected);
}

static void
on_bluetooth_changed (HhBluetoothManager *bt, gpointer user_data)
{
  update_bluetooth (HH_STATUS (user_data));
}

/* ----------------------------------------------------------- lifecycle */

static void
connect_system_services (HhStatus *self)
{
  g_autoptr (GError) upower_error = NULL;
  g_autoptr (GError) nm_error = NULL;

  self->upower = g_dbus_proxy_new_for_bus_sync (
    G_BUS_TYPE_SYSTEM,
    G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START,
    NULL,
    "org.freedesktop.UPower",
    "/org/freedesktop/UPower/devices/DisplayDevice",
    "org.freedesktop.UPower.Device",
    NULL, &upower_error);

  if (self->upower != NULL && g_dbus_proxy_get_cached_property (self->upower, "Percentage") == NULL)
    {
      g_clear_object (&self->upower);
      self->upower = g_dbus_proxy_new_for_bus_sync (
        G_BUS_TYPE_SYSTEM,
        G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START,
        NULL,
        "org.freedesktop.UPower",
        "/org/freedesktop/UPower/devices/battery_BAT0",
        "org.freedesktop.UPower.Device",
        NULL, NULL);
    }

  if (self->upower != NULL)
    g_signal_connect (self->upower, "g-properties-changed",
                      G_CALLBACK (on_upower_properties_changed), self);
  else
    g_debug ("no UPower: %s", upower_error->message);

  self->network_manager = g_dbus_proxy_new_for_bus_sync (
    G_BUS_TYPE_SYSTEM,
    G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START,
    NULL,
    "org.freedesktop.NetworkManager",
    "/org/freedesktop/NetworkManager",
    "org.freedesktop.NetworkManager",
    NULL, &nm_error);

  if (self->network_manager != NULL)
    g_signal_connect (self->network_manager, "g-properties-changed",
                      G_CALLBACK (on_nm_properties_changed), self);
  else
    g_debug ("no NetworkManager: %s", nm_error->message);

  update_battery (self);
  update_network (self);
}

static GtkWidget *
make_icon (const char *icon_name)
{
  GtkWidget *icon = gtk_image_new_from_icon_name (icon_name);

  gtk_image_set_pixel_size (GTK_IMAGE (icon), 20);

  return icon;
}

static void
hh_status_dispose (GObject *object)
{
  HhStatus *self = HH_STATUS (object);

  g_clear_handle_id (&self->clock_source, g_source_remove);
  g_clear_object (&self->interface_settings);
  g_clear_object (&self->upower);
  g_clear_object (&self->network_manager);

  /* Shared with Settings > Bluetooth (see hh_status_new()'s doc comment) -
   * disconnect explicitly before dropping the ref, since it may outlive
   * this widget. */
  if (self->bluetooth != NULL)
    g_signal_handlers_disconnect_by_data (self->bluetooth, self);
  g_clear_object (&self->bluetooth);

  G_OBJECT_CLASS (hh_status_parent_class)->dispose (object);
}

static void
hh_status_class_init (HhStatusClass *klass)
{
  G_OBJECT_CLASS (klass)->dispose = hh_status_dispose;
}

static void
hh_status_init (HhStatus *self)
{
  GSettingsSchemaSource *source = g_settings_schema_source_get_default ();
  g_autoptr (GSettingsSchema) schema = NULL;

  gtk_orientable_set_orientation (GTK_ORIENTABLE (self), GTK_ORIENTATION_HORIZONTAL);
  gtk_box_set_spacing (GTK_BOX (self), 14);
  gtk_widget_add_css_class (GTK_WIDGET (self), "status-area");

  self->network_icon = make_icon ("network-offline-symbolic");
  gtk_box_append (GTK_BOX (self), self->network_icon);

  /* Hidden by default - shown only once a Bluetooth device is actually
   * Connected (see update_bluetooth()), not just powered/paired, so it
   * reads as "a controller is connected right now" rather than "Bluetooth
   * is on". */
  self->bluetooth_icon = make_icon ("bluetooth-active-symbolic");
  gtk_widget_set_visible (self->bluetooth_icon, FALSE);
  gtk_box_append (GTK_BOX (self), self->bluetooth_icon);

  self->battery_box = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 6);
  gtk_widget_add_css_class (self->battery_box, "battery");
  self->battery_icon = make_icon ("battery-full-symbolic");
  self->battery_label = gtk_label_new ("");
  gtk_box_append (GTK_BOX (self->battery_box), self->battery_icon);
  gtk_box_append (GTK_BOX (self->battery_box), self->battery_label);
  gtk_box_append (GTK_BOX (self), self->battery_box);

  self->clock_label = gtk_label_new ("");
  gtk_widget_add_css_class (self->clock_label, "clock");
  gtk_box_append (GTK_BOX (self), self->clock_label);

  /* Present on any Ubuntu install, but the shell must still start on a
   * minimal image where gsettings-desktop-schemas is absent. */
  if (source != NULL)
    schema = g_settings_schema_source_lookup (source, "org.gnome.desktop.interface", TRUE);
  if (schema != NULL)
    self->interface_settings = g_settings_new ("org.gnome.desktop.interface");

  start_clock (self);
  connect_system_services (self);
}

GtkWidget *
hh_status_new (HhBluetoothManager *bluetooth)
{
  HhStatus *self = g_object_new (HH_TYPE_STATUS, NULL);

  self->bluetooth = g_object_ref (bluetooth);
  g_signal_connect (self->bluetooth, "changed", G_CALLBACK (on_bluetooth_changed), self);
  update_bluetooth (self);

  return GTK_WIDGET (self);
}
