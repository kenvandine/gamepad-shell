/*
 * Ubuntu Handheld Shell - curated application catalog
 *
 * The launcher shows a list curated by the OEM (or the user), expressed as
 * freedesktop desktop-file IDs in a plain text file. Entries that are not
 * installed are skipped silently so one list can be shipped across SKUs.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-app-catalog.h"

#include <gio/gio.h>

/* ------------------------------------------------------------------ HhApp */

struct _HhApp
{
  GObject parent_instance;

  char            *id;
  GDesktopAppInfo *info;
  guint            launches;
  gint64           last_used;
};

G_DEFINE_FINAL_TYPE (HhApp, hh_app, G_TYPE_OBJECT)

static void
hh_app_finalize (GObject *object)
{
  HhApp *self = HH_APP (object);

  g_clear_pointer (&self->id, g_free);
  g_clear_object (&self->info);

  G_OBJECT_CLASS (hh_app_parent_class)->finalize (object);
}

static void
hh_app_class_init (HhAppClass *klass)
{
  G_OBJECT_CLASS (klass)->finalize = hh_app_finalize;
}

static void
hh_app_init (HhApp *self)
{
}

static HhApp *
hh_app_new (const char *id, GDesktopAppInfo *info)
{
  HhApp *self = g_object_new (HH_TYPE_APP, NULL);

  self->id = g_strdup (id);
  self->info = g_object_ref (info);

  return self;
}

const char *
hh_app_get_id (HhApp *self)
{
  g_return_val_if_fail (HH_IS_APP (self), NULL);
  return self->id;
}

const char *
hh_app_get_name (HhApp *self)
{
  g_return_val_if_fail (HH_IS_APP (self), NULL);
  return g_app_info_get_display_name (G_APP_INFO (self->info));
}

GIcon *
hh_app_get_icon (HhApp *self)
{
  g_return_val_if_fail (HH_IS_APP (self), NULL);
  return g_app_info_get_icon (G_APP_INFO (self->info));
}

GDesktopAppInfo *
hh_app_get_info (HhApp *self)
{
  g_return_val_if_fail (HH_IS_APP (self), NULL);
  return self->info;
}

gint64
hh_app_get_last_used (HhApp *self)
{
  g_return_val_if_fail (HH_IS_APP (self), 0);
  return self->last_used;
}

guint
hh_app_get_launches (HhApp *self)
{
  g_return_val_if_fail (HH_IS_APP (self), 0);
  return self->launches;
}

/* ---------------------------------------------------------- HhAppCatalog */

struct _HhAppCatalog
{
  GObject parent_instance;

  GListStore  *model;
  GKeyFile    *usage;
  char        *usage_path;
  char        *list_path;
  gboolean     show_all;
  HhSortOrder  sort_order;

  /* Desktop-file IDs the user pinned from the "show all" view, on top of
   * whatever the curated list already has - see hh_app_catalog_set_favorite().
   * Persisted in the same file as launch usage, under a "Favorites" group,
   * since both are per-user state that has nothing to do with the curated
   * list itself. Owned strings, used as a set. */
  GHashTable  *favorites;

  GFileMonitor *list_monitor;
  guint         reload_source;
};

G_DEFINE_FINAL_TYPE (HhAppCatalog, hh_app_catalog, G_TYPE_OBJECT)

static void hh_app_catalog_reload (HhAppCatalog *self);

/* Search the standard XDG config path for the curated list, most specific
 * first, so a user override beats /etc/xdg which beats our shipped default. */
static char *
find_curated_list (void)
{
  const char * const *dirs;
  char *candidate;

  candidate = g_build_filename (g_get_user_config_dir (),
                                "ubuntu-handheld-shell", "apps.list", NULL);
  if (g_file_test (candidate, G_FILE_TEST_EXISTS))
    return candidate;
  g_free (candidate);

  dirs = g_get_system_config_dirs ();
  for (gsize i = 0; dirs != NULL && dirs[i] != NULL; i++)
    {
      candidate = g_build_filename (dirs[i], "ubuntu-handheld-shell", "apps.list", NULL);
      if (g_file_test (candidate, G_FILE_TEST_EXISTS))
        return candidate;
      g_free (candidate);
    }

  candidate = g_build_filename (HH_PKGDATADIR, "apps.list", NULL);
  if (g_file_test (candidate, G_FILE_TEST_EXISTS))
    return candidate;
  g_free (candidate);

  return NULL;
}

