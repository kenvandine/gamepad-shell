/*
 * Ubuntu Handheld Shell - synthetic keyboard input
 *
 * Wraps zwp_virtual_keyboard_manager_v1, which lets the shell type into
 * whatever surface currently holds keyboard focus - the game or app the
 * on-screen keyboard was opened over, not the shell's own (non-focusable)
 * keyboard panel. The compositor only offers this protocol to the shell
 * binary itself, the same way it gates layer-shell and foreign-toplevel.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-vkbd.h"
#include "hh-vkbd-private.h"

#include "virtual-keyboard-unstable-v1-client-protocol.h"

#include <gdk/wayland/gdkwayland.h>
#include <linux/input-event-codes.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include <xkbcommon/xkbcommon.h>

struct _HhVkbd
{
  GObject parent_instance;

  struct wl_display                      *display;
  struct wl_registry                     *registry;
  struct zwp_virtual_keyboard_manager_v1 *manager;
  struct zwp_virtual_keyboard_v1         *keyboard;

  guint32 shift_mod_mask;
};

G_DEFINE_FINAL_TYPE (HhVkbd, hh_vkbd, G_TYPE_OBJECT)

/* Evdev scan codes are keyboard *positions*, not alphabetical, so this has
 * to be a lookup table rather than an offset from KEY_A. */
static const guint16 letter_keycode[26] = {
  KEY_A, KEY_B, KEY_C, KEY_D, KEY_E, KEY_F, KEY_G, KEY_H, KEY_I, KEY_J,
  KEY_K, KEY_L, KEY_M, KEY_N, KEY_O, KEY_P, KEY_Q, KEY_R, KEY_S, KEY_T,
  KEY_U, KEY_V, KEY_W, KEY_X, KEY_Y, KEY_Z,
};

static const guint16 digit_keycode[10] = {
  KEY_0, KEY_1, KEY_2, KEY_3, KEY_4, KEY_5, KEY_6, KEY_7, KEY_8, KEY_9,
};

gboolean
char_to_keycode (gunichar ch, guint16 *keycode, gboolean *shift)
{
  if (ch >= 'a' && ch <= 'z')
    {
      *keycode = letter_keycode[ch - 'a'];
      *shift = FALSE;
      return TRUE;
    }

  if (ch >= 'A' && ch <= 'Z')
    {
      *keycode = letter_keycode[ch - 'A'];
      *shift = TRUE;
      return TRUE;
    }

  if (ch >= '0' && ch <= '9')
    {
      *keycode = digit_keycode[ch - '0'];
      *shift = FALSE;
      return TRUE;
    }

  /* Enough for a username, an email address and most passwords. Anything
   * fancier belongs on a real keyboard. */
  switch (ch)
    {
    case '@': *keycode = KEY_2;     *shift = TRUE;  return TRUE;
    case '-': *keycode = KEY_MINUS; *shift = FALSE; return TRUE;
    case '_': *keycode = KEY_MINUS; *shift = TRUE;  return TRUE;
    case '.': *keycode = KEY_DOT;   *shift = FALSE; return TRUE;
    case ' ': *keycode = KEY_SPACE; *shift = FALSE; return TRUE;
    default:  return FALSE;
    }
}

static guint32
current_time_ms (void)
{
  struct timespec ts;

  clock_gettime (CLOCK_MONOTONIC, &ts);

  return (guint32) (ts.tv_sec * 1000 + ts.tv_nsec / 1000000);
}

static void
send_keycode (HhVkbd *self, guint16 keycode, gboolean shift)
{
  guint32 t;

  if (self->keyboard == NULL)
    return;

  t = current_time_ms ();

  if (shift)
    zwp_virtual_keyboard_v1_modifiers (self->keyboard, self->shift_mod_mask, 0, 0, 0);

  zwp_virtual_keyboard_v1_key (self->keyboard, t, keycode, WL_KEYBOARD_KEY_STATE_PRESSED);
  zwp_virtual_keyboard_v1_key (self->keyboard, t, keycode, WL_KEYBOARD_KEY_STATE_RELEASED);

  if (shift)
    zwp_virtual_keyboard_v1_modifiers (self->keyboard, 0, 0, 0, 0);

  wl_display_flush (self->display);
}

void
hh_vkbd_send_char (HhVkbd *self, gunichar ch)
{
  guint16 keycode;
  gboolean shift;

  g_return_if_fail (HH_IS_VKBD (self));

  if (char_to_keycode (ch, &keycode, &shift))
    send_keycode (self, keycode, shift);
}

void
hh_vkbd_send_key_state (HhVkbd *self, guint16 keycode, gboolean pressed)
{
  g_return_if_fail (HH_IS_VKBD (self));

  if (self->keyboard == NULL)
    return;

  zwp_virtual_keyboard_v1_key (self->keyboard, current_time_ms (), keycode,
                              pressed ? WL_KEYBOARD_KEY_STATE_PRESSED
                                      : WL_KEYBOARD_KEY_STATE_RELEASED);
  wl_display_flush (self->display);
}

void
hh_vkbd_send_backspace (HhVkbd *self)
{
  g_return_if_fail (HH_IS_VKBD (self));
  send_keycode (self, KEY_BACKSPACE, FALSE);
}

