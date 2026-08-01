/*
 * Ubuntu Handheld Shell - Bluetooth control (pairing, connecting, forgetting)
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-bluetooth-manager.h"

/* Radio power/connectable bootstrap and the pairing agent both now live in
 * the standalone ubuntu-handheld-btinputd daemon, which owns them for the
 * whole system regardless of whether this shell process is even running -
 * see btinputd/ and RUST-MIGRATION.md's note on this. This manager is left
 * as a thin client: it lists devices and issues Pair/Connect/Forget calls,
 * but assumes some other process (btinputd in production) has already made
 * the adapter powered, connectable, and has a default agent registered. */

struct _HhBluetoothManager
{
  GObject parent_instance;

  GDBusConnection     *connection;  /* owned; system bus */
  GDBusObjectManager  *objects;     /* owned; the org.bluez object tree */
  char                *adapter_path;  /* owned; first adapter found, or NULL */

  /* Out-of-the-box first-time pairing - see hh_bluetooth_manager_start_autopair_scan(). */
  gboolean             autopairing;
  gulong               autopair_changed_id;
  guint                autopair_timeout_id;
};

G_DEFINE_FINAL_TYPE (HhBluetoothManager, hh_bluetooth_manager, G_TYPE_OBJECT)

enum
{
  SIGNAL_CHANGED,
  SIGNAL_ERROR,
  N_SIGNALS
};

static guint signals[N_SIGNALS];

static void
emit_changed (HhBluetoothManager *self)
{
  g_signal_emit (self, signals[SIGNAL_CHANGED], 0);
}

static void
emit_error (HhBluetoothManager *self, const char *message)
{
  g_warning ("Bluetooth operation failed: %s", message);
  g_signal_emit (self, signals[SIGNAL_ERROR], 0, message);
}

gboolean
hh_bluetooth_manager_is_available (HhBluetoothManager *self)
{
  g_return_val_if_fail (HH_IS_BLUETOOTH_MANAGER (self), FALSE);
  return self->objects != NULL;
}

GDBusObjectManager *
hh_bluetooth_manager_get_objects (HhBluetoothManager *self)
{
  g_return_val_if_fail (HH_IS_BLUETOOTH_MANAGER (self), NULL);
  return self->objects;
}

static GDBusProxy *
get_interface_proxy (HhBluetoothManager *self, const char *object_path, const char *interface_name)
{
  g_autoptr (GDBusObject) object = NULL;
  GDBusInterface *iface;

  if (self->objects == NULL || object_path == NULL)
    return NULL;

  object = g_dbus_object_manager_get_object (self->objects, object_path);
  if (object == NULL)
    return NULL;

  iface = g_dbus_object_get_interface (object, interface_name);
  return iface != NULL ? G_DBUS_PROXY (iface) : NULL;
}

static GDBusProxy *
get_adapter_proxy (HhBluetoothManager *self)
{
  return get_interface_proxy (self, self->adapter_path, "org.bluez.Adapter1");
}

static GDBusProxy *
get_device_proxy (HhBluetoothManager *self, const char *device_path)
{
  return get_interface_proxy (self, device_path, "org.bluez.Device1");
}

static void
on_call_finished (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhBluetoothManager *self = user_data;
  g_autoptr (GError) error = NULL;
  g_autoptr (GVariant) reply = NULL;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), result, &error);

  if (reply == NULL)
    emit_error (self, error != NULL ? error->message : "request failed");
}

gboolean
hh_bluetooth_manager_get_powered (HhBluetoothManager *self)
{
  g_autoptr (GDBusProxy) adapter = NULL;
  g_autoptr (GVariant) value = NULL;

  g_return_val_if_fail (HH_IS_BLUETOOTH_MANAGER (self), FALSE);

  adapter = get_adapter_proxy (self);
  if (adapter == NULL)
    return FALSE;

  value = g_dbus_proxy_get_cached_property (adapter, "Powered");
  return value != NULL && g_variant_get_boolean (value);
}

static void
set_property (HhBluetoothManager *self, GDBusProxy *proxy, const char *interface_name,
              const char *property_name, GVariant *value)
{
  g_dbus_proxy_call (proxy, "org.freedesktop.DBus.Properties.Set",
                     g_variant_new ("(ssv)", interface_name, property_name, value),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL, on_call_finished, self);
}

