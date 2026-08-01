/*
 * Ubuntu Handheld Shell - launcher and task switcher
 *
 * A layer-shell client for the handheld compositor. It owns two surfaces:
 * a wallpaper on the background layer, and an overlay carrying the launcher
 * and the task switcher. The overlay is unmapped while a game is playing, so
 * the game really does own the whole screen.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-app-catalog.h"
#include "hh-bluetooth-manager.h"
#include "hh-gamepad.h"
#include "hh-ipc.h"
#include "hh-network-info.h"
#include "hh-osk.h"
#include "hh-settings.h"
#include "hh-status.h"
#include "hh-toplevels.h"
#include "hh-vkbd.h"
#include "hh-vpointer.h"

#include <adwaita.h>
#include <gio/gdesktopappinfo.h>
#include <gtk4-layer-shell.h>
#include <gtk/gtk.h>
#include <linux/input-event-codes.h>
#include <signal.h>
#include <unistd.h>

#define SETTINGS_SCHEMA "com.ubuntu.HandheldShell"

/* Ubuntu 26.04 "Resolute Raccoon" dark wallpaper. */
#define FALLBACK_WALLPAPER "/usr/share/backgrounds/ubuntu-wallpaper-d.png"

/* How long the guide button must be held before it means "switch apps"
 * rather than "go home". */
#define GUIDE_HOLD_MS 380

/* Give up on the "Starting…" state if the app never maps a window. */
#define LAUNCH_TIMEOUT_MS 20000

/* How long the stick-driven pointer sits still before it tucks itself away -
 * see park_pointer_offscreen() and on_stick_motion(). */
#define POINTER_IDLE_HIDE_MS 3000

#define ICON_SIZE      88
#define SWITCH_ICON_SIZE 72

typedef enum
{
  HH_VIEW_HOME,
  HH_VIEW_SWITCHER,
  HH_VIEW_SETTINGS,
} HhView;

typedef struct
{
  AdwApplication    *application;

  HhAppCatalog       *catalog;
  HhGamepad          *gamepad;
  HhToplevelManager  *toplevels;
  HhIpc              *ipc;
  HhVkbd             *vkbd;
  HhVpointer         *vpointer;
  GSettings          *settings;
  HhBluetoothManager *bluetooth;  /* shared between the top-bar status area
                                    * and Settings > Bluetooth - it registers
                                    * a process-wide D-Bus pairing agent at a
                                    * fixed path, so a second instance in the
                                    * same process fails to export it. */

  /* Desktop-file ID -> PID (GINT_TO_POINTER) of apps this shell itself
   * launched, each started in its own session via setsid(). Lets a close
   * that a game never acknowledges fall back to killpg(). Owned. */
  GHashTable        *launch_pids;

  /* Desktop-file IDs (see native-gamepad.list) of apps with native gamepad
   * support (such as Steam). By default, all other apps receive D-pad -> Arrow,
   * A -> Enter, and left-stick pointer emulation. Owned. */
  GHashTable        *native_gamepad_ids;

  /* The evdev keycode the shell itself is currently holding down via the
   * virtual keyboard, or 0. Tracked so a direction release is forwarded
   * even if the launcher opened (and overlay_visible flipped true) while
   * the stick was still held, instead of leaving the key stuck down. */
  guint16            passthrough_keycode;

  /* Current stick-driven pointer position, in output pixels. There is no
   * on-screen glyph of our own for this: it relies entirely on the
   * compositor's own cursor (see MIR_SERVER_CURSOR in session.conf), which
   * only ever draws once real pointer motion arrives - i.e. exactly when
   * pointer_context_active() has already let a motion through. */
  double      pointer_x, pointer_y;

  /* Set on every real stick motion, cleared (and the pointer parked - see
   * park_pointer_offscreen()) once it has sat still for POINTER_IDLE_HIDE_MS. */
  guint       pointer_idle_source;

  GtkWindow  *background_window;
  GtkWindow  *overlay_window;
  GtkWindow  *osk_window;
  HhOsk      *osk;
  gboolean    osk_visible;
  HhSettings *settings_page;

  GtkStack   *stack;
  GtkWidget  *app_grid;
  GtkWidget  *grid_scroller;
  GtkWidget  *empty_state;
  GtkWidget  *source_label;
  GtkWidget  *y_hint_label;
  GtkWidget  *shoulder_hint_label;  /* the switcher's combined "LB/RB"/"L1/R1" hint */
  GPtrArray  *hint_glyphs;    /* of HintGlyph*, owned - every per-button on-screen hint,
                               * relabelled together when the controller kind changes */
  GtkWidget  *settings_button;
  GtkWidget  *power_button;
  GtkWidget  *power_popover;
  GtkWidget  *reboot_button;
  GtkWidget  *poweroff_button;

  GtkWidget  *switcher_strip;
  GtkWidget  *switcher_scroller;
  GtkWidget  *switcher_empty;
  GPtrArray  *switcher_cards;   /* of GtkWidget*, unowned */
  guint       switcher_index;

  GtkWidget  *launch_banner;
  GtkWidget  *launch_label;
  guint       launch_timeout;

  /* The card currently carrying the selection highlight. Tracked explicitly
   * rather than left to CSS :focus, which GTK only paints once it decides
   * focus became "visible" through keyboard use. */
  GtkWidget  *selected_card;

  HhView      view;
  gboolean    overlay_visible;
  gboolean    apps_running;

  guint       guide_hold_source;
  gboolean    guide_handled;

  guint       favorite_hold_source;
  gboolean    favorite_held;
} HhShell;

static void show_overlay (HhShell *shell, HhView view);
static void hide_overlay (HhShell *shell);
static void hide_osk (HhShell *shell);
static void rebuild_app_grid (HhShell *shell);
static void rebuild_switcher (HhShell *shell);
static void update_running_badges (HhShell *shell);
static void force_close_toplevel (HhShell *shell, HhToplevel *toplevel);
static gboolean pointer_context_active (HhShell *shell);
static void park_pointer_offscreen (HhShell *shell);

/* ------------------------------------------------------------ wallpaper */

/* Prefer an explicit shell setting, then the desktop-wide GNOME background,
 * then the wallpaper the distro ships. */
static char *
resolve_wallpaper_path (HhShell *shell)
{
  GSettingsSchemaSource *source;
  g_autoptr (GSettingsSchema) schema = NULL;

  if (shell->settings != NULL)
    {
      g_autofree char *uri = g_settings_get_string (shell->settings, "wallpaper-uri");

      if (uri != NULL && *uri != '\0')
        {
          g_autoptr (GFile) file = g_file_new_for_uri (uri);
          char *path = g_file_get_path (file);

          if (path != NULL && g_file_test (path, G_FILE_TEST_EXISTS))
            return path;

          g_warning ("configured wallpaper is unusable: %s", uri);
          g_free (path);
        }
    }

  source = g_settings_schema_source_get_default ();
  if (source != NULL)
    schema = g_settings_schema_source_lookup (source, "org.gnome.desktop.background", TRUE);

  if (schema != NULL)
    {
      g_autoptr (GSettings) background = g_settings_new ("org.gnome.desktop.background");
      g_autofree char *uri = g_settings_get_string (background, "picture-uri-dark");
      g_autoptr (GFile) file = uri != NULL && *uri != '\0' ? g_file_new_for_uri (uri) : NULL;
      char *path = file != NULL ? g_file_get_path (file) : NULL;

      if (path != NULL && g_file_test (path, G_FILE_TEST_EXISTS))
        return path;

      g_free (path);
    }

  if (g_file_test (FALLBACK_WALLPAPER, G_FILE_TEST_EXISTS))
    return g_strdup (FALLBACK_WALLPAPER);

  return NULL;
}

static void
build_background_window (HhShell *shell)
{
  GtkWidget *window = gtk_window_new ();
  GtkWidget *overlay = gtk_overlay_new ();
  GtkWidget *scrim = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  g_autofree char *path = resolve_wallpaper_path (shell);

  gtk_layer_init_for_window (GTK_WINDOW (window));
  gtk_layer_set_namespace (GTK_WINDOW (window), "ubuntu-handheld-wallpaper");
  gtk_layer_set_layer (GTK_WINDOW (window), GTK_LAYER_SHELL_LAYER_BACKGROUND);
  gtk_layer_set_keyboard_mode (GTK_WINDOW (window), GTK_LAYER_SHELL_KEYBOARD_MODE_NONE);

  for (int edge = 0; edge < GTK_LAYER_SHELL_EDGE_ENTRY_NUMBER; edge++)
    gtk_layer_set_anchor (GTK_WINDOW (window), edge, TRUE);

  /* -1: cover the whole output, ignoring any panel exclusive zones. */
  gtk_layer_set_exclusive_zone (GTK_WINDOW (window), -1);

  gtk_widget_add_css_class (window, "wallpaper-window");

  if (path != NULL)
    {
      GtkWidget *picture = gtk_picture_new_for_filename (path);

      gtk_picture_set_content_fit (GTK_PICTURE (picture), GTK_CONTENT_FIT_COVER);
      gtk_picture_set_can_shrink (GTK_PICTURE (picture), TRUE);
      gtk_overlay_set_child (GTK_OVERLAY (overlay), picture);
    }
  else
    {
      GtkWidget *flat = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);

      g_message ("no wallpaper found; falling back to a flat background");
      gtk_widget_add_css_class (flat, "wallpaper-fallback");
      gtk_overlay_set_child (GTK_OVERLAY (overlay), flat);
    }

  /* A scrim keeps white labels legible over any wallpaper the user picks. */
  gtk_widget_add_css_class (scrim, "wallpaper-scrim");
  gtk_widget_set_can_target (scrim, FALSE);
  gtk_overlay_add_overlay (GTK_OVERLAY (overlay), scrim);

  gtk_window_set_child (GTK_WINDOW (window), overlay);

  shell->background_window = GTK_WINDOW (window);
  gtk_application_add_window (GTK_APPLICATION (shell->application), GTK_WINDOW (window));
  gtk_window_present (GTK_WINDOW (window));
}

/* ------------------------------------------------------------ launching */

/* Same search order as HhAppCatalog's curated apps.list: most specific
 * override wins. */
static char *
find_data_list (const char *filename)
{
  const char * const *dirs;
  char *candidate;

  candidate = g_build_filename (g_get_user_config_dir (),
                                "ubuntu-handheld-shell", filename, NULL);
  if (g_file_test (candidate, G_FILE_TEST_EXISTS))
    return candidate;
  g_free (candidate);

  dirs = g_get_system_config_dirs ();
  for (gsize i = 0; dirs != NULL && dirs[i] != NULL; i++)
    {
      candidate = g_build_filename (dirs[i], "ubuntu-handheld-shell", filename, NULL);
      if (g_file_test (candidate, G_FILE_TEST_EXISTS))
        return candidate;
      g_free (candidate);
    }

  candidate = g_build_filename (HH_PKGDATADIR, filename, NULL);
  if (g_file_test (candidate, G_FILE_TEST_EXISTS))
    return candidate;
  g_free (candidate);

  return NULL;
}

/* See native-gamepad.list: desktop-file IDs of apps with native gamepad
 * support (such as Steam) that should NOT receive keyboard/pointer emulation.
 * Checks both native-gamepad.list and legacy keyboard-passthrough.list. */
static GHashTable *
load_native_gamepad_list (void)
{
  GHashTable *ids = g_hash_table_new_full (g_str_hash, g_str_equal, g_free, NULL);
  const char *list_names[] = { "native-gamepad.list", "keyboard-passthrough.list", NULL };

  for (gsize n = 0; list_names[n] != NULL; n++)
    {
      g_autofree char *path = find_data_list (list_names[n]);
      g_autofree char *contents = NULL;
      g_auto (GStrv) lines = NULL;

      if (path == NULL || !g_file_get_contents (path, &contents, NULL, NULL))
        continue;

      lines = g_strsplit (contents, "\n", -1);

      for (gsize i = 0; lines[i] != NULL; i++)
        {
          char *line = g_strstrip (lines[i]);

          if (*line == '\0' || *line == '#')
            continue;

          g_hash_table_add (ids, g_str_has_suffix (line, ".desktop")
                                  ? g_strdup (line) : g_strconcat (line, ".desktop", NULL));
        }
    }

  return ids;
}

