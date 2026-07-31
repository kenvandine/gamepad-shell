/*
 * Ubuntu Handheld Shell - NetworkManager control (Wi-Fi + Ethernet)
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-network-manager.h"

#include <sys/socket.h>

struct _HhNetworkManager
{
  GObject parent_instance;

  NMClient     *client;       /* owned; NULL until ready, or if NM is unavailable */
  GCancellable *cancellable;

  NMDeviceWifi     *wifi_device;      /* unowned, borrowed from client */
  NMDeviceEthernet *ethernet_device;  /* unowned, borrowed from client */
};

G_DEFINE_FINAL_TYPE (HhNetworkManager, hh_network_manager, G_TYPE_OBJECT)

enum
{
  SIGNAL_READY,
  SIGNAL_CHANGED,
  SIGNAL_ERROR,
  N_SIGNALS
};

static guint signals[N_SIGNALS];

static void
emit_changed (HhNetworkManager *self)
{
  g_signal_emit (self, signals[SIGNAL_CHANGED], 0);
}

static void
emit_error (HhNetworkManager *self, const char *message)
{
  g_warning ("NetworkManager operation failed: %s", message);
  g_signal_emit (self, signals[SIGNAL_ERROR], 0, message);
}

static void
on_device_notify (GObject *device, GParamSpec *pspec, gpointer user_data)
{
  emit_changed (HH_NETWORK_MANAGER (user_data));
}

static void
rewire_devices (HhNetworkManager *self)
{
  const GPtrArray *devices;

  if (self->wifi_device != NULL)
    g_signal_handlers_disconnect_by_data (self->wifi_device, self);
  if (self->ethernet_device != NULL)
    g_signal_handlers_disconnect_by_data (self->ethernet_device, self);

  self->wifi_device = NULL;
  self->ethernet_device = NULL;

  if (self->client == NULL)
    return;

  devices = nm_client_get_devices (self->client);
  for (guint i = 0; devices != NULL && i < devices->len; i++)
    {
      NMDevice *device = g_ptr_array_index (devices, i);

      if (self->wifi_device == NULL && NM_IS_DEVICE_WIFI (device))
        self->wifi_device = NM_DEVICE_WIFI (device);
      else if (self->ethernet_device == NULL && NM_IS_DEVICE_ETHERNET (device))
        self->ethernet_device = NM_DEVICE_ETHERNET (device);
    }

  if (self->wifi_device != NULL)
    {
      g_signal_connect (self->wifi_device, "notify::access-points",
                        G_CALLBACK (on_device_notify), self);
      g_signal_connect (self->wifi_device, "notify::active-access-point",
                        G_CALLBACK (on_device_notify), self);
      g_signal_connect (self->wifi_device, "notify::state",
                        G_CALLBACK (on_device_notify), self);
    }

  if (self->ethernet_device != NULL)
    {
      g_signal_connect (self->ethernet_device, "notify::state",
                        G_CALLBACK (on_device_notify), self);
      g_signal_connect (self->ethernet_device, "notify::active-connection",
                        G_CALLBACK (on_device_notify), self);
    }
}

static void
on_client_devices_changed (GObject *client, GParamSpec *pspec, gpointer user_data)
{
  HhNetworkManager *self = user_data;

  rewire_devices (self);
  emit_changed (self);
}

static void
on_client_ready (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhNetworkManager *self = user_data;
  g_autoptr (GError) error = NULL;

  self->client = nm_client_new_finish (result, &error);

  if (self->client == NULL)
    {
      g_debug ("NetworkManager unavailable: %s",
              error != NULL ? error->message : "unknown error");
    }
  else
    {
      g_signal_connect (self->client, "notify::devices",
                        G_CALLBACK (on_client_devices_changed), self);
      g_signal_connect (self->client, "notify::active-connections",
                        G_CALLBACK (on_client_devices_changed), self);
      rewire_devices (self);
    }

  g_signal_emit (self, signals[SIGNAL_READY], 0);
}

gboolean
hh_network_manager_is_available (HhNetworkManager *self)
{
  g_return_val_if_fail (HH_IS_NETWORK_MANAGER (self), FALSE);
  return self->client != NULL;
}

