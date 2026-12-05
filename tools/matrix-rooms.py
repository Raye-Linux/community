#!/usr/bin/env python3
"""Provision the Raye Linux space or sync ticket roles from PostgreSQL."""

import argparse
import contextlib
import json
import os
import subprocess
import urllib.error
import urllib.parse
import urllib.request

# Raye Matrix room sync advisory lock, scoped to the PostgreSQL database.
SYNC_LOCK_KEY = 1380796755
ROOMS = ("announcements", "general", "help", "ideas", "off-topic")


def psql_args():
    args = ["psql", "-XAt", "-v", "ON_ERROR_STOP=1"]
    if database := os.environ.get("RAYE_MATRIX_DATABASE_URL"):
        args.extend(["--dbname", database])
    return args


class Matrix:
    def __init__(self, base, domain, token):
        self.base = base.rstrip("/") + "/_matrix/client/v3"
        self.domain = domain
        self.token = token
        self.client = urllib.request.build_opener(NoRedirect())
        versions_path = "/_matrix/client/versions"
        try:
            with self.client.open(base.rstrip("/") + versions_path, timeout=20) as response:
                versions = json.load(response).get("versions")
            if not isinstance(versions, list) or not versions or not all(
                    isinstance(version, str) and version for version in versions):
                raise ValueError("missing or invalid versions list")
        except (OSError, ValueError, AttributeError) as error:
            raise RuntimeError(
                f"{base} did not serve a Matrix client version at {versions_path}: {error}"
            ) from error
        self.owner = self.call("GET", "/account/whoami")["user_id"]

    def call(self, method, path, data=None, missing=False):
        body = None if data is None else json.dumps(data).encode()
        request = urllib.request.Request(self.base + path, body, {
            "Authorization": "Bearer " + self.token,
            "Content-Type": "application/json",
        }, method=method)
        try:
            with self.client.open(request, timeout=20) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            if missing and error.code == 404:
                return None
            raise RuntimeError(f"{method} {path}: HTTP {error.code}") from error

    def find(self, alias):
        full = urllib.parse.quote(f"#{alias}:{self.domain}", safe="")
        result = self.call("GET", "/directory/room/" + full, missing=True)
        return None if result is None else result["room_id"]

    def state(self, room, event, key="", data=None):
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/state/" + event
        if key or data is not None:
            path += "/" + urllib.parse.quote(key, safe="")
        return self.call("GET" if data is None else "PUT", path, data)

    def ensure(self, alias, name, space=False):
        room = self.find(alias)
        if room:
            path = "/directory/list/room/" + urllib.parse.quote(room, safe="")
            if self.call("GET", path)["visibility"] != "public":
                self.call("PUT", path, {"visibility": "public"})
            return room
        levels = {"users": {self.owner: 100}, "invite": 50, "kick": 50,
                  "ban": 50, "redact": 50}
        if alias == "announcements":
            levels["events_default"] = 75
        # The integration bench exercises this full payload against Tuwunel.
        data = {"name": name, "room_alias_name": alias, "preset": "public_chat",
                "visibility": "public", "room_version": "11",
                "power_level_content_override": levels}
        if space:
            data["creation_content"] = {"type": "m.space"}
        return self.call("POST", "/createRoom", data)["room_id"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def provision(matrix):
    space = matrix.ensure("raye-linux", "Raye Linux", space=True)
    for index, alias in enumerate(ROOMS):
        room = matrix.ensure(alias, alias)
        matrix.state(space, "m.space.child", room, {
            "via": [matrix.domain], "order": str(index), "suggested": True,
        })
    print(space)


@contextlib.contextmanager
def sync_lock():
    # Keep psql reading stdin so its session owns the lock until sync ends.
    # A transaction or a one-shot psql call would release it before the writes.
    with subprocess.Popen(
        [*psql_args(), "-c", f"SELECT pg_try_advisory_lock({SYNC_LOCK_KEY}::bigint)", "-f", "-"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as session:
        try:
            result = session.stdout.readline().strip()
            if result == "f":
                raise RuntimeError("Another Matrix room sync is already running (advisory lock held)")
            if result != "t":
                raise RuntimeError("Could not acquire the PostgreSQL advisory lock for Matrix room sync")
            yield session
        finally:
            session.stdin.close()
            try:
                session.wait(timeout=5)
            except subprocess.TimeoutExpired:
                session.kill()
                session.wait()


def sync(matrix, lock_session):
    # Use a read-only database role via libpq settings or an explicit URL.
    rows = subprocess.check_output([*psql_args(), "-c", """
        SELECT coalesce(json_object_agg(u.localpart,
            CASE WHEN m.banned_until > now() THEN 0
                 WHEN m.role = 'staff' THEN 75
                 WHEN m.role = 'moderator' THEN 50
                 ELSE 0 END), '{}'::json)
        FROM matrix_users u LEFT JOIN members m ON m.account_id = u.account_id
    """], text=True)
    desired = {f"@{localpart}:{matrix.domain}": level
               for localpart, level in json.loads(rows).items()}
    rooms = matrix.call("GET", "/joined_rooms")["joined_rooms"]
    for alias in ("raye-linux", *ROOMS):
        room = matrix.find(alias)
        if room is None or room not in rooms:
            raise RuntimeError(f"The provisioning account must be in #{alias}")
        levels = matrix.state(room, "m.room.power_levels")
        users = dict(levels["users"])
        if users.get(matrix.owner) != 100:
            raise RuntimeError(f"The provisioning account must own #{alias}")
        room_path = "/rooms/" + urllib.parse.quote(room, safe="")
        members = matrix.call("GET", room_path + "/joined_members")["joined"]
        # Remove old grants even when the account has left the room.
        for user, level in desired.items():
            if user == matrix.owner:
                raise RuntimeError("The provisioning account overlaps a Raye account")
            if level and user in members:
                users[user] = level
            else:
                users.pop(user, None)
        if users != levels["users"]:
            if lock_session.poll() is not None:
                raise RuntimeError("Lost the PostgreSQL advisory lock during Matrix room sync")
            levels["users"] = users
            matrix.state(room, "m.room.power_levels", data=levels)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["provision", "sync"])
    parser.add_argument("--homeserver", required=True)
    parser.add_argument("--domain", default="rayelinux.com")
    args = parser.parse_args()
    try:
        lock = sync_lock() if args.command == "sync" else contextlib.nullcontext()
        with lock as session:
            matrix = Matrix(args.homeserver, args.domain, os.environ["RAYE_MATRIX_ADMIN_TOKEN"])
            if args.command == "sync":
                sync(matrix, session)
            else:
                provision(matrix)
    except RuntimeError as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
