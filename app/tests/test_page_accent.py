#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# The page's violet can be replaced by the accent of the desktop, and is the
# same violet where nothing replaces it. Role colours are left alone.
import pathlib
import re
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]


def main():
    with tempfile.TemporaryDirectory() as folder:
        dist = pathlib.Path(folder)
        (dist / "assets").mkdir()
        (dist / "index.html").write_text("<head><title>Cinny</title></head>")
        (dist / "manifest.json").write_text("{}")
        (dist / "assets" / "a.css").write_text(".d{--x:#ADA3E8;--y:#bdb6ec;--z:#1a1a1a;--w:#ada3e8b3;color:#123456;--l:#575086}")
        (dist / "own.js").write_text("s='a{background:#7b3cff;color: #8d55ff}';r={color:'#7b3cff'}")
        subprocess.run([sys.executable, "-I", ROOT / "deploy/brand-cinny.py", dist], check=True)
        css = (dist / "assets" / "a.css").read_text()
        code = (dist / "own.js").read_text()
    assert css == (".d{--x:var(--raye-accent,#7b3cff);--y:var(--raye-accent-text,#b28cff);"
                   "--z:#121116;--w:#ada3e8b3;color:#123456;"
                   "--l:color-mix(in srgb,var(--raye-accent-soft,#35245c),#fff 22%)}"), css
    assert code == ("s='a{background:var(--raye-accent,#7b3cff);color: var(--raye-accent-light,#8d55ff)}';"
                    "r={color:'#7b3cff'}"), code
    names = set(re.findall(r'"(--raye-[a-z-]+)"', (ROOT / "app/look.js").read_text()))
    shades = set(re.findall(r'"(--raye-[a-z-]+)"', (ROOT / "deploy/brand-cinny.py").read_text()))
    assert names == shades | {"--raye-accent-on"}, names
    # white is not readable on a light accent: the text on it follows too
    for script in (ROOT / "deploy/matrix-web").glob("*.js"):
        for rule in re.findall(r"\{[^{}]*background: \"?(?:var\(--raye-accent|#7b3cff)[^{}]*\}", script.read_text()):
            assert not re.search(r"[^-]color: \"?#fff", rule), (script.name, rule)


if __name__ == "__main__":
    main()