/* Returns a borrowed reference; the list store keeps the toplevel alive. */
static HhToplevel *
find_running_toplevel (HhShell *shell, HhApp *app)
{
  GListModel *model;
  HhToplevel *found = NULL;
  guint n;

  if (shell->toplevels == NULL)
    return NULL;

  model = hh_toplevel_manager_get_model (shell->toplevels);
  n = g_list_model_get_n_items (model);

  for (guint i = 0; i < n && found == NULL; i++)
    {
      g_autoptr (HhToplevel) toplevel = g_list_model_get_item (model, i);
      GAppInfo *info = hh_toplevel_get_app_info (toplevel);

      if (info != NULL && g_strcmp0 (g_app_info_get_id (info), hh_app_get_id (app)) == 0)
        found = toplevel;
    }

  return found;
}

/* Returns a borrowed reference; the list store keeps the toplevel alive. */
static HhToplevel *
find_active_toplevel (HhShell *shell)
{
  GListModel *model;
  guint n;

  if (shell->toplevels == NULL)
    return NULL;

  model = hh_toplevel_manager_get_model (shell->toplevels);
  n = g_list_model_get_n_items (model);

  for (guint i = 0; i < n; i++)
    {
      g_autoptr (HhToplevel) toplevel = g_list_model_get_item (model, i);

      if (hh_toplevel_get_activated (toplevel))
        return toplevel;
    }

  return NULL;
}

static gboolean
app_wants_keyboard_passthrough (HhShell *shell, HhToplevel *toplevel)
{
  GAppInfo *info = hh_toplevel_get_app_info (toplevel);

  if (info == NULL)
    return TRUE;

  const char *id = g_app_info_get_id (info);
  if (id == NULL)
    return TRUE;

  /* Apps in native_gamepad_ids (e.g. Steam) handle raw gamepad input
   * natively and do not want keyboard/pointer emulation. All other apps
   * default to receiving D-pad -> Arrow, A -> Enter, and left-stick pointer. */
  if (g_hash_table_contains (shell->native_gamepad_ids, id))
    return FALSE;

  return TRUE;
}

static gboolean
on_launch_timeout (gpointer user_data)
{
  HhShell *shell = user_data;

  shell->launch_timeout = 0;
  gtk_widget_set_visible (shell->launch_banner, FALSE);
  gtk_widget_set_sensitive (shell->app_grid, TRUE);

  return G_SOURCE_REMOVE;
}

static void
clear_launch_state (HhShell *shell)
{
  g_clear_handle_id (&shell->launch_timeout, g_source_remove);
  gtk_widget_set_visible (shell->launch_banner, FALSE);
  gtk_widget_set_sensitive (shell->app_grid, TRUE);
}

/* Runs in the forked child, before exec. A new session (and process group)
 * means a force-kill later can take out the whole tree with killpg()
 * instead of just the immediate child. */
static void
new_session_child_setup (gpointer user_data)
{
  setsid ();
}

typedef struct
{
  HhShell    *shell;
  const char *app_id;
} LaunchPidContext;

static void
on_app_launch_pid (GDesktopAppInfo *appinfo, GPid pid, gpointer user_data)
{
  LaunchPidContext *ctx = user_data;

  g_hash_table_insert (ctx->shell->launch_pids, g_strdup (ctx->app_id), GINT_TO_POINTER (pid));
}

static void
launch_app (HhShell *shell, HhApp *app)
{
  g_autoptr (GError) error = NULL;
  g_autoptr (GdkAppLaunchContext) context = NULL;
  g_autofree char *banner = NULL;
  HhToplevel *running;
  LaunchPidContext pid_ctx;

  /* Selecting something already open should switch to it, not start a
   * second copy: on a handheld there is no visible window list to notice. */
  running = find_running_toplevel (shell, app);
  if (running != NULL)
    {
      hh_toplevel_activate (running);
      hide_overlay (shell);
      return;
    }

  context = gdk_display_get_app_launch_context (gtk_widget_get_display (GTK_WIDGET (shell->overlay_window)));

  pid_ctx.shell = shell;
  pid_ctx.app_id = hh_app_get_id (app);

  if (!g_desktop_app_info_launch_uris_as_manager (hh_app_get_info (app), NULL,
                                                   G_APP_LAUNCH_CONTEXT (context),
                                                   G_SPAWN_SEARCH_PATH,
                                                   new_session_child_setup, NULL,
                                                   on_app_launch_pid, &pid_ctx,
                                                   &error))
    {
      g_warning ("cannot launch %s: %s", hh_app_get_id (app), error->message);
      return;
    }

  hh_app_catalog_note_launch (shell->catalog, app);

  /* The overlay stays up until the compositor tells us a window mapped, so
   * the user sees feedback instead of a blank screen. */
  banner = g_strdup_printf ("Starting %s…", hh_app_get_name (app));
  gtk_label_set_text (GTK_LABEL (shell->launch_label), banner);
  gtk_widget_set_visible (shell->launch_banner, TRUE);
  gtk_widget_set_sensitive (shell->app_grid, FALSE);

  g_clear_handle_id (&shell->launch_timeout, g_source_remove);
  shell->launch_timeout = g_timeout_add (LAUNCH_TIMEOUT_MS, on_launch_timeout, shell);
}

static void
launch_settings (HhShell *shell)
{
  show_overlay (shell, HH_VIEW_SETTINGS);
}

static void
on_app_card_clicked (GtkButton *button, gpointer user_data)
{
  HhShell *shell = user_data;
  HhApp *app = g_object_get_data (G_OBJECT (button), "hh-app");

  if (app != NULL)
    launch_app (shell, app);
}

/* ------------------------------------------------------------ home view */

static GtkWidget *
build_app_card (HhShell *shell, HhApp *app)
{
  GtkWidget *button = gtk_button_new ();
  GtkWidget *box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 12);
  GtkWidget *icon_frame = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  GtkWidget *icon;
  GtkWidget *label;
  GtkWidget *badge;
  GtkWidget *pin_badge;
  GIcon *gicon = hh_app_get_icon (app);

  icon = gicon != NULL ? gtk_image_new_from_gicon (gicon)
                       : gtk_image_new_from_icon_name ("application-x-executable");
  gtk_image_set_pixel_size (GTK_IMAGE (icon), ICON_SIZE);
  gtk_widget_set_halign (icon, GTK_ALIGN_CENTER);

  gtk_widget_add_css_class (icon_frame, "app-icon-frame");
  gtk_widget_set_halign (icon_frame, GTK_ALIGN_CENTER);
  gtk_box_append (GTK_BOX (icon_frame), icon);

  label = gtk_label_new (hh_app_get_name (app));
  gtk_widget_add_css_class (label, "app-name");
  gtk_label_set_ellipsize (GTK_LABEL (label), PANGO_ELLIPSIZE_END);
  gtk_label_set_max_width_chars (GTK_LABEL (label), 14);
  gtk_label_set_justify (GTK_LABEL (label), GTK_JUSTIFY_CENTER);
  gtk_label_set_lines (GTK_LABEL (label), 2);
  gtk_label_set_wrap (GTK_LABEL (label), TRUE);

  badge = gtk_label_new ("Running");
  gtk_widget_add_css_class (badge, "running-badge");
  gtk_widget_set_halign (badge, GTK_ALIGN_CENTER);
  gtk_widget_set_visible (badge, FALSE);

  /* Pinned via the "show all" view - see toggle_focused_favorite(). Baked in
   * at build time rather than kept live like the running badge, since a
   * favorite only ever changes as a side effect of a full catalog reload,
   * which already rebuilds every card from scratch. */
  pin_badge = gtk_label_new ("Pinned");
  gtk_widget_add_css_class (pin_badge, "pinned-badge");
  gtk_widget_set_halign (pin_badge, GTK_ALIGN_CENTER);
  gtk_widget_set_visible (pin_badge, hh_app_catalog_is_favorite (shell->catalog, hh_app_get_id (app)));

  gtk_box_append (GTK_BOX (box), icon_frame);
  gtk_box_append (GTK_BOX (box), label);
  gtk_box_append (GTK_BOX (box), pin_badge);
  gtk_box_append (GTK_BOX (box), badge);

  gtk_button_set_child (GTK_BUTTON (button), box);
  gtk_widget_add_css_class (button, "app-card");
  gtk_widget_set_tooltip_text (button, hh_app_get_name (app));

  g_object_set_data_full (G_OBJECT (button), "hh-app", g_object_ref (app), g_object_unref);
  g_object_set_data (G_OBJECT (button), "hh-badge", badge);

  g_signal_connect (button, "clicked", G_CALLBACK (on_app_card_clicked), shell);

  return button;
}

static void
rebuild_app_grid (HhShell *shell)
{
  GListModel *model = hh_app_catalog_get_model (shell->catalog);
  guint n = g_list_model_get_n_items (model);
  guint columns = CLAMP (n, 1, 6);
  const char *list_path;

  shell->selected_card = NULL;
  gtk_flow_box_remove_all (GTK_FLOW_BOX (shell->app_grid));

  /* GtkFlowBox sizes itself for up to max-children-per-line columns
   * regardless of how many children it actually holds, so a library short
   * of a full row (e.g. 3 apps against a max of 6) got left-packed into
   * half the row instead of centred. Capping both to the real count fixes
   * that while still wrapping normally past 6 apps. */
  gtk_flow_box_set_min_children_per_line (GTK_FLOW_BOX (shell->app_grid), MIN (columns, 3));
  gtk_flow_box_set_max_children_per_line (GTK_FLOW_BOX (shell->app_grid), columns);

  for (guint i = 0; i < n; i++)
    {
      g_autoptr (HhApp) app = g_list_model_get_item (model, i);
      GtkWidget *button = build_app_card (shell, app);

      gtk_flow_box_append (GTK_FLOW_BOX (shell->app_grid), button);

      /* GtkFlowBox wraps each child in a focusable GtkFlowBoxChild, which
       * would otherwise take an extra keynav step of its own before the
       * button inside it: right would deselect the current card and land on
       * the next card's wrapper, then need a second press to reach its
       * button. Skipping the wrapper makes one stick move one card. */
      gtk_widget_set_focusable (gtk_widget_get_parent (button), FALSE);
    }

  gtk_widget_set_visible (shell->empty_state, n == 0);
  gtk_widget_set_visible (shell->grid_scroller, n > 0);

  list_path = hh_app_catalog_get_list_path (shell->catalog);
  if (hh_app_catalog_get_show_all (shell->catalog))
    {
      gtk_label_set_text (GTK_LABEL (shell->source_label), "All applications");
      if (shell->y_hint_label != NULL)
        gtk_label_set_text (GTK_LABEL (shell->y_hint_label), "Library · hold: pin");
    }
  else if (list_path != NULL)
    {
      gtk_label_set_text (GTK_LABEL (shell->source_label), "Library");
      if (shell->y_hint_label != NULL)
        gtk_label_set_text (GTK_LABEL (shell->y_hint_label), "All apps");
    }
  else
    {
      gtk_label_set_text (GTK_LABEL (shell->source_label), "All applications");
      if (shell->y_hint_label != NULL)
        gtk_label_set_text (GTK_LABEL (shell->y_hint_label), "All apps");
    }

  update_running_badges (shell);
}

/* Mark cards whose application already has a window, so pressing A on them
 * reads as "resume" rather than "launch". */
