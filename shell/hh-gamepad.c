/*
 * Ubuntu Handheld Shell - game controller input
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-gamepad.h"
#include "hh-gamepad-private.h"

#include <errno.h>
#include <fcntl.h>
#include <gio/gio.h>
#include <glib-unix.h>
#include <linux/input.h>
#include <math.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

#define DEVICE_DIR "/dev/input"

/* USB/Bluetooth vendor ID Sony ships on every DualShock/DualSense pad,
 * reported identically over both transports. Anything else (Microsoft,
 * unrecognised third parties, ...) is treated as Xbox-style - see
 * HhPadKind. */
#define VENDOR_SONY 0x054c

/* Directional auto-repeat, tuned to feel like a console UI rather than a
 * text cursor: deliberate first step, brisk once you are holding it. */
#define REPEAT_DELAY_MS  380
#define REPEAT_PERIOD_MS 110

/* Fraction of the left stick's half-range that counts as centre for the
 * analog pointer reading (see axis_analog()). */
#define POINTER_DEADZONE 0.20

/* Pointer pump: how often we turn "stick is pushed this far" into a cursor
 * move, and how fast full deflection moves it. */
#define POINTER_TICK_MS        16
#define POINTER_MAX_PX_PER_TICK 18.0

#define LONG_BITS (sizeof (unsigned long) * 8)
#define NBITS(x)  ((((x) - 1) / LONG_BITS) + 1)

static inline gboolean
test_bit (int bit, const unsigned long *array)
{
  return (array[bit / LONG_BITS] >> (bit % LONG_BITS)) & 1UL;
}

typedef struct
{
  HhGamepad *pad;
  char      *path;
  int        fd;
  guint      source;

  struct input_absinfo abs_x;
  struct input_absinfo abs_y;
  gboolean             has_abs_x;
  gboolean             has_abs_y;

  HhPadKind kind;

  /* Latest hat (d-pad) position, in {-1, 0, 1}. The sole driver of
   * HH_PAD_UP/DOWN/LEFT/RIGHT - see update_direction(). */
  int hat_x, hat_y;

  /* Continuous left-stick position after POINTER_DEADZONE, each in [-1, 1].
   * Drives analog pointer motion instead. */
  double stick_ax, stick_ay;

  /* The direction currently being auto-repeated. */
  HhPadButton repeating;
  guint       repeat_source;
} HhDevice;

struct _HhGamepad
{
  GObject parent_instance;

  GPtrArray    *devices;      /* of HhDevice*, owned */
  HhDevice     *primary;      /* whichever device drives get_kind(), or NULL; borrowed */
  GFileMonitor *dir_monitor;
  gboolean      grabbed;
  guint         rescan_source;

  /* Runs at POINTER_TICK_MS while any device's stick is off-centre, turning
   * position into motion. Shared across devices rather than per-device:
   * two controllers nudging the same pointer is a feature, not a conflict. */
  guint         pointer_pump_source;
};

G_DEFINE_FINAL_TYPE (HhGamepad, hh_gamepad, G_TYPE_OBJECT)

enum
{
  SIGNAL_BUTTON,
  SIGNAL_STICK_MOTION,
  SIGNAL_DEVICES_CHANGED,
  SIGNAL_KIND_CHANGED,
  N_SIGNALS
};

static guint signals[N_SIGNALS];

const char *
hh_pad_button_to_string (HhPadButton button)
{
  switch (button)
    {
    case HH_PAD_UP:     return "up";
    case HH_PAD_DOWN:   return "down";
    case HH_PAD_LEFT:   return "left";
    case HH_PAD_RIGHT:  return "right";
    case HH_PAD_A:      return "a";
    case HH_PAD_B:      return "b";
    case HH_PAD_X:      return "x";
    case HH_PAD_Y:      return "y";
    case HH_PAD_L1:     return "l1";
    case HH_PAD_R1:     return "r1";
    case HH_PAD_START:  return "start";
    case HH_PAD_SELECT: return "select";
    case HH_PAD_GUIDE:  return "guide";
    case HH_PAD_STICK_CLICK: return "stick-click";
    case HH_PAD_NONE:
    default:            return "none";
    }
}

