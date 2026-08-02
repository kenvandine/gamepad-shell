#!/bin/sh
#
# Ubuntu Handheld Shell - meson helper: build one Cargo binary and copy it
# to the path meson's custom_target() expects at @OUTPUT@.
#
# Used by tests/dbus/meson.build and tests/visual/meson.build to build
# Rust test probes/harnesses alongside the C test suite without meson
# needing to understand Cargo's own dependency graph - cargo already
# knows whether a rebuild is needed, this script just always asks it and
# copies the (possibly unchanged) result into place.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -eu

manifest_path=$1
target_dir=$2
bin_name=$3
output_path=$4

cargo build --quiet --bin "$bin_name" --manifest-path "$manifest_path" --target-dir "$target_dir"
cp "$target_dir/debug/$bin_name" "$output_path"
