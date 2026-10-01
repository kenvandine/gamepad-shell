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
# The Wi-Fi screen (Step::Network) normally skips itself whenever the
# device is already online - which it will be on anything already set up
# once for real, over the same Wi-Fi an ssh session for screenshots would
# be using. Rather than touching the radio (which would cut that very ssh
# session), this drops a marker file oobe::show_all_steps() checks - see
# its doc comment in shell/src/oobe.rs - that disables only that one skip;
# the Network screen itself still shows its real Wi-Fi state (Connected,
# with a Continue button) rather than faking "offline". The marker is
# removed automatically once setup actually finishes.
#
# Usage:
#   tools/reset-oobe.sh
#
# Run this on the device itself (or over `ssh player@host`), not in this
# source checkout - it edits the *running* shell's state and restarts it.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -euo pipefail

log() { printf '\033[1;38;5;208m==>\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31m error:\033[0m %s\n' "$*" >&2; exit 1; }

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

mkdir -p "$STATE_DIR"

if [ -f "$SETTINGS_INI" ]; then
    cp "$SETTINGS_INI" "$SETTINGS_INI.bak"
    log "backed up $SETTINGS_INI -> $SETTINGS_INI.bak"
fi

log "resetting setup-complete/setup-step in $SETTINGS_INI"
# awk, not python3 - the snap (and many bare devices) has no system
# Python, only what's bundled inside other snaps' own confinement.
touch "$SETTINGS_INI"
EMPTY_STEP_VALUE="''"
awk -v step_value="$EMPTY_STEP_VALUE" '
    BEGIN {
        want["setup-complete"] = "false"
        want["setup-step"] = step_value
        in_group = 0
        seen_group = 0
    }
    function flush_missing(    key) {
        for (key in want) {
            if (!(key in seen)) print key "=" want[key]
        }
        delete seen
    }
    /^\[.*\]$/ {
        if (in_group) flush_missing()
        in_group = ($0 == "[gamepad]")
        if (in_group) seen_group = 1
        print
        next
    }
    {
        if (in_group) {
            split($0, parts, "=")
            key = parts[1]
            if (key in want) {
                print key "=" want[key]
                seen[key] = 1
                next
            }
        }
        print
    }
    END {
        if (in_group) flush_missing()
        else if (!seen_group) {
            print "[gamepad]"
            for (key in want) print key "=" want[key]
        }
    }
' "$SETTINGS_INI" > "$SETTINGS_INI.tmp"
mv "$SETTINGS_INI.tmp" "$SETTINGS_INI"

log "dropping the show-all-steps marker, so the Wi-Fi screen doesn't auto-skip"
touch "$STATE_DIR/oobe-show-all-steps"

log "restarting the shell"
if command -v snap >/dev/null 2>&1 && snap list gamepad-shell >/dev/null 2>&1; then
    # Plain `snap restart` is refused ("access denied (try with sudo)") for
    # the player account on a real device - confirmed live: the settings
    # file was rewritten correctly but the already-running shell, which
    # made its OOBE decision at its own last startup, was never actually
    # restarted to notice. sudo here is passwordless on a shipping device
    # (player is provisioned into the sudo group with NOPASSWD - see
    # pc-gamepad-gadget); it may still prompt elsewhere, which is fine for
    # this interactive, ssh-at-a-keyboard tool.
    sudo snap restart gamepad-shell
else
    systemctl --user restart snap.gamepad-shell.gamepad-shell.service
fi

log "done - setup starts over at Welcome, every screen reachable, ssh (and Wi-Fi) untouched"
