#!/usr/bin/env python3
"""Real multi-client bench: disposable PostgreSQL database, Tuwunel from the
deb, raye-community, provisioned rooms, signed-in members, a same-origin proxy,
for the Raye client browser tests.

  RAYE_COMMUNITY_TEST_DB=... python3 tools/e2e/harness.py BINARY TUWUNEL.deb DIST OUT_DIR
"""

import base64
import contextlib
import http.cookiejar
import json
import os
from pathlib import Path
import runpy
import signal
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
import uuid

TOOLS = Path(__file__).resolve().parent.parent
bench = runpy.run_path(str(TOOLS / "test-matrix-login.py"))
COMMUNITY_PORT = int(os.environ.get("E2E_COMMUNITY_PORT", "18790"))
MATRIX_PORT = int(os.environ.get("E2E_MATRIX_PORT", "18008"))
PROXY_PORT = int(os.environ.get("E2E_PROXY_PORT", "18080"))
ORIGIN = f"http://127.0.0.1:{PROXY_PORT}"
DOMAIN = "matrix.test"


def call(opener, method, url, data=None, headers=None):
    body = None if data is None else json.dumps(data).encode()
    req = urllib.request.Request(url, body, {"Content-Type": "application/json", **(headers or {})}, method=method)
    try:
        with opener.open(req, timeout=30) as r:
            raw = r.read()
            return r.status, json.loads(raw) if raw else {}
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"{}")


def ticket(key, scratch, state, account, name, role):
    now = int(time.time())
    claims = dict(aud="raye-community", sub=account, name=name, iat=now, exp=now + 120,
                  nonce=uuid.uuid4().hex, state=state, role=role, badges=[])
    body = bench["b64"](json.dumps(claims).encode())
    return f"rc1.{body}.{bench['sign'](key, scratch, 'raye-community-ticket-v1.' + body)}"


def member(ticket_key, scratch, name, role="member", n=0, account_id=None):
    """A Community session plus a Matrix session joined to the welcome rooms."""
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(jar))
    # Each bench member signs in from its own address, as real people do (per-address limit).
    op.addheaders = [("X-Real-IP", f"10.9.{n // 250}.{n % 250 + 1}")]
    base = f"http://127.0.0.1:{COMMUNITY_PORT}"
    s, st = call(op, "POST", base + "/api/auth/state", {})
    assert s == 200, st
    s, r = call(op, "POST", base + "/api/auth/ticket", {"ticket": ticket(ticket_key, scratch, st["state"], account_id or str(uuid.uuid4()), name, role)})
    assert s == 200, r
    _, me = call(op, "GET", base + "/api/me")
    s, grant = call(op, "POST", base + "/api/matrix/token", {}, {"x-raye-csrf": me["csrf"]})
    assert s == 200, grant
    mx = f"http://127.0.0.1:{MATRIX_PORT}/_matrix/client/v3"
    s, login = call(op, "POST", mx + "/login", {"type": "org.matrix.login.jwt", "token": grant["token"]})
    assert s == 200, login
    auth = {"Authorization": "Bearer " + login["access_token"]}
    for alias in [*grant["rooms"], *grant["subspaces"]]:
        call(op, "POST", mx + "/join/" + urllib.parse.quote(f"#{alias}:{DOMAIN}", safe=""), {}, auth)
    cookie = next(c for c in jar if c.name == "raye_community")
    return {"name": name, "account_id": me["id"], "csrf": me["csrf"], "cookie": cookie.value,
            "user_id": login["user_id"], "access_token": login["access_token"], "device_id": login["device_id"]}


def start(stack, cmd, log, env):
    with open(log, "a") as f:
        p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=f, stderr=f, env=env)
    stack.callback(lambda: (p.terminate(), p.wait(timeout=10)))
    return p


