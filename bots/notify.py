"""CLI/helper to send formatted Raye Site notices (bugs, team applications, roadmap) to Matrix rooms."""

from __future__ import annotations

import argparse
import asyncio
import os
import sys

from .matrix_client import MatrixClient


async def send_room_notice(
    homeserver: str,
    domain: str,
    token: str,
    room_alias: str,
    message: str,
    *,
    msgtype: str = "m.notice",
) -> str:
    client = MatrixClient(homeserver, domain, token)
    try:
        rid = await client.resolve_alias(room_alias)
        if not rid:
            raise RuntimeError(f"Room #{room_alias}:{domain} not found")
        return await client.send_message(rid, message, msgtype=msgtype)
    finally:
        await client.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--homeserver", default=os.environ.get("RAYE_MATRIX_HOMESERVER", "http://127.0.0.1:8008"))
    parser.add_argument("--domain", default=os.environ.get("RAYE_MATRIX_DOMAIN", "rayelinux.com"))
    parser.add_argument("--room", required=True, help="Room alias without # or :domain (e.g. bug-review, team, announcements)")
    parser.add_argument("--message", help="Markdown message (or read from stdin if omitted)")
    parser.add_argument("--text", action="store_true", help="Send as m.text instead of m.notice")
    args = parser.parse_args()

    token = os.environ.get("RAYE_MATRIX_BOT_TOKEN", "").strip()
    if not token:
        parser.exit(2, "RAYE_MATRIX_BOT_TOKEN is required\n")
    body = args.message if args.message is not None else sys.stdin.read().strip()
    if not body:
        parser.exit(2, "Empty message\n")

    event_id = asyncio.run(send_room_notice(
        args.homeserver,
        args.domain,
        token,
        args.room,
        body,
        msgtype="m.text" if args.text else "m.notice",
    ))
    print(event_id)


if __name__ == "__main__":
    main()
