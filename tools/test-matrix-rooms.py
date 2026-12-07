#!/usr/bin/env python3
"""Check Matrix room provisioning, the first-sign-in welcome and role sync on disposable servers."""

import argparse
import base64
import contextlib
import http.cookiejar
import json
import os
from pathlib import Path
import runpy
import socket
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import urllib.parse
import urllib.request
import uuid

TOOLS = Path(__file__).resolve().parent
# Reuse the step-1 environment, signing and authenticated Community request helpers.
login_bench = SimpleNamespace(**runpy.run_path(str(TOOLS / "test-matrix-login.py")))
COMMUNITY = login_bench.COMMUNITY
MATRIX = login_bench.MATRIX
DOMAIN = "matrix.test"
ADMIN = "rooms-admin"
ROOMS_LAYOUT = runpy.run_path(str(TOOLS / "matrix-rooms.py"))
ALIASES = ("raye-linux", *ROOMS_LAYOUT["ROOMS"])
CATEGORIES = ROOMS_LAYOUT["CATEGORIES"]
RESERVED_ALIAS = "reserved"
LOCK_KEY = 1380796755
LOCK_ERROR = "Another Matrix room sync is already running (advisory lock held)"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def segment(value):
    return urllib.parse.quote(value, safe="")


def matrix(client, path, *, token=None, method="GET", data=None, expected=200):
    headers = {"Authorization": "Bearer " + token} if token else {}
    with login_bench.request(client, MATRIX + "/_matrix/client/v3" + path,
                             data, headers, method=method) as response:
        raw = response.read()
        require(response.status == expected,
                f"{method} {path}: expected HTTP {expected}, got {response.status}: {raw!r}")
        return json.loads(raw)


def admin_jwt(key, scratch):
    now = int(time.time())
    header = login_bench.b64(json.dumps(dict(alg="EdDSA", typ="JWT")).encode())
    claims = login_bench.b64(json.dumps(dict(
        iss="raye-community", aud="raye-matrix", sub=ADMIN, iat=now, exp=now + 120,
    )).encode())
    unsigned = f"{header}.{claims}"
    return unsigned + "." + login_bench.sign(key, scratch, unsigned)


def matrix_login(client, jwt, localpart):
    result = matrix(client, "/login", method="POST",
                    data={"type": "org.matrix.login.jwt", "token": jwt})
    require(result["user_id"] == f"@{localpart}:{DOMAIN}",
            f"Unexpected Matrix user ID: {result['user_id']}")
    require(bool(result["access_token"]), "Matrix login returned no access token")
    return result["access_token"]


def psql_args(database):
    # -q keeps psql's command tags (UPDATE 1) out of the query output.
    return ["psql", "-qXAt", "-v", "ON_ERROR_STOP=1", "--dbname", database]


def sql(database, statement):
    return subprocess.check_output([*psql_args(database), "-c", statement],
                                   text=True, timeout=10).strip()


@contextlib.contextmanager
def throwaway_database(admin):
    parts = urllib.parse.urlsplit(admin)
    options = dict(urllib.parse.parse_qsl(parts.query, keep_blank_values=True))
    require(parts.scheme in ("postgres", "postgresql") and not parts.fragment
            and not {"dbname", "service"}.intersection(options),
            "RAYE_COMMUNITY_TEST_DB must be a PostgreSQL URL without a dbname or service query option")
    name = "m_" + uuid.uuid4().hex
    database = urllib.parse.urlunsplit(parts._replace(path="/" + name))
    sql(admin, f'CREATE DATABASE "{name}"')
    try:
        require(sql(database, "SELECT current_database()") == name,
                "The bench URL did not select the throwaway database")
        yield database
    finally:
        sql(admin, f'DROP DATABASE "{name}" WITH (FORCE)')


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def start(stack, command, log_path, env):
    with log_path.open("a") as log:
        process = subprocess.Popen(command, stdin=subprocess.DEVNULL,
                                   stdout=log, stderr=log, env=env)
    stack.callback(stop, process)
    return process


