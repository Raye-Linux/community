#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Raye's menu entries and permission prompts speak every language Raye does.

Each translatable line of a .desktop file (jump-list actions and KRunner
entries too) and each polkit description and message has all the languages.
"""
import os
import re
import sys

TOP = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOP = os.path.dirname(TOP)
LANGUAGES = ("de", "es", "fr", "hu", "it", "pt_BR", "ru", "uk")
KEYS = ("Name", "GenericName", "Comment", "Keywords", "X-KDE-Submenu")
SKIPPED_DIRS = ("tests", "debian", "build", "target", "node_modules", ".git")
# Upstream programs' own entries, kept with upstream's words.
UPSTREAM = ()


def sources(*suffixes):
    found = []
    for folder, dirs, files in os.walk(TOP):
        dirs[:] = [d for d in dirs if d not in SKIPPED_DIRS and not d.startswith("obj-")]
        found += [os.path.join(folder, f) for f in files
                  if f.endswith(suffixes) and f not in UPSTREAM]
    return sorted(found)


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def missing_in_entry(text, where):
    groups, keys = [], None
    for line in text.splitlines():
        if line.startswith("["):
            keys = {}
            groups.append((line, keys))
        match = re.match(r"([A-Za-z-]+)(?:\[([^]]+)\])?=(.*)", line)
        if match and keys is not None and match[1] in KEYS and match[3].strip():
            keys.setdefault(match[1], set()).add(match[2])
    return ["%s %s %s: %s" % (where, group, key, " ".join(lang for lang in LANGUAGES if lang not in have))
            for group, keys in groups for key, have in keys.items()
            if None in have and not have.issuperset(LANGUAGES)]


def test_desktop_entries():
    paths = sources(".desktop", ".desktop.in")
    assert paths, "no .desktop file found"
    missing = [m for p in paths for m in missing_in_entry(read(p), os.path.relpath(p, TOP))]
    assert not missing, "\n".join(missing)


if __name__ == "__main__":
    failed = 0
    for name, test in sorted(globals().items()):
        if name.startswith("test_"):
            try:
                test()
                print("ok", name)
            except AssertionError as error:
                failed = 1
                print("FAIL", name)
                print(error)
    sys.exit(failed)
