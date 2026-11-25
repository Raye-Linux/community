//! `GET /api/ws`: the live feed of a page. Browsers send cookies on a
//! WebSocket from any site, so the Origin is checked first: without that
//! check another site could read the chat in a visitor's name.

use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::auth::{me_json, Member};
use crate::error::{Error, Result};
use crate::hub::Personal;
use crate::Shared;

pub async fn upgrade(State(app): State<Shared>, headers: HeaderMap, Member(v): Member, ws: WebSocketUpgrade) -> Result<Response> {
    let origin = headers.get(header::ORIGIN).map(|o| o.as_bytes()).unwrap_or_default();
    if origin != app.config.base_url.as_bytes() {
        return Err(Error::Forbidden);
    }
    let hello = json!({"type": "hello", "me": me_json(&v)});
    let who = v.account_id;
    Ok(ws.max_message_size(4096).on_upgrade(move |socket| run(app, who, hello, socket)))
}

async fn presence(app: &Shared, who: Uuid, online: bool) {
    for f in crate::friends::friend_ids(app, who).await {
        app.hub.to(&f, Personal::Event(json!({"type": "presence", "id": who, "online": online})));
    }
}

async fn send(tx: &mut futures_util::stream::SplitSink<WebSocket, Message>, v: &Value) -> bool {
    tx.send(Message::Text(v.to_string().into())).await.is_ok()
}

async fn run(app: Shared, who: Uuid, hello: Value, socket: WebSocket) {
    let (mut tx, mut rx) = socket.split();
    let mut all = app.hub.all.subscribe();
    let (conn, mut mine, first) = app.hub.join(who);
    if first {
        presence(&app, who, true).await;
    }
    let mut ping = tokio::time::interval(Duration::from_secs(30));
    if send(&mut tx, &hello).await {
        loop {
            tokio::select! {
                e = all.recv() => match e {
                    Ok(e) => if !send(&mut tx, &e).await { break },
                    // Too slow to keep up: the page reloads what it shows.
                    Err(RecvError::Lagged(_)) => if !send(&mut tx, &json!({"type": "resync"})).await { break },
                    Err(RecvError::Closed) => break,
                },
                p = mine.recv() => match p {
                    Some(Personal::Event(e)) => if !send(&mut tx, &e).await { break },
                    Some(Personal::Close(e)) => { let _ = send(&mut tx, &e).await; let _ = tx.send(Message::Close(None)).await; break }
                    None => break,
                },
                m = rx.next() => match m {
                    // The page only listens; anything it sends is ignored.
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                _ = ping.tick() => if tx.send(Message::Ping(Vec::new().into())).await.is_err() { break },
            }
        }
    }
    if app.hub.leave(who, conn) {
        presence(&app, who, false).await;
    }
}
