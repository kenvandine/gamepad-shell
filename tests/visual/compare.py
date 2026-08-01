#!/usr/bin/env python3
"""Ubuntu Handheld Shell - visual regression: compare against baselines.

Diffs tests/visual/actual/<name>.png against tests/visual/baselines/<name>.png
for every baseline present, writes a tests/visual/diff/<name>.png heatmap
for anything over the threshold, and exits non-zero if any view regressed.

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import os
import sys

import numpy as np
from PIL import Image

HERE = os.path.dirname(__file__)
BASELINES_DIR = os.path.join(HERE, "baselines")
ACTUAL_DIR = os.path.join(HERE, "actual")
DIFF_DIR = os.path.join(HERE, "diff")

# Fraction of pixels allowed to differ before a view is considered
# regressed. Forgiving enough to absorb font-hinting/antialiasing noise
# between runs (observed up to ~0.06% on "home", the busiest view), tight
# enough to catch an actual visual change (a text color swap on the
# sparse About page - mostly background, few characters - was ~0.38%).
DEFAULT_THRESHOLD = 0.002

# Per-view masked rectangles (x, y, width, height) excluded from the diff -
# the status bar clock, which legitimately changes every run. Measured
# from the "home"/"switcher" baselines at their captured 1869x1043 size;
# generous on purpose (covers the clock label with room to spare, without
# reaching into the settings-gear/power buttons on one side or the
# network/bluetooth icons on the other, so a real regression there still
# fails). If baselines are ever recaptured at a different size, re-measure.
_CLOCK_MASK = [(1500, 25, 220, 55)]
MASKS = {
    "home": _CLOCK_MASK,
    "switcher": _CLOCK_MASK,
}


def load(path):
    return np.asarray(Image.open(path).convert("RGB"), dtype=np.int16)


def apply_masks(arr, name):
    for (x, y, w, h) in MASKS.get(name, []):
        arr[y : y + h, x : x + w] = 0
    return arr


def compare_one(name):
    baseline_path = os.path.join(BASELINES_DIR, f"{name}.png")
    actual_path = os.path.join(ACTUAL_DIR, f"{name}.png")

    if not os.path.exists(actual_path):
        return False, f"no capture at {actual_path} (run capture.py first)"

    baseline = load(baseline_path)
    actual = load(actual_path)

    if baseline.shape != actual.shape:
        return False, f"size mismatch: baseline {baseline.shape} vs actual {actual.shape}"

    baseline = apply_masks(baseline.copy(), name)
    actual = apply_masks(actual.copy(), name)

    diff = np.abs(baseline - actual).sum(axis=2)  # per-pixel channel-sum difference
    differing = diff > 0
    fraction = float(differing.sum()) / differing.size

    if fraction > DEFAULT_THRESHOLD:
        os.makedirs(DIFF_DIR, exist_ok=True)
        heat = np.zeros_like(baseline, dtype=np.uint8)
        heat[..., 0] = np.clip(diff, 0, 255)  # red channel: brighter = more different
        Image.fromarray(heat, "RGB").save(os.path.join(DIFF_DIR, f"{name}.png"))
        return False, f"{fraction:.4%} of pixels differ (threshold {DEFAULT_THRESHOLD:.4%}); see diff/{name}.png"

    return True, f"{fraction:.4%} of pixels differ"


def main():
    if not os.path.isdir(BASELINES_DIR) or not os.listdir(BASELINES_DIR):
        print(f"no baselines in {BASELINES_DIR} - run capture.py --update-baselines first",
              file=sys.stderr)
        return 2

    names = sorted(f[:-4] for f in os.listdir(BASELINES_DIR) if f.endswith(".png"))
    failed = []

    for name in names:
        ok, message = compare_one(name)
        status = "OK  " if ok else "FAIL"
        print(f"{status} {name}: {message}")
        if not ok:
            failed.append(name)

    if failed:
        print(f"\n{len(failed)}/{len(names)} view(s) regressed: {', '.join(failed)}", file=sys.stderr)
        return 1

    print(f"\nall {len(names)} view(s) match their baseline")
    return 0


if __name__ == "__main__":
    sys.exit(main())