def rooms_command(command, homeserver=MATRIX):
    args = [sys.executable, "-u", str(TOOLS / "matrix-rooms.py"), command, "--domain", DOMAIN]
    if homeserver is not None:
        args.extend(["--homeserver", homeserver])
    return args


def run_rooms(command, env):
    result = subprocess.run(rooms_command(command), env=env, capture_output=True,
                            text=True, timeout=60)
    require(result.returncode == 0, f"{command} failed: {result.stderr}")
    return result.stdout.strip()


def check_homeserver(env):
    no_address = subprocess.run(rooms_command("provision", homeserver=None), env=env,
                                capture_output=True, text=True, timeout=5)
    require(no_address.returncode == 2 and "--homeserver" in no_address.stderr,
            "Provision without --homeserver did not report a required option")
    wrong_address = subprocess.run(rooms_command("provision", COMMUNITY), env=env,
                                   capture_output=True, text=True, timeout=5)
    require(wrong_address.returncode == 1 and COMMUNITY in wrong_address.stderr
            and "/_matrix/client/versions" in wrong_address.stderr
            and "did not serve a Matrix client version" in wrong_address.stderr,
            f"Wrong homeserver diagnostic: {wrong_address.stderr}")


def resolve(client, token, alias):
    return matrix(client, "/directory/room/" + segment(f"#{alias}:{DOMAIN}"),
                  token=token)["room_id"]


def joined_rooms(client, token):
    return set(matrix(client, "/joined_rooms", token=token)["joined_rooms"])


def create_reserved_room(client, token):
    room = matrix(client, "/createRoom", token=token, method="POST", data={
        "name": "Reserved test room",
        "room_alias_name": RESERVED_ALIAS,
        "preset": "public_chat",
        "room_version": "11",
    })["room_id"]
    require(resolve(client, token, RESERVED_ALIAS) == room,
            "The reserved alias did not resolve to its test room")
    rules = matrix(client, f"/rooms/{segment(room)}/state/m.room.join_rules", token=token)
    require(rules.get("join_rule") == "public", f"Reserved room is not publicly joinable: {rules}")
    require(room in joined_rooms(client, token), "The admin did not join the reserved room")
    return room


# Run the shipped page in Node 18+ with a minimal browser environment. Only
# transport and browser state are supplied here. The page makes the requests.
SIGN_IN_PAGE = TOOLS.parent / "deploy" / "matrix-web" / "matrix-sign-in.js"
SIGN_IN_DRIVER = """
const fs = require("node:fs");
const vm = require("node:vm");
const { community, matrix, cookie, failAlias } = JSON.parse(fs.readFileSync(0, "utf8"));
const button = {};
const status = {};
const stored = new Map();
const joins = [];
let grant, redirect;
const page = vm.createContext({
  document: { querySelector: selector => selector === "#sign-in" ? button : status },
  history: { replaceState() {} },
  location: {
    origin: "https://community.rayelinux.com",
    search: "",
    replace: path => { redirect = path; },
  },
  localStorage: {
    getItem: key => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
  },
  URLSearchParams,
  setTimeout,
  fetch: async (path, options) => {
    const isMatrix = path.startsWith("/_matrix/");
    const base = isMatrix ? matrix : community;
    if (path.startsWith("/_matrix/client/v3/join/")) {
      const alias = decodeURIComponent(path.slice("/_matrix/client/v3/join/".length));
      joins.push(alias);
      if (alias === failAlias) return new Response("{}", { status: 503 });
    }
    const response = await fetch(base + path, {
      ...options,
      redirect: "error",
      headers: isMatrix ? options.headers : { ...options.headers, Cookie: cookie },
      signal: AbortSignal.timeout(5000),
    });
    if (path === "/api/matrix/token" && response.ok) grant = await response.clone().json();
    return response;
  },
});

(async () => {
  vm.runInContext(fs.readFileSync(process.argv[1], "utf8"), page);
  await vm.runInContext("completeSignIn()", page);
  if (redirect !== "/cinny/#/%23raye-linux%3Amatrix.test/%23general%3Amatrix.test")
    throw new Error(status.textContent);
  console.log(JSON.stringify({
    grant: grant && { ...grant, token: undefined },
    joins,
    status: status.textContent,
    user: stored.get("cinny_user_id"),
    access_token: stored.get("cinny_access_token"),
  }));
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
"""


