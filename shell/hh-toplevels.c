/*
 * Ubuntu Handheld Shell - running application tracking
 *
 * Wraps zwlr_foreign_toplevel_management_v1, which is how the shell learns
 * what is running without being the compositor. The compositor only offers
 * this protocol to the shell binary itself.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-toplevels.h"

#include "wlr-foreign-toplevel-management-unstable-v1-client-protocol.h"

#include <gdk/wayland/gdkwayland.h>
#include <gio/gdesktopappinfo.h>

#define FOREIGN_TOPLEVEL_VERSION 3

/* -------------------------------------------------------- HhToplevel */

struct _HhToplevel
{
  GObject parent_instance;

  struct zwlr_foreign_toplevel_handle_v1 *handle;
  HhToplevelManager *manager;   /* unowned; outlives the toplevel */

  char     *title;
  char     *app_id;
  gboolean  activated;
  gboolean  closed;

  /* Values staged by the protocol until the matching "done" event. */
  char     *pending_title;
  char     *pending_app_id;
  gboolean  pending_activated;

  GAppInfo *app_info;
  gboolean  app_info_resolved;
};

G_DEFINE_FINAL_TYPE (HhToplevel, hh_toplevel, G_TYPE_OBJECT)

enum
{
  PROP_0,
  PROP_TITLE,
  PROP_APP_ID,
  PROP_ACTIVATED,
  N_PROPS
};

static GParamSpec *properties[N_PROPS];

static void
hh_toplevel_get_property (GObject *object, guint prop_id, GValue *value, GParamSpec *pspec)
{
  HhToplevel *self = HH_TOPLEVEL (object);

  switch (prop_id)
    {
    case PROP_TITLE:     g_value_set_string (value, self->title); break;
    case PROP_APP_ID:    g_value_set_string (value, self->app_id); break;
    case PROP_ACTIVATED: g_value_set_boolean (value, self->activated); break;
    default: G_OBJECT_WARN_INVALID_PROPERTY_ID (object, prop_id, pspec);
    }
}

static void
hh_toplevel_finalize (GObject *object)
{
  HhToplevel *self = HH_TOPLEVEL (object);

  if (self->handle != NULL)
    zwlr_foreign_toplevel_handle_v1_destroy (self->handle);

  g_clear_pointer (&self->title, g_free);
  g_clear_pointer (&self->app_id, g_free);
  g_clear_pointer (&self->pending_title, g_free);
  g_clear_pointer (&self->pending_app_id, g_free);
  g_clear_object (&self->app_info);

  G_OBJECT_CLASS (hh_toplevel_parent_class)->finalize (object);
}

static void
hh_toplevel_class_init (HhToplevelClass *klass)
{
  GObjectClass *object_class = G_OBJECT_CLASS (klass);

  object_class->finalize = hh_toplevel_finalize;
  object_class->get_property = hh_toplevel_get_property;

  properties[PROP_TITLE] =
    g_param_spec_string ("title", NULL, NULL, NULL, G_PARAM_READABLE | G_PARAM_STATIC_STRINGS);
  properties[PROP_APP_ID] =
    g_param_spec_string ("app-id", NULL, NULL, NULL, G_PARAM_READABLE | G_PARAM_STATIC_STRINGS);
  properties[PROP_ACTIVATED] =
    g_param_spec_boolean ("activated", NULL, NULL, FALSE, G_PARAM_READABLE | G_PARAM_STATIC_STRINGS);

  g_object_class_install_properties (object_class, N_PROPS, properties);
}

static void
hh_toplevel_init (HhToplevel *self)
{
}

const char *
hh_toplevel_get_title (HhToplevel *self)
{
  g_return_val_if_fail (HH_IS_TOPLEVEL (self), NULL);
  return self->title;
}

const char *
hh_toplevel_get_app_id (HhToplevel *self)
{
  g_return_val_if_fail (HH_IS_TOPLEVEL (self), NULL);
  return self->app_id;
}

gboolean
hh_toplevel_get_activated (HhToplevel *self)
{
  g_return_val_if_fail (HH_IS_TOPLEVEL (self), FALSE);
  return self->activated;
}

/* Toolkits set app_id from a few different places, so try the obvious
 * spellings before falling back to a StartupWMClass scan. */
static GAppInfo *
resolve_app_info (const char *app_id)
{
  g_autofree char *desktop_id = NULL;
  g_autofree char *lowered = NULL;
  GDesktopAppInfo *info;
  g_autolist (GAppInfo) all = NULL;

  if (app_id == NULL || *app_id == '\0')
    return NULL;

  desktop_id = g_strconcat (app_id, ".desktop", NULL);
  info = g_desktop_app_info_new (desktop_id);
  if (info != NULL)
    return G_APP_INFO (info);

  lowered = g_ascii_strdown (desktop_id, -1);
  info = g_desktop_app_info_new (lowered);
  if (info != NULL)
    return G_APP_INFO (info);

  all = g_app_info_get_all ();
  for (GList *l = all; l != NULL; l = l->next)
    {
      const char *wm_class;

      if (!G_IS_DESKTOP_APP_INFO (l->data))
        continue;

      wm_class = g_desktop_app_info_get_startup_wm_class (l->data);
      if (wm_class != NULL && g_ascii_strcasecmp (wm_class, app_id) == 0)
        return g_object_ref (l->data);
    }

  return NULL;
}

