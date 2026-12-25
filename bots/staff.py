"""Raye Staff Tools & Support Tickets Matrix bot (@raye-staff:rayelinux.com).

Provides:
- Support Tickets: !ticket [category] <subject>, !claim, !priority, !add, !remove, !close, !reopen, !tickets
  with private ticket rooms under #tickets-space and Markdown transcripts uploaded to #ticket-logs.
- Staff Moderation: !warn, !warnings, !mute, !unmute, !kick, !ban, !unban, !purge, !lock, !unlock,
  !announce, !whois, !stats, !sync-roles, !help.
- Audit logging to #server-logs & #bot-actions + timed auto-unmute/unban background worker.
"""

from __future__ import annotations

import asyncio
from datetime import datetime, timezone
import logging
import os
from pathlib import Path
import re
import subprocess
import time
from typing import Any

from .matrix_client import MatrixClient, MatrixError, run_sync_loop
from .store import BotStore

LOG = logging.getLogger(__name__)

TICKET_CATEGORIES = ("help", "bug", "appeal", "press", "team")
TICKET_PRIORITIES = ("low", "normal", "high", "urgent")
MAX_OPEN_TICKETS_PER_USER = 2

_DURATION_RE = re.compile(r"^(\d+)\s*([smhdw])$", re.IGNORECASE)
_DURATION_MULT = {"s": 1, "m": 60, "h": 3600, "d": 86400, "w": 604800}


def parse_duration(token: str) -> int | None:
    """Parse duration like '10m', '2h', '7d' into seconds."""
    m = _DURATION_RE.match(token.strip())
    if not m:
        return None
    amount = int(m.group(1))
    unit = m.group(2).lower()
    secs = amount * _DURATION_MULT[unit]
    return secs if 10 <= secs <= 365 * 86400 else None


def fmt_ts(ts: float) -> str:
    return datetime.fromtimestamp(ts, tz=timezone.utc).strftime("%Y-%m-%d %H:%M UTC")


def slugify(text: str, max_len: int = 24) -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return slug[:max_len] or "user"


def normalize_mxid(raw: str, domain: str) -> str | None:
    s = raw.strip().lstrip("<>").rstrip(":,")
    if not s:
        return None
    if s.startswith("@") and ":" in s:
        return s
    if s.startswith("@"):
        return f"{s}:{domain}"
    if re.match(r"^[a-zA-Z0-9._=-]+$", s):
        return f"@{s}:{domain}"
    return None


def render_transcript(ticket: dict[str, Any], events: list[dict[str, Any]], closed_by: str, reason: str) -> str:
    lines = [
        f"# Support Ticket #{ticket['id']} — {ticket['subject']}",
        "",
        f"- **Category:** `{ticket['category']}`",
        f"- **Opened by:** `{ticket['opener_mxid']}` at {fmt_ts(ticket['created_at'])}",
        f"- **Claimed by:** `{ticket.get('claimed_by') or 'unclaimed'}`",
        f"- **Priority:** `{ticket.get('priority', 'normal')}`",
        f"- **Closed by:** `{closed_by}` at {fmt_ts(time.time())}",
        f"- **Reason:** {reason or 'Resolved'}",
        "",
        "## Messages",
        "",
    ]
    for ev in reversed(events):
        if ev.get("type") != "m.room.message":
            continue
        content = ev.get("content") or {}
        body = content.get("body")
        if not isinstance(body, str):
            continue
        ts_ms = ev.get("origin_server_ts") or 0
        when = fmt_ts(ts_ms / 1000.0) if ts_ms else ""
        sender = ev.get("sender", "unknown")
        lines.append(f"- **[{when}] `{sender}`**: {body}")
    return "\n".join(lines) + "\n"


def _may_spread_raise(sender: str) -> bool:
    """With the role guard on, only the owner's raises are copied to other rooms:
    the others go back where they were made, at the next role sync."""
    if os.environ.get("RAYE_ROLE_GUARD", "").strip().lower() != "on":
        return True
    owners = os.environ.get("RAYE_MATRIX_OWNER", "raye-techoraye,techoraye").lower().split(",")
    return sender.split(":", 1)[0].lstrip("@").lower() in [o.strip() for o in owners]