static void
load_usage (HhAppCatalog *self)
{
  g_autoptr (GError) error = NULL;
  g_auto (GStrv) favorite_ids = NULL;

  self->usage = g_key_file_new ();
  self->usage_path = g_build_filename (g_get_user_data_dir (),
                                       "ubuntu-handheld-shell", "usage.ini", NULL);

  if (!g_key_file_load_from_file (self->usage, self->usage_path, G_KEY_FILE_NONE, &error) &&
      !g_error_matches (error, G_FILE_ERROR, G_FILE_ERROR_NOENT))
    g_debug ("could not read %s: %s", self->usage_path, error->message);

  self->favorites = g_hash_table_new_full (g_str_hash, g_str_equal, g_free, NULL);
  favorite_ids = g_key_file_get_string_list (self->usage, "Favorites", "ids", NULL, NULL);
  if (favorite_ids != NULL)
    for (gsize i = 0; favorite_ids[i] != NULL; i++)
      g_hash_table_add (self->favorites, g_strdup (favorite_ids[i]));
}

static void
save_usage (HhAppCatalog *self)
{
  g_autoptr (GError) error = NULL;
  g_autofree char *dir = g_path_get_dirname (self->usage_path);
  g_autoptr (GPtrArray) favorite_ids = g_ptr_array_new ();
  GHashTableIter iter;
  gpointer key;

  if (g_mkdir_with_parents (dir, 0700) != 0)
    {
      g_warning ("cannot create %s: %s", dir, g_strerror (errno));
      return;
    }

  g_hash_table_iter_init (&iter, self->favorites);
  while (g_hash_table_iter_next (&iter, &key, NULL))
    g_ptr_array_add (favorite_ids, key);

  g_key_file_set_string_list (self->usage, "Favorites", "ids",
                              (const char * const *) favorite_ids->pdata, favorite_ids->len);

  if (!g_key_file_save_to_file (self->usage, self->usage_path, &error))
    g_warning ("cannot write %s: %s", self->usage_path, error->message);
}

static void
apply_usage (HhAppCatalog *self, HhApp *app)
{
  app->launches = (guint) g_key_file_get_integer (self->usage, app->id, "launches", NULL);
  app->last_used = g_key_file_get_int64 (self->usage, app->id, "last-used", NULL);
}

static int
compare_apps (gconstpointer a, gconstpointer b, gpointer user_data)
{
  HhAppCatalog *self = user_data;
  HhApp *left = HH_APP ((gpointer) a);
  HhApp *right = HH_APP ((gpointer) b);

  switch (self->sort_order)
    {
    case HH_SORT_RECENT:
      if (left->last_used != right->last_used)
        return left->last_used > right->last_used ? -1 : 1;
      G_GNUC_FALLTHROUGH;

    case HH_SORT_ALPHABETICAL:
      return g_utf8_collate (hh_app_get_name (left), hh_app_get_name (right));

    case HH_SORT_CURATED:
    default:
      /* Preserve the order of the curated file: the OEM put it there on
       * purpose, and a stable grid is what builds muscle memory. */
      return 0;
    }
}

static gboolean
should_show (GAppInfo *info)
{
  if (!g_app_info_should_show (info))
    return FALSE;

  /* Terminal-only programs have no place in a controller-driven launcher. */
  if (g_desktop_app_info_get_boolean (G_DESKTOP_APP_INFO (info), "Terminal"))
    return FALSE;

  return TRUE;
}

static void
append_all_installed (HhAppCatalog *self)
{
  g_autolist (GAppInfo) all = g_app_info_get_all ();

  for (GList *l = all; l != NULL; l = l->next)
    {
      GAppInfo *info = l->data;
      const char *id;
      g_autoptr (HhApp) app = NULL;

      if (!G_IS_DESKTOP_APP_INFO (info) || !should_show (info))
        continue;

      id = g_app_info_get_id (info);
      if (id == NULL)
        continue;

      app = hh_app_new (id, G_DESKTOP_APP_INFO (info));
      apply_usage (self, app);
      g_list_store_append (self->model, app);
    }
}

