/*
 * Ubuntu Handheld Shell - unit tests for the on-screen keyboard's key rows
 *
 * A cheap regression check on the hand-maintained KeySpec row tables: every
 * letter and digit appears exactly once, and the special keys
 * (shift/backspace/enter/space) are present exactly once each.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-osk-private.h"

static const KeySpec *const all_rows[] = {
  row_digits, row_qwerty, row_home, row_bottom, row_space,
};

static void
count_kinds (guint *chars, GHashTable *seen_chars, guint *shifts, guint *backspaces,
            guint *enters, guint *spaces)
{
  *shifts = *backspaces = *enters = *spaces = 0;

  for (guint r = 0; r < G_N_ELEMENTS (all_rows); r++)
    {
      for (const KeySpec *spec = all_rows[r]; spec->label != NULL; spec++)
        {
          switch (spec->kind)
            {
            case KEY_CHAR:
              g_assert_false (g_hash_table_contains (seen_chars, GUINT_TO_POINTER (spec->ch)));
              g_hash_table_add (seen_chars, GUINT_TO_POINTER (spec->ch));
              (*chars)++;
              break;
            case KEY_SHIFT:      (*shifts)++;     break;
            case KEY_BACKSPACE:  (*backspaces)++; break;
            case KEY_ENTER:      (*enters)++;     break;
            case KEY_SPACE:      (*spaces)++;     break;
            }
        }
    }
}

static void
test_every_letter_and_digit_present_exactly_once (void)
{
  g_autoptr (GHashTable) seen = g_hash_table_new (NULL, NULL);
  guint chars = 0, shifts, backspaces, enters, spaces;

  count_kinds (&chars, seen, &shifts, &backspaces, &enters, &spaces);

  for (char c = 'a'; c <= 'z'; c++)
    g_assert_true (g_hash_table_contains (seen, GUINT_TO_POINTER ((gunichar) c)));
  for (char c = '0'; c <= '9'; c++)
    g_assert_true (g_hash_table_contains (seen, GUINT_TO_POINTER ((gunichar) c)));

  /* 26 letters + 10 digits + @ - _ . = 40 KEY_CHAR keys total. */
  g_assert_cmpuint (chars, ==, 40);
}

static void
test_special_keys_present_exactly_once (void)
{
  g_autoptr (GHashTable) seen = g_hash_table_new (NULL, NULL);
  guint chars, shifts, backspaces, enters, spaces;

  count_kinds (&chars, seen, &shifts, &backspaces, &enters, &spaces);

  g_assert_cmpuint (shifts, ==, 1);
  g_assert_cmpuint (backspaces, ==, 1);
  g_assert_cmpuint (enters, ==, 1);
  g_assert_cmpuint (spaces, ==, 1);
}

static void
test_every_row_terminates_with_row_end (void)
{
  for (guint r = 0; r < G_N_ELEMENTS (all_rows); r++)
    {
      guint i;
      for (i = 0; all_rows[r][i].label != NULL; i++)
        {
          /* Bound the scan generously; a missing ROW_END would otherwise
           * walk off the end of the array reading garbage. */
          g_assert_cmpuint (i, <, 64);
        }
    }
}

int
main (int argc, char *argv[])
{
  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/osk/every-letter-and-digit-present-exactly-once",
                   test_every_letter_and_digit_present_exactly_once);
  g_test_add_func ("/osk/special-keys-present-exactly-once",
                   test_special_keys_present_exactly_once);
  g_test_add_func ("/osk/every-row-terminates-with-row-end",
                   test_every_row_terminates_with_row_end);

  return g_test_run ();
}
