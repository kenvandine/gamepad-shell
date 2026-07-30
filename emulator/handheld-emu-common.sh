#!/bin/bash
#
# Ubuntu Handheld Shell - shared emulator helpers
#
# Sourced by handheld-emu, handheld-emu-build-image and handheld-emu-update.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -euo pipefail

# An 8" 1920x1200, 16:10 panel, matching Legion-Go-S-class handhelds. Pass
# --resolution 1280x800 (or --performance) to handheld-emu for a lighter
# panel that costs the GPU less to composite and encode.
: "${EMU_WIDTH:=1920}"
: "${EMU_HEIGHT:=1200}"

: "${EMU_MEMORY:=4096}"
: "${EMU_CPUS:=4}"
: "${EMU_DISK_SIZE:=32G}"
: "${EMU_SSH_PORT:=2222}"

: "${EMU_RELEASE:=resolute}"
: "${EMU_RELEASE_VERSION:=26.04}"

EMU_STATE_DIR="${EMU_STATE_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/ubuntu-handheld-emu}"
EMU_DISK="$EMU_STATE_DIR/handheld.qcow2"
EMU_SEED="$EMU_STATE_DIR/seed.iso"
EMU_KEY="$EMU_STATE_DIR/id_ed25519"
EMU_BASE_IMAGE="$EMU_STATE_DIR/base-${EMU_RELEASE}-cloudimg-amd64.img"
EMU_LOG="$EMU_STATE_DIR/provision.log"

EMU_GUEST_USER="ubuntu"
EMU_CLOUD_IMAGE_URL="https://cloud-images.ubuntu.com/releases/${EMU_RELEASE}/release/ubuntu-${EMU_RELEASE_VERSION}-server-cloudimg-amd64.img"

QEMU=qemu-system-x86_64

log()  { printf '\033[1;38;5;208m==>\033[0m %s\n' "$*" >&2; }
warn() { printf '\033[1;33m warning:\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[1;31m error:\033[0m %s\n' "$*" >&2; exit 1; }

require_tool() {
    command -v "$1" >/dev/null 2>&1 || die "$1 is required. Install it with: sudo apt install $2"
}

# KVM makes the difference between usable and unusable here, but the scripts
# still work without it (just slowly), which matters in CI containers.
kvm_args() {
    if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
        printf '%s' "-enable-kvm -cpu host"
    else
        warn "/dev/kvm is not usable; the emulator will run under TCG and be very slow"
        printf '%s' "-cpu max"
    fi
}

ssh_args() {
    printf '%s' "-i $EMU_KEY -p $EMU_SSH_PORT \
-o StrictHostKeyChecking=no \
-o UserKnownHostsFile=/dev/null \
-o LogLevel=ERROR \
-o ConnectTimeout=5"
}

emu_ssh() {
    # shellcheck disable=SC2046
    ssh $(ssh_args) "${EMU_GUEST_USER}@localhost" "$@"
}

emu_scp() {
    # shellcheck disable=SC2046
    scp -i "$EMU_KEY" -P "$EMU_SSH_PORT" \
        -o StrictHostKeyChecking=no \
        -o UserKnownHostsFile=/dev/null \
        -o LogLevel=ERROR \
        "$@"
}

vm_is_up() {
    emu_ssh -o BatchMode=yes true >/dev/null 2>&1
}

# Locate the source tree so the scripts can build a fresh .deb. Works both
# from a git checkout and from an installed copy given --source-dir.
find_source_dir() {
    local candidate

    if [ -n "${UHS_SOURCE_DIR:-}" ]; then
        printf '%s' "$UHS_SOURCE_DIR"
        return 0
    fi

    candidate="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." 2>/dev/null && pwd)"
    if [ -f "$candidate/debian/control" ]; then
        printf '%s' "$candidate"
        return 0
    fi

    return 1
}

# Build the binary package and echo the path of the resulting .deb.
build_deb() {
    local source_dir="$1"
    local outdir="$2"
    local pkg_prefix="${3:-ubuntu-handheld-shell}"

    require_tool dpkg-buildpackage dpkg-dev

    log "building ${pkg_prefix}.deb from $source_dir"

    mkdir -p "$outdir"

    ( cd "$source_dir" && dpkg-buildpackage -us -uc -b --build-profiles=nocheck ) >&2

    # dpkg-buildpackage drops artefacts next to the source tree.
    local deb
    deb="$(ls -t "$(dirname "$source_dir")"/${pkg_prefix}_*.deb 2>/dev/null | head -n1 || true)"
    [ -n "$deb" ] || die "building $pkg_prefix did not produce a .deb"

    cp -f "$deb" "$outdir/"
    printf '%s' "$outdir/$(basename "$deb")"
}

# Find a game controller to hand to the guest. Prefers an Xbox pad but takes
# whatever the kernel has flagged as a gamepad.
find_controller_evdev() {
    local node name

    for node in /dev/input/event*; do
        [ -e "$node" ] || continue
        [ -r "$node" ] || continue

        name="$(udevadm info --query=property --name="$node" 2>/dev/null || true)"

        if printf '%s' "$name" | grep -q '^ID_INPUT_JOYSTICK=1'; then
            printf '%s' "$node"
            return 0
        fi
    done

    return 1
}

controller_name() {
    udevadm info --query=property --name="$1" 2>/dev/null \
        | sed -n 's/^NAME=//p;s/^ID_MODEL=//p' | head -n1 | tr -d '"'
}

mkdir -p "$EMU_STATE_DIR"
