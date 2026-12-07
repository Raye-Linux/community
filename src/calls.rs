//! Voice, video and screen sharing signaling, peer-to-peer. The server only
//! carries signaling (SDP, ICE, state, topology); media never touches it.
//! Every join is authorized here: DM membership, or channel permission plus
//! user limit, plus Matrix room membership. Also 1-on-1 and group DMs,
//! Discord-style ringing, call history and missed calls.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::Write;
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap};
use axum::response::Response;
use axum::Json;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::auth::{Member, Viewer};
use crate::error::{Error, Result};
use crate::hub::Personal;
use crate::server_admin::{self, ChannelMeta, ChannelPerms};
use crate::topology::{self, PeerInput, Telemetry, TopologyPlan};
use crate::{AppState, Shared};

/// A peer that sends nothing (not even a heartbeat) for this long is gone.
const SILENCE: Duration = Duration::from_secs(8);
/// How long a dropped peer may come back with `resume` before it is removed.
const RESUME_GRACE: Duration = Duration::from_secs(15);
const RING_TIMEOUT_MS: u64 = 45_000;
const MAX_GROUP_DM: usize = 10;

// --- Matrix membership ---------------------------------------------------------

/// Answers "is this Matrix user joined to this room?".
pub trait MembershipOracle: Send + Sync {
    fn is_joined<'a>(&'a self, app: &'a AppState, room_id: &'a str, mxid: &'a str) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
}

/// Asks the homeserver with the provisioning token. Without a token nothing
/// can be verified, so nobody is considered joined: it fails closed.
pub struct MatrixMembership;

impl MembershipOracle for MatrixMembership {
    fn is_joined<'a>(&'a self, app: &'a AppState, room_id: &'a str, mxid: &'a str) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            let Some(token) = app.config.matrix_admin_token.as_deref() else { return false };
            let path = format!("/_matrix/client/v3/rooms/{}/joined_members", pct(room_id));
            match mx_admin_req(&app.config.matrix_homeserver, token, "GET", &path, None).await {
                Ok(v) => v.get("joined").and_then(Value::as_object).is_some_and(|m| m.contains_key(mxid)),
                Err(_) => false,
            }
        })
    }
}

// --- State ------------------------------------------------------------------------

#[derive(Clone, Serialize, Debug)]
pub struct CallPeerInfo {
    pub peer_id: String,
    pub account_id: Uuid,
    pub name: String,
    pub mxid: String,
    pub muted: bool,
    pub deafened: bool,
    pub video: bool,
    pub screen: bool,
    pub speaking: bool,
    pub server_muted: bool,
    pub server_deafened: bool,
    /// Kept for older clients: true for the topology coordinator.
    pub is_host: bool,
}

enum Out {
    Msg(Value),
    Close(Value),
}

struct PeerSlot {
    info: CallPeerInfo,
    tx: Option<mpsc::UnboundedSender<Out>>,
    seq: u64,
    telemetry: Option<Telemetry>,
    last_telemetry: Option<Instant>,
    leaving: bool,
    perms: ChannelPerms,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallKind {
    Dm,
    GroupDm,
    Channel,
}

#[derive(Clone, Debug)]
enum Audience {
    Public,
    Accounts(HashSet<Uuid>),
}

impl Audience {
    fn sees(&self, who: &Uuid) -> bool {
        match self {
            Audience::Public => true,
            Audience::Accounts(a) => a.contains(who),
        }
    }
}

struct RoomCall {
    kind: CallKind,
    audience: Audience,
    meta: Option<ChannelMeta>,
    peers: HashMap<String, PeerSlot>,
    plan: TopologyPlan,
    next_seq: u64,
}

impl RoomCall {
    fn live(&self) -> impl Iterator<Item = &PeerSlot> {
        self.peers.values().filter(|p| p.tx.is_some())
    }

    fn send_all(&self, except: Option<&str>, v: &Value) {
        for p in self.live().filter(|p| Some(p.info.peer_id.as_str()) != except) {
            if let Some(tx) = &p.tx {
                let _ = tx.send(Out::Msg(v.clone()));
            }
        }
    }

    /// Re-plans; returns the new plan when it changed.
    fn replan(&mut self) -> Option<TopologyPlan> {
        let inputs: Vec<PeerInput> = self
            .peers
            .values()
            .filter(|p| p.tx.is_some() && !p.leaving)
            .map(|p| PeerInput { peer_id: p.info.peer_id.clone(), seq: p.seq, telemetry: p.telemetry.clone() })
            .collect();
        let one_on_one = self.kind == CallKind::Dm;
        let next = topology::plan(&self.plan, &inputs, one_on_one);
        let changed = next.epoch != self.plan.epoch;
        for p in self.peers.values_mut() {
            p.info.is_host = next.coordinator_id.as_deref() == Some(p.info.peer_id.as_str());
        }
        self.plan = next;
        changed.then(|| self.plan.clone())
    }