static void
update_running_badges (HhShell *shell)
{
  for (GtkWidget *child = gtk_widget_get_first_child (shell->app_grid);
       child != NULL;
       child = gtk_widget_get_next_sibling (child))
    {
      GtkWidget *button = gtk_flow_box_child_get_child (GTK_FLOW_BOX_CHILD (child));
      HhApp *app;
      GtkWidget *badge;
      gboolean running;

      if (button == NULL)
        continue;

      app = g_object_get_data (G_OBJECT (button), "hh-app");
      badge = g_object_get_data (G_OBJECT (button), "hh-badge");
      if (app == NULL || badge == NULL)
        continue;

      running = find_running_toplevel (shell, app) != NULL;
      gtk_widget_set_visible (badge, running);

      if (running)
        gtk_widget_add_css_class (button, "running");
      else
        gtk_widget_remove_css_class (button, "running");
    }
}

/* Every on-screen hint names a logical button (A/B/X/Y/L1/R1/Guide), never a
 * literal glyph - what to actually print for it depends on which brand of
 * controller is in the user's hands right now. */
typedef struct
{
  GtkWidget  *label;   /* the glyph GtkLabel, unowned */
  HhPadButton button;
} HintGlyph;

static void
hint_glyph_free (HintGlyph *glyph)
{
  g_free (glyph);
}

static const char *
button_glyph (HhPadKind kind, HhPadButton button)
{
  if (kind == HH_PAD_KIND_PLAYSTATION)
    {
      switch (button)
        {
        case HH_PAD_A:     return "✕";
        case HH_PAD_B:     return "○";
        case HH_PAD_X:     return "□";
        case HH_PAD_Y:     return "△";
        case HH_PAD_L1:    return "L1";
        case HH_PAD_R1:    return "R1";
        case HH_PAD_GUIDE: return "PS";
        default:           break;
        }
    }

  switch (button)
    {
    case HH_PAD_A:     return "A";
    case HH_PAD_B:     return "B";
    case HH_PAD_X:     return "X";
    case HH_PAD_Y:     return "Y";
    case HH_PAD_L1:    return "LB";
    case HH_PAD_R1:    return "RB";
    case HH_PAD_GUIDE: return "Guide";
    default:           return "?";
    }
}

static const char *
shoulder_pair_glyph (HhPadKind kind)
{
  return kind == HH_PAD_KIND_PLAYSTATION ? "L1/R1" : "LB/RB";
}

/* Re-labels every tracked hint glyph in place - called once at startup and
 * again whenever HhGamepad::kind-changed fires (controller plugged,
 * unplugged, or a different one picked up). */
static void
refresh_hint_glyphs (HhShell *shell)
{
  HhPadKind kind = hh_gamepad_get_kind (shell->gamepad);

  for (guint i = 0; i < shell->hint_glyphs->len; i++)
    {
      HintGlyph *glyph = g_ptr_array_index (shell->hint_glyphs, i);

      gtk_label_set_text (GTK_LABEL (glyph->label), button_glyph (kind, glyph->button));
    }

  if (shell->shoulder_hint_label != NULL)
    gtk_label_set_text (GTK_LABEL (shell->shoulder_hint_label), shoulder_pair_glyph (kind));
}

/* @capture_label: optional out param for a hint whose *text* (not glyph)
 * changes later for reasons unrelated to controller kind - e.g. the home
 * page's Y hint, whose text flips between "All apps" and "Library". NULL
 * for every hint that never needs that. */
static GtkWidget *
build_hint (HhShell *shell, HhPadButton button, const char *text, GtkWidget **capture_label)
{
  GtkWidget *box = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 8);
  GtkWidget *key = gtk_label_new (button_glyph (hh_gamepad_get_kind (shell->gamepad), button));
  GtkWidget *label = gtk_label_new (text);
  HintGlyph *glyph = g_new0 (HintGlyph, 1);

  gtk_widget_add_css_class (key, "hint-glyph");
  gtk_widget_add_css_class (label, "hint-label");
  gtk_box_append (GTK_BOX (box), key);
  gtk_box_append (GTK_BOX (box), label);

  glyph->label = key;
  glyph->button = button;
  g_ptr_array_add (shell->hint_glyphs, glyph);

  if (capture_label != NULL)
    *capture_label = label;

  return box;
}

/* The switcher's one hint that names both shoulder buttons together, since
 * "Move" applies to either direction. Tracked separately from HintGlyph,
 * which assumes a single logical button. */
static GtkWidget *
build_shoulder_hint (HhShell *shell, const char *text)
{
  GtkWidget *box = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 8);
  GtkWidget *key = gtk_label_new (shoulder_pair_glyph (hh_gamepad_get_kind (shell->gamepad)));
  GtkWidget *label = gtk_label_new (text);

  gtk_widget_add_css_class (key, "hint-glyph");
  gtk_widget_add_css_class (label, "hint-label");
  gtk_box_append (GTK_BOX (box), key);
  gtk_box_append (GTK_BOX (box), label);

  shell->shoulder_hint_label = key;

  return box;
}

typedef struct
{
  HhPadButton button;
  const char *text;
  GtkWidget **capture_label;  /* optional, see build_hint()'s @capture_label */
} HintSpec;

static GtkWidget *
build_hint_bar (HhShell *shell, const HintSpec *specs)
{
  GtkWidget *bar = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 28);

  gtk_widget_add_css_class (bar, "hint-bar");
  gtk_widget_set_halign (bar, GTK_ALIGN_CENTER);

  for (gsize i = 0; specs[i].text != NULL; i++)
    gtk_box_append (GTK_BOX (bar),
                    build_hint (shell, specs[i].button, specs[i].text, specs[i].capture_label));

  return bar;
}

static void
do_system_reboot (void)
{
  g_autoptr (GDBusConnection) bus = g_bus_get_sync (G_BUS_TYPE_SYSTEM, NULL, NULL);

  if (bus != NULL)
    {
      g_dbus_connection_call (bus,
                              "org.freedesktop.login1",
                              "/org/freedesktop/login1",
                              "org.freedesktop.login1.Manager",
                              "Reboot",
                              g_variant_new ("(b)", TRUE),
                              NULL,
                              G_DBUS_CALL_FLAGS_NONE,
                              -1, NULL, NULL, NULL);
    }
  else
    {
      g_spawn_command_line_async ("systemctl reboot", NULL);
    }
}

static void
do_system_poweroff (void)
{
  g_autoptr (GDBusConnection) bus = g_bus_get_sync (G_BUS_TYPE_SYSTEM, NULL, NULL);

  if (bus != NULL)
    {
      g_dbus_connection_call (bus,
                              "org.freedesktop.login1",
                              "/org/freedesktop/login1",
                              "org.freedesktop.login1.Manager",
                              "PowerOff",
                              g_variant_new ("(b)", TRUE),
                              NULL,
                              G_DBUS_CALL_FLAGS_NONE,
                              -1, NULL, NULL, NULL);
    }
  else
    {
      g_spawn_command_line_async ("systemctl poweroff", NULL);
    }
}

static void
on_power_button_clicked (GtkButton *button, gpointer user_data)
{
  HhShell *shell = user_data;

  if (shell->power_popover != NULL)
    {
      if (gtk_widget_get_visible (shell->power_popover))
        {
          gtk_popover_popdown (GTK_POPOVER (shell->power_popover));
        }
      else
        {
          gtk_popover_popup (GTK_POPOVER (shell->power_popover));
          if (shell->reboot_button != NULL)
            gtk_widget_grab_focus (shell->reboot_button);
        }
    }
}

static void
on_power_popover_closed (GtkPopover *popover, gpointer user_data)
{
  HhShell *shell = user_data;

  if (shell->power_button != NULL && shell->overlay_visible)
    gtk_widget_grab_focus (shell->power_button);
}

static void
on_reboot_clicked (GtkButton *button, gpointer user_data)
{
  HhShell *shell = user_data;

  if (shell->power_popover != NULL)
    gtk_popover_popdown (GTK_POPOVER (shell->power_popover));
  do_system_reboot ();
}

static void
on_poweroff_clicked (GtkButton *button, gpointer user_data)
{
  HhShell *shell = user_data;

  if (shell->power_popover != NULL)
    gtk_popover_popdown (GTK_POPOVER (shell->power_popover));
  do_system_poweroff ();
}

