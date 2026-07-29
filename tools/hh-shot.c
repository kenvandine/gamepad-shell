/*
 * Ubuntu Handheld Shell - capture the screen of a running handheld session
 *
 * A minimal wlr-screencopy client. The compositor does not offer the
 * protocol by default; start it with
 *
 *   ubuntu-handheld-compositor --add-wayland-extensions=zwlr_screencopy_manager_v1
 *
 * Intended for development, QA and bug reports, where "what does it actually
 * look like" is otherwise surprisingly hard to answer on a device.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "wlr-screencopy-unstable-v1-client-protocol.h"

#include <gdk-pixbuf/gdk-pixbuf.h>
#include <glib.h>
#include <wayland-client.h>

#include <errno.h>
#include <fcntl.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

typedef struct
{
  struct wl_shm                    *shm;
  struct zwlr_screencopy_manager_v1 *screencopy;
  struct wl_output                 *output;

  struct wl_buffer *buffer;
  void             *data;
  size_t            size;

  uint32_t width;
  uint32_t height;
  uint32_t stride;
  uint32_t format;

  gboolean y_invert;
  gboolean ready;
  gboolean failed;
} Shot;

static void
registry_global (void *data, struct wl_registry *registry, uint32_t name,
                 const char *interface, uint32_t version)
{
  Shot *shot = data;

  if (g_strcmp0 (interface, wl_shm_interface.name) == 0)
    shot->shm = wl_registry_bind (registry, name, &wl_shm_interface, 1);
  else if (g_strcmp0 (interface, wl_output_interface.name) == 0 && shot->output == NULL)
    shot->output = wl_registry_bind (registry, name, &wl_output_interface, MIN (version, 3));
  else if (g_strcmp0 (interface, zwlr_screencopy_manager_v1_interface.name) == 0)
    shot->screencopy = wl_registry_bind (registry, name,
                                         &zwlr_screencopy_manager_v1_interface,
                                         MIN (version, 3));
}

static void
registry_global_remove (void *data, struct wl_registry *registry, uint32_t name)
{
}

static const struct wl_registry_listener registry_listener = {
  .global = registry_global,
  .global_remove = registry_global_remove,
};

static struct wl_buffer *
create_shm_buffer (Shot *shot)
{
  g_autofree char *name = g_strdup_printf ("/hh-shot-%d", getpid ());
  struct wl_shm_pool *pool;
  struct wl_buffer *buffer;
  int fd;

  fd = shm_open (name, O_RDWR | O_CREAT | O_EXCL, 0600);
  if (fd < 0)
    {
      g_printerr ("shm_open failed: %s\n", g_strerror (errno));
      return NULL;
    }
  shm_unlink (name);

  shot->size = (size_t) shot->stride * shot->height;

  if (ftruncate (fd, (off_t) shot->size) < 0)
    {
      g_printerr ("ftruncate failed: %s\n", g_strerror (errno));
      close (fd);
      return NULL;
    }

  shot->data = mmap (NULL, shot->size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
  if (shot->data == MAP_FAILED)
    {
      g_printerr ("mmap failed: %s\n", g_strerror (errno));
      close (fd);
      return NULL;
    }

  pool = wl_shm_create_pool (shot->shm, fd, (int32_t) shot->size);
  buffer = wl_shm_pool_create_buffer (pool, 0, (int32_t) shot->width, (int32_t) shot->height,
                                      (int32_t) shot->stride, shot->format);
  wl_shm_pool_destroy (pool);
  close (fd);

  return buffer;
}

static void
frame_buffer (void *data, struct zwlr_screencopy_frame_v1 *frame,
              uint32_t format, uint32_t width, uint32_t height, uint32_t stride)
{
  Shot *shot = data;

  shot->format = format;
  shot->width = width;
  shot->height = height;
  shot->stride = stride;

  shot->buffer = create_shm_buffer (shot);
  if (shot->buffer == NULL)
    {
      shot->failed = TRUE;
      return;
    }

  zwlr_screencopy_frame_v1_copy (frame, shot->buffer);
}

static void
frame_flags (void *data, struct zwlr_screencopy_frame_v1 *frame, uint32_t flags)
{
  Shot *shot = data;

  shot->y_invert = (flags & ZWLR_SCREENCOPY_FRAME_V1_FLAGS_Y_INVERT) != 0;
}

static void
frame_ready (void *data, struct zwlr_screencopy_frame_v1 *frame,
             uint32_t sec_hi, uint32_t sec_lo, uint32_t nsec)
{
  ((Shot *) data)->ready = TRUE;
}

static void
frame_failed (void *data, struct zwlr_screencopy_frame_v1 *frame)
{
  ((Shot *) data)->failed = TRUE;
}

static void
frame_damage (void *data, struct zwlr_screencopy_frame_v1 *frame,
              uint32_t x, uint32_t y, uint32_t width, uint32_t height)
{
}

static void
frame_linux_dmabuf (void *data, struct zwlr_screencopy_frame_v1 *frame,
                    uint32_t format, uint32_t width, uint32_t height)
{
}

static void
frame_buffer_done (void *data, struct zwlr_screencopy_frame_v1 *frame)
{
}

static const struct zwlr_screencopy_frame_v1_listener frame_listener = {
  .buffer = frame_buffer,
  .flags = frame_flags,
  .ready = frame_ready,
  .failed = frame_failed,
  .damage = frame_damage,
  .linux_dmabuf = frame_linux_dmabuf,
  .buffer_done = frame_buffer_done,
};

/* Wayland shm formats are little-endian packed; gdk-pixbuf wants RGBA bytes. */
static GdkPixbuf *
pixbuf_from_shot (Shot *shot)
{
  guchar *rgba = g_malloc ((gsize) shot->width * shot->height * 4);
  gboolean swap_rb;

  switch (shot->format)
    {
    case WL_SHM_FORMAT_XRGB8888:
    case WL_SHM_FORMAT_ARGB8888:
      swap_rb = TRUE;   /* stored BGRA in memory */
      break;
    case WL_SHM_FORMAT_XBGR8888:
    case WL_SHM_FORMAT_ABGR8888:
      swap_rb = FALSE;
      break;
    default:
      g_printerr ("unsupported pixel format 0x%08x\n", shot->format);
      g_free (rgba);
      return NULL;
    }

  for (uint32_t y = 0; y < shot->height; y++)
    {
      uint32_t source_row = shot->y_invert ? (shot->height - 1 - y) : y;
      const guchar *src = (const guchar *) shot->data + (size_t) source_row * shot->stride;
      guchar *dst = rgba + (size_t) y * shot->width * 4;

      for (uint32_t x = 0; x < shot->width; x++)
        {
          guchar b0 = src[x * 4 + 0];
          guchar b1 = src[x * 4 + 1];
          guchar b2 = src[x * 4 + 2];

          dst[x * 4 + 0] = swap_rb ? b2 : b0;
          dst[x * 4 + 1] = b1;
          dst[x * 4 + 2] = swap_rb ? b0 : b2;
          dst[x * 4 + 3] = 0xFF;   /* the screen is opaque by definition */
        }
    }

  return gdk_pixbuf_new_from_data (rgba, GDK_COLORSPACE_RGB, TRUE, 8,
                                   (int) shot->width, (int) shot->height,
                                   (int) shot->width * 4,
                                   (GdkPixbufDestroyNotify) g_free, NULL);
}

