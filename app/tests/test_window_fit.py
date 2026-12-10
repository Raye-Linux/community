#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Each app window opens at the size its page needs on a 1920x1080 screen,
# and maximized where the screen's work area is too small for it (a
# 1366x768 laptop): never larger than the screen, never cut off.
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
WINDOWS = ["app/raye-community.qml"]
FULL_HD = (1920, 1032)
SHARE = 0.9


def size(text):
    found = dict(re.findall(r"^    (width|height):\s*(\d+)\s*$", text, re.M))
    return int(found["width"]), int(found["height"])


def main():
    problems = []
    for name in WINDOWS:
        text = (ROOT / name).read_text(encoding="utf-8")
        width, height = size(text)
        if width > FULL_HD[0] * SHARE or height > FULL_HD[1] * SHARE:
            problems.append(f"{name}: {width}x{height} is larger than a 1920x1080 work area allows")
        rule = re.search(r"width > Screen\.desktopAvailableWidth \* 0\.9 \|\| height > Screen\.desktopAvailableHeight \* 0\.9\)+\s*\n?\s*showMaximized\(\)", text)
        if not rule:
            problems.append(f"{name}: does not open maximized on a screen too small for {width}x{height}")
    for line in problems:
        print(line)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
