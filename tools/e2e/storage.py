#!/usr/bin/env python3
"""Storage lifecycle against a real bench (harness.py ... -- hold), started with
RAYE_MEDIA_PURGE_SECONDS=10 RAYE_MEDIA_UNREFERENCED_MINUTES=0 RAYE_MEDIA_RETENTION_MINUTES=0
RAYE_MEDIA_STORAGE_CAP_BYTES=200000:
an unreferenced upload is physically purged from Tuwunel (download 404), a
referenced one survives, and uploads beyond capacity are refused, not evicted.
  python3 tools/e2e/storage.py CONTEXT.json
"""
import json
import sys
import time
import urllib.error
import urllib.request

c = json.load(open(sys.argv[1]))
u = c["users"][1]
results = {}


def http(method, url, body=None, headers=None, raw=False):
    data = body if isinstance(body, bytes) else (json.dumps(body).encode() if body is not None else None)
    h = {"Content-Type": "application/json", **(headers or {})}
    req = urllib.request.Request(url, data=data, method=method, headers=h)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            out = r.read()
            return r.status, (out if raw else json.loads(out or b"{}"))
    except urllib.error.HTTPError as e:
        return e.code, e.read()


api = lambda m, p, b=None: http(m, c["community"] + p, b, {"Cookie": f"raye_community={u['cookie']}", "x-raye-csrf": u["csrf"]})
mx = {"Authorization": "Bearer " + u["access_token"]}


def upload(data):
    s, r = api("POST", "/api/media/reserve", {"bytes": len(data)})
    if s != 200:
        return s, None
    s2, up = http("POST", c["matrix"] + "/_matrix/media/v3/upload?filename=f.bin", data, {**mx, "Content-Type": "application/octet-stream"})
    mxc = up["content_uri"]
    s3, _ = api("POST", f"/api/media/{r['id']}/commit", {"mxc": mxc, "bytes": len(data)})
    return s3, mxc


def downloadable(mxc):
    server, mid = mxc[6:].split("/")
    return http("GET", f"{c['matrix']}/_matrix/client/v1/media/download/{server}/{mid}", headers=mx, raw=True)[0] == 200


s, orphan = upload(b"orphan" * 1000)
s, kept = upload(b"kept" * 1000)
room = c["rooms"]["general"]
s, ev = http("PUT", f"{c['matrix']}/_matrix/client/v3/rooms/{room}/send/m.room.message/t{time.time()}", {"msgtype": "m.file", "body": "f", "url": kept}, mx)
results["ref_added"] = api("POST", "/api/media/refs", {"mxc": kept, "room_id": room, "event_id": ev["event_id"]})[0] == 204
results["both_downloadable_before"] = downloadable(orphan) and downloadable(kept)
deadline = time.time() + 60
while time.time() < deadline and downloadable(orphan):
    time.sleep(2)
results["orphan_physically_purged"] = not downloadable(orphan)
results["referenced_file_kept"] = downloadable(kept)
s, st = api("GET", "/api/me/storage")
results["quota_counts_only_live"] = st.get("used_bytes") == 4000
# Capacity 200 000 bytes: a 250 kB upload is refused while stored files stay.
s, _ = api("POST", "/api/media/reserve", {"bytes": 250_000})
results["full_store_refuses_upload"] = s == 409
results["stored_file_still_served"] = downloadable(kept)
print(json.dumps(results, indent=1))
sys.exit(0 if all(results.values()) else 1)
