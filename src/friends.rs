//! Friends: a request, accepted or not. Who is online is shown to friends only.

use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::Member;
use crate::error::{Error, Result};
use crate::hub::Personal;
use crate::{ratelimit, Shared};

const MAX_PENDING: i64 = 100;

fn pair(x: Uuid, y: Uuid) -> (Uuid, Uuid) {
    if x < y {
        (x, y)
    } else {
        (y, x)
    }
}

/// "friends", "outgoing", "incoming", "self" or "none".
pub async fn relation(app: &Shared, me: Uuid, other: Uuid) -> Result<&'static str> {
    if me == other {
        return Ok("self");
    }
    let (a, b) = pair(me, other);
    let f: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM friends WHERE a = $1 AND b = $2").bind(a).bind(b).fetch_optional(&app.db).await?;
    if f.is_some() {
        return Ok("friends");
    }
    let r: Option<(Uuid,)> = sqlx::query_as(
        "SELECT from_id FROM friend_requests WHERE (from_id = $1 AND to_id = $2) OR (from_id = $2 AND to_id = $1)",
    )
    .bind(me)
    .bind(other)
    .fetch_optional(&app.db)
    .await?;
    Ok(match r {
        Some((from,)) if from == me => "outgoing",
        Some(_) => "incoming",
        None => "none",
    })
}

pub async fn friend_ids(app: &Shared, me: Uuid) -> Vec<Uuid> {
    sqlx::query_as::<_, (Uuid,)>("SELECT CASE WHEN a = $1 THEN b ELSE a END FROM friends WHERE a = $1 OR b = $1")
        .bind(me)
        .fetch_all(&app.db)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(id,)| id)
        .collect()
}

/// `GET /api/friends`
pub async fn list(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let me = v.account_id;
    let friends: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT m.account_id, m.name FROM friends f JOIN members m ON m.account_id = CASE WHEN f.a = $1 THEN f.b ELSE f.a END
         WHERE f.a = $1 OR f.b = $1 ORDER BY lower(m.name)",
    )
    .bind(me)
    .fetch_all(&app.db)
    .await?;
    let incoming: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT m.account_id, m.name FROM friend_requests r JOIN members m ON m.account_id = r.from_id WHERE r.to_id = $1 ORDER BY r.created_at",
    )
    .bind(me)
    .fetch_all(&app.db)
    .await?;
    let outgoing: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT m.account_id, m.name FROM friend_requests r JOIN members m ON m.account_id = r.to_id WHERE r.from_id = $1 ORDER BY r.created_at",
    )
    .bind(me)
    .fetch_all(&app.db)
    .await?;
    let person = |(id, name): &(Uuid, String)| json!({"id": id, "name": name});
    Ok(Json(json!({
        "friends": friends.iter().map(|(id, name)| json!({"id": id, "name": name, "online": app.hub.online(id)})).collect::<Vec<_>>(),
        "incoming": incoming.iter().map(person).collect::<Vec<_>>(),
        "outgoing": outgoing.iter().map(person).collect::<Vec<_>>(),
    })))
}

fn changed(app: &Shared, who: &Uuid) {
    app.hub.to(who, Personal::Event(json!({"type": "friends"})));
}

#[derive(Deserialize)]
pub struct Ask {
    to: Uuid,
}

/// `POST /api/friends/requests {to}`. When the other person had already
/// asked, this accepts.
pub async fn request(State(app): State<Shared>, Member(v): Member, Json(b): Json<Ask>) -> Result<Json<Value>> {
    let me = v.account_id;
    if b.to == me {
        return Err(Error::Bad("self"));
    }
    if !app.limits.allow(&format!("friend:{me}"), ratelimit::FRIEND) {
        return Err(Error::TooFast);
    }
    let exists: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM members WHERE account_id = $1").bind(b.to).fetch_optional(&app.db).await?;
    if exists.is_none() {
        return Err(Error::NotFound);
    }
    match relation(&app, me, b.to).await? {
        "friends" => return Err(Error::Conflict("already_friends")),
        "outgoing" => return Err(Error::Conflict("already_asked")),
        "incoming" => return accept_from(&app, me, b.to).await,
        _ => {}
    }
    let (pending,): (i64,) = sqlx::query_as("SELECT count(*) FROM friend_requests WHERE from_id = $1").bind(me).fetch_one(&app.db).await?;
    if pending >= MAX_PENDING {
        return Err(Error::Conflict("too_many_requests"));
    }
    sqlx::query("INSERT INTO friend_requests (from_id, to_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(me)
        .bind(b.to)
        .execute(&app.db)
        .await?;
    app.hub.to(&b.to, Personal::Event(json!({"type": "friend_request", "from": {"id": me, "name": v.name}})));
    changed(&app, &me);
    Ok(Json(json!({"ok": true, "friend": "outgoing"})))
}

async fn accept_from(app: &Shared, me: Uuid, from: Uuid) -> Result<Json<Value>> {
    let mut tx = app.db.begin().await?;
    let n = sqlx::query("DELETE FROM friend_requests WHERE from_id = $1 AND to_id = $2")
        .bind(from)
        .bind(me)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(Error::NotFound);
    }
    let (a, b) = pair(me, from);
    sqlx::query("INSERT INTO friends (a, b) VALUES ($1, $2) ON CONFLICT DO NOTHING").bind(a).bind(b).execute(&mut *tx).await?;
    tx.commit().await?;
    changed(app, &me);
    changed(app, &from);
    Ok(Json(json!({"ok": true, "friend": "friends"})))
}

/// `POST /api/friends/requests/{from}/accept`
pub async fn accept(State(app): State<Shared>, Member(v): Member, Path(from): Path<Uuid>) -> Result<Json<Value>> {
    accept_from(&app, v.account_id, from).await
}

/// `DELETE /api/friends/requests/{other}`: decline theirs, or cancel mine.
pub async fn drop_request(State(app): State<Shared>, Member(v): Member, Path(other): Path<Uuid>) -> Result<Json<Value>> {
    let n = sqlx::query("DELETE FROM friend_requests WHERE (from_id = $1 AND to_id = $2) OR (from_id = $2 AND to_id = $1)")
        .bind(v.account_id)
        .bind(other)
        .execute(&app.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(Error::NotFound);
    }
    changed(&app, &v.account_id);
    changed(&app, &other);
    Ok(Json(json!({"ok": true})))
}

/// `DELETE /api/friends/{id}`
pub async fn remove(State(app): State<Shared>, Member(v): Member, Path(other): Path<Uuid>) -> Result<Json<Value>> {
    let (a, b) = pair(v.account_id, other);
    let n = sqlx::query("DELETE FROM friends WHERE a = $1 AND b = $2").bind(a).bind(b).execute(&app.db).await?.rows_affected();
    if n == 0 {
        return Err(Error::NotFound);
    }
    changed(&app, &v.account_id);
    changed(&app, &other);
    Ok(Json(json!({"ok": true})))
}