def main():
    args = sys.argv[1:]
    if len(args) != 4:
        sys.exit("Usage: harness.py BINARY TUWUNEL.deb DIST OUT_DIR")
    binary, deb, dist, out = (Path(a).resolve() for a in args)
    out.mkdir(parents=True, exist_ok=True)
    users_wanted = int(os.environ.get("E2E_USERS", "21"))
    client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with bench["throwaway_database"](os.environ["RAYE_COMMUNITY_TEST_DB"]) as database, \
            tempfile.TemporaryDirectory(prefix="raye-e2e-") as d, contextlib.ExitStack() as stack:
        work = Path(d)
        subprocess.run(["dpkg-deb", "-x", deb, work], check=True)
        mkey, tkey = work / "matrix.pem", work / "ticket.pem"
        seed, public = bench["keypair"](mkey)
        _, tpub = bench["keypair"](tkey)
        (work / "tuwunel.toml").write_text(bench["matrix_config"](work, public).replace("port = 18008", f"port = {MATRIX_PORT}"))
        menv = {k: v for k, v in os.environ.items() if not k.startswith(("TUWUNEL_", "CONDUIT_"))}
        menv["TUWUNEL_CONFIG"] = str(work / "tuwunel.toml")
        tuw = [work / "usr/sbin/tuwunel"]
        server = start(stack, tuw, out / "tuwunel.log", menv)
        bench["wait_for"](client, f"http://127.0.0.1:{MATRIX_PORT}/_matrix/client/versions", server)
        # Provisioning admin: JWT login creates it, then Tuwunel makes it server admin.
        now = int(time.time())
        head = bench["b64"](json.dumps(dict(alg="EdDSA", typ="JWT")).encode())
        claims = bench["b64"](json.dumps(dict(iss="raye-community", aud="raye-matrix", sub="provisioner", iat=now, exp=now + 120)).encode())
        jwt = f"{head}.{claims}." + bench["sign"](mkey, work / "msg", f"{head}.{claims}")
        status, admin = call(client, "POST", f"http://127.0.0.1:{MATRIX_PORT}/_matrix/client/v3/login", {"type": "org.matrix.login.jwt", "token": jwt})
        if status != 200:
            raise RuntimeError(f"Tuwunel provisioning login failed ({status}): {admin.get('errcode', 'unknown error')}")
        token = admin["access_token"]
        server.terminate()
        server.wait()
        server = start(stack, [*tuw, "--execute", "users make-user-admin provisioner"], out / "tuwunel.log", menv)
        bench["wait_for"](client, f"http://127.0.0.1:{MATRIX_PORT}/_matrix/client/versions", server)
        renv = dict(os.environ, RAYE_MATRIX_ADMIN_TOKEN=token, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        subprocess.run([sys.executable, TOOLS / "matrix-rooms.py", "provision", "--homeserver", f"http://127.0.0.1:{MATRIX_PORT}", "--domain", DOMAIN],
                       env=renv, check=True, capture_output=True)
        owner_id = str(uuid.uuid4())
        cenv = dict(os.environ, RAYE_PLATFORM_OWNER_ID=owner_id, RAYE_COMMUNITY_MATRIX_SEED=seed, RAYE_COMMUNITY_STAFF="",
                    RAYE_COMMUNITY_TICKET_PUBKEY=bench["b64"](base64.b64decode(tpub.splitlines()[1])[-32:]),
                    RAYE_COMMUNITY_DATABASE_URL=database, RAYE_COMMUNITY_LISTEN=f"127.0.0.1:{COMMUNITY_PORT}",
                    RAYE_COMMUNITY_BASE_URL=ORIGIN, RAYE_COMMUNITY_ACCOUNT_URL=ORIGIN,
                    RAYE_COMMUNITY_MATRIX_HOMESERVER=f"http://127.0.0.1:{MATRIX_PORT}", RAYE_COMMUNITY_MATRIX_DOMAIN=DOMAIN,
                    RAYE_MATRIX_ADMIN_TOKEN=token, RAYE_COMMUNITY_STUN_URLS=",", RAYE_COMMUNITY_TRUST_PROXY="1", RUST_LOG="warn")
        community = start(stack, [binary], out / "community.log", cenv)
        bench["wait_for"](client, f"http://127.0.0.1:{COMMUNITY_PORT}/healthz", community)
        start(stack, ["node", Path(__file__).parent / "proxy.mjs", str(PROXY_PORT), str(dist), str(MATRIX_PORT), str(COMMUNITY_PORT)], out / "proxy.log", os.environ)
        time.sleep(0.5)
        users = [member(tkey, work / "msg", "Admin", "staff", account_id=owner_id)]
        users += [member(tkey, work / "msg", f"User{i:02d}", n=i) for i in range(1, users_wanted)]
        rooms = {}
        for alias in ("raye-linux", "voice-general", "voice-gaming", "general"):
            _, r = call(client, "GET", f"http://127.0.0.1:{MATRIX_PORT}/_matrix/client/v3/directory/room/" + urllib.parse.quote(f"#{alias}:{DOMAIN}", safe=""))
            rooms[alias] = r["room_id"]
        # matrix_admin_token: the bench's disposable provisioner (server admin), for storage tests.
        ctx = {"origin": ORIGIN, "community": f"http://127.0.0.1:{COMMUNITY_PORT}", "domain": DOMAIN, "users": users, "rooms": rooms,
               "out": str(out), "matrix": f"http://127.0.0.1:{MATRIX_PORT}", "matrix_admin_token": token}
        with tempfile.NamedTemporaryFile(mode="w", dir=out, delete=False) as context_file:
            json.dump(ctx, context_file, indent=1)
        os.replace(context_file.name, out / "context.json")
        print(f"Bench ready: {out / 'context.json'}", flush=True)
        while True:
            signal.pause()


def stop(_signal, _frame):
    raise SystemExit(0)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    main()