    fn participants(&self) -> Vec<CallPeerInfo> {
        let mut v: Vec<(u64, CallPeerInfo)> = self.peers.values().filter(|p| p.tx.is_some()).map(|p| (p.seq, p.info.clone())).collect();
        v.sort_by_key(|(s, _)| *s);
        v.into_iter().map(|(_, i)| i).collect()
    }
}

#[derive(Default)]
pub struct Metrics {
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    pub messages_in: AtomicU64,
    pub messages_out: AtomicU64,
    pub peak_peers: AtomicU64,
    pub joins: AtomicU64,
    pub failovers: AtomicU64,
}

struct Ring {
    call_id: Uuid,
    room_id: String,
    caller: Uuid,
    caller_name: String,
    callees: HashSet<Uuid>,
    responded: HashSet<Uuid>,
    accepted: bool,
    video: bool,
    is_group: bool,
}

pub struct CallHub {
    rooms: Mutex<HashMap<String, RoomCall>>,
    rings: Mutex<HashMap<Uuid, Ring>>,
    /// Server mute / deafen by account, kept across reconnects.
    server_flags: Mutex<HashMap<Uuid, (bool, bool)>>,
    pub metrics: Metrics,
    pub ring_timeout_ms: AtomicU64,
    started: Instant,
}

impl Default for CallHub {
    fn default() -> Self {
        CallHub {
            rooms: Mutex::default(),
            rings: Mutex::default(),
            server_flags: Mutex::default(),
            metrics: Metrics::default(),
            ring_timeout_ms: AtomicU64::new(RING_TIMEOUT_MS),
            started: Instant::now(),
        }
    }
}

impl CallHub {
    /// Calls this account may know about.
    fn snapshot_for(&self, who: &Uuid) -> HashMap<String, Vec<CallPeerInfo>> {
        let guard = self.rooms.lock().unwrap();
        guard
            .iter()
            .filter(|(_, rc)| rc.audience.sees(who))
            .map(|(rid, rc)| (rid.clone(), rc.participants()))
            .filter(|(_, l)| !l.is_empty())
            .collect()
    }
}

fn voice_state(room_id: &str, rc: &RoomCall) -> (Value, Audience) {
    let event = json!({
        "type": "voice_channel_state",
        "room_id": room_id,
        "kind": rc.kind,
        "participants": rc.participants(),
        "mode": rc.plan.mode,
    });
    (event, rc.audience.clone())
}

fn deliver(app: &Shared, (event, audience): (Value, Audience)) {
    match audience {
        Audience::Public => app.hub.everyone(event),
        Audience::Accounts(list) => {
            for a in list {
                app.hub.to(&a, Personal::Event(event.clone()));
            }
        }
    }
}

// --- Authorization ---------------------------------------------------------------

/// The Matrix ID of a Community account, when it has one.
pub async fn mxid_of_account(app: &Shared, account: Uuid) -> Result<Option<String>> {
    mxid_of(app, account).await
}

async fn mxid_of(app: &Shared, account: Uuid) -> Result<Option<String>> {
    let lp: Option<String> = sqlx::query_scalar("SELECT localpart FROM matrix_users WHERE account_id = $1")
        .bind(account)
        .fetch_optional(&app.db)
        .await?;
    Ok(lp.map(|l| format!("@{l}:{}", app.config.matrix_domain)))
}

async fn accounts_of_mxids(app: &Shared, mxids: &[String]) -> Result<Vec<Uuid>> {
    let suffix = format!(":{}", app.config.matrix_domain);
    let lps: Vec<String> = mxids.iter().filter_map(|m| m.strip_prefix('@').and_then(|r| r.strip_suffix(&suffix)).map(str::to_owned)).collect();
    Ok(sqlx::query_scalar("SELECT account_id FROM matrix_users WHERE localpart = ANY($1)").bind(&lps).fetch_all(&app.db).await?)
}

struct Access {
    kind: CallKind,
    audience: Audience,
    meta: Option<ChannelMeta>,
    perms: ChannelPerms,
    mxid: String,
    /// DM participants (callees for ringing).
    participants: Vec<Uuid>,
    bypass_limit: bool,
}

const ALL: ChannelPerms = ChannelPerms { can_view: true, can_connect: true, can_speak: true, can_video: true, can_screen: true };

/// Who may join the call of `room_id`. DMs: only their participants. Server
/// channels: voice channels the member may connect to. Both: the member must
/// be joined to the Matrix room.
async fn authorize(app: &Shared, v: &Viewer, room_id: &str) -> Result<Access> {
    if room_id.is_empty() || room_id.len() > 256 || !room_id.starts_with('!') {
        return Err(Error::Bad("invalid_room"));
    }
    let mxid = mxid_of(app, v.account_id).await?.ok_or(Error::Forbidden)?;
    let access = if let Some((ua, ub)) =
        sqlx::query_as::<_, (String, String)>("SELECT user_a, user_b FROM dm_rooms WHERE room_id = $1").bind(room_id).fetch_optional(&app.db).await?
    {
        if ua != mxid && ub != mxid {
            return Err(Error::Forbidden);
        }
        let participants = accounts_of_mxids(app, &[ua, ub]).await?;
        Access {
            kind: CallKind::Dm,
            audience: Audience::Accounts(participants.iter().copied().collect()),
            meta: None,
            perms: ALL,
            mxid,
            participants,
            bypass_limit: true,
        }
    } else if sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM group_dm_rooms WHERE room_id = $1)").bind(room_id).fetch_one(&app.db).await? {
        let participants: Vec<Uuid> =
            sqlx::query_scalar("SELECT account_id FROM group_dm_members WHERE room_id = $1").bind(room_id).fetch_all(&app.db).await?;
        if !participants.contains(&v.account_id) {
            return Err(Error::Forbidden);
        }
        Access {
            kind: CallKind::GroupDm,
            audience: Audience::Accounts(participants.iter().copied().collect()),
            meta: None,
            perms: ALL,
            mxid,
            participants,
            bypass_limit: true,
        }
    } else {
        server_admin::ensure_metadata(app).await;
        // Unknown rooms and text channels answer the same as forbidden ones.
        let meta = server_admin::meta_for(app, room_id).await?.filter(|m| m.channel_type == "voice").ok_or(Error::Forbidden)?;
        let (_, sp) = server_admin::perms_of(app, v.account_id).await?;
        let ovs = server_admin::load_overrides(app, Some(room_id)).await?.remove(room_id).unwrap_or_default();
        let perms = server_admin::channel_perms(&sp, &meta, &ovs);
        if !perms.can_connect {
            return Err(Error::Forbidden);
        }
        let audience = if meta.is_private {
            Audience::Accounts(server_admin::audience_of(app, &meta).await?.into_iter().map(|s| s.account_id).collect())
        } else {
            Audience::Public
        };
        Access {
            kind: CallKind::Channel,
            audience,
            meta: Some(meta),
            perms,
            mxid,
            participants: vec![],
            bypass_limit: sp.is_admin || sp.can_move_members,
        }
    };
    if !app.membership.is_joined(app, room_id, &access.mxid).await {
        return Err(Error::Forbidden);
    }
    Ok(access)
}

fn room_full(rc: &RoomCall, who: Uuid, access: &Access) -> bool {
    let limit = access.meta.as_ref().map_or(0, |m| m.user_limit) as usize;
    if limit == 0 || access.bypass_limit {
        return false;
    }
    let others: HashSet<Uuid> = rc.live().map(|p| p.info.account_id).filter(|a| *a != who).collect();
    others.len() >= limit
}

// --- HTTP: active calls, websocket --------------------------------------------------

pub async fn active_calls(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    Ok(Json(json!({ "calls": app.calls.snapshot_for(&v.account_id) })))
}

#[derive(Deserialize)]
pub struct CallQuery {
    pub room: String,
    #[serde(default)]
    pub resume: Option<String>,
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
    let access = authorize(&app, &v, &room_id).await?;
    // The person's plan caps the stream quality the channel allows.
    let plan_quality = crate::entitlements::of(&app, v.account_id).await?.limits.max_stream_quality;
    {
        let guard = app.calls.rooms.lock().unwrap();
        if guard.get(&room_id).is_some_and(|rc| room_full(rc, v.account_id, &access)) {
            return Err(Error::Conflict("channel_full"));
        }
    }
    let resume = q.resume.filter(|r| r.len() <= 80);
    Ok(ws
        .max_message_size(128 * 1024)
        .on_upgrade(move |socket| run_call_ws(app, room_id, v, access, resume, plan_quality, socket)))
}

fn count_out(app: &Shared, v: &Value) -> String {
    let s = v.to_string();
    app.calls.metrics.bytes_out.fetch_add(s.len() as u64, Ordering::Relaxed);
    app.calls.metrics.messages_out.fetch_add(1, Ordering::Relaxed);
    s
}