NMDeviceWifi *
hh_network_manager_get_wifi_device (HhNetworkManager *self)
{
  g_return_val_if_fail (HH_IS_NETWORK_MANAGER (self), NULL);
  return self->wifi_device;
}

NMDeviceEthernet *
hh_network_manager_get_ethernet_device (HhNetworkManager *self)
{
  g_return_val_if_fail (HH_IS_NETWORK_MANAGER (self), NULL);
  return self->ethernet_device;
}

static void
on_scan_finished (GObject *source, GAsyncResult *result, gpointer user_data)
{
  g_autoptr (GError) error = NULL;

  if (!nm_device_wifi_request_scan_finish (NM_DEVICE_WIFI (source), result, &error))
    g_debug ("wifi scan request failed: %s", error != NULL ? error->message : "unknown error");
}

void
hh_network_manager_scan_wifi (HhNetworkManager *self)
{
  g_return_if_fail (HH_IS_NETWORK_MANAGER (self));

  if (self->wifi_device == NULL)
    return;

  nm_device_wifi_request_scan_async (self->wifi_device, self->cancellable,
                                     on_scan_finished, NULL);
}

static void
on_wifi_activated (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhNetworkManager *self = user_data;
  g_autoptr (GError) error = NULL;

  if (nm_client_add_and_activate_connection_finish (NM_CLIENT (source), result, &error) == NULL)
    emit_error (self, error != NULL ? error->message : "could not connect to that network");
}

void
hh_network_manager_connect_wifi (HhNetworkManager *self, NMAccessPoint *ap, const char *psk)
{
  g_autoptr (NMConnection) connection = NULL;
  NMSetting *wireless;
  GBytes *ssid;

  g_return_if_fail (HH_IS_NETWORK_MANAGER (self));
  g_return_if_fail (NM_IS_ACCESS_POINT (ap));

  if (self->client == NULL || self->wifi_device == NULL)
    return;

  ssid = nm_access_point_get_ssid (ap);
  if (ssid == NULL)
    return;

  connection = nm_simple_connection_new ();

  wireless = nm_setting_wireless_new ();
  g_object_set (wireless, NM_SETTING_WIRELESS_SSID, ssid, NULL);
  nm_connection_add_setting (connection, wireless);

  if (psk != NULL && *psk != '\0')
    {
      NMSetting *security = nm_setting_wireless_security_new ();

      g_object_set (security,
                    NM_SETTING_WIRELESS_SECURITY_KEY_MGMT, "wpa-psk",
                    NM_SETTING_WIRELESS_SECURITY_PSK, psk,
                    NULL);
      nm_connection_add_setting (connection, security);
    }

  nm_client_add_and_activate_connection_async (
    self->client, connection, NM_DEVICE (self->wifi_device),
    nm_object_get_path (NM_OBJECT (ap)), self->cancellable,
    on_wifi_activated, self);
}

static void
on_forget_deleted (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhNetworkManager *self = user_data;
  g_autoptr (GError) error = NULL;

  if (!nm_remote_connection_delete_finish (NM_REMOTE_CONNECTION (source), result, &error))
    emit_error (self, error != NULL ? error->message : "could not forget that network");
}

void
hh_network_manager_forget_wifi (HhNetworkManager *self, NMAccessPoint *ap)
{
  const GPtrArray *connections;
  GBytes *target_ssid;

  g_return_if_fail (HH_IS_NETWORK_MANAGER (self));
  g_return_if_fail (NM_IS_ACCESS_POINT (ap));

  if (self->client == NULL)
    return;

  target_ssid = nm_access_point_get_ssid (ap);
  if (target_ssid == NULL)
    return;

  connections = nm_client_get_connections (self->client);
  for (guint i = 0; connections != NULL && i < connections->len; i++)
    {
      NMRemoteConnection *candidate = g_ptr_array_index (connections, i);
      NMSettingWireless *wireless = nm_connection_get_setting_wireless (NM_CONNECTION (candidate));
      GBytes *candidate_ssid;

      if (wireless == NULL)
        continue;

      candidate_ssid = nm_setting_wireless_get_ssid (wireless);
      if (candidate_ssid != NULL && g_bytes_equal (candidate_ssid, target_ssid))
        {
          nm_remote_connection_delete_async (candidate, self->cancellable,
                                             on_forget_deleted, self);
          return;
        }
    }
}