int
main (int argc, char *argv[])
{
  Shot shot = { 0 };
  struct wl_display *display;
  struct wl_registry *registry;
  struct zwlr_screencopy_frame_v1 *frame;
  g_autoptr (GdkPixbuf) pixbuf = NULL;
  g_autoptr (GError) error = NULL;
  const char *path = argc > 1 ? argv[1] : "handheld-screenshot.png";

  display = wl_display_connect (NULL);
  if (display == NULL)
    {
      g_printerr ("cannot connect to a Wayland display (is WAYLAND_DISPLAY set?)\n");
      return 1;
    }

  registry = wl_display_get_registry (display);
  wl_registry_add_listener (registry, &registry_listener, &shot);
  wl_display_roundtrip (display);

  if (shot.screencopy == NULL)
    {
      g_printerr ("compositor does not offer zwlr_screencopy_manager_v1.\n"
                  "Start it with --add-wayland-extensions=zwlr_screencopy_manager_v1\n");
      return 1;
    }

  if (shot.shm == NULL || shot.output == NULL)
    {
      g_printerr ("compositor did not advertise wl_shm and wl_output\n");
      return 1;
    }

  frame = zwlr_screencopy_manager_v1_capture_output (shot.screencopy, 0, shot.output);
  zwlr_screencopy_frame_v1_add_listener (frame, &frame_listener, &shot);

  while (!shot.ready && !shot.failed)
    {
      if (wl_display_dispatch (display) < 0)
        break;
    }

  if (shot.failed || !shot.ready)
    {
      g_printerr ("screen capture failed\n");
      return 1;
    }

  pixbuf = pixbuf_from_shot (&shot);
  if (pixbuf == NULL)
    return 1;

  if (!gdk_pixbuf_save (pixbuf, path, "png", &error, NULL))
    {
      g_printerr ("cannot write %s: %s\n", path, error->message);
      return 1;
    }

  g_print ("wrote %s (%ux%u)\n", path, shot.width, shot.height);

  munmap (shot.data, shot.size);
  wl_display_disconnect (display);

  return 0;
}