static void device_free (HhDevice *device);

/* ------------------------------------------------------------- emission */

static void
emit_button (HhGamepad *self, HhPadButton button, gboolean pressed)
{
  g_signal_emit (self, signals[SIGNAL_BUTTON], 0, (int) button, pressed);
}

static HhPadKind
current_kind (HhGamepad *self)
{
  return self->primary != NULL ? self->primary->kind : HH_PAD_KIND_XBOX;
}

/* Newest-connected wins immediately (swapping controllers needs no button
 * press to take effect); whichever device is actually used next then wins
 * back over it if more than one stays connected. Only emits when the answer
 * actually changes, so on-screen hints are not rebuilt on every event. */
static void
set_primary (HhGamepad *self, HhDevice *device, HhPadKind old_kind)
{
  self->primary = device;

  if (current_kind (self) != old_kind)
    g_signal_emit (self, signals[SIGNAL_KIND_CHANGED], 0);
}

static gboolean
on_repeat (gpointer user_data)
{
  HhDevice *device = user_data;

  emit_button (device->pad, device->repeating, TRUE);

  return G_SOURCE_CONTINUE;
}

static gboolean
on_repeat_delay (gpointer user_data)
{
  HhDevice *device = user_data;

  emit_button (device->pad, device->repeating, TRUE);
  device->repeat_source = g_timeout_add (REPEAT_PERIOD_MS, on_repeat, device);

  return G_SOURCE_REMOVE;
}

static void
stop_repeat (HhDevice *device)
{
  g_clear_handle_id (&device->repeat_source, g_source_remove);
  device->repeating = HH_PAD_NONE;
}

static void
start_repeat (HhDevice *device, HhPadButton button)
{
  stop_repeat (device);

  device->repeating = button;
  emit_button (device->pad, button, TRUE);
  device->repeat_source = g_timeout_add (REPEAT_DELAY_MS, on_repeat_delay, device);
}

/* Vertical wins ties: grids are taller than they are wide to navigate. */
HhPadButton
hat_direction (int x, int y)
{
  if (y < 0)
    return HH_PAD_UP;
  if (y > 0)
    return HH_PAD_DOWN;
  if (x < 0)
    return HH_PAD_LEFT;
  if (x > 0)
    return HH_PAD_RIGHT;
  return HH_PAD_NONE;
}

/* The d-pad alone drives discrete UI/keyboard-style navigation now; the
 * stick is an analog pointer instead (see stick_ax/ay and the pointer pump
 * below), everywhere including the shell's own launcher and switcher. */
static void
update_direction (HhDevice *device)
{
  HhPadButton button = hat_direction (device->hat_x, device->hat_y);

  if (button == device->repeating)
    return;

  if (button == HH_PAD_NONE)
    {
      if (device->repeating != HH_PAD_NONE)
        emit_button (device->pad, device->repeating, FALSE);
      stop_repeat (device);
      return;
    }

  if (device->repeating != HH_PAD_NONE)
    emit_button (device->pad, device->repeating, FALSE);

  start_repeat (device, button);
}

/* [-1, 1], zero within POINTER_DEADZONE, rescaled past it so the deadzone
 * edge reads as 0 rather than a sudden jump to some nonzero value. */
double
axis_analog (const struct input_absinfo *info, int value)
{
  double centre = (info->maximum + info->minimum) / 2.0;
  double half = (info->maximum - info->minimum) / 2.0;
  double normalised;

  if (half <= 0)
    return 0;

  normalised = (value - centre) / half;

  if (fabs (normalised) < POINTER_DEADZONE)
    return 0;

  return CLAMP ((normalised - copysign (POINTER_DEADZONE, normalised)) / (1.0 - POINTER_DEADZONE),
                -1.0, 1.0);
}