static GtkWidget *
build_home_page (HhShell *shell)
{
  GtkWidget *page = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  GtkWidget *top_bar = gtk_center_box_new ();
  GtkWidget *top_bar_end = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 16);
  GtkWidget *network_info;
  GtkWidget *title_box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  GtkWidget *title = gtk_label_new ("Ubuntu");
  GtkWidget *content = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  GtkWidget *banner_box;
  const HintSpec home_hints[] = {
    { HH_PAD_A,     "Play",      NULL },
    { HH_PAD_Y,     "All apps",  &shell->y_hint_label },
    { HH_PAD_X,     "Close",     NULL },
    { HH_PAD_GUIDE, "Switch",    NULL },
    { HH_PAD_NONE,  NULL,        NULL }
  };
  GtkWidget *hint_bar = build_hint_bar (shell, home_hints);

  gtk_widget_add_css_class (page, "home-page");

  /* --- top bar ------------------------------------------------------- */
  gtk_widget_add_css_class (top_bar, "top-bar");
  gtk_widget_add_css_class (title, "wordmark");
  gtk_widget_set_halign (title, GTK_ALIGN_START);

  shell->source_label = gtk_label_new ("Library");
  gtk_widget_add_css_class (shell->source_label, "subtitle");
  gtk_widget_set_halign (shell->source_label, GTK_ALIGN_START);

  gtk_box_append (GTK_BOX (title_box), title);
  gtk_box_append (GTK_BOX (title_box), shell->source_label);
  gtk_center_box_set_start_widget (GTK_CENTER_BOX (top_bar), title_box);

  /* Only present on a --developer-debug build, and only once the matching
   * "Ubuntu Debug" GRUB entry was actually picked at boot - otherwise a
   * device built that way still looks and behaves like an ordinary one. */
  network_info = hh_network_info_new ();
  if (network_info != NULL)
    gtk_center_box_set_center_widget (GTK_CENTER_BOX (top_bar), network_info);

  gtk_box_append (GTK_BOX (top_bar_end), hh_status_new (shell->bluetooth));

  shell->settings_button = gtk_button_new_from_icon_name ("emblem-system-symbolic");
  gtk_widget_add_css_class (shell->settings_button, "settings-button");
  gtk_widget_set_tooltip_text (shell->settings_button, "Settings");
  gtk_widget_set_valign (shell->settings_button, GTK_ALIGN_CENTER);
  g_signal_connect_swapped (shell->settings_button, "clicked", G_CALLBACK (launch_settings), shell);
  gtk_box_append (GTK_BOX (top_bar_end), shell->settings_button);

  /* Power button & popover */
  shell->power_button = gtk_button_new_from_icon_name ("system-shutdown-symbolic");
  gtk_widget_add_css_class (shell->power_button, "power-button");
  gtk_widget_set_tooltip_text (shell->power_button, "Power Options");
  gtk_widget_set_valign (shell->power_button, GTK_ALIGN_CENTER);
  gtk_box_append (GTK_BOX (top_bar_end), shell->power_button);

  shell->power_popover = gtk_popover_new ();
  gtk_widget_add_css_class (shell->power_popover, "power-popover");
  gtk_popover_set_has_arrow (GTK_POPOVER (shell->power_popover), TRUE);
  gtk_widget_set_parent (shell->power_popover, shell->power_button);

  GtkWidget *popover_box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 8);
  gtk_widget_add_css_class (popover_box, "power-popover-box");

  GtkWidget *popover_title = gtk_label_new ("Power Options");
  gtk_widget_add_css_class (popover_title, "power-popover-title");
  gtk_widget_set_halign (popover_title, GTK_ALIGN_START);
  gtk_box_append (GTK_BOX (popover_box), popover_title);

  /* Reboot option */
  shell->reboot_button = gtk_button_new ();
  GtkWidget *reboot_box = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 10);
  GtkWidget *reboot_icon = gtk_image_new_from_icon_name ("system-reboot-symbolic");
  GtkWidget *reboot_label = gtk_label_new ("Restart");
  gtk_image_set_pixel_size (GTK_IMAGE (reboot_icon), 20);
  gtk_box_append (GTK_BOX (reboot_box), reboot_icon);
  gtk_box_append (GTK_BOX (reboot_box), reboot_label);
  gtk_button_set_child (GTK_BUTTON (shell->reboot_button), reboot_box);
  gtk_widget_add_css_class (shell->reboot_button, "power-option-button");
  g_signal_connect (shell->reboot_button, "clicked", G_CALLBACK (on_reboot_clicked), shell);
  gtk_box_append (GTK_BOX (popover_box), shell->reboot_button);

  /* Power Off option */
  shell->poweroff_button = gtk_button_new ();
  GtkWidget *poweroff_box = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 10);
  GtkWidget *poweroff_icon = gtk_image_new_from_icon_name ("system-shutdown-symbolic");
  GtkWidget *poweroff_label = gtk_label_new ("Power Off");
  gtk_image_set_pixel_size (GTK_IMAGE (poweroff_icon), 20);
  gtk_box_append (GTK_BOX (poweroff_box), poweroff_icon);
  gtk_box_append (GTK_BOX (poweroff_box), poweroff_label);
  gtk_button_set_child (GTK_BUTTON (shell->poweroff_button), poweroff_box);
  gtk_widget_add_css_class (shell->poweroff_button, "power-option-button");
  g_signal_connect (shell->poweroff_button, "clicked", G_CALLBACK (on_poweroff_clicked), shell);
  gtk_box_append (GTK_BOX (popover_box), shell->poweroff_button);

  gtk_popover_set_child (GTK_POPOVER (shell->power_popover), popover_box);
  g_signal_connect (shell->power_button, "clicked", G_CALLBACK (on_power_button_clicked), shell);
  g_signal_connect (shell->power_popover, "closed", G_CALLBACK (on_power_popover_closed), shell);

  gtk_center_box_set_end_widget (GTK_CENTER_BOX (top_bar), top_bar_end);

  gtk_box_append (GTK_BOX (page), top_bar);

  /* --- app grid ------------------------------------------------------ */
  shell->app_grid = gtk_flow_box_new ();
  gtk_flow_box_set_selection_mode (GTK_FLOW_BOX (shell->app_grid), GTK_SELECTION_NONE);
  gtk_flow_box_set_homogeneous (GTK_FLOW_BOX (shell->app_grid), TRUE);
  gtk_flow_box_set_min_children_per_line (GTK_FLOW_BOX (shell->app_grid), 3);
  gtk_flow_box_set_max_children_per_line (GTK_FLOW_BOX (shell->app_grid), 6);
  gtk_flow_box_set_row_spacing (GTK_FLOW_BOX (shell->app_grid), 18);
  gtk_flow_box_set_column_spacing (GTK_FLOW_BOX (shell->app_grid), 18);
  gtk_widget_add_css_class (shell->app_grid, "app-grid");
  /* Centred rather than packed into the top left: a handheld library is
   * usually short enough that a left-aligned grid looks like a mistake. */
  gtk_widget_set_halign (shell->app_grid, GTK_ALIGN_CENTER);
  gtk_widget_set_valign (shell->app_grid, GTK_ALIGN_CENTER);

  shell->grid_scroller = gtk_scrolled_window_new ();
  gtk_scrolled_window_set_policy (GTK_SCROLLED_WINDOW (shell->grid_scroller),
                                  GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
  gtk_scrolled_window_set_child (GTK_SCROLLED_WINDOW (shell->grid_scroller), shell->app_grid);
  gtk_widget_set_vexpand (shell->grid_scroller, TRUE);
  gtk_widget_add_css_class (shell->grid_scroller, "grid-scroller");

  shell->empty_state = adw_status_page_new ();
  adw_status_page_set_icon_name (ADW_STATUS_PAGE (shell->empty_state), "application-x-executable-symbolic");
  adw_status_page_set_title (ADW_STATUS_PAGE (shell->empty_state), "No applications");
  adw_status_page_set_description (
    ADW_STATUS_PAGE (shell->empty_state),
    "Add desktop file IDs to ~/.config/ubuntu-handheld-shell/apps.list, "
    "or press Y to show everything that is installed.");
  gtk_widget_set_vexpand (shell->empty_state, TRUE);
  gtk_widget_set_visible (shell->empty_state, FALSE);

  gtk_box_append (GTK_BOX (content), shell->grid_scroller);
  gtk_box_append (GTK_BOX (content), shell->empty_state);
  gtk_widget_set_vexpand (content, TRUE);
  gtk_box_append (GTK_BOX (page), content);

  /* --- launch banner -------------------------------------------------- */
  banner_box = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 14);
  gtk_widget_add_css_class (banner_box, "launch-banner");
  gtk_widget_set_halign (banner_box, GTK_ALIGN_CENTER);
  gtk_widget_set_visible (banner_box, FALSE);
  {
    GtkWidget *spinner = gtk_spinner_new ();

    gtk_spinner_start (GTK_SPINNER (spinner));
    gtk_box_append (GTK_BOX (banner_box), spinner);
  }
  shell->launch_label = gtk_label_new ("");
  gtk_box_append (GTK_BOX (banner_box), shell->launch_label);
  shell->launch_banner = banner_box;
  gtk_box_append (GTK_BOX (page), banner_box);

  /* --- hints ---------------------------------------------------------- */
  gtk_box_append (GTK_BOX (page), hint_bar);

  return page;
}

/* -------------------------------------------------------- switcher view */

static void
select_switcher_index (HhShell *shell, guint index)
{
  if (shell->switcher_cards->len == 0)
    return;

  index = index % shell->switcher_cards->len;
  shell->switcher_index = index;

  for (guint i = 0; i < shell->switcher_cards->len; i++)
    {
      GtkWidget *card = g_ptr_array_index (shell->switcher_cards, i);

      if (i == index)
        gtk_widget_add_css_class (card, "selected");
      else
        gtk_widget_remove_css_class (card, "selected");
    }

  /* Focusing the card is what scrolls it into view. */
  gtk_widget_grab_focus (g_ptr_array_index (shell->switcher_cards, index));
}

static void
activate_switcher_selection (HhShell *shell)
{
  GListModel *model;
  g_autoptr (HhToplevel) toplevel = NULL;

  if (shell->toplevels == NULL || shell->switcher_cards->len == 0)
    {
      hide_overlay (shell);
      return;
    }

  model = hh_toplevel_manager_get_model (shell->toplevels);
  toplevel = g_list_model_get_item (model, shell->switcher_index);

  if (toplevel != NULL)
    hh_toplevel_activate (toplevel);

  hide_overlay (shell);
}

static void
on_switcher_card_clicked (GtkButton *button, gpointer user_data)
{
  HhShell *shell = user_data;
  guint index = GPOINTER_TO_UINT (g_object_get_data (G_OBJECT (button), "hh-index"));

  select_switcher_index (shell, index);
  activate_switcher_selection (shell);
}

/* The little X in the corner of a switcher card: a mouse/touch/stick-pointer
 * equivalent of pressing the gamepad's X button on the selected card. */
static void
on_switcher_close_clicked (GtkButton *button, gpointer user_data)
{
  HhShell *shell = user_data;
  guint index = GPOINTER_TO_UINT (g_object_get_data (G_OBJECT (button), "hh-index"));
  GListModel *model;
  g_autoptr (HhToplevel) toplevel = NULL;

  if (shell->toplevels == NULL)
    return;

  model = hh_toplevel_manager_get_model (shell->toplevels);
  toplevel = g_list_model_get_item (model, index);

  if (toplevel != NULL)
    force_close_toplevel (shell, toplevel);
}

static void
on_switcher_card_motion_enter (GtkEventControllerMotion *controller, double x, double y,
                               gpointer user_data)
{
  gtk_widget_set_visible (GTK_WIDGET (user_data), TRUE);
}

static void
on_switcher_card_motion_leave (GtkEventControllerMotion *controller, gpointer user_data)
{
  gtk_widget_set_visible (GTK_WIDGET (user_data), FALSE);
}

static GtkWidget *
build_switcher_card (HhShell *shell, HhToplevel *toplevel, guint index)
{
  GtkWidget *overlay;
  GtkWidget *button = gtk_button_new ();
  GtkWidget *close_button;
  GtkEventController *motion;
  GtkWidget *box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 14);
  GtkWidget *icon;
  GtkWidget *name_label;
  GtkWidget *title_label;
  GAppInfo *info = hh_toplevel_get_app_info (toplevel);
  GIcon *gicon = info != NULL ? g_app_info_get_icon (info) : NULL;
  const char *title = hh_toplevel_get_title (toplevel);
  const char *name;

  icon = gicon != NULL ? gtk_image_new_from_gicon (gicon)
                       : gtk_image_new_from_icon_name ("application-x-executable");
  gtk_image_set_pixel_size (GTK_IMAGE (icon), SWITCH_ICON_SIZE);
  gtk_widget_set_halign (icon, GTK_ALIGN_CENTER);

  name = info != NULL ? g_app_info_get_display_name (info) : hh_toplevel_get_app_id (toplevel);
  name_label = gtk_label_new (name != NULL ? name : "Application");
  gtk_widget_add_css_class (name_label, "switcher-name");
  gtk_label_set_ellipsize (GTK_LABEL (name_label), PANGO_ELLIPSIZE_END);
  gtk_label_set_max_width_chars (GTK_LABEL (name_label), 18);

  title_label = gtk_label_new (title != NULL && *title != '\0' ? title : "");
  gtk_widget_add_css_class (title_label, "switcher-title");
  gtk_label_set_ellipsize (GTK_LABEL (title_label), PANGO_ELLIPSIZE_END);
  gtk_label_set_max_width_chars (GTK_LABEL (title_label), 22);
  gtk_widget_set_visible (title_label, title != NULL && *title != '\0');

  gtk_box_append (GTK_BOX (box), icon);
  gtk_box_append (GTK_BOX (box), name_label);
  gtk_box_append (GTK_BOX (box), title_label);

  gtk_button_set_child (GTK_BUTTON (button), box);
  gtk_widget_add_css_class (button, "switcher-card");

  g_object_set_data (G_OBJECT (button), "hh-index", GUINT_TO_POINTER (index));
  g_signal_connect (button, "clicked", G_CALLBACK (on_switcher_card_clicked), shell);

  /* A sibling of the card, not a child of it - two independently clickable
   * buttons stacked via GtkOverlay pick cleanly by z-order, unlike a button
   * nested inside another button. */
  close_button = gtk_button_new_from_icon_name ("window-close-symbolic");
  gtk_widget_add_css_class (close_button, "switcher-close");
  gtk_widget_set_halign (close_button, GTK_ALIGN_END);
  gtk_widget_set_valign (close_button, GTK_ALIGN_START);
  gtk_widget_set_visible (close_button, FALSE);
  gtk_widget_set_tooltip_text (close_button, "Quit app");
  g_object_set_data (G_OBJECT (close_button), "hh-index", GUINT_TO_POINTER (index));
  g_signal_connect (close_button, "clicked", G_CALLBACK (on_switcher_close_clicked), shell);

  overlay = gtk_overlay_new ();
  gtk_overlay_set_child (GTK_OVERLAY (overlay), button);
  gtk_overlay_add_overlay (GTK_OVERLAY (overlay), close_button);
  g_object_set_data (G_OBJECT (overlay), "hh-inner-button", button);

  /* Shown only on hover so it never competes with the icon/name for
   * attention; the gamepad's X hint below is the primary way to close. */
  motion = gtk_event_controller_motion_new ();
  g_signal_connect (motion, "enter", G_CALLBACK (on_switcher_card_motion_enter), close_button);
  g_signal_connect (motion, "leave", G_CALLBACK (on_switcher_card_motion_leave), close_button);
  gtk_widget_add_controller (overlay, motion);

  return overlay;
}

