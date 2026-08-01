/*
 * Ubuntu Handheld Shell - unit tests for the status area's pure display logic
 *
 * compute_battery_display() and compute_network_display() turn cached
 * UPower/NetworkManager D-Bus properties into icon/label/visibility
 * decisions, with no D-Bus connection or GTK widget needed - see
 * hh-status-private.h. RUST-MIGRATION.md's status.rs needs the same
 * thresholds and fallbacks.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-status-private.h"

/* org.freedesktop.UPower.Device.State / NetworkManager.State constants,
 * matching the #defines in hh-status.c (not exposed via the private
 * header, since the tests only need to construct property values, not
 * the decision thresholds themselves). */
#define UPOWER_STATE_CHARGING      1
#define UPOWER_STATE_DISCHARGING   2
#define UPOWER_STATE_FULLY_CHARGED 4
#define NM_STATE_CONNECTED_GLOBAL  70
#define NM_STATE_CONNECTED_LOCAL   50

static GVariant *
vbool (gboolean value)
{
  return g_variant_ref_sink (g_variant_new_boolean (value));
}

static GVariant *
vu32 (guint32 value)
{
  return g_variant_ref_sink (g_variant_new_uint32 (value));
}

static GVariant *
vdouble (double value)
{
  return g_variant_ref_sink (g_variant_new_double (value));
}

static GVariant *
vstring (const char *value)
{
  return g_variant_ref_sink (g_variant_new_string (value));
}

/* --------------------------------------------------- compute_battery_display */

static void
test_battery_no_properties_is_hidden (void)
{
  BatteryDisplay d = compute_battery_display (NULL, NULL, NULL, NULL);
  g_assert_false (d.visible);
}

static void
test_battery_present_false_is_hidden (void)
{
  g_autoptr (GVariant) present = vbool (FALSE);
  g_autoptr (GVariant) percentage = vdouble (50.0);
  BatteryDisplay d = compute_battery_display (present, NULL, percentage, NULL);
  g_assert_false (d.visible);
}

static void
test_battery_present_true_without_percentage_is_hidden (void)
{
  g_autoptr (GVariant) present = vbool (TRUE);
  BatteryDisplay d = compute_battery_display (present, NULL, NULL, NULL);
  g_assert_false (d.visible);
}

static void
test_battery_type_fallback_line_power_is_hidden (void)
{
  g_autoptr (GVariant) type = vu32 (1); /* 1 = Line Power, not Battery */
  g_autoptr (GVariant) percentage = vdouble (50.0);
  BatteryDisplay d = compute_battery_display (NULL, type, percentage, NULL);
  g_assert_false (d.visible);
}

static void
test_battery_type_fallback_battery_is_shown (void)
{
  g_autoptr (GVariant) type = vu32 (2); /* 2 = Battery */
  g_autoptr (GVariant) percentage = vdouble (50.0);
  BatteryDisplay d = compute_battery_display (NULL, type, percentage, NULL);
  g_assert_true (d.visible);
  g_assert_cmpfloat (d.level, ==, 50.0);
}

static void
test_battery_percentage_only_fallback_is_shown (void)
{
  g_autoptr (GVariant) percentage = vdouble (33.0);
  BatteryDisplay d = compute_battery_display (NULL, NULL, percentage, NULL);
  g_assert_true (d.visible);
}

static void
test_battery_icon_thresholds (void)
{
  g_autoptr (GVariant) present = vbool (TRUE);

  struct { double level; const char *icon; } cases[] = {
    { 95, "battery-full-symbolic" },
    { 80, "battery-full-symbolic" },
    { 70, "battery-good-symbolic" },
    { 55, "battery-good-symbolic" },
    { 40, "battery-low-symbolic" },
    { 30, "battery-low-symbolic" },
    { 20, "battery-caution-symbolic" },
    { 10, "battery-caution-symbolic" },
    { 5,  "battery-empty-symbolic" },
  };

  for (guint i = 0; i < G_N_ELEMENTS (cases); i++)
    {
      g_autoptr (GVariant) percentage = vdouble (cases[i].level);
      BatteryDisplay d = compute_battery_display (present, NULL, percentage, NULL);

      g_assert_true (d.visible);
      g_assert_cmpstr (d.icon_name, ==, cases[i].icon);
    }
}