/* Sums every device's stick into one pointer motion, so two controllers
 * nudging it at once just adds up rather than fighting. */
static gboolean
on_pointer_pump (gpointer user_data)
{
  HhGamepad *self = user_data;
  double dx = 0, dy = 0;
  gboolean any_active = FALSE;

  for (guint i = 0; i < self->devices->len; i++)
    {
      HhDevice *device = g_ptr_array_index (self->devices, i);

      dx += device->stick_ax;
      dy += device->stick_ay;

      if (device->stick_ax != 0 || device->stick_ay != 0)
        any_active = TRUE;
    }

  if (dx != 0 || dy != 0)
    g_signal_emit (self, signals[SIGNAL_STICK_MOTION], 0,
                  dx * POINTER_MAX_PX_PER_TICK, dy * POINTER_MAX_PX_PER_TICK);

  if (!any_active)
    {
      self->pointer_pump_source = 0;
      return G_SOURCE_REMOVE;
    }

  return G_SOURCE_CONTINUE;
}

static void
update_stick_analog (HhDevice *device)
{
  HhGamepad *self = device->pad;

  if ((device->stick_ax != 0 || device->stick_ay != 0) && self->pointer_pump_source == 0)
    self->pointer_pump_source = g_timeout_add (POINTER_TICK_MS, on_pointer_pump, self);
}

HhPadButton
button_for_key (guint16 code)
{
  switch (code)
    {
    /* The kernel's HID and xpad drivers already normalise face buttons to
     * these codes, so no per-controller mapping table is needed. */
    case BTN_SOUTH:  return HH_PAD_A;
    case BTN_EAST:   return HH_PAD_B;
    case BTN_WEST:   return HH_PAD_X;
    case BTN_NORTH:  return HH_PAD_Y;
    case BTN_TL:     return HH_PAD_L1;
    case BTN_TR:     return HH_PAD_R1;
    case BTN_START:  return HH_PAD_START;
    case BTN_SELECT: return HH_PAD_SELECT;
    case BTN_MODE:   return HH_PAD_GUIDE;
    case BTN_THUMBL: return HH_PAD_STICK_CLICK;

    /* Some pads report the d-pad as buttons rather than a hat. */
    case BTN_DPAD_UP:    return HH_PAD_UP;
    case BTN_DPAD_DOWN:  return HH_PAD_DOWN;
    case BTN_DPAD_LEFT:  return HH_PAD_LEFT;
    case BTN_DPAD_RIGHT: return HH_PAD_RIGHT;

    default: return HH_PAD_NONE;
    }
}

static void
handle_event (HhDevice *device, const struct input_event *event)
{
  if (device->pad->primary != device)
    set_primary (device->pad, device, current_kind (device->pad));

  if (event->type == EV_KEY)
    {
      HhPadButton button = button_for_key (event->code);

      if (button == HH_PAD_NONE)
        return;

      /* value 2 is the kernel's own key repeat; the shell does its own. */
      if (event->value == 2)
        return;

      switch (button)
        {
        case HH_PAD_UP:
          device->hat_y = event->value ? -1 : 0;
          update_direction (device);
          break;
        case HH_PAD_DOWN:
          device->hat_y = event->value ? 1 : 0;
          update_direction (device);
          break;
        case HH_PAD_LEFT:
          device->hat_x = event->value ? -1 : 0;
          update_direction (device);
          break;
        case HH_PAD_RIGHT:
          device->hat_x = event->value ? 1 : 0;
          update_direction (device);
          break;
        default:
          emit_button (device->pad, button, event->value != 0);
          break;
        }

      return;
    }

  if (event->type != EV_ABS)
    return;

  switch (event->code)
    {
    case ABS_X:
      if (device->has_abs_x)
        {
          device->stick_ax = axis_analog (&device->abs_x, event->value);
          update_stick_analog (device);
        }
      break;

    case ABS_Y:
      if (device->has_abs_y)
        {
          device->stick_ay = axis_analog (&device->abs_y, event->value);
          update_stick_analog (device);
        }
      break;

    case ABS_HAT0X:
      device->hat_x = event->value > 0 ? 1 : (event->value < 0 ? -1 : 0);
      update_direction (device);
      break;

    case ABS_HAT0Y:
      device->hat_y = event->value > 0 ? 1 : (event->value < 0 ? -1 : 0);
      update_direction (device);
      break;

    default:
      break;
    }
}

