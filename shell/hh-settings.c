/*
 * Ubuntu Handheld Shell - integrated Settings page
 *
 * A sidebar of categories plus a content pane, laid out and navigated the
 * same way as the rest of the shell: focus is GTK focus, moved with
 * gtk_widget_child_focus() so the horizontal sidebar/content split gives
 * left/right for free, and the sidebar buttons are picked up by main.c's
 * existing focus-highlight mechanism (see the "settings-row" CSS class).
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings.h"

#include "hh-osk.h"
#include "hh-settings-about.h"
#include "hh-settings-bluetooth.h"
#include "hh-settings-display.h"
#include "hh-settings-network.h"
#include "hh-settings-time.h"

typedef struct
{
  const char *name;   /* GtkStack child name */
  const char *label;
  const char *icon;
} Category;

static const Category categories[] = {
  { "about",     "About",     "dialog-information-symbolic" },
  { "network",   "Network",   "network-wireless-symbolic" },
  { "bluetooth", "Bluetooth", "bluetooth-active-symbolic" },
  { "display",   "Display",   "video-display-symbolic" },
  { "time",      "Time",      "preferences-system-time-symbolic" },
};

struct _HhSettings
{
  GtkBox parent_instance;

  GtkWidget *sidebar;
  GtkWidget *content;
  GtkWidget *category_buttons[G_N_ELEMENTS (categories)];
};

G_DEFINE_FINAL_TYPE (HhSettings, hh_settings, GTK_TYPE_BOX)

enum
{
  SIGNAL_CLOSED,
  N_SIGNALS
};

static guint signals[N_SIGNALS];

static void
select_category (HhSettings *self, guint index)
{
  gtk_stack_set_visible_child_name (GTK_STACK (self->content), categories[index].name);
}

static void
on_category_clicked (GtkButton *button, gpointer user_data)
{
  HhSettings *self = user_data;
  guint index = GPOINTER_TO_UINT (g_object_get_data (G_OBJECT (button), "hh-settings-index"));

  select_category (self, index);
}

static GtkWidget *
build_sidebar (HhSettings *self)
{
  GtkWidget *box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 4);

  gtk_widget_add_css_class (box, "settings-sidebar");

  for (guint i = 0; i < G_N_ELEMENTS (categories); i++)
    {
      GtkWidget *button = gtk_button_new ();
      GtkWidget *row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 14);
      GtkWidget *icon = gtk_image_new_from_icon_name (categories[i].icon);
      GtkWidget *label = gtk_label_new (categories[i].label);

      gtk_image_set_pixel_size (GTK_IMAGE (icon), 20);
      gtk_widget_set_halign (label, GTK_ALIGN_START);
      gtk_box_append (GTK_BOX (row), icon);
      gtk_box_append (GTK_BOX (row), label);

      gtk_button_set_child (GTK_BUTTON (button), row);
      gtk_widget_add_css_class (button, "settings-row");
      gtk_widget_set_halign (button, GTK_ALIGN_FILL);

      g_object_set_data (G_OBJECT (button), "hh-settings-index", GUINT_TO_POINTER (i));
      g_signal_connect (button, "clicked", G_CALLBACK (on_category_clicked), self);

      self->category_buttons[i] = button;
      gtk_box_append (GTK_BOX (box), button);
    }

  return box;
}

void
hh_settings_focus_default (HhSettings *self)
{
  g_return_if_fail (HH_IS_SETTINGS (self));

  select_category (self, 0);
  gtk_widget_grab_focus (self->category_buttons[0]);
}

/* Pages with their own text fields (Network, Time) embed a small HhOsk
 * inline, hidden until a field is activated, and register it here rather
 * than through a signal - see hh-settings-network.c's header comment. */
static HhOsk *
get_page_osk (HhSettings *self)
{
  GtkWidget *page = gtk_stack_get_visible_child (GTK_STACK (self->content));
  gpointer osk;

  if (page == NULL)
    return NULL;

  osk = g_object_get_data (G_OBJECT (page), "hh-settings-osk");
  return osk != NULL && HH_IS_OSK (osk) ? HH_OSK (osk) : NULL;
}

