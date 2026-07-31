#!/bin/sh
#
# Ubuntu Handheld Shell - remove desktop-integration snaps this image has
# no use for
#
# ubuntu-desktop-minimal preseeds a handful of snaps whose entire purpose
# is GNOME Shell/desktop integration - the Snap Store's own GUI, desktop
# notifications, a security-center panel, a firmware-update GUI - that this
# fullscreen, gamepad-driven shell has no tray or notification surface for
# and never launches. Worse than merely unused: snapd-desktop-integration
# specifically crash-loops under this session (repeatedly "Failed to do
# gtk init" - its GTK init evidently depends on something a non-GNOME
# session does not provide), and on real hardware the resulting sustained
# CPU contention from dozens of rapid restart cycles measurably delayed
# the compositor's own GPU driver initialization - not a cosmetic issue,
# see PLAN.md for the boot that took minutes instead of seconds because of
# it.
#
# Like ubuntu-handheld-install-snaps.sh, this can't just edit seed.yaml:
# this image is snap-preseeded (snapd's installed-state database is
# computed once at build time by snap-preseed and "unfrozen" on first real
# boot rather than seed.yaml being reprocessed), so a real, running snapd
# is needed to remove them properly - hence a first-boot unit rather than
# something done at image-build time.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -eu

for name in snapd-desktop-integration desktop-security-center firmware-updater snap-store prompting-client; do
    # Idempotent: harmless (and cheap) to run again on every boot once
    # everything is already removed.
    snap list "$name" >/dev/null 2>&1 || continue
    snap remove --purge "$name" || true
done
