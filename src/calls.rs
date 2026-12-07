//! Lightweight P2P WebRTC signaling hub for Voice, Video & Screen Sharing
//! (media streams flow directly peer-to-peer hosted by the PC that started the call),
//! plus 1-on-1 Direct Message (DM) room management.

use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::Response;
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::auth::Member;
use crate::error::{Error, Result};
use crate::Shared;

#[derive(Clone, Serialize)]
pub struct CallPeerInfo {
    pub peer_id: String,
    pub account_id: Uuid,
    pub name: String,
    pub muted: bool,
    pub video: bool,
    pub screen: bool,
    pub is_host: bool,
}

struct PeerSlot {
    info: CallPeerInfo,
    tx: mpsc::UnboundedSender<Value>,
}

struct RoomCall {
    host_id: String,
    peers: HashMap<String, PeerSlot>,
}

#[derive(Default, Clone)]
pub struct CallHub {
    rooms: Arc<Mutex<HashMap<String, RoomCall>>>,
}

impl CallHub {
    pub fn snapshot(&self) -> HashMap<String, Vec<CallPeerInfo>> {
        let guard = self.rooms.lock().unwrap();
        guard
            .iter()
            .filter(|(_, rc)| !rc.peers.is_empty())
            .map(|(rid, rc)| {
                let list = rc.peers.values().map(|p| p.info.clone()).collect();
                (rid.clone(), list)
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub struct CallQuery {
    pub room: String,
}

pub async fn active_calls(State(app): State<Shared>, Member(_v): Member) -> Result<Json<Value>> {
    Ok(Json(json!({ "calls": app.calls.snapshot() })))
}

pub async fn call_ws(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<CallQuery>,
    Member(v): Member,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    let origin = headers.get(header::ORIGIN).map(|o| o.as_bytes()).unwrap_or_default();
    if origin != app.config.base_url.as_bytes() {
        return Err(Error::Forbidden);
    }
    let room_id = q.room.trim().to_owned();
    if room_id.is_empty() || room_id.len() > 256 {
        return Err(Error::Bad("invalid_room"));
    }
    let account_id = v.account_id;
    let name = v.name.clone();
    Ok(ws
        .max_message_size(128 * 1024)
        .on_upgrade(move |socket| run_call_ws(app, room_id, account_id, name, socket)))
}

async fn run_call_ws(app: Shared, room_id: String, account_id: Uuid, name: String, socket: WebSocket) {
    let peer_id = format!("{}-{}", account_id, Uuid::new_v4().simple());
    let (tx_chan, mut rx_chan) = mpsc::unbounded_channel::<Value>();

    // Register peer in room call (first peer becomes host)
    let (host_id, existing_peers, self_info) = {
        let mut guard = app.calls.rooms.lock().unwrap();
        let rc = guard.entry(room_id.clone()).or_insert_with(|| RoomCall {
            host_id: peer_id.clone(),
            peers: HashMap::new(),
        });
        if rc.peers.is_empty() {
            rc.host_id = peer_id.clone();
        }
        let is_host = rc.host_id == peer_id;
        let info = CallPeerInfo {
            peer_id: peer_id.clone(),
            account_id,
            name: name.clone(),
            muted: false,
            video: false,
            screen: false,
            is_host,
        };
        let existing: Vec<CallPeerInfo> = rc.peers.values().map(|p| p.info.clone()).collect();
        for p in rc.peers.values() {
            let _ = p.tx.send(json!({
                "type": "peer-joined",
                "peer": info,
                "host_id": rc.host_id,
            }));
        }
        rc.peers.insert(peer_id.clone(), PeerSlot { info: info.clone(), tx: tx_chan });
        (rc.host_id.clone(), existing, info)
    };

    let (mut ws_tx, mut ws_rx) = socket.split();
    let welcome = json!({
        "type": "welcome",
        "room": room_id,
        "peer": self_info,
        "host_id": host_id,
        "peers": existing_peers,
    });
    if ws_tx.send(Message::Text(welcome.to_string().into())).await.is_ok() {
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        loop {
            tokio::select! {
                Some(out_msg) = rx_chan.recv() => {
                    if ws_tx.send(Message::Text(out_msg.to_string().into())).await.is_err() {
                        break;
                    }
                }
                incoming = ws_rx.next() => match incoming {
                    Some(Ok(Message::Text(txt))) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                            handle_signal(&app, &room_id, &peer_id, val);
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                },
                _ = ping.tick() => {
                    if ws_tx.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
    }

    // Remove peer & promote next host if host left
    let mut guard = app.calls.rooms.lock().unwrap();
    if let Some(rc) = guard.get_mut(&room_id) {
        rc.peers.remove(&peer_id);
        if rc.peers.is_empty() {
            guard.remove(&room_id);
        } else {
            if rc.host_id == peer_id {
                if let Some(next_id) = rc.peers.keys().next().cloned() {
                    rc.host_id = next_id.clone();
                    if let Some(slot) = rc.peers.get_mut(&next_id) {
                        slot.info.is_host = true;
                    }
                }
            }
            let new_host = rc.host_id.clone();
            for p in rc.peers.values() {
                let _ = p.tx.send(json!({
                    "type": "peer-left",
                    "peer_id": peer_id,
                    "host_id": new_host,
                }));
            }
        }
    }
}

fn handle_signal(app: &Shared, room_id: &str, from_peer: &str, val: Value) {
    let mtype = val.get("type").and_then(Value::as_str).unwrap_or("");
    let mut guard = app.calls.rooms.lock().unwrap();
    let Some(rc) = guard.get_mut(room_id) else {
        return;
    };
    match mtype {
        "offer" | "answer" | "ice" => {
            if let Some(to) = val.get("to").and_then(Value::as_str) {
                if let Some(target) = rc.peers.get(to) {
                    let _ = target.tx.send(json!({
                        "type": mtype,
                        "from": from_peer,
                        "data": val.get("data").cloned().unwrap_or(Value::Null),
                    }));
                }
            }
        }
        "state" => {
            if let Some(slot) = rc.peers.get_mut(from_peer) {
                if let Some(m) = val.get("muted").and_then(Value::as_bool) {
                    slot.info.muted = m;
                }
                if let Some(v) = val.get("video").and_then(Value::as_bool) {
                    slot.info.video = v;
                }
                if let Some(s) = val.get("screen").and_then(Value::as_bool) {
                    slot.info.screen = s;
                }
                let updated = slot.info.clone();
                for (pid, p) in &rc.peers {
                    if pid != from_peer {
                        let _ = p.tx.send(json!({
                            "type": "peer-state",
                            "peer": updated,
                        }));
                    }
                }
            }
        }
        _ => {}
    }
}

// --- 1-on-1 Direct Messages (Private Messages) --------------------------------

#[derive(Deserialize)]
pub struct OpenDmReq {
    pub target_mxid: String,
}

#[derive(Serialize)]
pub struct DmMember {
    pub account_id: Uuid,
    pub name: String,
    pub mxid: String,
}

#[derive(Serialize)]
pub struct DmRoomEntry {
    pub room_id: String,
    pub other_mxid: String,
    pub other_name: String,
}

fn pct(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

async fn mx_admin_req(hs: &str, token: &str, method: &str, path: &str, body: Option<Value>) -> std::result::Result<Value, String> {
    let url = format!("{}{}", hs.trim_end_matches('/'), path);
    let method = method.to_owned();
    let token = token.to_owned();
    let payload = body.map(|v| serde_json::to_vec(&v).unwrap_or_default());
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new("curl");
        cmd.args(["-sS", "--max-time", "15", "-w", "\n%{http_code}", "-X", &method]);
        cmd.args(["-H", &format!("Authorization: Bearer {token}")]);
        if payload.is_some() {
            cmd.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd.arg(&url);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
        if let Some(bytes) = payload {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&bytes);
            }
        }
        let out = child.wait_with_output().map_err(|e| format!("wait: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (body_str, code_str) = text.rsplit_once('\n').unwrap_or((&text, "0"));
        let code: u16 = code_str.trim().parse().unwrap_or(0);
        if code >= 400 || code == 0 {
            return Err(format!("HTTP {code}: {body_str}"));
        }
        if body_str.trim().is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_str(body_str).map_err(|e| format!("json: {e}"))
    })
    .await
    .map_err(|e| format!("join: {e}"))?
}

pub async fn dm_members(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let domain = &app.config.matrix_domain;
    let rows = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT m.account_id, m.name, u.localpart
         FROM members m
         JOIN matrix_users u ON u.account_id = m.account_id
         WHERE m.account_id <> $1 AND (m.banned_until IS NULL OR m.banned_until <= now())
         ORDER BY lower(m.name) ASC",
    )
    .bind(v.account_id)
    .fetch_all(&app.db)
    .await?;
    let list: Vec<DmMember> = rows
        .into_iter()
        .map(|(account_id, name, lp)| DmMember {
            account_id,
            name,
            mxid: format!("@{lp}:{domain}"),
        })
        .collect();
    Ok(Json(json!({ "members": list })))
}

pub async fn dm_list(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let domain = &app.config.matrix_domain;
    let my_lp: Option<String> = sqlx::query_scalar("SELECT localpart FROM matrix_users WHERE account_id = $1")
        .bind(v.account_id)
        .fetch_optional(&app.db)
        .await?;
    let Some(lp) = my_lp else {
        return Ok(Json(json!({ "dms": [] })));
    };
    let my_mxid = format!("@{lp}:{domain}");
    let rows = sqlx::query_as::<_, (String, String, String)>(
        "SELECT room_id, user_a, user_b FROM dm_rooms WHERE user_a = $1 OR user_b = $1 ORDER BY created_at DESC",
    )
    .bind(&my_mxid)
    .fetch_all(&app.db)
    .await?;

    let names = sqlx::query_as::<_, (String, String)>(
        "SELECT u.localpart, m.name FROM matrix_users u JOIN members m ON m.account_id = u.account_id",
    )
    .fetch_all(&app.db)
    .await?;
    let name_map: HashMap<String, String> = names
        .into_iter()
        .map(|(l, n)| (format!("@{l}:{domain}"), n))
        .collect();

    let dms: Vec<DmRoomEntry> = rows
        .into_iter()
        .map(|(room_id, ua, ub)| {
            let other_mxid = if ua == my_mxid { ub } else { ua };
            let other_name = name_map.get(&other_mxid).cloned().unwrap_or_else(|| other_mxid.clone());
            DmRoomEntry { room_id, other_mxid, other_name }
        })
        .collect();
    Ok(Json(json!({ "dms": dms })))
}

pub async fn dm_open(
    State(app): State<Shared>,
    Member(v): Member,
    Json(req): Json<OpenDmReq>,
) -> Result<Json<Value>> {
    let token = app.config.matrix_admin_token.clone().ok_or(Error::NotFound)?;
    let domain = &app.config.matrix_domain;
    let hs = &app.config.matrix_homeserver;

    let my_lp: Option<String> = sqlx::query_scalar("SELECT localpart FROM matrix_users WHERE account_id = $1")
        .bind(v.account_id)
        .fetch_optional(&app.db)
        .await?;
    let Some(lp) = my_lp else {
        return Err(Error::Bad("no_matrix_user"));
    };
    let my_mxid = format!("@{lp}:{domain}");
    let target = req.target_mxid.trim().to_owned();
    if target.is_empty() || target == my_mxid || !target.starts_with('@') || !target.ends_with(&format!(":{domain}")) {
        return Err(Error::Bad("invalid_target"));
    }

    let (ua, ub) = if my_mxid < target {
        (my_mxid.clone(), target.clone())
    } else {
        (target.clone(), my_mxid.clone())
    };

    if let Some(existing) = sqlx::query_scalar::<_, String>(
        "SELECT room_id FROM dm_rooms WHERE user_a = $1 AND user_b = $2",
    )
    .bind(&ua)
    .bind(&ub)
    .fetch_optional(&app.db)
    .await?
    {
        for u in [&my_mxid, &target] {
            let _ = mx_admin_req(hs, &token, "POST", &format!("/_matrix/client/v3/rooms/{}/invite", pct(&existing)), Some(json!({"user_id": u}))).await;
        }
        return Ok(Json(json!({ "room_id": existing, "created": false })));
    }

    let target_lp = target.trim_start_matches('@').split(':').next().unwrap_or("");
    let target_name: String = sqlx::query_scalar(
        "SELECT m.name FROM members m JOIN matrix_users u ON u.account_id = m.account_id WHERE u.localpart = $1",
    )
    .bind(target_lp)
    .fetch_optional(&app.db)
    .await?
    .unwrap_or_else(|| target_lp.to_owned());

    let created = mx_admin_req(
        hs,
        &token,
        "POST",
        "/_matrix/client/v3/createRoom",
        Some(json!({
            "name": format!("{} & {}", v.name, target_name),
            "preset": "trusted_private_chat",
            "is_direct": true,
            "invite": [my_mxid, target],
            "power_level_content_override": {
                "events_default": 0,
                "invite": 100,
                "kick": 100,
                "ban": 100,
                "state_default": 100,
            }
        })),
    )
    .await
    .map_err(|_| Error::Bad("create_dm_failed"))?;

    let room_id = created.get("room_id").and_then(Value::as_str).unwrap_or("").to_owned();
    if room_id.is_empty() {
        return Err(Error::Bad("create_dm_failed"));
    }

    let _ = sqlx::query("INSERT INTO dm_rooms (user_a, user_b, room_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(&ua)
        .bind(&ub)
        .bind(&room_id)
        .execute(&app.db)
        .await;

    Ok(Json(json!({ "room_id": room_id, "created": true })))
}
