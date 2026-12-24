"""Apply the Raye deployment overlay to the verified Cinny release."""

import json
from pathlib import Path
import re
import sys
import time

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
    <link rel="apple-touch-icon" href="/cinny/raye-logo.png">
    <link rel="manifest" href="/cinny/manifest.json">
    <meta name="apple-mobile-web-app-capable" content="yes">
    <meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">
    <meta name="apple-mobile-web-app-title" content="Raye Community">
    <meta name="mobile-web-app-capable" content="yes">
    <style>
      html, body, #root {
        height: 100dvh;
        overscroll-behavior-x: none;
        -webkit-tap-highlight-color: transparent;
      }
      @media (max-width: 1124px) {
        [class*="MembersDrawer_MembersDrawer__"] {
          width: 100% !important;
        }
      }
    </style>
    <script src="/cinny/matrix-entry.js"></script>
    </head>""")
index.write_text(html)

manifest = dist / "manifest.json"
if manifest.exists():
    settings = json.loads(manifest.read_text())
    settings.update(name="Raye Community", short_name="Raye Community",
                    description="The official community for Raye Linux.",
                    start_url="/cinny/", scope="/cinny/", display="standalone",
                    theme_color="#121116", background_color="#121116",
                    icons=[
                        {"src": "/cinny/raye-logo.png", "sizes": "192x192", "type": "image/png", "purpose": "any maskable"},
                        {"src": "/cinny/raye-logo.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable"},
                    ])
    manifest.write_text(json.dumps(settings, indent=2) + "\n")

# These colors are from Cinny's v4.12.8 dark theme and Raye's web/app.css.
palette = {
    "#1a1a1a": "#121116", "#262626": "#17161b", "#333333": "#1b1a20",
    "#404040": "#222128", "#f2f2f2": "#f2f1f5", "#bdb6ec": "#b28cff",
    "#b2aae9": "#8d55ff", "#ada3e8": "#7b3cff", "#413c65": "#35245c",
    "#2c2843": "#121116",
}
# the borders and hover shades of the soft accent: the soft one with some white
shades = {"#494370": 10, "#50497b": 14, "#575086": 22}
# The desktop window sets these when the person picked another accent colour
# or desktop look (app/look.js); in a browser the violet stands.
accents = {
    "#b28cff": "--raye-accent-text", "#8d55ff": "--raye-accent-light",
    "#7b3cff": "--raye-accent", "#35245c": "--raye-accent-soft",
}


def follow_accent(color):
    color = color.lower()
    if color in shades:
        return f"color-mix(in srgb,var(--raye-accent-soft,#35245c),#fff {shades[color]}%)"
    return f"var({accents[color]},{color})" if color in accents else color


for asset in (dist / "assets").glob("*.css"):
    css = asset.read_text()
    css = re.sub(r"#[0-9a-fA-F]{6}(?![\da-fA-F])",
                 lambda match: follow_accent(palette.get(match[0].lower(), match[0])), css)
    asset.write_text(css)
# the styles written in Raye's own scripts; a quoted colour is a role's, not the accent
for script in dist.glob("*.js"):
    code = script.read_text()
    script.write_text(re.sub(r"(?<=:)( ?)(#7b3cff|#8d55ff|#b28cff)(?![\da-fA-F])",
                             lambda match: match[1] + follow_accent(match[2]), code, flags=re.I))

# Write build version stamp so open web/PWA/desktop clients can prompt users to reload on updates.
(dist / "version.json").write_text(
    json.dumps({"build": str(int(time.time()))}, indent=2) + "\n"
)

# Strip sourcemaps so upstream filenames and dependencies are not exposed in DevTools.
for smap in dist.rglob("*.map"):
    smap.unlink()