static void
rebuild_switcher (HhShell *shell)
{
  GListModel *model;
  guint n = 0;
  GtkWidget *child;

  while ((child = gtk_widget_get_first_child (shell->switcher_strip)) != NULL)
    gtk_box_remove (GTK_BOX (shell->switcher_strip), child);

  g_ptr_array_set_size (shell->switcher_cards, 0);

  if (shell->toplevels != NULL)
    {
      model = hh_toplevel_manager_get_model (shell->toplevels);
      n = g_list_model_get_n_items (model);

      for (guint i = 0; i < n; i++)
        {
          g_autoptr (HhToplevel) toplevel = g_list_model_get_item (model, i);
          GtkWidget *card = build_switcher_card (shell, toplevel, i);
          GtkWidget *inner = g_object_get_data (G_OBJECT (card), "hh-inner-button");

          gtk_box_append (GTK_BOX (shell->switcher_strip), card);
          g_ptr_array_add (shell->switcher_cards, inner);
        }
    }

  gtk_widget_set_visible (shell->switcher_empty, n == 0);
  gtk_widget_set_visible (shell->switcher_scroller, n > 0);
}

static GtkWidget *
build_switcher_page (HhShell *shell)
{
  GtkWidget *page = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  GtkWidget *heading = gtk_label_new ("Switch app");
  static const HintSpec hints[] = {
    { HH_PAD_A, "Switch to", NULL },
    { HH_PAD_B, "Cancel", NULL },
    { HH_PAD_X, "Quit app", NULL },
    { HH_PAD_NONE, NULL, NULL }
  };
  GtkWidget *hint_bar;

  gtk_widget_add_css_class (page, "switcher-page");

  gtk_widget_add_css_class (heading, "switcher-heading");
  gtk_widget_set_halign (heading, GTK_ALIGN_CENTER);
  gtk_box_append (GTK_BOX (page), heading);

  shell->switcher_strip = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 22);
  gtk_widget_set_halign (shell->switcher_strip, GTK_ALIGN_CENTER);
  gtk_widget_set_valign (shell->switcher_strip, GTK_ALIGN_CENTER);
  gtk_widget_add_css_class (shell->switcher_strip, "switcher-strip");

  shell->switcher_scroller = gtk_scrolled_window_new ();
  gtk_scrolled_window_set_policy (GTK_SCROLLED_WINDOW (shell->switcher_scroller),
                                  GTK_POLICY_EXTERNAL, GTK_POLICY_NEVER);
  gtk_scrolled_window_set_child (GTK_SCROLLED_WINDOW (shell->switcher_scroller),
                                 shell->switcher_strip);
  gtk_widget_set_vexpand (shell->switcher_scroller, TRUE);

  shell->switcher_empty = adw_status_page_new ();
  adw_status_page_set_icon_name (ADW_STATUS_PAGE (shell->switcher_empty), "view-grid-symbolic");
  adw_status_page_set_title (ADW_STATUS_PAGE (shell->switcher_empty), "Nothing is running");
  adw_status_page_set_description (ADW_STATUS_PAGE (shell->switcher_empty),
                                   "Press B to go back to your library.");
  gtk_widget_set_vexpand (shell->switcher_empty, TRUE);
  gtk_widget_set_visible (shell->switcher_empty, FALSE);

  gtk_box_append (GTK_BOX (page), shell->switcher_scroller);
  gtk_box_append (GTK_BOX (page), shell->switcher_empty);

  hint_bar = build_hint_bar (shell, hints);
  gtk_box_append (GTK_BOX (hint_bar), build_shoulder_hint (shell, "Move"));
  gtk_box_append (GTK_BOX (page), hint_bar);

  return page;
}

/* ---------------------------------------------------------- overlay ---- */

static void
focus_first_app (HhShell *shell)
{
  GtkWidget *first = gtk_widget_get_first_child (shell->app_grid);
  GtkWidget *button;

  if (first == NULL)
    return;

  button = gtk_flow_box_child_get_child (GTK_FLOW_BOX_CHILD (first));
  gtk_widget_grab_focus (button != NULL ? button : first);
}

/* The controller belongs to exactly one of: the running app, the launcher
 * overlay, or the on-screen keyboard. */
static void
sync_gamepad_grab (HhShell *shell)
{
  hh_gamepad_set_grabbed (shell->gamepad, shell->overlay_visible || shell->osk_visible);
}

static void
show_overlay (HhShell *shell, HhView view)
{
  gboolean was_visible = shell->overlay_visible;

  hide_osk (shell);

  shell->view = view;

  if (view == HH_VIEW_SWITCHER)
    {
      rebuild_switcher (shell);
      gtk_stack_set_visible_child_name (shell->stack, "switcher");
    }
  else if (view == HH_VIEW_SETTINGS)
    {
      gtk_stack_set_visible_child_name (shell->stack, "settings");
    }
  else
    {
      update_running_badges (shell);
      gtk_stack_set_visible_child_name (shell->stack, "home");
    }

  if (!was_visible)
    {
      gtk_layer_set_keyboard_mode (shell->overlay_window,
                                   GTK_LAYER_SHELL_KEYBOARD_MODE_EXCLUSIVE);
      gtk_window_present (shell->overlay_window);
      shell->overlay_visible = TRUE;

      /* Take the controller away from whatever is running underneath, so
       * navigating the launcher does not also press buttons in the game. */
      sync_gamepad_grab (shell);
    }

  if (view == HH_VIEW_HOME)
    {
      GtkWidget *focus = gtk_window_get_focus (shell->overlay_window);

      /* Coming back from a game should land you on the app you launched,
       * not scroll you back to the top of the library. */
      if (focus == NULL || !gtk_widget_is_ancestor (focus, shell->app_grid))
        focus_first_app (shell);
    }
  else if (view == HH_VIEW_SETTINGS)
    {
      GtkWidget *focus = gtk_window_get_focus (shell->overlay_window);

      if (focus == NULL || !gtk_widget_is_ancestor (focus, GTK_WIDGET (shell->settings_page)))
        hh_settings_focus_default (shell->settings_page);
    }
}

static void
hide_overlay (HhShell *shell)
{
  /* With no application running there is nothing behind the overlay; hiding
   * it would leave the user looking at the wallpaper with no way back. */
  if (!shell->apps_running)
    {
      show_overlay (shell, HH_VIEW_HOME);
      return;
    }

  if (!shell->overlay_visible)
    return;

  if (shell->power_popover != NULL && gtk_widget_get_visible (shell->power_popover))
    gtk_popover_popdown (GTK_POPOVER (shell->power_popover));

  clear_launch_state (shell);

  gtk_layer_set_keyboard_mode (shell->overlay_window, GTK_LAYER_SHELL_KEYBOARD_MODE_NONE);
  gtk_widget_set_visible (GTK_WIDGET (shell->overlay_window), FALSE);
  shell->overlay_visible = FALSE;
  shell->view = HH_VIEW_HOME;

  /* Leaving the shell view: park the pointer out of the way unless the app
   * taking over wants it too. The compositor's cursor has no "hide" of its
   * own once shown, so a stray one left in the middle of a running game
   * would otherwise just sit there, visibly and obviously wrong. */
  if (!pointer_context_active (shell))
    park_pointer_offscreen (shell);

  sync_gamepad_grab (shell);
}

/* ------------------------------------------------------- on-screen keyboard */

static void
show_osk (HhShell *shell)
{
  if (shell->osk_window == NULL || shell->osk_visible || shell->overlay_visible)
    return;

  hh_osk_reset (shell->osk);
  gtk_window_present (shell->osk_window);
  shell->osk_visible = TRUE;

  sync_gamepad_grab (shell);
}

static void
hide_osk (HhShell *shell)
{
  if (!shell->osk_visible)
    return;

  gtk_widget_set_visible (GTK_WIDGET (shell->osk_window), FALSE);
  shell->osk_visible = FALSE;

  sync_gamepad_grab (shell);
}

static void
toggle_osk (HhShell *shell)
{
  if (shell->osk_visible)
    hide_osk (shell);
  else
    show_osk (shell);
}

static void
toggle_home (HhShell *shell)
{
  if (shell->overlay_visible && shell->view == HH_VIEW_HOME)
    hide_overlay (shell);
  else
    show_overlay (shell, HH_VIEW_HOME);
}

static void
step_switcher (HhShell *shell, int delta)
{
  guint count;

  if (!shell->overlay_visible || shell->view != HH_VIEW_SWITCHER)
    {
      show_overlay (shell, HH_VIEW_SWITCHER);

      /* Alt-Tab and guide-hold should land on the previously used app, the
       * same as on a desktop. Index 0 is the app you are already in. */
      count = shell->switcher_cards->len;
      if (count > 1)
        select_switcher_index (shell, delta >= 0 ? 1 : count - 1);
      else if (count == 1)
        select_switcher_index (shell, 0);
      return;
    }

  count = shell->switcher_cards->len;
  if (count == 0)
    return;

  select_switcher_index (shell, (shell->switcher_index + count + delta) % count);
}

/* Grace period between the polite close request and giving up on it. Most
 * game engines never wire up a close handler at all, so without a fallback
 * X would just do nothing for them. */
#define FORCE_CLOSE_GRACE_MS 3000

typedef struct
{
  HhShell    *shell;
  HhToplevel *toplevel; /* owned */
} ForceCloseData;

static gboolean
on_force_close_timeout (gpointer user_data)
{
  ForceCloseData *data = user_data;

  if (!hh_toplevel_get_closed (data->toplevel))
    {
      GAppInfo *info = hh_toplevel_get_app_info (data->toplevel);
      const char *id = info != NULL ? g_app_info_get_id (info) : NULL;
      gpointer pid_value;

      if (id != NULL &&
          g_hash_table_lookup_extended (data->shell->launch_pids, id, NULL, &pid_value))
        {
          GPid pid = GPOINTER_TO_INT (pid_value);

          /* pid <= 1 should be impossible (pid_callback only fires with a
           * real child pid) but killpg(0, ...) would take out our own
           * session, so refuse to gamble on that. */
          if (pid > 1)
            {
              g_message ("%s ignored the close request; killing pid %d", id, (int) pid);
              killpg (pid, SIGKILL);
            }

          g_hash_table_remove (data->shell->launch_pids, id);
        }
    }

  g_object_unref (data->toplevel);
  g_free (data);
  return G_SOURCE_REMOVE;
}

/* zwlr_foreign_toplevel_handle_v1_close() only asks nicely; a game that never
 * hooks up a close handler (the common case) would otherwise sit there
 * forever. Back it up with killpg() if the toplevel is still around after a
 * few seconds. Only apps this shell itself launched (see launch_app(), which
 * gives each its own session) can be force-killed this way. */
static void
force_close_toplevel (HhShell *shell, HhToplevel *toplevel)
{
  ForceCloseData *data;

  hh_toplevel_close (toplevel);

  data = g_new0 (ForceCloseData, 1);
  data->shell = shell;
  data->toplevel = g_object_ref (toplevel);
  g_timeout_add (FORCE_CLOSE_GRACE_MS, on_force_close_timeout, data);
}

static void
close_selection (HhShell *shell)
{
  if (shell->view == HH_VIEW_SWITCHER)
    {
      GListModel *model;
      g_autoptr (HhToplevel) toplevel = NULL;

      if (shell->toplevels == NULL || shell->switcher_cards->len == 0)
        return;

      model = hh_toplevel_manager_get_model (shell->toplevels);
      toplevel = g_list_model_get_item (model, shell->switcher_index);

      if (toplevel != NULL)
        force_close_toplevel (shell, toplevel);

      return;
    }

  /* On the home grid, X quits the highlighted app if it is running. */
  {
    GtkWidget *focus = gtk_window_get_focus (shell->overlay_window);
    HhApp *app = focus != NULL ? g_object_get_data (G_OBJECT (focus), "hh-app") : NULL;
    HhToplevel *toplevel = app != NULL ? find_running_toplevel (shell, app) : NULL;

    if (toplevel != NULL)
      force_close_toplevel (shell, toplevel);
  }
}

/* ------------------------------------------------------------ input ---- */

