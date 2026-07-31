#!/bin/sh
#
# Ubuntu Handheld Shell - install any snaps bundled with this image
#
# For a preseeded image, snapd's own installed-state database
# (/var/lib/snapd/state.json) is computed once at build time by
# snap-preseed and baked in as-is; first boot just "unfreezes" that
# pre-computed state rather than reprocessing seed.yaml, so appending
# entries to seed.yaml after the fact has no effect. Snaps this image needs
# beyond what the base Ubuntu Desktop image already carries are instead
# installed for real here, once snapd itself is up and running.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -eu

SNAP_DIR="/var/lib/ubuntu-handheld-shell/snaps"

[ -d "$SNAP_DIR" ] || exit 0

for snap_file in "$SNAP_DIR"/*.snap; do
    [ -e "$snap_file" ] || continue
    name="$(basename "$snap_file" .snap)"

    # Idempotent: harmless (and cheap) to run again on every boot once
    # everything is already installed.
    if snap list "$name" >/dev/null 2>&1; then
        continue
    fi

    assert_file="$SNAP_DIR/$name.assert"
    if [ -f "$assert_file" ]; then
        snap ack "$assert_file"
    fi
    snap install "$snap_file"

    # A local-file install has no store channel to track, so `snap list`
    # shows no Tracking and `snap refresh` would never update it. --amend
    # tells snapd to adopt a channel for a revision the store doesn't know
    # came from there. Best-effort: needs the store to be reachable, which
    # this offline-first install can't assume.
    channel_file="$SNAP_DIR/$name.channel"
    if [ -f "$channel_file" ]; then
        snap refresh --amend --channel="$(cat "$channel_file")" "$name" || true
    fi
done
