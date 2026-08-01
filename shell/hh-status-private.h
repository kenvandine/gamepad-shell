/*
 * Ubuntu Handheld Shell - status area: internal test seams
 *
 * The pure UPower/NetworkManager property -> display decision logic,
 * factored out of update_battery()/update_network() so it can be unit
 * tested without a live D-Bus connection or GTK widgets. Exposed only for
 * tests (see tests/unit/test-hh-status-display.c); not part of the public
 * API in hh-status.h.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-status.h"

G_BEGIN_DECLS

typedef struct
{
  gboolean    visible;       /* FALSE hides the whole battery indicator */
  double      level;         /* only meaningful when visible */
  guint32     battery_state; /* org.freedesktop.UPower.Device.State; only meaningful when visible */
  const char *icon_name;     /* only meaningful when visible */
  gboolean    critical;      /* only meaningful when visible */
} BatteryDisplay;

/* @present, @type, @percentage, @state are UPower's Device.IsPresent,
 * .Type, .Percentage, .State properties (any may be NULL, meaning "not
 * cached yet" - see hh_status.c's connect_system_services()). */
BatteryDisplay compute_battery_display (GVariant *present, GVariant *type,
                                        GVariant *percentage, GVariant *state);

typedef struct
{
  const char *icon_name;
} NetworkDisplay;

/* @state, @type are NetworkManager's root object's .State and
 * .PrimaryConnectionType properties (either may be NULL). Always visible
 * when there is a NetworkManager proxy at all - see update_network(). */
NetworkDisplay compute_network_display (GVariant *state, GVariant *type);

G_END_DECLS