GAppInfo *
hh_toplevel_get_app_info (HhToplevel *self)
{
  g_return_val_if_fail (HH_IS_TOPLEVEL (self), NULL);

  if (!self->app_info_resolved)
    {
      self->app_info = resolve_app_info (self->app_id);
      self->app_info_resolved = TRUE;
    }

  return self->app_info;
}

/* --------------------------------------------------- HhToplevelManager */

struct _HhToplevelManager
{
  GObject parent_instance;

  struct wl_registry                      *registry;
  struct zwlr_foreign_toplevel_manager_v1 *manager;
  struct wl_seat                          *seat;

  GListStore *model;
};

G_DEFINE_FINAL_TYPE (HhToplevelManager, hh_toplevel_manager, G_TYPE_OBJECT)

static void
move_to_front (HhToplevelManager *self, HhToplevel *toplevel)
{
  guint position;

  if (!g_list_store_find (self->model, toplevel, &position) || position == 0)
    return;

  g_debug ("move_to_front from %u of %u", position,
           g_list_model_get_n_items (G_LIST_MODEL (self->model)));

  g_object_ref (toplevel);
  g_list_store_remove (self->model, position);
  g_list_store_insert (self->model, 0, toplevel);
  g_object_unref (toplevel);
  g_debug ("  model now holds %u", g_list_model_get_n_items (G_LIST_MODEL (self->model)));
}

void
hh_toplevel_activate (HhToplevel *self)
{
  g_return_if_fail (HH_IS_TOPLEVEL (self));

  if (self->handle == NULL || self->manager == NULL || self->manager->seat == NULL)
    return;

  /* A minimised toplevel would otherwise be raised but stay hidden. */
  zwlr_foreign_toplevel_handle_v1_unset_minimized (self->handle);
  zwlr_foreign_toplevel_handle_v1_activate (self->handle, self->manager->seat);
}

void
hh_toplevel_close (HhToplevel *self)
{
  g_return_if_fail (HH_IS_TOPLEVEL (self));

  if (self->handle != NULL)
    zwlr_foreign_toplevel_handle_v1_close (self->handle);
}

/* ------------------------------------------------- protocol listeners */

static void
handle_title (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle, const char *title)
{
  HhToplevel *self = data;

  g_free (self->pending_title);
  self->pending_title = g_strdup (title);
}

static void
handle_app_id (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle, const char *app_id)
{
  HhToplevel *self = data;

  g_free (self->pending_app_id);
  self->pending_app_id = g_strdup (app_id);
}

static void
handle_output_enter (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle,
                     struct wl_output *output)
{
}

static void
handle_output_leave (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle,
                     struct wl_output *output)
{
}

static void
handle_state (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle,
              struct wl_array *states)
{
  HhToplevel *self = data;
  uint32_t *state;

  self->pending_activated = FALSE;

  wl_array_for_each (state, states)
    {
      if (*state == ZWLR_FOREIGN_TOPLEVEL_HANDLE_V1_STATE_ACTIVATED)
        self->pending_activated = TRUE;
    }
}

static void
handle_done (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle)
{
  HhToplevel *self = data;

  if (g_strcmp0 (self->title, self->pending_title) != 0)
    {
      g_free (self->title);
      self->title = g_strdup (self->pending_title);
      g_object_notify_by_pspec (G_OBJECT (self), properties[PROP_TITLE]);
    }

  if (g_strcmp0 (self->app_id, self->pending_app_id) != 0)
    {
      g_free (self->app_id);
      self->app_id = g_strdup (self->pending_app_id);
      self->app_info_resolved = FALSE;
      g_clear_object (&self->app_info);
      g_object_notify_by_pspec (G_OBJECT (self), properties[PROP_APP_ID]);
    }

  if (self->activated != self->pending_activated)
    {
      self->activated = self->pending_activated;
      g_object_notify_by_pspec (G_OBJECT (self), properties[PROP_ACTIVATED]);

      /* Keeping the model in most-recently-used order is what lets the
       * switcher default to "the app you were in before this one". */
      if (self->activated && self->manager != NULL)
        move_to_front (self->manager, self);

      g_debug ("toplevel done: app_id=%s title=%s activated=%d model=%u",
               self->app_id, self->title, self->activated,
               self->manager ? g_list_model_get_n_items (G_LIST_MODEL (self->manager->model)) : 0);
    }
}

static void
handle_closed (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle)
{
  HhToplevel *self = data;
  guint position;

  if (self->closed)
    return;

  g_debug ("toplevel closed: %s (%s)", self->app_id ? self->app_id : "?",
           self->title ? self->title : "?");

  self->closed = TRUE;

  if (self->manager != NULL &&
      g_list_store_find (self->manager->model, self, &position))
    g_list_store_remove (self->manager->model, position);
}