static gboolean
append_curated (HhAppCatalog *self)
{
  g_autoptr (GError) error = NULL;
  g_autofree char *contents = NULL;
  g_auto (GStrv) lines = NULL;
  g_autoptr (GHashTable) seen = g_hash_table_new_full (g_str_hash, g_str_equal, g_free, NULL);
  guint added = 0;
  GHashTableIter iter;
  gpointer key;

  if (self->list_path == NULL)
    return FALSE;

  if (!g_file_get_contents (self->list_path, &contents, NULL, &error))
    {
      g_warning ("cannot read curated list %s: %s", self->list_path, error->message);
      return FALSE;
    }

  lines = g_strsplit (contents, "\n", -1);

  for (gsize i = 0; lines[i] != NULL; i++)
    {
      g_autofree char *id = NULL;
      g_autoptr (GDesktopAppInfo) info = NULL;
      g_autoptr (HhApp) app = NULL;
      char *line = g_strstrip (lines[i]);

      if (*line == '\0' || *line == '#')
        continue;

      id = g_str_has_suffix (line, ".desktop")
             ? g_strdup (line)
             : g_strconcat (line, ".desktop", NULL);

      info = g_desktop_app_info_new (id);
      if (info == NULL)
        {
          /* Expected: one curated list is shared across devices that do not
           * all have the same software installed. */
          g_debug ("curated entry not installed, skipping: %s", id);
          continue;
        }

      app = hh_app_new (id, info);
      apply_usage (self, app);
      g_list_store_append (self->model, app);
      g_hash_table_add (seen, g_steal_pointer (&id));
      added++;
    }

  /* Apps pinned from the "show all" view (hh_app_catalog_set_favorite()) are
   * additive on top of the curated file, not a replacement for it - add
   * whatever the file did not already list. */
  g_hash_table_iter_init (&iter, self->favorites);
  while (g_hash_table_iter_next (&iter, &key, NULL))
    {
      const char *id = key;
      g_autoptr (GDesktopAppInfo) info = NULL;
      g_autoptr (HhApp) app = NULL;

      if (g_hash_table_contains (seen, id))
        continue;

      info = g_desktop_app_info_new (id);
      if (info == NULL)
        {
          /* The app was uninstalled since being pinned; nothing to show. */
          continue;
        }

      app = hh_app_new (id, info);
      apply_usage (self, app);
      g_list_store_append (self->model, app);
      added++;
    }

  return added > 0;
}

static void
hh_app_catalog_reload (HhAppCatalog *self)
{
  g_list_store_remove_all (self->model);

  if (self->show_all)
    {
      append_all_installed (self);
    }
  else if (!append_curated (self))
    {
      /* An empty or missing curated list would leave the user with a launcher
       * they cannot launch anything from. Showing everything is the safer
       * failure mode. */
      g_message ("no usable curated list (%s); showing all installed applications",
                 self->list_path ? self->list_path : "none found");
      append_all_installed (self);
    }

  if (self->sort_order != HH_SORT_CURATED || self->show_all)
    g_list_store_sort (self->model, compare_apps, self);
}

static gboolean
reload_idle (gpointer user_data)
{
  HhAppCatalog *self = user_data;

  self->reload_source = 0;
  hh_app_catalog_reload (self);

  return G_SOURCE_REMOVE;
}

static void
on_list_changed (GFileMonitor      *monitor,
                 GFile             *file,
                 GFile             *other,
                 GFileMonitorEvent  event,
                 gpointer           user_data)
{
  HhAppCatalog *self = user_data;

  /* Editors rewrite files as several events; coalesce them. */
  if (self->reload_source == 0)
    self->reload_source = g_timeout_add (250, reload_idle, self);
}

static void
watch_curated_list (HhAppCatalog *self)
{
  g_autoptr (GFile) file = NULL;
  g_autoptr (GError) error = NULL;

  g_clear_object (&self->list_monitor);

  if (self->list_path == NULL)
    return;

  file = g_file_new_for_path (self->list_path);
  self->list_monitor = g_file_monitor_file (file, G_FILE_MONITOR_NONE, NULL, &error);

  if (self->list_monitor == NULL)
    g_debug ("not watching %s: %s", self->list_path, error->message);
  else
    g_signal_connect (self->list_monitor, "changed", G_CALLBACK (on_list_changed), self);
}

