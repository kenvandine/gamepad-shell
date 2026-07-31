/*
 * Ubuntu Handheld Shell - Settings: Time page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings-time.h"

#include "hh-osk.h"

#include <gio/gio.h>
#include <stdio.h>

typedef struct
{
  GtkWidget  *root;
  GDBusProxy *timedate;  /* owned; NULL if timedated is not on the bus */
  HhOsk      *osk;       /* owned, embedded, hidden until a field is edited */

  GtkWidget *status_label;

  GtkWidget *current_label;
  GtkWidget *ntp_button;

  GtkWidget *change_tz_button;
  GtkWidget *tz_section;  /* heading/hint/list, hidden until change_tz_button is used */
  GtkWidget *tz_list;

  GtkWidget *manual_box;
  GtkWidget *date_entry;
  GtkWidget *time_entry;
} HhSettingsTime;

static void request_timezones (HhSettingsTime *self);

static char *
current_timezone (HhSettingsTime *self)
{
  g_autoptr (GVariant) value = NULL;

  if (self->timedate == NULL)
    return NULL;

  value = g_dbus_proxy_get_cached_property (self->timedate, "Timezone");
  return value != NULL ? g_variant_dup_string (value, NULL) : NULL;
}

static gboolean
ntp_enabled (HhSettingsTime *self)
{
  g_autoptr (GVariant) value = NULL;

  if (self->timedate == NULL)
    return FALSE;

  value = g_dbus_proxy_get_cached_property (self->timedate, "NTP");
  return value != NULL && g_variant_get_boolean (value);
}

static gboolean
ntp_synchronized (HhSettingsTime *self)
{
  g_autoptr (GVariant) value = NULL;

  if (self->timedate == NULL)
    return FALSE;

  value = g_dbus_proxy_get_cached_property (self->timedate, "NTPSynchronized");
  return value != NULL && g_variant_get_boolean (value);
}

/* Marks @tz as the current row/label without waiting for the round trip
 * through D-Bus and the resulting PropertiesChanged signal - see
 * mark_timezone_selected()'s caller for why. */
static void
mark_timezone_selected (HhSettingsTime *self, const char *tz)
{
  gboolean ntp = ntp_enabled (self);
  g_autofree char *current_text = NULL;

  current_text = g_strdup_printf ("%s \xE2\x80\x94 %s", tz != NULL ? tz : "Unknown timezone",
                                  ntp ? (ntp_synchronized (self) ? "synchronized" : "syncing\xE2\x80\xA6")
                                      : "network time off");
  gtk_label_set_text (GTK_LABEL (self->current_label), current_text);

  for (GtkWidget *row = gtk_widget_get_first_child (self->tz_list);
       row != NULL; row = gtk_widget_get_next_sibling (row))
    {
      const char *name = g_object_get_data (G_OBJECT (row), "hh-settings-tz-name");

      if (g_strcmp0 (name, tz) == 0)
        gtk_widget_add_css_class (row, "current");
      else
        gtk_widget_remove_css_class (row, "current");
    }
}

static void
refresh_state (HhSettingsTime *self)
{
  g_autofree char *tz = current_timezone (self);
  gboolean ntp = ntp_enabled (self);

  mark_timezone_selected (self, tz);

  gtk_button_set_label (GTK_BUTTON (self->ntp_button),
                        ntp ? "Network Time: On" : "Network Time: Off");
  if (ntp)
    gtk_widget_add_css_class (self->ntp_button, "current");
  else
    gtk_widget_remove_css_class (self->ntp_button, "current");

  gtk_widget_set_visible (self->manual_box, !ntp);
}

static void
on_call_finished (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhSettingsTime *self = user_data;
  g_autoptr (GError) error = NULL;
  g_autoptr (GVariant) reply = NULL;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), result, &error);

  if (reply == NULL)
    {
      g_warning ("timedate1 call failed: %s", error != NULL ? error->message : "unknown error");
      gtk_widget_set_visible (self->status_label, TRUE);
      gtk_label_set_text (GTK_LABEL (self->status_label),
                          error != NULL ? error->message : "that request failed");
    }
}