void
hh_vkbd_send_enter (HhVkbd *self)
{
  g_return_if_fail (HH_IS_VKBD (self));
  send_keycode (self, KEY_ENTER, FALSE);
}

void
hh_vkbd_send_space (HhVkbd *self)
{
  g_return_if_fail (HH_IS_VKBD (self));
  send_keycode (self, KEY_SPACE, FALSE);
}

/* -------------------------------------------------------------- setup */

static gboolean
upload_keymap (HhVkbd *self)
{
  struct xkb_context *ctx;
  struct xkb_keymap *keymap;
  struct xkb_rule_names names = { .rules = "evdev", .model = "pc105", .layout = "us" };
  char *keymap_str;
  size_t size;
  int fd;
  gboolean ok = FALSE;

  ctx = xkb_context_new (XKB_CONTEXT_NO_FLAGS);
  if (ctx == NULL)
    return FALSE;

  keymap = xkb_keymap_new_from_names (ctx, &names, XKB_KEYMAP_COMPILE_NO_FLAGS);
  if (keymap == NULL)
    {
      g_warning ("cannot compile a US keymap for the on-screen keyboard");
      xkb_context_unref (ctx);
      return FALSE;
    }

  self->shift_mod_mask = 1u << xkb_keymap_mod_get_index (keymap, XKB_MOD_NAME_SHIFT);

  keymap_str = xkb_keymap_get_as_string (keymap, XKB_KEYMAP_FORMAT_TEXT_V1);
  size = strlen (keymap_str) + 1;

  fd = memfd_create ("hh-vkbd-keymap", MFD_CLOEXEC);
  if (fd >= 0)
    {
      if (ftruncate (fd, (off_t) size) == 0)
        {
          void *map = mmap (NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);

          if (map != MAP_FAILED)
            {
              memcpy (map, keymap_str, size);
              munmap (map, size);

              zwp_virtual_keyboard_v1_keymap (self->keyboard, WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1,
                                              fd, size);
              /* The fd is queued for sending over the socket; flush it out
               * before closing our end. */
              wl_display_roundtrip (self->display);
              ok = TRUE;
            }
        }
      close (fd);
    }

  free (keymap_str);
  xkb_keymap_unref (keymap);
  xkb_context_unref (ctx);

  if (!ok)
    g_warning ("cannot hand a keymap to the compositor; the on-screen keyboard is disabled");

  return ok;
}

static void
registry_global (void *data, struct wl_registry *registry, uint32_t name,
                 const char *interface, uint32_t version)
{
  HhVkbd *self = data;

  if (g_strcmp0 (interface, zwp_virtual_keyboard_manager_v1_interface.name) == 0)
    self->manager = wl_registry_bind (registry, name,
                                      &zwp_virtual_keyboard_manager_v1_interface, 1);
}

static void
registry_global_remove (void *data, struct wl_registry *registry, uint32_t name)
{
}

static const struct wl_registry_listener registry_listener = {
  .global = registry_global,
  .global_remove = registry_global_remove,
};

static void
hh_vkbd_finalize (GObject *object)
{
  HhVkbd *self = HH_VKBD (object);

  if (self->keyboard != NULL)
    zwp_virtual_keyboard_v1_destroy (self->keyboard);
  if (self->manager != NULL)
    zwp_virtual_keyboard_manager_v1_destroy (self->manager);
  if (self->registry != NULL)
    wl_registry_destroy (self->registry);

  G_OBJECT_CLASS (hh_vkbd_parent_class)->finalize (object);
}

static void
hh_vkbd_class_init (HhVkbdClass *klass)
{
  G_OBJECT_CLASS (klass)->finalize = hh_vkbd_finalize;
}

static void
hh_vkbd_init (HhVkbd *self)
{
}

HhVkbd *
hh_vkbd_new (void)
{
  GdkDisplay *display = gdk_display_get_default ();
  HhVkbd *self;
  struct wl_seat *seat = NULL;
  GdkSeat *gdk_seat;

  if (!GDK_IS_WAYLAND_DISPLAY (display))
    return NULL;

  gdk_seat = gdk_display_get_default_seat (display);
  if (gdk_seat != NULL)
    seat = gdk_wayland_seat_get_wl_seat (GDK_WAYLAND_SEAT (gdk_seat));

  if (seat == NULL)
    return NULL;

  self = g_object_new (HH_TYPE_VKBD, NULL);
  self->display = gdk_wayland_display_get_wl_display (GDK_WAYLAND_DISPLAY (display));

  self->registry = wl_display_get_registry (self->display);
  wl_registry_add_listener (self->registry, &registry_listener, self);
  wl_display_roundtrip (self->display);

  if (self->manager == NULL)
    {
      g_message ("compositor does not offer zwp_virtual_keyboard_manager_v1; "
                 "the on-screen keyboard cannot type into other applications");
      g_object_unref (self);
      return NULL;
    }

  self->keyboard = zwp_virtual_keyboard_manager_v1_create_virtual_keyboard (self->manager, seat);

  if (!upload_keymap (self))
    {
      g_object_unref (self);
      return NULL;
    }

  return self;
}
