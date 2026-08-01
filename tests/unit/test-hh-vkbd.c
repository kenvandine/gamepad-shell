/*
 * Ubuntu Handheld Shell - unit tests for the char -> evdev keycode mapping
 *
 * RUST-MIGRATION.md's vkbd.rs needs this exact character-to-keycode
 * mapping to keep typed-in text landing on the same keys.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-vkbd-private.h"

#include <linux/input-event-codes.h>

static void
assert_maps_to (gunichar ch, guint16 expected_keycode, gboolean expected_shift)
{
  guint16 keycode = 0;
  gboolean shift = FALSE;

  g_assert_true (char_to_keycode (ch, &keycode, &shift));
  g_assert_cmpuint (keycode, ==, expected_keycode);
  g_assert_cmpint (shift, ==, expected_shift);
}

static void
test_lowercase_letters (void)
{
  assert_maps_to ('a', KEY_A, FALSE);
  assert_maps_to ('z', KEY_Z, FALSE);
  assert_maps_to ('m', KEY_M, FALSE);
}

static void
test_uppercase_letters_set_shift (void)
{
  assert_maps_to ('A', KEY_A, TRUE);
  assert_maps_to ('Z', KEY_Z, TRUE);
}

static void
test_digits (void)
{
  assert_maps_to ('0', KEY_0, FALSE);
  assert_maps_to ('9', KEY_9, FALSE);
  assert_maps_to ('5', KEY_5, FALSE);
}

static void
test_punctuation (void)
{
  assert_maps_to ('@', KEY_2, TRUE);
  assert_maps_to ('-', KEY_MINUS, FALSE);
  assert_maps_to ('_', KEY_MINUS, TRUE);
  assert_maps_to ('.', KEY_DOT, FALSE);
  assert_maps_to (' ', KEY_SPACE, FALSE);
}

static void
test_unmapped_character_fails (void)
{
  guint16 keycode = 0;
  gboolean shift = FALSE;

  g_assert_false (char_to_keycode ('!', &keycode, &shift));
  g_assert_false (char_to_keycode ('\t', &keycode, &shift));
  g_assert_false (char_to_keycode (0x00e9 /* U+00E9 LATIN SMALL LETTER E WITH ACUTE */,
                                   &keycode, &shift));
}

int
main (int argc, char *argv[])
{
  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/vkbd/char-to-keycode/lowercase-letters", test_lowercase_letters);
  g_test_add_func ("/vkbd/char-to-keycode/uppercase-letters-set-shift",
                   test_uppercase_letters_set_shift);
  g_test_add_func ("/vkbd/char-to-keycode/digits", test_digits);
  g_test_add_func ("/vkbd/char-to-keycode/punctuation", test_punctuation);
  g_test_add_func ("/vkbd/char-to-keycode/unmapped-character-fails",
                   test_unmapped_character_fails);

  return g_test_run ();
}
