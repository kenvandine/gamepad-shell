/*
 * Ubuntu Handheld Shell - protocol tests for the shell-side control channel
 *
 * Drives the real hh-ipc.c against a scripted fake compositor over an
 * actual Unix socket, using the UBUNTU_HANDHELD_SOCKET override that
 * control_socket_path() already supports for exactly this kind of
 * standalone testing.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-ipc.h"

#include <gio/gio.h>
#include <gio/gunixsocketaddress.h>
#include <glib/gstdio.h>
#include <string.h>

typedef struct
{
  char            *dir;
  char            *socket_path;
  GSocketListener *listener;
  GSocketConnection *server_conn;
  gboolean         accepted;

  HhIpc           *ipc;
  char            *last_command;
  gboolean         command_received;
} Fixture;

static gboolean
tick (gpointer user_data)
{
  return G_SOURCE_CONTINUE;
}

/* Iterates the default main context until @predicate is true or @timeout_ms
 * elapses. A cheap periodic tick keeps the wait from blocking indefinitely
 * on g_main_context_iteration() when nothing else is scheduled. */
static gboolean
wait_until (gboolean (*predicate) (gpointer), gpointer data, guint timeout_ms)
{
  guint tick_id = g_timeout_add (20, tick, NULL);
  gint64 deadline = g_get_monotonic_time () + (gint64) timeout_ms * 1000;
  gboolean ok = FALSE;

  while (TRUE)
    {
      if (predicate (data))
        {
          ok = TRUE;
          break;
        }
      if (g_get_monotonic_time () > deadline)
        break;
      g_main_context_iteration (NULL, TRUE);
    }

  g_source_remove (tick_id);
  return ok;
}

static void
on_incoming (GObject *source, GAsyncResult *result, gpointer user_data)
{
  Fixture *fixture = user_data;
  g_autoptr (GError) error = NULL;

  fixture->server_conn = g_socket_listener_accept_finish (G_SOCKET_LISTENER (source),
                                                          result, NULL, &error);
  fixture->accepted = TRUE;
}

static void
on_command (HhIpc *ipc, const char *command, gpointer user_data)
{
  Fixture *fixture = user_data;

  g_free (fixture->last_command);
  fixture->last_command = g_strdup (command);
  fixture->command_received = TRUE;
}

static gboolean
both_connected (gpointer user_data)
{
  Fixture *fixture = user_data;
  return fixture->accepted && hh_ipc_is_connected (fixture->ipc);
}

static gboolean
command_was_received (gpointer user_data)
{
  Fixture *fixture = user_data;
  return fixture->command_received;
}

static void
fixture_setup (Fixture *fixture)
{
  g_autoptr (GError) error = NULL;
  g_autoptr (GSocketAddress) address = NULL;

  memset (fixture, 0, sizeof (Fixture));

  fixture->dir = g_dir_make_tmp ("hh-ipc-test-XXXXXX", &error);
  g_assert_no_error (error);

  fixture->socket_path = g_build_filename (fixture->dir, "control.sock", NULL);
  g_setenv ("UBUNTU_HANDHELD_SOCKET", fixture->socket_path, TRUE);

  fixture->listener = g_socket_listener_new ();
  address = g_unix_socket_address_new (fixture->socket_path);
  g_socket_listener_add_address (fixture->listener, address, G_SOCKET_TYPE_STREAM,
                                 G_SOCKET_PROTOCOL_DEFAULT, NULL, NULL, &error);
  g_assert_no_error (error);

  g_socket_listener_accept_async (fixture->listener, NULL, on_incoming, fixture);

  fixture->ipc = hh_ipc_new ();
  g_signal_connect (fixture->ipc, "command", G_CALLBACK (on_command), fixture);

  g_assert_true (wait_until (both_connected, fixture, 2000));
}

static void
fixture_teardown (Fixture *fixture)
{
  g_unsetenv ("UBUNTU_HANDHELD_SOCKET");

  g_clear_object (&fixture->ipc);
  g_clear_object (&fixture->server_conn);
  g_clear_object (&fixture->listener);

  g_free (fixture->last_command);
  g_remove (fixture->socket_path);
  g_free (fixture->socket_path);
  g_rmdir (fixture->dir);
  g_free (fixture->dir);
}