/* Reuses the device's currently active profile, or its first existing wired
 * profile, so a device that already has a working DHCP connection keeps its
 * identity (id/uuid) instead of accumulating a new "Wired connection N"
 * every time someone visits this page. Only creates a fresh one if neither
 * exists yet. *out_is_new tells the caller whether to add-and-activate (new,
 * transfer full) or commit-and-reactivate (existing, transfer none). */
static NMConnection *
find_or_create_ethernet_connection (HhNetworkManager *self, gboolean *out_is_new)
{
  NMActiveConnection *active;
  const GPtrArray *connections;
  const char *iface;

  *out_is_new = FALSE;

  active = nm_device_get_active_connection (NM_DEVICE (self->ethernet_device));
  if (active != NULL)
    {
      NMRemoteConnection *existing = nm_active_connection_get_connection (active);

      if (existing != NULL)
        return NM_CONNECTION (existing);
    }

  connections = nm_client_get_connections (self->client);
  for (guint i = 0; connections != NULL && i < connections->len; i++)
    {
      NMRemoteConnection *candidate = g_ptr_array_index (connections, i);

      if (nm_connection_get_setting_wired (NM_CONNECTION (candidate)) != NULL)
        return NM_CONNECTION (candidate);
    }

  *out_is_new = TRUE;

  iface = nm_device_get_iface (NM_DEVICE (self->ethernet_device));

  NMConnection *connection = nm_simple_connection_new ();
  NMSetting *conn_setting = nm_setting_connection_new ();

  g_object_set (conn_setting,
                NM_SETTING_CONNECTION_ID, "Wired connection",
                NM_SETTING_CONNECTION_TYPE, NM_SETTING_WIRED_SETTING_NAME,
                NM_SETTING_CONNECTION_INTERFACE_NAME, iface,
                NULL);

  nm_connection_add_setting (connection, conn_setting);
  nm_connection_add_setting (connection, nm_setting_wired_new ());

  return connection;
}

static void
apply_ip4_settings (NMSettingIPConfig *ip4, const char *method, const char *address,
                    guint prefix, const char *gateway, const char *dns)
{
  g_object_set (ip4,
                NM_SETTING_IP_CONFIG_METHOD, method,
                NM_SETTING_IP_CONFIG_GATEWAY, NULL,
                NULL);
  nm_setting_ip_config_clear_addresses (ip4);
  nm_setting_ip_config_clear_dns (ip4);

  if (g_strcmp0 (method, "manual") != 0 || address == NULL)
    return;

  {
    g_autoptr (GError) error = NULL;
    NMIPAddress *ip_addr = nm_ip_address_new (AF_INET, address, prefix, &error);

    if (ip_addr == NULL)
      {
        g_warning ("invalid static IPv4 address %s/%u: %s",
                  address, prefix, error != NULL ? error->message : "unknown error");
      }
    else
      {
        nm_setting_ip_config_add_address (ip4, ip_addr);
        nm_ip_address_unref (ip_addr);
      }
  }

  if (gateway != NULL && *gateway != '\0')
    g_object_set (ip4, NM_SETTING_IP_CONFIG_GATEWAY, gateway, NULL);

  if (dns != NULL && *dns != '\0')
    {
      g_auto (GStrv) servers = g_strsplit (dns, ",", -1);

      for (guint i = 0; servers[i] != NULL; i++)
        {
          g_strstrip (servers[i]);
          if (*servers[i] != '\0')
            nm_setting_ip_config_add_dns (ip4, servers[i]);
        }
    }
}

static void
on_ethernet_activated (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhNetworkManager *self = user_data;
  g_autoptr (GError) error = NULL;

  if (nm_client_add_and_activate_connection_finish (NM_CLIENT (source), result, &error) == NULL)
    emit_error (self, error != NULL ? error->message : "could not apply the wired connection");
}

