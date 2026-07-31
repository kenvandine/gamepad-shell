/*
 * Ubuntu Handheld Shell - running application tracking
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gio/gio.h>
#include <glib-object.h>

G_BEGIN_DECLS

#define HH_TYPE_TOPLEVEL (hh_toplevel_get_type ())
G_DECLARE_FINAL_TYPE (HhToplevel, hh_toplevel, HH, TOPLEVEL, GObject)

const char *hh_toplevel_get_title       (HhToplevel *self);
const char *hh_toplevel_get_app_id      (HhToplevel *self);
gboolean    hh_toplevel_get_activated   (HhToplevel *self);

/* TRUE once the compositor has confirmed the toplevel is gone (the "closed"
 * event fired). Lets a caller that is holding its own ref notice that a
 * close it asked for actually happened. */
gboolean    hh_toplevel_get_closed      (HhToplevel *self);

/* Best-effort desktop entry for the toplevel's app_id, for icon and name.
 * NULL when the app_id does not match an installed desktop file. */
GAppInfo   *hh_toplevel_get_app_info    (HhToplevel *self);

/* Raise and focus. This is what makes the switcher a switcher. */
void        hh_toplevel_activate        (HhToplevel *self);

/* Politely ask the application to quit. */
void        hh_toplevel_close           (HhToplevel *self);

#define HH_TYPE_TOPLEVEL_MANAGER (hh_toplevel_manager_get_type ())
G_DECLARE_FINAL_TYPE (HhToplevelManager, hh_toplevel_manager, HH, TOPLEVEL_MANAGER, GObject)

/**
 * hh_toplevel_manager_new:
 *
 * Binds zwlr_foreign_toplevel_manager_v1 on the GTK Wayland display.
 * Returns %NULL if the compositor does not offer the protocol to us, which
 * is the case when the shell is run outside its own compositor.
 */
HhToplevelManager *hh_toplevel_manager_new (void);

/**
 * hh_toplevel_manager_get_model:
 *
 * A #GListModel of #HhToplevel in most-recently-used order, so that index 1
 * is always "the app you were just in".
 */
GListModel        *hh_toplevel_manager_get_model (HhToplevelManager *self);

G_END_DECLS
