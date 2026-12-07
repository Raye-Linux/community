#!/usr/bin/env python3
"""Provision the complete Raye Linux Matrix space, mirror Discord channels,
sync Raye Account roles/badges/mutes/bans from PostgreSQL, and seed info rooms."""

import argparse
import contextlib
import json
import os
from pathlib import Path
import subprocess
import urllib.error
import urllib.parse
import urllib.request

# Raye Matrix room sync advisory lock, scoped to the PostgreSQL database.
SYNC_LOCK_KEY = 1380796755

# Every public room auto-joined on a member's first Matrix sign-in (order matters).
# Checked against WELCOME_ROOMS in src/matrix.rs by `cargo test`.
ROOMS = ("rules", "welcome", "announcements", "release-notes", "videos", "roadmap", "general", "general-fr", "media", "show-your-desktop", "off-topic", "join-the-team", "help", "faq", "support", "bugs", "ideas", "game-optimization-requests", "gaming", "windows-apps", "development", "public-beta", "voice-general", "voice-gaming", "voice-development", "voice-music", "voice-afk")

# Full category (sub-space) -> room layout mirroring the Raye Linux Discord server.
# Each room entry: (alias, display_name, topic, visibility, events_default, access_group)
# visibility: "public" or "private"
# access_group (only for private rooms):
#   "beta"     -> beta-tester, og-tester, developer, moderator, staff, admin
#   "beta-dev" -> beta-tester-dev, developer, staff, admin
#   "staff"    -> staff, admin
#   "mod"      -> moderator, staff, admin
#   "dev-mod"  -> developer, moderator, staff, admin
CATEGORIES = (
    ("welcome-hub", "Welcome", "public", None, (
        ("rules", "rules", "Read these before you post.", "public", 60, None),
        ("welcome", "welcome", "Say hi to newcomers in the chat channels.", "public", 60, None),
    )),
    ("news", "News", "public", None, (
        ("announcements", "announcements", "News about Raye Linux.", "public", 60, None),
        ("release-notes", "release-notes", "What changed in each version.", "public", 60, None),
        ("videos", "videos", "New Raye Linux videos.", "public", 60, None),
        ("roadmap", "roadmap", "What is coming to Raye Linux, kept up to date.", "public", 60, None),
    )),
    ("community", "Community", "public", None, (
        ("general", "general", "Chat about Raye Linux and anything else, within the rules.", "public", 0, None),
        ("general-fr", "general-fr", "Discussion en français sur Raye Linux.", "public", 0, None),
        ("media", "media", "Screenshots, setups, clips and memes. Show off your Raye desktop! Keep it clean.", "public", 0, None),
        ("show-your-desktop", "show-your-desktop", "Share your Raye Linux desktop customization and setup.", "public", 0, None),
        ("off-topic", "off-topic", "Anything else, within the rules.", "public", 0, None),
        ("join-the-team", "join-the-team", "Want to help build Raye Linux? Apply at https://rayelinux.com/en/join-us", "public", 60, None),
    )),
    ("help-hub", "Help", "public", None, (
        ("help", "help", "Ask for help: what you did, what you expected, what happened. Raye Assistant answers here.", "public", 0, None),
        ("faq", "faq", "Common questions about Raye Linux.", "public", 60, None),
        ("support", "support", "Private tickets with the Raye Team. Type !ticket <subject> to open a private support ticket.", "public", 0, None),
    )),
    ("feedback", "Feedback", "public", None, (
        ("bugs", "bugs", "Report a bug: steps, expected, actual, version, screenshot.", "public", 0, None),
        ("ideas", "ideas", "Ideas and suggestions for Raye Linux.", "public", 0, None),
        ("game-optimization-requests", "game-optimization-requests", "Ask for a game or app to be optimized for Raye. Search first.", "public", 0, None),
    )),
    ("gaming-apps", "Gaming & Windows apps", "public", None, (
        ("gaming", "gaming", "Games on Raye Linux.", "public", 0, None),
        ("windows-apps", "windows-apps", "Which Windows programs work on Raye, and which don't.", "public", 0, None),
    )),
    ("development-hub", "Development", "public", None, (
        ("development", "development", "Contributing to Raye Linux.", "public", 25, None),
    )),
    ("beta-program", "Beta program", "public", None, (
        ("public-beta", "public-beta", "Public beta testers: talk about public beta builds here.", "public", 0, None),
        ("beta-testers", "beta-testers", "Accepted beta testers: beta builds and feedback.", "private", 0, "beta"),
        ("beta-dev", "beta-dev", "Dev channel testers: the newest, roughest builds.", "private", 0, "beta-dev"),
    )),
    ("voice-channels", "Voice Channels", "public", None, (
        ("voice-general", "General", "Hang out and talk.", "public", 0, None),
        ("voice-gaming", "Gaming", "Play together.", "public", 0, None),
        ("voice-development", "Development", "Pair on Raye Linux code.", "public", 0, None),
        ("voice-music", "Music", "Listen together.", "public", 0, None),
        ("voice-afk", "AFK", "Away from keyboard.", "public", 0, None),
    )),
    ("tickets-space", "Tickets", "private", "mod", ()),
    ("logs-space", "Logs", "private", "mod", (
        ("server-logs", "server-logs", "Members, roles, rooms and moderation audit logs.", "private", 60, "mod"),
        ("bot-actions", "bot-actions", "What the staff bot did, and who asked.", "private", 60, "mod"),
        ("ticket-logs", "ticket-logs", "Support ticket openings, closings and transcripts.", "private", 60, "mod"),
    )),
    ("team-space", "Team", "private", "team", (
        ("team", "team", "Raye Team & Contributors.", "private", 0, "team"),
        ("moderation", "moderation", "Moderation discussions and reports.", "private", 0, "mod"),
        ("team-chat", "team-chat", "Staff & Contributors chat.", "private", 0, "team"),
        ("bug-review", "bug-review", "Bug reports from rayelinux.com waiting for review. Not public.", "private", 0, "dev-mod"),
        ("team-commands", "team-commands", "Staff only: bot commands (!warn, !mute, !ban, !tickets, !sync-roles).", "private", 0, "mod"),
        ("voice-staff", "Staff Voice", "Staff voice channel.", "private", 0, "staff"),
    )),
)