static void
hh_app_catalog_finalize (GObject *object)
{
  HhAppCatalog *self = HH_APP_CATALOG (object);

  g_clear_handle_id (&self->reload_source, g_source_remove);
  g_clear_object (&self->list_monitor);
  g_clear_object (&self->model);
  g_clear_pointer (&self->usage, g_key_file_unref);
  g_clear_pointer (&self->usage_path, g_free);
  g_clear_pointer (&self->list_path, g_free);
  g_clear_pointer (&self->favorites, g_hash_table_unref);

  G_OBJECT_CLASS (hh_app_catalog_parent_class)->finalize (object);
}

static void
hh_app_catalog_class_init (HhAppCatalogClass *klass)
{
  G_OBJECT_CLASS (klass)->finalize = hh_app_catalog_finalize;
}

static void
hh_app_catalog_init (HhAppCatalog *self)
{
  self->model = g_list_store_new (HH_TYPE_APP);
  self->sort_order = HH_SORT_CURATED;
}

HhAppCatalog *
hh_app_catalog_new (void)
{
  HhAppCatalog *self = g_object_new (HH_TYPE_APP_CATALOG, NULL);

  load_usage (self);
  self->list_path = find_curated_list ();
  watch_curated_list (self);
  hh_app_catalog_reload (self);

  return self;
}

GListModel *
hh_app_catalog_get_model (HhAppCatalog *self)
{
  g_return_val_if_fail (HH_IS_APP_CATALOG (self), NULL);
  return G_LIST_MODEL (self->model);
}

const char *
hh_app_catalog_get_list_path (HhAppCatalog *self)
{
  g_return_val_if_fail (HH_IS_APP_CATALOG (self), NULL);
  return self->show_all ? NULL : self->list_path;
}

gboolean
hh_app_catalog_is_favorite (HhAppCatalog *self, const char *id)
{
  g_return_val_if_fail (HH_IS_APP_CATALOG (self), FALSE);
  g_return_val_if_fail (id != NULL, FALSE);

  return g_hash_table_contains (self->favorites, id);
}

void
hh_app_catalog_set_favorite (HhAppCatalog *self, const char *id, gboolean favorite)
{
  g_return_if_fail (HH_IS_APP_CATALOG (self));
  g_return_if_fail (id != NULL);

  if (!!favorite == g_hash_table_contains (self->favorites, id))
    return;

  if (favorite)
    g_hash_table_add (self->favorites, g_strdup (id));
  else
    g_hash_table_remove (self->favorites, id);

  save_usage (self);

  /* Unfavoriting an app that is also in the curated file (a redundant but
   * harmless favorite - see append_curated()) leaves it on screen either
   * way, so this only visibly changes anything while browsing "show all",
   * or for a curated view where the app was pinned rather than listed. */
  hh_app_catalog_reload (self);
}

void
hh_app_catalog_set_show_all (HhAppCatalog *self, gboolean show_all)
{
  g_return_if_fail (HH_IS_APP_CATALOG (self));

  if (self->show_all == !!show_all)
    return;

  self->show_all = !!show_all;
  hh_app_catalog_reload (self);
}

gboolean
hh_app_catalog_get_show_all (HhAppCatalog *self)
{
  g_return_val_if_fail (HH_IS_APP_CATALOG (self), FALSE);
  return self->show_all;
}

void
hh_app_catalog_set_sort_order (HhAppCatalog *self, HhSortOrder order)
{
  g_return_if_fail (HH_IS_APP_CATALOG (self));

  if (self->sort_order == order)
    return;

  self->sort_order = order;
  hh_app_catalog_reload (self);
}

void
hh_app_catalog_note_launch (HhAppCatalog *self, HhApp *app)
{
  g_return_if_fail (HH_IS_APP_CATALOG (self));
  g_return_if_fail (HH_IS_APP (app));

  app->launches++;
  app->last_used = g_get_real_time () / G_USEC_PER_SEC;

  g_key_file_set_integer (self->usage, app->id, "launches", (int) app->launches);
  g_key_file_set_int64 (self->usage, app->id, "last-used", app->last_used);
  save_usage (self);
}
