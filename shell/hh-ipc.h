/*
 * Ubuntu Handheld Shell - compositor control channel
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <glib-object.h>

G_BEGIN_DECLS

#define HH_TYPE_IPC (hh_ipc_get_type ())
G_DECLARE_FINAL_TYPE (HhIpc, hh_ipc, HH, IPC, GObject)

/**
 * hh_ipc_new:
 *
 * Connects to the compositor's control socket and emits ::command for each
 * line it sends. The compositor forwards global shortcuts this way, because
 * a fullscreen game holds keyboard focus and the shell would never see them.
 *
 * Connecting is asynchronous and retried; the shell stays usable (via the
 * controller) even if the socket never appears.
 */
HhIpc *hh_ipc_new  (void);

/* Send a command to the compositor. Silently dropped if not connected. */
void   hh_ipc_send (HhIpc      *self,
                    const char *command);

gboolean hh_ipc_is_connected (HhIpc *self);

G_END_DECLS
