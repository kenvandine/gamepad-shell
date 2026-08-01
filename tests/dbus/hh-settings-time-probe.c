/*
 * Ubuntu Handheld Shell - test probe for hh-settings-time.c against a mock
 * org.freedesktop.timedate1
 *
 * Prints the built widget's state as key=value lines. With "click-ntp" as
 * the sole argument, also emits the NTP button's "clicked" signal (driving
 * the real on_ntp_clicked() -> SetNTP D-Bus call) before exiting, pumping
 * the main context briefly so the call is actually flushed to the mock
 * before the process ends - see test_hh_settings_time_dbus.py, which reads
 * the mock's own call log rather than anything this probe prints for that
 * part.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings-time.h"

#include <gtk/gtk.h>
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
  GtkWidget *root, *status_label, *scroller, *viewport, *content;
  GtkWidget *current_label, *ntp_button, *manual_box, *change_tz_button;

  if (!gtk_init_check ())
    {
      fprintf (stderr, "gtk_init_check failed - no display available for this probe\n");
      return 2;
    }

  root = hh_settings_time_new ();
  g_object_ref_sink (root);

  status_label = gtk_widget_get_first_child (root);
  scroller = gtk_widget_get_next_sibling (status_label);
  /* GtkScrolledWindow auto-wraps a non-scrollable child in a GtkViewport;
   * the box built by hh_settings_time_new() is one level deeper. */
  viewport = gtk_scrolled_window_get_child (GTK_SCROLLED_WINDOW (scroller));
  content = gtk_widget_get_first_child (viewport);
  current_label = gtk_widget_get_first_child (content);
  ntp_button = gtk_widget_get_next_sibling (current_label);
  manual_box = gtk_widget_get_next_sibling (ntp_button);
  change_tz_button = gtk_widget_get_next_sibling (manual_box);

  if (argc > 1 && g_strcmp0 (argv[1], "click-ntp") == 0)
    {
      g_signal_emit_by_name (ntp_button, "clicked");
      pump_for_a_moment ();
    }

  print_bool ("status_visible", gtk_widget_get_visible (status_label));
  printf ("status_text=%s\n", gtk_label_get_text (GTK_LABEL (status_label)));
  printf ("current_text=%s\n", gtk_label_get_text (GTK_LABEL (current_label)));
  printf ("ntp_button_label=%s\n", gtk_button_get_label (GTK_BUTTON (ntp_button)));
  print_bool ("ntp_button_current", gtk_widget_has_css_class (ntp_button, "current"));
  print_bool ("manual_box_visible", gtk_widget_get_visible (manual_box));
  print_bool ("ntp_button_sensitive", gtk_widget_get_sensitive (ntp_button));
  print_bool ("change_tz_sensitive", gtk_widget_get_sensitive (change_tz_button));

  g_object_unref (root);

  return 0;
}
