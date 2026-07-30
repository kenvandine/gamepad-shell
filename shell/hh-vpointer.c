/*
 * Ubuntu Handheld Shell - synthetic pointer input
 *
 * Wraps zwlr_virtual_pointer_manager_v1, which lets the shell drive the
 * pointer of whatever surface it is over - a desktop app with no gamepad
 * support of its own, or the shell's own launcher. The compositor only
 * offers this protocol to the shell binary itself, the same way it gates
 * layer-shell, foreign-toplevel and the virtual keyboard.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-vpointer.h"

#include "wlr-virtual-pointer-unstable-v1-client-protocol.h"

#include <gdk/wayland/gdkwayland.h>
#include <time.h>

struct _HhVpointer
{
  GObject parent_instance;

  struct wl_display                    *display;
  struct wl_registry                   *registry;
  struct zwlr_virtual_pointer_manager_v1 *manager;
  struct zwlr_virtual_pointer_v1        *pointer;
};

G_DEFINE_FINAL_TYPE (HhVpointer, hh_vpointer, G_TYPE_OBJECT)

static guint32
current_time_ms (void)
{
  struct timespec ts;

  clock_gettime (CLOCK_MONOTONIC, &ts);

  return (guint32) (ts.tv_sec * 1000 + ts.tv_nsec / 1000000);
}

void
hh_vpointer_send_motion_absolute (HhVpointer *self, double x, double y, int width, int height)
{
  g_return_if_fail (HH_IS_VPOINTER (self));

  if (self->pointer == NULL || width <= 0 || height <= 0)
    return;

  zwlr_virtual_pointer_v1_motion_absolute (self->pointer, current_time_ms (),
                                           (uint32_t) CLAMP (x, 0, width),
                                           (uint32_t) CLAMP (y, 0, height),
                                           (uint32_t) width, (uint32_t) height);
  zwlr_virtual_pointer_v1_frame (self->pointer);
  wl_display_flush (self->display);
}

void
hh_vpointer_send_button (HhVpointer *self, guint32 button, gboolean pressed)
{
  g_return_if_fail (HH_IS_VPOINTER (self));

  if (self->pointer == NULL)
    return;

  zwlr_virtual_pointer_v1_button (self->pointer, current_time_ms (), button,
                                  pressed ? WL_POINTER_BUTTON_STATE_PRESSED
                                          : WL_POINTER_BUTTON_STATE_RELEASED);
  zwlr_virtual_pointer_v1_frame (self->pointer);
  wl_display_flush (self->display);
}

static void
registry_global (void *data, struct wl_registry *registry, uint32_t name,
                 const char *interface, uint32_t version)
{
  HhVpointer *self = data;

  if (g_strcmp0 (interface, zwlr_virtual_pointer_manager_v1_interface.name) == 0)
    self->manager = wl_registry_bind (registry, name,
                                      &zwlr_virtual_pointer_manager_v1_interface,
                                      MIN (version, 1));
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
hh_vpointer_finalize (GObject *object)
{
  HhVpointer *self = HH_VPOINTER (object);

  if (self->pointer != NULL)
    zwlr_virtual_pointer_v1_destroy (self->pointer);
  if (self->manager != NULL)
    zwlr_virtual_pointer_manager_v1_destroy (self->manager);
  if (self->registry != NULL)
    wl_registry_destroy (self->registry);

  G_OBJECT_CLASS (hh_vpointer_parent_class)->finalize (object);
}

static void
hh_vpointer_class_init (HhVpointerClass *klass)
{
  G_OBJECT_CLASS (klass)->finalize = hh_vpointer_finalize;
}

static void
hh_vpointer_init (HhVpointer *self)
{
}

HhVpointer *
hh_vpointer_new (void)
{
  GdkDisplay *display = gdk_display_get_default ();
  HhVpointer *self;
  struct wl_seat *seat = NULL;
  GdkSeat *gdk_seat;

  if (!GDK_IS_WAYLAND_DISPLAY (display))
    return NULL;

  gdk_seat = gdk_display_get_default_seat (display);
  if (gdk_seat != NULL)
    seat = gdk_wayland_seat_get_wl_seat (GDK_WAYLAND_SEAT (gdk_seat));

  self = g_object_new (HH_TYPE_VPOINTER, NULL);
  self->display = gdk_wayland_display_get_wl_display (GDK_WAYLAND_DISPLAY (display));

  self->registry = wl_display_get_registry (self->display);
  wl_registry_add_listener (self->registry, &registry_listener, self);
  wl_display_roundtrip (self->display);

  if (self->manager == NULL)
    {
      g_message ("compositor does not offer zwlr_virtual_pointer_manager_v1; "
                "stick-as-pointer is disabled");
      g_object_unref (self);
      return NULL;
    }

  self->pointer = zwlr_virtual_pointer_manager_v1_create_virtual_pointer (self->manager, seat);

  return self;
}