async fn run_call_ws(app: Shared, room_id: String, v: Viewer, access: Access, resume: Option<String>, plan_quality: String, socket: WebSocket) {
    let (tx_chan, mut rx_chan) = mpsc::unbounded_channel::<Out>();
    let flags = app.calls.server_flags.lock().unwrap().get(&v.account_id).copied().unwrap_or((false, false));
    let mut kicked: Vec<mpsc::UnboundedSender<Out>> = vec![];

    let registered = {
        let mut guard = app.calls.rooms.lock().unwrap();
        // One voice connection per account: an older one elsewhere is replaced.
        for (rid, rc) in guard.iter_mut() {
            for p in rc.peers.values_mut() {
                if p.info.account_id == v.account_id && (rid != &room_id || resume.as_deref() != Some(p.info.peer_id.as_str())) {
                    if let Some(tx) = p.tx.take() {
                        kicked.push(tx);
                    }
                }
            }
        }
        let rc = guard.entry(room_id.clone()).or_insert_with(|| RoomCall {
            kind: access.kind,
            audience: access.audience.clone(),
            meta: access.meta.clone(),
            peers: HashMap::new(),
            plan: TopologyPlan::empty(),
            next_seq: 0,
        });
        rc.audience = access.audience.clone();
        if room_full(rc, v.account_id, &access) {
            None
        } else {
            let resumed = resume
                .as_deref()
                .and_then(|r| rc.peers.get_mut(r))
                .filter(|p| p.info.account_id == v.account_id && p.tx.is_none());
            let peer_id = match resumed {
                Some(slot) => {
                    slot.tx = Some(tx_chan.clone());
                    slot.leaving = false;
                    slot.info.peer_id.clone()
                }
                None => {
                    let peer_id = format!("{}-{}", v.account_id.simple(), Uuid::new_v4().simple());
                    rc.next_seq += 1;
                    let info = CallPeerInfo {
                        peer_id: peer_id.clone(),
                        account_id: v.account_id,
                        name: v.name.clone(),
                        mxid: access.mxid.clone(),
                        muted: flags.0 || !access.perms.can_speak,
                        deafened: flags.1,
                        video: false,
                        screen: false,
                        speaking: false,
                        server_muted: flags.0,
                        server_deafened: flags.1,
                        is_host: false,
                    };
                    rc.peers.insert(
                        peer_id.clone(),
                        PeerSlot { info, tx: Some(tx_chan.clone()), seq: rc.next_seq, telemetry: None, last_telemetry: None, leaving: false, perms: access.perms },
                    );
                    peer_id
                }
            };
            let resumed = resume.as_deref() == Some(peer_id.as_str());
            let plan = rc.replan();
            let me = rc.peers[&peer_id].info.clone();
            let peers: Vec<CallPeerInfo> = rc.participants().into_iter().filter(|p| p.peer_id != peer_id).collect();
            rc.send_all(Some(&peer_id), &json!({ "type": if resumed { "peer-resumed" } else { "peer-joined" }, "peer": me, "host_id": rc.plan.coordinator_id }));
            if let Some(plan) = &plan {
                rc.send_all(Some(&peer_id), &json!({ "type": "topology-update", "topology": plan }));
            }
            let meta = rc.meta.as_ref();
            let welcome = json!({
                "type": "welcome",
                "room": room_id,
                "kind": rc.kind,
                "resumed": resumed,
                "peer": me,
                "host_id": rc.plan.coordinator_id,
                "peers": peers,
                "topology": rc.plan,
                "perms": access.perms,
                "limits": {
                    "max_bitrate_kbps": meta.map_or(96, |m| m.max_bitrate_kbps),
                    "max_video_quality": crate::entitlements::cap_quality(meta.map_or("1080p60", |m| m.max_video_quality.as_str()), &plan_quality),
                    "user_limit": meta.map_or(0, |m| m.user_limit),
                },
            });
            let n = rc.live().count() as u64;
            app.calls.metrics.peak_peers.fetch_max(n, Ordering::Relaxed);
            app.calls.metrics.joins.fetch_add(1, Ordering::Relaxed);
            Some((peer_id, welcome, voice_state(&room_id, rc)))
        }
    };
    for tx in kicked {
        let _ = tx.send(Out::Close(json!({"type": "replaced"})));
    }

    let (mut ws_tx, mut ws_rx) = socket.split();
    let Some((peer_id, welcome, state)) = registered else {
        let s = count_out(&app, &json!({"type": "error", "error": "channel_full"}));
        let _ = ws_tx.send(Message::Text(s.into())).await;
        let _ = ws_tx.send(Message::Close(None)).await;
        return;
    };
    deliver(&app, state);

    let mut clean = false;
    if ws_tx.send(Message::Text(count_out(&app, &welcome).into())).await.is_ok() {
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        let mut ping_at = Instant::now();
        let mut last_rx = Instant::now();
        loop {
            tokio::select! {
                out = rx_chan.recv() => match out {
                    Some(Out::Msg(m)) => {
                        if ws_tx.send(Message::Text(count_out(&app, &m).into())).await.is_err() { break; }
                    }
                    Some(Out::Close(m)) => {
                        let _ = ws_tx.send(Message::Text(count_out(&app, &m).into())).await;
                        let _ = ws_tx.send(Message::Close(None)).await;
                        clean = true;
                        break;
                    }
                    None => break,
                },
                incoming = ws_rx.next() => match incoming {
                    Some(Ok(Message::Text(txt))) => {
                        last_rx = Instant::now();
                        app.calls.metrics.bytes_in.fetch_add(txt.len() as u64, Ordering::Relaxed);
                        app.calls.metrics.messages_in.fetch_add(1, Ordering::Relaxed);
                        if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                            if val.get("type").and_then(Value::as_str) == Some("bye") {
                                clean = true;
                                break;
                            }
                            handle_signal(&app, &room_id, &peer_id, val);
                        }
                    }
                    Some(Ok(Message::Close(_))) => { clean = true; break; }
                    None | Some(Err(_)) => break,
                    Some(Ok(_)) => { last_rx = Instant::now(); }
                },
                _ = tick.tick() => {
                    if last_rx.elapsed() > SILENCE { break; }
                    if ping_at.elapsed() > Duration::from_secs(20) {
                        ping_at = Instant::now();
                        if ws_tx.send(Message::Ping(Vec::new().into())).await.is_err() { break; }
                    }
                }
            }
        }
    }
    depart(&app, &room_id, &peer_id, &tx_chan, clean);
}

