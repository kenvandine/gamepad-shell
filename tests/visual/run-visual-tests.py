#!/usr/bin/env python3
"""Ubuntu Handheld Shell - meson entry point for the visual regression suite.

Runs capture.py then compare.py against the harness binary meson built.
See capture.py/compare.py for the actual logic; this just chains them the
way a developer would by hand and forwards the exit code.

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import subprocess
import sys
import os

HERE = os.path.dirname(__file__)


def main():
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} <path-to-hh-visual-harness>", file=sys.stderr)
        return 2

    harness_path = sys.argv[1]

    capture = subprocess.run([sys.executable, os.path.join(HERE, "capture.py"), harness_path])
    if capture.returncode != 0:
        return capture.returncode

    return subprocess.run([sys.executable, os.path.join(HERE, "compare.py")]).returncode


if __name__ == "__main__":
    sys.exit(main())
