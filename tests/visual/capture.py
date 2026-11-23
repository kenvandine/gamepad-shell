#!/usr/bin/env python3
"""Gamepad Shell - visual regression: capture screenshots.

Starts the real compositor nested (via tools/run-nested.sh, PLATFORM=x11)
and captures each view with tools/gp-shot:

  - "home" / "switcher": the real shell binary, auto-launched by the
    compositor the same way it is for real use. Switcher is reached via
    GAMEPAD_TEST_COMMAND=switcher-next, a test-only hook in
    compositor/main.cpp that sends one IPC command to the shell shortly
    after it connects (see that file's comment) - added because
    synthetic input via XTest proved unreliable nesting X11 inside this
    sandbox's own host display, so this sidesteps input injection
    entirely rather than depend on it.
  - Each Settings page / the OSK: the compositor started with
    GAMEPAD_NO_SHELL=1 (skips auto-launching the real shell) and
    tests/visual/gp-visual-harness run as the sole client instead, built
    with --page=NAME.

gp::WindowManager forces every client window fullscreen, so whichever
client is on screen fills the captured frame exactly - no window-specific
cropping needed.

Usage:
    python3 tests/visual/capture.py <path-to-gp-visual-harness> [--update-baselines] [name ...]

Requires a real X11 $DISPLAY (nests into it) and python3-xlib, used here
only to detect the nested window's readiness, not for input.

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import atexit
import os
import shutil
import subprocess
import sys
import tempfile
import time

from Xlib import display as xdisplay

SOURCE_DIR = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
BUILD_DIR = os.environ.get("BUILD_DIR", os.path.join(SOURCE_DIR, "build"))

# Baselines are English: pin the language so a translated host locale
# can't change them.
os.environ["LANGUAGE"] = "en_US"
os.environ["LANG"] = "C.UTF-8"
for var in [v for v in os.environ if v.startswith("LC_")]:
    del os.environ[var]
# ...and give the shell a fresh settings store, so the developer's own
# saved settings (a Settings > Language choice in particular, which the
# shell applies over the environment above and also sends to gamepadd as
# the system locale) can't leak into the captures.
STATE_DIR = tempfile.mkdtemp(prefix="gp-visual-state-")
atexit.register(shutil.rmtree, STATE_DIR, ignore_errors=True)
os.environ["XDG_STATE_HOME"] = STATE_DIR
# The shell seeds a fresh store from the default (dconf) backend; keep
# that empty too.
os.environ["GSETTINGS_BACKEND"] = "memory"
RUN_NESTED = os.path.join(SOURCE_DIR, "tools", "run-nested.sh")
GP_SHOT = os.path.join(BUILD_DIR, "tools", "gp-shot")

ACTUAL_DIR = os.path.join(os.path.dirname(__file__), "actual")
BASELINES_DIR = os.path.join(os.path.dirname(__file__), "baselines")

NESTED_WINDOW_TITLE = "Gamepad (nested)"

# name -> ("shell", ipc-command-or-None, needs_running_app) | ("harness", page, False)
VIEWS = {
    "home": ("shell", None, False),
    # step_switcher()/on_ipc_command's "switcher-next" is a no-op with
    # nothing running - there is no "empty switcher" state to capture.
    # gp-visual-harness itself (in --page=about mode) is launched first as
    # a stand-in "running app" so the switcher has one real toplevel to
    # show, the same way it would with any actual app. The test-command
    # delay is set generously past that launch (see capture_view()).
    "switcher": ("shell", "switcher-next", True),
    "settings-about": ("harness", "about", False),
    "settings-network": ("harness", "network", False),
    "settings-display": ("harness", "display", False),
    "settings-bluetooth": ("harness", "bluetooth", False),
    "settings-time": ("harness", "time", False),
    "settings-performance": ("harness", "performance", False),
    "osk": ("harness", "osk", False),
}


def log(msg):
    print(f"==> {msg}", file=sys.stderr)


def wait_for_window(disp, title, timeout=10.0):
    root = disp.screen().root
    deadline = time.monotonic() + timeout

    while time.monotonic() < deadline:

        def search(win):
            try:
                name = win.get_wm_name()
            except Exception:
                name = None
            if name == title:
                return win
            try:
                children = win.query_tree().children
            except Exception:
                return None
            for child in children:
                found = search(child)
                if found is not None:
                    return found
            return None

        if search(root) is not None:
            return
        time.sleep(0.1)

    raise TimeoutError(f"no window titled {title!r} appeared within {timeout}s")


def start_compositor(env_overrides, wayland_display):
    env = dict(os.environ)
    env.update(env_overrides)
    env["PLATFORM"] = "x11"
    env["NESTED_WAYLAND_DISPLAY"] = wayland_display
    return subprocess.Popen(
        [RUN_NESTED], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )


def stop(*procs):
    for proc in procs:
        if proc is None or proc.poll() is not None:
            continue
        proc.terminate()
    for proc in procs:
        if proc is None:
            continue
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def shoot(wayland_display, out_path):
    env = dict(os.environ)
    env["WAYLAND_DISPLAY"] = wayland_display
    subprocess.run([GP_SHOT, out_path], env=env, check=True, cwd=os.path.dirname(out_path))


def capture_view(name, harness_path, disp):
    kind, command, needs_running_app = VIEWS[name]
    wayland_display = f"wayland-visual-{name}"
    out_path = os.path.join(ACTUAL_DIR, f"{name}.png")

    compositor = None
    harness = None
    try:
        if kind == "shell":
            env_overrides = {}
            if needs_running_app:
                # The switcher only exists in multi-app mode; single-app
                # (the default) ignores "switcher-*" commands.
                env_overrides["GAMEPAD_MULTI_APP"] = "true"
            if command is not None:
                env_overrides["GAMEPAD_TEST_COMMAND"] = command
                # Give a stand-in app time to launch and render first (see
                # the "switcher" comment in VIEWS above) before the
                # command fires - otherwise it lands while nothing is
                # running yet and is a no-op.
                env_overrides["GAMEPAD_TEST_COMMAND_DELAY_MS"] = (
                    "5000" if needs_running_app else "2000"
                )
            log(f"{name}: starting compositor + real shell (nested)")
            compositor = start_compositor(env_overrides, wayland_display)
        else:
            log(f"{name}: starting compositor with no auto-launched shell")
            compositor = start_compositor({"GAMEPAD_NO_SHELL": "1"}, wayland_display)

        wait_for_window(disp, NESTED_WINDOW_TITLE)
        time.sleep(1.5)  # let the first frame(s) settle: fonts, icons, CSS

        if kind == "harness":
            log(f"{name}: launching harness --page={command}")
            env = dict(os.environ)
            env["WAYLAND_DISPLAY"] = wayland_display
            harness = subprocess.Popen([harness_path, f"--page={command}"], env=env)
            time.sleep(1.5)
        else:
            if needs_running_app:
                log(f"{name}: launching a stand-in running app")
                env = dict(os.environ)
                env["WAYLAND_DISPLAY"] = wayland_display
                harness = subprocess.Popen([harness_path, "--page=about"], env=env)
                time.sleep(1.5)
            if command is not None:
                log(f"{name}: waiting for the compositor's own delayed '{command}'")
                # GAMEPAD_TEST_COMMAND_DELAY_MS above; pad a little
                # for IPC + shell redraw on top of it.
                delay_s = int(env_overrides["GAMEPAD_TEST_COMMAND_DELAY_MS"]) / 1000
                time.sleep(delay_s + 1.0 - 1.5)  # 1.5s of it already elapsed above

        log(f"{name}: capturing")
        shoot(wayland_display, out_path)
    finally:
        stop(harness, compositor)

    return out_path


def main():
    if len(sys.argv) < 2:
        print(f"usage: {sys.argv[0]} <path-to-gp-visual-harness> [--update-baselines] [name ...]",
              file=sys.stderr)
        return 2

    harness_path = sys.argv[1]
    rest = sys.argv[2:]
    update_baselines = "--update-baselines" in rest
    names = [a for a in rest if not a.startswith("--")] or list(VIEWS)

    os.makedirs(ACTUAL_DIR, exist_ok=True)
    if update_baselines:
        os.makedirs(BASELINES_DIR, exist_ok=True)

    disp = xdisplay.Display()

    for name in names:
        if name not in VIEWS:
            print(f"unknown view {name!r}; known: {', '.join(VIEWS)}", file=sys.stderr)
            return 2
        out_path = capture_view(name, harness_path, disp)
        if update_baselines:
            shutil.copyfile(out_path, os.path.join(BASELINES_DIR, f"{name}.png"))
            log(f"{name}: baseline updated")

    return 0


if __name__ == "__main__":
    sys.exit(main())
