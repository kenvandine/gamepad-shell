/*
 * Ubuntu Handheld Shell - running application tracking: internal test seams
 *
 * A handful of otherwise-static pure functions, exposed only for unit
 * tests (see tests/unit/test-hh-toplevels.c). Not part of the public API
 * in hh-toplevels.h.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-toplevels.h"

G_BEGIN_DECLS

/* MRU reordering: moves @toplevel to the front of @model, a no-op if it is
 * already there or not found. Takes the model directly (rather than an
 * HhToplevelManager, whose fields are private to hh-toplevels.c) so it can
 * be tested without a live Wayland connection. */
void      move_to_front  (GListStore *model, HhToplevel *toplevel);

/* app_id -> GAppInfo fallback chain: exact id.desktop, lowercased
 * id.desktop, then a StartupWMClass scan. See resolve_app_info(). */
GAppInfo *resolve_app_info (const char *app_id);

G_END_DECLS
