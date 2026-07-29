/*
 * Ubuntu Handheld Shell - compositor control channel
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-ipc.h"

#include <gio/gio.h>
#include <gio/gunixsocketaddress.h>

#define RECONNECT_INTERVAL_MS 1000
#define RECONNECT_ATTEMPTS    15

struct _HhIpc
{
  GObject parent_instance;

  GSocketConnection *connection;
  GDataInputStream  *input;
  GCancellable      *cancellable;

  char  *path;
  guint  retry_source;
  guint  attempts;
};

G_DEFINE_FINAL_TYPE (HhIpc, hh_ipc, G_TYPE_OBJECT)

enum
{
  SIGNAL_COMMAND,
  N_SIGNALS
};

static guint signals[N_SIGNALS];

static void connect_to_compositor (HhIpc *self);
static void read_next_line (HhIpc *self);

/* The compositor exports this; the fallback keeps `ubuntu-handheld-shell`
 * runnable by hand against a known display for debugging. */
static char *
control_socket_path (void)
{
  const char *from_env = g_getenv ("UBUNTU_HANDHELD_SOCKET");
  const char *display;

  if (from_env != NULL && *from_env != '\0')
    return g_strdup (from_env);

  display = g_getenv ("WAYLAND_DISPLAY");
  if (display == NULL)
    return NULL;

  return g_strdup_printf ("%s/ubuntu-handheld-shell-%s.sock",
                          g_get_user_runtime_dir (), display);
}

static void
drop_connection (HhIpc *self)
{
  g_clear_object (&self->input);
  g_clear_object (&self->connection);
}

static gboolean
retry_connect (gpointer user_data)
{
  HhIpc *self = user_data;

  self->retry_source = 0;
  connect_to_compositor (self);

  return G_SOURCE_REMOVE;
}

static void
schedule_retry (HhIpc *self)
{
  if (self->retry_source != 0)
    return;

  if (++self->attempts > RECONNECT_ATTEMPTS)
    {
      g_warning ("giving up on the compositor control socket (%s); "
                 "keyboard shortcuts will not reach the shell",
                 self->path);
      return;
    }

  self->retry_source = g_timeout_add (RECONNECT_INTERVAL_MS, retry_connect, self);
}

static void
on_line_read (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhIpc *self = user_data;
  g_autoptr (GError) error = NULL;
  g_autofree char *line = NULL;
  gsize length = 0;

  line = g_data_input_stream_read_line_finish_utf8 (G_DATA_INPUT_STREAM (source),
                                                    result, &length, &error);

  if (g_error_matches (error, G_IO_ERROR, G_IO_ERROR_CANCELLED))
    return;

  if (line == NULL)
    {
      if (error != NULL)
        g_debug ("control socket read failed: %s", error->message);
      else
        g_debug ("compositor closed the control socket");

      drop_connection (self);
      schedule_retry (self);
      return;
    }

  if (*line != '\0')
    g_signal_emit (self, signals[SIGNAL_COMMAND], 0, line);

  read_next_line (self);
}

static void
read_next_line (HhIpc *self)
{
  if (self->input == NULL)
    return;

  g_data_input_stream_read_line_async (self->input, G_PRIORITY_DEFAULT,
                                       self->cancellable, on_line_read, self);
}

static void
on_connected (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhIpc *self = user_data;
  g_autoptr (GError) error = NULL;

  self->connection = g_socket_client_connect_finish (G_SOCKET_CLIENT (source), result, &error);

  if (self->connection == NULL)
    {
      if (g_error_matches (error, G_IO_ERROR, G_IO_ERROR_CANCELLED))
        return;

      g_debug ("cannot reach %s: %s", self->path, error->message);
      schedule_retry (self);
      return;
    }

  self->attempts = 0;
  self->input = g_data_input_stream_new (
    g_io_stream_get_input_stream (G_IO_STREAM (self->connection)));
  g_data_input_stream_set_newline_type (self->input, G_DATA_STREAM_NEWLINE_TYPE_LF);

  g_message ("connected to compositor at %s", self->path);
  read_next_line (self);
}

static void
connect_to_compositor (HhIpc *self)
{
  g_autoptr (GSocketClient) client = NULL;
  g_autoptr (GSocketAddress) address = NULL;

  if (self->path == NULL)
    return;

  client = g_socket_client_new ();
  address = g_unix_socket_address_new (self->path);

  g_socket_client_connect_async (client, G_SOCKET_CONNECTABLE (address),
                                 self->cancellable, on_connected, self);
}

void
hh_ipc_send (HhIpc *self, const char *command)
{
  g_autoptr (GError) error = NULL;
  g_autofree char *line = NULL;
  GOutputStream *output;

  g_return_if_fail (HH_IS_IPC (self));
  g_return_if_fail (command != NULL);

  if (self->connection == NULL)
    {
      g_debug ("dropping '%s': not connected to the compositor", command);
      return;
    }

  output = g_io_stream_get_output_stream (G_IO_STREAM (self->connection));
  line = g_strconcat (command, "\n", NULL);

  if (!g_output_stream_write_all (output, line, strlen (line), NULL, NULL, &error))
    {
      g_debug ("cannot send '%s': %s", command, error->message);
      drop_connection (self);
      schedule_retry (self);
    }
}

gboolean
hh_ipc_is_connected (HhIpc *self)
{
  g_return_val_if_fail (HH_IS_IPC (self), FALSE);
  return self->connection != NULL;
}

static void
hh_ipc_dispose (GObject *object)
{
  HhIpc *self = HH_IPC (object);

  g_cancellable_cancel (self->cancellable);
  g_clear_handle_id (&self->retry_source, g_source_remove);
  drop_connection (self);
  g_clear_object (&self->cancellable);
  g_clear_pointer (&self->path, g_free);

  G_OBJECT_CLASS (hh_ipc_parent_class)->dispose (object);
}

static void
hh_ipc_class_init (HhIpcClass *klass)
{
  G_OBJECT_CLASS (klass)->dispose = hh_ipc_dispose;

  signals[SIGNAL_COMMAND] =
    g_signal_new ("command", HH_TYPE_IPC, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 1, G_TYPE_STRING);
}

static void
hh_ipc_init (HhIpc *self)
{
  self->cancellable = g_cancellable_new ();
}

HhIpc *
hh_ipc_new (void)
{
  HhIpc *self = g_object_new (HH_TYPE_IPC, NULL);

  self->path = control_socket_path ();

  if (self->path == NULL)
    g_warning ("no WAYLAND_DISPLAY, cannot find the compositor control socket");
  else
    connect_to_compositor (self);

  return self;
}