# Matrix RoomType.Call: Cinny's room.isCallRoom() shows these as voice channels.
VOICE_ROOM_TYPE = "org.matrix.msc3417.call"
# Voice channels and their limits, mirrored in the com.rayelinux.channel_meta state
# event that raye-community reads into channel_metadata.
VOICE_ROOMS = {
    "voice-general": {},
    "voice-gaming": {},
    "voice-development": {},
    "voice-music": {"max_bitrate_kbps": 256, "allow_video": False},
    "voice-afk": {"max_bitrate_kbps": 32, "allow_video": False, "allow_screen": False},
    "voice-staff": {},
}


def voice_meta(alias):
    meta = {"channel_type": "voice", "user_limit": 0, "max_bitrate_kbps": 96,
            "max_video_quality": "1080p60", "allow_video": True, "allow_screen": True}
    meta.update(VOICE_ROOMS[alias])
    return meta

# Role labels & colors shown in the Raye Community member list and messages.
# Exactly ONE tag per role (no duplicate Raye Team or Bot entries).
POWER_LEVEL_TAGS = {
    "100": {"name": "Raye Team", "color": "#7b3cff"},
    "70": {"name": "Admin", "color": "#ef4444"},
    "60": {"name": "Bot", "color": "#8d55ff"},
    "50": {"name": "Moderator", "color": "#2ecc71"},
    "40": {"name": "Developer", "color": "#38bdf8"},
    "35": {"name": "Translator", "color": "#f59e0b"},
    "30": {"name": "Designer", "color": "#ec4899"},
    "25": {"name": "Contributor", "color": "#06b6d4"},
    "15": {"name": "Beta Tester", "color": "#a855f7"},
    "10": {"name": "OG Tester", "color": "#eab308"},
    "0": {"name": "Members"},
    "-1": {"name": "Muted", "color": "#888888"},
}

OWNER_LOCALPARTS = {
    lp.strip().lower()
    for lp in os.environ.get("RAYE_MATRIX_OWNER", "raye-techoraye,techoraye").split(",")
    if lp.strip()
}

DEFAULT_LOGO = Path(__file__).resolve().parent.parent / "web" / "logo.png"

PUBLIC_SUBSPACES = tuple(cat[0] for cat in CATEGORIES if cat[2] == "public")

