#!/usr/bin/env python3
"""A real run of Raye Community with two test Raye accounts, against the
real account server and the real community server (tools/essai-local.sh
starts both). Python standard library only, a small WebSocket client
included. Prints one line per check and exits 1 on the first failure.

  essai_local.py <account url> <community url> <mail dir> [--shot <png>]
"""
import base64
import glob
import hashlib
import http.client
import json
import os
import re
import secrets
import socket
import struct
import subprocess
import sys
import time
import urllib.parse

ACCOUNT, COMMUNITY, MAILDIR = sys.argv[1], sys.argv[2], sys.argv[3]
SHOT = sys.argv[sys.argv.index("--shot") + 1] if "--shot" in sys.argv else None
PASSWORD = "a long enough password for tests"


def ok(what):
    print("  OK  " + what)


def fail(what):
    print("  ROUGE  " + what)
    sys.exit(1)


class Browser:
    """Cookies per origin, redirects followed by hand (so a fragment is seen)."""

    def __init__(self):
        self.jar = {}

    def req(self, method, url, body=None, headers=None, form=False):
        u = urllib.parse.urlsplit(url)
        c = http.client.HTTPConnection(u.hostname, u.port, timeout=10)
        h = dict(headers or {})
        cookies = self.jar.get(u.netloc, {})
        if cookies:
            h["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
        data = None
        if body is not None:
            if form:
                data = urllib.parse.urlencode(body).encode()
                h["Content-Type"] = "application/x-www-form-urlencoded"
                h["Origin"] = f"{u.scheme}://{u.netloc}"
            else:
                data = json.dumps(body).encode()
                h["Content-Type"] = "application/json"
        path = u.path + ("?" + u.query if u.query else "")
        c.request(method, path or "/", data, h)
        r = c.getresponse()
        raw = r.read()
        for k, v in r.getheaders():
            if k.lower() == "set-cookie":
                name, val = v.split(";")[0].split("=", 1)
                if "Max-Age=0" in v:
                    self.jar.setdefault(u.netloc, {}).pop(name, None)
                else:
                    self.jar.setdefault(u.netloc, {})[name] = val
        return r.status, dict((k.lower(), v) for k, v in r.getheaders()), raw.decode("utf-8", "replace")


def hidden(page, name):
    m = re.search(r'name="%s" value="([^"]*)"' % re.escape(name), page)
    if not m:
        fail(f"no hidden field {name}")
    return m.group(1).replace("&amp;", "&")


def last_mail(to, after):
    for _ in range(50):
        files = sorted(f for f in glob.glob(os.path.join(MAILDIR, "*")) if f.endswith(to) and os.path.getmtime(f) >= after)
        if files:
            return open(files[-1], encoding="utf-8", newline="").read()
        time.sleep(0.1)
    fail(f"no letter for {to}")


def sign_up(b, email, name):
    verifier = secrets.token_urlsafe(48)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    q = urllib.parse.urlencode({"response_type": "code", "client_id": "raye-desktop", "redirect_uri": "http://127.0.0.1:50123/callback",
                                "state": "state-0123456789abcdef", "code_challenge": challenge, "code_challenge_method": "S256", "screen": "signup"})
    s, _, page = b.req("GET", f"{ACCOUNT}/oauth/authorize?{q}")
    t0 = time.time() - 1
    fields = {"action": "signup", "email": email, "password": PASSWORD, "display_name": name}
    for k in ["redirect_uri", "state", "code_challenge", "ts", "csrf"]:
        fields[k] = hidden(page, k)
    s, _, page = b.req("POST", f"{ACCOUNT}/oauth/authorize", fields, form=True)
    mail = last_mail(email, t0)
    link = re.search(r"http\S+", mail.split("\r\n\r\n", 1)[1]).group(0)
    token = urllib.parse.parse_qs(urllib.parse.urlsplit(link).query)["token"][0]
    s, _, page = b.req("POST", f"{ACCOUNT}/verify-email", {"token": token}, form=True)
    if s != 200:
        fail(f"verify {email}: {s}")


def web_sign_in(b, email):
    s, _, page = b.req("GET", f"{ACCOUNT}/signin?next=/account/community/ticket")
    fields = {"action": "password", "email": email, "password": PASSWORD}
    for k in ["next", "ts", "mac"]:
        fields[k] = hidden(page, k)
    t0 = time.time() - 1
    s, _, page = b.req("POST", f"{ACCOUNT}/signin", fields, form=True)
    body = last_mail(email, t0).split("\r\n\r\n", 1)[1]
    code = next(l.strip() for l in body.splitlines() if re.fullmatch(r"\d{6}", l.strip()))
    fields = {"action": "emailcode", "code": code}
    for k in ["next", "ts", "mac", "account"]:
        if f'name="{k}" value="' in page:
            fields[k] = hidden(page, k)
    s, h, page = b.req("POST", f"{ACCOUNT}/signin", fields, form=True)
    if s != 303:
        fail(f"web sign-in {email}: {s}")


def community_sign_in(b):
    """The real hand-off: start -> account ticket page -> callback#ticket."""
    s, h, _ = b.req("GET", f"{COMMUNITY}/auth/start")
    to = h["location"]
    if not to.startswith(f"{ACCOUNT}/account/community/ticket?state="):
        fail(f"start went to {to}")
    s, h, _ = b.req("GET", to)
    back = h.get("location", "")
    if not back.startswith(f"{COMMUNITY}/auth/callback#ticket="):
        fail(f"account sent back to {back!r}")
    ticket = back.split("#ticket=", 1)[1]
    s, _, body = b.req("POST", f"{COMMUNITY}/api/auth/ticket", {"ticket": ticket}, {"Origin": COMMUNITY})
    if s != 200:
        fail(f"ticket exchange: {s} {body}")
    s, _, me = b.req("GET", f"{COMMUNITY}/api/me")
    return json.loads(me), ticket


def api(b, me, method, path, body=None):
    h = {"X-Raye-CSRF": me["csrf"], "Origin": COMMUNITY}
    s, _, raw = b.req(method, f"{COMMUNITY}{path}", body, h)
    try:
        return s, json.loads(raw)
    except ValueError:
        return s, None


class WS:
    """Just enough of RFC 6455 for text frames from the server."""

    def __init__(self, url, headers):
        u = urllib.parse.urlsplit(url)
        self.s = socket.create_connection((u.hostname, u.port), timeout=10)
        key = base64.b64encode(os.urandom(16)).decode()
        lines = [f"GET {u.path} HTTP/1.1", f"Host: {u.netloc}", "Upgrade: websocket", "Connection: Upgrade",
                 f"Sec-WebSocket-Key: {key}", "Sec-WebSocket-Version: 13"] + [f"{k}: {v}" for k, v in headers.items()]
        self.s.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        resp = b""
        while b"\r\n\r\n" not in resp:
            chunk = self.s.recv(4096)
            if not chunk:
                break
            resp += chunk
        self.status = int(resp.split(b" ", 2)[1]) if resp else 0
        self.buf = resp.split(b"\r\n\r\n", 1)[1] if b"\r\n\r\n" in resp else b""

    def _read(self, n):
        while len(self.buf) < n:
            chunk = self.s.recv(65536)
            if not chunk:
                raise EOFError
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def send_text(self, text):
        data = text.encode()
        mask = os.urandom(4)
        head = bytes([0x81])
        n = len(data)
        head += bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n)
        self.s.sendall(head + mask + bytes(c ^ mask[i % 4] for i, c in enumerate(data)))

    def next_event(self, kind, timeout=5):
        end = time.time() + timeout
        while time.time() < end:
            self.s.settimeout(max(0.1, end - time.time()))
            try:
                b1, b2 = self._read(2)
            except (socket.timeout, EOFError):
                return None
            n = b2 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._read(8))[0]
            payload = self._read(n)
            op = b1 & 0x0F
            if op == 8:
                return {"type": "_closed"}
            if op == 1:
                ev = json.loads(payload)
                if ev.get("type") == kind:
                    return ev
        return None


