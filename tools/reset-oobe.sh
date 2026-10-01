#!/bin/bash
#
# Gamepad Shell - replay first-boot setup (OOBE) for screenshots
#
# Resets the two com.ubuntu.Gamepad keys oobe.rs uses to track first-boot
# setup (setup-complete, setup-step) so the next shell start walks through
# every screen from Welcome onward, then restarts the shell.
#
# com.ubuntu.Gamepad is keyfile-backed, not dconf (see
# shell/src/gamepad_settings.rs's module doc comment for why), so this
# edits that keyfile directly rather than using `gsettings set`, which
# would not reach the running shell at all.
#
# The Wi-Fi screen (Step::Network) is skipped automatically whenever the
# device is already online - see oobe.rs's `Step::skipped()` - which a
# screenshot run normally would be, having gone through setup for real
# once already. `--keep-wifi-screen` (the default) works around that by
# turning the Wi-Fi radio off for the restart, so that screen still shows;
# turn it back on once it's on screen (or any time after) with
# `nmcli radio wifi on` - the saved network reconnects on its own, no need
# to re-enter its password, and the on-screen "Skip" button live-updates
# to "Continue" within a couple of seconds once it does.
#
# Usage:
#   tools/reset-oobe.sh                 # reset + keep the Wi-Fi screen (default)
#   tools/reset-oobe.sh --skip-network  # reset, but let Wi-Fi auto-skip as normal
#   tools/reset-oobe.sh --wifi-on       # just turn the Wi-Fi radio back on
#
# Run this on the device itself (or over `ssh player@host`), not in this
# source checkout - it edits the *running* shell's state and restarts it.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -euo pipefail

log() { printf '\033[1;38;5;208m==>\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31m error:\033[0m %s\n' "$*" >&2; exit 1; }

if [ "${1:-}" = "--wifi-on" ]; then
    log "turning the Wi-Fi radio back on"
    nmcli radio wifi on
    exit 0
fi

KEEP_WIFI_SCREEN=1
if [ "${1:-}" = "--skip-network" ]; then
    KEEP_WIFI_SCREEN=0
fi

# Same path the shell itself resolves (glib::user_state_dir(), i.e.
# $XDG_STATE_HOME or ~/.local/state) - under the snap that is
# $SNAP_USER_COMMON/.local/state (see snap/snapcraft.yaml's
# XDG_STATE_HOME override), which is ~/snap/gamepad-shell/common/.local/state
# on disk.
if [ -n "${XDG_STATE_HOME:-}" ]; then
    STATE_DIR="$XDG_STATE_HOME/gamepad-shell"
elif [ -d "$HOME/snap/gamepad-shell/common" ]; then
    STATE_DIR="$HOME/snap/gamepad-shell/common/.local/state/gamepad-shell"
else
    STATE_DIR="$HOME/.local/state/gamepad-shell"
fi
SETTINGS_INI="$STATE_DIR/settings.ini"

[ -d "$STATE_DIR" ] || die "no such directory: $STATE_DIR (has the shell ever run here?)"

if [ -f "$SETTINGS_INI" ]; then
    cp "$SETTINGS_INI" "$SETTINGS_INI.bak"
    log "backed up $SETTINGS_INI -> $SETTINGS_INI.bak"
fi

log "resetting setup-complete/setup-step in $SETTINGS_INI"
python3 - "$SETTINGS_INI" <<'PYEOF'
import sys

path = sys.argv[1]
try:
    with open(path) as f:
        lines = f.readlines()
except FileNotFoundError:
    lines = []

wanted = {"setup-complete": "false", "setup-step": "''"}
out = []
in_group = False
seen_group = False
seen_keys = set()

for line in lines:
    stripped = line.strip()
    if stripped.startswith("[") and stripped.endswith("]"):
        if in_group:
            for key in set(wanted) - seen_keys:
                out.append(f"{key}={wanted[key]}\n")
        in_group = stripped == "[gamepad]"
        if in_group:
            seen_group = True
            seen_keys = set()
        out.append(line)
        continue
    if in_group:
        key = stripped.split("=", 1)[0] if "=" in stripped else None
        if key in wanted:
            out.append(f"{key}={wanted[key]}\n")
            seen_keys.add(key)
            continue
    out.append(line)

if in_group:
    for key in set(wanted) - seen_keys:
        out.append(f"{key}={wanted[key]}\n")
elif not seen_group:
    if out and not out[-1].endswith("\n"):
        out.append("\n")
    out.append("[gamepad]\n")
    for key, value in wanted.items():
        out.append(f"{key}={value}\n")

with open(path, "w") as f:
    f.writelines(out)
PYEOF

if [ "$KEEP_WIFI_SCREEN" = 1 ]; then
    if command -v nmcli >/dev/null 2>&1 && [ "$(nmcli radio wifi 2>/dev/null)" = "enabled" ]; then
        log "turning the Wi-Fi radio off so the Wi-Fi screen doesn't auto-skip"
        nmcli radio wifi off
        log "remember: run 'tools/reset-oobe.sh --wifi-on' (or 'nmcli radio wifi on') once you reach that screen"
    else
        log "Wi-Fi already off, or nmcli unavailable - nothing to do there"
    fi
fi

log "restarting the shell"
if command -v snap >/dev/null 2>&1 && snap list gamepad-shell >/dev/null 2>&1; then
    snap restart gamepad-shell
else
    systemctl --user restart snap.gamepad-shell.gamepad-shell.service
fi

log "done - setup starts over at Welcome the next time the shell shows a frame"
