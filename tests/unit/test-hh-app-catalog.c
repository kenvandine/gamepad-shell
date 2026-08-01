/*
 * Ubuntu Handheld Shell - unit tests for the curated application catalog
 *
 * Runs the real hh-app-catalog.c public API against a hermetic XDG
 * environment: XDG_DATA_DIRS points at tests/fixtures/desktop-data (a
 * small, fixed set of .desktop files) instead of whatever happens to be
 * installed on the machine running the tests, and XDG_CONFIG_HOME /
 * XDG_CONFIG_DIRS / XDG_DATA_HOME point at fresh temporary directories so
 * tests can freely write apps.list / usage.ini fixtures.
 *
 * All of these are read (and cached) by GLib on first use, so they are set
 * exactly once, in main(), before g_test_init() - not per test case. What
 * varies between test cases is file *contents* within those fixed
 * directories, not the directories themselves.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-app-catalog.h"

#include <glib/gstdio.h>

#ifndef FIXTURES_DIR
#error "FIXTURES_DIR must be defined by the build"
#endif

static char *user_apps_list_path;   /* $XDG_CONFIG_HOME/ubuntu-handheld-shell/apps.list */
static char *system_apps_list_path; /* $XDG_CONFIG_DIRS(one dir)/ubuntu-handheld-shell/apps.list */
static char *usage_ini_path;        /* $XDG_DATA_HOME/ubuntu-handheld-shell/usage.ini */

static void
write_file (const char *path, const char *contents)
{
  g_autofree char *dir = g_path_get_dirname (path);
  g_autoptr (GError) error = NULL;

  g_mkdir_with_parents (dir, 0700);
  g_file_set_contents (path, contents, -1, &error);
  g_assert_no_error (error);
}

static void
remove_if_present (const char *path)
{
  g_remove (path);
}

/* Every test starts from the same blank slate: no curated list anywhere,
 * no usage/favorites recorded. */
static void
reset_state (void)
{
  remove_if_present (user_apps_list_path);
  remove_if_present (system_apps_list_path);
  remove_if_present (usage_ini_path);
}

static char **
model_ids (HhAppCatalog *catalog)
{
  GListModel *model = hh_app_catalog_get_model (catalog);
  guint n = g_list_model_get_n_items (model);
  GPtrArray *ids = g_ptr_array_new ();

  for (guint i = 0; i < n; i++)
    {
      g_autoptr (HhApp) app = g_list_model_get_item (model, i);
      g_ptr_array_add (ids, g_strdup (hh_app_get_id (app)));
    }

  g_ptr_array_add (ids, NULL);
  return (char **) g_ptr_array_free (ids, FALSE);
}

/* ---------------------------------------------------------- curated list */

static void
test_curated_list_parsing (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;
  g_autofree char *fixture = NULL;
  g_autoptr (GError) error = NULL;

  reset_state ();

  g_file_get_contents (FIXTURES_DIR "/apps.list", &fixture, NULL, &error);
  g_assert_no_error (error);
  write_file (user_apps_list_path, fixture);

  catalog = hh_app_catalog_new ();
  ids = model_ids (catalog);

  /* Comments, blank lines, and the not-installed entry are all skipped;
   * both the bare id and the .desktop-suffixed spelling resolve. */
  g_assert_cmpuint (g_strv_length (ids), ==, 2);
  g_assert_cmpstr (ids[0], ==, "normal-one.desktop");
  g_assert_cmpstr (ids[1], ==, "normal-two.desktop");
  g_assert_cmpstr (hh_app_catalog_get_list_path (catalog), ==, user_apps_list_path);
}

