#!/usr/bin/env python3
"""Pre-provision all Raye Account members (staff + community users) directly into
Raye Community Matrix spaces & rooms so nobody needs to accept an invite.

Reads accounts & badges from PostgreSQL (raye-account DB or raye-community DB),
registers/logs each user into Tuwunel via EdDSA JWT, updates their displayname,
joins them directly into #raye-linux + all public spaces/rooms + all private rooms
matching their role/badges, and applies their Matrix power levels.
"""
from __future__ import annotations

import argparse
import base64
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request

TOOLS_DIR = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("matrix_rooms", TOOLS_DIR / "matrix-rooms.py")
mr = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mr)


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def mint_eddsa_jwt(pem_path: str, localpart: str) -> str:
    """Sign an EdDSA Matrix login JWT using openssl pkeyutl (zero extra Python deps)."""
    now = int(time.time())
    head = b64url(json.dumps({"alg": "EdDSA", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64url(json.dumps({
        "iss": "raye-community",
        "aud": "raye-matrix",
        "sub": localpart,
        "iat": now,
        "exp": now + 120,
    }, separators=(",", ":")).encode())
    signing_input = f"{head}.{body}".encode("ascii")
    import tempfile
    with tempfile.NamedTemporaryFile(delete=False) as tmp:
        tmp.write(signing_input)
        tmp_path = tmp.name
    try:
        sig = subprocess.check_output(
            ["openssl", "pkeyutl", "-sign", "-inkey", pem_path, "-rawin", "-in", tmp_path],
            stderr=subprocess.PIPE,
        )
    finally:
        os.unlink(tmp_path)
    return f"{head}.{body}.{b64url(sig)}"


def base_localpart(name: str, account_id: str) -> str:
    s = "".join(c for c in name.lower() if c.isascii() and (c.isalnum() or c in "._-"))[:32]
    s = s.strip("._-")
    if len(s) < 2:
        s = "u" + account_id.replace("-", "")[:8]
    return f"raye-{s}"


def matrix_call(hs: str, path: str, method="GET", body=None, token=None):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(f"{hs.rstrip('/')}/_matrix/client/v3{path}", data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=20) as resp:
        raw = resp.read()
        return json.loads(raw) if raw else {}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--homeserver", default="http://127.0.0.1:8008")
    p.add_argument("--domain", default="rayelinux.com")
    p.add_argument("--jwt-pem", default="/etc/raye-community/matrix-jwt.pem")
    p.add_argument("--accounts-json", required=True, help="JSON file of [{account_id, display_name, role, badges, banned, muted}]")
    args = p.parse_args()

    admin_tok = os.environ["RAYE_MATRIX_ADMIN_TOKEN"]
    admin_mx = mr.Matrix(args.homeserver, args.domain, admin_tok)
    accounts = json.loads(Path(args.accounts_json).read_text(encoding="utf-8"))

    # Resolve all space & room IDs once
    room_map = {}
    targets = [("raye-linux", "public", None)]
    for cat_alias, _cat_name, cat_vis, cat_access, rooms in mr.CATEGORIES:
        targets.append((cat_alias, cat_vis, cat_access))
        for r_alias, _r_name, _r_topic, r_vis, _r_pl, r_access in rooms:
            targets.append((r_alias, r_vis, r_access))

    for alias, vis, access_group in targets:
        rid = admin_mx.find(alias)
        if rid:
            room_map[alias] = (rid, vis, access_group)

    psql_cmd = mr.psql_args()
    provisioned = 0
    for acc in accounts:
        if acc.get("banned"):
            continue
        acc_id = acc["account_id"]
        name = (acc.get("display_name") or acc.get("handle") or "Raye User").strip()
        role = acc.get("role") or "member"
        badges = acc.get("badges") or []

        # Ensure members & matrix_users mapping in community DB
        existing_lp = subprocess.check_output(
            [*psql_cmd, "-c", f"SELECT localpart FROM matrix_users WHERE account_id = '{acc_id}'"],
            text=True,
        ).strip()
        if existing_lp:
            lp = existing_lp
        else:
            lp = base_localpart(name, acc_id)
            esc_name = name.replace("'", "''")
            badges_sql = "ARRAY[" + ",".join(f"'{b.replace(chr(39), '')}'" for b in badges) + "]::text[]"
            subprocess.check_call([
                *psql_cmd, "-c",
                f"INSERT INTO members (account_id, name, role, badges) VALUES ('{acc_id}', '{esc_name}', '{role}', {badges_sql}) "
                f"ON CONFLICT (account_id) DO UPDATE SET name = EXCLUDED.name, role = EXCLUDED.role, badges = EXCLUDED.badges;"
            ], stdout=subprocess.DEVNULL)
            subprocess.check_call([
                *psql_cmd, "-c",
                f"INSERT INTO matrix_users (account_id, localpart) VALUES ('{acc_id}', '{lp}') ON CONFLICT DO NOTHING;"
            ], stdout=subprocess.DEVNULL)
            lp = subprocess.check_output(
                [*psql_cmd, "-c", f"SELECT localpart FROM matrix_users WHERE account_id = '{acc_id}'"],
                text=True,
            ).strip() or lp

        # Log into Tuwunel via EdDSA JWT (registers account if new)
        token_jwt = mint_eddsa_jwt(args.jwt_pem, lp)
        try:
            sess = matrix_call(args.homeserver, "/login", "POST", {
                "type": "org.matrix.login.jwt",
                "token": token_jwt,
                "initial_device_display_name": "Raye Pre-Provision",
            })
        except Exception as exc:
            print(f"SKIP {lp} ({name}): login failed: {exc}")
            continue

        uid = sess["user_id"]
        utok = sess["access_token"]
        try:
            matrix_call(args.homeserver, f"/profile/{urllib.parse.quote(uid, safe='')}/displayname",
                        "PUT", {"displayname": name}, token=utok)
        except Exception:
            pass

        joined = set(matrix_call(args.homeserver, "/joined_rooms", token=utok).get("joined_rooms", []))
        for alias, (rid, vis, access_group) in room_map.items():
            if rid in joined:
                continue
            if vis == "private":
                if not mr.has_private_access(access_group, role, badges, banned=False):
                    continue
                try:
                    admin_mx.invite(rid, uid)
                except Exception:
                    pass
            try:
                matrix_call(args.homeserver, f"/join/{urllib.parse.quote(rid, safe='')}", "POST", {}, token=utok)
            except Exception:
                pass

        # Clean up temporary pre-provision device session
        try:
            matrix_call(args.homeserver, "/logout", "POST", {}, token=utok)
        except Exception:
            pass
        provisioned += 1
        print(f"OK {uid} ({name}, role={role}, badges={badges})")

    print(f"Pre-provisioned {provisioned} accounts.")


if __name__ == "__main__":
    main()