SEED_MESSAGES = {
    "rules": (
        "**Welcome to Raye Community!**\n\n"
        "Please follow these rules so everyone has a good experience:\n"
        "1. **Be respectful.** No harassment, hate speech, personal attacks, or drama.\n"
        "2. **Stay on topic.** Use `#help` for technical issues, `#bugs` for bug reports, `#ideas` for suggestions, and `#support` for private tickets.\n"
        "3. **Keep it clean and legal.** No NSFW content, piracy, malware, or unsolicited spam/advertising.\n"
        "4. **Protect privacy.** Never share passwords, API keys, tokens, or someone else's personal information.\n"
        "5. **Listen to moderators and the Raye Team.** If you disagree with a moderation action, open a private appeal ticket in `#support`.\n"
    ),
    "welcome": (
        "**Welcome to Raye Linux!**\n\n"
        "Say hello in `#general` (English) or `#general-fr` (Français), share your setup in `#show-your-desktop`, "
        "and check `#announcements`, `#release-notes`, and `#roadmap` for the latest updates.\n\n"
        "Need help? Ask in `#help` (our Raye Assistant and community will help!) or open a private ticket in `#support`."
    ),
    "faq": (
        "**Frequently Asked Questions**\n\n"
        "- **Where do I download Raye Linux?** https://rayelinux.com/en/download\n"
        "- **How do I update Raye Linux?** Open **Settings → Raye Update → Check for updates**.\n"
        "- **Hardware requirements?** 64-bit PC, 4 GB RAM (8 GB recommended), 25 GB storage. See https://rayelinux.com/en/hardware\n"
        "- **Windows apps & games?** Use Raye Store & Proton/WinLayer. Ask in `#gaming` or `#windows-apps`.\n"
        "- **Report a bug or suggest a feature?** Post in `#bugs` / `#ideas`, or visit https://rayelinux.com/en/report\n"
        "- **Need private help?** Type `!ticket <subject>` in `#support`."
    ),
    "support": (
        "**Private Support Tickets**\n\n"
        "Need private help from the Raye Team (account issue, private logs, appeal, press/partnership)?\n\n"
        "Type one of these commands right here:\n"
        "- `!ticket help <short description>` — Private technical or account support\n"
        "- `!ticket bug <short description>` — Private bug report with sensitive logs\n"
        "- `!ticket appeal <short description>` — Moderation appeal\n"
        "- `!ticket press <short description>` — Press, creators & partnerships\n"
        "- `!ticket team <short description>` — Questions about joining the Raye Team\n\n"
        "A private room will be created with only you and the Raye Team."
    ),
    "announcements": (
        "**Raye Community is now officially live! 🎉**\n\n"
        "Welcome to the official **Raye Community** — built directly into Raye Linux and powered by your Raye Account.\n\n"
        "What's here:\n"
        "- **All community channels** organized by category (News, Community, Help, Feedback, Gaming & Windows apps, Development, Beta program)\n"
        "- **Raye Assistant (AI)** answering technical questions in `#help`\n"
        "- **Private Support Tickets** in `#support` (click **Create a Ticket** or type `!ticket <subject>`)\n"
        "- **Automatic Raye Account sync** for your profile picture, display name, roles, and badges\n"
        "- **Custom statuses**, encrypted rooms, and optimized photo & video uploads\n\n"
        "Thank you for being part of Raye Linux!"
    ),
    "release-notes": (
        "**Raye Linux 1.0 — Latest Release Notes**\n\n"
        "Recent highlights across Raye Linux updates:\n"
        "- **Raye Community 1.0**: Official Matrix-powered community with Raye Account SSO, pinned next to Settings on the taskbar, desktop notifications, and no boot autostart.\n"
        "- **Raye Shell & Theme 1.0.11**: Cleaner taskbar context menus (centered & screen-clamped), hidden Plasma applet settings actions, rounded top corners for borderless windows, DankMaterialShell option on Hyprland.\n"
        "- **Display & Hardware Fixes**: Native preferred resolution & 144 Hz refresh rate preserved over fake console-downscale 4K EDID modes, multi-display selector in Settings, Compatibility mode (`intel_iommu=off intremap=off`) for Intel Macs and older PCs, and legacy NVIDIA GPU guidance.\n"
        "- **System Protection**: Raye Store and Raye Settings block uninstalling core Raye/desktop packages and their transitive dependencies.\n"
        "- **Windows Apps**: Added LINE for PC profile and improved per-app isolation.\n\n"
        "Future release notes will be posted directly in this channel."
    ),
    "videos": (
        "**Raye Linux Official Videos 🎬**\n\n"
        "Watch official Raye Linux demos, release highlights, and walkthroughs on our YouTube channel:\n"
        "https://www.youtube.com/@RayeLinux\n\n"
        "Every new Raye Linux video will be shared right here in `#videos`!"
    ),
    "help": (
        "**Raye Linux Help Forum**\n\n"
        "Need help with Raye Linux? Click **New Help Post** at the top of this channel (or post your question directly) with:\n"
        "1. What you were trying to do\n"
        "2. What happened (error message or screenshot)\n"
        "3. Your Raye version and hardware (GPU, laptop/desktop)\n\n"
        "**Raye Assistant** and the community will reply right inside your thread. For private account or moderation issues, use `#support`."
    ),
    "join-the-team": (
        "**Join the Raye Team**\n\n"
        "Want to help build Raye Linux? We welcome contributors across:\n"
        "- **Developers** (C++/Qt/QML, Rust, Python, Linux packaging & kernel)\n"
        "- **Translators** (localizing Raye apps & website)\n"
        "- **Designers** (UI/UX, icons, themes)\n"
        "- **Moderators** (helping keep Raye Community welcoming and safe)\n"
        "- **Beta Testers** (testing Dev & Beta builds and reporting bugs)\n\n"
        "**How to apply:**\n"
        "1. Fill out the application form at https://rayelinux.com/en/join-us\n"
        "2. Include links to your past work (GitHub, portfolio, translations, or bug reports)\n"
        "3. Once accepted, your Raye Account role, badges, and private team/beta channels unlock automatically!"
    ),
}