class StaffBot:
    def __init__(
        self,
        client: MatrixClient,
        store: BotStore,
        *,
        assistant_mxid: str | None = None,
        rooms_script: Path | None = None,
        admin_token: str | None = None,
    ):
        self.client = client
        self.admin_client: MatrixClient | None = (
            MatrixClient(client.homeserver, client.domain, admin_token) if admin_token else None
        )
        self.store = store
        self.assistant_mxid = assistant_mxid
        self.rooms_script = rooms_script
        self.admin_token = admin_token
        self.room_ids: dict[str, str] = {}
        self.public_room_ids: list[str] = []
        self._recent_msgs: dict[str, list[float]] = {}
        self._automod_strikes: dict[str, int] = {}
        self._propagating_roles: bool = False

    async def _discover_public_rooms(self) -> list[str]:
        if self.public_room_ids:
            return self.public_room_ids
        public_aliases = (
            "raye-linux", "rules", "welcome", "announcements", "release-notes",
            "videos", "general", "general-fr", "media",
            "show-your-desktop", "off-topic", "join-the-team", "help", "faq",
            "support", "bugs", "ideas", "game-optimization-requests", "gaming",
            "windows-apps", "development", "public-beta",
        )
        found = []
        for alias in public_aliases:
            rid = self.room_ids.get(alias) or await self.client.resolve_alias(alias)
            if rid:
                self.room_ids[alias] = rid
                found.append(rid)
        self.public_room_ids = found
        return found

    async def refresh_rooms(self) -> None:
        key_aliases = (
            "raye-linux", "welcome", "support", "tickets-space", "team-commands", "team-chat",
            "moderation", "server-logs", "bot-actions", "ticket-logs",
            "announcements", "release-notes",
        )
        for alias in key_aliases:
            rid = await self.client.resolve_alias(alias)
            if rid:
                self.room_ids[alias] = rid
                try:
                    await self.client.join(rid)
                except Exception:
                    pass
        await self._discover_public_rooms()

    async def _caller_power(self, room_id: str, sender: str) -> int:
        best = 0
        for check_room in {room_id, self.room_ids.get("raye-linux"), self.room_ids.get("team-commands")}:
            if not check_room:
                continue
            levels = await self.client.get_state(check_room, "m.room.power_levels")
            if isinstance(levels, dict):
                users = levels.get("users") or {}
                pl = int(users.get(sender, levels.get("users_default", 0)))
                if pl > best:
                    best = pl
        return best

    async def _log_to(self, alias: str, message: str) -> None:
        rid = self.room_ids.get(alias)
        if not rid:
            rid = await self.client.resolve_alias(alias)
            if rid:
                self.room_ids[alias] = rid
        if rid:
            try:
                await self.client.send_message(rid, message, msgtype="m.notice")
            except Exception as exc:
                LOG.warning("Failed to log to #%s: %s", alias, exc)

    async def _staff_members(self) -> list[str]:
        staff: set[str] = set()
        for alias in ("team-chat", "team-commands", "moderation"):
            rid = self.room_ids.get(alias)
            if not rid:
                continue
            try:
                members = await self.client.joined_members(rid)
                for uid in members:
                    if uid != self.client.user_id:
                        staff.add(uid)
            except Exception:
                pass
        return sorted(staff)

    async def _set_user_power_in_public_rooms(self, target: str, level: int | None) -> int:
        updated = 0
        for rid in await self._discover_public_rooms():
            try:
                levels = await self.client.get_state(rid, "m.room.power_levels")
                if not isinstance(levels, dict):
                    continue
                users = dict(levels.get("users") or {})
                if level is None:
                    if target not in users:
                        continue
                    users.pop(target, None)
                else:
                    if users.get(target) == level:
                        continue
                    users[target] = level
                levels["users"] = users
                await self.client.put_state(rid, "m.room.power_levels", levels)
                updated += 1
            except Exception as exc:
                LOG.warning("Could not update power level for %s in %s: %s", target, rid, exc)
        return updated

    # ------------------------------------------------------------------ tickets

    async def cmd_ticket(self, room_id: str, sender: str, args: str, event_id: str) -> None:
        if self.store.count_open_tickets(sender) >= MAX_OPEN_TICKETS_PER_USER:
            await self.client.send_message(
                room_id,
                f"You already have {MAX_OPEN_TICKETS_PER_USER} open support tickets. Please close one with `!close` before opening another.",
                reply_to=event_id,
            )
            return

        parts = args.strip().split(None, 1)
        if not parts:
            await self.client.send_message(
                room_id,
                "Usage: `!ticket [help|bug|appeal|press|team] <short subject>`\nExample: `!ticket help Can't sign into my Raye Account`",
                reply_to=event_id,
            )
            return

        if parts[0].lower() in TICKET_CATEGORIES:
            category = parts[0].lower()
            subject = (parts[1] if len(parts) > 1 else "Private support").strip()[:120]
        else:
            category = "help"
            subject = args.strip()[:120]

        ticket_num = self.store.next_ticket_number()
        local = sender.split(":", 1)[0].lstrip("@")
        alias = f"ticket-{ticket_num}-{slugify(local, 16)}"
        staff_list = await self._staff_members()
        invitees = sorted(set([sender] + staff_list + ([self.assistant_mxid] if self.assistant_mxid else [])))
        invitees = [u for u in invitees if u != self.client.user_id]

        users_pl: dict[str, int] = {self.client.user_id: 100, sender: 0}
        for s in staff_list:
            users_pl[s] = 75
        if self.assistant_mxid:
            users_pl[self.assistant_mxid] = 50

        topic = f"Ticket #{ticket_num} [{category}] | Priority: normal | Opener: {sender}"
        ticket_room_id = await self.client.create_room({
            "name": f"[{category}] #{ticket_num} {subject[:48]}",
            "room_alias_name": alias,
            "topic": topic,
            "preset": "private_chat",
            "visibility": "private",
            "room_version": "11",
            "invite": invitees,
            "power_level_content_override": {
                "users": users_pl,
                "events_default": 0,
                "invite": 50,
                "kick": 50,
                "ban": 50,
                "redact": 50,
            },
        })

        tickets_space = self.room_ids.get("tickets-space")
        if tickets_space:
            try:
                await self.client.put_state(
                    tickets_space,
                    "m.space.child",
                    {"via": [self.client.domain], "order": f"{ticket_num:05d}"},
                    state_key=ticket_room_id,
                )
            except Exception as exc:
                LOG.warning("Could not attach ticket %s to #tickets-space: %s", ticket_room_id, exc)

        ticket = self.store.create_ticket(ticket_room_id, alias, category, subject, sender)
        self.store.log_audit("ticket_open", sender, room_id=ticket_room_id, details=f"#{ticket['id']} [{category}] {subject}")

        welcome = (
            f"### Support Ticket #{ticket['id']} — {subject}\n\n"
            f"- **Category:** `{category}`\n"
            f"- **Opened by:** `{sender}`\n"
            f"- **Priority:** `normal`\n\n"
            "Describe your issue in detail (steps, Raye version, screenshots — never share passwords or tokens). "
            "A Raye Team member or moderator will join shortly.\n\n"
            "**Commands:** `!close [reason]` to close this ticket · Staff: `!claim`, `!priority low|normal|high|urgent`, `!add @user`, `!remove @user`."
        )
        await self.client.send_message(ticket_room_id, welcome, msgtype="m.notice")
        await self.client.send_message(
            room_id,
            f"Ticket **#{ticket['id']}** opened (`#{alias}:{self.client.domain}`). Check your Matrix invites to enter your private ticket room.",
            reply_to=event_id,
        )
        await self._log_to(
            "ticket-logs",
            f"🎫 **Ticket #{ticket['id']} opened** (`#{alias}:{self.client.domain}`) by `{sender}` — **[{category}]** {subject}",
        )

    async def cmd_claim(self, room_id: str, sender: str, power: int) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can claim tickets.")
            return
        ticket = self.store.get_ticket_by_room(room_id)
        if not ticket:
            await self.client.send_message(room_id, "This room is not a support ticket.")
            return
        ticket = self.store.claim_ticket(room_id, sender)
        assert ticket is not None
        topic = f"Ticket #{ticket['id']} [{ticket['category']}] | Priority: {ticket['priority']} | Claimed by: {sender}"
        try:
            await self.client.put_state(room_id, "m.room.topic", {"topic": topic})
        except Exception:
            pass
        await self.client.send_message(room_id, f"✅ Ticket **#{ticket['id']}** claimed by `{sender}`.", msgtype="m.notice")
        await self._log_to("bot-actions", f"`{sender}` claimed ticket **#{ticket['id']}**.")

    async def cmd_priority(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can set ticket priority.")
            return
        ticket = self.store.get_ticket_by_room(room_id)
        if not ticket:
            await self.client.send_message(room_id, "This room is not a support ticket.")
            return
        prio = args.strip().lower()
        if prio not in TICKET_PRIORITIES:
            await self.client.send_message(room_id, f"Priority must be one of: {', '.join(TICKET_PRIORITIES)}")
            return
        ticket = self.store.set_ticket_priority(room_id, prio)
        assert ticket is not None
        topic = f"Ticket #{ticket['id']} [{ticket['category']}] | Priority: {prio} | Claimed by: {ticket.get('claimed_by') or 'unclaimed'}"
        try:
            await self.client.put_state(room_id, "m.room.topic", {"topic": topic})
        except Exception:
            pass
        await self.client.send_message(room_id, f"Ticket **#{ticket['id']}** priority set to `{prio}`.", msgtype="m.notice")

    async def cmd_ticket_member(self, room_id: str, sender: str, power: int, args: str, add: bool) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can manage ticket participants.")
            return
        ticket = self.store.get_ticket_by_room(room_id)
        if not ticket:
            await self.client.send_message(room_id, "This room is not a support ticket.")
            return
        target = normalize_mxid(args, self.client.domain)
        if not target:
            await self.client.send_message(room_id, f"Usage: `{'!add' if add else '!remove'} @user`")
            return
        if add:
            await self.client.invite(room_id, target)
            await self.client.send_message(room_id, f"Invited `{target}` to ticket **#{ticket['id']}**.", msgtype="m.notice")
        else:
            await self.client.kick(room_id, target, reason=f"Removed from ticket #{ticket['id']} by {sender}")
            await self.client.send_message(room_id, f"Removed `{target}` from ticket **#{ticket['id']}**.", msgtype="m.notice")

    async def cmd_close(self, room_id: str, sender: str, power: int, reason: str) -> None:
        ticket = self.store.get_ticket_by_room(room_id)
        if not ticket:
            await self.client.send_message(room_id, "This room is not a support ticket.")
            return
        if power < 50 and sender != ticket["opener_mxid"]:
            await self.client.send_message(room_id, "Only the ticket opener or staff can close this ticket.")
            return
        if ticket["status"] == "closed":
            await self.client.send_message(room_id, "This ticket is already closed.")
            return

        events = await self.client.room_messages(room_id, limit=250)
        transcript = render_transcript(ticket, events, sender, reason.strip())
        self.store.close_ticket(room_id, reason.strip())
        self.store.log_audit("ticket_close", sender, target_mxid=ticket["opener_mxid"], room_id=room_id, details=reason.strip())

        await self.client.send_message(
            room_id,
            f"🔒 **Ticket #{ticket['id']} closed** by `{sender}`" + (f" — {reason.strip()}" if reason.strip() else "")
            + "\nA transcript has been archived in `#ticket-logs`. Staff can reopen with `!reopen`.",
            msgtype="m.notice",
        )

        # Make ticket room read-only and mark closed in room name.
        try:
            levels = await self.client.get_state(room_id, "m.room.power_levels")
            if isinstance(levels, dict):
                levels["events_default"] = 50
                await self.client.put_state(room_id, "m.room.power_levels", levels)
            await self.client.put_state(room_id, "m.room.name", {"name": f"[Closed] #{ticket['id']} {ticket['subject'][:44]}"})
        except Exception as exc:
            LOG.warning("Could not archive ticket room %s: %s", room_id, exc)

        # Archive transcript file into #ticket-logs.
        log_rid = self.room_ids.get("ticket-logs")
        if log_rid:
            summary = (
                f"🔒 **Ticket #{ticket['id']} closed** (`#{ticket['alias']}:{self.client.domain}`)\n"
                f"- **Opener:** `{ticket['opener_mxid']}` · **Category:** `{ticket['category']}`\n"
                f"- **Closed by:** `{sender}` · **Reason:** {reason.strip() or 'Resolved'}"
            )
            await self.client.send_message(log_rid, summary, msgtype="m.notice")
            try:
                await self.client.send_file(
                    log_rid,
                    f"ticket-{ticket['id']}-transcript.md",
                    transcript.encode("utf-8"),
                    "text/markdown; charset=utf-8",
                    body=f"Transcript for ticket #{ticket['id']}",
                )
            except Exception as exc:
                LOG.warning("Failed to upload transcript for ticket #%s: %s", ticket["id"], exc)

    async def cmd_reopen(self, room_id: str, sender: str, power: int) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can reopen tickets.")
            return
        ticket = self.store.get_ticket_by_room(room_id)
        if not ticket:
            await self.client.send_message(room_id, "This room is not a support ticket.")
            return
        self.store.reopen_ticket(room_id)
        try:
            levels = await self.client.get_state(room_id, "m.room.power_levels")
            if isinstance(levels, dict):
                levels["events_default"] = 0
                await self.client.put_state(room_id, "m.room.power_levels", levels)
            await self.client.put_state(room_id, "m.room.name", {"name": f"[{ticket['category']}] #{ticket['id']} {ticket['subject'][:48]}"})
            await self.client.invite(room_id, ticket["opener_mxid"])
        except Exception:
            pass
        await self.client.send_message(room_id, f"🔓 Ticket **#{ticket['id']}** reopened by `{sender}`.", msgtype="m.notice")
        await self._log_to("ticket-logs", f"🔓 **Ticket #{ticket['id']} reopened** by `{sender}`.")

    async def cmd_tickets(self, room_id: str, power: int) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can list all tickets.")
            return
        open_tickets = self.store.list_tickets("open")
        if not open_tickets:
            await self.client.send_message(room_id, "No open support tickets right now.")
            return
        lines = [f"### Open Support Tickets ({len(open_tickets)})", ""]
        for t in open_tickets:
            claimer = t.get("claimed_by") or "unclaimed"
            lines.append(
                f"- **#{t['id']}** `[{t['category']}]` `{t['priority']}` — {t['subject']} "
                f"(by `{t['opener_mxid']}`, claimed: `{claimer}`, `#{t['alias']}:{self.client.domain}`)"
            )
        await self.client.send_message(room_id, "\n".join(lines), msgtype="m.notice")

    # ------------------------------------------------------------------ moderation

    async def cmd_warn(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can warn members.")
            return
        parts = args.strip().split(None, 1)
        if len(parts) < 2:
            await self.client.send_message(room_id, "Usage: `!warn @user <reason>`")
            return
        target = normalize_mxid(parts[0], self.client.domain)
        reason = parts[1].strip()[:400]
        if not target:
            await self.client.send_message(room_id, "Invalid Matrix user.")
            return
        wid = self.store.add_warning(target, sender, reason)
        total = len(self.store.get_warnings(target))
        self.store.log_audit("warn", sender, target_mxid=target, room_id=room_id, details=reason)
        await self.client.send_message(room_id, f"⚠️ Warned `{target}` (warning #{wid}, total: {total}) — {reason}", msgtype="m.notice")
        await self._log_to("server-logs", f"⚠️ **Warning #{wid}** for `{target}` by `{sender}`: {reason}")
        await self._log_to("bot-actions", f"`{sender}` ran `!warn {target}`: {reason}")

    async def cmd_warnings(self, room_id: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can view warnings.")
            return
        target = normalize_mxid(args, self.client.domain)
        if not target:
            await self.client.send_message(room_id, "Usage: `!warnings @user`")
            return
        rows = self.store.get_warnings(target)
        if not rows:
            await self.client.send_message(room_id, f"`{target}` has no recorded warnings.")
            return
        lines = [f"### Warnings for `{target}` ({len(rows)})", ""]
        for r in rows:
            lines.append(f"- **#{r['id']}** ({fmt_ts(r['created_at'])}) by `{r['actor_mxid']}`: {r['reason']}")
        await self.client.send_message(room_id, "\n".join(lines), msgtype="m.notice")

    async def cmd_mute(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can mute members.")
            return
        parts = args.strip().split(None, 2)
        if len(parts) < 2:
            await self.client.send_message(room_id, "Usage: `!mute @user <duration e.g. 10m|1h|24h> [reason]`")
            return
        target = normalize_mxid(parts[0], self.client.domain)
        secs = parse_duration(parts[1])
        reason = parts[2].strip()[:400] if len(parts) > 2 else "Muted by moderator"
        if not target or secs is None:
            await self.client.send_message(room_id, "Invalid user or duration (use e.g. `10m`, `1h`, `24h`, `7d`).")
            return
        if await self._caller_power(room_id, target) >= power:
            await self.client.send_message(room_id, "You cannot mute someone with equal or higher role.")
            return
        expires_at = time.time() + secs
        self.store.add_timed_action("mute", target, sender, reason, expires_at)
        count = await self._set_user_power_in_public_rooms(target, -1)
        self.store.log_audit("mute", sender, target_mxid=target, room_id=room_id, details=f"{parts[1]} {reason}")
        await self.client.send_message(
            room_id,
            f"🔇 Muted `{target}` until {fmt_ts(expires_at)} across {count} rooms — {reason}",
            msgtype="m.notice",
        )
        await self._log_to("server-logs", f"🔇 `{target}` muted by `{sender}` until {fmt_ts(expires_at)}: {reason}")
        await self._log_to("bot-actions", f"`{sender}` ran `!mute {target} {parts[1]}`: {reason}")

    async def cmd_unmute(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can unmute members.")
            return
        target = normalize_mxid(args, self.client.domain)
        if not target:
            await self.client.send_message(room_id, "Usage: `!unmute @user`")
            return
        self.store.deactivate_timed_action("mute", target)
        count = await self._set_user_power_in_public_rooms(target, None)
        self.store.log_audit("unmute", sender, target_mxid=target, room_id=room_id)
        await self.client.send_message(room_id, f"🔊 Unmuted `{target}` across {count} rooms.", msgtype="m.notice")
        await self._log_to("server-logs", f"🔊 `{target}` unmuted by `{sender}`.")
        await self._log_to("bot-actions", f"`{sender}` ran `!unmute {target}`.")

    async def cmd_kick(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can kick members.")
            return
        parts = args.strip().split(None, 1)
        if not parts:
            await self.client.send_message(room_id, "Usage: `!kick @user [reason]`")
            return
        target = normalize_mxid(parts[0], self.client.domain)
        reason = parts[1].strip()[:400] if len(parts) > 1 else "Kicked by moderator"
        if not target:
            await self.client.send_message(room_id, "Invalid Matrix user.")
            return
        if await self._caller_power(room_id, target) >= power:
            await self.client.send_message(room_id, "You cannot kick someone with equal or higher role.")
            return
        kicked = 0
        for rid in await self._discover_public_rooms():
            try:
                await self.client.kick(rid, target, reason=reason)
                kicked += 1
            except MatrixError:
                pass
        self.store.log_audit("kick", sender, target_mxid=target, room_id=room_id, details=reason)
        await self.client.send_message(room_id, f"👢 Kicked `{target}` from {kicked} rooms — {reason}", msgtype="m.notice")
        await self._log_to("server-logs", f"👢 `{target}` kicked by `{sender}`: {reason}")
        await self._log_to("bot-actions", f"`{sender}` ran `!kick {target}`: {reason}")

    async def cmd_ban(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can ban members.")
            return
        parts = args.strip().split()
        if not parts:
            await self.client.send_message(room_id, "Usage: `!ban @user [duration e.g. 1d|7d] [reason]`")
            return
        target = normalize_mxid(parts[0], self.client.domain)
        if not target:
            await self.client.send_message(room_id, "Invalid Matrix user.")
            return
        if await self._caller_power(room_id, target) >= power:
            await self.client.send_message(room_id, "You cannot ban someone with equal or higher role.")
            return
        secs = parse_duration(parts[1]) if len(parts) > 1 else None
        if secs is not None:
            reason = " ".join(parts[2:]).strip()[:400] or "Temporarily banned"
            expires_at = time.time() + secs
            self.store.add_timed_action("ban", target, sender, reason, expires_at)
            until_txt = f"until {fmt_ts(expires_at)}"
        else:
            if power < 75:
                await self.client.send_message(room_id, "Moderators must specify a duration (e.g. `1d` or `7d`). Permanent bans require Raye Team.")
                return
            reason = " ".join(parts[1:]).strip()[:400] or "Banned from Raye Community"
            until_txt = "permanently"

        banned = 0
        for rid in await self._discover_public_rooms():
            try:
                await self.client.ban(rid, target, reason=reason)
                banned += 1
            except MatrixError:
                pass
        self.store.log_audit("ban", sender, target_mxid=target, room_id=room_id, details=f"{until_txt}: {reason}")
        await self.client.send_message(room_id, f"🔨 Banned `{target}` {until_txt} across {banned} rooms — {reason}", msgtype="m.notice")
        await self._log_to("server-logs", f"🔨 `{target}` banned {until_txt} by `{sender}`: {reason}")
        await self._log_to("bot-actions", f"`{sender}` ran `!ban {target}` ({until_txt}): {reason}")

    async def cmd_unban(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can unban members.")
            return
        target = normalize_mxid(args, self.client.domain)
        if not target:
            await self.client.send_message(room_id, "Usage: `!unban @user`")
            return
        self.store.deactivate_timed_action("ban", target)
        unbanned = 0
        for rid in await self._discover_public_rooms():
            try:
                await self.client.unban(rid, target, reason=f"Unbanned by {sender}")
                unbanned += 1
            except MatrixError:
                pass
        self.store.log_audit("unban", sender, target_mxid=target, room_id=room_id)
        await self.client.send_message(room_id, f"✅ Unbanned `{target}` across {unbanned} rooms.", msgtype="m.notice")
        await self._log_to("server-logs", f"✅ `{target}` unbanned by `{sender}`.")
        await self._log_to("bot-actions", f"`{sender}` ran `!unban {target}`.")

    async def cmd_purge(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can purge messages.")
            return
        try:
            count = int(args.strip())
        except ValueError:
            await self.client.send_message(room_id, "Usage: `!purge <1..50>`")
            return
        if not (1 <= count <= 50):
            await self.client.send_message(room_id, "Purge count must be between 1 and 50.")
            return
        events = await self.client.room_messages(room_id, limit=count + 5)
        redacted = 0
        for ev in events:
            if ev.get("type") != "m.room.message":
                continue
            eid = ev.get("event_id")
            if not eid:
                continue
            try:
                await self.client.redact(room_id, eid, reason=f"Purged by {sender}")
                redacted += 1
            except MatrixError:
                pass
            if redacted >= count:
                break
        self.store.log_audit("purge", sender, room_id=room_id, details=f"redacted {redacted} messages")
        await self._log_to("bot-actions", f"`{sender}` purged {redacted} messages in `{room_id}`.")

    async def cmd_lock(self, room_id: str, sender: str, power: int, locked: bool, reason: str = "") -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can lock or unlock rooms.")
            return
        levels = await self.client.get_state(room_id, "m.room.power_levels")
        if not isinstance(levels, dict):
            return
        levels["events_default"] = 50 if locked else 0
        await self.client.put_state(room_id, "m.room.power_levels", levels)
        if locked:
            msg = f"🔒 Room locked by `{sender}`" + (f" — {reason.strip()}" if reason.strip() else ".")
        else:
            msg = f"🔓 Room unlocked by `{sender}`."
        await self.client.send_message(room_id, msg, msgtype="m.notice")
        await self._log_to("bot-actions", f"`{sender}` {'locked' if locked else 'unlocked'} `{room_id}`.")

    async def cmd_announce(self, room_id: str, sender: str, power: int, args: str) -> None:
        if power < 75:
            await self.client.send_message(room_id, "Only Raye Team can publish official announcements.")
            return
        parts = args.strip().split(None, 1)
        if len(parts) < 2:
            await self.client.send_message(room_id, "Usage: `!announce <#room-alias> <message>`")
            return
        alias = parts[0].lstrip("#").split(":", 1)[0]
        target_rid = self.room_ids.get(alias) or await self.client.resolve_alias(alias)
        if not target_rid:
            await self.client.send_message(room_id, f"Could not find room `#{alias}:{self.client.domain}`.")
            return
        await self.client.send_message(target_rid, parts[1].strip())
        await self.client.send_message(room_id, f"📢 Published to `#{alias}:{self.client.domain}`.", msgtype="m.notice")
        await self._log_to("bot-actions", f"`{sender}` published an announcement to `#{alias}`.")

    async def cmd_whois(self, room_id: str, power: int, args: str) -> None:
        if power < 50:
            await self.client.send_message(room_id, "Only moderators and Raye Team can run `!whois`.")
            return
        target = normalize_mxid(args, self.client.domain)
        if not target:
            await self.client.send_message(room_id, "Usage: `!whois @user`")
            return
        warns = self.store.get_warnings(target)
        actions = self.store.active_actions_for(target)
        tickets = self.store.list_user_tickets(target)
        pl = await self._caller_power(room_id, target)
        lines = [
            f"### Whois `{target}`",
            f"- **Matrix Power Level:** `{pl}`",
            f"- **Warnings:** `{len(warns)}`",
            f"- **Active timed actions:** " + (
                ", ".join(f"{a['kind']} until {fmt_ts(a['expires_at'])}" for a in actions) if actions else "none"
            ),
            f"- **Recent tickets:** " + (
                ", ".join(f"#{t['id']} ({t['status']})" for t in tickets[:5]) if tickets else "none"
            ),
        ]
        await self.client.send_message(room_id, "\n".join(lines), msgtype="m.notice")

    async def cmd_stats(self, room_id: str) -> None:
        space_rid = self.room_ids.get("raye-linux")
        members_count = 0
        if space_rid:
            try:
                members_count = len(await self.client.joined_members(space_rid))
            except Exception:
                pass
        open_tickets = len(self.store.list_tickets("open"))
        pub_rooms = len(await self._discover_public_rooms())
        await self.client.send_message(
            room_id,
            f"### Raye Community Stats\n- **Members in `#raye-linux`:** {members_count}\n"
            f"- **Public rooms:** {pub_rooms}\n- **Open support tickets:** {open_tickets}",
            msgtype="m.notice",
        )

    async def cmd_sync_roles(self, room_id: str, sender: str, power: int) -> None:
        if power < 75:
            await self.client.send_message(room_id, "Only Raye Team can trigger `!sync-roles`.")
            return
        if not self.rooms_script or not self.rooms_script.exists() or not self.admin_token:
            await self.client.send_message(room_id, "Role sync script or admin token is not configured on this bot.")
            return
        env = dict(os.environ, RAYE_MATRIX_ADMIN_TOKEN=self.admin_token,
                   RAYE_MATRIX_STAFF_TOKEN=self.client.access_token)
        proc = await asyncio.create_subprocess_exec(
            "python3", str(self.rooms_script), "sync",
            "--homeserver", self.client.homeserver,
            "--domain", self.client.domain,
            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        _, stderr = await proc.communicate()
        if proc.returncode == 0:
            await self.client.send_message(room_id, "✅ Matrix roles and private rooms synchronized with Raye Account.", msgtype="m.notice")
            await self._log_to("bot-actions", f"`{sender}` ran `!sync-roles` (ok).")
        else:
            err = stderr.decode("utf-8", errors="replace").strip()[:300]
            await self.client.send_message(room_id, f"❌ Role sync failed: `{err}`")

    async def cmd_help(self, room_id: str, power: int) -> None:
        lines = [
            "### Raye Community Bot Commands",
            "",
            "**Everyone:**",
            "- `!ticket [help|bug|appeal|press|team] <subject>` — Open a private support ticket",
            "- `!close [reason]` — Close your current support ticket",
            "- `!stats` — Show Raye Community statistics",
        ]
        if power >= 50:
            lines.extend([
                "",
                "**Moderators & Staff:**",
                "- `!claim` · `!priority low|normal|high|urgent` · `!add @user` · `!remove @user` · `!reopen` · `!tickets`",
                "- `!warn @user <reason>` · `!warnings @user`",
                "- `!mute @user <duration> [reason]` · `!unmute @user`",
                "- `!kick @user [reason]` · `!ban @user [duration] [reason]` · `!unban @user`",
                "- `!purge <1..50>` · `!lock [reason]` · `!unlock` · `!whois @user`",
            ])
        if power >= 75:
            lines.extend([
                "",
                "**Raye Team:**",
                "- `!announce <#room> <message>` · `!sync-roles`",
            ])
        await self.client.send_message(room_id, "\n".join(lines), msgtype="m.notice")

    # ------------------------------------------------------------------ dispatch & timers

    async def process_due_timers(self, now: float | None = None) -> int:
        due = self.store.due_timed_actions(now=now)
        handled = 0
        for act in due:
            kind = act["kind"]
            target = act["target_mxid"]
            if kind == "mute":
                await self._set_user_power_in_public_rooms(target, None)
                await self._log_to("server-logs", f"🔊 Timed mute expired for `{target}`.")
            elif kind == "ban":
                for rid in await self._discover_public_rooms():
                    try:
                        await self.client.unban(rid, target, reason="Temporary ban expired")
                    except MatrixError:
                        pass
                await self._log_to("server-logs", f"✅ Timed ban expired for `{target}`.")
            self.store.mark_timed_action_done(act["id"])
            handled += 1
        return handled

    async def handle_sync(self, data: dict[str, Any], *, is_initial: bool) -> None:
        rooms = data.get("rooms") or {}
        for room_id, inv in (rooms.get("invite") or {}).items():
            events = (inv.get("invite_state") or {}).get("events") or []
            inviter = next((e.get("sender", "") for e in events if e.get("type") == "m.room.member"), "")
            if inviter.endswith(f":{self.client.domain}"):
                try:
                    await self.client.join(room_id)
                except Exception:
                    pass

        if is_initial:
            return

        space_rid = self.room_ids.get("raye-linux")
        for room_id, rdata in (rooms.get("join") or {}).items():
            for event in (rdata.get("timeline") or {}).get("events") or []:
                etype = event.get("type")
                if etype == "m.room.member" and room_id == space_rid:
                    await self._handle_membership_audit(event)
                elif etype == "m.room.power_levels":
                    await self._handle_power_levels_sync(room_id, event)
                elif etype == "m.room.message":
                    await self.handle_message(room_id, event)

    async def _handle_power_levels_sync(self, source_room_id: str, event: dict[str, Any]) -> None:
        """When an owner/admin changes a user's role in one room, sync it across all rooms."""
        if self._propagating_roles:
            return
        sender = event.get("sender", "")
        if not sender or sender == self.client.user_id or sender.startswith("@provisioner:") or sender.startswith("@raye-admin:"):
            return
        new_users = dict((event.get("content") or {}).get("users") or {})
        old_users = dict(((event.get("unsigned") or {}).get("prev_content") or {}).get("users") or {})
        changed: list[tuple[str, int | None]] = []
        for uid in set(new_users) | set(old_users):
            if uid == self.client.user_id or uid.startswith("@provisioner:") or uid.startswith("@raye-admin:") or uid.startswith("@raye-assistant:"):
                continue
            old_pl = old_users.get(uid)
            new_pl = new_users.get(uid)
            if int(new_pl or 0) > int(old_pl or 0) and not _may_spread_raise(sender):
                continue
            if old_pl != new_pl:
                changed.append((uid, int(new_pl) if new_pl is not None else None))
        if not changed:
            return
        self._propagating_roles = True
        try:
            actor = self.admin_client or self.client
            try:
                all_rooms = set(await actor.joined_rooms())
            except Exception:
                all_rooms = set(await self._discover_public_rooms())
                for rid in self.room_ids.values():
                    all_rooms.add(rid)
            all_rooms.discard(source_room_id)
            # Map private room IDs -> minimum power level required to remain in them
            private_min_pl: dict[str, int] = {}
            group_min = {"staff": 70, "mod": 50, "dev-mod": 40, "beta-dev": 40, "team": 25, "beta": 10}
            try:
                from tools import matrix_rooms as _mr  # type: ignore
                cats = getattr(_mr, "CATEGORIES", ())
            except Exception:
                cats = ()
            if not cats:
                # Fallback static mapping of private aliases
                alias_groups = {
                    "team-chat": "team", "team-commands": "staff", "moderation": "mod",
                    "server-logs": "staff", "bot-actions": "staff", "ticket-logs": "staff",
                    "bug-review": "dev-mod", "staff-space": "staff", "logs-space": "staff",
                    "tickets-space": "staff", "beta-space": "beta", "beta-chat": "beta",
                    "beta-bugs": "beta", "beta-dev": "beta-dev",
                }
                for alias, grp in alias_groups.items():
                    rid = self.room_ids.get(alias) or await actor.resolve_alias(alias)
                    if rid:
                        private_min_pl[rid] = group_min[grp]
            for uid, new_pl in changed:
                eff_pl = int(new_pl) if new_pl is not None else 0
                synced = 0
                invited = 0
                kicked = 0
                for rid in all_rooms:
                    try:
                        levels = await actor.get_state(rid, "m.room.power_levels")
                        if not isinstance(levels, dict):
                            continue
                        users = dict(levels.get("users") or {})
                        pl_changed = False
                        if eff_pl == 0:
                            if uid in users:
                                users.pop(uid, None)
                                pl_changed = True
                        else:
                            if users.get(uid) != eff_pl:
                                users[uid] = eff_pl
                                pl_changed = True
                        if pl_changed:
                            levels["users"] = users
                            await actor.put_state(rid, "m.room.power_levels", levels)
                            synced += 1
                        min_req = private_min_pl.get(rid)
                        if min_req is not None:
                            try:
                                members = await actor.joined_members(rid)
                                if eff_pl >= min_req and uid not in members:
                                    await actor.invite(rid, uid)
                                    invited += 1
                                elif eff_pl < min_req and uid in members:
                                    await actor.kick(rid, uid, reason="Role updated")
                                    kicked += 1
                            except Exception:
                                pass
                    except Exception:
                        pass
                if synced > 0 or invited > 0 or kicked > 0:
                    parts = [f"synced across {synced} channel(s)"]
                    if invited:
                        parts.append(f"+{invited} private invite(s)")
                    if kicked:
                        parts.append(f"-{kicked} private removal(s)")
                    await self._log_to(
                        "server-logs",
                        f"🛡️ Role change for `{uid}` (PL `{eff_pl}`) by `{sender}`: " + ", ".join(parts) + ".",
                    )
        finally:
            self._propagating_roles = False

    async def _check_automod(self, room_id: str, sender: str, body: str, event_id: str) -> bool:
        """Return True if Auto-Mod intervened and the message should be ignored."""
        if not event_id or sender.startswith("@raye-assistant:") or sender.startswith("@provisioner:"):
            return False
        power = await self._caller_power(room_id, sender)
        if power >= 50:
            return False

        reason = None
        low = body.lower()

        # 1. Anti-mass mention (@room, @everyone, @here)
        if any(tok in low for tok in ("@room", "@everyone", "@here")):
            reason = "Unauthorized @everyone / @here mention"

        # 2. Anti-external invite / phishing links (allow discord.gg/rayelinux)
        if not reason:
            invite_match = re.search(r"(?:discord\.gg|discord\.com/invite|t\.me)/([a-z0-9_-]+)", low)
            if invite_match and invite_match.group(1) != "rayelinux":
                reason = "Unauthorized external invite link"

        # 3. Anti-flood (> 6 messages in 5 seconds)
        now = time.time()
        bucket = [ts for ts in self._recent_msgs.get(sender, []) if now - ts <= 5.0]
        bucket.append(now)
        self._recent_msgs[sender] = bucket
        if not reason and len(bucket) > 6:
            reason = "Message flooding / spam"

        if not reason:
            return False

        try:
            await self.client.redact(room_id, event_id, reason=f"Auto-Mod: {reason}")
        except Exception:
            pass

        strikes = self._automod_strikes.get(sender, 0) + 1
        self._automod_strikes[sender] = strikes
        await self._log_to("bot-actions", f"🤖 Auto-Mod removed a message from `{sender}`: {reason} (strike {strikes}).")

        if strikes >= 2 and reason == "Message flooding / spam":
            self._automod_strikes[sender] = 0
            await self._set_user_power_in_public_rooms(sender, -1)
            self.store.add_timed_action("mute", sender, time.time() + 300, "Auto-Mod: repeated spam")
            await self._log_to("server-logs", f"🔇 Auto-Mod muted `{sender}` for 5m (repeated spam).")
            await self.client.send_message(room_id, f"⚠️ `{sender}` was muted for 5 minutes by Auto-Mod (spam).")
        else:
            await self.client.send_message(room_id, f"⚠️ Auto-Mod removed a message from `{sender}`: {reason}.")
        return True

    async def _handle_membership_audit(self, event: dict[str, Any]) -> None:
        state_key = event.get("state_key", "")
        sender = event.get("sender", "")
        membership = (event.get("content") or {}).get("membership", "")
        prev = ((event.get("unsigned") or {}).get("prev_content") or {}).get("membership", "")
        if membership == prev or not state_key:
            return
        if membership == "join":
            display = (event.get("content") or {}).get("displayname") or state_key.split(":")[0].lstrip("@")
            await self._log_to("server-logs", f"➕ `{state_key}` joined Raye Community.")
            if not state_key.startswith("@raye-staff:") and not state_key.startswith("@raye-assistant:") and not state_key.startswith("@provisioner:"):
                await self._log_to(
                    "welcome",
                    f"👋 Welcome **{display}** to Raye Community! Feel free to say hi in `#general` or `#general-fr`.",
                )
        elif membership == "leave":
            if sender != state_key:
                reason = (event.get("content") or {}).get("reason", "")
                await self._log_to("server-logs", f"👢 `{state_key}` was kicked by `{sender}`" + (f": {reason}" if reason else "."))
            else:
                await self._log_to("server-logs", f"➖ `{state_key}` left Raye Community.")
        elif membership == "ban":
            reason = (event.get("content") or {}).get("reason", "")
            await self._log_to("server-logs", f"🔨 `{state_key}` was banned by `{sender}`" + (f": {reason}" if reason else "."))

    async def handle_message(self, room_id: str, event: dict[str, Any]) -> None:
        sender = event.get("sender", "")
        if not sender or sender == self.client.user_id or not sender.endswith(f":{self.client.domain}"):
            return
        content = event.get("content") or {}
        if content.get("msgtype") != "m.text":
            return
        body = str(content.get("body") or "").strip()
        event_id = event.get("event_id", "")
        if await self._check_automod(room_id, sender, body, event_id):
            return
        if not body.startswith("!"):
            return
        parts = body.split(None, 1)
        cmd = parts[0].lower()
        args = parts[1] if len(parts) > 1 else ""

        power = await self._caller_power(room_id, sender)
        try:
            if cmd == "!ticket":
                await self.cmd_ticket(room_id, sender, args, event_id)
            elif cmd == "!claim":
                await self.cmd_claim(room_id, sender, power)
            elif cmd == "!priority":
                await self.cmd_priority(room_id, sender, power, args)
            elif cmd == "!add":
                await self.cmd_ticket_member(room_id, sender, power, args, add=True)
            elif cmd == "!remove":
                await self.cmd_ticket_member(room_id, sender, power, args, add=False)
            elif cmd == "!close":
                await self.cmd_close(room_id, sender, power, args)
            elif cmd == "!reopen":
                await self.cmd_reopen(room_id, sender, power)
            elif cmd == "!tickets":
                await self.cmd_tickets(room_id, power)
            elif cmd == "!warn":
                await self.cmd_warn(room_id, sender, power, args)
            elif cmd == "!warnings":
                await self.cmd_warnings(room_id, power, args)
            elif cmd == "!mute":
                await self.cmd_mute(room_id, sender, power, args)
            elif cmd == "!unmute":
                await self.cmd_unmute(room_id, sender, power, args)
            elif cmd == "!kick":
                await self.cmd_kick(room_id, sender, power, args)
            elif cmd == "!ban":
                await self.cmd_ban(room_id, sender, power, args)
            elif cmd == "!unban":
                await self.cmd_unban(room_id, sender, power, args)
            elif cmd == "!purge":
                await self.cmd_purge(room_id, sender, power, args)
            elif cmd == "!lock":
                await self.cmd_lock(room_id, sender, power, True, args)
            elif cmd == "!unlock":
                await self.cmd_lock(room_id, sender, power, False)
            elif cmd == "!announce":
                await self.cmd_announce(room_id, sender, power, args)
            elif cmd == "!whois":
                await self.cmd_whois(room_id, power, args)
            elif cmd == "!stats":
                await self.cmd_stats(room_id)
            elif cmd == "!sync-roles":
                await self.cmd_sync_roles(room_id, sender, power)
            elif cmd == "!help":
                await self.cmd_help(room_id, power)
        except Exception as exc:
            LOG.exception("Command %s failed: %s", cmd, exc)
            await self.client.send_message(room_id, f"Command `{cmd}` failed: {type(exc).__name__}")


def _read_secret(env_var: str, cred_name: str | None = None) -> str | None:
    if val := os.environ.get(env_var, "").strip():
        return val
    cred_dir = os.environ.get("CREDENTIALS_DIRECTORY")
    if cred_dir and cred_name:
        p = Path(cred_dir) / cred_name
        if p.exists():
            return p.read_text(encoding="utf-8").strip() or None
    return None


async def run() -> None:
    import aiohttp
    homeserver = os.environ.get("RAYE_MATRIX_HOMESERVER", "http://127.0.0.1:8008").rstrip("/")
    domain = os.environ.get("RAYE_MATRIX_DOMAIN", "rayelinux.com")
    localpart = os.environ.get("RAYE_STAFF_LOCALPART", "raye-staff")
    state_dir = Path(os.environ.get("STATE_DIRECTORY", "/var/lib/raye-matrix-staff"))
    access_token = _read_secret("RAYE_MATRIX_BOT_TOKEN", "matrix-staff-token")
    jwt_seed = _read_secret("RAYE_COMMUNITY_MATRIX_SEED", "matrix-jwt-seed")
    admin_token = _read_secret("RAYE_MATRIX_ADMIN_TOKEN", "matrix-admin-token")
    rooms_script = Path(os.environ.get("RAYE_MATRIX_ROOMS_SCRIPT", "/opt/raye/community/tools/matrix-rooms.py"))
    assistant_mxid = f"@{os.environ.get('RAYE_ASSISTANT_LOCALPART', 'raye-assistant')}:{domain}"

    store = BotStore(state_dir / "staff.db")
    async with aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=60)) as session:
        if not access_token:
            cached = store.kv_get("access_token")
            if cached:
                client = MatrixClient(homeserver, domain, cached, session=session)
                try:
                    await client.whoami()
                except Exception:
                    cached = None
            if not cached:
                if not jwt_seed:
                    raise RuntimeError("Set RAYE_MATRIX_BOT_TOKEN or RAYE_COMMUNITY_MATRIX_SEED")
                client = await MatrixClient.login_with_jwt(
                    homeserver, domain, jwt_seed, localpart, "Raye Staff Bot", session=session,
                )
                store.kv_set("access_token", client.access_token)
        else:
            client = MatrixClient(homeserver, domain, access_token, session=session)
            await client.whoami()

        try:
            await client.set_displayname("Raye Staff")
            logo_path = Path(__file__).resolve().parent.parent / "web" / "logo.png"
            if logo_path.is_file():
                mxc = await client.upload_media(logo_path.read_bytes(), "image/png", "raye-logo.png")
                await client.set_avatar_url(mxc)
            await client.set_presence("online", "Tickets (!ticket) & Staff Tools (!help)")
        except Exception as exc:
            LOG.warning("Could not set staff bot profile/presence: %s", exc)

        bot = StaffBot(
            client,
            store,
            assistant_mxid=assistant_mxid,
            rooms_script=rooms_script,
            admin_token=admin_token,
        )
        await bot.refresh_rooms()
        LOG.info("Raye Staff Matrix bot ready as %s", client.user_id)

        async def timer_worker() -> None:
            role_sync_ticks = 0
            while True:
                await asyncio.sleep(30)
                try:
                    await bot.process_due_timers()
                except Exception as exc:
                    LOG.warning("Timed moderation worker error: %s", exc)
                role_sync_ticks += 1
                if role_sync_ticks >= 4 and rooms_script.exists() and admin_token:
                    role_sync_ticks = 0
                    try:
                        await asyncio.to_thread(
                            subprocess.run,
                            [
                                "python3", "-E", "-s", "-B", str(rooms_script),
                                "sync", "--homeserver", homeserver, "--domain", domain,
                            ],
                            env={**os.environ, "RAYE_MATRIX_ADMIN_TOKEN": admin_token,
                                 "RAYE_MATRIX_STAFF_TOKEN": client.access_token},
                            capture_output=True,
                            timeout=45,
                            check=False,
                        )
                    except Exception as exc:
                        LOG.warning("Periodic automatic staff role sync error: %s", exc)

        timer_task = asyncio.create_task(timer_worker())
        try:
            await run_sync_loop(
                client,
                lambda: store.kv_get("sync_since"),
                lambda s: store.kv_set("sync_since", s),
                bot.handle_sync,
            )
        finally:
            timer_task.cancel()
    store.close()


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    try:
        asyncio.run(run())
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