static void
activate_focused (HhShell *shell)
{
  GtkWidget *focus = gtk_window_get_focus (shell->overlay_window);

  if (shell->view == HH_VIEW_SWITCHER)
    {
      activate_switcher_selection (shell);
      return;
    }

  if (GTK_IS_BUTTON (focus))
    gtk_widget_activate (focus);
  else
    focus_first_app (shell);
}

/* Forwards D-pad directions as arrow keys and button A as Enter key to the
 * currently active app (unless the app has native gamepad support and is listed
 * in native-gamepad.list). Tracks the one keycode held down so a release is
 * delivered even if the launcher opened while the button was held. */
static void
forward_pad_as_keyboard_key (HhShell *shell, HhPadButton button, gboolean pressed)
{
  guint16 keycode;

  switch (button)
    {
    case HH_PAD_UP:    keycode = KEY_UP;    break;
    case HH_PAD_DOWN:  keycode = KEY_DOWN;  break;
    case HH_PAD_LEFT:  keycode = KEY_LEFT;  break;
    case HH_PAD_RIGHT: keycode = KEY_RIGHT; break;
    case HH_PAD_A:     keycode = KEY_ENTER; break;
    default: return;
    }

  if (shell->vkbd == NULL)
    return;

  if (pressed)
    {
      HhToplevel *active;

      if (shell->overlay_visible)
        return;

      active = find_active_toplevel (shell);
      if (active == NULL || !app_wants_keyboard_passthrough (shell, active))
        return;

      shell->passthrough_keycode = keycode;
      hh_vkbd_send_key_state (shell->vkbd, keycode, TRUE);
    }
  else if (shell->passthrough_keycode == keycode)
    {
      shell->passthrough_keycode = 0;
      hh_vkbd_send_key_state (shell->vkbd, keycode, FALSE);
    }
}

/* ------------------------------------------------------------- pointer */

/* True wherever the left stick should drive the pointer instead of doing
 * nothing: the shell's own launcher/switcher, or a desktop app that opted
 * into keyboard-passthrough.list (which, despite the name, marks apps that
 * need help from both the virtual keyboard and the virtual pointer). */
static gboolean
pointer_context_active (HhShell *shell)
{
  HhToplevel *active;

  if (shell->overlay_visible)
    return TRUE;

  active = find_active_toplevel (shell);
  return active != NULL && app_wants_keyboard_passthrough (shell, active);
}

static void
get_output_size (HhShell *shell, int *width, int *height)
{
  GdkDisplay *display = gtk_widget_get_display (GTK_WIDGET (shell->overlay_window));
  GListModel *monitors = gdk_display_get_monitors (display);
  guint n = g_list_model_get_n_items (monitors);

  /* A guess for the pathological case of no monitor reported at all; real
   * use always has exactly one (the panel), which is the whole point of
   * this being a fixed-geometry handheld shell rather than a desktop one. */
  *width = 1920;
  *height = 1200;

  if (n > 0)
    {
      g_autoptr (GdkMonitor) monitor = g_list_model_get_item (monitors, 0);
      GdkRectangle geometry;

      gdk_monitor_get_geometry (monitor, &geometry);
      *width = geometry.width;
      *height = geometry.height;
    }
}

/* Tucks the pointer into the top-left corner rather than truly hiding it:
 * the compositor's own cursor (see the pointer_x/y field comment) has no
 * "hide" of its own once real motion has made it visible, so this is the
 * closest thing to making it unobtrusive when a native-gamepad game takes
 * over, or when the stick has just sat still for a while (see
 * on_pointer_idle_timeout()). Only meaningful once hh_vpointer has actually
 * sent a motion. */
static void
park_pointer_offscreen (HhShell *shell)
{
  int width, height;

  g_clear_handle_id (&shell->pointer_idle_source, g_source_remove);

  if (shell->vpointer == NULL)
    return;

  get_output_size (shell, &width, &height);
  hh_vpointer_send_motion_absolute (shell->vpointer, 0, 0, width, height);
}

static gboolean
on_pointer_idle_timeout (gpointer user_data)
{
  HhShell *shell = user_data;

  shell->pointer_idle_source = 0;
  park_pointer_offscreen (shell);

  return G_SOURCE_REMOVE;
}

static void
on_stick_motion (HhGamepad *gamepad, double dx, double dy, gpointer user_data)
{
  HhShell *shell = user_data;
  int width, height;

  if (shell->vpointer == NULL || shell->osk_visible || !pointer_context_active (shell))
    return;

  get_output_size (shell, &width, &height);

  shell->pointer_x = CLAMP (shell->pointer_x + dx, 0, width);
  shell->pointer_y = CLAMP (shell->pointer_y + dy, 0, height);

  /* Every real stick push counts as activity: push the idle deadline back
   * out rather than letting a still-in-progress swipe get cut off mid-way. */
  g_clear_handle_id (&shell->pointer_idle_source, g_source_remove);
  shell->pointer_idle_source = g_timeout_add (POINTER_IDLE_HIDE_MS, on_pointer_idle_timeout, shell);

  hh_vpointer_send_motion_absolute (shell->vpointer, shell->pointer_x, shell->pointer_y,
                                    width, height);
}

static void
forward_stick_click (HhShell *shell, gboolean pressed)
{
  if (shell->vpointer == NULL || shell->osk_visible || !pointer_context_active (shell))
    return;

  hh_vpointer_send_button (shell->vpointer, BTN_LEFT, pressed);
}

static void
navigate (HhShell *shell, GtkDirectionType direction)
{
  if (shell->view == HH_VIEW_SWITCHER)
    {
      if (direction == GTK_DIR_LEFT)
        step_switcher (shell, -1);
      else if (direction == GTK_DIR_RIGHT)
        step_switcher (shell, 1);
      return;
    }

  if (shell->power_popover != NULL && gtk_widget_get_visible (shell->power_popover))
    {
      gtk_widget_child_focus (shell->power_popover, direction);
      return;
    }

  GtkWidget *focus = gtk_window_get_focus (shell->overlay_window);

  if (focus == shell->settings_button)
    {
      if (direction == GTK_DIR_RIGHT && shell->power_button != NULL)
        {
          gtk_widget_grab_focus (shell->power_button);
          return;
        }
      if (direction == GTK_DIR_DOWN)
        {
          focus_first_app (shell);
          return;
        }
      return;
    }

  if (focus == shell->power_button)
    {
      if (direction == GTK_DIR_LEFT && shell->settings_button != NULL)
        {
          gtk_widget_grab_focus (shell->settings_button);
          return;
        }
      if (direction == GTK_DIR_DOWN)
        {
          focus_first_app (shell);
          return;
        }
      return;
    }

  /* GtkFlowBox's own focus() vfunc reports success (TRUE) even when it hits
   * the top row and can't actually move any further - it just leaves focus
   * where it was. So the escape-to-top-bar logic below has to compare focus
   * before/after rather than trust the return value. */
  gtk_widget_child_focus (shell->app_grid, direction);

  if (gtk_window_get_focus (shell->overlay_window) == focus)
    {
      if (direction == GTK_DIR_UP)
        {
          if (shell->settings_button != NULL)
            gtk_widget_grab_focus (shell->settings_button);
          else if (shell->power_button != NULL)
            gtk_widget_grab_focus (shell->power_button);
          return;
        }

      if (focus == NULL)
        focus_first_app (shell);
    }
}

static void
toggle_all_apps (HhShell *shell)
{
  gboolean show_all = !hh_app_catalog_get_show_all (shell->catalog);

  hh_app_catalog_set_show_all (shell->catalog, show_all);

  if (shell->settings != NULL)
    g_settings_set_boolean (shell->settings, "show-all-apps", show_all);

  rebuild_app_grid (shell);
  focus_first_app (shell);
}

static gboolean
on_guide_held (gpointer user_data)
{
  HhShell *shell = user_data;

  shell->guide_hold_source = 0;
  shell->guide_handled = TRUE;

  step_switcher (shell, 1);

  return G_SOURCE_REMOVE;
}

/* Re-finds a card by app ID after a catalog reload rebuilds the grid from
 * scratch, so toggling a favorite does not bounce focus back to the first
 * app - falls back to the first app if the id is no longer in the model
 * (e.g. unfavoriting the one app that was only there because it was
 * favorited). */
static void
focus_app_by_id (HhShell *shell, const char *id)
{
  for (GtkWidget *child = gtk_widget_get_first_child (shell->app_grid);
       child != NULL;
       child = gtk_widget_get_next_sibling (child))
    {
      GtkWidget *button = gtk_flow_box_child_get_child (GTK_FLOW_BOX_CHILD (child));
      HhApp *app = button != NULL ? g_object_get_data (G_OBJECT (button), "hh-app") : NULL;

      if (app != NULL && g_strcmp0 (hh_app_get_id (app), id) == 0)
        {
          gtk_widget_grab_focus (button);
          return;
        }
    }

  focus_first_app (shell);
}

/* Y's secondary action: pinning an app spotted in the "show all" view into
 * the curated library, without touching the curated file itself - see
 * hh_app_catalog_set_favorite(). Only armed while browsing "show all",
 * since that is the only place pinning (or un-pinning something already
 * pinned) makes sense; the curated file's own entries are not editable
 * this way. */
static void
toggle_focused_favorite (HhShell *shell)
{
  GtkWidget *focus;
  HhApp *app;
  g_autofree char *id = NULL;

  if (!shell->overlay_visible || shell->view != HH_VIEW_HOME ||
      !hh_app_catalog_get_show_all (shell->catalog))
    return;

  focus = gtk_window_get_focus (shell->overlay_window);
  app = focus != NULL ? g_object_get_data (G_OBJECT (focus), "hh-app") : NULL;
  if (app == NULL)
    return;

  /* hh_app_catalog_set_favorite() reloads the catalog, which rebuilds the
   * grid and frees this HhApp (and the id string inside it) along with the
   * old card - grab an independent copy first. */
  id = g_strdup (hh_app_get_id (app));

  hh_app_catalog_set_favorite (shell->catalog, id, !hh_app_catalog_is_favorite (shell->catalog, id));
  focus_app_by_id (shell, id);
}

static gboolean
on_favorite_held (gpointer user_data)
{
  HhShell *shell = user_data;

  shell->favorite_hold_source = 0;
  shell->favorite_held = TRUE;

  toggle_focused_favorite (shell);

  return G_SOURCE_REMOVE;
}

