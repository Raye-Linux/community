"""Apply the Raye deployment overlay to the verified Cinny release."""

import json
from pathlib import Path
import re
import sys

dist = Path(sys.argv[1])
config = dist / "config.json"
config.write_text(json.dumps({
    "defaultHomeserver": 0,
    "homeserverList": ["rayelinux.com"],
    "allowCustomHomeservers": False,
    "featuredCommunities": {
        "openAsDefault": False,
        "spaces": ["#raye-linux:rayelinux.com"],
        "rooms": [],
        "servers": ["rayelinux.com"],
    },
    "hashRouter": {"enabled": True, "basename": "/"},
}, indent=2) + "\n")

index = dist / "index.html"
html = re.sub(r'(<title>|content=")Cinny(?=</title>|")', r'\1Raye Community', index.read_text())
html = re.sub(r'Yet another matrix client\.?', 'The official community for Raye Linux.', html, flags=re.I)
html = re.sub(r'https://cinny\.in(?:/assets/favicon-48x48\.png)?', 'https://community.rayelinux.com/cinny/raye-logo.png', html)
html = re.sub(r'<link\b[^>]*\brel="(?:shortcut icon|apple-touch-icon)"[^>]*>', '', html)
html = html.replace("</head>", """<link rel="icon" href="/cinny/raye-logo.png">
    <script src="/cinny/matrix-entry.js"></script>
    </head>""")
index.write_text(html)

manifest = dist / "manifest.json"
if manifest.exists():
    settings = json.loads(manifest.read_text())
    settings.update(name="Raye Community", short_name="Raye Community",
                    description="The official community for Raye Linux.",
                    start_url="/cinny/", scope="/cinny/",
                    theme_color="#121116", background_color="#121116",
                    icons=[{"src": "/cinny/raye-logo.png", "sizes": "any", "type": "image/png"}])
    manifest.write_text(json.dumps(settings, indent=2) + "\n")

# These colors are from Cinny's v4.12.8 dark theme and Raye's web/app.css.
palette = {
    "#1a1a1a": "#121116", "#262626": "#17161b", "#333333": "#1b1a20",
    "#404040": "#222128", "#f2f2f2": "#f2f1f5", "#bdb6ec": "#b28cff",
    "#b2aae9": "#8d55ff", "#ada3e8": "#7b3cff", "#413c65": "#35245c",
}
for asset in (dist / "assets").glob("*.css"):
    css = asset.read_text()
    css = re.sub(r"#[0-9a-fA-F]{6}(?![\da-fA-F])",
                 lambda match: palette.get(match[0].lower(), match[0]), css)
    asset.write_text(css)

# Strip sourcemaps so upstream filenames and dependencies are not exposed in DevTools.
for smap in dist.rglob("*.map"):
    smap.unlink()