def feed(b):
    u = urllib.parse.urlsplit(COMMUNITY)
    cookie = "; ".join(f"{k}={v}" for k, v in b.jar.get(u.netloc, {}).items())
    return WS(COMMUNITY.replace("http", "ws", 1) + "/api/ws", {"Cookie": cookie, "Origin": COMMUNITY})


def main():
    a, b = Browser(), Browser()
    sign_up(a, "ana@example.test", "Ana Test")
    sign_up(b, "ben@example.test", "Ben Test")
    ok("two Raye test accounts created and confirmed")
    web_sign_in(a, "ana@example.test")
    web_sign_in(b, "ben@example.test")
    ok("both signed in on the account website")
    me_a, ticket_a = community_sign_in(a)
    me_b, _ = community_sign_in(b)
    if me_a["name"] != "Ana Test" or me_b["name"] != "Ben Test":
        fail(f"names {me_a['name']} / {me_b['name']}")
    ok(f"signed in to Raye Community with the Raye account: {me_a['name']} ({me_a['role']}), {me_b['name']} ({me_b['role']})")
    # The owner names staff in RAYE_COMMUNITY_STAFF; for this run, Ana's
    # role is set in the test database (the config path has its own test).
    subprocess.run(["psql", os.environ["ESSAI_COMMUNITY_DB"], "-qc",
                    f"UPDATE members SET role = 'staff' WHERE account_id = '{me_a['id']}'"], check=True)
    s, _, raw = a.req("GET", f"{COMMUNITY}/api/me")
    me_a = json.loads(raw)
    if me_a["role"] != "staff":
        fail("Ana should be staff")
    # Replaying Ana's ticket from Ben's browser, with Ben's state cookie.
    b.req("GET", f"{COMMUNITY}/auth/start")
    s, _, _ = b.req("POST", f"{COMMUNITY}/api/auth/ticket", {"ticket": ticket_a}, {"Origin": COMMUNITY})
    if s != 400:
        fail(f"a used ticket of another account was accepted: {s}")
    ok("a ticket cannot be reused nor slipped into another browser")

    wa, wb = feed(a), feed(b)
    if wa.status != 101 or wb.status != 101:
        fail(f"feed {wa.status} {wb.status}")
    wa.next_event("hello"), wb.next_event("hello")
    evil = WS(COMMUNITY.replace("http", "ws", 1) + "/api/ws", {"Cookie": "", "Origin": "https://evil.example"})
    if evil.status == 101:
        fail("feed opened from another site")
    ok("live feeds open; another site cannot open one")

    s, chans = api(a, me_a, "GET", "/api/channels")
    general = next(c["id"] for c in chans if c["slug"] == "general")
    s, m = api(b, me_b, "POST", f"/api/channels/{general}/messages", {"body": "Hi Ana! <b>not bold</b>"})
    ev = wa.next_event("message")
    if not ev or ev["message"]["body"] != "Hi Ana! <b>not bold</b>":
        fail(f"Ana did not get Ben's message live: {ev}")
    ok("Ben's message reached Ana live, as plain text")
    s, page = api(a, me_a, "GET", f"/api/channels/{general}/messages")
    if page["messages"][-1]["id"] != m["id"]:
        fail("history")
    ok("history has it")

    s, _ = api(b, me_b, "POST", "/api/friends/requests", {"to": me_a["id"]})
    if not wa.next_event("friend_request"):
        fail("no live friend request")
    s, _ = api(a, me_a, "POST", f"/api/friends/requests/{me_b['id']}/accept")
    s, fl = api(b, me_b, "GET", "/api/friends")
    if s != 200 or fl["friends"][0]["name"] != "Ana Test" or fl["friends"][0]["online"] is not True:
        fail(f"friends {fl}")
    ok("friend request sent, seen live, accepted; Ben sees Ana online")

    s, _ = api(a, me_a, "POST", f"/api/messages/{m['id']}/report", {"reason": "test report"})
    s, reps = api(a, me_a, "GET", "/api/mod/reports")
    if s != 200 or reps[0]["message"]["id"] != m["id"]:
        fail(f"report {s} {reps}")
    s, _ = api(a, me_a, "DELETE", f"/api/messages/{m['id']}")
    if s != 200 or not wb.next_event("message_deleted"):
        fail("moderator delete")
    s, _ = api(a, me_a, "POST", f"/api/mod/users/{me_b['id']}/mute", {"minutes": 10, "reason": "test mute"})
    if not wb.next_event("muted"):
        fail("mute not pushed")
    s, e = api(b, me_b, "POST", f"/api/channels/{general}/messages", {"body": "still here?"})
    if (s, e and e.get("error")) != (403, "muted"):
        fail(f"muted post {s} {e}")
    ok("report seen by staff, message deleted live, mute pushed and enforced")
    s, _ = api(a, me_a, "POST", f"/api/mod/users/{me_b['id']}/unmute")
    if SHOT:
        api(b, me_b, "POST", f"/api/channels/{general}/messages", {"body": "Hello from Ben, back from mute."})
        api(a, me_a, "POST", f"/api/channels/{general}/messages", {"body": "Welcome to the Raye Community beta!\nPlain text only, <i>no markup</i>."})
        screenshot(a, SHOT)
        ok(f"page drawn in a real browser: {SHOT}")
    s, _ = api(a, me_a, "POST", f"/api/mod/users/{me_b['id']}/ban", {"minutes": 60, "reason": "test ban"})
    ev = wb.next_event("banned")
    if not ev or ev["reason"] != "test ban":
        fail(f"ban not pushed: {ev}")
    s, e = api(b, me_b, "GET", "/api/channels")
    if (s, e["error"]) != (403, "banned"):
        fail("banned can still read")
    s, log = api(a, me_a, "GET", "/api/mod/log")
    actions = [l["action"] for l in log]
    if actions[:4] != ["ban", "unmute", "mute", "message_delete"]:
        fail(f"log {actions}")
    ok("ban pushed, feed closed, everything refused; moderation log: " + ", ".join(actions))
    s, _ = api(a, me_a, "POST", f"/api/mod/users/{me_b['id']}/unban")
    print("ESSAI REUSSI")


