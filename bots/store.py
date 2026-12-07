"""SQLite state store for Raye Community Matrix bots (tickets, moderation, sync cursor)."""

from __future__ import annotations

import os
from pathlib import Path
import sqlite3
import time
from typing import Any


SCHEMA = """
CREATE TABLE IF NOT EXISTS kv (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tickets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    room_id TEXT NOT NULL UNIQUE,
    alias TEXT NOT NULL,
    category TEXT NOT NULL,
    subject TEXT NOT NULL,
    opener_mxid TEXT NOT NULL,
    claimed_by TEXT,
    priority TEXT NOT NULL DEFAULT 'normal',
    status TEXT NOT NULL DEFAULT 'open',
    created_at REAL NOT NULL,
    closed_at REAL,
    close_reason TEXT
);

CREATE TABLE IF NOT EXISTS warnings (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    target_mxid TEXT NOT NULL,
    actor_mxid TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS timed_actions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    target_mxid TEXT NOT NULL,
    actor_mxid TEXT NOT NULL,
    reason TEXT NOT NULL,
    expires_at REAL NOT NULL,
    active INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    action TEXT NOT NULL,
    actor_mxid TEXT NOT NULL,
    target_mxid TEXT,
    room_id TEXT,
    details TEXT,
    created_at REAL NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tickets_opener_status ON tickets(opener_mxid, status);
CREATE INDEX IF NOT EXISTS idx_warnings_target ON warnings(target_mxid);
CREATE INDEX IF NOT EXISTS idx_timed_active ON timed_actions(active, expires_at);
"""


