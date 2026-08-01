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
 * offers (see data/ubuntu-handheld-compositor.display, which includes a
 * ladder of scale-only variants for a scale picker) and lets the user pick
 * one via a "display-select" control-socket message - persisted for the
 * next session start, not applied live: Mir's select_layout() does not
 * reconfigure an already-running server (PLAN.md SS4.10). An "Apply
 * Settings" button appears once the pick differs from what is actually
 * running, and restarts the session (a "quit" control-socket message,
 * relying on GDM's autologin to bring up a fresh one) rather than making
 * the user find Settings > Power for that. There is still no free-form
 * resolution/refresh/scale picker: Mir has no protocol for that here, only
 * switching between layouts pre-authored into that file - see PLAN.md
 * SS2.2 and SS4.6 for why.
 */
GtkWidget *hh_settings_display_new (HhIpc *ipc);

G_END_DECLS