def all_room_specs():
    """Return every (alias, name, topic, visibility, events_default, access_group) across all categories."""
    specs = []
    for _cat_alias, _cat_name, _cat_vis, _cat_access, rooms in CATEGORIES:
        specs.extend(rooms)
    return specs


def all_space_specs():
    """Return every (alias, name, visibility, access_group) for sub-spaces."""
    return [(c[0], c[1], c[2], c[3]) for c in CATEGORIES]


def power_level_for(role, badges, banned=False, muted=False, localpart=None):
    """Map Raye Account role & badges to Matrix power level.
    Only the owner (techoraye) receives PL 100 so only they can modify Raye Team (PL 90).
    """
    if banned:
        return 0
    if muted:
        return -1
    if localpart and localpart.strip().lower() in OWNER_LOCALPARTS:
        return 100
    badge_set = set(badges or ())
    if role == "staff" or "raye-team" in badge_set:
        return 90
    if role == "admin" or "admin" in badge_set:
        return 70
    if role == "moderator" or "moderator" in badge_set:
        return 50
    if "developer" in badge_set:
        return 40
    if "translator" in badge_set:
        return 35
    if "designer" in badge_set:
        return 30
    if "contributor" in badge_set:
        return 25
    if badge_set & {"beta-tester", "beta-tester-dev"}:
        return 15
    if "og-tester" in badge_set:
        return 10
    return 0


