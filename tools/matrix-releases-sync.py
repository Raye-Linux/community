#!/usr/bin/env python3
"""Auto-post new Raye Linux package & system updates to Matrix #release-notes.

Watches the signed Raye Linux APT Packages index and posts a clean changelog
summary as @raye-staff whenever one or more packages are added or updated.
"""

from __future__ import annotations

import json
import logging
import os
from pathlib import Path
import urllib.parse
import urllib.request

logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s releases-sync: %(message)s")
LOG = logging.getLogger("releases-sync")

APT_URLS = [
    os.environ.get("RAYE_APT_PACKAGES_URL", "https://dl.rayelinux.com/apt/dists/resolute/main/binary-amd64/Packages"),
    "https://raye-linux.github.io/packages/dists/resolute/main/binary-amd64/Packages",
]
HOMESERVER = os.environ.get("RAYE_MATRIX_HOMESERVER", "http://127.0.0.1:8008").rstrip("/")
DOMAIN = os.environ.get("RAYE_MATRIX_DOMAIN", "rayelinux.com")
ROOM_ALIAS = os.environ.get("RAYE_RELEASES_ROOM", "release-notes")
STATE_DIR = Path(os.environ.get("STATE_DIRECTORY", "/var/lib/raye-matrix-releases"))
STATE_FILE = STATE_DIR / "state.json"


def read_token() -> str:
    cred_dir = os.environ.get("CREDENTIALS_DIRECTORY")
    if cred_dir:
        p = Path(cred_dir) / "matrix-staff-token"
        if p.is_file():
            return p.read_text(encoding="utf-8").strip()
    tok = os.environ.get("RAYE_MATRIX_BOT_TOKEN", "").strip()
    if tok:
        return tok
    return Path("/etc/raye-community/matrix-staff-token").read_text(encoding="utf-8").strip()


def fetch_packages() -> dict[str, str]:
    last_err: Exception | None = None
    raw = ""
    for url in APT_URLS:
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "RayeCommunityReleases/1.0"})
            with urllib.request.urlopen(req, timeout=20) as resp:
                raw = resp.read().decode("utf-8", errors="replace")
            break
        except Exception as exc:
            last_err = exc
    if not raw:
        raise RuntimeError(f"Failed to fetch Raye APT Packages index: {last_err}")

    pkgs: dict[str, str] = {}
    for stanza in raw.strip().split("\n\n"):
        name = ""
        ver = ""
        for line in stanza.splitlines():
            if line.startswith("Package:"):
                name = line.split(":", 1)[1].strip()
            elif line.startswith("Version:"):
                ver = line.split(":", 1)[1].strip()
        if name and ver:
            # Keep last / newest seen version for each package name
            pkgs[name] = ver
    return pkgs


def matrix_request(method: str, path: str, token: str, payload: dict | None = None) -> dict:
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    headers = {"Authorization": f"Bearer {token}"}
    if data is not None:
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(f"{HOMESERVER}{path}", data=data, method=method, headers=headers)
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))


def resolve_room(token: str) -> str:
    alias = urllib.parse.quote(f"#{ROOM_ALIAS}:{DOMAIN}", safe="")
    data = matrix_request("GET", f"/_matrix/client/v3/directory/room/{alias}", token)
    return data["room_id"]


def post_update(token: str, room_id: str, changes: list[tuple[str, str | None, str]]) -> None:
    lines = ["🚀 **Raye Linux Update Published**", ""]
    for name, old_ver, new_ver in changes[:20]:
        if old_ver:
            lines.append(f"- `{name}`: `{old_ver}` → `{new_ver}`")
        else:
            lines.append(f"- `{name}`: `{new_ver}` *(new)*")
    if len(changes) > 20:
        lines.append(f"- *…and {len(changes) - 20} more packages*")
    lines.append("")
    lines.append("Raye Update will install this automatically, or open **Settings → Updates** to check now.")
    body = "\n".join(lines)

    html_items = []
    for name, old_ver, new_ver in changes[:20]:
        if old_ver:
            html_items.append(f"<li><code>{name}</code>: <code>{old_ver}</code> → <code>{new_ver}</code></li>")
        else:
            html_items.append(f"<li><code>{name}</code>: <code>{new_ver}</code> <em>(new)</em></li>")
    if len(changes) > 20:
        html_items.append(f"<li><em>…and {len(changes) - 20} more packages</em></li>")
    html = (
        "<p>🚀 <strong>Raye Linux Update Published</strong></p>"
        f"<ul>{''.join(html_items)}</ul>"
        "<p>Raye Update will install this automatically, or open <strong>Settings → Updates</strong> to check now.</p>"
    )

    txn = f"rel-{int(os.times().elapsed * 1000)}-{len(changes)}"
    matrix_request(
        "PUT",
        f"/_matrix/client/v3/rooms/{urllib.parse.quote(room_id, safe='')}/send/m.room.message/{txn}",
        token,
        {
            "msgtype": "m.notice",
            "body": body,
            "format": "org.matrix.custom.html",
            "formatted_body": html,
        },
    )


def main() -> None:
    current = fetch_packages()
    STATE_DIR.mkdir(parents=True, exist_ok=True)

    if not STATE_FILE.is_file():
        STATE_FILE.write_text(json.dumps({"packages": current}, indent=2, sort_keys=True) + "\n")
        LOG.info("Seeded initial state with %d packages (no notification sent).", len(current))
        return

    prev = json.loads(STATE_FILE.read_text(encoding="utf-8")).get("packages", {})
    changes: list[tuple[str, str | None, str]] = []
    for name in sorted(current):
        new_ver = current[name]
        old_ver = prev.get(name)
        if old_ver != new_ver:
            changes.append((name, old_ver, new_ver))

    if not changes:
        LOG.info("No package updates detected (%d packages checked).", len(current))
        return

    token = read_token()
    room_id = resolve_room(token)
    post_update(token, room_id, changes)
    STATE_FILE.write_text(json.dumps({"packages": current}, indent=2, sort_keys=True) + "\n")
    LOG.info("Posted %d package updates to #%s:%s.", len(changes), ROOM_ALIAS, DOMAIN)


if __name__ == "__main__":
    main()
