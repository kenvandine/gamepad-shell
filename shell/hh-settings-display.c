/*
 * Ubuntu Handheld Shell - Settings: Display page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings-display.h"
#include "hh-settings-display-private.h"

#include <errno.h>
#include <gio/gio.h>
#include <glib/gstdio.h>
#include <string.h>

typedef struct
{
  GtkWidget *box;

  HhIpc     *ipc;  /* unowned; outlives us, see header */

  GtkWidget *option_list;
  GtkWidget *status_label;
  GtkWidget *hint_label;
  GtkWidget *apply_button;

  GPtrArray *option_rows;   /* of GtkWidget*, unowned */
  char      *current_layout;    /* what the compositor is actually running, from display-current */
  char      *selected_layout;   /* what the user has picked in this page visit, may differ - see
                                  * update_apply_button() */
} HhSettingsDisplay;

/* Layout names are the technical keys from the compositor's own config
 * file (data/ubuntu-handheld-compositor.display); this is purely cosmetic
 * so the picker does not just show raw YAML keys. Anything not listed here
 * still shows up, titlecased, so a layout added later without a matching
 * entry here degrades instead of disappearing. */
static const struct
{
  const char *name;
  const char *label;
  const char *description;
} known_layouts[] = {
  { "default",     "Recommended", "Native resolution, 150% scale" },
  { "compact",     "Compact",     "Native resolution, 100% scale" },
  { "performance", "Performance", "1280\xC3\x97""800, 100% scale" },
};

const char *
layout_label (const char *name)
{
  for (guint i = 0; i < G_N_ELEMENTS (known_layouts); i++)
    if (g_strcmp0 (known_layouts[i].name, name) == 0)
      return known_layouts[i].label;
  return name;
}

const char *
layout_description (const char *name)
{
  for (guint i = 0; i < G_N_ELEMENTS (known_layouts); i++)
    if (g_strcmp0 (known_layouts[i].name, name) == 0)
      return known_layouts[i].description;
  return NULL;
}

/* NULL-terminated list of known_layouts[]'s "name" fields, for tests that
 * check this table stays in sync with data/ubuntu-handheld-compositor.display
 * without needing the anonymous struct type itself in a header. */
const char *const *
known_layout_names (void)
{
  static const char *names[G_N_ELEMENTS (known_layouts) + 1];

  for (guint i = 0; i < G_N_ELEMENTS (known_layouts); i++)
    names[i] = known_layouts[i].name;
  names[G_N_ELEMENTS (known_layouts)] = NULL;

  return names;
}

void
persist_choice (const char *name)
{
  g_autofree char *dir = g_build_filename (g_get_user_state_dir (), "ubuntu-handheld-shell", NULL);
  g_autofree char *path = g_build_filename (dir, "display-layout", NULL);
  g_autoptr (GError) error = NULL;

  if (g_mkdir_with_parents (dir, 0700) != 0)
    {
      g_warning ("cannot create %s: %s", dir, g_strerror (errno));
      return;
    }

  if (!g_file_set_contents (path, name, -1, &error))
    g_warning ("cannot persist display layout to %s: %s", path, error->message);
}

/* Marks the row for self->selected_layout - the user's choice, once they
 * have clicked something - falling back to current_layout (what the
 * compositor actually reports running) before that. Deliberately not just
 * current_layout once a click has happened: a picker that snapped back to
 * showing the *running* layout after every click would never look like it
 * registered the click at all. */
static void
update_selection_marker (HhSettingsDisplay *self)
{
  const char *target = self->selected_layout != NULL ? self->selected_layout : self->current_layout;

  for (guint i = 0; i < self->option_rows->len; i++)
    {
      GtkWidget *row = g_ptr_array_index (self->option_rows, i);
      const char *name = g_object_get_data (G_OBJECT (row), "hh-settings-display-name");
      gboolean is_selected = g_strcmp0 (name, target) == 0;

      if (is_selected)
        gtk_widget_add_css_class (row, "current");
      else
        gtk_widget_remove_css_class (row, "current");
    }
}