/// A clean leave removes the peer at once. A dropped connection is planned out
/// at once (instant failover) but may come back with `resume` for a while.
fn depart(app: &Shared, room_id: &str, peer_id: &str, me: &mpsc::UnboundedSender<Out>, clean: bool) {
    let state = {
        let mut guard = app.calls.rooms.lock().unwrap();
        let Some(rc) = guard.get_mut(room_id) else { return };
        let Some(slot) = rc.peers.get_mut(peer_id) else { return };
        // Replaced by a newer connection of the same peer: nothing to do.
        if slot.tx.as_ref().is_some_and(|t| !t.same_channel(me)) {
            return;
        }
        let was_relay = rc.plan.relay_ids.iter().any(|r| r == peer_id);
        if clean {
            rc.peers.remove(peer_id);
            rc.send_all(None, &json!({"type": "peer-left", "peer_id": peer_id}));
        } else {
            slot.tx = None;
            rc.send_all(None, &json!({"type": "peer-stale", "peer_id": peer_id}));
            let app = app.clone();
            let (rid, pid) = (room_id.to_owned(), peer_id.to_owned());
            tokio::spawn(async move {
                tokio::time::sleep(RESUME_GRACE).await;
                expire(&app, &rid, &pid);
            });
        }
        if was_relay {
            app.calls.metrics.failovers.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(plan) = rc.replan() {
            rc.send_all(None, &json!({"type": "topology-update", "topology": plan}));
        }
        let state = voice_state(room_id, rc);
        if rc.live().next().is_none() && rc.peers.is_empty() {
            guard.remove(room_id);
            end_calls(app, room_id);
        }
        state
    };
    deliver(app, state);
}

fn expire(app: &Shared, room_id: &str, peer_id: &str) {
    let mut guard = app.calls.rooms.lock().unwrap();
    let Some(rc) = guard.get_mut(room_id) else { return };
    if rc.peers.get(peer_id).is_some_and(|p| p.tx.is_none()) {
        rc.peers.remove(peer_id);
        rc.send_all(None, &json!({"type": "peer-left", "peer_id": peer_id}));
    }
    if rc.peers.is_empty() {
        guard.remove(room_id);
        end_calls(app, room_id);
    }
}

fn end_calls(app: &Shared, room_id: &str) {
    let app = app.clone();
    let room_id = room_id.to_owned();
    tokio::spawn(async move {
        let _ = sqlx::query("UPDATE call_history SET status = 'ended', ended_at = now() WHERE room_id = $1 AND status = 'accepted' AND ended_at IS NULL")
            .bind(&room_id)
            .execute(&app.db)
            .await;
    });
}

fn handle_signal(app: &Shared, room_id: &str, from_peer: &str, val: Value) {
    let mtype = val.get("type").and_then(Value::as_str).unwrap_or("");
    let state = {
        let mut guard = app.calls.rooms.lock().unwrap();
        let Some(rc) = guard.get_mut(room_id) else { return };
        if !rc.peers.contains_key(from_peer) {
            return;
        }
        match mtype {
            // Relayed only between live peers of the same call.
            "offer" | "answer" | "ice" | "relay-meta" => {
                if let Some(target) = val.get("to").and_then(Value::as_str).and_then(|to| rc.peers.get(to)) {
                    if let Some(tx) = &target.tx {
                        let _ = tx.send(Out::Msg(json!({
                            "type": mtype,
                            "from": from_peer,
                            "data": val.get("data").cloned().unwrap_or(Value::Null),
                        })));
                    }
                }
                None
            }
            "state" => {
                let slot = rc.peers.get_mut(from_peer).unwrap();
                let b = |k: &str| val.get(k).and_then(Value::as_bool);
                if let Some(m) = b("muted") {
                    slot.info.muted = m;
                }
                if let Some(d) = b("deafened") {
                    slot.info.deafened = d;
                }
                if let Some(x) = b("video") {
                    slot.info.video = x;
                }
                if let Some(x) = b("screen") {
                    slot.info.screen = x;
                }
                // What the server or the channel forbids stays off.
                slot.info.muted |= slot.info.server_muted || !slot.perms.can_speak;
                slot.info.deafened |= slot.info.server_deafened;
                slot.info.video &= slot.perms.can_video;
                slot.info.screen &= slot.perms.can_screen;
                if slot.info.muted {
                    slot.info.speaking = false;
                }
                let updated = slot.info.clone();
                rc.send_all(None, &json!({"type": "peer-state", "peer": updated}));
                Some(voice_state(room_id, rc))
            }
            "speaking" => {
                let slot = rc.peers.get_mut(from_peer).unwrap();
                let s = val.get("speaking").and_then(Value::as_bool).unwrap_or(false) && !slot.info.muted;
                if s == slot.info.speaking {
                    return;
                }
                slot.info.speaking = s;
                rc.send_all(Some(from_peer), &json!({"type": "peer-speaking", "peer_id": from_peer, "speaking": s}));
                Some(voice_state(room_id, rc))
            }
            "telemetry" => {
                let slot = rc.peers.get_mut(from_peer).unwrap();
                if slot.last_telemetry.is_some_and(|t| t.elapsed() < Duration::from_millis(900)) {
                    return;
                }
                let Ok(t) = serde_json::from_value::<Telemetry>(val.get("data").cloned().unwrap_or(Value::Null)) else { return };
                slot.telemetry = Some(t.sanitized());
                slot.last_telemetry = Some(Instant::now());
                if let Some(plan) = rc.replan() {
                    rc.send_all(None, &json!({"type": "topology-update", "topology": plan}));
                    Some(voice_state(room_id, rc))
                } else {
                    None
                }
            }
            "leave-intent" => {
                rc.peers.get_mut(from_peer).unwrap().leaving = true;
                if let Some(plan) = rc.replan() {
                    rc.send_all(None, &json!({"type": "topology-update", "topology": plan}));
                }
                None
            }
            _ => None,
        }
    };
    if let Some(s) = state {
        deliver(app, s);
    }
}

// --- ICE / TURN and metrics --------------------------------------------------------

/// SHA-1 (FIPS 180-4), only for HMAC-SHA1 TURN REST credentials (coturn).
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

/// HMAC (RFC 2104) over SHA-1.
pub fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(msg);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&sha1(&inner));
    sha1(&outer)
}

/// coturn `use-auth-secret`: username `expiry:account`, password base64(HMAC-SHA1(secret, username)).
pub fn turn_credentials(secret: &str, account: Uuid, now: i64, ttl: u64) -> (String, String) {
    let username = format!("{}:{}", now + ttl as i64, account.simple());
    let password = base64::engine::general_purpose::STANDARD.encode(hmac_sha1(secret.as_bytes(), username.as_bytes()));
    (username, password)
}

/// `GET /api/call/ice`: STUN servers, plus short-lived TURN credentials when configured.
pub async fn ice(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let c = &app.config;
    let mut servers = vec![];
    if !c.stun_urls.is_empty() {
        servers.push(json!({ "urls": c.stun_urls }));
    }
    let turn = match (&c.turn_secret, c.turn_urls.is_empty()) {
        (Some(secret), false) => {
            let (username, credential) = turn_credentials(secret, v.account_id, time::OffsetDateTime::now_utc().unix_timestamp(), c.turn_ttl_secs);
            servers.push(json!({ "urls": c.turn_urls, "username": username, "credential": credential }));
            true
        }
        _ => false,
    };
    Ok(Json(json!({ "ice_servers": servers, "ttl": c.turn_ttl_secs, "turn": turn })))
}

/// `GET /api/call/metrics`: what the central server carries for calls. Media is
/// never relayed by it, so its media byte counter is structurally zero.
pub async fn metrics(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let (_, p) = server_admin::perms_of(&app, v.account_id).await?;
    if !p.is_admin && !p.can_manage_channels {
        return Err(Error::Forbidden);
    }
    let m = &app.calls.metrics;
    let (calls, peers, hybrid) = {
        let g = app.calls.rooms.lock().unwrap();
        let peers: usize = g.values().map(|r| r.live().count()).sum();
        let hybrid = g.values().filter(|r| r.plan.mode == topology::Mode::HybridForward).count();
        (g.len(), peers, hybrid)
    };
    Ok(Json(json!({
        "signaling_bytes_in": m.bytes_in.load(Ordering::Relaxed),
        "signaling_bytes_out": m.bytes_out.load(Ordering::Relaxed),
        "signaling_messages_in": m.messages_in.load(Ordering::Relaxed),
        "signaling_messages_out": m.messages_out.load(Ordering::Relaxed),
        "media_bytes_via_server": 0,
        "active_calls": calls,
        "active_peers": peers,
        "hybrid_calls": hybrid,
        "peak_peers": m.peak_peers.load(Ordering::Relaxed),
        "joins": m.joins.load(Ordering::Relaxed),
        "relay_failovers": m.failovers.load(Ordering::Relaxed),
        "uptime_secs": app.calls.started.elapsed().as_secs(),
    })))
}

// --- Moderation -----------------------------------------------------------------

#[derive(Deserialize)]
pub struct ModerateReq {
    pub room_id: String,
    pub account_id: Uuid,
    pub action: String,
    #[serde(default)]
    pub target_room_id: Option<String>,
}