static void
on_pad_button (HhGamepad *gamepad, int button_value, gboolean pressed, gpointer user_data)
{
  HhShell *shell = user_data;
  HhPadButton button = (HhPadButton) button_value;

  /* The guide button is the only thing the shell reacts to while a game is
   * playing; everything else belongs to the game. */
  if (button == HH_PAD_GUIDE)
    {
      if (pressed)
        {
          shell->guide_handled = FALSE;
          g_clear_handle_id (&shell->guide_hold_source, g_source_remove);
          shell->guide_hold_source = g_timeout_add (GUIDE_HOLD_MS, on_guide_held, shell);
        }
      else
        {
          g_clear_handle_id (&shell->guide_hold_source, g_source_remove);

          if (shell->guide_handled)
            activate_switcher_selection (shell);  /* held: commit the switch */
          else
            toggle_home (shell);                  /* tapped: go home */
        }

      return;
    }

  /* Start summons the on-screen keyboard over whatever is running, the same
   * way Guide summons the launcher. It only makes sense while a game owns
   * the screen; inside our own overlay there is nothing to type into. */
  if (button == HH_PAD_START && pressed && !shell->overlay_visible)
    {
      toggle_osk (shell);
      return;
    }

  if (shell->osk_visible)
    {
      if (pressed)
        hh_osk_handle_button (shell->osk, button);
      return;
    }

  if (shell->overlay_visible && shell->view == HH_VIEW_SETTINGS)
    {
      if (pressed)
        hh_settings_handle_button (shell->settings_page, button);
      return;
    }

  /* Y is a tap/hold pair like Guide above it: tapped, it toggles "show all
   * apps" (see toggle_all_apps()); held on a focused card while "show all"
   * is active, it pins that app into the curated library instead (see
   * toggle_focused_favorite()). Needs its own press/release handling here,
   * ahead of the press-only switch below, the same reason Guide does. */
  if (button == HH_PAD_Y)
    {
      if (pressed)
        {
          shell->favorite_held = FALSE;
          g_clear_handle_id (&shell->favorite_hold_source, g_source_remove);
          shell->favorite_hold_source = g_timeout_add (GUIDE_HOLD_MS, on_favorite_held, shell);
        }
      else
        {
          g_clear_handle_id (&shell->favorite_hold_source, g_source_remove);

          if (!shell->favorite_held && shell->overlay_visible && shell->view == HH_VIEW_HOME)
            toggle_all_apps (shell);
        }

      return;
    }

  if (button == HH_PAD_UP || button == HH_PAD_DOWN ||
      button == HH_PAD_LEFT || button == HH_PAD_RIGHT ||
      button == HH_PAD_A)
    forward_pad_as_keyboard_key (shell, button, pressed);

  if (button == HH_PAD_STICK_CLICK)
    {
      forward_stick_click (shell, pressed);
      return;
    }

  if (!shell->overlay_visible || !pressed)
    return;

  switch (button)
    {
    case HH_PAD_UP:     navigate (shell, GTK_DIR_UP); break;
    case HH_PAD_DOWN:   navigate (shell, GTK_DIR_DOWN); break;
    case HH_PAD_LEFT:   navigate (shell, GTK_DIR_LEFT); break;
    case HH_PAD_RIGHT:  navigate (shell, GTK_DIR_RIGHT); break;

    case HH_PAD_A:      activate_focused (shell); break;
    case HH_PAD_B:
      if (shell->power_popover != NULL && gtk_widget_get_visible (shell->power_popover))
        {
          gtk_popover_popdown (GTK_POPOVER (shell->power_popover));
          if (shell->power_button != NULL)
            gtk_widget_grab_focus (shell->power_button);
        }
      else
        {
          hide_overlay (shell);
        }
      break;
    case HH_PAD_X:      close_selection (shell); break;

    case HH_PAD_L1:
      if (shell->view == HH_VIEW_SWITCHER)
        step_switcher (shell, -1);
      else
        navigate (shell, GTK_DIR_UP);
      break;

    case HH_PAD_R1:
      if (shell->view == HH_VIEW_SWITCHER)
        step_switcher (shell, 1);
      else
        navigate (shell, GTK_DIR_DOWN);
      break;

    case HH_PAD_START:
    case HH_PAD_SELECT:
      step_switcher (shell, 1);
      break;

    default:
      break;
    }
}

/* Keyboard equivalents, so the shell can be developed and tested on a
 * laptop without a controller plugged in. */
static gboolean
on_overlay_key (GtkEventControllerKey *controller, guint keyval, guint keycode,
                GdkModifierType state, gpointer user_data)
{
  HhShell *shell = user_data;

  switch (keyval)
    {
    case GDK_KEY_Escape:
    case GDK_KEY_BackSpace:
      if (shell->power_popover != NULL && gtk_widget_get_visible (shell->power_popover))
        {
          gtk_popover_popdown (GTK_POPOVER (shell->power_popover));
          if (shell->power_button != NULL)
            gtk_widget_grab_focus (shell->power_button);
          return GDK_EVENT_STOP;
        }
      hide_overlay (shell);
      return GDK_EVENT_STOP;

    case GDK_KEY_F5:
      hh_app_catalog_set_show_all (shell->catalog,
                                   !hh_app_catalog_get_show_all (shell->catalog));
      rebuild_app_grid (shell);
      return GDK_EVENT_STOP;

    case GDK_KEY_Delete:
      close_selection (shell);
      return GDK_EVENT_STOP;

    case GDK_KEY_Left:
      if (shell->view == HH_VIEW_SWITCHER)
        {
          step_switcher (shell, -1);
          return GDK_EVENT_STOP;
        }
      break;

    case GDK_KEY_Right:
      if (shell->view == HH_VIEW_SWITCHER)
        {
          step_switcher (shell, 1);
          return GDK_EVENT_STOP;
        }
      break;

    /* Lets the app grid escape upward into the top bar's settings/power
     * controls, and back down again, the same way the gamepad D-pad
     * already does via navigate(). Plain GtkBox layout has no built-in
     * directional keynav, so without this Up/Down do nothing here. */
    case GDK_KEY_Up:
      if (shell->view == HH_VIEW_HOME)
        {
          navigate (shell, GTK_DIR_UP);
          return GDK_EVENT_STOP;
        }
      break;

    case GDK_KEY_Down:
      if (shell->view == HH_VIEW_HOME)
        {
          navigate (shell, GTK_DIR_DOWN);
          return GDK_EVENT_STOP;
        }
      break;

    case GDK_KEY_Return:
    case GDK_KEY_KP_Enter:
      if (shell->view == HH_VIEW_SWITCHER)
        {
          activate_switcher_selection (shell);
          return GDK_EVENT_STOP;
        }
      break;

    default:
      break;
    }

  return GDK_EVENT_PROPAGATE;
}

/* ------------------------------------------------------------ commands - */

static void
on_ipc_command (HhIpc *ipc, const char *command, gpointer user_data)
{
  HhShell *shell = user_data;

  g_debug ("compositor says: %s", command);

  if (g_strcmp0 (command, "home-toggle") == 0)
    toggle_home (shell);
  else if (g_strcmp0 (command, "home-show") == 0)
    show_overlay (shell, HH_VIEW_HOME);
  else if (g_strcmp0 (command, "overlay-hide") == 0)
    hide_overlay (shell);
  else if (g_strcmp0 (command, "switcher-next") == 0)
    step_switcher (shell, 1);
  else if (g_strcmp0 (command, "switcher-prev") == 0)
    step_switcher (shell, -1);
  else if (g_strcmp0 (command, "switcher-commit") == 0)
    activate_switcher_selection (shell);
  else if (g_strcmp0 (command, "osk-toggle") == 0)
    toggle_osk (shell);
  else if (g_strcmp0 (command, "apps-present") == 0)
    shell->apps_running = TRUE;
  else if (g_strcmp0 (command, "apps-empty") == 0)
    shell->apps_running = FALSE;
  else if (g_strcmp0 (command, "quit-request") == 0)
    g_application_quit (G_APPLICATION (shell->application));
  else
    g_debug ("ignoring unknown compositor command: %s", command);
}

/* Drops launch_pids entries for apps that are no longer running, whether
 * they quit on their own, were closed politely, or were force-killed.
 * Without this a PID could eventually be recycled by the kernel and a later
 * force-close would kill an unrelated process. */
static void
prune_launch_pids (HhShell *shell, GListModel *model)
{
  g_autoptr (GHashTable) running_ids = g_hash_table_new (g_str_hash, g_str_equal);
  guint n = g_list_model_get_n_items (model);
  GHashTableIter iter;
  gpointer key;

  for (guint i = 0; i < n; i++)
    {
      g_autoptr (HhToplevel) toplevel = g_list_model_get_item (model, i);
      GAppInfo *info = hh_toplevel_get_app_info (toplevel);
      const char *id = info != NULL ? g_app_info_get_id (info) : NULL;

      if (id != NULL)
        g_hash_table_add (running_ids, (gpointer) id);
    }

  g_hash_table_iter_init (&iter, shell->launch_pids);
  while (g_hash_table_iter_next (&iter, &key, NULL))
    {
      if (!g_hash_table_contains (running_ids, key))
        g_hash_table_iter_remove (&iter);
    }
}

static void
on_toplevels_changed (GListModel *model, guint position, guint removed, guint added,
                      gpointer user_data)
{
  HhShell *shell = user_data;

  shell->apps_running = g_list_model_get_n_items (model) > 0;

  prune_launch_pids (shell, model);
  update_running_badges (shell);

  if (shell->overlay_visible && shell->view == HH_VIEW_SWITCHER)
    {
      rebuild_switcher (shell);

      if (shell->switcher_cards->len == 0)
        show_overlay (shell, HH_VIEW_HOME);
      else
        select_switcher_index (shell, MIN (shell->switcher_index,
                                           shell->switcher_cards->len - 1));
    }
}

static void
on_catalog_changed (GListModel *model, guint position, guint removed, guint added,
                    gpointer user_data)
{
  rebuild_app_grid ((HhShell *) user_data);
}

/* ------------------------------------------------------------ startup -- */

