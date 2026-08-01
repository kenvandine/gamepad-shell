/*
 * Ubuntu Handheld Shell - unit tests for running-application tracking
 *
 * Tests move_to_front()'s MRU reordering directly against a GListStore
 * (no live Wayland connection needed - see hh-toplevels-private.h), and
 * resolve_app_info()'s id -> GAppInfo fallback chain against the same
 * hermetic XDG_DATA_DIRS fixture set used by the app-catalog tests.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-toplevels-private.h"

#ifndef FIXTURES_DIR
#error "FIXTURES_DIR must be defined by the build"
#endif

/* ------------------------------------------------------------- move_to_front */

static void
test_move_to_front_already_first_is_a_no_op (void)
{
  g_autoptr (GListStore) model = g_list_store_new (HH_TYPE_TOPLEVEL);
  g_autoptr (HhToplevel) a = g_object_new (HH_TYPE_TOPLEVEL, NULL);
  g_autoptr (HhToplevel) b = g_object_new (HH_TYPE_TOPLEVEL, NULL);

  g_list_store_append (model, a);
  g_list_store_append (model, b);

  move_to_front (model, a);

  g_assert_true (g_list_model_get_item (G_LIST_MODEL (model), 0) == (gpointer) a);
}

static void
test_move_to_front_moves_middle_item_to_front (void)
{
  g_autoptr (GListStore) model = g_list_store_new (HH_TYPE_TOPLEVEL);
  g_autoptr (HhToplevel) a = g_object_new (HH_TYPE_TOPLEVEL, NULL);
  g_autoptr (HhToplevel) b = g_object_new (HH_TYPE_TOPLEVEL, NULL);
  g_autoptr (HhToplevel) c = g_object_new (HH_TYPE_TOPLEVEL, NULL);
  g_autoptr (GObject) item0 = NULL;
  g_autoptr (GObject) item1 = NULL;
  g_autoptr (GObject) item2 = NULL;

  g_list_store_append (model, a);
  g_list_store_append (model, b);
  g_list_store_append (model, c);

  move_to_front (model, c);

  g_assert_cmpuint (g_list_model_get_n_items (G_LIST_MODEL (model)), ==, 3);
  item0 = g_list_model_get_item (G_LIST_MODEL (model), 0);
  item1 = g_list_model_get_item (G_LIST_MODEL (model), 1);
  item2 = g_list_model_get_item (G_LIST_MODEL (model), 2);
  g_assert_true (item0 == (gpointer) c);
  g_assert_true (item1 == (gpointer) a);
  g_assert_true (item2 == (gpointer) b);
}

static void
test_move_to_front_item_not_in_model_is_a_no_op (void)
{
  g_autoptr (GListStore) model = g_list_store_new (HH_TYPE_TOPLEVEL);
  g_autoptr (HhToplevel) a = g_object_new (HH_TYPE_TOPLEVEL, NULL);
  g_autoptr (HhToplevel) stray = g_object_new (HH_TYPE_TOPLEVEL, NULL);

  g_list_store_append (model, a);

  move_to_front (model, stray); /* must not crash */

  g_assert_cmpuint (g_list_model_get_n_items (G_LIST_MODEL (model)), ==, 1);
}

/* ----------------------------------------------------------- resolve_app_info */

static void
test_resolve_app_info_null_and_empty (void)
{
  g_assert_null (resolve_app_info (NULL));
  g_assert_null (resolve_app_info (""));
}

static void
test_resolve_app_info_exact_id_match (void)
{
  g_autoptr (GAppInfo) info = resolve_app_info ("normal-one");

  g_assert_nonnull (info);
  g_assert_cmpstr (g_app_info_get_id (info), ==, "normal-one.desktop");
}

static void
test_resolve_app_info_lowercased_fallback (void)
{
  g_autoptr (GAppInfo) info = resolve_app_info ("Normal-One");

  g_assert_nonnull (info);
  g_assert_cmpstr (g_app_info_get_id (info), ==, "normal-one.desktop");
}

static void
test_resolve_app_info_startup_wm_class_fallback (void)
{
  g_autoptr (GAppInfo) info = resolve_app_info ("foo.bar");

  g_assert_nonnull (info);
  g_assert_cmpstr (g_app_info_get_id (info), ==, "wm-class-app.desktop");
}

static void
test_resolve_app_info_wm_class_match_is_case_insensitive (void)
{
  g_autoptr (GAppInfo) info = resolve_app_info ("FOO.BAR");

  g_assert_nonnull (info);
  g_assert_cmpstr (g_app_info_get_id (info), ==, "wm-class-app.desktop");
}

static void
test_resolve_app_info_no_match_is_null (void)
{
  g_assert_null (resolve_app_info ("nothing-matches-this"));
}

int
main (int argc, char *argv[])
{
  /* Same hermetic fixture set as the app-catalog tests: a fixed,
   * checked-in set of .desktop files instead of whatever is actually
   * installed on the machine running the tests. */
  g_setenv ("XDG_DATA_HOME", "/nonexistent/ubuntu-handheld-shell-test-data-home", TRUE);
  g_setenv ("XDG_DATA_DIRS", FIXTURES_DIR "/desktop-data", TRUE);

  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/toplevels/move-to-front/already-first-is-a-no-op",
                   test_move_to_front_already_first_is_a_no_op);
  g_test_add_func ("/toplevels/move-to-front/moves-middle-item-to-front",
                   test_move_to_front_moves_middle_item_to_front);
  g_test_add_func ("/toplevels/move-to-front/item-not-in-model-is-a-no-op",
                   test_move_to_front_item_not_in_model_is_a_no_op);

  g_test_add_func ("/toplevels/resolve-app-info/null-and-empty",
                   test_resolve_app_info_null_and_empty);
  g_test_add_func ("/toplevels/resolve-app-info/exact-id-match",
                   test_resolve_app_info_exact_id_match);
  g_test_add_func ("/toplevels/resolve-app-info/lowercased-fallback",
                   test_resolve_app_info_lowercased_fallback);
  g_test_add_func ("/toplevels/resolve-app-info/startup-wm-class-fallback",
                   test_resolve_app_info_startup_wm_class_fallback);
  g_test_add_func ("/toplevels/resolve-app-info/wm-class-match-is-case-insensitive",
                   test_resolve_app_info_wm_class_match_is_case_insensitive);
  g_test_add_func ("/toplevels/resolve-app-info/no-match-is-null",
                   test_resolve_app_info_no_match_is_null);

  return g_test_run ();
}