static gboolean
on_readable (gint fd, GIOCondition condition, gpointer user_data)
{
  HhDevice *device = user_data;
  struct input_event events[32];

  if (condition & (G_IO_ERR | G_IO_HUP | G_IO_NVAL))
    goto unplugged;

  for (;;)
    {
      gssize n = read (fd, events, sizeof (events));

      if (n > 0)
        {
          gsize count = (gsize) n / sizeof (struct input_event);
          for (gsize i = 0; i < count; i++)
            handle_event (device, &events[i]);
          continue;
        }

      if (n < 0 && errno == EINTR)
        continue;

      if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))
        return G_SOURCE_CONTINUE;

      goto unplugged;
    }

unplugged:
  {
    HhGamepad *pad = device->pad;
    gboolean was_primary = (pad->primary == device);
    HhPadKind old_kind = current_kind (pad);

    g_debug ("controller disconnected: %s", device->path);
    device->source = 0;

    /* device is about to be freed by the g_ptr_array_remove() below; drop
     * the dangling reference before that happens rather than after. */
    if (was_primary)
      pad->primary = NULL;

    g_ptr_array_remove (pad->devices, device);

    if (was_primary)
      set_primary (pad, pad->devices->len > 0
                        ? g_ptr_array_index (pad->devices, pad->devices->len - 1)
                        : NULL,
                   old_kind);

    g_signal_emit (pad, signals[SIGNAL_DEVICES_CHANGED], 0);

    return G_SOURCE_REMOVE;
  }
}

/* --------------------------------------------------------- device setup */

gboolean
bits_look_like_gamepad (const unsigned long *keys, const unsigned long *abs)
{
  /* BTN_SOUTH is what the kernel uses to mark a device as a gamepad, and it
   * is what distinguishes one from a keyboard, tablet or touchpad. */
  if (!test_bit (BTN_SOUTH, keys))
    return FALSE;

  /* Require some analogue or hat axis so we do not pick up, say, a remote. */
  return test_bit (ABS_X, abs) || test_bit (ABS_HAT0X, abs);
}

static gboolean
looks_like_a_gamepad (int fd)
{
  unsigned long keys[NBITS (KEY_MAX)];
  unsigned long abs[NBITS (ABS_MAX)];

  memset (keys, 0, sizeof (keys));
  memset (abs, 0, sizeof (abs));

  if (ioctl (fd, EVIOCGBIT (EV_KEY, sizeof (keys)), keys) < 0)
    return FALSE;
  if (ioctl (fd, EVIOCGBIT (EV_ABS, sizeof (abs)), abs) < 0)
    return FALSE;

  return bits_look_like_gamepad (keys, abs);
}

static gboolean
already_open (HhGamepad *self, const char *path)
{
  for (guint i = 0; i < self->devices->len; i++)
    {
      HhDevice *device = g_ptr_array_index (self->devices, i);
      if (g_strcmp0 (device->path, path) == 0)
        return TRUE;
    }

  return FALSE;
}