static void
on_properties_changed (GDBusProxy *proxy, GVariant *changed, GStrv invalidated, gpointer user_data)
{
  refresh_state (user_data);
}

/* --------------------------------------------------------------- timezones */

static void
on_tz_row_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsTime *self = user_data;
  const char *name = g_object_get_data (G_OBJECT (button), "hh-settings-tz-name");

  if (self->timedate == NULL || name == NULL)
    return;

  /* Applies immediately - there is no separate "Apply" step for the
   * timezone list, unlike the manual date/time fields below. Mark it
   * selected right away rather than waiting on the SetTimezone round trip
   * and the PropertiesChanged signal it triggers, so the click reads as
   * instant instead of leaving the previous timezone highlighted for a
   * beat. If the call ends up failing, on_call_finished()'s error message
   * still shows and refresh_state() will straighten out the highlight the
   * next time anything else changes it. */
  mark_timezone_selected (self, name);

  /* Picking one is "done" - collapse back to the summary rather than
   * leaving several hundred timezones on screen after the choice is
   * already made. */
  gtk_widget_set_visible (self->tz_section, FALSE);

  g_dbus_proxy_call (self->timedate, "SetTimezone", g_variant_new ("(sb)", name, TRUE),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL, on_call_finished, self);
}

static void
on_change_tz_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsTime *self = user_data;
  gboolean showing = !gtk_widget_get_visible (self->tz_section);

  gtk_widget_set_visible (self->tz_section, showing);

  /* Fetched fresh each time it's opened rather than once up front - the
   * list is long (~400 entries) and nobody needs it just to glance at the
   * current timezone, so there is no point paying for it, or displaying
   * it, until someone actually wants to change it. */
  if (showing)
    request_timezones (self);
}

static void
on_timezones_ready (GObject *source, GAsyncResult *result, gpointer user_data)
{
  HhSettingsTime *self = user_data;
  g_autoptr (GError) error = NULL;
  g_autoptr (GVariant) reply = NULL;
  g_auto (GStrv) zones = NULL;
  GtkWidget *child;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), result, &error);

  while ((child = gtk_widget_get_first_child (self->tz_list)) != NULL)
    gtk_box_remove (GTK_BOX (self->tz_list), child);

  if (reply == NULL)
    {
      GtkWidget *label = gtk_label_new ("Could not list timezones.");

      g_warning ("ListTimezones failed: %s", error != NULL ? error->message : "unknown error");
      gtk_widget_add_css_class (label, "settings-status-label");
      gtk_box_append (GTK_BOX (self->tz_list), label);
      return;
    }

  g_variant_get (reply, "(^as)", &zones);

  for (guint i = 0; zones[i] != NULL; i++)
    {
      GtkWidget *button = gtk_button_new_with_label (zones[i]);

      gtk_widget_add_css_class (button, "settings-option-row");
      gtk_widget_set_halign (button, GTK_ALIGN_FILL);
      g_object_set_data_full (G_OBJECT (button), "hh-settings-tz-name", g_strdup (zones[i]), g_free);
      g_signal_connect (button, "clicked", G_CALLBACK (on_tz_row_clicked), self);

      gtk_box_append (GTK_BOX (self->tz_list), button);
    }

  refresh_state (self);
}

static void
request_timezones (HhSettingsTime *self)
{
  if (self->timedate == NULL)
    return;

  g_dbus_proxy_call (self->timedate, "ListTimezones", NULL, G_DBUS_CALL_FLAGS_NONE, -1,
                     NULL, on_timezones_ready, self);
}

/* -------------------------------------------------------------------- NTP */

static void
on_ntp_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsTime *self = user_data;

  if (self->timedate == NULL)
    return;

  g_dbus_proxy_call (self->timedate, "SetNTP", g_variant_new ("(bb)", !ntp_enabled (self), TRUE),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL, on_call_finished, self);
}

/* ------------------------------------------------------------- manual time */

