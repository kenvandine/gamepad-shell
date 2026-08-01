/*
 * Ubuntu Handheld Shell - unit tests for game controller input mapping
 *
 * These exercise the pure decision functions hh-gamepad.c exposes for
 * testing (see hh-gamepad-private.h): analog deadzone math, evdev-code to
 * logical-button mapping, the d-pad tie-break rule, and gamepad
 * detection. RUST-MIGRATION.md's gamepad.rs has to reproduce these
 * bit-for-bit for controller feel to stay the same.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-gamepad-private.h"

#include <glib.h>
#include <math.h>

#define TEST_LONG_BITS (sizeof (unsigned long) * 8)
#define TEST_NBITS(x)  ((((x) - 1) / TEST_LONG_BITS) + 1)

static void
set_bit (unsigned long *array, int bit)
{
  array[bit / TEST_LONG_BITS] |= 1UL << (bit % TEST_LONG_BITS);
}

static struct input_absinfo
absinfo (int minimum, int maximum)
{
  struct input_absinfo info = { 0 };
  info.minimum = minimum;
  info.maximum = maximum;
  return info;
}

/* --------------------------------------------------------- axis_analog */

static void
test_axis_analog_centre_is_zero (void)
{
  struct input_absinfo info = absinfo (-100, 100);
  g_assert_cmpfloat (axis_analog (&info, 0), ==, 0.0);
}

static void
test_axis_analog_within_deadzone_is_zero (void)
{
  struct input_absinfo info = absinfo (-100, 100);
  g_assert_cmpfloat (axis_analog (&info, 10), ==, 0.0);
  g_assert_cmpfloat (axis_analog (&info, -10), ==, 0.0);
}

static void
test_axis_analog_deadzone_edge_reads_as_zero (void)
{
  struct input_absinfo info = absinfo (-100, 100);
  /* value=20 -> normalised=0.20, exactly POINTER_DEADZONE: not "within" it
   * (strict <), but rescaling it lands back on exactly 0. */
  g_assert_cmpfloat (axis_analog (&info, 20), ==, 0.0);
}

static void
test_axis_analog_rescales_past_deadzone (void)
{
  struct input_absinfo info = absinfo (-100, 100);

  g_assert_cmpfloat (fabs (axis_analog (&info, 60) - 0.5), <, 1e-9);
  g_assert_cmpfloat (fabs (axis_analog (&info, -60) - -0.5), <, 1e-9);
}

static void
test_axis_analog_full_deflection_clamps_to_one (void)
{
  struct input_absinfo info = absinfo (-100, 100);

  g_assert_cmpfloat (axis_analog (&info, 100), ==, 1.0);
  g_assert_cmpfloat (axis_analog (&info, -100), ==, -1.0);
  /* Even a wildly out-of-range report must stay clamped. */
  g_assert_cmpfloat (axis_analog (&info, 1000), ==, 1.0);
}

static void
test_axis_analog_degenerate_range_is_zero (void)
{
  struct input_absinfo info = absinfo (0, 0);
  g_assert_cmpfloat (axis_analog (&info, 0), ==, 0.0);
}

/* ------------------------------------------------------- button_for_key */

static void
test_button_for_key_known_codes (void)
{
  g_assert_cmpint (button_for_key (BTN_SOUTH), ==, HH_PAD_A);
  g_assert_cmpint (button_for_key (BTN_EAST), ==, HH_PAD_B);
  g_assert_cmpint (button_for_key (BTN_WEST), ==, HH_PAD_X);
  g_assert_cmpint (button_for_key (BTN_NORTH), ==, HH_PAD_Y);
  g_assert_cmpint (button_for_key (BTN_TL), ==, HH_PAD_L1);
  g_assert_cmpint (button_for_key (BTN_TR), ==, HH_PAD_R1);
  g_assert_cmpint (button_for_key (BTN_START), ==, HH_PAD_START);
  g_assert_cmpint (button_for_key (BTN_SELECT), ==, HH_PAD_SELECT);
  g_assert_cmpint (button_for_key (BTN_MODE), ==, HH_PAD_GUIDE);
  g_assert_cmpint (button_for_key (BTN_THUMBL), ==, HH_PAD_STICK_CLICK);
  g_assert_cmpint (button_for_key (BTN_DPAD_UP), ==, HH_PAD_UP);
  g_assert_cmpint (button_for_key (BTN_DPAD_DOWN), ==, HH_PAD_DOWN);
  g_assert_cmpint (button_for_key (BTN_DPAD_LEFT), ==, HH_PAD_LEFT);
  g_assert_cmpint (button_for_key (BTN_DPAD_RIGHT), ==, HH_PAD_RIGHT);
}

static void
test_button_for_key_unknown_code_is_none (void)
{
  g_assert_cmpint (button_for_key (BTN_TOOL_PEN), ==, HH_PAD_NONE);
}

