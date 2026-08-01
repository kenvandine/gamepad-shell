/*
 * Ubuntu Handheld Shell - unit tests for the Settings > Display page logic
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings-display-private.h"

#include <glib/gstdio.h>
#include <string.h>

#ifndef DISPLAY_CONFIG_PATH
#error "DISPLAY_CONFIG_PATH must be defined by the build"
#endif

/* ----------------------------------------------------- label/description */

static void
test_layout_label_known_names (void)
{
  g_assert_cmpstr (layout_label ("default"), ==, "Recommended");
  g_assert_cmpstr (layout_label ("compact"), ==, "Compact");
  g_assert_cmpstr (layout_label ("performance"), ==, "Performance");
}

static void
test_layout_label_unknown_name_falls_back_to_raw_name (void)
{
  g_assert_cmpstr (layout_label ("some-future-layout"), ==, "some-future-layout");
}

static void
test_layout_description_known_and_unknown_names (void)
{
  g_assert_nonnull (layout_description ("default"));
  g_assert_nonnull (layout_description ("compact"));
  g_assert_nonnull (layout_description ("performance"));
  g_assert_null (layout_description ("some-future-layout"));
}

/* --------------------------------------------------------- persist_choice */

static void
test_persist_choice_round_trip (void)
{
  g_autofree char *path = g_build_filename (g_get_user_state_dir (),
                                            "ubuntu-handheld-shell", "display-layout", NULL);
  g_autofree char *contents = NULL;
  g_autoptr (GError) error = NULL;

  persist_choice ("performance");

  g_file_get_contents (path, &contents, NULL, &error);
  g_assert_no_error (error);
  g_assert_cmpstr (contents, ==, "performance");

  /* A later choice overwrites, it does not append. */
  persist_choice ("default");
  g_clear_pointer (&contents, g_free);
  g_file_get_contents (path, &contents, NULL, &error);
  g_assert_no_error (error);
  g_assert_cmpstr (contents, ==, "default");
}

/* ---------------------------------------------- known_layouts drift check */

/* Minimal parser for just enough of the .display file's YAML to pull out
 * the top-level keys under "layouts:" - the two-space-indented lines that
 * end in ":". Not a general YAML reader; that would be more machinery than
 * this one drift check is worth. */
static char **
layout_names_from_display_config (const char *path)
{
  g_autofree char *contents = NULL;
  g_autoptr (GError) error = NULL;
  g_auto (GStrv) lines = NULL;
  GPtrArray *names = g_ptr_array_new ();
  gboolean in_layouts = FALSE;

  g_file_get_contents (path, &contents, NULL, &error);
  g_assert_no_error (error);

  lines = g_strsplit (contents, "\n", -1);

  for (guint i = 0; lines[i] != NULL; i++)
    {
      const char *line = lines[i];

      if (g_strcmp0 (line, "layouts:") == 0)
        {
          in_layouts = TRUE;
          continue;
        }

      if (!in_layouts)
        continue;

      /* A line with no leading space ends the layouts block (top-level
       * key, or EOF via the trailing empty split element). */
      if (line[0] != '\0' && line[0] != ' ')
        break;

      /* A two-space-indented "name:" line is a layout key; anything more
       * indented is that layout's own body. */
      if (g_str_has_prefix (line, "  ") && line[2] != ' ' && line[2] != '\0')
        {
          size_t len = strlen (line);
          if (line[len - 1] == ':')
            {
              g_autofree char *stripped = g_strndup (line + 2, len - 2 - 1);
              g_ptr_array_add (names, g_steal_pointer (&stripped));
            }
        }
    }

  g_ptr_array_add (names, NULL);
  return (char **) g_ptr_array_free (names, FALSE);
}

static void
test_known_layouts_matches_display_config (void)
{
  g_auto (GStrv) config_names = layout_names_from_display_config (DISPLAY_CONFIG_PATH);
  const char *const *known_names = known_layout_names ();
  guint n_known = g_strv_length ((GStrv) known_names);

  /* This is deliberately a strict match, not just "known subset of
   * config": known_layouts[] exists so the picker has cosmetic label/
   * description text for every layout the compositor actually offers,
   * and a config layout with no matching entry would show up in the
   * picker with a raw YAML key as its title (see layout_label()'s
   * fallback) - the drift this check exists to catch. */
  g_assert_cmpuint (g_strv_length (config_names), ==, n_known);

  for (guint i = 0; config_names[i] != NULL; i++)
    g_assert_true (g_strv_contains (known_names, config_names[i]));
}

int
main (int argc, char *argv[])
{
  g_autofree char *state_home = NULL;
  g_autofree char *root = NULL;
  g_autoptr (GError) error = NULL;

  root = g_dir_make_tmp ("hh-settings-display-test-XXXXXX", &error);
  g_assert_no_error (error);
  state_home = g_build_filename (root, "state-home", NULL);
  g_setenv ("XDG_STATE_HOME", state_home, TRUE);

  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/settings-display/layout-label/known-names", test_layout_label_known_names);
  g_test_add_func ("/settings-display/layout-label/unknown-name-falls-back-to-raw-name",
                   test_layout_label_unknown_name_falls_back_to_raw_name);
  g_test_add_func ("/settings-display/layout-description/known-and-unknown-names",
                   test_layout_description_known_and_unknown_names);
  g_test_add_func ("/settings-display/persist-choice/round-trip", test_persist_choice_round_trip);
  g_test_add_func ("/settings-display/known-layouts-matches-display-config",
                   test_known_layouts_matches_display_config);

  return g_test_run ();
}
