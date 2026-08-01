/*
 * Ubuntu Handheld Shell - record the screen of a running handheld session
 *
 * A wlr-screencopy client that grabs frames continuously and pipes them
 * into ffmpeg to encode an MP4, so a demo can be captured on the device
 * and pulled off with scp - no capture card, no HDMI splitter, and no
 * X11/VNC forwarding over ssh (this is a Wayland session; there is
 * nothing to forward). The compositor does not offer the capture
 * protocol by default; start it with
 *
 *   ubuntu-handheld-compositor --add-wayland-extensions=zwlr_screencopy_manager_v1
 *
 * (already the case on a real device - see compositor/main.cpp, which
 * enables it unconditionally; only the nested dev/test invocation needs
 * the flag spelled out).
 *
 * Installed on the device as ubuntu-handheld-record (see tools/meson.build);
 * the source stays hh-record.c to match this tree's hh-* convention for
 * source files regardless of what the built binary ends up named, the same
 * way every source file under shell/ builds into the single
 * ubuntu-handheld-shell binary.
 *
 * Typical use over ssh, where WAYLAND_DISPLAY is not already in the
 * environment the way it would be in a real graphical login:
 *
 *   ssh player@handheld 'ubuntu-handheld-record -d 20 demo.mp4'
 *   scp player@handheld:demo.mp4 .
 *
 * Works equally with a plain `ssh host 'command'` (no pty, no real
 * controlling terminal on the far end - Ctrl-C locally just kills the ssh
 * client) or `ssh -t`/a real login shell (Ctrl-C becomes a real SIGINT):
 * either way, this process notices the caller going away - see
 * caller_gone() - closes ffmpeg's stdin, and waits for it to finish
 * writing a properly finalized file before exiting.
 *
 * If WAYLAND_DISPLAY is unset, this looks for exactly one wayland-*
 * socket under XDG_RUNTIME_DIR (falling back to /run/user/<uid>) and
 * uses it, printing what it picked - see find_wayland_display(). With
 * more than one candidate (e.g. a nested dev session alongside the real
 * one) it asks the caller to set WAYLAND_DISPLAY explicitly rather than
 * guessing.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "wlr-screencopy-unstable-v1-client-protocol.h"

#include <glib.h>
#include <wayland-client.h>

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#define DEFAULT_FPS 15

typedef struct
{
  struct wl_shm                     *shm;
  struct zwlr_screencopy_manager_v1 *screencopy;
  struct wl_output                  *output;

  /* The backing buffer is created once, from the first frame's
   * requirements, and reused for every frame after that: the output's
   * geometry does not change mid-recording, and re-creating a whole SHM
   * segment 15-30 times a second would be wasteful. */
  struct wl_buffer *buffer;
  void             *data;
  size_t            size;

  uint32_t width;
  uint32_t height;
  uint32_t stride;
  uint32_t format;

  gboolean ready;
  gboolean failed;
} Recorder;

static volatile sig_atomic_t stop_requested = 0;

static void
on_stop_signal (int signum)
{
  stop_requested = 1;
}