def sign_in_page(cookies, *, fail_alias=None):
    request = urllib.request.Request(COMMUNITY + "/api/me")
    cookies.add_cookie_header(request)
    cookie = request.get_header("Cookie")
    require(bool(cookie), "Missing Community session cookie for the sign-in page")
    result = subprocess.run(
        ["node", "-e", SIGN_IN_DRIVER, str(SIGN_IN_PAGE)],
        input=json.dumps(dict(community=COMMUNITY, matrix=MATRIX, cookie=cookie,
                              failAlias=fail_alias)),
        capture_output=True, text=True, timeout=60,
    )
    require(result.returncode == 0, f"Sign-in page failed: {result.stderr}")
    return json.loads(result.stdout)


def start_community_session(client, cookies, ticket_key, work, account, name):
    ticket = login_bench.ticket_for(ticket_key, work / "message",
                                   login_bench.start_state(client, cookies), account, name)
    with login_bench.request(client, COMMUNITY + "/api/auth/ticket", {"ticket": ticket}) as response:
        require(response.status == 200, "Could not establish the new Community session")

def check_welcome(client, cookies, ticket_key, database, work, rooms, reserved, account):
    start_community_session(client, cookies, ticket_key, work, account, "Matrix Rooms Integration")
    first = sign_in_page(cookies)
    grant = first["grant"]
    localpart = grant["localpart"]
    require(localpart.startswith("raye-"), f"Community returned unexpected localpart {localpart}")
    require(sql(database, f"SELECT localpart FROM matrix_users WHERE account_id = '{account}'")
            == localpart, "The real token route did not create the expected matrix_users row")
    user = f"@{localpart}:{DOMAIN}"
    require(first["user"] == user and bool(first["access_token"]),
            "The sign-in page did not store the expected Matrix session")
    require(grant["first_sign_in"] is True, "The first token grant did not mark first sign-in")
    joined = joined_rooms(client, first["access_token"])
    require(reserved not in joined, "The first sign-in joined the publicly joinable reserved room")
    missing = [alias for alias, room in rooms.items() if room not in joined]
    require(not missing, f"The first sign-in missed welcome rooms: {missing}")
    require(grant["rooms"] == list(ALIASES), "The token route returned unexpected welcome rooms")
    public_subspaces = tuple(category[0] for category in CATEGORIES if category[2] == "public")
    expected_joins = [f"#{alias}:{DOMAIN}" for alias in (*ALIASES, *public_subspaces)]
    require(first["joins"] == expected_joins,
            f"The page did not join the welcome aliases in order: {first['joins']}")

    off_topic = rooms["off-topic"]
    matrix(client, f"/rooms/{segment(off_topic)}/leave", token=first["access_token"],
           method="POST", data={})
    require(off_topic not in joined_rooms(client, first["access_token"]),
            "Could not leave off-topic before the second sign-in")

    again = sign_in_page(cookies)
    require(again["grant"]["first_sign_in"] is False, "The second grant marked first sign-in")
    require(again["user"] == user and bool(again["access_token"]),
            "The repeat sign-in did not store a session for the same Matrix user")
    joined = joined_rooms(client, again["access_token"])
    # The client is locked to Raye Community: a sign-in restores official channels.
    require(off_topic in joined, "The repeat sign-in did not restore the official channel left")
    require(reserved not in joined, "The repeat sign-in joined the reserved room")
    require(again["joins"] == expected_joins,
            f"The repeat sign-in did not rejoin the welcome aliases in order: {again['joins']}")
    third = sign_in_page(cookies)
    require(not third["joins"], f"A complete member was joined again: {third['joins']}")
    return user, again["access_token"]