/// `POST /api/call/moderate`: server mute/deafen, disconnect, move to another voice channel.
pub async fn moderate(State(app): State<Shared>, Member(v): Member, Json(req): Json<ModerateReq>) -> Result<Json<Value>> {
    let (_, p) = server_admin::perms_of(&app, v.account_id).await?;
    let allowed = match req.action.as_str() {
        "mute" | "unmute" => p.can_mute_members,
        "deafen" | "undeafen" => p.can_deafen_members,
        "disconnect" => p.can_disconnect_members,
        "move" => p.can_move_members,
        _ => return Err(Error::Bad("invalid_action")),
    };
    if !allowed {
        return Err(Error::Forbidden);
    }
    let is_channel = app.calls.rooms.lock().unwrap().get(&req.room_id).map(|rc| rc.kind == CallKind::Channel);
    match is_channel {
        Some(true) => {}
        Some(false) => return Err(Error::Forbidden),
        None => return Err(Error::NotFound),
    }
    let mut moved_to = None;
    if req.action == "move" {
        let target = req.target_room_id.clone().ok_or(Error::Bad("missing_target"))?;
        let meta = server_admin::meta_for(&app, &target).await?.filter(|m| m.channel_type == "voice").ok_or(Error::Bad("invalid_target"))?;
        let ovs = server_admin::load_overrides(&app, Some(&target)).await?.remove(&target).unwrap_or_default();
        // Both the mover and the moved member must be allowed in the target.
        let (_, tp) = server_admin::perms_of(&app, req.account_id).await?;
        if !server_admin::channel_perms(&p, &meta, &ovs).can_connect || !server_admin::channel_perms(&tp, &meta, &ovs).can_connect {
            return Err(Error::Forbidden);
        }
        moved_to = Some((target, meta.name));
    }
    let by = json!({"id": v.account_id, "name": v.name});
    let state = {
        let mut guard = app.calls.rooms.lock().unwrap();
        let rc = guard.get_mut(&req.room_id).ok_or(Error::NotFound)?;
        let targets: Vec<String> = rc.peers.values().filter(|s| s.info.account_id == req.account_id).map(|s| s.info.peer_id.clone()).collect();
        if targets.is_empty() {
            return Err(Error::NotFound);
        }
        let mut flags = app.calls.server_flags.lock().unwrap();
        let f = flags.entry(req.account_id).or_insert((false, false));
        match req.action.as_str() {
            "mute" => f.0 = true,
            "unmute" => f.0 = false,
            "deafen" => f.1 = true,
            "undeafen" => f.1 = false,
            _ => {}
        }
        let (sm, sd) = *f;
        if !sm && !sd {
            flags.remove(&req.account_id);
        }
        drop(flags);
        for pid in &targets {
            let slot = rc.peers.get_mut(pid).unwrap();
            match req.action.as_str() {
                "disconnect" => {
                    if let Some(tx) = slot.tx.take() {
                        let _ = tx.send(Out::Close(json!({"type": "disconnected", "by": by})));
                    }
                }
                "move" => {
                    let (rid, name) = moved_to.clone().unwrap();
                    if let Some(tx) = slot.tx.take() {
                        let _ = tx.send(Out::Close(json!({"type": "moved", "room_id": rid, "name": name, "by": by})));
                    }
                }
                _ => {
                    slot.info.server_muted = sm;
                    slot.info.server_deafened = sd;
                    slot.info.muted |= sm;
                    slot.info.deafened |= sd;
                    if let Some(tx) = &slot.tx {
                        let _ = tx.send(Out::Msg(json!({"type": "moderation", "action": req.action, "by": by})));
                    }
                    let info = slot.info.clone();
                    rc.send_all(None, &json!({"type": "peer-state", "peer": info}));
                }
            }
        }
        if matches!(req.action.as_str(), "disconnect" | "move") {
            for pid in &targets {
                rc.peers.remove(pid);
                rc.send_all(None, &json!({"type": "peer-left", "peer_id": pid}));
            }
            if let Some(plan) = rc.replan() {
                rc.send_all(None, &json!({"type": "topology-update", "topology": plan}));
            }
        }
        let s = voice_state(&req.room_id, rc);
        if rc.peers.is_empty() {
            guard.remove(&req.room_id);
        }
        s
    };
    deliver(&app, state);
    Ok(Json(json!({"ok": true})))
}

// --- Ringing, history, missed calls -------------------------------------------------

#[derive(Deserialize)]
pub struct RingReq {
    pub room_id: String,
    #[serde(default)]
    pub video: bool,
}

/// `POST /api/call/ring`: rings the other participants of a DM or group DM.
pub async fn ring(State(app): State<Shared>, Member(v): Member, Json(req): Json<RingReq>) -> Result<Json<Value>> {
    let access = authorize(&app, &v, &req.room_id).await?;
    if access.kind == CallKind::Channel {
        return Err(Error::Bad("not_a_dm"));
    }
    if !app.limits.allow(&format!("ring:{}", v.account_id), crate::ratelimit::FRIEND) {
        return Err(Error::TooFast);
    }
    if let Some(existing) = app.calls.rings.lock().unwrap().values().find(|r| r.room_id == req.room_id) {
        return Ok(Json(json!({"ok": true, "call_id": existing.call_id, "already_ringing": true})));
    }
    let callees: HashSet<Uuid> = access.participants.iter().copied().filter(|a| *a != v.account_id).collect();
    let call_id = Uuid::new_v4();
    let is_group = access.kind == CallKind::GroupDm;
    sqlx::query("INSERT INTO call_history (id, room_id, caller_id, is_group, video, status) VALUES ($1, $2, $3, $4, $5, 'ringing')")
        .bind(call_id)
        .bind(&req.room_id)
        .bind(v.account_id)
        .bind(is_group)
        .bind(req.video)
        .execute(&app.db)
        .await?;
    let event = json!({
        "type": "call_ring",
        "call_id": call_id,
        "room_id": req.room_id,
        "caller": {"id": v.account_id, "name": v.name, "mxid": access.mxid},
        "video": req.video,
        "is_group": is_group,
        "timeout_ms": app.calls.ring_timeout_ms.load(Ordering::Relaxed),
    });
    for c in &callees {
        app.hub.to(c, Personal::Event(event.clone()));
    }
    app.calls.rings.lock().unwrap().insert(
        call_id,
        Ring {
            call_id,
            room_id: req.room_id.clone(),
            caller: v.account_id,
            caller_name: v.name.clone(),
            callees,
            responded: HashSet::new(),
            accepted: false,
            video: req.video,
            is_group,
        },
    );
    let timeout = Duration::from_millis(app.calls.ring_timeout_ms.load(Ordering::Relaxed));
    let bg = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(timeout).await;
        let ring = bg.calls.rings.lock().unwrap().remove(&call_id);
        if let Some(r) = ring {
            finish_ring(&bg, r, "timeout").await;
        }
    });
    Ok(Json(json!({"ok": true, "call_id": call_id})))
}