void
hh_bluetooth_manager_set_powered (HhBluetoothManager *self, gboolean powered)
{
  g_autoptr (GDBusProxy) adapter = NULL;

  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  adapter = get_adapter_proxy (self);
  if (adapter == NULL)
    return;

  set_property (self, adapter, "org.bluez.Adapter1", "Powered", g_variant_new_boolean (powered));
}

gboolean
hh_bluetooth_manager_get_discovering (HhBluetoothManager *self)
{
  g_autoptr (GDBusProxy) adapter = NULL;
  g_autoptr (GVariant) value = NULL;

  g_return_val_if_fail (HH_IS_BLUETOOTH_MANAGER (self), FALSE);

  adapter = get_adapter_proxy (self);
  if (adapter == NULL)
    return FALSE;

  value = g_dbus_proxy_get_cached_property (adapter, "Discovering");
  return value != NULL && g_variant_get_boolean (value);
}

void
hh_bluetooth_manager_start_discovery (HhBluetoothManager *self)
{
  g_autoptr (GDBusProxy) adapter = NULL;

  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  adapter = get_adapter_proxy (self);
  if (adapter == NULL)
    return;

  g_dbus_proxy_call (adapter, "StartDiscovery", NULL, G_DBUS_CALL_FLAGS_NONE, -1,
                     NULL, on_call_finished, self);
}

void
hh_bluetooth_manager_stop_discovery (HhBluetoothManager *self)
{
  g_autoptr (GDBusProxy) adapter = NULL;

  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  adapter = get_adapter_proxy (self);
  if (adapter == NULL)
    return;

  /* Fire-and-forget: stopping discovery failing is not worth surfacing an
   * error banner for (it usually just means discovery had already
   * stopped on its own after bluetoothd's own timeout). */
  g_dbus_proxy_call (adapter, "StopDiscovery", NULL, G_DBUS_CALL_FLAGS_NONE, -1, NULL, NULL, NULL);
}

static void
on_connect_finished (GObject *source, GAsyncResult *result, gpointer user_data)
{
  g_autoptr (GError) error = NULL;
  g_autoptr (GVariant) reply = NULL;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), result, &error);

  /* Pairing itself already succeeded by the time this runs (see
   * hh_bluetooth_manager_pair()) - a failure here just means the device
   * did not bring its HID profile up automatically and needs a manual
   * "Connect" later, not that the pairing needs to be reported as failed. */
  if (reply == NULL)
    g_debug ("post-pair connect failed: %s", error != NULL ? error->message : "unknown error");
}

static void
on_pair_finished (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhBluetoothManager *self = user_data;
  g_autoptr (GError) error = NULL;
  g_autoptr (GVariant) reply = NULL;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), result, &error);

  if (reply == NULL)
    {
      emit_error (self, error != NULL ? error->message : "could not pair");
      return;
    }

  set_property (self, G_DBUS_PROXY (source), "org.bluez.Device1", "Trusted", g_variant_new_boolean (TRUE));
  g_dbus_proxy_call (G_DBUS_PROXY (source), "Connect", NULL, G_DBUS_CALL_FLAGS_NONE, -1,
                     NULL, on_connect_finished, NULL);
}

void
hh_bluetooth_manager_pair (HhBluetoothManager *self, const char *device_path)
{
  g_autoptr (GDBusProxy) device = NULL;

  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  device = get_device_proxy (self, device_path);
  if (device == NULL)
    return;

  /* Pairing waits on the agent exchange (instant for our auto-accepting
   * NoInputNoOutput agent, but the remote side still has to answer) -
   * default timeouts are tuned for ordinary method calls, not this. */
  g_dbus_proxy_call (device, "Pair", NULL, G_DBUS_CALL_FLAGS_NONE, 60000,
                     NULL, on_pair_finished, self);
}

void
hh_bluetooth_manager_connect_device (HhBluetoothManager *self, const char *device_path)
{
  g_autoptr (GDBusProxy) device = NULL;

  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  device = get_device_proxy (self, device_path);
  if (device == NULL)
    return;

  g_dbus_proxy_call (device, "Connect", NULL, G_DBUS_CALL_FLAGS_NONE, -1,
                     NULL, on_call_finished, self);
}

void
hh_bluetooth_manager_forget (HhBluetoothManager *self, const char *device_path)
{
  g_autoptr (GDBusProxy) adapter = NULL;

  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  adapter = get_adapter_proxy (self);
  if (adapter == NULL)
    return;

  g_dbus_proxy_call (adapter, "RemoveDevice", g_variant_new ("(o)", device_path),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL, on_call_finished, self);
}

/* ------------------------------------------------------------ autopair */

