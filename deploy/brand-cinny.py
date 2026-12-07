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
      html { background: #18171d; }
      html, body, #root {
        height: 100dvh;
        overscroll-behavior-x: none;
        -webkit-tap-highlight-color: transparent;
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
                    theme_color="#18171d", background_color="#18171d",
                    icons=[
                        {"src": "/cinny/raye-logo.png", "sizes": "192x192", "type": "image/png", "purpose": "any maskable"},
                        {"src": "/cinny/raye-logo.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable"},
                    ])
    manifest.write_text(json.dumps(settings, indent=2) + "\n")

# Colors live in the patched theme (src/colors.css.ts, Raye Night).

# Write build version stamp so open web/PWA/desktop clients can prompt users to reload on updates.
(dist / "version.json").write_text(
    json.dumps({"build": str(int(time.time()))}, indent=2) + "\n"
)

# Strip sourcemaps so upstream filenames and dependencies are not exposed in DevTools.
for smap in dist.rglob("*.map"):
    smap.unlink()
