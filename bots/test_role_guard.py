"""Power given by hand in a synced room goes back, and the person who gave it is told."""

import importlib.util
import json
from pathlib import Path
import urllib.parse

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("matrix_rooms_guard", ROOT / "tools" / "matrix-rooms.py")
rooms = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rooms)
guard_mod = rooms.role_guard

D = ":rayelinux.com"
PROV, BOSS, BOB, MOD, STRANGER, STAFF_BOT, HELPER = (
    "@" + name + D for name in
    ("provisioner", "raye-techoraye", "bob", "mod", "stranger", "raye-staff", "helper-bot"))


def levels(sender, users):
    return {"type": "m.room.power_levels", "sender": sender, "content": {"users": users}}


class Room:
    def __init__(self, creator=PROV):
        self.creator = creator
        self.history = [levels(creator, {PROV: 100})]

    def set(self, sender, **more):
        users = dict(self.history[-1]["content"]["users"])
        users.update({"@" + k.replace("_", "-") + D: v for k, v in more.items()})
        self.history.append(levels(sender, users))

    @property
    def users(self):
        return self.history[-1]["content"]["users"]


class FakeMatrix:
    def __init__(self, room, owner=PROV, page=100):
        self.room, self.owner, self.page = room, owner, page
        self.account, self.sent, self.created = {}, [], []

    def call(self, method, path, data=None, missing=False):
        if "/messages?" in path:
            query = dict(urllib.parse.parse_qsl(path.split("?", 1)[1]))
            start = int(query.get("from", 0))
            newest_first = self.room.history[::-1]
            answer = {"chunk": newest_first[start:start + self.page]}
            if start + self.page < len(newest_first):
                answer["end"] = str(start + self.page)
            return answer
        if path.endswith("/state"):
            return [{"type": "m.room.create", "sender": self.room.creator}]
        if "account_data" in path:
            if method == "PUT":
                self.account = json.loads(json.dumps(data))
            return self.account or None
        if path == "/createRoom":
            self.created.append(data)
            return {"room_id": "!dm%d" % len(self.created)}
        if "/send/" in path:
            self.sent.append((urllib.parse.unquote(path.split("/")[2]), data["body"]))
            return {}
        raise AssertionError(path)

    def invite(self, room, user):
        pass


def run_guard(room, desired, mode="on", matrix=None, **env):
    """One room, as sync does it: listed accounts get their level, then the guard."""
    matrix = matrix or FakeMatrix(room)
    guard = guard_mod.RoleGuard(matrix, desired, {"raye-techoraye"}, {"50": {"name": "Moderator"}},
                                env={"RAYE_ROLE_GUARD": mode, **env} if mode else env)
    users = dict(room.users)
    for user, level in desired.items():
        if level:
            users[user] = level
        else:
            users.pop(user, None)
    guard.written(guard.check("!r", "#general", room.users, users))
    return guard, users, matrix


def told(guard, staff_room):
    staff = FakeMatrix(staff_room, owner=STAFF_BOT)
    guard.tell(staff)
    return staff


def test_a_raise_by_hand_goes_back_and_the_person_is_told_once():
    room = Room()
    room.set(MOD, bob=50, stranger=50)
    guard, users, _ = run_guard(room, {BOB: 0, MOD: 50})
    assert users == {PROV: 100, MOD: 50}
    staff = told(guard, room)
    [(dm, text)] = staff.sent
    assert staff.created[0]["invite"] == [MOD] and dm == "!dm1"
    for part in ("Moderator", BOB, STRANGER, "#general", "Team Panel", guard_mod.PANEL):
        assert part in text
    guard.tell(staff)
    assert len(staff.sent) == 1
    # the same direct room is used the next time
    room.set(MOD, stranger=50)
    again, _, _ = run_guard(room, {MOD: 50})
    again.tell(staff)
    assert len(staff.created) == 1 and len(staff.sent) == 2