#define AUTOPAIR_SCAN_TIMEOUT_SECONDS 30

static gboolean
device_is_unpaired_controller (GDBusProxy *device)
{
  g_autoptr (GVariant) paired = g_dbus_proxy_get_cached_property (device, "Paired");
  g_autoptr (GVariant) icon = g_dbus_proxy_get_cached_property (device, "Icon");

  if (paired != NULL && g_variant_get_boolean (paired))
    return FALSE;

  /* BlueZ derives Icon from the device's Bluetooth class of device: any
   * Peripheral-major-class device whose minor class is Joystick or Gamepad
   * gets "input-gaming" - the same signal a real Bluetooth settings panel
   * uses to group controllers, so no need to decode class bits ourselves. */
  return icon != NULL && g_strcmp0 (g_variant_get_string (icon, NULL), "input-gaming") == 0;
}

static void
autopair_scan_stop (HhBluetoothManager *self)
{
  if (!self->autopairing)
    return;

  self->autopairing = FALSE;
  g_clear_handle_id (&self->autopair_timeout_id, g_source_remove);

  if (self->autopair_changed_id != 0)
    {
      g_signal_handler_disconnect (self, self->autopair_changed_id);
      self->autopair_changed_id = 0;
    }

  hh_bluetooth_manager_stop_discovery (self);
}

static gboolean
on_autopair_timeout (gpointer user_data)
{
  HhBluetoothManager *self = user_data;

  self->autopair_timeout_id = 0;
  g_debug ("auto-pair scan timed out with no first-time controller found");
  autopair_scan_stop (self);

  return G_SOURCE_REMOVE;
}

/* Runs on every hh_bluetooth_manager ::changed - i.e. every device
 * add/remove/property change bluetoothd reports while a scan is active,
 * which is exactly when a newly-visible controller would show up. */
static void
on_autopair_scan_changed (HhBluetoothManager *self, gpointer user_data)
{
  g_autolist (GDBusObject) all = NULL;

  if (self->objects == NULL)
    return;

  all = g_dbus_object_manager_get_objects (self->objects);

  for (GList *l = all; l != NULL; l = l->next)
    {
      GDBusObject *object = l->data;
      g_autoptr (GDBusInterface) iface = g_dbus_object_get_interface (object, "org.bluez.Device1");

      if (iface == NULL || !device_is_unpaired_controller (G_DBUS_PROXY (iface)))
        continue;

      g_debug ("auto-pair: pairing first-time controller at %s",
               g_dbus_object_get_object_path (object));

      /* Stop the scan before pairing, not after: hh_bluetooth_manager_pair()
       * is itself async and its own completion touches self->autopairing
       * for nothing, and leaving discovery running while a Pair() is in
       * flight serves no purpose. */
      hh_bluetooth_manager_pair (self, g_dbus_object_get_object_path (object));
      autopair_scan_stop (self);
      return;
    }
}

void
hh_bluetooth_manager_start_autopair_scan (HhBluetoothManager *self)
{
  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  if (self->autopairing || !hh_bluetooth_manager_is_available (self) || self->adapter_path == NULL)
    return;

  self->autopairing = TRUE;
  self->autopair_changed_id =
    g_signal_connect (self, "changed", G_CALLBACK (on_autopair_scan_changed), NULL);
  self->autopair_timeout_id =
    g_timeout_add_seconds (AUTOPAIR_SCAN_TIMEOUT_SECONDS, on_autopair_timeout, self);

  hh_bluetooth_manager_start_discovery (self);

  /* Catches a controller that was already sitting in the object tree
   * (e.g. still discoverable from a moment ago) before this scan's own
   * ::changed events start arriving. */
  on_autopair_scan_changed (self, NULL);
}

void
hh_bluetooth_manager_stop_autopair_scan (HhBluetoothManager *self)
{
  g_return_if_fail (HH_IS_BLUETOOTH_MANAGER (self));

  autopair_scan_stop (self);
}

/* --------------------------------------------------------------- object tree */

static char *
find_adapter_path (GDBusObjectManager *objects)
{
  g_autolist (GDBusObject) all = g_dbus_object_manager_get_objects (objects);

  for (GList *l = all; l != NULL; l = l->next)
    {
      GDBusObject *object = l->data;
      g_autoptr (GDBusInterface) iface = g_dbus_object_get_interface (object, "org.bluez.Adapter1");

      if (iface != NULL)
        return g_strdup (g_dbus_object_get_object_path (object));
    }

  return NULL;
}