static void
test_curated_list_duplicate_entries_are_not_deduplicated (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\nnormal-one.desktop\n");

  catalog = hh_app_catalog_new ();
  ids = model_ids (catalog);

  /* Pinned as current behavior: append_curated() has no de-dup guard for
   * the curated file itself (only for favorites layered on top of it). */
  g_assert_cmpuint (g_strv_length (ids), ==, 2);
  g_assert_cmpstr (ids[0], ==, "normal-one.desktop");
  g_assert_cmpstr (ids[1], ==, "normal-one.desktop");
}

static void
test_missing_curated_list_falls_back_to_all_installed (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();

  catalog = hh_app_catalog_new ();
  ids = model_ids (catalog);

  /* Falls back to every installed, showable app - our fixture set minus
   * the terminal-only and NoDisplay entries (see should_show()). */
  g_assert_cmpuint (g_strv_length (ids), ==, 3);
  g_assert_true (g_strv_contains ((const char * const *) ids, "normal-one.desktop"));
  g_assert_true (g_strv_contains ((const char * const *) ids, "normal-two.desktop"));
  g_assert_true (g_strv_contains ((const char * const *) ids, "wm-class-app.desktop"));
  g_assert_false (hh_app_catalog_get_show_all (catalog));
  /* Not really "show all" mode, but there is no curated file backing it
   * either - get_list_path() only ever reflects show_all, not this
   * fallback, so it still returns the (nonexistent) path it looked for. */
}

static void
test_xdg_precedence_user_over_system (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\n");
  write_file (system_apps_list_path, "normal-two.desktop\n");

  catalog = hh_app_catalog_new ();
  ids = model_ids (catalog);

  g_assert_cmpuint (g_strv_length (ids), ==, 1);
  g_assert_cmpstr (ids[0], ==, "normal-one.desktop");
  g_assert_cmpstr (hh_app_catalog_get_list_path (catalog), ==, user_apps_list_path);
}

static void
test_xdg_precedence_falls_back_to_system_dir (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (system_apps_list_path, "normal-two.desktop\n");

  catalog = hh_app_catalog_new ();
  ids = model_ids (catalog);

  g_assert_cmpuint (g_strv_length (ids), ==, 1);
  g_assert_cmpstr (ids[0], ==, "normal-two.desktop");
  g_assert_cmpstr (hh_app_catalog_get_list_path (catalog), ==, system_apps_list_path);
}

/* --------------------------------------------------------------- show-all */

static void
test_show_all_filters_terminal_and_hidden_apps (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\n");

  catalog = hh_app_catalog_new ();
  hh_app_catalog_set_show_all (catalog, TRUE);
  ids = model_ids (catalog);

  g_assert_true (hh_app_catalog_get_show_all (catalog));
  g_assert_null (hh_app_catalog_get_list_path (catalog));

  g_assert_true (g_strv_contains ((const char * const *) ids, "normal-one.desktop"));
  g_assert_true (g_strv_contains ((const char * const *) ids, "normal-two.desktop"));
  g_assert_false (g_strv_contains ((const char * const *) ids, "terminal-app.desktop"));
  g_assert_false (g_strv_contains ((const char * const *) ids, "hidden-app.desktop"));
}

/* ------------------------------------------------------------- favorites */

static void
test_favorite_layered_on_top_of_curated_list (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\n");

  catalog = hh_app_catalog_new ();
  g_assert_false (hh_app_catalog_is_favorite (catalog, "normal-two.desktop"));

  hh_app_catalog_set_favorite (catalog, "normal-two.desktop", TRUE);
  g_assert_true (hh_app_catalog_is_favorite (catalog, "normal-two.desktop"));

  ids = model_ids (catalog);
  g_assert_cmpuint (g_strv_length (ids), ==, 2);
  g_assert_true (g_strv_contains ((const char * const *) ids, "normal-two.desktop"));

  hh_app_catalog_set_favorite (catalog, "normal-two.desktop", FALSE);
  g_assert_false (hh_app_catalog_is_favorite (catalog, "normal-two.desktop"));
}