def check_failed_welcome_join(client, cookies, ticket_key, work, rooms):
    start_community_session(client, cookies, ticket_key, work, str(uuid.uuid4()),
                            "Matrix Join Failure Integration")
    failed_alias = f"#general:{DOMAIN}"
    first = sign_in_page(cookies, fail_alias=failed_alias)
    require(first["grant"]["first_sign_in"] is True and bool(first["access_token"]),
            "A failed join prevented the first sign-in from storing a Matrix session")
    require(failed_alias in first["status"], "The status line did not identify the failed join")
    joined = joined_rooms(client, first["access_token"])
    require(rooms["general"] not in joined
            and {room for alias, room in rooms.items() if alias != "general"} <= joined,
            "A failed join prevented the remaining welcome joins")


def visibility_path(room):
    return "/directory/list/room/" + segment(room)


def check_public(client, token, rooms):
    for alias, room in rooms.items():
        listing = matrix(client, visibility_path(room), token=token)
        require(listing["visibility"] == "public", f"#{alias} is absent from the public directory")


def check_provision(client, token, env):
    # Verify version 11 both in capabilities and on the rooms actually created.
    capabilities = matrix(client, "/capabilities", token=token)["capabilities"]
    version = capabilities["m.room_versions"]["available"].get("11")
    require(version in ("stable", "unstable"), "Tuwunel does not advertise room version 11")

    before = joined_rooms(client, token)
    space = run_rooms("provision", env)
    rooms = {alias: resolve(client, token, alias) for alias in ALIASES}
    require(len(set(rooms.values())) == len(ALIASES) and rooms["raye-linux"] == space,
            f"Provision did not resolve one distinct space and five rooms: {rooms}")
    all_aliases = {
        "raye-linux",
        *(category[0] for category in CATEGORIES),
        *(room[0] for category in CATEGORIES for room in category[4]),
    }
    layout = {alias: resolve(client, token, alias) for alias in all_aliases}
    after = joined_rooms(client, token)
    require(after - before == set(layout.values()) and before <= after,
            f"Unexpected joined room changes during provision: {after - before}")
    public_rooms = {
        alias: layout[alias]
        for alias in all_aliases
        if alias == "raye-linux"
        or any(category[0] == alias and category[2] == "public" for category in CATEGORIES)
        or any(room[0] == alias and room[3] == "public"
               for category in CATEGORIES for room in category[4])
    }
    check_public(client, token, public_rooms)
    for alias, room in layout.items():
        creation = matrix(client, f"/rooms/{segment(room)}/state/m.room.create", token=token)
        require(creation.get("room_version") == "11", f"Wrong room version for #{alias}: {creation}")
        expected_type = "m.space" if alias == "raye-linux" or any(
            category[0] == alias for category in CATEGORIES
        ) else ROOMS_LAYOUT["VOICE_ROOM_TYPE"] if alias in ROOMS_LAYOUT["VOICE_ROOMS"] else None
        require(creation.get("type") == expected_type, f"Wrong room type for #{alias}: {creation}")

    for alias in ROOMS_LAYOUT["VOICE_ROOMS"]:
        meta = matrix(client, f"/rooms/{segment(layout[alias])}/state/com.rayelinux.channel_meta",
                      token=token)
        require(meta == ROOMS_LAYOUT["voice_meta"](alias), f"Wrong voice limits for #{alias}: {meta}")
    require({f"voice-{name}" for name in ("general", "gaming", "development")} <= set(layout)
            and len({layout["general"], layout["voice-general"]}) == 2,
            "Voice channel aliases collide with text channels")

    state = matrix(client, f"/rooms/{segment(space)}/state", token=token)
    children = {event["state_key"]: event["content"] for event in state
                if event["type"] == "m.space.child" and event["content"]}
    expected_children = {
        layout[category[0]]: {
            "via": [DOMAIN], "order": f"{index:02d}", "suggested": category[2] == "public",
        }
        for index, category in enumerate(CATEGORIES)
    }
    require(children == expected_children, f"Unexpected space links: {children}")
    for category in CATEGORIES:
        alias, _name, _visibility, _access, category_rooms = category
        category_state = matrix(client, f"/rooms/{segment(layout[alias])}/state", token=token)
        category_children = {
            event["state_key"]: event["content"] for event in category_state
            if event["type"] == "m.space.child" and event["content"]
        }
        expected_category_children = {
            layout[room[0]]: {
                "via": [DOMAIN], "order": f"{index:02d}", "suggested": room[3] == "public",
            }
            for index, room in enumerate(category_rooms)
        }
        require(category_children == expected_category_children,
                f"Unexpected room links in #{alias}: {category_children}")

    require(run_rooms("provision", env) == space, "Second provision returned a different space")
    require({alias: resolve(client, token, alias) for alias in all_aliases} == layout
            and joined_rooms(client, token) == after,
            "Second provision changed room IDs or created extra rooms")

    # Exercise repair of an existing private listing separately from the clean rerun.
    path = visibility_path(rooms["ideas"])
    matrix(client, path, token=token, method="PUT", data={"visibility": "private"})
    require(matrix(client, path, token=token)["visibility"] == "private",
            "Could not prepare a private listing to test repair")
    require(run_rooms("provision", env) == space
            and resolve(client, token, "ideas") == rooms["ideas"],
            "Provision replaced an existing room when repairing its listing")
    check_public(client, token, rooms)
    return rooms