def test_service_accounts_owner_and_creator_are_left_alone():
    room = Room(creator="@maker" + D)
    room.set(BOSS, raye_staff=60, raye_assistant=60, raye_techoraye=90, maker=75, helper_bot=60)
    guard, users, _ = run_guard(room, {}, RAYE_ROLE_GUARD_SERVICE="helper-bot")
    assert users == room.users and guard.taken == []


def test_what_a_service_account_wrote_is_not_a_hand_raise():
    room = Room()
    room.set(PROV, stranger=50)
    guard, users, _ = run_guard(room, {})
    assert users[STRANGER] == 50 and guard.taken == []


def test_the_person_who_raised_is_found_past_later_changes_and_pages():
    room = Room()
    room.set(MOD, stranger=50)
    for n in range(5):
        room.set(PROV, **{"user%d" % n: 15})
    desired = {"@user%d%s" % (n, D): 15 for n in range(5)}
    guard, users, _ = run_guard(room, desired, matrix=FakeMatrix(room, page=2))
    assert STRANGER not in users
    assert guard.taken == [(MOD, STRANGER, "Moderator", "#general")]


def test_watch_is_the_default_and_leaves_unlisted_accounts(capsys):
    room = Room()
    room.set(MOD, stranger=50)
    for mode in (None, "watch", "nonsense"):
        guard, users, _ = run_guard(room, {}, mode=mode)
        assert users[STRANGER] == 50 and guard.taken == []
    assert "watch: " + MOD in capsys.readouterr().err


def test_off_reads_nothing():
    room = Room()
    room.set(MOD, stranger=50)
    guard = guard_mod.RoleGuard(None, {}, set(), {}, env={"RAYE_ROLE_GUARD": "off"})
    assert guard.check("!r", "#general", room.users, dict(room.users)) == []


def test_sync_resets_the_room_and_sends_the_message(monkeypatch):
    room = Room()
    room.set(MOD, stranger=50, bob=50)
    records = [{"account_id": "1", "localpart": "bob", "role": "member", "badges": [],
                "banned": False, "muted": False}]

    def psql(args, **kwargs):
        if "matrix_users" in args[-1]:
            return json.dumps(records)
        raise OSError("no such table")

    class Sync(FakeMatrix):
        domain = "rayelinux.com"

        def find(self, alias):
            return "!" + alias

        def state(self, room_id, event, key="", data=None, missing=False):
            if event != "m.room.power_levels":
                return {} if data is None else None
            if room_id != "!general":
                return {"users": {PROV: 100}}
            if data is not None:
                self.room.history.append(levels(PROV, data["users"]))
            return {"users": dict(self.room.users)}

        def call(self, method, path, data=None, missing=False):
            if path == "/joined_rooms":
                return {"joined_rooms": ["!raye-linux", "!community", "!general"]}
            if path.endswith("/joined_members"):
                return {"joined": {}}
            return super().call(method, path, data, missing)

    matrix, staff = Sync(room), FakeMatrix(room, owner=STAFF_BOT)
    monkeypatch.setattr(rooms.subprocess, "check_output", psql)
    monkeypatch.setattr(rooms, "CATEGORIES", (("community", "Community", "public", None, (
        ("general", "general", "", "public", 0, None),)),))
    monkeypatch.setattr(rooms, "Matrix", lambda *a: staff)
    monkeypatch.setenv("RAYE_ROLE_GUARD", "on")
    monkeypatch.setenv("RAYE_MATRIX_STAFF_TOKEN", "token")

    class Lock:
        def poll(self):
            return None

    rooms.guarded_sync(matrix, Lock(), None, "http://127.0.0.1", "rayelinux.com")
    assert room.users == {PROV: 100}
    assert len(staff.sent) == 1 and BOB in staff.sent[0][1]


def test_the_staff_bot_copies_only_the_owners_raises_when_on(monkeypatch):
    from bots.staff import _may_spread_raise

    monkeypatch.delenv("RAYE_ROLE_GUARD", raising=False)
    assert _may_spread_raise(MOD)
    monkeypatch.setenv("RAYE_ROLE_GUARD", "on")
    assert not _may_spread_raise(MOD)
    assert _may_spread_raise(BOSS)