static void
test_favorite_persists_across_catalog_instances (void)
{
  g_autoptr (HhAppCatalog) first = NULL;
  g_autoptr (HhAppCatalog) second = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\n");

  first = hh_app_catalog_new ();
  hh_app_catalog_set_favorite (first, "normal-two.desktop", TRUE);

  second = hh_app_catalog_new ();
  g_assert_true (hh_app_catalog_is_favorite (second, "normal-two.desktop"));
}

/* ------------------------------------------------------------- launches */

static void
test_note_launch_tracks_count_and_persists (void)
{
  g_autoptr (HhAppCatalog) first = NULL;
  g_autoptr (HhAppCatalog) second = NULL;
  GListModel *model;
  HhApp *app;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\n");

  first = hh_app_catalog_new ();
  model = hh_app_catalog_get_model (first);
  app = g_list_model_get_item (model, 0);

  g_assert_cmpuint (hh_app_get_launches (app), ==, 0);
  g_assert_cmpint (hh_app_get_last_used (app), ==, 0);

  hh_app_catalog_note_launch (first, app);
  hh_app_catalog_note_launch (first, app);

  g_assert_cmpuint (hh_app_get_launches (app), ==, 2);
  g_assert_cmpint (hh_app_get_last_used (app), >, 0);
  g_object_unref (app);

  /* A fresh catalog reads the same usage.ini back. */
  second = hh_app_catalog_new ();
  model = hh_app_catalog_get_model (second);
  app = g_list_model_get_item (model, 0);
  g_assert_cmpuint (hh_app_get_launches (app), ==, 2);
  g_object_unref (app);
}

/* ------------------------------------------------------------ sort order */

static void
test_sort_alphabetical (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\nnormal-two.desktop\n");

  catalog = hh_app_catalog_new ();
  hh_app_catalog_set_sort_order (catalog, HH_SORT_ALPHABETICAL);
  ids = model_ids (catalog);

  /* "Alpha App Two" collates before "Normal App One". */
  g_assert_cmpuint (g_strv_length (ids), ==, 2);
  g_assert_cmpstr (ids[0], ==, "normal-two.desktop");
  g_assert_cmpstr (ids[1], ==, "normal-one.desktop");
}

static void
test_sort_curated_preserves_file_order (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  /* File order is the reverse of alphabetical, so this distinguishes
   * "curated" from "alphabetical" unambiguously. */
  write_file (user_apps_list_path, "normal-two.desktop\nnormal-one.desktop\n");

  catalog = hh_app_catalog_new ();
  ids = model_ids (catalog);

  g_assert_cmpstr (ids[0], ==, "normal-two.desktop");
  g_assert_cmpstr (ids[1], ==, "normal-one.desktop");
}

static void
test_sort_recent_ranks_launched_app_first (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  GListModel *model;
  HhApp *app;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\nnormal-two.desktop\n");

  catalog = hh_app_catalog_new ();
  model = hh_app_catalog_get_model (catalog);

  /* normal-one.desktop is first in file order; launch the other one so a
   * correct recency sort must move it ahead despite that. */
  app = g_list_model_get_item (model, 1);
  g_assert_cmpstr (hh_app_get_id (app), ==, "normal-two.desktop");
  hh_app_catalog_note_launch (catalog, app);
  g_object_unref (app);

  hh_app_catalog_set_sort_order (catalog, HH_SORT_RECENT);
  ids = model_ids (catalog);

  g_assert_cmpstr (ids[0], ==, "normal-two.desktop");
  g_assert_cmpstr (ids[1], ==, "normal-one.desktop");
}

