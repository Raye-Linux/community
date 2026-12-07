"""Lightweight async Matrix Client-Server v3 client (stdlib + aiohttp)."""

from __future__ import annotations

import asyncio
import base64
import html as html_lib
import json
import logging
import re
import time
import urllib.parse
import uuid
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    import aiohttp

LOG = logging.getLogger(__name__)

_LINK_RE = re.compile(r"(https://[^\s<>\)\]]+)")
_BOLD_RE = re.compile(r"\*\*(.+?)\*\*")
_ITALIC_RE = re.compile(r"(?<!\*)\*([^*\n]+?)\*(?!\*)")
_CODE_RE = re.compile(r"`([^`\n]+)`")


def _inline_md(text: str) -> str:
    escaped = html_lib.escape(text, quote=False)
    tokens: list[str] = []

    def stash_code(match: re.Match[str]) -> str:
        tokens.append(f"<code>{match.group(1)}</code>")
        return f"\x00CODE{len(tokens) - 1}\x00"

    escaped = _CODE_RE.sub(stash_code, escaped)
    escaped = _BOLD_RE.sub(r"<strong>\1</strong>", escaped)
    escaped = _ITALIC_RE.sub(r"<em>\1</em>", escaped)
    escaped = _LINK_RE.sub(lambda m: f'<a href="{m.group(1)}">{m.group(1)}</a>', escaped)
    for idx, code in enumerate(tokens):
        escaped = escaped.replace(f"\x00CODE{idx}\x00", code)
    return escaped


def markdown_to_html(text: str) -> str:
    """Convert common Markdown (headings, bold, italic, code, lists, links) to safe Matrix HTML."""
    lines = text.splitlines()
    out: list[str] = []
    in_code = False
    code_buf: list[str] = []
    in_list = False

    def close_list() -> None:
        nonlocal in_list
        if in_list:
            out.append("</ul>")
            in_list = False

    for line in lines:
        stripped = line.strip()
        if stripped.startswith("```"):
            close_list()
            if in_code:
                out.append("<pre><code>" + html_lib.escape("\n".join(code_buf)) + "</code></pre>")
                code_buf.clear()
                in_code = False
            else:
                in_code = True
            continue
        if in_code:
            code_buf.append(line)
            continue
        if not stripped:
            close_list()
            continue
        if stripped.startswith("### "):
            close_list()
            out.append(f"<h4>{_inline_md(stripped[4:])}</h4>")
        elif stripped.startswith("## "):
            close_list()
            out.append(f"<h3>{_inline_md(stripped[3:])}</h3>")
        elif stripped.startswith("# "):
            close_list()
            out.append(f"<h2>{_inline_md(stripped[2:])}</h2>")
        elif stripped.startswith("- ") or stripped.startswith("* "):
            if not in_list:
                out.append("<ul>")
                in_list = True
            out.append(f"<li>{_inline_md(stripped[2:])}</li>")
        else:
            close_list()
            out.append(f"<p>{_inline_md(line)}</p>")

    if in_code:
        out.append("<pre><code>" + html_lib.escape("\n".join(code_buf)) + "</code></pre>")
    close_list()
    return "\n".join(out) or f"<p>{html_lib.escape(text)}</p>"


def _b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def sign_matrix_jwt(seed_b64: str, localpart: str, *, issuer: str = "raye-community",
                    audience: str = "raye-matrix", ttl_secs: int = 120) -> str:
    """Create an EdDSA JWT accepted by Tuwunel's `org.matrix.login.jwt`."""
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    padded = seed_b64.strip() + "=" * (-len(seed_b64.strip()) % 4)
    seed = base64.urlsafe_b64decode(padded)
    if len(seed) != 32:
        raise ValueError("RAYE_COMMUNITY_MATRIX_SEED must decode to 32 bytes")
    key = Ed25519PrivateKey.from_private_bytes(seed)
    now = int(time.time())
    head = _b64url(json.dumps({"alg": "EdDSA", "typ": "JWT"}, separators=(",", ":")).encode())
    body = _b64url(json.dumps({
        "iss": issuer, "aud": audience, "sub": localpart, "iat": now, "exp": now + ttl_secs,
    }, separators=(",", ":")).encode())
    signed = f"{head}.{body}"
    sig = _b64url(key.sign(signed.encode("ascii")))
    return f"{signed}.{sig}"