static void
registry_global (void *data, struct wl_registry *registry, uint32_t name,
                 const char *interface, uint32_t version)
{
  Recorder *rec = data;

  if (g_strcmp0 (interface, wl_shm_interface.name) == 0)
    rec->shm = wl_registry_bind (registry, name, &wl_shm_interface, 1);
  else if (g_strcmp0 (interface, wl_output_interface.name) == 0 && rec->output == NULL)
    rec->output = wl_registry_bind (registry, name, &wl_output_interface, MIN (version, 3));
  else if (g_strcmp0 (interface, zwlr_screencopy_manager_v1_interface.name) == 0)
    rec->screencopy = wl_registry_bind (registry, name,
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

static gboolean
create_buffer (Recorder *rec)
{
  g_autofree char *name = g_strdup_printf ("/hh-record-%d", getpid ());
  struct wl_shm_pool *pool;
  int fd;

  rec->size = (size_t) rec->stride * rec->height;

  fd = shm_open (name, O_RDWR | O_CREAT | O_EXCL, 0600);
  if (fd < 0)
    {
      g_printerr ("shm_open failed: %s\n", g_strerror (errno));
      return FALSE;
    }
  shm_unlink (name);

  if (ftruncate (fd, (off_t) rec->size) < 0)
    {
      g_printerr ("ftruncate failed: %s\n", g_strerror (errno));
      close (fd);
      return FALSE;
    }

  rec->data = mmap (NULL, rec->size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
  if (rec->data == MAP_FAILED)
    {
      g_printerr ("mmap failed: %s\n", g_strerror (errno));
      close (fd);
      return FALSE;
    }

  pool = wl_shm_create_pool (rec->shm, fd, (int32_t) rec->size);
  rec->buffer = wl_shm_pool_create_buffer (pool, 0, (int32_t) rec->width, (int32_t) rec->height,
                                           (int32_t) rec->stride, rec->format);
  wl_shm_pool_destroy (pool);
  close (fd);

  return TRUE;
}

static void
frame_buffer (void *data, struct zwlr_screencopy_frame_v1 *frame,
              uint32_t format, uint32_t width, uint32_t height, uint32_t stride)
{
  Recorder *rec = data;

  /* First frame: learn the geometry and allocate. Every later frame
   * reports the same thing (the output does not resize mid-recording),
   * so just reuse what is already there. */
  if (rec->buffer != NULL)
    {
      zwlr_screencopy_frame_v1_copy (frame, rec->buffer);
      return;
    }

  rec->format = format;
  rec->width = width;
  rec->height = height;
  rec->stride = stride;

  if (!create_buffer (rec))
    {
      rec->failed = TRUE;
      return;
    }

  zwlr_screencopy_frame_v1_copy (frame, rec->buffer);
}

static void
frame_flags (void *data, struct zwlr_screencopy_frame_v1 *frame, uint32_t flags)
{
}

static void
frame_ready (void *data, struct zwlr_screencopy_frame_v1 *frame,
             uint32_t sec_hi, uint32_t sec_lo, uint32_t nsec)
{
  ((Recorder *) data)->ready = TRUE;
}

static void
frame_failed (void *data, struct zwlr_screencopy_frame_v1 *frame)
{
  ((Recorder *) data)->failed = TRUE;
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

/* `ssh host 'ubuntu-handheld-record ...'` (no -t) gives the remote process
 * no controlling terminal at all, so a local Ctrl-C never becomes a SIGINT
 * on this end the way it would in a real login shell - it just kills the
 * ssh client and returns the local prompt, while this process (and the
 * ffmpeg it spawned) keeps running forever, orphaned, on the device. What
 * *does* reliably happen when the client goes away is that this process's
 * stdin, the ssh channel, hits POLLHUP - true whether or not there was ever
 * a pty involved - so that is treated as an equivalent request to stop.
 * Confirmed live: killing the local ssh client used to leave both this
 * process and ffmpeg running on the target, still writing to the same file
 * scp had already grabbed a truncated copy of. */
static gboolean
caller_gone (short revents)
{
  return (revents & (POLLHUP | POLLERR)) != 0;
}

/* Blocks until the current frame is ready/failed, or stop_requested - the
 * prepare_read/poll/read_events dance is the standard way to give a
 * wayland-client dispatch loop a timeout, here so Ctrl-C (or the caller
 * simply going away - see caller_gone()) is noticed within 200ms instead
 * of only between compositor events. */
static gboolean
dispatch_until_frame_done (struct wl_display *display, Recorder *rec)
{
  while (!rec->ready && !rec->failed && !stop_requested)
    {
      struct pollfd pfds[2] = {
        { .fd = wl_display_get_fd (display), .events = POLLIN },
        { .fd = STDIN_FILENO, .events = 0 },  /* only POLLHUP/POLLERR are of interest */
      };

      while (wl_display_prepare_read (display) != 0)
        wl_display_dispatch_pending (display);
      wl_display_flush (display);

      if (poll (pfds, 2, 200) > 0 && (pfds[0].revents & POLLIN))
        wl_display_read_events (display);
      else
        wl_display_cancel_read (display);

      if (caller_gone (pfds[1].revents))
        stop_requested = 1;

      wl_display_dispatch_pending (display);
    }

  return rec->ready;
}

/* Wayland shm formats are little-endian packed; ffmpeg's rawvideo demuxer
 * wants a plain pixel-format name. No byte shuffling needed here (unlike
 * hh-shot.c, which converts to RGBA for gdk-pixbuf) - ffmpeg understands
 * both native layouts directly. */
static const char *
ffmpeg_pix_fmt (uint32_t wl_shm_format)
{
  switch (wl_shm_format)
    {
    case WL_SHM_FORMAT_XRGB8888:
    case WL_SHM_FORMAT_ARGB8888:
      return "bgra";   /* stored B,G,R,A in memory on little-endian */
    case WL_SHM_FORMAT_XBGR8888:
    case WL_SHM_FORMAT_ABGR8888:
      return "rgba";
    default:
      return NULL;
    }
}

/* $XDG_RUNTIME_DIR (or /run/user/<uid>) holds one wayland-N socket per
 * running Wayland server as this user. Over a plain ssh login there is no
 * graphical session to inherit WAYLAND_DISPLAY from, so with exactly one
 * candidate present, just use it - the common case for this tool. */
static char *
find_wayland_display (void)
{
  const char *runtime_dir = g_getenv ("XDG_RUNTIME_DIR");
  g_autofree char *fallback_dir = NULL;
  g_autoptr (GDir) dir = NULL;
  g_autoptr (GPtrArray) candidates = g_ptr_array_new_with_free_func (g_free);
  const char *entry;
  char *result;

  if (runtime_dir == NULL)
    {
      fallback_dir = g_strdup_printf ("/run/user/%d", getuid ());
      runtime_dir = fallback_dir;
    }

  dir = g_dir_open (runtime_dir, 0, NULL);
  if (dir == NULL)
    return NULL;

  while ((entry = g_dir_read_name (dir)) != NULL)
    {
      if (g_str_has_prefix (entry, "wayland-") && !g_str_has_suffix (entry, ".lock"))
        g_ptr_array_add (candidates, g_strdup (entry));
    }

  if (candidates->len != 1)
    {
      if (candidates->len > 1)
        {
          g_printerr ("multiple Wayland sockets in %s, not guessing which one:\n", runtime_dir);
          for (guint i = 0; i < candidates->len; i++)
            g_printerr ("  %s\n", (char *) g_ptr_array_index (candidates, i));
          g_printerr ("set WAYLAND_DISPLAY yourself to pick one.\n");
        }
      return NULL;
    }

  result = g_strdup (g_ptr_array_index (candidates, 0));
  return result;
}

/* Runs in the forked child, before exec - puts ffmpeg in its own process
 * group so a Ctrl-C in a real interactive terminal, which sends SIGINT to
 * the whole foreground process group, does not reach it directly (it
 * would otherwise inherit this process's group). The only way ffmpeg
 * should learn recording is over is a clean EOF on its stdin pipe, which
 * is what happens once this process's own SIGINT handler (see
 * on_stop_signal()) stops the capture loop and closes it - a SIGINT
 * landing on ffmpeg itself at some uncoordinated moment produced a
 * moov-atom-less, truncated MP4 in real (Ctrl-C in a terminal) use, a
 * failure `kill -INT` on just this process's PID during development
 * never exercised. */
static void
detach_from_terminal (gpointer user_data)
{
  setpgid (0, 0);
}

static GPid
spawn_ffmpeg (const char *output_path, uint32_t width, uint32_t height,
             uint32_t fps, const char *pix_fmt, int *stdin_fd)
{
  g_autofree char *video_size = g_strdup_printf ("%ux%u", width, height);
  g_autofree char *fps_str = g_strdup_printf ("%u", fps);
  const char *argv[] = {
    "ffmpeg", "-hide_banner", "-loglevel", "warning", "-nostats", "-y",
    "-f", "rawvideo", "-pix_fmt", pix_fmt, "-video_size", video_size,
    "-framerate", fps_str, "-i", "pipe:0",
    "-pix_fmt", "yuv420p", "-c:v", "libx264", "-preset", "veryfast", "-crf", "23",
    "-movflags", "+faststart",
    output_path,
    NULL,
  };
  g_autoptr (GError) error = NULL;
  GPid pid = 0;

  if (!g_spawn_async_with_pipes (NULL, (char **) argv, NULL, G_SPAWN_SEARCH_PATH,
                                 detach_from_terminal, NULL,
                                 &pid, stdin_fd, NULL, NULL, &error))
    {
      g_printerr ("cannot start ffmpeg: %s\n", error->message);
      return 0;
    }

  return pid;
}

/* write() can return short, and a signal arriving mid-write is routine
 * here (that is how recording gets stopped) - so this is not the usual
 * "just call write() once" case. */
static gboolean
write_all (int fd, const guchar *data, size_t len)
{
  while (len > 0)
    {
      ssize_t n = write (fd, data, len);

      if (n < 0)
        {
          if (errno == EINTR)
            continue;
          return FALSE;
        }

      data += n;
      len -= (size_t) n;
    }

  return TRUE;
}

/* The captured buffer's stride can be wider than width * bytes-per-pixel
 * (compositor-side row alignment); ffmpeg's rawvideo demuxer assumes
 * tightly packed rows, so pad bytes have to be dropped per row rather
 * than writing the buffer to ffmpeg in one shot. */
static gboolean
write_frame (int fd, Recorder *rec)
{
  size_t row_bytes = (size_t) rec->width * 4;

  for (uint32_t y = 0; y < rec->height; y++)
    {
      const guchar *row = (const guchar *) rec->data + (size_t) y * rec->stride;

      if (!write_all (fd, row, row_bytes))
        return FALSE;
    }

  return TRUE;
}

int
main (int argc, char *argv[])
{
  g_autofree char *output_path = NULL;
  g_autofree char *wayland_display_owned = NULL;
  int duration_seconds = 0;
  int fps = DEFAULT_FPS;
  struct wl_display *display;
  struct wl_registry *registry;
  Recorder rec = { 0 };
  const char *pix_fmt;
  int ffmpeg_stdin = -1;
  GPid ffmpeg_pid;
  int64_t start_time, next_due, frame_interval;
  guint frame_count = 0;
  int status;

  for (int i = 1; i < argc; i++)
    {
      if ((g_strcmp0 (argv[i], "-o") == 0 || g_strcmp0 (argv[i], "--output") == 0) && i + 1 < argc)
        output_path = g_strdup (argv[++i]);
      else if ((g_strcmp0 (argv[i], "-d") == 0 || g_strcmp0 (argv[i], "--duration") == 0) && i + 1 < argc)
        duration_seconds = atoi (argv[++i]);
      else if ((g_strcmp0 (argv[i], "-r") == 0 || g_strcmp0 (argv[i], "--fps") == 0) && i + 1 < argc)
        fps = atoi (argv[++i]);
      else if (g_strcmp0 (argv[i], "-h") == 0 || g_strcmp0 (argv[i], "--help") == 0)
        {
          g_print ("Usage: %s [-o FILE] [-d SECONDS] [-r FPS] [FILE]\n"
                   "Records the handheld's screen to an MP4 until Ctrl-C or -d elapses.\n"
                   "  -o, --output FILE     output path (default: handheld-demo-<timestamp>.mp4)\n"
                   "  -d, --duration SECS   stop automatically after this many seconds\n"
                   "  -r, --fps FPS         capture rate (default: %d)\n",
                   argv[0], DEFAULT_FPS);
          return 0;
        }
      else if (argv[i][0] != '-' && output_path == NULL)
        output_path = g_strdup (argv[i]);
    }

  if (output_path == NULL)
    {
      g_autoptr (GDateTime) now = g_date_time_new_now_local ();
      g_autofree char *stamp = g_date_time_format (now, "%Y%m%d-%H%M%S");
      output_path = g_strdup_printf ("handheld-demo-%s.mp4", stamp);
    }

  if (fps <= 0)
    {
      g_printerr ("fps must be positive\n");
      return 1;
    }

  if (g_find_program_in_path ("ffmpeg") == NULL)
    {
      g_printerr ("ffmpeg not found. Install it first, e.g.:\n"
                  "  sudo apt install ffmpeg\n");
      return 1;
    }

  if (g_getenv ("WAYLAND_DISPLAY") == NULL)
    {
      wayland_display_owned = find_wayland_display ();
      if (wayland_display_owned == NULL)
        {
          g_printerr ("WAYLAND_DISPLAY is not set and could not be guessed.\n"
                      "Run this as the user with the handheld session open, or set\n"
                      "WAYLAND_DISPLAY yourself (see /run/user/<uid>/wayland-*).\n");
          return 1;
        }
      g_printerr ("WAYLAND_DISPLAY not set; using %s\n", wayland_display_owned);
      g_setenv ("WAYLAND_DISPLAY", wayland_display_owned, TRUE);
    }

  display = wl_display_connect (NULL);
  if (display == NULL)
    {
      g_printerr ("cannot connect to a Wayland display (is WAYLAND_DISPLAY set?)\n");
      return 1;
    }

  registry = wl_display_get_registry (display);
  wl_registry_add_listener (registry, &registry_listener, &rec);
  wl_display_roundtrip (display);

  if (rec.screencopy == NULL)
    {
      g_printerr ("compositor does not offer zwlr_screencopy_manager_v1.\n"
                  "Start it with --add-wayland-extensions=zwlr_screencopy_manager_v1\n");
      return 1;
    }

  if (rec.shm == NULL || rec.output == NULL)
    {
      g_printerr ("compositor did not advertise wl_shm and wl_output\n");
      return 1;
    }

  signal (SIGINT, on_stop_signal);
  signal (SIGTERM, on_stop_signal);

  /* Capture one frame up front just to learn the pixel format, before
   * spawning ffmpeg (which needs it on its own command line). */
  {
    struct zwlr_screencopy_frame_v1 *frame =
      zwlr_screencopy_manager_v1_capture_output (rec.screencopy, 0, rec.output);

    zwlr_screencopy_frame_v1_add_listener (frame, &frame_listener, &rec);
    if (!dispatch_until_frame_done (display, &rec) || rec.failed)
      {
        g_printerr ("initial screen capture failed\n");
        zwlr_screencopy_frame_v1_destroy (frame);
        return 1;
      }
    zwlr_screencopy_frame_v1_destroy (frame);
  }

  pix_fmt = ffmpeg_pix_fmt (rec.format);
  if (pix_fmt == NULL)
    {
      g_printerr ("unsupported pixel format 0x%08x\n", rec.format);
      return 1;
    }

  ffmpeg_pid = spawn_ffmpeg (output_path, rec.width, rec.height, (uint32_t) fps, pix_fmt,
                             &ffmpeg_stdin);
  if (ffmpeg_pid == 0)
    return 1;

  if (!write_frame (ffmpeg_stdin, &rec))
    {
      g_printerr ("failed writing to ffmpeg\n");
      goto finish;
    }
  frame_count++;

  g_printerr ("recording %ux%u at %d fps to %s%s - Ctrl-C to stop\n",
             rec.width, rec.height, fps, output_path,
             duration_seconds > 0 ? " (auto-stops)" : "");

  start_time = g_get_monotonic_time ();
  frame_interval = G_USEC_PER_SEC / fps;
  next_due = start_time + frame_interval;

  while (!stop_requested)
    {
      struct zwlr_screencopy_frame_v1 *frame;
      int64_t now;

      if (duration_seconds > 0 &&
          g_get_monotonic_time () - start_time >= (int64_t) duration_seconds * G_USEC_PER_SEC)
        break;

      now = g_get_monotonic_time ();
      if (now < next_due)
        g_usleep ((gulong) (next_due - now));
      next_due += frame_interval;

      rec.ready = FALSE;
      rec.failed = FALSE;
      frame = zwlr_screencopy_manager_v1_capture_output (rec.screencopy, 0, rec.output);
      zwlr_screencopy_frame_v1_add_listener (frame, &frame_listener, &rec);

      if (!dispatch_until_frame_done (display, &rec))
        {
          zwlr_screencopy_frame_v1_destroy (frame);
          break;   /* stop_requested, or the compositor connection died */
        }

      if (rec.failed)
        {
          g_printerr ("dropped a frame (compositor reported failure)\n");
          zwlr_screencopy_frame_v1_destroy (frame);
          continue;
        }

      if (!write_frame (ffmpeg_stdin, &rec))
        {
          g_printerr ("failed writing to ffmpeg\n");
          zwlr_screencopy_frame_v1_destroy (frame);
          break;
        }
      frame_count++;

      zwlr_screencopy_frame_v1_destroy (frame);
    }

finish:
  /* EOF tells ffmpeg to finish encoding and finalize the file (write the
   * moov atom, etc.) - waitpid() lets that actually happen before this
   * process, and the ssh command that ran it, exits. */
  close (ffmpeg_stdin);
  waitpid (ffmpeg_pid, &status, 0);

  if (rec.data != NULL)
    munmap (rec.data, rec.size);
  wl_display_disconnect (display);

  if (!WIFEXITED (status) || WEXITSTATUS (status) != 0)
    {
      g_printerr ("ffmpeg exited abnormally; %s may be incomplete\n", output_path);
      return 1;
    }

  g_printerr ("wrote %s (%u frames, ~%.1fs)\n", output_path, frame_count,
             (double) frame_count / fps);

  return 0;
}
