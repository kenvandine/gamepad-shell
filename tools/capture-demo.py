#!/usr/bin/env python3
"""Gamepad Shell - capture themed Home/Settings screenshots with a fixed demo library.

Runs the built shell binary (GDK_BACKEND=x11, so no compositor is needed) with
a throwaway XDG config/data tree whose curated list holds only the demo
games below, then screenshots its windows with ImageMagick's `import`.
The shell is laid out at 1920x1200 (16:10, Legion Go S) via GAMEPAD_OUTPUT_SIZE; a fake
control socket opens the Settings pages. Nothing is written outside a temp directory and --out.

Usage: tools/capture-demo.py [--theme NAME ...] [--out DIR]
       (needs `cargo build -p gamepad-shell` first, plus `import`/xwininfo)

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import argparse
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# Real installed apps (desktop-file IDs); the script refuses to run if any
# is missing so a screenshot never silently shows a partial library.
APPS = [
    "steam_steam",
    "epic-games-launcher_epic-games-launcher",
    "verdigris-protocol_verdigris-protocol",
    "graveyard-hollow_graveyard-hollow",
    "block-party-skyway_block-party-skyway",
    "foam-frenzy_foam-frenzy",
]

# Legion Go S panel.
WIDTH, HEIGHT = 1920, 1200

DESKTOP_DIRS = [
    "/usr/share/applications",
    "/var/lib/snapd/desktop/applications",
    os.path.expanduser("~/.local/share/applications"),
]


def missing_apps():
    return [a for a in APPS if not any(os.path.exists(os.path.join(d, a + ".desktop")) for d in DESKTOP_DIRS)]


def build_tree(tmp):
    cfg_dir = os.path.join(tmp, "config", "gamepad-shell")
    os.makedirs(cfg_dir)
    with open(os.path.join(cfg_dir, "apps.list"), "w") as f:
        f.write("\n".join(APPS) + "\n")


class FakeCompositor:
    """Stands in for the compositor's control socket so the shell can be
    told to open Settings pages (see main.rs's handle_ipc_command())."""

    def __init__(self, path):
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(path)
        self.server.listen(1)
        self.conn = None

    def send(self, command):
        if self.conn is None:
            self.server.settimeout(30)
            self.conn, _ = self.server.accept()
        self.conn.sendall((command + "\n").encode())


def overlay_window():
    tree = subprocess.run(["xwininfo", "-root", "-tree"], capture_output=True, text=True).stdout
    for line in tree.splitlines():
        if f"{WIDTH}x{HEIGHT}+" in line and '("gamepad-shell" "gamepad-shell")' in line:
            return line.split()[0]
    return None


# (file suffix, command sent before the shot or None)
SHOTS = [
    ("home", None),
    ("settings-about", "settings-page about"),
    ("settings-keyboard", "settings-page keyboard osk"),
]


def capture(theme, tmp, out):
    binary = os.path.join(ROOT, "target", "debug", "gamepad-shell")
    sock_path = os.path.join(tmp, f"control-{theme}.sock")
    compositor = FakeCompositor(sock_path)
    env = dict(
        os.environ,
        GAMEPAD_THEME=theme,
        GAMEPAD_SOCKET=sock_path,
        # Lays the shell out at the panel size instead of this desktop's.
        GAMEPAD_OUTPUT_SIZE=f"{WIDTH}x{HEIGHT}",
        GDK_BACKEND="x11",
        GDK_SCALE="1",
        XDG_CONFIG_HOME=os.path.join(tmp, "config"),
        XDG_STATE_HOME=os.path.join(tmp, "state"),
        XDG_CONFIG_DIRS=os.path.join(tmp, "empty"),
    )
    proc = subprocess.Popen([binary], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        compositor.send("home-show")
        time.sleep(10)
        for name, command in SHOTS:
            if command:
                compositor.send(command)
                time.sleep(3)
            win = overlay_window()
            if win is None:
                sys.exit(f"{theme}: no {WIDTH}x{HEIGHT} shell window found")
            subprocess.run(["import", "-window", win, os.path.join(out, f"{theme}-{name}.png")], check=True)
    finally:
        proc.terminate()
        proc.wait(timeout=10)
        compositor.server.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--theme", action="append", default=None)
    ap.add_argument("--out", default=os.path.join(ROOT, "screenshots-tmp"))
    args = ap.parse_args()
    missing = missing_apps()
    if missing:
        sys.exit("not installed: " + ", ".join(missing))
    os.makedirs(args.out, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix="gp-demo-")
    try:
        build_tree(tmp)
        for theme in args.theme or ["ubuntu", "dell"]:
            capture(theme, tmp, args.out)
            print(f"{theme}: captured into {args.out}")
            time.sleep(2)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
