/*
 * Ubuntu Handheld Shell - Settings: About page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#pragma once

#include <gtk/gtk.h>

G_BEGIN_DECLS

/**
 * hh_settings_about_new:
 *
 * A read-only page of local hardware/OS facts: OS version, kernel, device
 * model, CPU, memory, storage, GPU driver and the shell's own version.
 * Every field is a local file read (/proc, /sys, /etc/os-release) - no
 * network or D-Bus dependency, so it always has something to show. Missing
 * facts (e.g. no DMI table in the emulator) render as "Unknown" rather than
 * hiding the row, so the layout does not jump between real hardware and VM.
 */
GtkWidget *hh_settings_about_new (void);

G_END_DECLS