static void
handle_parent (void *data, struct zwlr_foreign_toplevel_handle_v1 *handle,
               struct zwlr_foreign_toplevel_handle_v1 *parent)
{
}

static const struct zwlr_foreign_toplevel_handle_v1_listener handle_listener = {
  .title = handle_title,
  .app_id = handle_app_id,
  .output_enter = handle_output_enter,
  .output_leave = handle_output_leave,
  .state = handle_state,
  .done = handle_done,
  .closed = handle_closed,
  .parent = handle_parent,
};

static void
manager_toplevel (void *data, struct zwlr_foreign_toplevel_manager_v1 *manager,
                  struct zwlr_foreign_toplevel_handle_v1 *handle)
{
  HhToplevelManager *self = data;
  HhToplevel *toplevel = g_object_new (HH_TYPE_TOPLEVEL, NULL);

  g_debug ("new toplevel handle %p", (void *) handle);

  toplevel->handle = handle;
  toplevel->manager = self;

  zwlr_foreign_toplevel_handle_v1_add_listener (handle, &handle_listener, toplevel);

  /* New windows go to the front: the user just asked for this one. */
  g_list_store_insert (self->model, 0, toplevel);
  g_object_unref (toplevel);
  g_debug ("  model now holds %u", g_list_model_get_n_items (G_LIST_MODEL (self->model)));
}

static void
manager_finished (void *data, struct zwlr_foreign_toplevel_manager_v1 *manager)
{
  HhToplevelManager *self = data;

  g_debug ("manager finished; dropping %u toplevel(s)",
           g_list_model_get_n_items (G_LIST_MODEL (self->model)));
  zwlr_foreign_toplevel_manager_v1_destroy (manager);
  self->manager = NULL;
  g_list_store_remove_all (self->model);
}

static const struct zwlr_foreign_toplevel_manager_v1_listener manager_listener = {
  .toplevel = manager_toplevel,
  .finished = manager_finished,
};

static void
registry_global (void *data, struct wl_registry *registry, uint32_t name,
                 const char *interface, uint32_t version)
{
  HhToplevelManager *self = data;

  if (g_strcmp0 (interface, zwlr_foreign_toplevel_manager_v1_interface.name) == 0)
    {
      self->manager = wl_registry_bind (registry, name,
                                        &zwlr_foreign_toplevel_manager_v1_interface,
                                        MIN (version, FOREIGN_TOPLEVEL_VERSION));
      zwlr_foreign_toplevel_manager_v1_add_listener (self->manager, &manager_listener, self);
    }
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
hh_toplevel_manager_finalize (GObject *object)
{
  HhToplevelManager *self = HH_TOPLEVEL_MANAGER (object);

  g_clear_object (&self->model);

  if (self->manager != NULL)
    zwlr_foreign_toplevel_manager_v1_destroy (self->manager);
  if (self->registry != NULL)
    wl_registry_destroy (self->registry);

  G_OBJECT_CLASS (hh_toplevel_manager_parent_class)->finalize (object);
}

static void
hh_toplevel_manager_class_init (HhToplevelManagerClass *klass)
{
  G_OBJECT_CLASS (klass)->finalize = hh_toplevel_manager_finalize;
}

static void
hh_toplevel_manager_init (HhToplevelManager *self)
{
  self->model = g_list_store_new (HH_TYPE_TOPLEVEL);
}

HhToplevelManager *
hh_toplevel_manager_new (void)
{
  GdkDisplay *display = gdk_display_get_default ();
  HhToplevelManager *self;
  struct wl_display *wl_display;
  GdkSeat *seat;

  if (!GDK_IS_WAYLAND_DISPLAY (display))
    {
      g_warning ("not running on Wayland; the task switcher will be empty");
      return NULL;
    }

  self = g_object_new (HH_TYPE_TOPLEVEL_MANAGER, NULL);

  wl_display = gdk_wayland_display_get_wl_display (GDK_WAYLAND_DISPLAY (display));

  seat = gdk_display_get_default_seat (display);
  if (seat != NULL)
    self->seat = gdk_wayland_seat_get_wl_seat (GDK_WAYLAND_SEAT (seat));

  self->registry = wl_display_get_registry (wl_display);
  wl_registry_add_listener (self->registry, &registry_listener, self);

  /* Two round trips: the first delivers the globals, the second delivers the
   * toplevels the manager announces as soon as it is bound. */
  wl_display_roundtrip (wl_display);
  wl_display_roundtrip (wl_display);

  if (self->manager == NULL)
    {
      g_warning ("compositor did not offer zwlr_foreign_toplevel_manager_v1; "
                 "app switching is unavailable");
      g_object_unref (self);
      return NULL;
    }

  return self;
}

GListModel *
hh_toplevel_manager_get_model (HhToplevelManager *self)
{
  g_return_val_if_fail (HH_IS_TOPLEVEL_MANAGER (self), NULL);
  return G_LIST_MODEL (self->model);
}