static void
on_manual_set_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsTime *self = user_data;
  const char *date_text = gtk_editable_get_text (GTK_EDITABLE (self->date_entry));
  const char *time_text = gtk_editable_get_text (GTK_EDITABLE (self->time_entry));
  int year, month, day, hour, minute, second = 0;
  g_autoptr (GDateTime) local = NULL;

  if (self->timedate == NULL)
    return;

  if (sscanf (date_text, "%d-%d-%d", &year, &month, &day) != 3 ||
      sscanf (time_text, "%d:%d:%d", &hour, &minute, &second) < 2)
    {
      gtk_widget_set_visible (self->status_label, TRUE);
      gtk_label_set_text (GTK_LABEL (self->status_label),
                          "Enter the date as YYYY-MM-DD and time as HH:MM.");
      return;
    }

  local = g_date_time_new_local (year, month, day, hour, minute, second);
  if (local == NULL)
    {
      gtk_widget_set_visible (self->status_label, TRUE);
      gtk_label_set_text (GTK_LABEL (self->status_label), "That date/time is not valid.");
      return;
    }

  g_dbus_proxy_call (self->timedate, "SetTime",
                     g_variant_new ("(xbb)", g_date_time_to_unix (local) * G_USEC_PER_SEC,
                                   FALSE, TRUE),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL, on_call_finished, self);
}

/* -------------------------------------------------------------------- OSK */

static void
on_osk_closed (HhOsk *osk, gpointer user_data)
{
  gtk_widget_set_visible (GTK_WIDGET (osk), FALSE);
}

/* ------------------------------------------------------------- lifecycle */

static void
free_time (gpointer data)
{
  HhSettingsTime *self = data;

  g_clear_object (&self->timedate);
  g_free (self);
}

/* ------------------------------------------------------------- building */

static GtkWidget *
build_manual_entry (const char *placeholder)
{
  GtkWidget *entry = gtk_entry_new ();

  gtk_entry_set_placeholder_text (GTK_ENTRY (entry), placeholder);
  gtk_widget_add_css_class (entry, "settings-entry");

  return entry;
}

