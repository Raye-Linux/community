//! Raye Flow storage lifecycle: quotas reserved atomically, deleted messages
//! release their media after retention, shared media survives, deleted media
//! cannot be revived, and only the storage executor sees the purge list.

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::*;
use serde_json::{json, Value};
use uuid::Uuid;

const TOKEN: &str = "test-executor-token-0123456789abcdef";

fn env() {
    std::env::set_var("RAYE_MEDIA_EXECUTOR_TOKEN", TOKEN);
    // Retention and grace of zero make collection immediate in tests.
    std::env::set_var("RAYE_MEDIA_RETENTION_MINUTES", "0");
    std::env::set_var("RAYE_MEDIA_UNREFERENCED_MINUTES", "0");
}

async fn person(app: &App, joined: &FakeMembership, name: &str, rooms: &[&str]) -> User {
    let u = app.sign_in(name).await;
    let lp = format!("raye-{}", name.to_lowercase());
    sqlx::query("INSERT INTO matrix_users (account_id, localpart) VALUES ($1, $2)").bind(u.id).bind(&lp).execute(&app.pool).await.unwrap();
    for r in rooms {
        joined.0.lock().unwrap().insert((r.to_string(), format!("@{lp}:rayelinux.com")));
    }
    u
}

async fn executor(app: &App, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri).header("authorization", format!("Bearer {TOKEN}"));
    if body.is_some() {
        b = b.header("content-type", "application/json");
    }
    let (s, _, bytes) = app.call(b.body(body.map_or(Body::empty(), |v| Body::from(v.to_string()))).unwrap()).await;
    (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn add(app: &App, u: &User, mxc: &str, room: &str, ev: &str) -> (StatusCode, Value) {
    app.req(u, Method::POST, "/api/media/refs", Some(json!({"mxc": mxc, "room_id": room, "event_id": ev}))).await
}

async fn upload(app: &App, u: &User, bytes: i64, mxc: &str) -> i64 {
    let (s, r) = app.req(u, Method::POST, "/api/media/reserve", Some(json!({"bytes": bytes}))).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let id = r["id"].as_i64().unwrap();
    let (s, _) = app.req(u, Method::POST, &format!("/api/media/{id}/commit"), Some(json!({"mxc": mxc, "bytes": bytes}))).await;
    assert_eq!(s, StatusCode::OK);
    id
}

#[tokio::test]
async fn quota_is_reserved_atomically_and_limits_follow_the_plan() {
    env();
    let joined = Arc::new(FakeMembership::default());
    let Some(app) = app_calls(joined.clone()).await else { return };
    let ana = person(&app, &joined, "Ana", &[]).await;
    let mb = 1024 * 1024;

    let (s, _) = app.req(&ana, Method::POST, "/api/media/reserve", Some(json!({"bytes": 251 * mb}))).await;
    assert_eq!(s, StatusCode::CONFLICT, "Free allows 250 MB per file");
    // 2 GB quota: nine parallel 240 MB reservations, at most eight fit.
    let tries = futures_util::future::join_all((0..9).map(|_| app.req(&ana, Method::POST, "/api/media/reserve", Some(json!({"bytes": 240 * mb}))))).await;
    assert_eq!(tries.iter().filter(|(s, _)| *s == StatusCode::OK).count(), 8, "{:?}", tries.iter().map(|t| t.1.to_string()).collect::<Vec<_>>());
    let (_, u) = app.req(&ana, Method::GET, "/api/me/storage", None).await;
    assert_eq!(u["used_bytes"], 8 * 240 * mb);

    // Cancelling an upload gives the space back at once.
    let first = tries.iter().find(|(s, _)| *s == StatusCode::OK).unwrap().1["id"].as_i64().unwrap();
    assert_eq!(app.req(&ana, Method::DELETE, &format!("/api/media/{first}"), None).await.0, StatusCode::OK);
    let (_, u) = app.req(&ana, Method::GET, "/api/me/storage", None).await;
    assert_eq!(u["used_bytes"], 7 * 240 * mb);

    // A commit cannot claim more than was reserved, nor a foreign mxc.
    let (_, r) = app.req(&ana, Method::POST, "/api/media/reserve", Some(json!({"bytes": 10}))).await;
    let id = r["id"].as_i64().unwrap();
    let uri = format!("/api/media/{id}/commit");
    let commit = |body: Value| app.req(&ana, Method::POST, &uri, Some(body));
    assert_eq!(commit(json!({"mxc": "mxc://rayelinux.com/abc", "bytes": 11})).await.0, StatusCode::NOT_FOUND);
    assert_eq!(commit(json!({"mxc": "mxc://evil.example/abc", "bytes": 5})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(commit(json!({"mxc": "mxc://rayelinux.com/abc", "bytes": 5})).await.0, StatusCode::OK);
    app.drop_db().await;
}

#[tokio::test]
async fn deleted_messages_release_media_but_shared_media_survives() {
    env();
    let joined = Arc::new(FakeMembership::default());
    let Some(app) = app_calls(joined.clone()).await else { return };
    let (room, other) = ("!r:rayelinux.com", "!o:rayelinux.com");
    let ana = person(&app, &joined, "Ana", &[room]).await;
    let bob = person(&app, &joined, "Bob", &[room]).await;
    let eve = person(&app, &joined, "Eve", &[]).await;
    let (shared, solo) = ("mxc://rayelinux.com/shared", "mxc://rayelinux.com/solo");
    upload(&app, &ana, 1000, shared).await;
    upload(&app, &ana, 500, solo).await;

    assert_eq!(add(&app, &ana, shared, room, "$a1").await.0, StatusCode::NO_CONTENT);
    assert_eq!(add(&app, &bob, shared, room, "$b1").await.0, StatusCode::NO_CONTENT, "forwarding a file");
    assert_eq!(add(&app, &ana, solo, room, "$a2").await.0, StatusCode::NO_CONTENT);
    assert_eq!(add(&app, &eve, shared, other, "$e1").await.0, StatusCode::FORBIDDEN, "not in that room");

    // Only who recorded a reference (or an administrator) drops it.
    assert_eq!(app.req(&bob, Method::DELETE, "/api/media/refs/$a1", None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&ana, Method::DELETE, "/api/media/refs/$a1", None).await.0, StatusCode::OK);
    assert_eq!(app.req(&ana, Method::DELETE, "/api/media/refs/$a2", None).await.0, StatusCode::OK);

    // Collection: the solo file goes, the shared one is still referenced by Bob's message.
    assert_eq!(executor(&app, Method::POST, "/api/storage/collect", None).await.1["purge"], json!([solo]));
    let (_, u) = app.req(&ana, Method::GET, "/api/me/storage", None).await;
    assert_eq!(u["used_bytes"], 1000, "quota reclaimed for the deleted file only");
    for (mxc, want) in [(solo, StatusCode::FORBIDDEN), (shared, StatusCode::NO_CONTENT), ("mxc://rayelinux.com/legacy", StatusCode::NO_CONTENT)] {
        let (s, _) = executor(&app, Method::GET, &format!("/api/storage/accessible?mxc={mxc}"), None).await;
        assert_eq!(s, want, "{mxc} (untracked legacy media stays served)");
    }

    // A deleted file cannot be brought back by a new message.
    assert_eq!(add(&app, &ana, solo, room, "$a3").await.0, StatusCode::CONFLICT);
    // The executor confirms the purge; the list empties.
    assert_eq!(executor(&app, Method::POST, "/api/storage/purged", Some(json!({"mxc": [solo]}))).await.1["purged"], 1);
    assert_eq!(executor(&app, Method::POST, "/api/storage/collect", None).await.1["purge"], json!([]));
    app.drop_db().await;
}

#[tokio::test]
async fn abandoned_uploads_expire_and_the_executor_is_authenticated() {
    env();
    let joined = Arc::new(FakeMembership::default());
    let Some(app) = app_calls(joined.clone()).await else { return };
    let ana = person(&app, &joined, "Ana", &[]).await;
    let (_, r) = app.req(&ana, Method::POST, "/api/media/reserve", Some(json!({"bytes": 4096}))).await;
    sqlx::query("UPDATE media_objects SET expires_at = now() - interval '1 minute' WHERE id = $1").bind(r["id"].as_i64().unwrap()).execute(&app.pool).await.unwrap();
    // Committed but never sent in a message: collected after the grace period (0 here).
    upload(&app, &ana, 100, "mxc://rayelinux.com/orphan").await;
    assert_eq!(executor(&app, Method::POST, "/api/storage/collect", None).await.1["purge"], json!(["mxc://rayelinux.com/orphan"]));
    let (_, u) = app.req(&ana, Method::GET, "/api/me/storage", None).await;
    assert_eq!(u["used_bytes"], 0);

    let (s, _, _) = app
        .call(Request::builder().method(Method::POST).uri("/api/storage/collect").header("authorization", "Bearer wrong-token-0123456789abcdef0123456").body(Body::empty()).unwrap())
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&ana, Method::POST, "/api/storage/collect", None).await.0, StatusCode::FORBIDDEN, "a member session is not the executor");
    let _ = Uuid::nil();
    app.drop_db().await;
}