/// Ends a ring: records the outcome and the missed calls of who never answered.
async fn finish_ring(app: &Shared, r: Ring, reason: &str) {
    let status = if r.accepted {
        "accepted"
    } else {
        match reason {
            "cancel" => "cancelled",
            "declined" => "declined",
            _ => "missed",
        }
    };
    let _ = sqlx::query("UPDATE call_history SET status = $2, ended_at = CASE WHEN $2 = 'accepted' THEN NULL ELSE now() END WHERE id = $1 AND status = 'ringing'")
        .bind(r.call_id)
        .bind(status)
        .execute(&app.db)
        .await;
    let end = json!({"type": "call_ring_end", "call_id": r.call_id, "room_id": r.room_id, "reason": reason, "status": status});
    app.hub.to(&r.caller, Personal::Event(end.clone()));
    for c in &r.callees {
        app.hub.to(c, Personal::Event(end.clone()));
        if r.responded.contains(c) || reason == "declined" {
            continue;
        }
        let _ = sqlx::query(
            "INSERT INTO missed_calls (call_id, account_id, room_id, caller_id, caller_name, video) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(r.call_id)
        .bind(c)
        .bind(&r.room_id)
        .bind(r.caller)
        .bind(&r.caller_name)
        .bind(r.video)
        .execute(&app.db)
        .await;
        app.hub.to(
            c,
            Personal::Event(json!({
                "type": "call_missed",
                "call_id": r.call_id,
                "room_id": r.room_id,
                "caller": {"id": r.caller, "name": r.caller_name},
                "video": r.video,
            })),
        );
    }
}

#[derive(Deserialize)]
pub struct RespondReq {
    pub call_id: Uuid,
    pub action: String,
}

/// `POST /api/call/respond`: accept or decline (callee), cancel (caller).
pub async fn respond(State(app): State<Shared>, Member(v): Member, Json(req): Json<RespondReq>) -> Result<Json<Value>> {
    let me = v.account_id;
    let (finished, notify) = {
        let mut rings = app.calls.rings.lock().unwrap();
        let r = rings.get_mut(&req.call_id).ok_or(Error::NotFound)?;
        match req.action.as_str() {
            "cancel" if r.caller == me => (rings.remove(&req.call_id).map(|r| (r, "cancel")), None),
            "accept" | "decline" if r.callees.contains(&me) && !r.responded.contains(&me) => {
                r.responded.insert(me);
                let accept = req.action == "accept";
                r.accepted |= accept;
                let ev = json!({
                    "type": if accept { "call_accepted" } else { "call_declined" },
                    "call_id": r.call_id,
                    "room_id": r.room_id,
                    "by": {"id": me, "name": v.name},
                });
                let caller = r.caller;
                let done = !r.is_group || r.responded.len() == r.callees.len();
                let fin = if done {
                    let reason = if accept || r.accepted { "answered" } else { "declined" };
                    rings.remove(&req.call_id).map(|r| (r, reason))
                } else {
                    None
                };
                (fin, Some((caller, ev)))
            }
            "accept" | "decline" | "cancel" => return Err(Error::Forbidden),
            _ => return Err(Error::Bad("invalid_action")),
        }
    };
    if let Some((caller, ev)) = notify {
        app.hub.to(&caller, Personal::Event(ev.clone()));
        // Other devices of the responder stop ringing too.
        app.hub.to(&me, Personal::Event(json!({"type": "call_ring_end", "call_id": req.call_id, "reason": "answered_elsewhere"})));
        if req.action == "accept" {
            let _ = sqlx::query("UPDATE call_history SET status = 'accepted' WHERE id = $1 AND status = 'ringing'").bind(req.call_id).execute(&app.db).await;
        }
    }
    if let Some((r, reason)) = finished {
        finish_ring(&app, r, reason).await;
    }
    Ok(Json(json!({"ok": true})))
}

async fn my_dm_rooms(app: &Shared, v: &Viewer) -> Result<Vec<String>> {
    let mxid = mxid_of(app, v.account_id).await?.unwrap_or_default();
    Ok(sqlx::query_scalar(
        "SELECT room_id FROM dm_rooms WHERE user_a = $1 OR user_b = $1
         UNION SELECT room_id FROM group_dm_members WHERE account_id = $2",
    )
    .bind(&mxid)
    .bind(v.account_id)
    .fetch_all(&app.db)
    .await?)
}

/// `GET /api/call/history`: calls of my DMs and my missed calls.
pub async fn history(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let rooms = my_dm_rooms(&app, &v).await?;
    type H = (Uuid, String, Uuid, String, bool, bool, String, time::OffsetDateTime, Option<time::OffsetDateTime>);
    let calls: Vec<H> = sqlx::query_as(
        "SELECT h.id, h.room_id, h.caller_id, m.name, h.is_group, h.video, h.status, h.started_at, h.ended_at
         FROM call_history h JOIN members m ON m.account_id = h.caller_id
         WHERE h.room_id = ANY($1) ORDER BY h.started_at DESC LIMIT 50",
    )
    .bind(&rooms)
    .fetch_all(&app.db)
    .await?;
    type M = (i64, Uuid, String, Uuid, String, bool, bool, time::OffsetDateTime);
    let missed: Vec<M> = sqlx::query_as(
        "SELECT id, call_id, room_id, caller_id, caller_name, video, seen, created_at FROM missed_calls
         WHERE account_id = $1 ORDER BY created_at DESC LIMIT 50",
    )
    .bind(v.account_id)
    .fetch_all(&app.db)
    .await?;
    let ts = crate::auth::rfc3339;
    Ok(Json(json!({
        "calls": calls.iter().map(|(id, room_id, caller_id, caller_name, is_group, video, status, started, ended)| json!({
            "id": id, "room_id": room_id, "caller": {"id": caller_id, "name": caller_name}, "is_group": is_group,
            "video": video, "status": status, "started_at": ts(*started), "ended_at": ended.map(ts),
        })).collect::<Vec<_>>(),
        "missed": missed.iter().map(|(id, call_id, room_id, caller_id, caller_name, video, seen, at)| json!({
            "id": id, "call_id": call_id, "room_id": room_id, "caller": {"id": caller_id, "name": caller_name},
            "video": video, "seen": seen, "created_at": ts(*at),
        })).collect::<Vec<_>>(),
        "unseen": missed.iter().filter(|m| !m.6).count(),
    })))
}

#[derive(Deserialize)]
pub struct AckReq {
    #[serde(default)]
    pub room_id: Option<String>,
}

/// `POST /api/call/history/ack`: marks my missed calls (of one room, or all) as seen.
pub async fn history_ack(State(app): State<Shared>, Member(v): Member, Json(req): Json<AckReq>) -> Result<Json<Value>> {
    let n = sqlx::query("UPDATE missed_calls SET seen = true WHERE account_id = $1 AND NOT seen AND ($2::text IS NULL OR room_id = $2)")
        .bind(v.account_id)
        .bind(req.room_id)
        .execute(&app.db)
        .await?
        .rows_affected();
    app.hub.to(&v.account_id, Personal::Event(json!({"type": "missed_calls_seen"})));
    Ok(Json(json!({"ok": true, "updated": n})))
}

// --- Direct messages: 1-on-1 and groups --------------------------------------------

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

/// End-to-end encryption for private conversations (Megolm). The provisioning
/// account that creates the room has no crypto devices, so clients never share
/// room keys with it: it can manage membership but cannot read messages.
static ENCRYPTION_STATE: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    json!({"type": "m.room.encryption", "state_key": "", "content": {"algorithm": "m.megolm.v1.aes-sha2"}})
});

/// DMs created before encryption was on: turn it on for every new message.
/// Earlier plaintext history stays as it was (Matrix cannot encrypt it after the fact).
async fn ensure_encrypted(hs: &str, token: &str, room_id: &str) {
    let path = format!("/_matrix/client/v3/rooms/{}/state/m.room.encryption/", pct(room_id));
    if mx_admin_req(hs, token, "GET", &path, None).await.is_err() {
        let _ = mx_admin_req(hs, token, "PUT", &path, Some(ENCRYPTION_STATE["content"].clone())).await;
    }
}

