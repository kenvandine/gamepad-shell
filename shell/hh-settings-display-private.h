/*
 * Ubuntu Handheld Shell - Settings: Display page: internal test seams
 *
 * Exposed only for unit tests (see tests/unit/test-hh-settings-display.c).
 * Not part of the public API in hh-settings-display.h.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-settings-display.h"

G_BEGIN_DECLS

/* Cosmetic name -> label/description lookup, falling back to the raw name
 * (label) or NULL (description) for a layout not in known_layouts[]. */
const char       *layout_label       (const char *name);
const char       *layout_description (const char *name);

/* known_layouts[]'s "name" fields, NULL-terminated - what the drift check
 * in tests/unit/test-hh-settings-display.c compares against the layout
 * names actually defined in data/ubuntu-handheld-compositor.display. */
const char *const *known_layout_names (void);

/* Writes @name to $XDG_STATE_HOME/ubuntu-handheld-shell/display-layout. */
void               persist_choice     (const char *name);

G_END_DECLS