def join(client, token, room):
    result = matrix(client, "/join/" + segment(room), token=token, method="POST", data={})
    require(result["room_id"] == room, f"Joined an unexpected room: {result}")


def send(client, token, room, label, allowed):
    path = f"/rooms/{segment(room)}/send/m.room.message/{uuid.uuid4().hex}"
    result = matrix(client, path, token=token, method="PUT",
                    data={"msgtype": "m.text", "body": label}, expected=200 if allowed else 403)
    if allowed:
        require(bool(result.get("event_id")), f"{label}: send returned no event ID")
    else:
        require(result.get("errcode") == "M_FORBIDDEN", f"{label}: unexpected refusal {result}")


def check_grant(client, token, room, user, expected):
    levels = matrix(client, f"/rooms/{segment(room)}/state/m.room.power_levels", token=token)
    users = levels["users"]
    require(levels.get("events_default") == 60 and users.get(f"@{ADMIN}:{DOMAIN}") == 100,
            f"Sync changed the announcement threshold or owner grant: {levels}")
    matches = user not in users if expected is None else users.get(user) == expected
    require(matches, f"Expected grant {expected!r} for {user}, got {users.get(user)!r}")


def wait_for_sql(database, query, why, process):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        require(process.poll() is None, f"Process exited before {why}")
        if sql(database, query) == "t":
            return
        time.sleep(0.1)
    raise RuntimeError(f"Timed out waiting for {why}")