static void
test_connects_and_dispatches_command (void)
{
  Fixture fixture;
  g_autoptr (GError) error = NULL;
  const char *line = "home-toggle\n";

  fixture_setup (&fixture);

  g_output_stream_write_all (g_io_stream_get_output_stream (G_IO_STREAM (fixture.server_conn)),
                             line, strlen (line), NULL, NULL, &error);
  g_assert_no_error (error);

  g_assert_true (wait_until (command_was_received, &fixture, 2000));
  g_assert_cmpstr (fixture.last_command, ==, "home-toggle");

  fixture_teardown (&fixture);
}

static void
test_send_frames_with_trailing_newline (void)
{
  Fixture fixture;
  g_autoptr (GDataInputStream) input = NULL;
  g_autoptr (GError) error = NULL;
  g_autofree char *received = NULL;
  gsize length = 0;

  fixture_setup (&fixture);

  input = g_data_input_stream_new (
    g_io_stream_get_input_stream (G_IO_STREAM (fixture.server_conn)));
  g_data_input_stream_set_newline_type (input, G_DATA_STREAM_NEWLINE_TYPE_LF);

  hh_ipc_send (fixture.ipc, "close-active");

  received = g_data_input_stream_read_line_utf8 (input, &length, NULL, &error);
  g_assert_no_error (error);
  g_assert_cmpstr (received, ==, "close-active");

  fixture_teardown (&fixture);
}

static void
test_send_multiple_commands_are_line_delimited (void)
{
  Fixture fixture;
  g_autoptr (GDataInputStream) input = NULL;
  g_autoptr (GError) error = NULL;

  fixture_setup (&fixture);

  input = g_data_input_stream_new (
    g_io_stream_get_input_stream (G_IO_STREAM (fixture.server_conn)));
  g_data_input_stream_set_newline_type (input, G_DATA_STREAM_NEWLINE_TYPE_LF);

  hh_ipc_send (fixture.ipc, "ping");
  hh_ipc_send (fixture.ipc, "display-select default");

  for (int i = 0; i < 2; i++)
    {
      g_autofree char *received = g_data_input_stream_read_line_utf8 (input, NULL, NULL, &error);
      g_assert_no_error (error);
      g_assert_cmpstr (received, ==, i == 0 ? "ping" : "display-select default");
    }

  fixture_teardown (&fixture);
}

static gboolean
disconnected (gpointer user_data)
{
  Fixture *fixture = user_data;
  return !hh_ipc_is_connected (fixture->ipc);
}

static void
test_compositor_closing_marks_disconnected (void)
{
  Fixture fixture;
  g_autoptr (GError) error = NULL;

  fixture_setup (&fixture);

  g_assert_true (hh_ipc_is_connected (fixture.ipc));

  g_io_stream_close (G_IO_STREAM (fixture.server_conn), NULL, &error);
  g_assert_no_error (error);

  g_assert_true (wait_until (disconnected, &fixture, 2000));

  fixture_teardown (&fixture);
}

static void
test_send_without_connection_is_a_silent_no_op (void)
{
  g_autoptr (HhIpc) ipc = NULL;

  g_unsetenv ("UBUNTU_HANDHELD_SOCKET");
  g_unsetenv ("WAYLAND_DISPLAY");

  g_test_expect_message (G_LOG_DOMAIN, G_LOG_LEVEL_WARNING, "*no WAYLAND_DISPLAY*");
  ipc = hh_ipc_new ();
  g_test_assert_expected_messages ();

  g_assert_false (hh_ipc_is_connected (ipc));
  hh_ipc_send (ipc, "close-active"); /* must not crash */
}

int
main (int argc, char *argv[])
{
  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/hh-ipc/connects-and-dispatches-command",
                   test_connects_and_dispatches_command);
  g_test_add_func ("/hh-ipc/send-frames-with-trailing-newline",
                   test_send_frames_with_trailing_newline);
  g_test_add_func ("/hh-ipc/send-multiple-commands-are-line-delimited",
                   test_send_multiple_commands_are_line_delimited);
  g_test_add_func ("/hh-ipc/compositor-closing-marks-disconnected",
                   test_compositor_closing_marks_disconnected);
  g_test_add_func ("/hh-ipc/send-without-connection-is-a-silent-no-op",
                   test_send_without_connection_is_a_silent_no_op);

  return g_test_run ();
}