GtkWidget *
hh_settings_time_new (void)
{
  HhSettingsTime *self = g_new0 (HhSettingsTime, 1);
  g_autoptr (GError) error = NULL;
  GtkWidget *scroller;
  GtkWidget *content;
  GtkWidget *manual_buttons;
  GtkWidget *set_button;

  self->root = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  gtk_widget_add_css_class (self->root, "time-page");

  /* Unlike UPower/NetworkManager (hh-status.c's proxies, always-running
   * services where DO_NOT_AUTO_START never mattered), systemd-timedated is
   * D-Bus-activated on demand and stops itself after a short idle timeout.
   * DO_NOT_AUTO_START blocks *any* call through the proxy from activating
   * it - not just at construction - so every call here would fail as soon
   * as it had been idle. Construction-only is exactly
   * DO_NOT_AUTO_START_AT_CONSTRUCTION's job. */
  self->timedate = g_dbus_proxy_new_for_bus_sync (
    G_BUS_TYPE_SYSTEM, G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START_AT_CONSTRUCTION, NULL,
    "org.freedesktop.timedate1", "/org/freedesktop/timedate1", "org.freedesktop.timedate1",
    NULL, &error);

  self->status_label = gtk_label_new ("");
  gtk_widget_add_css_class (self->status_label, "settings-status-label");
  gtk_widget_set_visible (self->status_label, self->timedate == NULL);
  if (self->timedate == NULL)
    gtk_label_set_text (GTK_LABEL (self->status_label),
                        error != NULL ? error->message : "timedated is not available.");
  gtk_box_append (GTK_BOX (self->root), self->status_label);

  content = gtk_box_new (GTK_ORIENTATION_VERTICAL, 20);

  self->current_label = gtk_label_new ("");
  gtk_widget_add_css_class (self->current_label, "settings-option-title");
  gtk_widget_set_halign (self->current_label, GTK_ALIGN_START);
  gtk_box_append (GTK_BOX (content), self->current_label);

  self->ntp_button = gtk_button_new_with_label ("Network Time");
  gtk_widget_add_css_class (self->ntp_button, "settings-option-row");
  g_signal_connect (self->ntp_button, "clicked", G_CALLBACK (on_ntp_clicked), self);
  gtk_box_append (GTK_BOX (content), self->ntp_button);

  self->manual_box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 8);
  self->date_entry = build_manual_entry ("Date, e.g. 2026-07-31");
  self->time_entry = build_manual_entry ("Time (24h), e.g. 14:30");
  gtk_box_append (GTK_BOX (self->manual_box), self->date_entry);
  gtk_box_append (GTK_BOX (self->manual_box), self->time_entry);

  manual_buttons = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 10);
  set_button = gtk_button_new_with_label ("Set");
  gtk_widget_add_css_class (set_button, "settings-option-row");
  g_signal_connect (set_button, "clicked", G_CALLBACK (on_manual_set_clicked), self);
  gtk_box_append (GTK_BOX (manual_buttons), set_button);
  gtk_box_append (GTK_BOX (self->manual_box), manual_buttons);

  gtk_box_append (GTK_BOX (content), self->manual_box);

  self->change_tz_button = gtk_button_new_with_label ("Change Timezone");
  gtk_widget_add_css_class (self->change_tz_button, "settings-option-row");
  g_signal_connect (self->change_tz_button, "clicked", G_CALLBACK (on_change_tz_clicked), self);
  gtk_box_append (GTK_BOX (content), self->change_tz_button);

  /* Collapsed by default: ~400 timezones is a lot to put on screen (and a
   * lot of d-pad travel) just to glance at the current one, which
   * current_label above already shows. */
  self->tz_section = gtk_box_new (GTK_ORIENTATION_VERTICAL, 10);
  gtk_widget_set_visible (self->tz_section, FALSE);

  {
    GtkWidget *tz_heading = gtk_label_new ("Choose a Timezone");
    GtkWidget *tz_hint = gtk_label_new ("Selecting a timezone applies it immediately.");

    gtk_widget_add_css_class (tz_heading, "settings-section-title");
    gtk_widget_set_halign (tz_heading, GTK_ALIGN_START);
    gtk_box_append (GTK_BOX (self->tz_section), tz_heading);

    gtk_widget_add_css_class (tz_hint, "settings-option-description");
    gtk_widget_set_halign (tz_hint, GTK_ALIGN_START);
    gtk_box_append (GTK_BOX (self->tz_section), tz_hint);
  }

  self->tz_list = gtk_box_new (GTK_ORIENTATION_VERTICAL, 6);
  gtk_box_append (GTK_BOX (self->tz_section), self->tz_list);

  gtk_box_append (GTK_BOX (content), self->tz_section);

  scroller = gtk_scrolled_window_new ();
  gtk_scrolled_window_set_policy (GTK_SCROLLED_WINDOW (scroller),
                                  GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
  gtk_scrolled_window_set_child (GTK_SCROLLED_WINDOW (scroller), content);
  gtk_widget_set_vexpand (scroller, TRUE);
  gtk_box_append (GTK_BOX (self->root), scroller);

  self->osk = HH_OSK (hh_osk_new (NULL));
  gtk_widget_set_visible (GTK_WIDGET (self->osk), FALSE);
  g_signal_connect (self->osk, "closed", G_CALLBACK (on_osk_closed), NULL);
  gtk_box_append (GTK_BOX (self->root), GTK_WIDGET (self->osk));

  if (self->timedate != NULL)
    {
      g_signal_connect (self->timedate, "g-properties-changed",
                        G_CALLBACK (on_properties_changed), self);
      refresh_state (self);
    }
  else
    {
      gtk_widget_set_sensitive (self->ntp_button, FALSE);
      gtk_widget_set_sensitive (set_button, FALSE);
      gtk_widget_set_sensitive (self->change_tz_button, FALSE);
    }

  g_object_set_data_full (G_OBJECT (self->root), "hh-settings-time", self, free_time);
  g_object_set_data (G_OBJECT (self->root), "hh-settings-osk", self->osk);

  return self->root;
}
