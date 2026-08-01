/*
 * Ubuntu Handheld Shell - on-screen keyboard: internal test seams
 *
 * The key-grid layout tables, exposed only for unit tests (see
 * tests/unit/test-hh-osk.c). Not part of the public API in hh-osk.h.
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include "hh-osk.h"

G_BEGIN_DECLS

typedef enum
{
  KEY_CHAR,
  KEY_SHIFT,
  KEY_BACKSPACE,
  KEY_ENTER,
  KEY_SPACE,
} KeyKind;

typedef struct
{
  const char *label;
  KeyKind     kind;
  gunichar    ch;
} KeySpec;

/* Each row is NULL-label-terminated (see ROW_END in hh-osk.c), not sized by
 * sizeof(), so callers - including tests - iterate until spec[i].label is
 * NULL rather than relying on an array bound. */
extern const KeySpec row_digits[];
extern const KeySpec row_qwerty[];
extern const KeySpec row_home[];
extern const KeySpec row_bottom[];
extern const KeySpec row_space[];

G_END_DECLS