/* Shown only once the selection actually differs from what is running -
 * selecting the layout already active has nothing to apply. */
static void
update_apply_button (HhSettingsDisplay *self)
{
  gboolean changed = self->selected_layout != NULL &&
                     g_strcmp0 (self->selected_layout, self->current_layout) != 0;

  gtk_widget_set_visible (self->apply_button, changed);
}

static void
on_option_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsDisplay *self = user_data;
  const char *name = g_object_get_data (G_OBJECT (button), "hh-settings-display-name");
  g_autofree char *command = g_strdup_printf ("display-select %s", name);

  hh_ipc_send (self->ipc, command);
  persist_choice (name);

  g_free (self->selected_layout);
  self->selected_layout = g_strdup (name);
  update_selection_marker (self);
  update_apply_button (self);
}

/* Restarting is the only way any of this actually takes effect (see the
 * file-level comment on hh_settings_display_new() and PLAN.md SS4.10 -
 * select_layout() does not reconfigure a running Mir server), and it has
 * to be a full reboot specifically, not just telling the compositor to
 * quit and letting GDM's autologin bring up a fresh session - confirmed
 * live on real hardware that autologin does not retrigger on its own when
 * the session dies mid-uptime (only at gdm.service's own fresh start), so
 * that path stranded the device at a password prompt with no keyboard to
 * answer it. A real reboot is what Settings > Power > Restart already
 * does, already proven reliable, just without making the user go find it.
 * No confirmation dialog: the button already only appears after a
 * deliberate pick, and every running app is about to go away exactly like
 * it would from Settings > Power anyway. */
static void
on_apply_clicked (GtkButton *button, gpointer user_data)
{
  g_autoptr (GDBusConnection) bus = g_bus_get_sync (G_BUS_TYPE_SYSTEM, NULL, NULL);

  if (bus != NULL)
    {
      g_dbus_connection_call (bus, "org.freedesktop.login1", "/org/freedesktop/login1",
                              "org.freedesktop.login1.Manager", "Reboot",
                              g_variant_new ("(b)", TRUE), NULL, G_DBUS_CALL_FLAGS_NONE,
                              -1, NULL, NULL, NULL);
    }
  else
    {
      g_spawn_command_line_async ("systemctl reboot", NULL);
    }
}

static void
rebuild_options (HhSettingsDisplay *self, GStrv names)
{
  GtkWidget *child;

  while ((child = gtk_widget_get_first_child (self->option_list)) != NULL)
    gtk_box_remove (GTK_BOX (self->option_list), child);

  g_ptr_array_set_size (self->option_rows, 0);

  for (guint i = 0; names[i] != NULL; i++)
    {
      GtkWidget *button;
      GtkWidget *row;
      GtkWidget *labels;
      GtkWidget *label;
      const char *description;

      if (*names[i] == '\0')
        continue;

      button = gtk_button_new ();
      row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 14);
      labels = gtk_box_new (GTK_ORIENTATION_VERTICAL, 2);

      label = gtk_label_new (layout_label (names[i]));
      gtk_widget_add_css_class (label, "settings-option-title");
      gtk_widget_set_halign (label, GTK_ALIGN_START);
      gtk_box_append (GTK_BOX (labels), label);

      description = layout_description (names[i]);
      if (description != NULL)
        {
          GtkWidget *desc_label = gtk_label_new (description);

          gtk_widget_add_css_class (desc_label, "settings-option-description");
          gtk_widget_set_halign (desc_label, GTK_ALIGN_START);
          gtk_box_append (GTK_BOX (labels), desc_label);
        }

      gtk_widget_set_hexpand (labels, TRUE);
      gtk_box_append (GTK_BOX (row), labels);
      gtk_box_append (GTK_BOX (row), gtk_image_new_from_icon_name ("object-select-symbolic"));

      gtk_button_set_child (GTK_BUTTON (button), row);
      gtk_widget_add_css_class (button, "settings-option-row");

      g_object_set_data_full (G_OBJECT (button), "hh-settings-display-name",
                              g_strdup (names[i]), g_free);
      g_signal_connect (button, "clicked", G_CALLBACK (on_option_clicked), self);

      g_ptr_array_add (self->option_rows, button);
      gtk_box_append (GTK_BOX (self->option_list), button);
    }

  gtk_widget_set_visible (self->status_label, self->option_rows->len == 0);
  gtk_widget_set_visible (self->hint_label, self->option_rows->len > 0);
  update_selection_marker (self);
  update_apply_button (self);
}