/* Adapter discovery can race bluetoothd's own startup - the object manager
 * client below can finish its initial sync before hci0's Adapter1 object
 * has actually been exported yet, which would otherwise leave adapter_path
 * NULL forever for the rest of the session. Re-running this from
 * on_objects_changed() on every object-tree change means a late-appearing
 * adapter still gets picked up.
 *
 * This does not power the radio on or make it connectable - that bootstrap,
 * along with the pairing agent, is ubuntu-handheld-btinputd's job now (see
 * btinputd/), so it happens regardless of whether this shell is running. */
static void
update_adapter_path (HhBluetoothManager *self)
{
  if (self->adapter_path == NULL)
    self->adapter_path = find_adapter_path (self->objects);
}

static void
on_objects_changed (GDBusObjectManager *manager, GDBusObject *object, gpointer user_data)
{
  HhBluetoothManager *self = user_data;

  /* This callback backs both "object-added" and "object-removed", which
   * differ only in this second parameter - the real reason it needs to be
   * declared here at all is that omitting it (as this used to) shifts every
   * later parameter, so `user_data` inside the function body was actually
   * receiving the GDBusObject* instead of self. That sent a wrongly-typed
   * pointer into emit_changed()'s g_signal_emit(), which is exactly what
   * was behind the "signal id 'N' is invalid for instance" spam seen in the
   * journal on real hardware. */
  update_adapter_path (self);
  emit_changed (self);
}

static void
on_interface_proxy_properties_changed (GDBusObjectManagerClient *manager, GDBusObjectProxy *object_proxy,
                                       GDBusProxy *interface_proxy, GVariant *changed_properties,
                                       const gchar *const *invalidated_properties, gpointer user_data)
{
  emit_changed (HH_BLUETOOTH_MANAGER (user_data));
}

/* ------------------------------------------------------------- lifecycle */

static void
hh_bluetooth_manager_dispose (GObject *object)
{
  HhBluetoothManager *self = HH_BLUETOOTH_MANAGER (object);

  g_clear_handle_id (&self->autopair_timeout_id, g_source_remove);
  if (self->autopair_changed_id != 0)
    {
      g_signal_handler_disconnect (self, self->autopair_changed_id);
      self->autopair_changed_id = 0;
    }

  g_clear_pointer (&self->adapter_path, g_free);
  g_clear_object (&self->objects);
  g_clear_object (&self->connection);

  G_OBJECT_CLASS (hh_bluetooth_manager_parent_class)->dispose (object);
}

static void
hh_bluetooth_manager_class_init (HhBluetoothManagerClass *klass)
{
  GObjectClass *object_class = G_OBJECT_CLASS (klass);

  object_class->dispose = hh_bluetooth_manager_dispose;

  signals[SIGNAL_CHANGED] =
    g_signal_new ("changed", HH_TYPE_BLUETOOTH_MANAGER, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 0);
  signals[SIGNAL_ERROR] =
    g_signal_new ("error", HH_TYPE_BLUETOOTH_MANAGER, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 1, G_TYPE_STRING);
}

static void
hh_bluetooth_manager_init (HhBluetoothManager *self)
{
}

HhBluetoothManager *
hh_bluetooth_manager_new (void)
{
  HhBluetoothManager *self = g_object_new (HH_TYPE_BLUETOOTH_MANAGER, NULL);
  g_autoptr (GError) error = NULL;

  self->connection = g_bus_get_sync (G_BUS_TYPE_SYSTEM, NULL, &error);
  if (self->connection == NULL)
    {
      g_debug ("no system bus: %s", error->message);
      return self;
    }

  self->objects = g_dbus_object_manager_client_new_for_bus_sync (
    G_BUS_TYPE_SYSTEM, G_DBUS_OBJECT_MANAGER_CLIENT_FLAGS_NONE,
    "org.bluez", "/", NULL, NULL, NULL, NULL, &error);

  if (self->objects == NULL)
    {
      g_debug ("no org.bluez (bluetoothd not running?): %s", error->message);
      return self;
    }

  g_signal_connect (self->objects, "object-added", G_CALLBACK (on_objects_changed), self);
  g_signal_connect (self->objects, "object-removed", G_CALLBACK (on_objects_changed), self);
  g_signal_connect (self->objects, "interface-proxy-properties-changed",
                    G_CALLBACK (on_interface_proxy_properties_changed), self);

  /* In case hci0 is already exported by this point; also re-run from
   * on_objects_changed() for the case where it is not yet. */
  update_adapter_path (self);

  return self;
}