static void
try_open_device (HhGamepad *self, const char *path)
{
  HhDevice *device;
  char name[256] = "unknown";
  int fd;

  if (already_open (self, path))
    return;

  fd = open (path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
  if (fd < 0)
    {
      /* EACCES is normal for devices this session does not own. */
      if (errno != EACCES && errno != ENOENT)
        g_debug ("cannot open %s: %s", path, g_strerror (errno));
      return;
    }

  if (!looks_like_a_gamepad (fd))
    {
      close (fd);
      return;
    }

  if (ioctl (fd, EVIOCGNAME (sizeof (name)), name) < 0)
    g_strlcpy (name, "unknown", sizeof (name));

  device = g_new0 (HhDevice, 1);
  device->pad = self;
  device->path = g_strdup (path);
  device->fd = fd;

  device->has_abs_x = ioctl (fd, EVIOCGABS (ABS_X), &device->abs_x) == 0;
  device->has_abs_y = ioctl (fd, EVIOCGABS (ABS_Y), &device->abs_y) == 0;

  device->kind = HH_PAD_KIND_XBOX;
  {
    struct input_id id;

    if (ioctl (fd, EVIOCGID, &id) == 0 && id.vendor == VENDOR_SONY)
      device->kind = HH_PAD_KIND_PLAYSTATION;
  }

  if (self->grabbed)
    ioctl (fd, EVIOCGRAB, 1);

  device->source = g_unix_fd_add (fd, G_IO_IN | G_IO_ERR | G_IO_HUP, on_readable, device);

  g_ptr_array_add (self->devices, device);
  g_message ("controller connected: %s (%s)", name, path);

  /* Newest connection wins immediately, so swapping controllers relabels
   * the hints without needing a button press first. */
  set_primary (self, device, current_kind (self));

  g_signal_emit (self, signals[SIGNAL_DEVICES_CHANGED], 0);
}

static void
device_free (HhDevice *device)
{
  stop_repeat (device);
  g_clear_handle_id (&device->source, g_source_remove);

  if (device->fd >= 0)
    {
      ioctl (device->fd, EVIOCGRAB, 0);
      close (device->fd);
    }

  g_free (device->path);
  g_free (device);
}

static void
scan_devices (HhGamepad *self)
{
  g_autoptr (GError) error = NULL;
  g_autoptr (GDir) dir = g_dir_open (DEVICE_DIR, 0, &error);
  const char *entry;

  if (dir == NULL)
    {
      g_warning ("cannot scan %s for controllers: %s", DEVICE_DIR, error->message);
      return;
    }

  while ((entry = g_dir_read_name (dir)) != NULL)
    {
      g_autofree char *path = NULL;

      if (!g_str_has_prefix (entry, "event"))
        continue;

      path = g_build_filename (DEVICE_DIR, entry, NULL);
      try_open_device (self, path);
    }
}

static gboolean
rescan_idle (gpointer user_data)
{
  HhGamepad *self = user_data;

  self->rescan_source = 0;
  scan_devices (self);

  return G_SOURCE_REMOVE;
}

static void
on_device_dir_changed (GFileMonitor      *monitor,
                       GFile             *file,
                       GFile             *other,
                       GFileMonitorEvent  event,
                       gpointer           user_data)
{
  HhGamepad *self = user_data;

  if (event != G_FILE_MONITOR_EVENT_CREATED)
    return;

  /* udev applies the seat ACL just after the node appears, so opening it
   * immediately would fail with EACCES. */
  if (self->rescan_source == 0)
    self->rescan_source = g_timeout_add (300, rescan_idle, self);
}

/* ------------------------------------------------------------ lifecycle */

static void
hh_gamepad_finalize (GObject *object)
{
  HhGamepad *self = HH_GAMEPAD (object);

  g_clear_handle_id (&self->rescan_source, g_source_remove);
  g_clear_handle_id (&self->pointer_pump_source, g_source_remove);
  g_clear_object (&self->dir_monitor);
  g_clear_pointer (&self->devices, g_ptr_array_unref);

  G_OBJECT_CLASS (hh_gamepad_parent_class)->finalize (object);
}

static void
hh_gamepad_class_init (HhGamepadClass *klass)
{
  G_OBJECT_CLASS (klass)->finalize = hh_gamepad_finalize;

  /**
   * HhGamepad::button:
   * @button: an #HhPadButton, passed as int for signal marshalling
   * @pressed: %TRUE on press (including auto-repeat), %FALSE on release
   */
  signals[SIGNAL_BUTTON] =
    g_signal_new ("button", HH_TYPE_GAMEPAD, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 2, G_TYPE_INT, G_TYPE_BOOLEAN);

  /**
   * HhGamepad::stick-motion:
   * @dx: pointer displacement on the x-axis, in pixels, this tick
   * @dy: pointer displacement on the y-axis, in pixels, this tick
   *
   * Emitted at a steady tick rate while the left stick is pushed past
   * POINTER_DEADZONE, for driving an on-screen pointer. The d-pad does not
   * feed this: it drives ::button's HH_PAD_UP/DOWN/LEFT/RIGHT instead, for
   * discrete UI/keyboard-style navigation.
   */
  signals[SIGNAL_STICK_MOTION] =
    g_signal_new ("stick-motion", HH_TYPE_GAMEPAD, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 2, G_TYPE_DOUBLE, G_TYPE_DOUBLE);

  signals[SIGNAL_DEVICES_CHANGED] =
    g_signal_new ("devices-changed", HH_TYPE_GAMEPAD, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 0);

  signals[SIGNAL_KIND_CHANGED] =
    g_signal_new ("kind-changed", HH_TYPE_GAMEPAD, G_SIGNAL_RUN_LAST, 0, NULL, NULL, NULL,
                  G_TYPE_NONE, 0);
}

static void
hh_gamepad_init (HhGamepad *self)
{
  self->devices = g_ptr_array_new_with_free_func ((GDestroyNotify) device_free);
}

HhGamepad *
hh_gamepad_new (void)
{
  HhGamepad *self = g_object_new (HH_TYPE_GAMEPAD, NULL);
  g_autoptr (GError) error = NULL;
  g_autoptr (GFile) dir = g_file_new_for_path (DEVICE_DIR);

  self->dir_monitor = g_file_monitor_directory (dir, G_FILE_MONITOR_NONE, NULL, &error);
  if (self->dir_monitor == NULL)
    g_warning ("controller hotplug unavailable: %s", error->message);
  else
    g_signal_connect (self->dir_monitor, "changed",
                      G_CALLBACK (on_device_dir_changed), self);

  scan_devices (self);

  if (self->devices->len == 0)
    g_message ("no game controllers found; keyboard navigation is still available");

  return self;
}

void
hh_gamepad_set_grabbed (HhGamepad *self, gboolean grabbed)
{
  g_return_if_fail (HH_IS_GAMEPAD (self));

  grabbed = !!grabbed;
  if (self->grabbed == grabbed)
    return;

  self->grabbed = grabbed;

  for (guint i = 0; i < self->devices->len; i++)
    {
      HhDevice *device = g_ptr_array_index (self->devices, i);

      if (ioctl (device->fd, EVIOCGRAB, grabbed ? 1 : 0) < 0)
        g_debug ("cannot %s %s: %s", grabbed ? "grab" : "ungrab",
                 device->path, g_strerror (errno));

      /* A grab change loses any held direction; forget it so the launcher
       * does not scroll forever after the overlay opens. */
      if (device->repeating != HH_PAD_NONE)
        {
          emit_button (self, device->repeating, FALSE);
          stop_repeat (device);
        }
      device->hat_x = device->hat_y = 0;
      device->stick_ax = device->stick_ay = 0;
    }

  /* Same idea for the pointer: do not leave it drifting from a stick that
   * was held over when the grab (and whatever owned the pointer) changed. */
  g_clear_handle_id (&self->pointer_pump_source, g_source_remove);
}

gboolean
hh_gamepad_get_grabbed (HhGamepad *self)
{
  g_return_val_if_fail (HH_IS_GAMEPAD (self), FALSE);
  return self->grabbed;
}

guint
hh_gamepad_get_n_devices (HhGamepad *self)
{
  g_return_val_if_fail (HH_IS_GAMEPAD (self), 0);
  return self->devices->len;
}

HhPadKind
hh_gamepad_get_kind (HhGamepad *self)
{
  g_return_val_if_fail (HH_IS_GAMEPAD (self), HH_PAD_KIND_XBOX);
  return current_kind (self);
}
