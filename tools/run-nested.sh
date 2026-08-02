#!/bin/bash
#
# Ubuntu Handheld Shell - run from the build tree, nested in your desktop
#
# Starts the compositor as a window inside your existing session at the
# target handheld's panel geometry, running the freshly built shell against
# the in-tree data files. Nothing needs to be installed.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -euo pipefail

SOURCE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="${BUILD_DIR:-$SOURCE_DIR/build}"
RESOLUTION="${RESOLUTION:-1920x1200}"

log() { printf '\033[1;38;5;208m==>\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31m error:\033[0m %s\n' "$*" >&2; exit 1; }

[ -d "$BUILD_DIR" ] || die "no build directory. Run: meson setup build && ninja -C build"

log "building (ninja)"
ninja -C "$BUILD_DIR" >/dev/null

log "building (cargo)"
CARGO_TARGET_DIR="$BUILD_DIR/cargo-target"
cargo build --quiet \
    --manifest-path "$SOURCE_DIR/shell/Cargo.toml" \
    --target-dir "$CARGO_TARGET_DIR" \
    --bin ubuntu-handheld-shell

COMPOSITOR="$BUILD_DIR/compositor/ubuntu-handheld-compositor"
# Overridable to point at a different shell build entirely.
SHELL_BIN="${UBUNTU_HANDHELD_SHELL_BINARY:-$CARGO_TARGET_DIR/debug/ubuntu-handheld-shell}"

[ -x "$COMPOSITOR" ] || die "missing $COMPOSITOR"
[ -x "$SHELL_BIN" ] || die "missing $SHELL_BIN"

# --- in-tree GSettings schema ------------------------------------------
SCHEMA_DIR="$BUILD_DIR/test-schemas"
mkdir -p "$SCHEMA_DIR"
cp -f "$SOURCE_DIR/data/com.ubuntu.HandheldShell.gschema.xml" "$SCHEMA_DIR/"
glib-compile-schemas "$SCHEMA_DIR"

# The system schemas must stay reachable: the shell reads the GNOME
# background and interface schemas too.
export GSETTINGS_SCHEMA_DIR="$SCHEMA_DIR:${GSETTINGS_SCHEMA_DIR:-/usr/share/glib-2.0/schemas}"

# --- in-tree curated list ----------------------------------------------
CONFIG_DIR="$BUILD_DIR/test-config"
mkdir -p "$CONFIG_DIR/ubuntu-handheld-shell"
cp -f "$SOURCE_DIR/data/apps.list" "$CONFIG_DIR/ubuntu-handheld-shell/apps.list"
cp -f "$SOURCE_DIR/data/keyboard-passthrough.list" "$CONFIG_DIR/ubuntu-handheld-shell/keyboard-passthrough.list"

# Same reasoning: without this, miral::DisplayConfiguration falls through
# to whatever got installed at /etc/xdg by a previous .deb (stale, and easy
# to mistake for the in-tree file actually being tested - this bit once
# already, see git history).
cp -f "$SOURCE_DIR/data/ubuntu-handheld-compositor.display" "$CONFIG_DIR/ubuntu-handheld-compositor.display"

export XDG_CONFIG_DIRS="$CONFIG_DIR:${XDG_CONFIG_DIRS:-/etc/xdg}"

export UBUNTU_HANDHELD_SHELL_BINARY="$SHELL_BIN"

# Mir names the socket it creates after WAYLAND_DISPLAY. Inheriting the host
# session's value makes it try to take over wayland-0 and abort.
export WAYLAND_DISPLAY="${NESTED_WAYLAND_DISPLAY:-wayland-handheld}"

# Nesting on the X11 platform, because it is the only one that takes an
# exact output size, which is the whole point of testing at panel geometry.
#
# Over ssh there is no display to nest into, so fall back to Mir's virtual
# platform: the session runs with nothing on screen, and tools/hh-shot
# reads frames back over zwlr_screencopy_manager_v1.
#
# Note on the virtual platform: it delivers no frame callbacks, so clients
# paint once and then freeze. It is fine for checking that the session comes
# up, but anything that has to animate or change needs a real host display,
# so prefer nesting in a host Wayland session when there is one.
PLATFORM="${PLATFORM:-auto}"
HOST_WAYLAND="${HOST_WAYLAND:-}"

if [ -z "$HOST_WAYLAND" ] && [ -S "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/wayland-0" ]; then
    HOST_WAYLAND=wayland-0
fi

if [ "$PLATFORM" = auto ]; then
    if [ -n "${DISPLAY:-}" ]; then PLATFORM=x11
    elif [ -n "$HOST_WAYLAND" ]; then PLATFORM=wayland
    else PLATFORM=virtual; fi
fi

case "$PLATFORM" in
wayland)
    [ -n "$HOST_WAYLAND" ] || die "PLATFORM=wayland needs a host compositor; set HOST_WAYLAND."
    log "nesting in host compositor $HOST_WAYLAND"
    set -- --platform-display-libs=mir:wayland \
           --wayland-host="$HOST_WAYLAND" \
           --wayland-surface-title="Ubuntu Handheld (nested)" \
           --wayland-surface-app-id="ubuntu-handheld-shell" \
           "$@"
    ;;
x11)
    [ -n "${DISPLAY:-}" ] || die "PLATFORM=x11 needs a DISPLAY."
    set -- --platform-display-libs=mir:x11 \
           --x11-output="$RESOLUTION" \
           --x11-window-title="Ubuntu Handheld (nested)" \
           "$@"
    ;;
virtual)
    log "no DISPLAY: running headless. Capture with $BUILD_DIR/tools/hh-shot out.png"
    set -- --platform-display-libs=mir:virtual \
           --virtual-output="$RESOLUTION" \
           "$@"
    ;;
*)
    die "unknown PLATFORM '$PLATFORM' (expected x11 or virtual)"
    ;;
esac

log "starting compositor at $RESOLUTION on the $PLATFORM platform (shell: $SHELL_BIN)"
log "Super = launcher, Alt+Tab = switcher, Ctrl+Alt+Backspace = quit"

exec "$COMPOSITOR" \
    --cursor=auto \
    --idle-timeout=0 \
    "$@"