def check_overlap(database, env, work):
    # Block the first sync on its real role SELECT, after it has taken the
    # advisory lock. PostgreSQL exposes both locks so scheduling is observable.
    table_lock = """SELECT EXISTS (
        SELECT FROM pg_locks WHERE relation = 'matrix_users'::regclass
        AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
        AND mode = '{}' AND granted = {}
    )"""
    with contextlib.ExitStack() as stack:
        with (work / "blocker.log").open("w") as log:
            blocker = subprocess.Popen([*psql_args(database), "-f", "-"],
                                       stdin=subprocess.PIPE, stdout=log, stderr=log, text=True)
        stack.callback(stop, blocker)
        stack.callback(blocker.stdin.close)
        blocker.stdin.write("BEGIN;\nLOCK TABLE matrix_users IN ACCESS EXCLUSIVE MODE;\n")
        blocker.stdin.flush()
        wait_for_sql(database, table_lock.format("AccessExclusiveLock", "true"),
                     "the test transaction to hold the table lock", blocker)
        first = start(stack, rooms_command("sync"), work / "first-sync.log", env)
        wait_for_sql(database, table_lock.format("AccessShareLock", "false"),
                     "the first sync to reach its blocked role query", first)
        require(sql(database, f"""SELECT EXISTS (
            SELECT FROM pg_locks
            WHERE locktype = 'advisory' AND database = (SELECT oid FROM pg_database
                  WHERE datname = current_database())
            AND classid = 0 AND objid = {LOCK_KEY} AND objsubid = 1 AND granted
        )""") == "t", "The first sync reached its role query without the advisory lock")
        second = subprocess.run(rooms_command("sync"), env=env, capture_output=True,
                                text=True, timeout=5)
        require(second.returncode == 1 and LOCK_ERROR in second.stderr,
                f"Second sync did not refuse on the advisory lock: {second.returncode}, {second.stderr}")
        require(first.poll() is None, "The first sync had already finished when the second refused")
        blocker.stdin.write("ROLLBACK;\n")
        blocker.stdin.close()
        require(blocker.wait(timeout=5) == 0, "Test transaction failed")
        require(first.wait(timeout=60) == 0, "The first sync failed after the test released its table lock")