def has_private_access(group, role, badges, banned=False):
    """Return True if a member with (role, badges) qualifies for a private room group."""
    if banned or not group:
        return False
    badge_set = set(badges or ())
    is_admin = role == "admin" or "admin" in badge_set
    is_staff = is_admin or role == "staff" or "raye-team" in badge_set
    is_mod = is_staff or role == "moderator" or "moderator" in badge_set
    is_dev = is_staff or "developer" in badge_set
    is_contributor = is_mod or bool(badge_set & {"developer", "translator", "designer", "contributor"})
    if group == "staff":
        return is_staff
    if group == "mod":
        return is_mod
    if group == "team":
        return is_contributor
    if group == "dev-mod":
        return is_mod or is_dev
    if group == "beta":
        return is_mod or is_dev or bool(badge_set & {"beta-tester", "og-tester"})
    if group == "beta-dev":
        return is_staff or is_dev or ("beta-tester-dev" in badge_set)
    return False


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

    def upload_media(self, data, content_type="image/png", filename="logo.png"):
        media_base = self.base.replace("/_matrix/client/v3", "/_matrix/media/v3")
        url = media_base + "/upload?filename=" + urllib.parse.quote(filename, safe="")
        request = urllib.request.Request(url, data, {
            "Authorization": "Bearer " + self.token,
            "Content-Type": content_type,
        }, method="POST")
        with self.client.open(request, timeout=20) as response:
            return json.load(response)["content_uri"]

    def state(self, room, event, key="", data=None, missing=False):
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/state/" + event
        if key or data is not None:
            path += "/" + urllib.parse.quote(key, safe="")
        return self.call("GET" if data is None else "PUT", path, data, missing=missing)

    def ensure(self, alias, name, space=False, topic="", visibility="public", events_default=0,
               room_type=None):
        room = self.find(alias)
        if room:
            if visibility == "public":
                path = "/directory/list/room/" + urllib.parse.quote(room, safe="")
                if self.call("GET", path)["visibility"] != "public":
                    self.call("PUT", path, {"visibility": "public"})
            if topic:
                cur = self.state(room, "m.room.topic", missing=True) or {}
                if cur.get("topic") != topic:
                    self.state(room, "m.room.topic", data={"topic": topic})
            return room
        levels = {
            "users": {self.owner: 100},
            "events_default": events_default,
            "invite": 50,
            "kick": 50,
            "ban": 50,
            "redact": 50,
            "notifications": {"room": 50},
        }
        is_public = visibility == "public"
        # The integration bench exercises this full payload against Tuwunel.
        data = {
            "name": name,
            "room_alias_name": alias,
            "preset": "public_chat" if is_public else "private_chat",
            "visibility": "public" if is_public else "private",
            "room_version": "11",
            "power_level_content_override": levels,
        }
        if topic:
            data["topic"] = topic
        if space:
            data["creation_content"] = {"type": "m.space"}
        elif room_type:
            data["creation_content"] = {"type": room_type}
        return self.call("POST", "/createRoom", data)["room_id"]

    def invite(self, room, user_id):
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/invite"
        try:
            self.call("POST", path, {"user_id": user_id})
        except RuntimeError:
            pass

    def kick(self, room, user_id, reason="Access updated"):
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/kick"
        try:
            self.call("POST", path, {"user_id": user_id, "reason": reason})
        except RuntimeError:
            pass

    def unban(self, room, user_id, reason="No longer banned"):
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/unban"
        try:
            self.call("POST", path, {"user_id": user_id, "reason": reason})
        except RuntimeError:
            pass

    def banned_by_sync(self, room):
        """Users this provisioning account banned here (mirrors of database bans).
        Bans by moderators through the staff bot are theirs to lift, never ours."""
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/members?membership=ban"
        try:
            return {ev["state_key"] for ev in self.call("GET", path).get("chunk", [])
                    if ev.get("sender") == self.owner}
        except (RuntimeError, KeyError):
            return set()

    def ban(self, room, user_id, reason="Banned from Raye Community"):
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/ban"
        try:
            self.call("POST", path, {"user_id": user_id, "reason": reason})
        except RuntimeError:
            pass

    def send_notice(self, room, body, html=None):
        import time
        txn = f"seed-{int(time.time() * 1000)}"
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/send/m.room.message/" + txn
        payload = {"msgtype": "m.notice", "body": body}
        if html:
            payload["format"] = "org.matrix.custom.html"
            payload["formatted_body"] = html
        return self.call("PUT", path, payload)

    def has_messages(self, room):
        path = "/rooms/" + urllib.parse.quote(room, safe="") + "/messages?dir=b&limit=20"
        chunk = self.call("GET", path).get("chunk", [])
        return any(ev.get("type") == "m.room.message" for ev in chunk)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def provision(matrix, *, bots=(), logo_path=None):
    space = matrix.ensure("raye-linux", "Raye Linux", space=True,
                          topic="Official Raye Linux community.")
    logo_file = Path(logo_path) if logo_path else DEFAULT_LOGO
    if logo_file.is_file():
        try:
            mxc = matrix.upload_media(logo_file.read_bytes(), "image/png", "raye-logo.png")
            matrix.state(space, "m.room.avatar", data={"url": mxc})
        except Exception:
            pass
    all_rooms = [space]
    for cat_idx, (cat_alias, cat_name, cat_vis, _cat_access, rooms) in enumerate(CATEGORIES):
        subspace = matrix.ensure(cat_alias, cat_name, space=True, visibility=cat_vis)
        all_rooms.append(subspace)
        matrix.state(space, "m.space.child", subspace, {
            "via": [matrix.domain],
            "order": f"{cat_idx:02d}",
            "suggested": cat_vis == "public",
        })
        for room_idx, (alias, name, topic, vis, events_default, _access) in enumerate(rooms):
            voice = alias in VOICE_ROOMS
            room = matrix.ensure(alias, name, topic=topic, visibility=vis,
                                 events_default=events_default,
                                 room_type=VOICE_ROOM_TYPE if voice else None)
            all_rooms.append(room)
            if voice and matrix.state(room, "com.rayelinux.channel_meta", missing=True) is None:
                matrix.state(room, "com.rayelinux.channel_meta", data=voice_meta(alias))
            matrix.state(subspace, "m.space.child", room, {
                "via": [matrix.domain],
                "order": f"{room_idx:02d}",
                "suggested": vis == "public",
            })
            # Keep rooms ONLY inside their Discord category sub-space (never flattened
            # directly under the root space, which would duplicate them under "ROOMS").
            existing = matrix.state(space, "m.space.child", room, missing=True)
            if existing:
                matrix.state(space, "m.space.child", room, {})

    # Apply Raye role labels (Admin, Raye Team, Bot, Moderator, Contributor, Members)
    # and invite configured bots with their dedicated power levels.
    for room in all_rooms:
        try:
            matrix.state(room, "in.cinny.room.power_level_tags", data=POWER_LEVEL_TAGS)
        except RuntimeError:
            pass
    for bot_mxid, bot_pl in bots:
        for room in all_rooms:
            matrix.invite(room, bot_mxid)
            levels = matrix.state(room, "m.room.power_levels")
            users = dict(levels.get("users", {}))
            current_pl = users.get(bot_mxid, 0)
            # Matrix forbids demoting another user who already has equal/higher PL (100).
            if current_pl != bot_pl and (current_pl < 100 or bot_pl >= 100):
                users[bot_mxid] = bot_pl
                levels["users"] = users
                matrix.state(room, "m.room.power_levels", data=levels)

    print(space)
    return space