static void
test_battery_charging_overrides_level_icon (void)
{
  g_autoptr (GVariant) present = vbool (TRUE);
  g_autoptr (GVariant) percentage = vdouble (20.0); /* would be "caution" alone */
  g_autoptr (GVariant) charging = vu32 (UPOWER_STATE_CHARGING);
  g_autoptr (GVariant) full = vu32 (UPOWER_STATE_FULLY_CHARGED);

  BatteryDisplay a = compute_battery_display (present, NULL, percentage, charging);
  g_assert_cmpstr (a.icon_name, ==, "battery-full-charging-symbolic");
  g_assert_false (a.critical); /* charging is never "critical", regardless of level */

  BatteryDisplay b = compute_battery_display (present, NULL, percentage, full);
  g_assert_cmpstr (b.icon_name, ==, "battery-full-charging-symbolic");
}

static void
test_battery_critical_at_or_below_15_percent_while_discharging (void)
{
  g_autoptr (GVariant) present = vbool (TRUE);
  g_autoptr (GVariant) discharging = vu32 (UPOWER_STATE_DISCHARGING);

  g_autoptr (GVariant) at_15 = vdouble (15.0);
  g_autoptr (GVariant) at_16 = vdouble (16.0);

  BatteryDisplay critical = compute_battery_display (present, NULL, at_15, discharging);
  BatteryDisplay not_critical = compute_battery_display (present, NULL, at_16, discharging);

  g_assert_true (critical.critical);
  g_assert_false (not_critical.critical);
}

/* --------------------------------------------------- compute_network_display */

static void
test_network_no_properties_is_offline (void)
{
  NetworkDisplay d = compute_network_display (NULL, NULL);
  g_assert_cmpstr (d.icon_name, ==, "network-offline-symbolic");
}

static void
test_network_connected_without_type_is_offline (void)
{
  g_autoptr (GVariant) state = vu32 (NM_STATE_CONNECTED_GLOBAL);
  NetworkDisplay d = compute_network_display (state, NULL);
  g_assert_cmpstr (d.icon_name, ==, "network-offline-symbolic");
}

static void
test_network_below_global_threshold_is_offline (void)
{
  g_autoptr (GVariant) state = vu32 (NM_STATE_CONNECTED_LOCAL);
  g_autoptr (GVariant) type = vstring ("802-11-wireless");
  NetworkDisplay d = compute_network_display (state, type);
  g_assert_cmpstr (d.icon_name, ==, "network-offline-symbolic");
}

static void
test_network_connection_type_icons (void)
{
  g_autoptr (GVariant) state = vu32 (NM_STATE_CONNECTED_GLOBAL);

  struct { const char *type; const char *icon; } cases[] = {
    { "802-11-wireless",     "network-wireless-signal-excellent-symbolic" },
    { "802-3-ethernet",      "network-wired-symbolic" },
    { "gsm",                 "network-cellular-signal-excellent-symbolic" },
    { "cdma",                "network-cellular-signal-excellent-symbolic" },
    { "some-future-bearer",  "network-transmit-receive-symbolic" },
  };

  for (guint i = 0; i < G_N_ELEMENTS (cases); i++)
    {
      g_autoptr (GVariant) type = vstring (cases[i].type);
      NetworkDisplay d = compute_network_display (state, type);

      g_assert_cmpstr (d.icon_name, ==, cases[i].icon);
    }
}

int
main (int argc, char *argv[])
{
  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/status/battery/no-properties-is-hidden", test_battery_no_properties_is_hidden);
  g_test_add_func ("/status/battery/present-false-is-hidden", test_battery_present_false_is_hidden);
  g_test_add_func ("/status/battery/present-true-without-percentage-is-hidden",
                   test_battery_present_true_without_percentage_is_hidden);
  g_test_add_func ("/status/battery/type-fallback-line-power-is-hidden",
                   test_battery_type_fallback_line_power_is_hidden);
  g_test_add_func ("/status/battery/type-fallback-battery-is-shown",
                   test_battery_type_fallback_battery_is_shown);
  g_test_add_func ("/status/battery/percentage-only-fallback-is-shown",
                   test_battery_percentage_only_fallback_is_shown);
  g_test_add_func ("/status/battery/icon-thresholds", test_battery_icon_thresholds);
  g_test_add_func ("/status/battery/charging-overrides-level-icon",
                   test_battery_charging_overrides_level_icon);
  g_test_add_func ("/status/battery/critical-at-or-below-15-percent-while-discharging",
                   test_battery_critical_at_or_below_15_percent_while_discharging);

  g_test_add_func ("/status/network/no-properties-is-offline", test_network_no_properties_is_offline);
  g_test_add_func ("/status/network/connected-without-type-is-offline",
                   test_network_connected_without_type_is_offline);
  g_test_add_func ("/status/network/below-global-threshold-is-offline",
                   test_network_below_global_threshold_is_offline);
  g_test_add_func ("/status/network/connection-type-icons", test_network_connection_type_icons);

  return g_test_run ();
}
