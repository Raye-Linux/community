#!/usr/bin/env python3
"""Watch the official Raye Linux YouTube RSS feed and auto-post new videos to #videos."""
from __future__ import annotations

import json
import logging
import os
from pathlib import Path
import time
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET

logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s matrix-videos: %(message)s")
LOG = logging.getLogger("matrix-videos")

CHANNEL_ID = os.environ.get("RAYE_YOUTUBE_CHANNEL_ID", "UCRhAhrvQ6_uqSi2etAoO6zQ")
FEED_URL = f"https://www.youtube.com/feeds/videos.xml?channel_id={CHANNEL_ID}"
HOMESERVER = os.environ.get("RAYE_MATRIX_HOMESERVER", "http://127.0.0.1:8008").rstrip("/")
DOMAIN = os.environ.get("RAYE_MATRIX_DOMAIN", "rayelinux.com")
STATE_DIR = Path(os.environ.get("STATE_DIRECTORY", "/var/lib/raye-matrix-videos"))
INITIAL_POST_LIMIT = int(os.environ.get("RAYE_VIDEOS_INITIAL_LIMIT", "3"))

ATOM_NS = {"atom": "http://www.w3.org/2005/Atom", "yt": "http://www.youtube.com/xml/schemas/2015"}


def read_token() -> str:
    if tok := os.environ.get("RAYE_MATRIX_BOT_TOKEN", "").strip():
        return tok
    cred_dir = os.environ.get("CREDENTIALS_DIRECTORY")
    if cred_dir:
        p = Path(cred_dir) / "matrix-staff-token"
        if p.is_file():
            return p.read_text(encoding="utf-8").strip()
    raise RuntimeError("Missing RAYE_MATRIX_BOT_TOKEN or matrix-staff-token credential")


def fetch_videos() -> list[dict[str, str]]:
    req = urllib.request.Request(FEED_URL, headers={"User-Agent": "RayeCommunityVideosBot/1.0"})
    with urllib.request.urlopen(req, timeout=20) as resp:
        xml_bytes = resp.read()
    root = ET.fromstring(xml_bytes)
    videos = []
    for entry in root.findall("atom:entry", ATOM_NS):
        vid = entry.findtext("yt:videoId", default="", namespaces=ATOM_NS).strip()
        title = entry.findtext("atom:title", default="", namespaces=ATOM_NS).strip()
        published = entry.findtext("atom:published", default="", namespaces=ATOM_NS).strip()
        if vid and title:
            videos.append({
                "id": vid,
                "title": title,
                "url": f"https://www.youtube.com/watch?v={vid}",
                "published": published,
            })
    return videos


def matrix_call(path: str, token: str, method: str = "GET", body=None):
    data = json.dumps(body).encode("utf-8") if body is not None else None
    req = urllib.request.Request(
        f"{HOMESERVER}/_matrix/client/v3{path}",
        data=data,
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
        method=method,
    )
    with urllib.request.urlopen(req, timeout=20) as resp:
        raw = resp.read()
        return json.loads(raw) if raw else {}


def main() -> None:
    token = read_token()
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    state_file = STATE_DIR / "seen.json"
    first_run = not state_file.is_file()
    seen: list[str] = json.loads(state_file.read_text(encoding="utf-8")) if not first_run else []
    seen_set = set(seen)

    videos = fetch_videos()
    if not videos:
        LOG.info("No videos found in RSS feed for %s", CHANNEL_ID)
        return

    alias = urllib.parse.quote(f"#videos:{DOMAIN}", safe="")
    room_id = matrix_call(f"/directory/room/{alias}", token)["room_id"]

    # On first run, post up to INITIAL_POST_LIMIT most recent videos (oldest first), and mark the rest seen
    if first_run:
        to_post = list(reversed(videos[:INITIAL_POST_LIMIT]))
        for v in videos[INITIAL_POST_LIMIT:]:
            seen_set.add(v["id"])
            seen.append(v["id"])
    else:
        to_post = [v for v in reversed(videos) if v["id"] not in seen_set]

    posted = 0
    for v in to_post:
        body = f"🎬 **New Raye Linux Video: {v['title']}**\n\n{v['url']}"
        txn = f"yt-{v['id']}-{int(time.time())}"
        matrix_call(
            f"/rooms/{urllib.parse.quote(room_id, safe='')}/send/m.room.message/{txn}",
            token,
            method="PUT",
            body={"msgtype": "m.text", "body": body},
        )
        seen_set.add(v["id"])
        seen.append(v["id"])
        posted += 1
        LOG.info("Posted video to #videos: %s (%s)", v["title"], v["id"])

    state_file.write_text(json.dumps(seen[-200:], indent=2), encoding="utf-8")
    LOG.info("Sync complete: posted=%d, total_seen=%d", posted, len(seen))


if __name__ == "__main__":
    main()