/* ------------------------------------------------------- hat_direction */

static void
test_hat_direction_single_axis (void)
{
  g_assert_cmpint (hat_direction (0, -1), ==, HH_PAD_UP);
  g_assert_cmpint (hat_direction (0, 1), ==, HH_PAD_DOWN);
  g_assert_cmpint (hat_direction (-1, 0), ==, HH_PAD_LEFT);
  g_assert_cmpint (hat_direction (1, 0), ==, HH_PAD_RIGHT);
  g_assert_cmpint (hat_direction (0, 0), ==, HH_PAD_NONE);
}

static void
test_hat_direction_vertical_wins_ties (void)
{
  g_assert_cmpint (hat_direction (1, -1), ==, HH_PAD_UP);
  g_assert_cmpint (hat_direction (-1, -1), ==, HH_PAD_UP);
  g_assert_cmpint (hat_direction (1, 1), ==, HH_PAD_DOWN);
  g_assert_cmpint (hat_direction (-1, 1), ==, HH_PAD_DOWN);
}

/* ------------------------------------------------ bits_look_like_gamepad */

static void
test_bits_look_like_gamepad_requires_btn_south (void)
{
  unsigned long keys[TEST_NBITS (KEY_MAX)] = { 0 };
  unsigned long abs[TEST_NBITS (ABS_MAX)] = { 0 };

  set_bit (abs, ABS_X);
  g_assert_false (bits_look_like_gamepad (keys, abs));
}

static void
test_bits_look_like_gamepad_requires_an_axis (void)
{
  unsigned long keys[TEST_NBITS (KEY_MAX)] = { 0 };
  unsigned long abs[TEST_NBITS (ABS_MAX)] = { 0 };

  set_bit (keys, BTN_SOUTH);
  g_assert_false (bits_look_like_gamepad (keys, abs));
}

static void
test_bits_look_like_gamepad_accepts_stick_axis (void)
{
  unsigned long keys[TEST_NBITS (KEY_MAX)] = { 0 };
  unsigned long abs[TEST_NBITS (ABS_MAX)] = { 0 };

  set_bit (keys, BTN_SOUTH);
  set_bit (abs, ABS_X);
  g_assert_true (bits_look_like_gamepad (keys, abs));
}

static void
test_bits_look_like_gamepad_accepts_hat_only (void)
{
  unsigned long keys[TEST_NBITS (KEY_MAX)] = { 0 };
  unsigned long abs[TEST_NBITS (ABS_MAX)] = { 0 };

  set_bit (keys, BTN_SOUTH);
  set_bit (abs, ABS_HAT0X);
  g_assert_true (bits_look_like_gamepad (keys, abs));
}

int
main (int argc, char *argv[])
{
  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/gamepad/axis-analog/centre-is-zero", test_axis_analog_centre_is_zero);
  g_test_add_func ("/gamepad/axis-analog/within-deadzone-is-zero",
                   test_axis_analog_within_deadzone_is_zero);
  g_test_add_func ("/gamepad/axis-analog/deadzone-edge-reads-as-zero",
                   test_axis_analog_deadzone_edge_reads_as_zero);
  g_test_add_func ("/gamepad/axis-analog/rescales-past-deadzone",
                   test_axis_analog_rescales_past_deadzone);
  g_test_add_func ("/gamepad/axis-analog/full-deflection-clamps-to-one",
                   test_axis_analog_full_deflection_clamps_to_one);
  g_test_add_func ("/gamepad/axis-analog/degenerate-range-is-zero",
                   test_axis_analog_degenerate_range_is_zero);

  g_test_add_func ("/gamepad/button-for-key/known-codes", test_button_for_key_known_codes);
  g_test_add_func ("/gamepad/button-for-key/unknown-code-is-none",
                   test_button_for_key_unknown_code_is_none);

  g_test_add_func ("/gamepad/hat-direction/single-axis", test_hat_direction_single_axis);
  g_test_add_func ("/gamepad/hat-direction/vertical-wins-ties",
                   test_hat_direction_vertical_wins_ties);

  g_test_add_func ("/gamepad/bits-look-like-gamepad/requires-btn-south",
                   test_bits_look_like_gamepad_requires_btn_south);
  g_test_add_func ("/gamepad/bits-look-like-gamepad/requires-an-axis",
                   test_bits_look_like_gamepad_requires_an_axis);
  g_test_add_func ("/gamepad/bits-look-like-gamepad/accepts-stick-axis",
                   test_bits_look_like_gamepad_accepts_stick_axis);
  g_test_add_func ("/gamepad/bits-look-like-gamepad/accepts-hat-only",
                   test_bits_look_like_gamepad_accepts_hat_only);

  return g_test_run ();
}
