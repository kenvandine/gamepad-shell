/*
 * Ubuntu Handheld Shell - on-screen keyboard
 *
 * A gamepad-navigable key grid. Keys are activated the same way as anything
 * else in the shell - moved to with the d-pad, pressed with A - and typed
 * characters go out through #HhVkbd rather than into this window: the
 * keyboard panel itself never takes Wayland keyboard focus, so whatever the
 * user is actually typing into (a game, a login prompt) keeps it.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-osk.h"

typedef enum
{
  KEY_CHAR,
  KEY_SHIFT,
  KEY_BACKSPACE,
  KEY_ENTER,
  KEY_SPACE,
} KeyKind;

typedef struct
{
  const char *label;
  KeyKind     kind;
  gunichar    ch;
} KeySpec;

#define K(l, c) { l, KEY_CHAR, c }
#define ROW_END { NULL, 0, 0 }

static const KeySpec row_digits[] = {
  K ("1", '1'), K ("2", '2'), K ("3", '3'), K ("4", '4'), K ("5", '5'),
  K ("6", '6'), K ("7", '7'), K ("8", '8'), K ("9", '9'), K ("0", '0'),
  ROW_END,
};

static const KeySpec row_qwerty[] = {
  K ("Q", 'q'), K ("W", 'w'), K ("E", 'e'), K ("R", 'r'), K ("T", 't'),
  K ("Y", 'y'), K ("U", 'u'), K ("I", 'i'), K ("O", 'o'), K ("P", 'p'),
  ROW_END,
};

static const KeySpec row_home[] = {
  K ("A", 'a'), K ("S", 's'), K ("D", 'd'), K ("F", 'f'), K ("G", 'g'),
  K ("H", 'h'), K ("J", 'j'), K ("K", 'k'), K ("L", 'l'),
  ROW_END,
};

static const KeySpec row_bottom[] = {
  { "\xE2\x87\xA7", KEY_SHIFT, 0 },  /* ⇧ */
  K ("Z", 'z'), K ("X", 'x'), K ("C", 'c'), K ("V", 'v'), K ("B", 'b'),
  K ("N", 'n'), K ("M", 'm'),
  { "\xE2\x8C\xAB", KEY_BACKSPACE, 0 },  /* ⌫ */
  ROW_END,
};

static const KeySpec row_space[] = {
  K ("@", '@'), K ("-", '-'), K ("_", '_'), K (".", '.'),
  { "Space", KEY_SPACE, 0 },
  { "Enter", KEY_ENTER, 0 },
  ROW_END,
};

struct _HhOsk
{
  GtkBox parent_instance;

  HhVkbd    *vkbd;  /* unowned; outlives us */
  GtkWidget *first_key;
  GtkWidget *shift_button;
  gboolean   shift_active;
};

G_DEFINE_FINAL_TYPE (HhOsk, hh_osk, GTK_TYPE_BOX)

enum
{
  SIGNAL_CLOSED,
  N_SIGNALS
};

static guint signals[N_SIGNALS];

static void
set_shift (HhOsk *self, gboolean active)
{
  self->shift_active = active;

  if (active)
    gtk_widget_add_css_class (self->shift_button, "active");
  else
    gtk_widget_remove_css_class (self->shift_button, "active");
}

static void
press_key (HhOsk *self, KeyKind kind, gunichar ch)
{
  switch (kind)
    {
    case KEY_SHIFT:
      set_shift (self, !self->shift_active);
      return;

    case KEY_BACKSPACE:
      if (self->vkbd != NULL)
        hh_vkbd_send_backspace (self->vkbd);
      return;

    case KEY_ENTER:
      if (self->vkbd != NULL)
        hh_vkbd_send_enter (self->vkbd);
      return;

    case KEY_SPACE:
      if (self->vkbd != NULL)
        hh_vkbd_send_space (self->vkbd);
      return;

    case KEY_CHAR:
      if (self->vkbd != NULL)
        hh_vkbd_send_char (self->vkbd, self->shift_active ? g_unichar_toupper (ch) : ch);

      /* Shift is single-shot, like a mobile keyboard: arm it, type one
       * capital, then drop back down. Toupper() on a symbol is a no-op, so
       * this is safe to run unconditionally. */
      if (self->shift_active)
        set_shift (self, FALSE);
      return;
    }
}