pub(crate) async fn mx_admin_req(hs: &str, token: &str, method: &str, path: &str, body: Option<Value>) -> std::result::Result<Value, String> {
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
        .map(|(account_id, name, lp)| DmMember { account_id, name, mxid: format!("@{lp}:{domain}") })
        .collect();
    Ok(Json(json!({ "members": list })))
}

/// `GET /api/dm/list`: my 1-on-1 and group DMs with their participants.
/// Online status is only shown for friends, as everywhere else.
pub async fn dm_list(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let domain = app.config.matrix_domain.clone();
    let Some(my_mxid) = mxid_of(&app, v.account_id).await? else {
        return Ok(Json(json!({ "dms": [] })));
    };
    let friends: HashSet<Uuid> = crate::friends::friend_ids(&app, v.account_id).await.into_iter().collect();
    let people: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT u.account_id, m.name, u.localpart FROM matrix_users u JOIN members m ON m.account_id = u.account_id")
            .fetch_all(&app.db)
            .await?;
    let by_mxid: HashMap<String, (Uuid, String)> = people.iter().map(|(a, n, l)| (format!("@{l}:{domain}"), (*a, n.clone()))).collect();
    let by_account: HashMap<Uuid, (String, String)> = people.into_iter().map(|(a, n, l)| (a, (n, format!("@{l}:{domain}")))).collect();
    let person = |a: Uuid, name: &str, mxid: &str| {
        json!({"account_id": a, "name": name, "mxid": mxid, "online": friends.contains(&a) && app.hub.online(&a)})
    };
    let mut dms = vec![];
    let rows = sqlx::query_as::<_, (String, String, String)>(
        "SELECT room_id, user_a, user_b FROM dm_rooms WHERE user_a = $1 OR user_b = $1 ORDER BY created_at DESC",
    )
    .bind(&my_mxid)
    .fetch_all(&app.db)
    .await?;
    for (room_id, ua, ub) in rows {
        let other = if ua == my_mxid { ub } else { ua };
        let (aid, name) = by_mxid.get(&other).cloned().unwrap_or((Uuid::nil(), other.clone()));
        dms.push(json!({
            "room_id": room_id, "kind": "direct", "name": name,
            "other_mxid": other, "other_name": name,
            "participants": [person(aid, &name, &other)],
        }));
    }
    let groups = sqlx::query_as::<_, (String, String)>(
        "SELECT g.room_id, g.name FROM group_dm_rooms g JOIN group_dm_members m ON m.room_id = g.room_id
         WHERE m.account_id = $1 ORDER BY g.created_at DESC",
    )
    .bind(v.account_id)
    .fetch_all(&app.db)
    .await?;
    for (room_id, name) in groups {
        let members: Vec<Uuid> = sqlx::query_scalar("SELECT account_id FROM group_dm_members WHERE room_id = $1 ORDER BY joined_at")
            .bind(&room_id)
            .fetch_all(&app.db)
            .await?;
        let participants: Vec<Value> = members
            .iter()
            .filter(|a| **a != v.account_id)
            .filter_map(|a| by_account.get(a).map(|(n, m)| person(*a, n, m)))
            .collect();
        dms.push(json!({ "room_id": room_id, "kind": "group", "name": name, "participants": participants }));
    }
    Ok(Json(json!({ "dms": dms })))
}

fn dm_created(app: &Shared, who: &[Uuid], room_id: &str, kind: &str) {
    for a in who {
        app.hub.to(a, Personal::Event(json!({"type": "dm_created", "room_id": room_id, "kind": kind})));
    }
}

pub async fn dm_open(State(app): State<Shared>, Member(v): Member, Json(req): Json<OpenDmReq>) -> Result<Json<Value>> {
    let token = app.config.matrix_admin_token.clone().ok_or(Error::NotFound)?;
    let domain = &app.config.matrix_domain;
    let hs = &app.config.matrix_homeserver;
    let my_mxid = mxid_of(&app, v.account_id).await?.ok_or(Error::Bad("no_matrix_user"))?;
    let target = req.target_mxid.trim().to_owned();
    if target.is_empty() || target == my_mxid || !target.starts_with('@') || !target.ends_with(&format!(":{domain}")) {
        return Err(Error::Bad("invalid_target"));
    }
    let target_account = accounts_of_mxids(&app, std::slice::from_ref(&target)).await?.pop().ok_or(Error::Bad("invalid_target"))?;
    let (ua, ub) = if my_mxid < target { (my_mxid.clone(), target.clone()) } else { (target.clone(), my_mxid.clone()) };

    if let Some(existing) = sqlx::query_scalar::<_, String>("SELECT room_id FROM dm_rooms WHERE user_a = $1 AND user_b = $2")
        .bind(&ua)
        .bind(&ub)
        .fetch_optional(&app.db)
        .await?
    {
        for u in [&my_mxid, &target] {
            let _ = mx_admin_req(hs, &token, "POST", &format!("/_matrix/client/v3/rooms/{}/invite", pct(&existing)), Some(json!({"user_id": u}))).await;
        }
        ensure_encrypted(hs, &token, &existing).await;
        return Ok(Json(json!({ "room_id": existing, "created": false })));
    }
    let target_name: String = sqlx::query_scalar("SELECT name FROM members WHERE account_id = $1")
        .bind(target_account)
        .fetch_one(&app.db)
        .await?;
    let created = mx_admin_req(
        hs,
        &token,
        "POST",
        "/_matrix/client/v3/createRoom",
        Some(json!({
            "name": format!("{} & {}", v.name, target_name),
            "preset": "trusted_private_chat",
            "initial_state": [ENCRYPTION_STATE.clone()],
            "is_direct": true,
            "invite": [my_mxid, target],
            "power_level_content_override": { "events_default": 0, "invite": 100, "kick": 100, "ban": 100, "state_default": 100 }
        })),
    )
    .await
    .map_err(|_| Error::Bad("create_dm_failed"))?;
    let room_id = created.get("room_id").and_then(Value::as_str).unwrap_or("").to_owned();
    if room_id.is_empty() {
        return Err(Error::Bad("create_dm_failed"));
    }
    sqlx::query("INSERT INTO dm_rooms (user_a, user_b, room_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(&ua)
        .bind(&ub)
        .bind(&room_id)
        .execute(&app.db)
        .await?;
    dm_created(&app, &[v.account_id, target_account], &room_id, "direct");
    Ok(Json(json!({ "room_id": room_id, "created": true })))
}

#[derive(Deserialize)]
pub struct GroupDmReq {
    #[serde(default)]
    pub name: Option<String>,
    pub member_ids: Vec<Uuid>,
}

/// Members that exist, are not banned and have a Matrix identity.
async fn valid_people(app: &Shared, ids: &[Uuid]) -> Result<Vec<(Uuid, String, String)>> {
    let domain = &app.config.matrix_domain;
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT m.account_id, m.name, u.localpart FROM members m JOIN matrix_users u ON u.account_id = m.account_id
         WHERE m.account_id = ANY($1) AND (m.banned_until IS NULL OR m.banned_until <= now())",
    )
    .bind(ids)
    .fetch_all(&app.db)
    .await?;
    Ok(rows.into_iter().map(|(a, n, l)| (a, n, format!("@{l}:{domain}"))).collect())
}