static void
load_style (void)
{
  g_autoptr (GtkCssProvider) provider = gtk_css_provider_new ();

  gtk_css_provider_load_from_resource (provider, "/com/ubuntu/HandheldShell/style.css");
  gtk_style_context_add_provider_for_display (gdk_display_get_default (),
                                              GTK_STYLE_PROVIDER (provider),
                                              GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
}

static GSettings *
try_get_settings (void)
{
  GSettingsSchemaSource *source = g_settings_schema_source_get_default ();
  g_autoptr (GSettingsSchema) schema = NULL;

  if (source != NULL)
    schema = g_settings_schema_source_lookup (source, SETTINGS_SCHEMA, TRUE);

  if (schema == NULL)
    {
      g_warning ("schema %s not installed; using built-in defaults", SETTINGS_SCHEMA);
      return NULL;
    }

  return g_settings_new (SETTINGS_SCHEMA);
}

/* Keep the highlight on whatever actually has focus, whether it got there
 * from the d-pad, the keyboard or a click. */
static void
on_focus_widget_changed (GtkWindow *window, GParamSpec *pspec, gpointer user_data)
{
  HhShell *shell = user_data;
  GtkWidget *focus = gtk_window_get_focus (window);

  if (shell->selected_card != NULL && shell->selected_card != focus)
    gtk_widget_remove_css_class (shell->selected_card, "selected");

  shell->selected_card = NULL;

  if (focus != NULL && (gtk_widget_has_css_class (focus, "app-card") ||
                        gtk_widget_has_css_class (focus, "settings-button") ||
                        gtk_widget_has_css_class (focus, "power-button") ||
                        gtk_widget_has_css_class (focus, "power-option-button") ||
                        gtk_widget_has_css_class (focus, "settings-row") ||
                        gtk_widget_has_css_class (focus, "settings-option-row") ||
                        gtk_widget_has_css_class (focus, "settings-entry")))
    {
      gtk_widget_add_css_class (focus, "selected");
      shell->selected_card = focus;
    }
}

static void
on_overlay_mapped (GtkWidget *widget, gpointer user_data)
{
  HhShell *shell = user_data;

  /* Focus set before the surface is mapped does not stick. */
  if (shell->view == HH_VIEW_HOME)
    focus_first_app (shell);
}

static void
build_overlay_window (HhShell *shell)
{
  GtkWidget *window = gtk_window_new ();
  GtkWidget *stack = gtk_stack_new ();
  GtkEventController *keys;

  gtk_layer_init_for_window (GTK_WINDOW (window));
  gtk_layer_set_namespace (GTK_WINDOW (window), "ubuntu-handheld-shell");
  gtk_layer_set_layer (GTK_WINDOW (window), GTK_LAYER_SHELL_LAYER_OVERLAY);
  gtk_layer_set_keyboard_mode (GTK_WINDOW (window), GTK_LAYER_SHELL_KEYBOARD_MODE_EXCLUSIVE);

  for (int edge = 0; edge < GTK_LAYER_SHELL_EDGE_ENTRY_NUMBER; edge++)
    gtk_layer_set_anchor (GTK_WINDOW (window), edge, TRUE);

  gtk_layer_set_exclusive_zone (GTK_WINDOW (window), -1);

  gtk_widget_add_css_class (window, "shell-overlay");

  gtk_stack_set_transition_type (GTK_STACK (stack), GTK_STACK_TRANSITION_TYPE_CROSSFADE);
  gtk_stack_set_transition_duration (GTK_STACK (stack), 180);

  shell->stack = GTK_STACK (stack);
  shell->overlay_window = GTK_WINDOW (window);

  gtk_stack_add_named (GTK_STACK (stack), build_home_page (shell), "home");
  gtk_stack_add_named (GTK_STACK (stack), build_switcher_page (shell), "switcher");

  shell->settings_page = HH_SETTINGS (hh_settings_new (shell->ipc, shell->bluetooth));
  g_signal_connect_swapped (shell->settings_page, "closed", G_CALLBACK (hide_overlay), shell);
  gtk_stack_add_named (GTK_STACK (stack), GTK_WIDGET (shell->settings_page), "settings");

  gtk_window_set_child (GTK_WINDOW (window), stack);

  keys = gtk_event_controller_key_new ();
  g_signal_connect (keys, "key-pressed", G_CALLBACK (on_overlay_key), shell);
  gtk_widget_add_controller (window, keys);

  g_signal_connect (window, "notify::focus-widget",
                    G_CALLBACK (on_focus_widget_changed), shell);
  g_signal_connect (window, "map", G_CALLBACK (on_overlay_mapped), shell);

  gtk_application_add_window (GTK_APPLICATION (shell->application), GTK_WINDOW (window));
}

static void
on_osk_closed (HhOsk *osk, gpointer user_data)
{
  hide_osk (user_data);
}

static void
build_osk_window (HhShell *shell)
{
  GtkWidget *window = gtk_window_new ();
  GtkWidget *box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  static const HintSpec hints[] = {
    { HH_PAD_A, "Type", NULL },
    { HH_PAD_B, "Close", NULL },
    { HH_PAD_X, "Backspace", NULL },
    { HH_PAD_Y, "Shift", NULL },
    { HH_PAD_NONE, NULL, NULL }
  };

  gtk_layer_init_for_window (GTK_WINDOW (window));
  gtk_layer_set_namespace (GTK_WINDOW (window), "ubuntu-handheld-shell-osk");
  gtk_layer_set_layer (GTK_WINDOW (window), GTK_LAYER_SHELL_LAYER_OVERLAY);

  /* Never takes keyboard focus: the whole point of the panel is that the
   * game or app underneath keeps it, and keys typed here go out through the
   * virtual keyboard protocol instead of Wayland keyboard focus. */
  gtk_layer_set_keyboard_mode (GTK_WINDOW (window), GTK_LAYER_SHELL_KEYBOARD_MODE_NONE);

  gtk_layer_set_anchor (GTK_WINDOW (window), GTK_LAYER_SHELL_EDGE_BOTTOM, TRUE);
  gtk_layer_set_anchor (GTK_WINDOW (window), GTK_LAYER_SHELL_EDGE_LEFT, TRUE);
  gtk_layer_set_anchor (GTK_WINDOW (window), GTK_LAYER_SHELL_EDGE_RIGHT, TRUE);

  gtk_widget_add_css_class (window, "osk-window");

  shell->osk = HH_OSK (hh_osk_new (shell->vkbd));
  g_signal_connect (shell->osk, "closed", G_CALLBACK (on_osk_closed), shell);

  gtk_box_append (GTK_BOX (box), GTK_WIDGET (shell->osk));
  gtk_box_append (GTK_BOX (box), build_hint_bar (shell, hints));

  gtk_window_set_child (GTK_WINDOW (window), box);

  shell->osk_window = GTK_WINDOW (window);

  gtk_application_add_window (GTK_APPLICATION (shell->application), GTK_WINDOW (window));
}

/* Stops the startup auto-pair scan (see on_activate()) the moment any
 * controller becomes available by any means, Bluetooth or not - it has
 * already done its job, or been beaten to it. */
static void
on_gamepad_devices_changed_for_autopair (HhGamepad *gamepad, gpointer user_data)
{
  HhShell *shell = user_data;

  if (hh_gamepad_get_n_devices (gamepad) > 0)
    hh_bluetooth_manager_stop_autopair_scan (shell->bluetooth);
}

static void
on_activate (GtkApplication *application, gpointer user_data)
{
  HhShell *shell = user_data;

  if (shell->overlay_window != NULL)
    {
      show_overlay (shell, HH_VIEW_HOME);
      return;
    }

  if (!gtk_layer_is_supported ())
    {
      g_printerr ("This compositor does not support wlr-layer-shell.\n"
                  "Run ubuntu-handheld-shell inside ubuntu-handheld-compositor.\n");
      g_application_quit (G_APPLICATION (application));
      return;
    }

  load_style ();

  /* A games handheld is a dark-UI device; do not follow the desktop's
   * light/dark preference. */
  adw_style_manager_set_color_scheme (adw_style_manager_get_default (),
                                      ADW_COLOR_SCHEME_FORCE_DARK);

  shell->settings = try_get_settings ();
  shell->catalog = hh_app_catalog_new ();
  shell->bluetooth = hh_bluetooth_manager_new ();
  shell->native_gamepad_ids = load_native_gamepad_list ();
  shell->launch_pids = g_hash_table_new_full (g_str_hash, g_str_equal, g_free, NULL);
  shell->gamepad = hh_gamepad_new ();
  shell->ipc = hh_ipc_new ();

  /* Out-of-the-box: nothing plugged in and nothing already paired means
   * there is no way to drive this shell yet besides a keyboard, so go
   * looking for a controller in pairing mode rather than waiting for the
   * user to find Settings > Bluetooth on a device with no controller to
   * navigate there with. Cancelled the moment any controller shows up,
   * Bluetooth or otherwise (see on_gamepad_devices_changed_for_autopair). */
  g_signal_connect (shell->gamepad, "devices-changed",
                    G_CALLBACK (on_gamepad_devices_changed_for_autopair), shell);
  if (hh_gamepad_get_n_devices (shell->gamepad) == 0)
    hh_bluetooth_manager_start_autopair_scan (shell->bluetooth);
  shell->switcher_cards = g_ptr_array_new ();
  shell->hint_glyphs = g_ptr_array_new_with_free_func ((GDestroyNotify) hint_glyph_free);

  if (shell->settings != NULL)
    {
      hh_app_catalog_set_show_all (shell->catalog,
                                   g_settings_get_boolean (shell->settings, "show-all-apps"));
      hh_app_catalog_set_sort_order (shell->catalog,
                                     g_settings_get_enum (shell->settings, "sort-order"));
    }

  build_background_window (shell);
  build_overlay_window (shell);

  /* NULL when the compositor does not offer the protocol (e.g. run outside
   * ubuntu-handheld-compositor); the keyboard still shows but cannot type. */
  shell->vkbd = hh_vkbd_new ();
  build_osk_window (shell);

  /* NULL when the compositor does not offer the protocol; the stick then
   * simply does nothing outside the launcher's own d-pad-driven nav. */
  shell->vpointer = hh_vpointer_new ();
  {
    int width, height;

    get_output_size (shell, &width, &height);
    shell->pointer_x = width / 2.0;
    shell->pointer_y = height / 2.0;
  }

  /* Must come after the windows exist: binding the protocol needs a display,
   * and the manager immediately reports any toplevels already open. */
  shell->toplevels = hh_toplevel_manager_new ();

  if (shell->toplevels != NULL)
    {
      GListModel *model = hh_toplevel_manager_get_model (shell->toplevels);

      g_signal_connect (model, "items-changed", G_CALLBACK (on_toplevels_changed), shell);
      shell->apps_running = g_list_model_get_n_items (model) > 0;
    }

  g_signal_connect (hh_app_catalog_get_model (shell->catalog), "items-changed",
                    G_CALLBACK (on_catalog_changed), shell);
  g_signal_connect (shell->gamepad, "button", G_CALLBACK (on_pad_button), shell);
  g_signal_connect (shell->gamepad, "stick-motion", G_CALLBACK (on_stick_motion), shell);
  g_signal_connect_swapped (shell->gamepad, "kind-changed",
                            G_CALLBACK (refresh_hint_glyphs), shell);
  g_signal_connect (shell->ipc, "command", G_CALLBACK (on_ipc_command), shell);

  rebuild_app_grid (shell);
  show_overlay (shell, HH_VIEW_HOME);
}

static void
shell_dispose (HhShell *shell)
{
  g_clear_handle_id (&shell->guide_hold_source, g_source_remove);
  g_clear_handle_id (&shell->favorite_hold_source, g_source_remove);
  g_clear_handle_id (&shell->pointer_idle_source, g_source_remove);
  g_clear_handle_id (&shell->launch_timeout, g_source_remove);
  g_clear_pointer (&shell->switcher_cards, g_ptr_array_unref);
  g_clear_pointer (&shell->hint_glyphs, g_ptr_array_unref);
  g_clear_pointer (&shell->native_gamepad_ids, g_hash_table_unref);
  g_clear_pointer (&shell->launch_pids, g_hash_table_unref);
  g_clear_object (&shell->catalog);
  g_clear_object (&shell->bluetooth);
  g_clear_object (&shell->gamepad);
  g_clear_object (&shell->toplevels);
  g_clear_object (&shell->ipc);
  g_clear_object (&shell->vkbd);
  g_clear_object (&shell->vpointer);
  g_clear_object (&shell->settings);
}

static void
setup_gtk_decoration_overrides (void)
{
  GSettingsSchemaSource *source = g_settings_schema_source_get_default ();
  g_autoptr (GSettingsSchema) schema = NULL;

  if (source != NULL)
    schema = g_settings_schema_source_lookup (source, "org.gnome.desktop.wm.preferences", TRUE);

  if (schema != NULL)
    {
      g_autoptr (GSettings) wm_settings = g_settings_new ("org.gnome.desktop.wm.preferences");
      if (wm_settings != NULL)
        g_settings_set_string (wm_settings, "button-layout", "");
    }

  static const char * const gtk_versions[] = { "gtk-3.0", "gtk-4.0", NULL };
  const char *config_dir = g_get_user_config_dir ();

  static const char css_rules[] =
    "/* Ubuntu Handheld Shell window controls override */\n"
    "windowcontrols,\n"
    "windowcontrols button,\n"
    "windowcontrols > button,\n"
    "headerbar button.titlebutton,\n"
    "headerbar button.minimize,\n"
    "headerbar button.maximize,\n"
    "headerbar button.close,\n"
    "titlebar button.titlebutton,\n"
    "titlebar button.minimize,\n"
    "titlebar button.maximize,\n"
    "titlebar button.close,\n"
    "button.titlebutton,\n"
    "button.minimize,\n"
    "button.maximize,\n"
    "button.close {\n"
    "    min-width: 0px;\n"
    "    min-height: 0px;\n"
    "    padding: 0px;\n"
    "    margin: 0px;\n"
    "    opacity: 0;\n"
    "    border-style: none;\n"
    "    background-image: none;\n"
    "    background-color: transparent;\n"
    "    box-shadow: none;\n"
    "}\n\n"
    "headerbar.default-decoration,\n"
    "titlebar.default-decoration {\n"
    "    min-height: 0px;\n"
    "    padding: 0px;\n"
    "    margin: 0px;\n"
    "    border-style: none;\n"
    "    background-image: none;\n"
    "    background-color: transparent;\n"
    "}\n";

  for (gsize i = 0; gtk_versions[i] != NULL; i++)
    {
      g_autofree char *dir = g_build_filename (config_dir, gtk_versions[i], NULL);
      g_autofree char *file = g_build_filename (dir, "gtk.css", NULL);

      g_mkdir_with_parents (dir, 0755);

      g_file_set_contents (file, css_rules, -1, NULL);
    }
}

int
main (int argc, char *argv[])
{
  g_autoptr (AdwApplication) application = NULL;
  HhShell shell = { 0 };
  int status;

  g_set_prgname ("ubuntu-handheld-shell");
  g_set_application_name ("Ubuntu Handheld Shell");

  setup_gtk_decoration_overrides ();

  application = adw_application_new ("com.ubuntu.HandheldShell", G_APPLICATION_DEFAULT_FLAGS);
  shell.application = application;

  g_signal_connect (application, "activate", G_CALLBACK (on_activate), &shell);

  status = g_application_run (G_APPLICATION (application), argc, argv);

  shell_dispose (&shell);

  return status;
}