static void
on_key_clicked (GtkButton *button, gpointer user_data)
{
  HhOsk *self = user_data;
  KeyKind kind = GPOINTER_TO_INT (g_object_get_data (G_OBJECT (button), "hh-osk-kind"));
  gunichar ch = GPOINTER_TO_UINT (g_object_get_data (G_OBJECT (button), "hh-osk-char"));

  press_key (self, kind, ch);
}

static GtkWidget *
build_row (HhOsk *self, const KeySpec *keys)
{
  GtkWidget *row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 8);

  gtk_widget_set_halign (row, GTK_ALIGN_CENTER);

  for (guint i = 0; keys[i].label != NULL; i++)
    {
      GtkWidget *button = gtk_button_new_with_label (keys[i].label);

      gtk_widget_add_css_class (button, "osk-key");
      if (keys[i].kind == KEY_SPACE || keys[i].kind == KEY_ENTER)
        gtk_widget_add_css_class (button, "osk-key-wide");

      g_object_set_data (G_OBJECT (button), "hh-osk-kind", GINT_TO_POINTER (keys[i].kind));
      g_object_set_data (G_OBJECT (button), "hh-osk-char", GUINT_TO_POINTER (keys[i].ch));
      g_signal_connect (button, "clicked", G_CALLBACK (on_key_clicked), self);

      if (keys[i].kind == KEY_SHIFT)
        self->shift_button = button;
      if (self->first_key == NULL)
        self->first_key = button;

      gtk_box_append (GTK_BOX (row), button);
    }

  return row;
}

void
hh_osk_reset (HhOsk *self)
{
  g_return_if_fail (HH_IS_OSK (self));

  set_shift (self, FALSE);

  if (self->first_key != NULL)
    gtk_widget_grab_focus (self->first_key);
}

void
hh_osk_handle_button (HhOsk *self, HhPadButton button)
{
  g_return_if_fail (HH_IS_OSK (self));

  switch (button)
    {
    case HH_PAD_UP:    gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_UP); break;
    case HH_PAD_DOWN:  gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_DOWN); break;
    case HH_PAD_LEFT:  gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_LEFT); break;
    case HH_PAD_RIGHT: gtk_widget_child_focus (GTK_WIDGET (self), GTK_DIR_RIGHT); break;

    case HH_PAD_A:
      {
        GtkRoot *root = gtk_widget_get_root (GTK_WIDGET (self));
        GtkWidget *focus = root != NULL ? gtk_root_get_focus (root) : NULL;

        if (GTK_IS_BUTTON (focus))
          gtk_widget_activate (focus);
      }
      break;

    case HH_PAD_B:
      g_signal_emit (self, signals[SIGNAL_CLOSED], 0);
      break;

    case HH_PAD_X:
      if (self->vkbd != NULL)
        hh_vkbd_send_backspace (self->vkbd);
      break;

    case HH_PAD_Y:
      set_shift (self, !self->shift_active);
      break;

    default:
      break;
    }
}

static void
hh_osk_class_init (HhOskClass *klass)
{
  signals[SIGNAL_CLOSED] =
    g_signal_new ("closed", HH_TYPE_OSK, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 0);
}

static void
hh_osk_init (HhOsk *self)
{
  gtk_orientable_set_orientation (GTK_ORIENTABLE (self), GTK_ORIENTATION_VERTICAL);
  gtk_box_set_spacing (GTK_BOX (self), 10);
  gtk_widget_add_css_class (GTK_WIDGET (self), "osk");

  gtk_box_append (GTK_BOX (self), build_row (self, row_digits));
  gtk_box_append (GTK_BOX (self), build_row (self, row_qwerty));
  gtk_box_append (GTK_BOX (self), build_row (self, row_home));
  gtk_box_append (GTK_BOX (self), build_row (self, row_bottom));
  gtk_box_append (GTK_BOX (self), build_row (self, row_space));
}

GtkWidget *
hh_osk_new (HhVkbd *vkbd)
{
  HhOsk *self = g_object_new (HH_TYPE_OSK, NULL);

  self->vkbd = vkbd;

  return GTK_WIDGET (self);
}