static void
test_sort_recent_ties_fall_back_to_alphabetical (void)
{
  g_autoptr (HhAppCatalog) catalog = NULL;
  g_auto (GStrv) ids = NULL;

  reset_state ();
  write_file (user_apps_list_path, "normal-one.desktop\nnormal-two.desktop\n");

  catalog = hh_app_catalog_new ();

  /* Neither app has ever been launched: last_used ties at 0 for both, so
   * HH_SORT_RECENT's fallthrough to alphabetical collation decides it. */
  hh_app_catalog_set_sort_order (catalog, HH_SORT_RECENT);
  ids = model_ids (catalog);

  g_assert_cmpstr (ids[0], ==, "normal-two.desktop");
  g_assert_cmpstr (ids[1], ==, "normal-one.desktop");
}

int
main (int argc, char *argv[])
{
  g_autofree char *xdg_config_home = NULL;
  g_autofree char *xdg_config_dirs = NULL;
  g_autofree char *xdg_data_home = NULL;
  g_autofree char *root = NULL;
  g_autoptr (GError) error = NULL;
  int result;

  root = g_dir_make_tmp ("hh-app-catalog-test-XXXXXX", &error);
  g_assert_no_error (error);

  xdg_config_home = g_build_filename (root, "config-home", NULL);
  xdg_config_dirs = g_build_filename (root, "config-dirs", NULL);
  xdg_data_home = g_build_filename (root, "data-home", NULL);

  /* Cached by GLib on first use - set once, before anything reads them. */
  g_setenv ("XDG_CONFIG_HOME", xdg_config_home, TRUE);
  g_setenv ("XDG_CONFIG_DIRS", xdg_config_dirs, TRUE);
  g_setenv ("XDG_DATA_HOME", xdg_data_home, TRUE);
  g_setenv ("XDG_DATA_DIRS", FIXTURES_DIR "/desktop-data", TRUE);

  user_apps_list_path = g_build_filename (xdg_config_home, "ubuntu-handheld-shell", "apps.list", NULL);
  system_apps_list_path = g_build_filename (xdg_config_dirs, "ubuntu-handheld-shell", "apps.list", NULL);
  usage_ini_path = g_build_filename (xdg_data_home, "ubuntu-handheld-shell", "usage.ini", NULL);

  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/app-catalog/curated-list-parsing", test_curated_list_parsing);
  g_test_add_func ("/app-catalog/curated-list-duplicate-entries-are-not-deduplicated",
                   test_curated_list_duplicate_entries_are_not_deduplicated);
  g_test_add_func ("/app-catalog/missing-curated-list-falls-back-to-all-installed",
                   test_missing_curated_list_falls_back_to_all_installed);
  g_test_add_func ("/app-catalog/xdg-precedence-user-over-system",
                   test_xdg_precedence_user_over_system);
  g_test_add_func ("/app-catalog/xdg-precedence-falls-back-to-system-dir",
                   test_xdg_precedence_falls_back_to_system_dir);
  g_test_add_func ("/app-catalog/show-all-filters-terminal-and-hidden-apps",
                   test_show_all_filters_terminal_and_hidden_apps);
  g_test_add_func ("/app-catalog/favorite-layered-on-top-of-curated-list",
                   test_favorite_layered_on_top_of_curated_list);
  g_test_add_func ("/app-catalog/favorite-persists-across-catalog-instances",
                   test_favorite_persists_across_catalog_instances);
  g_test_add_func ("/app-catalog/note-launch-tracks-count-and-persists",
                   test_note_launch_tracks_count_and_persists);
  g_test_add_func ("/app-catalog/sort-alphabetical", test_sort_alphabetical);
  g_test_add_func ("/app-catalog/sort-curated-preserves-file-order",
                   test_sort_curated_preserves_file_order);
  g_test_add_func ("/app-catalog/sort-recent-ranks-launched-app-first",
                   test_sort_recent_ranks_launched_app_first);
  g_test_add_func ("/app-catalog/sort-recent-ties-fall-back-to-alphabetical",
                   test_sort_recent_ties_fall_back_to_alphabetical);

  result = g_test_run ();

  g_free (user_apps_list_path);
  g_free (system_apps_list_path);
  g_free (usage_ini_path);

  return result;
}