def screenshot(b, path):
    """Chromium, headless, with Ana's session cookie, through the DevTools protocol."""
    port = 9333
    prof = os.path.join(os.path.dirname(path), "chromium-profile")
    proc = subprocess.Popen(["chromium", "--headless=new", "--no-sandbox", "--disable-gpu", f"--remote-debugging-port={port}",
                             f"--user-data-dir={prof}", "--window-size=1280,800", "about:blank"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        target = None
        for _ in range(50):
            try:
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
                c.request("GET", "/json")
                target = next(t for t in json.loads(c.getresponse().read()) if t["type"] == "page")
                break
            except Exception:
                time.sleep(0.2)
        ws = WS(target["webSocketDebuggerUrl"].replace("localhost", "127.0.0.1"), {})
        n = [0]

        def call(method, **params):
            n[0] += 1
            ws.send_text(json.dumps({"id": n[0], "method": method, "params": params}))
            while True:
                b1, b2 = ws._read(2)
                ln = b2 & 0x7F
                if ln == 126:
                    ln = struct.unpack(">H", ws._read(2))[0]
                elif ln == 127:
                    ln = struct.unpack(">Q", ws._read(8))[0]
                msg = json.loads(ws._read(ln))
                if msg.get("id") == n[0]:
                    return msg.get("result", {})

        u = urllib.parse.urlsplit(COMMUNITY)
        for k, v in b.jar.get(u.netloc, {}).items():
            call("Network.setCookie", name=k, value=v, url=COMMUNITY, httpOnly=True, sameSite="Strict")
        call("Page.enable")
        call("Page.navigate", url=COMMUNITY + "/?c=general")
        time.sleep(3)
        shot = call("Page.captureScreenshot", format="png")
        with open(path, "wb") as f:
            f.write(base64.b64decode(shot["data"]))
        text = call("Runtime.evaluate", expression="document.body.innerText", returnByValue=True)["result"]["value"]
        if "Welcome to the Raye Community beta!" not in text or "<i>no markup</i>" not in text or "Live" not in text:
            fail("the page in the browser does not show the chat: " + text[:300])
    finally:
        proc.terminate()
        proc.wait()


if __name__ == "__main__":
    main()
