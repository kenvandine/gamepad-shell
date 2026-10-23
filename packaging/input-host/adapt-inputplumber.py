#!/usr/bin/env python3
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build-time adaptation of the pinned host InputPlumber, never run on Core."""
import pathlib
import subprocess
import sys

PIN = "4ed1f50c7801e4f91fd17ce1a7b2b9d8d8b82e69"
PREFIX = "/writable/system-data/gamepad-input/releases/1"


def adapt(source):
    head = subprocess.check_output(
        ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
    ).strip()
    if head != PIN:
        raise RuntimeError(f"InputPlumber must be pinned to {PIN}, found {head}")
    module = source / "src/udev/mod.rs"
    original = subprocess.check_output(
        ["git", "-C", str(source), "show", f"{PIN}:src/udev/mod.rs"], text=True
    )
    if module.read_text() != original:
        raise RuntimeError("refusing to adapt an already modified udev module")
    tail = original[original.index("/// Returns device information"):]
    preamble = """// Host-broker adaptation, built only for gamepad-image ABI 1.
#[cfg(test)]
pub mod device_test;
pub mod device;
use std::{error::Error, path::PathBuf};
use tokio::process::Command;
use udev::Enumerator;
use self::device::Device;
include!("broker.rs");

"""
    module.write_text(preamble + tail)
    (module.parent / "broker.rs").write_text(
        pathlib.Path(__file__).with_name("udev-broker.rs").read_text()
    )
    # Data must resolve in the immutable host artifact, not the gadget's or
    # Core base's /usr. User overrides remain root-owned under /etc.
    for path in (source / "src").rglob("*.rs"):
        text = path.read_text()
        updated = text.replace(
            '"/usr/share/inputplumber', f'"{PREFIX}/usr/share/inputplumber'
        ).replace('"/etc/inputplumber', '"/etc/gamepad-input/inputplumber')
        if updated != text:
            path.write_text(updated)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: adapt-inputplumber.py UPSTREAM_SOURCE")
    adapt(pathlib.Path(sys.argv[1]).resolve())