static void
on_ipc_command (HhIpc *ipc, const char *command, gpointer user_data)
{
  HhSettingsDisplay *self = user_data;

  if (g_str_has_prefix (command, "display-layouts "))
    {
      g_auto (GStrv) names = g_strsplit (command + strlen ("display-layouts "), ",", -1);

      rebuild_options (self, names);
    }
  else if (g_str_has_prefix (command, "display-current "))
    {
      g_free (self->current_layout);
      self->current_layout = g_strdup (command + strlen ("display-current "));
      update_selection_marker (self);
      update_apply_button (self);
    }
}

/* Re-query every time the page is shown: cheap, and it means a query sent
 * before the control socket connected (nothing to lose there - hh_ipc_send()
 * silently drops it) still gets answered the first time anyone actually
 * looks at this page. */
static void
on_page_mapped (GtkWidget *widget, gpointer user_data)
{
  HhSettingsDisplay *self = user_data;

  hh_ipc_send (self->ipc, "display-list");
}

static void
free_display (gpointer data)
{
  HhSettingsDisplay *self = data;

  g_signal_handlers_disconnect_by_data (self->ipc, self);
  g_ptr_array_unref (self->option_rows);
  g_free (self->current_layout);
  g_free (self->selected_layout);
  g_free (self);
}

GtkWidget *
hh_settings_display_new (HhIpc *ipc)
{
  HhSettingsDisplay *self = g_new0 (HhSettingsDisplay, 1);

  self->ipc = ipc;
  self->option_rows = g_ptr_array_new ();

  self->box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 12);
  gtk_widget_add_css_class (self->box, "display-page");

  self->status_label = gtk_label_new ("Waiting for the compositor…");
  gtk_widget_add_css_class (self->status_label, "settings-status-label");
  gtk_box_append (GTK_BOX (self->box), self->status_label);

  /* There is no live per-output resolution/scale API this shell can reach
   * (see PLAN.md SS4.6/SS4.10) - a layout picked here only takes effect
   * after a reboot. Said up front rather than left for someone to discover
   * by picking "Compact" and wondering why nothing changed - the Apply
   * Settings button below (see on_apply_clicked()) does that reboot for
   * you, so there is no need to separately go find Settings > Power. */
  self->hint_label = gtk_label_new (
    "Changes apply after a restart. \xE2\x80\x9C" "Apply Settings" "\xE2\x80\x9D"
    " below reboots for you.");
  gtk_widget_add_css_class (self->hint_label, "settings-option-description");
  gtk_widget_set_visible (self->hint_label, FALSE);
  gtk_box_append (GTK_BOX (self->box), self->hint_label);

  self->option_list = gtk_box_new (GTK_ORIENTATION_VERTICAL, 10);
  gtk_box_append (GTK_BOX (self->box), self->option_list);

  /* Hidden until the selection actually differs from what is running - see
   * update_apply_button(). */
  self->apply_button = gtk_button_new_with_label ("Apply Settings");
  gtk_widget_add_css_class (self->apply_button, "settings-apply-button");
  gtk_widget_set_tooltip_text (self->apply_button,
                               "Reboots now so the new display setting takes effect");
  gtk_widget_set_visible (self->apply_button, FALSE);
  g_signal_connect (self->apply_button, "clicked", G_CALLBACK (on_apply_clicked), self);
  gtk_box_append (GTK_BOX (self->box), self->apply_button);

  g_signal_connect (ipc, "command", G_CALLBACK (on_ipc_command), self);
  g_signal_connect (self->box, "map", G_CALLBACK (on_page_mapped), self);

  g_object_set_data_full (G_OBJECT (self->box), "hh-settings-display", self, free_display);

  return self->box;
}
