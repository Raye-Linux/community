//! Calls over real sockets: who may join which call, what others can see of
//! it, server-enforced state and moderation, topology and failover, ringing
//! and missed calls, and the production fail-closed membership check.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn serve(app: &App) -> std::net::SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let r = app.router.clone();
    tokio::spawn(async move {
        axum::serve(l, r.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
    });
    addr
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

async fn connect(addr: std::net::SocketAddr, u: &User, path: &str) -> Result<Ws, String> {
    let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
    req.headers_mut().insert("cookie", u.cookie.parse().unwrap());
    req.headers_mut().insert("origin", BASE.parse().unwrap());
    tokio_tungstenite::connect_async(req).await.map(|(s, _)| s).map_err(|e| e.to_string())
}

async fn call(addr: std::net::SocketAddr, u: &User, room: &str) -> Result<Ws, String> {
    connect(addr, u, &format!("/api/call/ws?room={}", enc(room))).await
}

async fn next_of(ws: &mut Ws, kind: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(t))) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["type"] == kind {
                        return v;
                    }
                }
                Some(Ok(_)) => {}
                other => panic!("closed while waiting for {kind}: {other:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {kind} event"))
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

struct Bench {
    app: App,
    joined: Arc<FakeMembership>,
    addr: std::net::SocketAddr,
}

impl Bench {
    async fn new() -> Option<Bench> {
        let joined = Arc::new(FakeMembership::default());
        let app = app_calls(joined.clone()).await?;
        let addr = serve(&app).await;
        Some(Bench { app, joined, addr })
    }

    /// A signed-in member with a Matrix identity.
    async fn person(&self, name: &str, edit: impl FnOnce(&mut Value)) -> (User, String) {
        let u = self.app.sign_in_with(Uuid::new_v4(), name, edit).await;
        let lp = format!("raye-{}", name.to_lowercase());
        sqlx::query("INSERT INTO matrix_users (account_id, localpart) VALUES ($1, $2)").bind(u.id).bind(&lp).execute(&self.app.pool).await.unwrap();
        (u, format!("@{lp}:rayelinux.com"))
    }

    async fn voice(&self, room: &str, private: bool, limit: i32) {
        sqlx::query("INSERT INTO channel_metadata (room_id, channel_type, name, is_private, user_limit) VALUES ($1, 'voice', $1, $2, $3)")
            .bind(room)
            .bind(private)
            .bind(limit)
            .execute(&self.app.pool)
            .await
            .unwrap();
    }

    fn join(&self, room: &str, mxid: &str) {
        self.joined.0.lock().unwrap().insert((room.to_owned(), mxid.to_owned()));
    }
}

fn refused(r: Result<Ws, String>, code: &str) {
    match r {
        Ok(_) => panic!("expected HTTP {code}, the call opened"),
        Err(e) => assert!(e.contains(code), "{e}"),
    }
}

