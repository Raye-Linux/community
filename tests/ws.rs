//! The live feed over a real socket: messages arrive, friends see who is
//! online, a ban closes the page's feed, and another site cannot open one.

mod common;

use std::time::Duration;

use axum::http::Method;
use common::*;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

async fn serve(app: &App) -> std::net::SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let r = app.router.clone();
    tokio::spawn(async move {
        axum::serve(l, r.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
    });
    addr
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open(addr: std::net::SocketAddr, u: &User, origin: Option<&str>) -> Result<Ws, String> {
    let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
    req.headers_mut().insert("cookie", u.cookie.parse().unwrap());
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    tokio_tungstenite::connect_async(req).await.map(|(s, _)| s).map_err(|e| e.to_string())
}

/// The next event of this type (others are skipped), within 5 s.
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

#[tokio::test]
async fn messages_and_presence_arrive_live() {
    let Some(app) = app().await else { return };
    let addr = serve(&app).await;
    let a = app.sign_in("Ana").await;
    let b = app.sign_in("Ben").await;
    app.req(&a, Method::POST, "/api/friends/requests", Some(json!({"to": b.id}))).await;
    app.req(&b, Method::POST, &format!("/api/friends/requests/{}/accept", a.id), None).await;

    let mut wa = open(addr, &a, Some(BASE)).await.unwrap();
    assert_eq!(next_of(&mut wa, "hello").await["me"]["name"], "Ana");
    let mut wb = open(addr, &b, Some(BASE)).await.unwrap();
    let p = next_of(&mut wa, "presence").await;
    assert_eq!((p["id"].as_str(), p["online"].as_bool()), (Some(b.id.to_string().as_str()), Some(true)));

    let general = app.channel("general").await;
    app.req(&b, Method::POST, &format!("/api/channels/{general}/messages"), Some(json!({"body": "hello <b>Ana</b>"}))).await;
    let m = next_of(&mut wa, "message").await;
    assert_eq!(m["message"]["body"], "hello <b>Ana</b>");
    assert_eq!(m["message"]["author"]["name"], "Ben");

    drop(wb.close(None).await);
    let p = next_of(&mut wa, "presence").await;
    assert_eq!(p["online"], false);
    app.drop_db().await;
}

#[tokio::test]
async fn another_site_cannot_open_the_feed() {
    let Some(app) = app().await else { return };
    let addr = serve(&app).await;
    let a = app.sign_in("Ana").await;
    assert!(open(addr, &a, Some("https://evil.example")).await.is_err());
    assert!(open(addr, &a, None).await.is_err());
    let nobody = User { cookie: String::new(), ..a.clone() };
    assert!(open(addr, &nobody, Some(BASE)).await.is_err());
    app.drop_db().await;
}

#[tokio::test]
async fn a_ban_closes_the_feed_at_once() {
    let Some(app) = app().await else { return };
    let addr = serve(&app).await;
    let bad = app.sign_in("Spammer").await;
    let m = app.sign_in("Mod").await;
    app.set_role(&m, "moderator").await;
    let mut ws = open(addr, &bad, Some(BASE)).await.unwrap();
    next_of(&mut ws, "hello").await;
    app.req(&m, Method::POST, &format!("/api/mod/users/{}/ban", bad.id), Some(json!({"minutes": 60, "reason": "spam"}))).await;
    let e = next_of(&mut ws, "banned").await;
    assert_eq!(e["reason"], "spam");
    let end = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap();
    // Closed (a close frame, or the socket simply gone): nothing more comes.
    assert!(!matches!(end, Some(Ok(Message::Text(_)))), "{end:?}");
    assert!(open(addr, &bad, Some(BASE)).await.is_err(), "and cannot reopen it");
    app.drop_db().await;
}