def exercise(client, cookies, ticket_key, database, work, token, env):
    check_homeserver(env)
    rooms = check_provision(client, token, env)
    reserved = create_reserved_room(client, token)
    room = rooms["announcements"]
    account = str(uuid.uuid4())
    user, member_token = check_welcome(
        client, cookies, ticket_key, database, work, rooms, reserved, account,
    )

    check_public(client, member_token, rooms)
    listing = matrix(client, "/publicRooms", token=member_token)
    listed = {entry["room_id"] for entry in listing["chunk"]}
    require({rooms[alias] for alias in ALIASES[1:]} <= listed,
            f"A member could not discover all five rooms in the public directory: {listed}")

    send(client, member_token, rooms["general"], "Ordinary member can post in general", allowed=True)
    send(client, member_token, room, "Ordinary member is refused in announcements", allowed=False)

    def set_role(role, ban="NULL"):
        result = sql(database, f"""UPDATE members SET role = '{role}', banned_until = {ban}
            WHERE account_id = '{account}' RETURNING role, coalesce(banned_until > now(), false)""")
        require(result == f"{role}|{'f' if ban == 'NULL' else 't'}",
                f"Could not prepare Raye role {role} with banned_until = {ban}: {result}")

    # Leave and rejoin after promotion so the linked account follows the staff
    # join flow as well as the initial ordinary-member flow.
    matrix(client, f"/rooms/{segment(room)}/leave", token=member_token, method="POST", data={})
    set_role("staff")
    join(client, member_token, room)
    run_rooms("sync", env)
    check_grant(client, token, room, user, 90)
    send(client, member_token, room, "Staff can post in announcements", allowed=True)

    set_role("member")
    run_rooms("sync", env)
    check_grant(client, token, room, user, None)
    send(client, member_token, room, "Demoted member is refused", allowed=False)

    set_role("staff")
    check_overlap(database, env, work)
    check_grant(client, token, room, user, 90)
    send(client, member_token, room, "Promoted staff can post again", allowed=True)
    # A fresh sync must be able to acquire the lock after the first process exits.
    run_rooms("sync", env)
    set_role("staff", "now() + interval '1 hour'")
    run_rooms("sync", env)
    check_grant(client, token, room, user, None)
    send(client, member_token, room, "Banned staff is refused", allowed=False)
    # Unbanned in the database: the next sync lifts the Matrix ban it made.
    set_role("staff")
    run_rooms("sync", env)
    join(client, member_token, room)
    send(client, member_token, room, "Unbanned staff can post again", allowed=True)
    check_failed_welcome_join(client, cookies, ticket_key, work, rooms)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("deb", type=Path)
    args = parser.parse_args()
    # The unchanged step-1 sign-in helper uses assertions.
    require(__debug__, "Run this bench with Python assertions enabled")
    admin_url = os.environ["RAYE_COMMUNITY_TEST_DB"]
    cookies = http.cookiejar.CookieJar()
    client = urllib.request.build_opener(
        urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(cookies),
        login_bench.KeepRedirect(),
    )

    for port in (18008, 18790):
        with socket.socket() as probe:
            # Bind the way the servers do: without SO_REUSEADDR a port left in
            # TIME-WAIT by the previous run reads as taken, and the bench
            # refuses to start for a minute over nothing.
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                probe.bind(("127.0.0.1", port))
            except OSError as error:
                raise RuntimeError(f"Port {port} is in use, the bench needs it: {error}") from error

    with throwaway_database(admin_url) as database, tempfile.TemporaryDirectory(
        prefix=".matrix-rooms-test-", dir=Path.cwd()
    ) as directory, contextlib.ExitStack() as stack:
        work = Path(directory)
        subprocess.run(["dpkg-deb", "-x", args.deb, work], check=True)
        matrix_key, ticket_key = work / "matrix.pem", work / "ticket.pem"
        seed, matrix_public = login_bench.keypair(matrix_key)
        _, ticket_public = login_bench.keypair(ticket_key)
        config = work / "tuwunel.toml"
        config.write_text(login_bench.matrix_config(work, matrix_public))
        matrix_env = {key: value for key, value in os.environ.items()
                      if not key.startswith(("TUWUNEL_", "CONDUIT_"))}
        matrix_env["TUWUNEL_CONFIG"] = str(config)
        community_env = dict(
            os.environ, RAYE_COMMUNITY_MATRIX_SEED=seed, RAYE_COMMUNITY_STAFF="",
            RAYE_COMMUNITY_TICKET_PUBKEY=login_bench.b64(base64.b64decode(
                ticket_public.splitlines()[1])[-32:]),
            RAYE_COMMUNITY_DATABASE_URL=database, RAYE_COMMUNITY_LISTEN="127.0.0.1:18790",
            RAYE_COMMUNITY_BASE_URL=COMMUNITY, RAYE_COMMUNITY_ACCOUNT_URL=COMMUNITY,
        )

        try:
            command = [work / "usr/sbin/tuwunel"]
            server = start(stack, command, work / "tuwunel.log", matrix_env)
            community = start(stack, [args.binary.resolve()], work / "community.log", community_env)
            versions = MATRIX + "/_matrix/client/versions"
            login_bench.wait_for(client, versions, server)
            login_bench.wait_for(client, COMMUNITY + "/healthz", community)
            token = matrix_login(client, admin_jwt(matrix_key, work / "message"), ADMIN)

            # The JWT creates the account. Tuwunel's documented startup command
            # then grants server administration by joining it to the admin room.
            stop(server)
            server = start(stack, [*command, "--execute", f"users make-user-admin {ADMIN}"],
                           work / "tuwunel.log", matrix_env)
            login_bench.wait_for(client, versions, server)
            admin_room = resolve(client, token, "admins")
            require(admin_room in joined_rooms(client, token),
                    "The JWT session is not joined to the Tuwunel admin room")

            env = dict(os.environ, RAYE_MATRIX_ADMIN_TOKEN=token, RAYE_MATRIX_DATABASE_URL=database,
                       NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
            exercise(client, cookies, ticket_key, database, work, token, env)
        except Exception:
            for path in sorted(work.glob("*.log")):
                print(path.name, path.read_text(errors="replace")[-6000:], file=sys.stderr)
            raise
    print("Verified provisioning with voice channels, the first-sign-in welcome, restored official channels, "
          "failed join recovery, public listings, room roles, and overlapping sync refusal")


if __name__ == "__main__":
    main()