async fn create_group(app: &Shared, token: &str, creator: Uuid, name: &str, people: &[(Uuid, String, String)]) -> Result<String> {
    let invites: Vec<&String> = people.iter().map(|(_, _, m)| m).collect();
    let created = mx_admin_req(
        &app.config.matrix_homeserver,
        token,
        "POST",
        "/_matrix/client/v3/createRoom",
        Some(json!({
            "name": name,
            "preset": "trusted_private_chat",
            "initial_state": [ENCRYPTION_STATE.clone()],
            "is_direct": false,
            "invite": invites,
            "power_level_content_override": { "events_default": 0, "invite": 100, "kick": 100, "ban": 100, "state_default": 100 }
        })),
    )
    .await
    .map_err(|_| Error::Bad("create_dm_failed"))?;
    let room_id = created.get("room_id").and_then(Value::as_str).unwrap_or("").to_owned();
    if room_id.is_empty() {
        return Err(Error::Bad("create_dm_failed"));
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("INSERT INTO group_dm_rooms (room_id, name, creator_id) VALUES ($1, $2, $3)").bind(&room_id).bind(name).bind(creator).execute(&mut *tx).await?;
    for (a, _, m) in people {
        sqlx::query("INSERT INTO group_dm_members (room_id, account_id, mxid) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(&room_id)
            .bind(a)
            .bind(m)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let ids: Vec<Uuid> = people.iter().map(|(a, _, _)| *a).collect();
    dm_created(app, &ids, &room_id, "group");
    Ok(room_id)
}

/// `POST /api/dm/group`: a group DM with 2 to 9 other members.
pub async fn dm_group(State(app): State<Shared>, Member(v): Member, Json(req): Json<GroupDmReq>) -> Result<Json<Value>> {
    let token = app.config.matrix_admin_token.clone().ok_or(Error::NotFound)?;
    let mut ids: Vec<Uuid> = req.member_ids.into_iter().filter(|a| *a != v.account_id).collect();
    ids.sort();
    ids.dedup();
    if ids.len() < 2 || ids.len() + 1 > MAX_GROUP_DM {
        return Err(Error::Bad("invalid_group_size"));
    }
    if !app.limits.allow(&format!("dm-group:{}", v.account_id), crate::ratelimit::FRIEND) {
        return Err(Error::TooFast);
    }
    ids.push(v.account_id);
    let people = valid_people(&app, &ids).await?;
    if people.len() != ids.len() {
        return Err(Error::Bad("invalid_target"));
    }
    let name = match req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => crate::text::name(n),
        None => {
            let mut names: Vec<&str> = people.iter().map(|(_, n, _)| n.as_str()).collect();
            names.sort();
            names.join(", ").chars().take(80).collect()
        }
    };
    let room_id = create_group(&app, &token, v.account_id, &name, &people).await?;
    Ok(Json(json!({"room_id": room_id, "name": name, "created": true})))
}

#[derive(Deserialize)]
pub struct AddParticipantsReq {
    pub member_ids: Vec<Uuid>,
}

/// `POST /api/dm/{room_id}/participants`: adds people to a group DM; on a 1-on-1
/// DM it starts a new group with both participants, as Discord does.
pub async fn dm_add_participants(
    State(app): State<Shared>,
    Member(v): Member,
    Path(room_id): Path<String>,
    Json(req): Json<AddParticipantsReq>,
) -> Result<Json<Value>> {
    let token = app.config.matrix_admin_token.clone().ok_or(Error::NotFound)?;
    let access = authorize_dm_only(&app, &v, &room_id).await?;
    let mut ids: Vec<Uuid> = req.member_ids.into_iter().filter(|a| !access.contains(a)).collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() || access.len() + ids.len() > MAX_GROUP_DM {
        return Err(Error::Bad("invalid_group_size"));
    }
    let new_people = valid_people(&app, &ids).await?;
    if new_people.len() != ids.len() {
        return Err(Error::Bad("invalid_target"));
    }
    let is_group = sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM group_dm_rooms WHERE room_id = $1)").bind(&room_id).fetch_one(&app.db).await?;
    if !is_group {
        let mut all = access.clone();
        all.extend(ids);
        let people = valid_people(&app, &all).await?;
        let mut names: Vec<&str> = people.iter().map(|(_, n, _)| n.as_str()).collect();
        names.sort();
        let name: String = names.join(", ").chars().take(80).collect();
        let new_room = create_group(&app, &token, v.account_id, &name, &people).await?;
        return Ok(Json(json!({"room_id": new_room, "created": true})));
    }
    for (a, _, m) in &new_people {
        let _ = mx_admin_req(&app.config.matrix_homeserver, &token, "POST", &format!("/_matrix/client/v3/rooms/{}/invite", pct(&room_id)), Some(json!({"user_id": m}))).await;
        sqlx::query("INSERT INTO group_dm_members (room_id, account_id, mxid) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(&room_id)
            .bind(a)
            .bind(m)
            .execute(&app.db)
            .await?;
    }
    let added: Vec<Uuid> = new_people.iter().map(|(a, _, _)| *a).collect();
    dm_created(&app, &added, &room_id, "group");
    for a in &access {
        app.hub.to(a, Personal::Event(json!({"type": "dm_updated", "room_id": room_id})));
    }
    Ok(Json(json!({"room_id": room_id, "created": false, "added": added})))
}

/// The participants of a DM I am in (no Matrix round-trip: DM rows are ours).
async fn authorize_dm_only(app: &Shared, v: &Viewer, room_id: &str) -> Result<Vec<Uuid>> {
    let mxid = mxid_of(app, v.account_id).await?.ok_or(Error::Forbidden)?;
    if let Some((ua, ub)) = sqlx::query_as::<_, (String, String)>("SELECT user_a, user_b FROM dm_rooms WHERE room_id = $1").bind(room_id).fetch_optional(&app.db).await? {
        if ua != mxid && ub != mxid {
            return Err(Error::Forbidden);
        }
        return accounts_of_mxids(app, &[ua, ub]).await;
    }
    let members: Vec<Uuid> = sqlx::query_scalar("SELECT account_id FROM group_dm_members WHERE room_id = $1").bind(room_id).fetch_all(&app.db).await?;
    if !members.contains(&v.account_id) {
        return Err(Error::Forbidden);
    }
    Ok(members)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha1_matches_fips_vectors() {
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn hmac_sha1_matches_rfc_2202() {
        assert_eq!(hex(&hmac_sha1(&[0x0b; 20], b"Hi There")), "b617318655057264e28bc0b6fb378c8ef146be00");
        assert_eq!(hex(&hmac_sha1(b"Jefe", b"what do ya want for nothing?")), "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
        assert_eq!(hex(&hmac_sha1(&[0xaa; 20], &[0xdd; 50])), "125d7342b9ac11cd91a39af48aa17b4f63f175d3");
        // Key longer than one block is hashed first.
        assert_eq!(
            hex(&hmac_sha1(&[0xaa; 80], b"Test Using Larger Than Block-Size Key - Hash Key First")),
            "aa4ae5e15272d00e95705637ce8a3b55ed402112"
        );
    }

    #[test]
    fn turn_credentials_follow_the_coturn_rest_scheme() {
        let (user, pass) = turn_credentials("s3cret", Uuid::nil(), 1_000, 3_600);
        assert_eq!(user, "4600:00000000000000000000000000000000");
        let expected = base64::engine::general_purpose::STANDARD.encode(hmac_sha1(b"s3cret", user.as_bytes()));
        assert_eq!(pass, expected);
    }
}
