#!/usr/bin/env python3
"""Run against a disposable PostgreSQL database and the supplied Tuwunel deb."""

import argparse
import base64
import contextlib
import http.cookiejar
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

COMMUNITY = "http://127.0.0.1:18790"
MATRIX = "http://127.0.0.1:18008"


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def keypair(path):
    subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", path], check=True)
    private = subprocess.check_output(["openssl", "pkey", "-in", path, "-outform", "DER"])
    public = subprocess.check_output(["openssl", "pkey", "-in", path, "-pubout"])
    return b64(private[-32:]), public.decode()


def sign(key, scratch, message):
    scratch.write_bytes(message.encode())
    return b64(subprocess.check_output(
        ["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", scratch]
    ))


def request(client, url, data=None, headers=None, method=None):
    body = None if data is None else json.dumps(data).encode()
    headers = {"Content-Type": "application/json", **(headers or {})}
    try:
        return client.open(urllib.request.Request(url, body, headers, method=method), timeout=2)
    except urllib.error.HTTPError as error:
        return error


def wait_for(client, url, process):
    for _ in range(100):
        if process.poll() is not None:
            raise RuntimeError(f"Process exited while starting {url}")
        try:
            with request(client, url) as result:
                if result.status == 200:
                    return
        except (OSError, urllib.error.URLError):
            pass
        time.sleep(0.2)
    raise RuntimeError(f"Timed out waiting for {url}")


def start_state(client, cookies):
    # Keep the redirect so only the state cookie is needed.
    with request(client, COMMUNITY + "/auth/start") as response:
        assert response.status == 303, response.status
    return next(c.value for c in cookies if c.name == "raye_community_state")


def ticket_for(ticket_key, scratch, state, account, name, audience="raye-community", age=0):
    now = int(time.time()) - age
    claims = dict(aud=audience, sub=account, name=name, iat=now, exp=now + 120,
                  nonce=uuid.uuid4().hex, state=state)
    body = b64(json.dumps(claims).encode())
    signature = sign(ticket_key, scratch, "raye-community-ticket-v1." + body)
    return f"rc1.{body}.{signature}"


def sign_in_and_ask(client, cookies, ticket_key, scratch, account, name):
    """Sign in as that account, then ask the route for a Matrix token."""
    ticket = ticket_for(ticket_key, scratch, start_state(client, cookies), account, name)
    with request(client, COMMUNITY + "/api/auth/ticket", {"ticket": ticket}) as response:
        assert response.status == 200, response.status
    with request(client, COMMUNITY + "/api/me") as response:
        csrf = json.load(response)["csrf"]
    with request(client, COMMUNITY + "/api/matrix/token", {}, {"x-raye-csrf": csrf}) as response:
        assert response.status == 200, response.status
        return json.load(response), csrf


def resign(matrix_key, scratch, token, **changes):
    head, body, _ = token.split(".")
    claims = json.loads(base64.urlsafe_b64decode(body + "=" * (-len(body) % 4)))
    claims.update(changes)
    unsigned = head + "." + b64(json.dumps(claims).encode())
    return unsigned + "." + sign(matrix_key, scratch, unsigned)


def exercise(client, cookies, ticket_key, matrix_key, scratch):
    account = str(uuid.uuid4())
    grant, csrf = sign_in_and_ask(client, cookies, ticket_key, scratch, account, "Matrix Integration")

    def login(token):
        return request(client, MATRIX + "/_matrix/client/v3/login",
                       {"type": "org.matrix.login.jwt", "token": token})

    expected = f"@{grant['localpart']}:matrix.test"
    with login(grant["token"]) as response:
        assert response.status == 200, response.status
        assert json.load(response)["user_id"] == expected

    # The same account signing in again keeps the same Matrix identifier,
    # even once its Raye name has changed.
    again, _ = sign_in_and_ask(client, cookies, ticket_key, scratch, account, "Matrix Integration Renamed")
    assert again["localpart"] == grant["localpart"], (again["localpart"], grant["localpart"])
    assert again["display_name"] == "Matrix Integration Renamed", again["display_name"]
    with login(again["token"]) as response:
        assert response.status == 200, response.status
        assert json.load(response)["user_id"] == expected

    # Another account gets another identifier.
    other, _ = sign_in_and_ask(client, cookies, ticket_key, scratch, str(uuid.uuid4()), "Matrix Integration")
    assert other["localpart"] != grant["localpart"], other["localpart"]

    # The homeserver refuses a token that is expired, for another audience,
    # for another issuer, or signed by someone else.
    stale = int(time.time()) - 3600
    refused = {
        "expired": resign(matrix_key, scratch, grant["token"], iat=stale, exp=stale + 120),
        "wrong audience": resign(matrix_key, scratch, grant["token"], aud="wrong-audience"),
        "wrong issuer": resign(matrix_key, scratch, grant["token"], iss="wrong-issuer"),
        "wrong signature": grant["token"].rsplit(".", 1)[0] + "." + b64(bytes(64)),
    }
    for why, token in refused.items():
        with login(token) as response:
            assert response.status == 403, (why, response.status)

    # The route hands a token to nobody else: no CSRF header, and no session.
    with request(client, COMMUNITY + "/api/matrix/token", {}) as response:
        assert response.status == 403, response.status
    signed_out = urllib.request.build_opener(urllib.request.ProxyHandler({}), KeepRedirect())
    with request(signed_out, COMMUNITY + "/api/matrix/token", {}, {"x-raye-csrf": csrf}) as response:
        assert response.status == 401, response.status

    # A ticket of another audience or an expired one buys no session.
    for why, ticket in {
        "wrong audience": ticket_for(ticket_key, scratch, start_state(client, cookies),
                                     str(uuid.uuid4()), "Nope", audience="raye-matrix"),
        "expired": ticket_for(ticket_key, scratch, start_state(client, cookies),
                              str(uuid.uuid4()), "Nope", age=3600),
    }.items():
        with request(client, COMMUNITY + "/api/auth/ticket", {"ticket": ticket}) as response:
            assert response.status == 400, (why, response.status)

    print("Route token accepted, and the same account kept", expected)
    print("Refused:", ", ".join(refused), "| no CSRF, no session | bad ticket: wrong audience, expired")


class KeepRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def matrix_config(work, public):
    return f"""[global]
server_name = "matrix.test"
database_path = {json.dumps(str(work / "db"))}
address = ["127.0.0.1"]
port = 18008
[global.federation]
enable = false
[global.registration]
enable = false
grant_admin_to_first_user = false
[global.authentication.login]
with_password = false
via_token = false
via_existing_session = false
[global.jwt]
enable = true
key = {json.dumps(public)}
format = "EDDSA"
algorithm = "EdDSA"
audience = ["raye-matrix"]
issuer = ["raye-community"]
require_exp = true
"""


@contextlib.contextmanager
def throwaway_database(admin):
    """A database of its own for this run, dropped on the way out."""
    name = "m_" + uuid.uuid4().hex
    def psql(sql):
        subprocess.run(["psql", admin, "-qAtc", sql], check=True,
                       stdout=subprocess.DEVNULL)
    psql(f'CREATE DATABASE "{name}"')
    try:
        parts = urllib.parse.urlsplit(admin)
        yield urllib.parse.urlunsplit(parts._replace(path="/" + name))
    finally:
        psql(f'DROP DATABASE "{name}" WITH (FORCE)')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("deb", type=Path)
    args = parser.parse_args()
    admin = os.environ["RAYE_COMMUNITY_TEST_DB"]
    cookies = http.cookiejar.CookieJar()
    client = urllib.request.build_opener(
        urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(cookies), KeepRedirect()
    )

    with throwaway_database(admin) as database, \
            tempfile.TemporaryDirectory(prefix=".matrix-test-", dir=Path.cwd()) as directory:
        work = Path(directory)
        subprocess.run(["dpkg-deb", "-x", args.deb, work], check=True)
        matrix_key, ticket_key = work / "matrix.pem", work / "ticket.pem"
        seed, public = keypair(matrix_key)
        _, ticket_public = keypair(ticket_key)
        cfg = work / "tuwunel.toml"
        cfg.write_text(matrix_config(work, public))
        env = dict(os.environ, RAYE_COMMUNITY_MATRIX_SEED=seed,
                   RAYE_COMMUNITY_TICKET_PUBKEY=b64(base64.b64decode(
                       ticket_public.splitlines()[1])[-32:]),
                   RAYE_COMMUNITY_DATABASE_URL=database,
                   RAYE_COMMUNITY_LISTEN="127.0.0.1:18790",
                   RAYE_COMMUNITY_BASE_URL=COMMUNITY, RAYE_COMMUNITY_ACCOUNT_URL=COMMUNITY)

        def start(command, log_name, process_env):
            log_path = work / log_name
            with log_path.open("w") as log:
                process = subprocess.Popen(command, stdout=log, stderr=log, env=process_env)

            def stop():
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
            stack.callback(stop)
            return process

        with contextlib.ExitStack() as stack:
            try:
                matrix = start([work / "usr/sbin/tuwunel"], "tuwunel.log",
                               dict(os.environ, TUWUNEL_CONFIG=str(cfg)))
                community = start([args.binary.resolve()], "community.log", env)
                wait_for(client, MATRIX + "/_matrix/client/versions", matrix)
                wait_for(client, COMMUNITY + "/healthz", community)
                exercise(client, cookies, ticket_key, matrix_key, work / "message")
            except Exception:
                for path in work.glob("*.log"):
                    print(path.name, path.read_text()[-6000:])
                raise


if __name__ == "__main__":
    main()