#[tokio::test]
async fn only_authorized_members_join_a_voice_channel() {
    let Some(b) = Bench::new().await else { return };
    let (ana, ana_mx) = b.person("Ana", |_| {}).await;
    let (bob, bob_mx) = b.person("Bob", |p| p["badges"] = json!(["beta-tester"])).await;
    b.voice("!pub:rayelinux.com", false, 0).await;
    b.voice("!priv:rayelinux.com", true, 0).await;
    sqlx::query("INSERT INTO channel_metadata (room_id, channel_type, name) VALUES ('!text:rayelinux.com', 'text', 'general')")
        .execute(&b.app.pool)
        .await
        .unwrap();

    // Permission alone is not enough: the Matrix membership must be there too.
    refused(call(b.addr, &ana, "!pub:rayelinux.com").await, "403");
    b.join("!pub:rayelinux.com", &ana_mx);
    let mut ws = call(b.addr, &ana, "!pub:rayelinux.com").await.unwrap();
    let w = next_of(&mut ws, "welcome").await;
    assert_eq!(w["topology"]["mode"], "direct_mesh");
    assert_eq!(w["perms"]["can_speak"], true);

    for room in ["!text:rayelinux.com", "!nope:rayelinux.com", "!priv:rayelinux.com"] {
        b.join(room, &ana_mx);
        refused(call(b.addr, &ana, room).await, "403");
    }
    // A private channel opens to a role allowed by an override.
    b.join("!priv:rayelinux.com", &bob_mx);
    refused(call(b.addr, &bob, "!priv:rayelinux.com").await, "403");
    sqlx::query("INSERT INTO channel_overrides (room_id, role_id, allow_view) VALUES ('!priv:rayelinux.com', 'beta-tester', true)")
        .execute(&b.app.pool)
        .await
        .unwrap();
    let mut bws = call(b.addr, &bob, "!priv:rayelinux.com").await.unwrap();
    next_of(&mut bws, "welcome").await;

    // Ana sees the public call, not the private one.
    let (_, active) = b.app.req(&ana, Method::GET, "/api/call/active", None).await;
    assert!(active["calls"]["!pub:rayelinux.com"].is_array(), "{active}");
    assert!(active["calls"].get("!priv:rayelinux.com").is_none(), "{active}");
    let (_, active) = b.app.req(&bob, Method::GET, "/api/call/active", None).await;
    assert!(active["calls"]["!priv:rayelinux.com"].is_array());

    // Channel metadata only lists what the member may see.
    let (_, meta) = b.app.req(&ana, Method::GET, "/api/channels/meta", None).await;
    let ids: Vec<&str> = meta["channels"].as_array().unwrap().iter().map(|c| c["room_id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"!pub:rayelinux.com") && !ids.contains(&"!priv:rayelinux.com"), "{ids:?}");
    assert_eq!(meta["permissions"]["is_admin"], false);
    b.app.drop_db().await;
}

#[tokio::test]
async fn dm_calls_are_for_participants_only_and_user_limits_hold() {
    let Some(b) = Bench::new().await else { return };
    let (ana, ana_mx) = b.person("Ana", |_| {}).await;
    let (bob, bob_mx) = b.person("Bob", |_| {}).await;
    let (eve, eve_mx) = b.person("Eve", |_| {}).await;
    let (ua, ub) = if ana_mx < bob_mx { (&ana_mx, &bob_mx) } else { (&bob_mx, &ana_mx) };
    sqlx::query("INSERT INTO dm_rooms (user_a, user_b, room_id) VALUES ($1, $2, '!dm:rayelinux.com')").bind(ua).bind(ub).execute(&b.app.pool).await.unwrap();
    for m in [&ana_mx, &bob_mx, &eve_mx] {
        b.join("!dm:rayelinux.com", m);
    }
    let mut a = call(b.addr, &ana, "!dm:rayelinux.com").await.unwrap();
    next_of(&mut a, "welcome").await;
    refused(call(b.addr, &eve, "!dm:rayelinux.com").await, "403");
    let (_, active) = b.app.req(&eve, Method::GET, "/api/call/active", None).await;
    assert_eq!(active["calls"], json!({}), "a DM call never leaks to others");
    let mut bw = call(b.addr, &bob, "!dm:rayelinux.com").await.unwrap();
    let w = next_of(&mut bw, "welcome").await;
    assert_eq!(w["peers"].as_array().unwrap().len(), 1);
    next_of(&mut a, "peer-joined").await;

    b.voice("!small:rayelinux.com", false, 1).await;
    b.join("!small:rayelinux.com", &ana_mx);
    b.join("!small:rayelinux.com", &eve_mx);
    let mut first = call(b.addr, &eve, "!small:rayelinux.com").await.unwrap();
    next_of(&mut first, "welcome").await;
    // Ana's DM call is replaced when she moves; the channel is full for her.
    refused(call(b.addr, &ana, "!small:rayelinux.com").await, "409");
    b.app.drop_db().await;
}

#[tokio::test]
async fn production_membership_check_fails_closed_without_a_matrix_token() {
    let Some(app) = app_matrix().await else { return };
    let addr = serve(&app).await;
    let u = app.sign_in_with(Uuid::new_v4(), "Root", |p| p["role"] = json!("staff")).await;
    sqlx::query("INSERT INTO matrix_users (account_id, localpart) VALUES ($1, 'raye-root')").bind(u.id).execute(&app.pool).await.unwrap();
    sqlx::query("INSERT INTO channel_metadata (room_id, channel_type, name) VALUES ('!v:rayelinux.com', 'voice', 'v')").execute(&app.pool).await.unwrap();
    // Full permissions, but nothing can confirm the Matrix membership: refused.
    refused(call(addr, &u, "!v:rayelinux.com").await, "403");
    app.drop_db().await;
}

#[tokio::test]
async fn only_administrators_manage_the_server() {
    let Some(b) = Bench::new().await else { return };
    let (ana, _) = b.person("Ana", |_| {}).await;
    let (bob, _) = b.person("Bob", |_| {}).await;
    let room = "!v:rayelinux.com";
    b.voice(room, false, 0).await;
    let chan = format!("/api/server/channels/{}", enc(room));
    let attempts = [
        (Method::POST, "/api/server/channels".to_string(), json!({"name": "mine", "kind": "voice"})),
        (Method::POST, "/api/server/categories".to_string(), json!({"name": "Mine"})),
        (Method::PUT, format!("/api/server/categories/{}", enc("!c:rayelinux.com")), json!({"name": "Mine"})),
        (Method::DELETE, format!("/api/server/categories/{}", enc("!c:rayelinux.com")), json!({})),
        (Method::PUT, chan.clone(), json!({"name": "renamed", "user_limit": 99})),
        (Method::DELETE, chan, json!({})),
        (Method::POST, "/api/server/channels/reorder".to_string(), json!({"items": [{"room_id": room, "position": 0}]})),
        (Method::POST, "/api/server/roles".to_string(), json!({"name": "Mine", "color": "#ffffff", "power_level": 100, "permissions": {"administrator": true}})),
        (Method::PUT, format!("/api/server/members/{}/roles", ana.id), json!({"role_ids": ["admin"]})),
        (Method::PUT, format!("/api/server/members/{}/roles", bob.id), json!({"role_ids": ["admin"]})),
        (Method::POST, "/api/channels".to_string(), json!({"slug": "mine", "name": "mine", "topic": ""})),
    ];
    for (method, path, body) in attempts {
        let (s, _) = b.app.req(&ana, method.clone(), &path, Some(body)).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "a member reached {method} {path}");
    }
    let n: (i64,) = sqlx::query_as("SELECT count(*) FROM channel_metadata").fetch_one(&b.app.pool).await.unwrap();
    assert_eq!(n.0, 1, "nothing was created");
    assert_eq!(b.app.req(&ana, Method::GET, "/api/server/state", None).await.0, StatusCode::FORBIDDEN);
    let (s, meta) = b.app.req(&ana, Method::GET, "/api/channels/meta", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((meta["permissions"]["is_admin"].as_bool(), meta["permissions"]["can_manage_channels"].as_bool()), (Some(false), Some(false)));
    // Private conversations stay open to everyone.
    let (s, _) = b.app.req(&ana, Method::GET, "/api/dm/members", None).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn the_server_enforces_mutes_and_moderators_act() {
    let Some(b) = Bench::new().await else { return };
    let (ana, ana_mx) = b.person("Ana", |_| {}).await;
    let (mo, mo_mx) = b.person("Mo", |p| p["role"] = json!("moderator")).await;
    let room = "!v:rayelinux.com";
    b.voice(room, false, 0).await;
    b.voice("!afk:rayelinux.com", false, 0).await;
    b.join(room, &ana_mx);
    b.join(room, &mo_mx);
    let mut a = call(b.addr, &ana, room).await.unwrap();
    next_of(&mut a, "welcome").await;
    let mut m = call(b.addr, &mo, room).await.unwrap();
    next_of(&mut m, "welcome").await;

    let body = |action: &str| json!({"room_id": room, "account_id": ana.id, "action": action});
    let (s, _) = b.app.req(&ana, Method::POST, "/api/call/moderate", Some(json!({"room_id": room, "account_id": mo.id, "action": "mute"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "members cannot mute others");
    let (s, _) = b.app.req(&mo, Method::POST, "/api/call/moderate", Some(body("mute"))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(next_of(&mut a, "moderation").await["action"], "mute");
    let st = next_of(&mut m, "peer-state").await;
    assert_eq!(st["peer"]["server_muted"], true);
    // Unmuting oneself while server-muted is ignored.
    send(&mut a, json!({"type": "state", "muted": false})).await;
    assert_eq!(next_of(&mut m, "peer-state").await["peer"]["muted"], true);
    // Move: the target must be a voice channel both may connect to.
    let (s, _) = b.app.req(&mo, Method::POST, "/api/call/moderate", Some(json!({"room_id": room, "account_id": ana.id, "action": "move", "target_room_id": "!afk:rayelinux.com"}))).await;
    assert_eq!(s, StatusCode::OK);
    let moved = next_of(&mut a, "moved").await;
    assert_eq!(moved["room_id"], "!afk:rayelinux.com");
    assert_eq!(next_of(&mut m, "peer-left").await["peer_id"].as_str().is_some(), true);
    // Back in the channel, still server-muted; then disconnected.
    let mut a = call(b.addr, &ana, room).await.unwrap();
    assert_eq!(next_of(&mut a, "welcome").await["peer"]["server_muted"], true);
    let (s, _) = b.app.req(&mo, Method::POST, "/api/call/moderate", Some(body("disconnect"))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(next_of(&mut a, "disconnected").await["by"]["name"], "Mo");
    b.app.drop_db().await;
}

fn good_telemetry() -> Value {
    json!({"rtt_ms": 20, "loss_pct": 0, "jitter_ms": 3, "upload_kbps": 20000, "download_kbps": 50000,
           "cpu_cores": 8, "is_desktop": true, "nat_type": "host", "quality_limitation": "none",
           "relay_consent": true, "max_relay_kbps": 4000})
}

#[tokio::test]
async fn five_consenting_desktops_forward_and_a_lost_relay_fails_over() {
    let Some(b) = Bench::new().await else { return };
    let room = "!big:rayelinux.com";
    b.voice(room, false, 0).await;
    let mut socks = vec![];
    for i in 0..5 {
        let (u, mx) = b.person(&format!("P{i}"), |_| {}).await;
        b.join(room, &mx);
        let mut ws = call(b.addr, &u, room).await.unwrap();
        let w = next_of(&mut ws, "welcome").await;
        socks.push((w["peer"]["peer_id"].as_str().unwrap().to_owned(), ws));
    }
    for (_, ws) in socks.iter_mut() {
        send(ws, json!({"type": "telemetry", "data": good_telemetry()})).await;
    }
    // Read updates until the plan is hybrid.
    let plan = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let p = next_of(&mut socks[0].1, "topology-update").await;
            if p["topology"]["relay_ids"].as_array().is_some_and(|r| r.len() >= 2) {
                return p["topology"].clone();
            }
        }
    })
    .await
    .expect("no hybrid plan");
    let relays: Vec<String> = plan["relay_ids"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_owned()).collect();
    assert!(relays.len() >= 2);
    assert_eq!(plan["leaf_assignments"].as_object().unwrap().len() + relays.len(), 5);

    // A relay vanishes without a goodbye: it is planned out at once.
    let idx = socks.iter().position(|(p, _)| relays.contains(p)).unwrap();
    let (gone, ws) = socks.remove(idx);
    drop(ws);
    let watcher = &mut socks[0].1;
    let stale = next_of(watcher, "peer-stale").await;
    assert_eq!(stale["peer_id"], gone.as_str());
    let after = next_of(watcher, "topology-update").await["topology"].clone();
    assert!(!after["relay_ids"].as_array().unwrap().iter().any(|r| r == gone.as_str()));
    assert!(after["epoch"].as_u64() > plan["epoch"].as_u64());
    b.app.drop_db().await;
}

#[tokio::test]
async fn ringing_declines_and_missed_calls_are_recorded() {
    let Some(b) = Bench::new().await else { return };
    let (ana, ana_mx) = b.person("Ana", |_| {}).await;
    let (bob, bob_mx) = b.person("Bob", |_| {}).await;
    let (eve, _) = b.person("Eve", |_| {}).await;
    let (ua, ub) = if ana_mx < bob_mx { (&ana_mx, &bob_mx) } else { (&bob_mx, &ana_mx) };
    sqlx::query("INSERT INTO dm_rooms (user_a, user_b, room_id) VALUES ($1, $2, '!dm:rayelinux.com')").bind(ua).bind(ub).execute(&b.app.pool).await.unwrap();
    b.join("!dm:rayelinux.com", &ana_mx);
    b.join("!dm:rayelinux.com", &bob_mx);
    let mut ana_feed = connect(b.addr, &ana, "/api/ws").await.unwrap();
    let mut bob_feed = connect(b.addr, &bob, "/api/ws").await.unwrap();
    next_of(&mut bob_feed, "hello").await;
    next_of(&mut ana_feed, "hello").await;

    let (s, _) = b.app.req(&eve, Method::POST, "/api/call/ring", Some(json!({"room_id": "!dm:rayelinux.com"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "outsiders cannot ring a DM");

    // Declined.
    let (_, r) = b.app.req(&ana, Method::POST, "/api/call/ring", Some(json!({"room_id": "!dm:rayelinux.com", "video": true}))).await;
    let call_id = r["call_id"].as_str().unwrap().to_owned();
    let rang = next_of(&mut bob_feed, "call_ring").await;
    assert_eq!(rang["caller"]["name"], "Ana");
    assert_eq!(rang["video"], true);
    let (s, _) = b.app.req(&ana, Method::POST, "/api/call/respond", Some(json!({"call_id": call_id, "action": "accept"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "the caller cannot answer for the callee");
    b.app.req(&bob, Method::POST, "/api/call/respond", Some(json!({"call_id": call_id, "action": "decline"}))).await;
    next_of(&mut ana_feed, "call_declined").await;

    // Unanswered: missed after the timeout, then acknowledged.
    b.app.state.calls.ring_timeout_ms.store(300, std::sync::atomic::Ordering::Relaxed);
    b.app.req(&ana, Method::POST, "/api/call/ring", Some(json!({"room_id": "!dm:rayelinux.com"}))).await;
    next_of(&mut bob_feed, "call_ring").await;
    let missed = next_of(&mut bob_feed, "call_missed").await;
    assert_eq!(missed["caller"]["name"], "Ana");
    let (_, h) = b.app.req(&bob, Method::GET, "/api/call/history", None).await;
    assert_eq!(h["unseen"], 1, "{h}");
    let statuses: Vec<&str> = h["calls"].as_array().unwrap().iter().map(|c| c["status"].as_str().unwrap()).collect();
    assert_eq!(statuses, ["missed", "declined"]);
    let (_, eh) = b.app.req(&eve, Method::GET, "/api/call/history", None).await;
    assert_eq!(eh["calls"], json!([]), "history is private to participants");
    b.app.req(&bob, Method::POST, "/api/call/history/ack", Some(json!({}))).await;
    let (_, h) = b.app.req(&bob, Method::GET, "/api/call/history", None).await;
    assert_eq!(h["unseen"], 0);
    b.app.drop_db().await;
}

#[tokio::test]
async fn ice_and_metrics() {
    let Some(b) = Bench::new().await else { return };
    let (ana, ana_mx) = b.person("Ana", |_| {}).await;
    let (root, _) = b.person("Root", |p| p["role"] = json!("staff")).await;
    let (_, ice) = b.app.req(&ana, Method::GET, "/api/call/ice", None).await;
    assert_eq!(ice["turn"], false);
    assert!(ice["ice_servers"][0]["urls"].as_array().unwrap().iter().any(|u| u.as_str().unwrap().starts_with("stun:")));
    let (s, _) = b.app.req(&ana, Method::GET, "/api/call/metrics", None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    b.voice("!v:rayelinux.com", false, 0).await;
    b.join("!v:rayelinux.com", &ana_mx);
    let mut a = call(b.addr, &ana, "!v:rayelinux.com").await.unwrap();
    next_of(&mut a, "welcome").await;
    send(&mut a, json!({"type": "hb"})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (s, m) = b.app.req(&root, Method::GET, "/api/call/metrics", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(m["signaling_bytes_out"].as_u64().unwrap() > 100, "{m}");
    assert!(m["signaling_bytes_in"].as_u64().unwrap() > 0, "{m}");
    assert_eq!(m["media_bytes_via_server"], 0);
    assert_eq!(m["active_peers"], 1);
    b.app.drop_db().await;
}