void
hh_settings_handle_button (HhSettings *self, HhPadButton button)
{
  GtkRoot *root;
  GtkWidget *focus;
  HhOsk *osk;

  g_return_if_fail (HH_IS_SETTINGS (self));

  osk = get_page_osk (self);
  if (osk != NULL && gtk_widget_get_visible (GTK_WIDGET (osk)))
    {
      hh_osk_handle_button (osk, button);
      return;
    }

  root = gtk_widget_get_root (GTK_WIDGET (self));
  focus = root != NULL ? gtk_root_get_focus (root) : NULL;

  switch (button)
    {
    case HH_PAD_UP:    gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_UP); break;
    case HH_PAD_DOWN:  gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_DOWN); break;
    case HH_PAD_LEFT:  gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_LEFT); break;
    case HH_PAD_RIGHT: gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_RIGHT); break;

    case HH_PAD_A:
      if (GTK_IS_EDITABLE (focus) && osk != NULL)
        {
          hh_osk_set_entry (osk, GTK_EDITABLE (focus));
          hh_osk_reset (osk);
          gtk_widget_set_visible (GTK_WIDGET (osk), TRUE);
        }
      else if (GTK_IS_BUTTON (focus))
        gtk_widget_activate (focus);
      break;

    case HH_PAD_B:
      if (focus != NULL && gtk_widget_is_ancestor (focus, self->content))
        {
          /* Step back from the content pane to the sidebar rather than
           * leaving Settings outright - the same "one level at a time"
           * semantics as everywhere else B is used in the shell. */
          guint index = 0;

          for (guint i = 0; i < G_N_ELEMENTS (categories); i++)
            {
              if (g_strcmp0 (gtk_stack_get_visible_child_name (GTK_STACK (self->content)),
                             categories[i].name) == 0)
                {
                  index = i;
                  break;
                }
            }

          gtk_widget_grab_focus (self->category_buttons[index]);
        }
      else
        {
          g_signal_emit (self, signals[SIGNAL_CLOSED], 0);
        }
      break;

    default:
      break;
    }
}

static void
hh_settings_class_init (HhSettingsClass *klass)
{
  signals[SIGNAL_CLOSED] =
    g_signal_new ("closed", HH_TYPE_SETTINGS, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 0);
}

static void
hh_settings_init (HhSettings *self)
{
  gtk_orientable_set_orientation (GTK_ORIENTABLE (self), GTK_ORIENTATION_HORIZONTAL);
  gtk_widget_add_css_class (GTK_WIDGET (self), "settings-page");

  self->sidebar = build_sidebar (self);
  gtk_box_append (GTK_BOX (self), self->sidebar);

  self->content = gtk_stack_new ();
  gtk_widget_add_css_class (self->content, "settings-content");
  gtk_widget_set_hexpand (self->content, TRUE);
  gtk_stack_set_transition_type (GTK_STACK (self->content), GTK_STACK_TRANSITION_TYPE_CROSSFADE);

  gtk_stack_add_named (GTK_STACK (self->content), hh_settings_about_new (), "about");
  gtk_stack_add_named (GTK_STACK (self->content), hh_settings_network_new (), "network");
  gtk_stack_add_named (GTK_STACK (self->content), hh_settings_time_new (), "time");

  gtk_box_append (GTK_BOX (self), self->content);
}

GtkWidget *
hh_settings_new (HhIpc *ipc, HhBluetoothManager *bluetooth)
{
  HhSettings *self = g_object_new (HH_TYPE_SETTINGS, NULL);

  gtk_stack_add_named (GTK_STACK (self->content), hh_settings_display_new (ipc), "display");
  gtk_stack_add_named (GTK_STACK (self->content), hh_settings_bluetooth_new (bluetooth), "bluetooth");

  return GTK_WIDGET (self);
}