class BotStore:
    def __init__(self, path: str | Path):
        self.path = Path(path)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.conn = sqlite3.connect(str(self.path))
        self.conn.row_factory = sqlite3.Row
        self.conn.execute("PRAGMA journal_mode=WAL")
        self.conn.execute("PRAGMA foreign_keys=ON")
        self.conn.executescript(SCHEMA)
        self.conn.commit()
        try:
            os.chmod(self.path, 0o600)
        except OSError:
            pass

    def close(self) -> None:
        self.conn.close()

    # -- kv --
    def kv_get(self, key: str) -> str | None:
        row = self.conn.execute("SELECT value FROM kv WHERE key = ?", (key,)).fetchone()
        return row["value"] if row else None

    def kv_set(self, key: str, value: str) -> None:
        self.conn.execute(
            "INSERT INTO kv(key, value) VALUES(?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        )
        self.conn.commit()

    # -- tickets --
    def count_open_tickets(self, opener_mxid: str) -> int:
        row = self.conn.execute(
            "SELECT count(*) AS n FROM tickets WHERE opener_mxid = ? AND status = 'open'",
            (opener_mxid,),
        ).fetchone()
        return int(row["n"])

    def next_ticket_number(self) -> int:
        row = self.conn.execute("SELECT coalesce(max(id), 0) + 1 AS n FROM tickets").fetchone()
        return int(row["n"])

    def create_ticket(self, room_id: str, alias: str, category: str, subject: str, opener_mxid: str,
                      now: float | None = None) -> dict[str, Any]:
        ts = time.time() if now is None else now
        cur = self.conn.execute(
            """INSERT INTO tickets(room_id, alias, category, subject, opener_mxid, created_at)
               VALUES(?, ?, ?, ?, ?, ?)""",
            (room_id, alias, category, subject, opener_mxid, ts),
        )
        self.conn.commit()
        return self.get_ticket_by_id(cur.lastrowid)  # type: ignore[return-value]

    def get_ticket_by_id(self, ticket_id: int) -> dict[str, Any] | None:
        row = self.conn.execute("SELECT * FROM tickets WHERE id = ?", (ticket_id,)).fetchone()
        return dict(row) if row else None

    def get_ticket_by_room(self, room_id: str) -> dict[str, Any] | None:
        row = self.conn.execute("SELECT * FROM tickets WHERE room_id = ?", (room_id,)).fetchone()
        return dict(row) if row else None

    def list_tickets(self, status: str = "open") -> list[dict[str, Any]]:
        rows = self.conn.execute(
            "SELECT * FROM tickets WHERE status = ? ORDER BY id ASC",
            (status,),
        ).fetchall()
        return [dict(r) for r in rows]

    def list_user_tickets(self, opener_mxid: str) -> list[dict[str, Any]]:
        rows = self.conn.execute(
            "SELECT * FROM tickets WHERE opener_mxid = ? ORDER BY id DESC LIMIT 10",
            (opener_mxid,),
        ).fetchall()
        return [dict(r) for r in rows]

    def claim_ticket(self, room_id: str, claimer_mxid: str) -> dict[str, Any] | None:
        self.conn.execute("UPDATE tickets SET claimed_by = ? WHERE room_id = ?", (claimer_mxid, room_id))
        self.conn.commit()
        return self.get_ticket_by_room(room_id)

    def set_ticket_priority(self, room_id: str, priority: str) -> dict[str, Any] | None:
        self.conn.execute("UPDATE tickets SET priority = ? WHERE room_id = ?", (priority, room_id))
        self.conn.commit()
        return self.get_ticket_by_room(room_id)

    def close_ticket(self, room_id: str, reason: str = "", now: float | None = None) -> dict[str, Any] | None:
        ts = time.time() if now is None else now
        self.conn.execute(
            "UPDATE tickets SET status = 'closed', closed_at = ?, close_reason = ? WHERE room_id = ?",
            (ts, reason, room_id),
        )
        self.conn.commit()
        return self.get_ticket_by_room(room_id)

    def reopen_ticket(self, room_id: str) -> dict[str, Any] | None:
        self.conn.execute(
            "UPDATE tickets SET status = 'open', closed_at = NULL, close_reason = NULL WHERE room_id = ?",
            (room_id,),
        )
        self.conn.commit()
        return self.get_ticket_by_room(room_id)

    # -- warnings --
    def add_warning(self, target_mxid: str, actor_mxid: str, reason: str,
                    now: float | None = None) -> int:
        ts = time.time() if now is None else now
        cur = self.conn.execute(
            "INSERT INTO warnings(target_mxid, actor_mxid, reason, created_at) VALUES(?, ?, ?, ?)",
            (target_mxid, actor_mxid, reason, ts),
        )
        self.conn.commit()
        return int(cur.lastrowid)

    def get_warnings(self, target_mxid: str) -> list[dict[str, Any]]:
        rows = self.conn.execute(
            "SELECT * FROM warnings WHERE target_mxid = ? ORDER BY id DESC LIMIT 20",
            (target_mxid,),
        ).fetchall()
        return [dict(r) for r in rows]

    # -- timed actions (mutes & temporary bans) --
    def add_timed_action(self, kind: str, target_mxid: str, actor_mxid: str, reason: str,
                         expires_at: float) -> int:
        # Deactivate previous active action of same kind for this target.
        self.conn.execute(
            "UPDATE timed_actions SET active = 0 WHERE kind = ? AND target_mxid = ? AND active = 1",
            (kind, target_mxid),
        )
        cur = self.conn.execute(
            """INSERT INTO timed_actions(kind, target_mxid, actor_mxid, reason, expires_at, active)
               VALUES(?, ?, ?, ?, ?, 1)""",
            (kind, target_mxid, actor_mxid, reason, expires_at),
        )
        self.conn.commit()
        return int(cur.lastrowid)

    def deactivate_timed_action(self, kind: str, target_mxid: str) -> None:
        self.conn.execute(
            "UPDATE timed_actions SET active = 0 WHERE kind = ? AND target_mxid = ? AND active = 1",
            (kind, target_mxid),
        )
        self.conn.commit()

    def due_timed_actions(self, now: float | None = None) -> list[dict[str, Any]]:
        ts = time.time() if now is None else now
        rows = self.conn.execute(
            "SELECT * FROM timed_actions WHERE active = 1 AND expires_at <= ? ORDER BY expires_at ASC",
            (ts,),
        ).fetchall()
        return [dict(r) for r in rows]

    def active_actions_for(self, target_mxid: str) -> list[dict[str, Any]]:
        rows = self.conn.execute(
            "SELECT * FROM timed_actions WHERE target_mxid = ? AND active = 1 ORDER BY expires_at ASC",
            (target_mxid,),
        ).fetchall()
        return [dict(r) for r in rows]

    def mark_timed_action_done(self, action_id: int) -> None:
        self.conn.execute("UPDATE timed_actions SET active = 0 WHERE id = ?", (action_id,))
        self.conn.commit()

    # -- audit log --
    def log_audit(self, action: str, actor_mxid: str, target_mxid: str | None = None,
                  room_id: str | None = None, details: str = "", now: float | None = None) -> None:
        ts = time.time() if now is None else now
        self.conn.execute(
            """INSERT INTO audit_log(action, actor_mxid, target_mxid, room_id, details, created_at)
               VALUES(?, ?, ?, ?, ?, ?)""",
            (action, actor_mxid, target_mxid, room_id, details, ts),
        )
        self.conn.commit()
