/*
 * Ubuntu Handheld Shell - single-widget harness for visual regression tests
 *
 * Builds exactly one Settings sub-page (or the OSK) via its real
 * constructor, loads the shell's real style.css the same way main.c's
 * load_style() does, and presents it in a plain top-level window. Meant
 * to run as a client of the nested compositor started by
 * tests/visual/capture.py (see run-nested.sh) - HandheldWindowManager
 * forces every app window fullscreen, so this fills the captured frame
 * exactly like a real app would, with no cropping logic needed on the
 * capture side.
 *
 * Not the shell binary itself, so the compositor does not grant it
 * layer-shell/foreign-toplevel/etc (those are gated to
 * $UBUNTU_HANDHELD_SHELL_BINARY only) - a plain xdg_toplevel is exactly
 * what is wanted here anyway.
 *
 * Usage: hh-visual-harness --page=about|network|display|bluetooth|time|osk
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-bluetooth-manager.h"
#include "hh-ipc.h"
#include "hh-osk.h"
#include "hh-settings-about.h"
#include "hh-settings-bluetooth.h"
#include "hh-settings-display.h"
#include "hh-settings-network.h"
#include "hh-settings-time.h"

#include <adwaita.h>
#include <gtk/gtk.h>
#include <stdio.h>
#include <string.h>

static void
load_style (void)
{
  g_autoptr (GtkCssProvider) provider = gtk_css_provider_new ();

  gtk_css_provider_load_from_resource (provider, "/com/ubuntu/HandheldShell/style.css");
  gtk_style_context_add_provider_for_display (gdk_display_get_default (),
                                              GTK_STYLE_PROVIDER (provider),
                                              GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/* HhIpc/HhBluetoothManager are only needed for a couple of pages; kept
 * alive for the process lifetime via these statics rather than threading
 * ownership back out of build_page(), which has nothing else to do with
 * them - this process never does anything but sit on screen. */
static HhIpc *ipc;
static HhBluetoothManager *bluetooth;

static GtkWidget *
build_page (const char *page)
{
  if (g_strcmp0 (page, "about") == 0)
    return hh_settings_about_new ();

  if (g_strcmp0 (page, "network") == 0)
    return hh_settings_network_new ();

  if (g_strcmp0 (page, "display") == 0)
    {
      ipc = hh_ipc_new ();
      return hh_settings_display_new (ipc);
    }

  if (g_strcmp0 (page, "bluetooth") == 0)
    {
      bluetooth = hh_bluetooth_manager_new ();
      return hh_settings_bluetooth_new (bluetooth);
    }

  if (g_strcmp0 (page, "time") == 0)
    return hh_settings_time_new ();

  if (g_strcmp0 (page, "osk") == 0)
    return hh_osk_new (NULL);

  return NULL;
}

int
main (int argc, char *argv[])
{
  const char *page = NULL;
  GtkWidget *content;
  GtkWidget *window;
  GMainLoop *loop;

  for (int i = 1; i < argc; i++)
    if (g_str_has_prefix (argv[i], "--page="))
      page = argv[i] + strlen ("--page=");

  if (page == NULL)
    {
      fprintf (stderr, "usage: %s --page=about|network|display|bluetooth|time|osk\n", argv[0]);
      return 2;
    }

  adw_init ();
  adw_style_manager_set_color_scheme (adw_style_manager_get_default (), ADW_COLOR_SCHEME_FORCE_DARK);
  load_style ();

  content = build_page (page);
  if (content == NULL)
    {
      fprintf (stderr, "unknown page '%s'\n", page);
      return 2;
    }

  /* hh-settings-display.c requests "display-list" on its content box's
   * "map" signal, and hh_ipc_send() silently drops anything sent before
   * the control socket connects (see hh-settings-display.c's comment on
   * on_page_mapped()) - fine in real use, where the connection has
   * already had plenty of time by the time a user navigates to this
   * page, but this harness maps the window right away, so wait for the
   * connection first to avoid a race that would otherwise capture a
   * permanent "Waiting for the compositor..." placeholder. */
  if (ipc != NULL)
    {
      gint64 deadline = g_get_monotonic_time () + 3 * G_TIME_SPAN_SECOND;
      while (!hh_ipc_is_connected (ipc) && g_get_monotonic_time () < deadline)
        g_main_context_iteration (NULL, TRUE);
    }

  window = gtk_window_new ();
  gtk_window_set_title (GTK_WINDOW (window), "Preview");
  gtk_window_set_default_size (GTK_WINDOW (window), 1920, 1200);
  gtk_window_set_child (GTK_WINDOW (window), content);
  gtk_window_present (GTK_WINDOW (window));

  loop = g_main_loop_new (NULL, FALSE);
  g_main_loop_run (loop);

  return 0;
}