def format_roadmap_text(roadmap_path):
    data = json.loads(Path(roadmap_path).read_text(encoding="utf-8"))
    lines = ["**Raye Linux Roadmap**", "", data.get("intro", ""), ""]
    badge = {"done": "✅", "doing": "🔨", "planned": "🕒"}
    for section in data.get("sections", []):
        lines.append(f"### {section['title']}")
        for state, text in section.get("items", []):
            lines.append(f"- {badge.get(state, '•')} {text}")
        lines.append("")
    return "\n".join(lines).strip()


def seed(matrix, roadmap_path=None):
    messages = dict(SEED_MESSAGES)
    if roadmap_path:
        messages["roadmap"] = format_roadmap_text(roadmap_path)
    seeded = []
    for alias, body in messages.items():
        room = matrix.find(alias)
        if not room:
            continue
        if not matrix.has_messages(room):
            matrix.send_notice(room, body)
            seeded.append(alias)
    print(json.dumps({"seeded": seeded}))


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


def sync(matrix, lock_session, only_localpart=None):
    # Use a read-only database role via libpq settings or an explicit URL.
    rows = subprocess.check_output([*psql_args(), "-c", """
        SELECT coalesce(json_agg(json_build_object(
            'account_id', u.account_id,
            'localpart', u.localpart,
            'role', coalesce(m.role, 'member'),
            'badges', coalesce(m.badges, ARRAY[]::text[]),
            'banned', coalesce(m.banned_until > now(), false),
            'muted', coalesce(m.muted_until > now(), false)
        )), '[]'::json)
        FROM matrix_users u LEFT JOIN members m ON m.account_id = u.account_id
    """], text=True)
    records = json.loads(rows)
    if only_localpart:
        records = [r for r in records if r["localpart"] == only_localpart]

    # Load Discord-style server_roles, member_roles, and channel_overrides if migration 0005 is applied.
    dynamic_tags = dict(POWER_LEVEL_TAGS)
    role_pl_by_id = {}
    member_roles_map = {}
    channel_view_overrides = {}
    try:
        sr_raw = subprocess.check_output([*psql_args(), "-c", """
            SELECT coalesce(json_agg(json_build_object(
                'id', id, 'name', name, 'color', color, 'power_level', power_level
            ) ORDER BY power_level DESC), '[]'::json) FROM server_roles
        """], text=True, stderr=subprocess.DEVNULL)
        sr_list = json.loads(sr_raw)
        if sr_list:
            dynamic_tags = {"100": {"name": "Raye Team", "color": "#7b3cff"}}
            for sr in sr_list:
                pl_i = int(sr["power_level"])
                role_pl_by_id[sr["id"]] = pl_i
                if pl_i == 100:
                    continue
                tag = {"name": sr["name"]}
                if sr.get("color") and pl_i != 0:
                    tag["color"] = sr["color"]
                dynamic_tags[str(pl_i)] = tag
        mr_raw = subprocess.check_output([*psql_args(), "-c", """
            SELECT coalesce(json_agg(json_build_object(
                'account_id', account_id, 'role_id', role_id
            )), '[]'::json) FROM member_roles
        """], text=True, stderr=subprocess.DEVNULL)
        for mr in json.loads(mr_raw):
            member_roles_map.setdefault(mr["account_id"], []).append(mr["role_id"])
        ov_raw = subprocess.check_output([*psql_args(), "-c", """
            SELECT coalesce(json_agg(json_build_object(
                'room_id', room_id, 'role_id', role_id, 'allow_view', allow_view
            )), '[]'::json) FROM channel_overrides WHERE allow_view IS NOT NULL
        """], text=True, stderr=subprocess.DEVNULL)
        for ov in json.loads(ov_raw):
            channel_view_overrides.setdefault(ov["room_id"], {})[ov["role_id"]] = bool(ov["allow_view"])
    except Exception:
        pass

    desired_pl = {}
    member_meta = {}
    for rec in records:
        mxid = f"@{rec['localpart']}:{matrix.domain}"
        explicit_roles = member_roles_map.get(rec.get("account_id"), [])
        rec["explicit_roles"] = explicit_roles
        member_meta[mxid] = rec
        if rec["banned"]:
            desired_pl[mxid] = 0
        elif rec["muted"] or "muted" in explicit_roles:
            desired_pl[mxid] = -1
        elif rec["localpart"] and rec["localpart"].strip().lower() in OWNER_LOCALPARTS:
            desired_pl[mxid] = 100
        elif explicit_roles and role_pl_by_id:
            desired_pl[mxid] = max((role_pl_by_id.get(r, 0) for r in explicit_roles), default=0)
        else:
            desired_pl[mxid] = power_level_for(
                rec["role"], rec["badges"], banned=rec["banned"], muted=rec["muted"],
                localpart=rec["localpart"],
            )

    joined = set(matrix.call("GET", "/joined_rooms")["joined_rooms"])

    # Build list of (alias, visibility, access_group) to reconcile.
    targets = [("raye-linux", "public", None)]
    for cat_alias, _cat_name, cat_vis, cat_access, rooms in CATEGORIES:
        targets.append((cat_alias, cat_vis, cat_access))
        for r_alias, _r_name, _r_topic, r_vis, _r_pl, r_access in rooms:
            targets.append((r_alias, r_vis, r_access))

    seen_rooms = set()
    for alias, vis, access_group in targets:
        room = matrix.find(alias)
        if room is None or room not in joined:
            if vis == "public":
                raise RuntimeError(f"The provisioning account must be in #{alias}")
            continue
        seen_rooms.add(room)
        levels = matrix.state(room, "m.room.power_levels")
        users = dict(levels["users"])
        if users.get(matrix.owner) != 100:
            raise RuntimeError(f"The provisioning account must own #{alias}")
        room_path = "/rooms/" + urllib.parse.quote(room, safe="")
        members = matrix.call("GET", room_path + "/joined_members")["joined"]
        room_ov = channel_view_overrides.get(room, {})
        banned_here = matrix.banned_by_sync(room)

        # Reconcile bans, private room invites/kicks, and staff/role power levels.
        for user, level in desired_pl.items():
            if user == matrix.owner:
                raise RuntimeError("The provisioning account overlaps a Raye account")
            rec = member_meta[user]
            if rec["banned"]:
                if user in members:
                    matrix.ban(room, user)
                users.pop(user, None)
                continue
            if user in banned_here:
                matrix.unban(room, user)
            allowed = True
            if vis == "private" and access_group:
                allowed = (
                    level >= 70
                    or has_private_access(access_group, rec["role"], rec["badges"], banned=rec["banned"])
                    or any(room_ov.get(r) is True for r in rec["explicit_roles"])
                )
                if allowed and user not in members:
                    matrix.invite(room, user)
                elif not allowed:
                    if user in members:
                        matrix.kick(room, user, reason="Role or badge updated")
                    users.pop(user, None)
                    continue
            if level != 0 and allowed:
                if users.get(user, 0) >= 100 and level < 100:
                    continue
                users[user] = level
            else:
                if users.get(user, 0) >= 100:
                    continue
                users.pop(user, None)
        if users != levels["users"]:
            if lock_session.poll() is not None:
                raise RuntimeError("Lost the PostgreSQL advisory lock during Matrix room sync")
            levels["users"] = users
            matrix.state(room, "m.room.power_levels", data=levels)
        current_tags = matrix.state(room, "in.cinny.room.power_level_tags", missing=True)
        if current_tags != dynamic_tags:
            try:
                matrix.state(room, "in.cinny.room.power_level_tags", data=dynamic_tags)
            except RuntimeError:
                pass

    # Also keep custom channels created via Server Settings synced with dynamic_tags & global roles
    # Private conversations (1-on-1 and group DMs) are never reconciled as channels.
    dm_room_ids = set()
    for table in ("dm_rooms", "group_dm_rooms"):
        try:
            dm_raw = subprocess.check_output(
                [*psql_args(), "-c", f"SELECT coalesce(json_agg(room_id), '[]'::json) FROM {table}"],
                text=True, stderr=subprocess.DEVNULL,
            )
            dm_room_ids |= set(json.loads(dm_raw))
        except Exception:
            pass

    for room in sorted(joined - seen_rooms - dm_room_ids):
        try:
            rname = (matrix.state(room, "m.room.name", missing=True) or {}).get("name", "")
            if "Admin Room" in rname:
                continue
            levels = matrix.state(room, "m.room.power_levels")
            users = dict(levels["users"])
            if users.get(matrix.owner) != 100:
                continue
            jr = (matrix.state(room, "m.room.join_rules", missing=True) or {}).get("join_rule", "invite")
            is_priv = jr != "public"
            room_path = "/rooms/" + urllib.parse.quote(room, safe="")
            members = matrix.call("GET", room_path + "/joined_members")["joined"]
            room_ov = channel_view_overrides.get(room, {})
            banned_here = matrix.banned_by_sync(room)
            for user, level in desired_pl.items():
                if user == matrix.owner:
                    continue
                rec = member_meta[user]
                if rec["banned"]:
                    if user in members:
                        matrix.ban(room, user)
                    users.pop(user, None)
                    continue
                if user in banned_here:
                    matrix.unban(room, user)
                if is_priv:
                    allowed = level >= 70 or any(room_ov.get(r) is True for r in rec["explicit_roles"])
                    if allowed and user not in members:
                        matrix.invite(room, user)
                    elif not allowed and user in members and users.get(user, 0) < 100:
                        matrix.kick(room, user, reason="Channel permissions updated")
                        users.pop(user, None)
                        continue
                if level != 0:
                    if users.get(user, 0) < 100:
                        users[user] = level
                else:
                    if users.get(user, 0) < 100:
                        users.pop(user, None)
            if users != levels["users"]:
                levels["users"] = users
                matrix.state(room, "m.room.power_levels", data=levels)
            current_tags = matrix.state(room, "in.cinny.room.power_level_tags", missing=True)
            if current_tags != dynamic_tags:
                matrix.state(room, "in.cinny.room.power_level_tags", data=dynamic_tags)
        except Exception:
            pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["provision", "sync", "seed"])
    parser.add_argument("--homeserver", required=True)
    parser.add_argument("--domain", default="rayelinux.com")
    parser.add_argument("--user", default=None, help="Optional single Matrix localpart to sync immediately")
    parser.add_argument("--staff-bot", default=None, help="Matrix user ID for Staff/Tickets bot (granted PL 95)")
    parser.add_argument("--assistant-bot", default=None, help="Matrix user ID for Raye Assistant bot (granted PL 60 / Bot role)")
    parser.add_argument("--roadmap-json", default=None, help="Path to website/tools/roadmap.json for seeding #roadmap")
    parser.add_argument("--logo", default=None, help="Path to Raye Linux logo PNG for the root space avatar")
    args = parser.parse_args()
    try:
        lock = sync_lock() if args.command == "sync" else contextlib.nullcontext()
        with lock as session:
            matrix = Matrix(args.homeserver, args.domain, os.environ["RAYE_MATRIX_ADMIN_TOKEN"])
            if args.command == "sync":
                sync(matrix, session, only_localpart=args.user)
            elif args.command == "seed":
                seed(matrix, roadmap_path=args.roadmap_json)
            else:
                bots = []
                if args.staff_bot:
                    bots.append((args.staff_bot, 60))
                if args.assistant_bot:
                    bots.append((args.assistant_bot, 60))
                provision(matrix, bots=bots, logo_path=args.logo)
    except RuntimeError as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
