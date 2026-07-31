/*
 * Ubuntu Handheld Shell - Settings: Time page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gtk/gtk.h>

G_BEGIN_DECLS

/**
 * hh_settings_time_new:
 *
 * Timezone picker, network-time toggle, and manual date/time entry (only
 * offered while network time is off), backed by systemd-timedated over
 * org.freedesktop.timedate1 on the system bus. Degrades to an
 * "unavailable" state if that service is not present.
 *
 * Every action here (SetTimezone/SetNTP/SetTime) is `auth_admin` by
 * default in timedated's own polkit policy, and this session has no polkit
 * authentication agent to answer a prompt - see
 * data/50-ubuntu-handheld-settings.rules, which this page depends on to do
 * anything at all.
 *
 * Owns its own embedded on-screen keyboard for the manual date/time
 * fields, the same way and for the same reason as hh-settings-network.c -
 * see its header comment.
 */
GtkWidget *hh_settings_time_new (void);

G_END_DECLS
