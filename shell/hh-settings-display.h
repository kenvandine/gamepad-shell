/*
 * Ubuntu Handheld Shell - Settings: Display page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-ipc.h"

#include <gtk/gtk.h>

G_BEGIN_DECLS

/**
 * hh_settings_display_new:
 * @ipc: the compositor control channel (unowned; must outlive the returned
 *   widget - main.c holds it for the whole app lifetime, same as every
 *   other user).
 *
 * Lists the named display layouts the compositor's own display-config file
 * offers (see data/ubuntu-handheld-compositor.display) and lets the user
 * pick one via a "display-select" control-socket message - persisted for
 * the next reboot, not applied live: Mir's select_layout() does not
 * reconfigure an already-running server (PLAN.md SS4.10). An "Apply
 * Settings" button appears once the pick differs from what is actually
 * running, and reboots the machine (logind Reboot, same as Settings >
 * Power > Restart) rather than making the user find that themselves.
 * Deliberately a full reboot and not just telling the compositor to quit
 * and letting GDM's autologin bring up a fresh session - confirmed live on
 * real hardware that autologin does not retrigger when the session dies
 * mid-uptime, stranding the device at a password prompt with no keyboard
 * to answer it (see on_apply_clicked()). There is still no free-form
 * resolution/refresh/scale picker: Mir has no protocol for that here, only
 * switching between layouts pre-authored into that file - see PLAN.md
 * SS2.2 and SS4.6 for why, and do not add a differently-named layout there
 * without testing it on real hardware first: every layout tried so far
 * except the one literally named "default" left the real panel disabled.
 */
GtkWidget *hh_settings_display_new (HhIpc *ipc);

G_END_DECLS