class MatrixError(RuntimeError):
    def __init__(self, status: int, path: str, body: str = ""):
        self.status = status
        self.path = path
        self.body = body
        super().__init__(f"Matrix HTTP {status} on {path}: {body[:200]}")


class MatrixClient:
    """Async Matrix Client-Server v3 helper."""

    def __init__(self, homeserver: str, domain: str, access_token: str,
                 session: Any = None):
        import aiohttp
        self.homeserver = homeserver.rstrip("/")
        self.domain = domain
        self.access_token = access_token
        self._owns_session = session is None
        self.session = session or aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=60))
        self.user_id: str = ""

    async def close(self) -> None:
        if self._owns_session and not self.session.closed:
            await self.session.close()

    @classmethod
    async def login_with_jwt(
        cls,
        homeserver: str,
        domain: str,
        seed_b64: str,
        localpart: str,
        device_name: str,
        session: Any = None,
    ) -> "MatrixClient":
        import aiohttp
        own = session is None
        sess = session or aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=60))
        try:
            jwt_token = sign_matrix_jwt(seed_b64, localpart)
            url = homeserver.rstrip("/") + "/_matrix/client/v3/login"
            payload = {
                "type": "org.matrix.login.jwt",
                "token": jwt_token,
                "initial_device_display_name": device_name,
            }
            async with sess.post(url, json=payload, allow_redirects=False) as resp:
                data = await resp.json(content_type=None)
                if resp.status != 200 or not data.get("access_token"):
                    raise MatrixError(resp.status, "/login", str(data))
            client = cls(homeserver, domain, data["access_token"], session=sess)
            client._owns_session = own
            client.user_id = data.get("user_id", f"@{localpart}:{domain}")
            return client
        except Exception:
            if own and not sess.closed:
                await sess.close()
            raise

    def _headers(self, extra: dict[str, str] | None = None) -> dict[str, str]:
        headers = {"Authorization": f"Bearer {self.access_token}"}
        if extra:
            headers.update(extra)
        return headers

    async def request(
        self,
        method: str,
        path: str,
        *,
        data: Any = None,
        params: dict[str, Any] | None = None,
        timeout: float = 30.0,
        allow_404: bool = False,
    ) -> Any:
        import aiohttp
        url = self.homeserver + path
        kwargs: dict[str, Any] = {
            "headers": self._headers(),
            "params": params,
            "timeout": aiohttp.ClientTimeout(total=timeout),
            "allow_redirects": False,
        }
        if data is not None:
            kwargs["json"] = data
        async with self.session.request(method, url, **kwargs) as resp:
            if allow_404 and resp.status == 404:
                return None
            text = await resp.text()
            if resp.status >= 400:
                raise MatrixError(resp.status, path, text)
            return json.loads(text) if text.strip() else {}

    async def whoami(self) -> str:
        res = await self.request("GET", "/_matrix/client/v3/account/whoami")
        self.user_id = res["user_id"]
        return self.user_id

    async def set_displayname(self, displayname: str) -> None:
        uid = urllib.parse.quote(self.user_id, safe="")
        await self.request("PUT", f"/_matrix/client/v3/profile/{uid}/displayname",
                           data={"displayname": displayname})

    async def set_avatar_url(self, mxc_url: str) -> None:
        uid = urllib.parse.quote(self.user_id, safe="")
        await self.request("PUT", f"/_matrix/client/v3/profile/{uid}/avatar_url",
                           data={"avatar_url": mxc_url})

    async def set_presence(self, presence: str = "online", status_msg: str = "") -> None:
        uid = urllib.parse.quote(self.user_id, safe="")
        body: dict[str, Any] = {"presence": presence}
        if status_msg:
            body["status_msg"] = status_msg
        await self.request("PUT", f"/_matrix/client/v3/presence/{uid}/status", data=body)

    async def sync(self, since: str | None = None, timeout_ms: int = 25000) -> dict[str, Any]:
        params: dict[str, Any] = {"timeout": str(timeout_ms)}
        if since:
            params["since"] = since
        return await self.request(
            "GET",
            "/_matrix/client/v3/sync",
            params=params,
            timeout=(timeout_ms / 1000.0) + 20.0,
        )

    async def resolve_alias(self, alias: str) -> str | None:
        full = alias if alias.startswith("#") else f"#{alias}:{self.domain}"
        enc = urllib.parse.quote(full, safe="")
        res = await self.request("GET", f"/_matrix/client/v3/directory/room/{enc}", allow_404=True)
        return res.get("room_id") if isinstance(res, dict) else None

    async def join(self, room_id_or_alias: str) -> str:
        enc = urllib.parse.quote(room_id_or_alias, safe="")
        res = await self.request("POST", f"/_matrix/client/v3/join/{enc}", data={})
        return res["room_id"]

    async def create_room(self, payload: dict[str, Any]) -> str:
        res = await self.request("POST", "/_matrix/client/v3/createRoom", data=payload)
        return res["room_id"]

    async def invite(self, room_id: str, user_id: str) -> None:
        enc = urllib.parse.quote(room_id, safe="")
        await self.request("POST", f"/_matrix/client/v3/rooms/{enc}/invite", data={"user_id": user_id})

    async def kick(self, room_id: str, user_id: str, reason: str = "") -> None:
        enc = urllib.parse.quote(room_id, safe="")
        body: dict[str, str] = {"user_id": user_id}
        if reason:
            body["reason"] = reason
        await self.request("POST", f"/_matrix/client/v3/rooms/{enc}/kick", data=body)

    async def ban(self, room_id: str, user_id: str, reason: str = "") -> None:
        enc = urllib.parse.quote(room_id, safe="")
        body: dict[str, str] = {"user_id": user_id}
        if reason:
            body["reason"] = reason
        await self.request("POST", f"/_matrix/client/v3/rooms/{enc}/ban", data=body)

    async def unban(self, room_id: str, user_id: str, reason: str = "") -> None:
        enc = urllib.parse.quote(room_id, safe="")
        body: dict[str, str] = {"user_id": user_id}
        if reason:
            body["reason"] = reason
        await self.request("POST", f"/_matrix/client/v3/rooms/{enc}/unban", data=body)

    async def get_state(self, room_id: str, event_type: str, state_key: str = "") -> Any:
        enc = urllib.parse.quote(room_id, safe="")
        ev = urllib.parse.quote(event_type, safe="")
        path = f"/_matrix/client/v3/rooms/{enc}/state/{ev}"
        if state_key:
            path += "/" + urllib.parse.quote(state_key, safe="")
        return await self.request("GET", path, allow_404=True)

    async def put_state(self, room_id: str, event_type: str, content: dict[str, Any],
                        state_key: str = "") -> Any:
        enc = urllib.parse.quote(room_id, safe="")
        ev = urllib.parse.quote(event_type, safe="")
        sk = urllib.parse.quote(state_key, safe="")
        return await self.request("PUT", f"/_matrix/client/v3/rooms/{enc}/state/{ev}/{sk}", data=content)

    async def joined_rooms(self) -> list[str]:
        res = await self.request("GET", "/_matrix/client/v3/joined_rooms")
        return list(res.get("joined_rooms", []))

    async def joined_members(self, room_id: str) -> dict[str, Any]:
        enc = urllib.parse.quote(room_id, safe="")
        res = await self.request("GET", f"/_matrix/client/v3/rooms/{enc}/joined_members")
        return dict(res.get("joined", {}))

    async def get_event(self, room_id: str, event_id: str) -> dict[str, Any] | None:
        enc_r = urllib.parse.quote(room_id, safe="")
        enc_e = urllib.parse.quote(event_id, safe="")
        return await self.request("GET", f"/_matrix/client/v3/rooms/{enc_r}/event/{enc_e}", allow_404=True)

    async def room_messages(self, room_id: str, *, limit: int = 100, direction: str = "b") -> list[dict[str, Any]]:
        enc = urllib.parse.quote(room_id, safe="")
        res = await self.request(
            "GET",
            f"/_matrix/client/v3/rooms/{enc}/messages",
            params={"dir": direction, "limit": str(limit)},
        )
        return list(res.get("chunk", []))

    async def set_typing(self, room_id: str, typing: bool = True, timeout_ms: int = 30000) -> None:
        enc_r = urllib.parse.quote(room_id, safe="")
        enc_u = urllib.parse.quote(self.user_id, safe="")
        body: dict[str, Any] = {"typing": typing}
        if typing:
            body["timeout"] = timeout_ms
        try:
            await self.request("PUT", f"/_matrix/client/v3/rooms/{enc_r}/typing/{enc_u}", data=body)
        except MatrixError:
            pass

    async def send_message(
        self,
        room_id: str,
        body: str,
        *,
        msgtype: str = "m.text",
        html: str | None = None,
        reply_to: str | None = None,
        thread_root: str | None = None,
    ) -> str:
        enc = urllib.parse.quote(room_id, safe="")
        txn = uuid.uuid4().hex
        content: dict[str, Any] = {"msgtype": msgtype, "body": body}
        rendered = html if html is not None else markdown_to_html(body)
        if rendered:
            content["format"] = "org.matrix.custom.html"
            content["formatted_body"] = rendered
        if thread_root:
            content["m.relates_to"] = {
                "rel_type": "m.thread",
                "event_id": thread_root,
                "is_falling_back": True,
                "m.in_reply_to": {"event_id": reply_to or thread_root},
            }
        elif reply_to:
            content["m.relates_to"] = {"m.in_reply_to": {"event_id": reply_to}}
        res = await self.request("PUT", f"/_matrix/client/v3/rooms/{enc}/send/m.room.message/{txn}", data=content)
        return res.get("event_id", "")

    async def redact(self, room_id: str, event_id: str, reason: str = "") -> None:
        enc_r = urllib.parse.quote(room_id, safe="")
        enc_e = urllib.parse.quote(event_id, safe="")
        txn = uuid.uuid4().hex
        body = {"reason": reason} if reason else {}
        await self.request("PUT", f"/_matrix/client/v3/rooms/{enc_r}/redact/{enc_e}/{txn}", data=body)

    async def upload_media(self, data: bytes, content_type: str, filename: str) -> str:
        import aiohttp
        url = self.homeserver + "/_matrix/media/v3/upload"
        headers = self._headers({"Content-Type": content_type})
        async with self.session.post(
            url, params={"filename": filename}, data=data, headers=headers,
            timeout=aiohttp.ClientTimeout(total=30), allow_redirects=False,
        ) as resp:
            text = await resp.text()
            if resp.status >= 400:
                raise MatrixError(resp.status, "/_matrix/media/v3/upload", text)
            return json.loads(text)["content_uri"]

    async def send_file(self, room_id: str, filename: str, data: bytes, content_type: str,
                        body: str | None = None) -> str:
        mxc = await self.upload_media(data, content_type, filename)
        enc = urllib.parse.quote(room_id, safe="")
        txn = uuid.uuid4().hex
        content = {
            "msgtype": "m.file",
            "body": body or filename,
            "filename": filename,
            "url": mxc,
            "info": {"mimetype": content_type, "size": len(data)},
        }
        res = await self.request("PUT", f"/_matrix/client/v3/rooms/{enc}/send/m.room.message/{txn}", data=content)
        return res.get("event_id", "")


async def run_sync_loop(
    client: MatrixClient,
    get_since: Any,
    set_since: Any,
    on_sync: Any,
    stop_event: asyncio.Event | None = None,
) -> None:
    """Resilient Matrix /sync loop with exponential backoff and persisted `since` token."""
    since = get_since()
    backoff = 1.0
    while stop_event is None or not stop_event.is_set():
        try:
            data = await client.sync(since=since, timeout_ms=25000)
            next_batch = data.get("next_batch")
            is_initial = since is None
            if next_batch:
                since = next_batch
                set_since(next_batch)
            await on_sync(data, is_initial=is_initial)
            backoff = 1.0
        except asyncio.CancelledError:
            raise
        except Exception as exc:
            LOG.warning("Matrix sync error (%s: %s); retrying in %.1fs", type(exc).__name__, exc, backoff)
            await asyncio.sleep(backoff)
            backoff = min(backoff * 2.0, 30.0)