static void
on_ethernet_committed (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhNetworkManager *self = user_data;
  g_autoptr (GError) error = NULL;

  if (!nm_remote_connection_commit_changes_finish (NM_REMOTE_CONNECTION (source), result, &error))
    {
      emit_error (self, error != NULL ? error->message : "could not save the wired connection");
      return;
    }

  nm_client_activate_connection_async (self->client, NM_CONNECTION (source),
                                       NM_DEVICE (self->ethernet_device), NULL,
                                       self->cancellable, NULL, NULL);
}

static void
apply_ethernet_ip4 (HhNetworkManager *self, const char *method, const char *address,
                    guint prefix, const char *gateway, const char *dns)
{
  gboolean is_new = FALSE;
  NMConnection *connection;
  NMSettingIPConfig *ip4;

  if (self->client == NULL || self->ethernet_device == NULL)
    return;

  connection = find_or_create_ethernet_connection (self, &is_new);

  ip4 = nm_connection_get_setting_ip4_config (connection);
  if (ip4 == NULL)
    {
      ip4 = NM_SETTING_IP_CONFIG (nm_setting_ip4_config_new ());
      nm_connection_add_setting (connection, NM_SETTING (ip4));
    }

  apply_ip4_settings (ip4, method, address, prefix, gateway, dns);

  if (is_new)
    {
      nm_client_add_and_activate_connection_async (
        self->client, connection, NM_DEVICE (self->ethernet_device), NULL,
        self->cancellable, on_ethernet_activated, self);
      g_object_unref (connection);
    }
  else
    {
      nm_remote_connection_commit_changes_async (
        NM_REMOTE_CONNECTION (connection), TRUE, self->cancellable,
        on_ethernet_committed, self);
    }
}

void
hh_network_manager_set_ethernet_dhcp (HhNetworkManager *self)
{
  g_return_if_fail (HH_IS_NETWORK_MANAGER (self));
  apply_ethernet_ip4 (self, "auto", NULL, 0, NULL, NULL);
}

void
hh_network_manager_set_ethernet_static (HhNetworkManager *self, const char *address,
                                        guint prefix, const char *gateway, const char *dns)
{
  g_return_if_fail (HH_IS_NETWORK_MANAGER (self));
  g_return_if_fail (address != NULL);
  apply_ethernet_ip4 (self, "manual", address, prefix, gateway, dns);
}

static void
hh_network_manager_dispose (GObject *object)
{
  HhNetworkManager *self = HH_NETWORK_MANAGER (object);

  g_cancellable_cancel (self->cancellable);

  if (self->wifi_device != NULL)
    g_signal_handlers_disconnect_by_data (self->wifi_device, self);
  if (self->ethernet_device != NULL)
    g_signal_handlers_disconnect_by_data (self->ethernet_device, self);
  self->wifi_device = NULL;
  self->ethernet_device = NULL;

  g_clear_object (&self->client);
  g_clear_object (&self->cancellable);

  G_OBJECT_CLASS (hh_network_manager_parent_class)->dispose (object);
}

static void
hh_network_manager_class_init (HhNetworkManagerClass *klass)
{
  GObjectClass *object_class = G_OBJECT_CLASS (klass);

  object_class->dispose = hh_network_manager_dispose;

  signals[SIGNAL_READY] =
    g_signal_new ("ready", HH_TYPE_NETWORK_MANAGER, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 0);
  signals[SIGNAL_CHANGED] =
    g_signal_new ("changed", HH_TYPE_NETWORK_MANAGER, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 0);
  signals[SIGNAL_ERROR] =
    g_signal_new ("error", HH_TYPE_NETWORK_MANAGER, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 1, G_TYPE_STRING);
}

static void
hh_network_manager_init (HhNetworkManager *self)
{
  self->cancellable = g_cancellable_new ();
}

HhNetworkManager *
hh_network_manager_new (void)
{
  HhNetworkManager *self = g_object_new (HH_TYPE_NETWORK_MANAGER, NULL);

  nm_client_new_async (self->cancellable, on_client_ready, self);

  return self;
}
