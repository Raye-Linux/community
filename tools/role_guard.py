"""Power given by hand in a room that matrix-rooms.py sync manages: it goes back to
what the account roles give, and whoever gave it gets one direct message.

RAYE_ROLE_GUARD: "off", "watch" (default, only logs) or "on". Accounts listed in the
Raye database are reset by sync itself in every mode; "on" also resets accounts that
are not listed and sends the messages (RAYE_MATRIX_STAFF_TOKEN, the staff bot)."""

import json
import os
import sys
import time
import urllib.parse

PANEL = "https://www.rayelinux.com/api/staff/panel"
SERVICE = ("provisioner", "raye-admin", "raye-staff", "raye-assistant")
HISTORY_PAGES = 10


def log(text):
    print("role guard: " + text, file=sys.stderr)


def room_path(room):
    return "/rooms/" + urllib.parse.quote(room, safe="")


def localpart(user_id):
    return user_id.split(":", 1)[0].lstrip("@").lower()


def level_in(event, user):
    content = event.get("content") or {}
    return (content.get("users") or {}).get(user, content.get("users_default", 0))


def who_raised(matrix, room, user):
    """Sender of the newest power levels event that raised this user, or None."""
    query = {"dir": "b", "limit": "100", "filter": json.dumps({"types": ["m.room.power_levels"]})}
    newer = None
    for _page in range(HISTORY_PAGES):
        answer = matrix.call("GET", room_path(room) + "/messages?" + urllib.parse.urlencode(query))
        for event in answer.get("chunk", []):
            if event.get("type") != "m.room.power_levels":
                continue
            if newer and level_in(newer, user) > level_in(event, user):
                return newer["sender"]
            newer = event
        if not answer.get("end"):       # the start of the room: the first levels raised them
            return newer["sender"] if newer and level_in(newer, user) > 0 else None
        query["from"] = answer["end"]
    return None


def room_creator(matrix, room):
    for event in matrix.call("GET", room_path(room) + "/state"):
        if event.get("type") == "m.room.create":
            return event.get("sender")
    return None


class RoleGuard:
    def __init__(self, matrix, desired, owners, tags, env=None):
        env = os.environ if env is None else env
        mode = env.get("RAYE_ROLE_GUARD", "watch").strip().lower()
        self.mode = mode if mode in ("off", "watch", "on") else "watch"
        more = env.get("RAYE_ROLE_GUARD_SERVICE", "").split(",")
        self.service = set(SERVICE) | {name.strip().lower() for name in more if name.strip()}
        self.matrix, self.desired, self.owners, self.tags = matrix, desired, owners, tags
        self.taken = []                 # (raiser, user, role name, room name)

    def _protected(self, user, level):
        name = localpart(user)
        # level 100 cannot be lowered by another account
        return (user == self.matrix.owner or name in self.owners or name in self.service
                or level >= 100)

    def check(self, room, name, before, users):
        """What was raised by hand in this room. In "on" mode, accounts that sync does
        not know are also removed from `users`, the levels about to be written."""
        if self.mode == "off":
            return []
        raised = {u: level for u, level in before.items()
                  if level > max(self.desired.get(u, 0), 0) and not self._protected(u, level)}
        if not raised:
            return []
        try:
            creator = room_creator(self.matrix, room)
            found = [(who_raised(self.matrix, room, u), u, level)
                     for u, level in raised.items() if u != creator]
        except (RuntimeError, OSError, ValueError, KeyError) as error:
            log(f"could not read the history of {name}: {error}")
            return []
        findings = []
        for raiser, user, level in found:
            if not raiser or localpart(raiser) in self.service:
                continue                # not given by a person's hand
            role = self.tags.get(str(level), {}).get("name") or f"level {level}"
            if self.mode != "on":
                log(f"watch: {raiser} gave {user} {role} in {name}")
                continue
            if user not in self.desired:
                users.pop(user, None)
            findings.append((raiser, user, role, name))
        return findings

    def written(self, findings):
        """The new levels are in the room: these can now be told."""
        self.taken.extend(findings)

    def tell(self, staff):
        """One direct message per person, from the staff bot."""
        by_raiser = {}
        for raiser, user, role, room in self.taken:
            by_raiser.setdefault(raiser, {}).setdefault((user, role), []).append(room)
        self.taken = []
        for raiser, changes in by_raiser.items():
            what = "; ".join(f"{role} to {user} (in {', '.join(rooms)})"
                             for (user, role), rooms in changes.items())
            text = (f"You gave the role {what}. I took it back, because staff roles are given in "
                    f"the Team Panel only. Please use the Team Panel to change staff roles: {PANEL}")
            log(f"took back roles given by {raiser}")
            if staff is None:
                log(f"no staff bot token: {raiser} was not told")
                continue
            try:
                send_direct(staff, raiser, text)
            except (RuntimeError, OSError, ValueError, KeyError) as error:
                log(f"could not tell {raiser}: {error}")


def send_direct(staff, user, text):
    path = "/user/" + urllib.parse.quote(staff.owner, safe="") + "/account_data/m.direct"
    direct = staff.call("GET", path, missing=True) or {}
    rooms = direct.get(user)
    if rooms:
        room = rooms[-1]
        staff.invite(room, user)        # in case they left it
    else:
        room = staff.call("POST", "/createRoom", {
            "preset": "private_chat", "is_direct": True, "invite": [user],
            "room_version": "11"})["room_id"]
        direct[user] = [room]
        staff.call("PUT", path, direct)
    staff.call("PUT", f"{room_path(room)}/send/m.room.message/guard-{time.time_ns()}",
               {"msgtype": "m.text", "body": text})
