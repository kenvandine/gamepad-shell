/*
 * Ubuntu Handheld Shell - curated application catalog
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gio/gdesktopappinfo.h>
#include <glib-object.h>

G_BEGIN_DECLS

#define HH_TYPE_APP (hh_app_get_type ())
G_DECLARE_FINAL_TYPE (HhApp, hh_app, HH, APP, GObject)

const char      *hh_app_get_id        (HhApp *self);
const char      *hh_app_get_name      (HhApp *self);
GIcon           *hh_app_get_icon      (HhApp *self);
GDesktopAppInfo *hh_app_get_info      (HhApp *self);
gint64           hh_app_get_last_used (HhApp *self);
guint            hh_app_get_launches  (HhApp *self);

#define HH_TYPE_APP_CATALOG (hh_app_catalog_get_type ())
G_DECLARE_FINAL_TYPE (HhAppCatalog, hh_app_catalog, HH, APP_CATALOG, GObject)

typedef enum
{
  HH_SORT_CURATED,
  HH_SORT_ALPHABETICAL,
  HH_SORT_RECENT,
} HhSortOrder;

HhAppCatalog *hh_app_catalog_new           (void);

/* Model of HhApp, updated in place when the curated list changes on disk. */
GListModel   *hh_app_catalog_get_model     (HhAppCatalog *self);

void          hh_app_catalog_set_show_all  (HhAppCatalog *self,
                                            gboolean      show_all);
gboolean      hh_app_catalog_get_show_all  (HhAppCatalog *self);

void          hh_app_catalog_set_sort_order (HhAppCatalog *self,
                                             HhSortOrder   order);

/* Path of the curated list actually in use, for diagnostics. NULL when the
 * catalog fell back to enumerating every installed application. */
const char   *hh_app_catalog_get_list_path (HhAppCatalog *self);

/* Apps the user pinned from the "show all" view, layered on top of the
 * curated list (which stays OEM/user-file-owned and is never rewritten).
 * Persisted alongside launch usage; hh_app_catalog_set_favorite() reloads
 * the model so the change is reflected immediately. */
gboolean      hh_app_catalog_is_favorite   (HhAppCatalog *self,
                                            const char   *id);
void          hh_app_catalog_set_favorite  (HhAppCatalog *self,
                                            const char   *id,
                                            gboolean      favorite);

/* Records a launch so HH_SORT_RECENT has something to work with, and
 * persists it to $XDG_DATA_HOME. */
void          hh_app_catalog_note_launch   (HhAppCatalog *self,
                                            HhApp        *app);

G_END_DECLS
