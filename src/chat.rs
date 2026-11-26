//! Channels, messages and reports.

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::auth::{rfc3339, Member, Role};
use crate::error::{Error, Result};
use crate::{ratelimit, text, Shared};

type MsgRow = (i64, i64, Uuid, String, String, String, OffsetDateTime, Vec<String>);

const MSG_SELECT: &str = "SELECT m.id, m.channel_id, m.author_id, a.name, a.role, m.body, m.created_at, a.badges
    FROM messages m JOIN members a ON a.account_id = m.author_id";

pub fn message_json(r: &MsgRow) -> Value {
    json!({
        "id": r.0,
        "channel_id": r.1,
        "author": {"id": r.2, "name": r.3, "role": r.4, "badges": r.7},
        "body": r.5,
        "created_at": rfc3339(r.6),
    })
}

/// `GET /api/channels`
pub async fn channels(State(app): State<Shared>, Member(_): Member) -> Result<Json<Value>> {
    let rows: Vec<(i64, String, String, String, bool)> =
        sqlx::query_as("SELECT id, slug, name, topic, read_only FROM channels ORDER BY position, id")
            .fetch_all(&app.db)
            .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|r| json!({"id": r.0, "slug": r.1, "name": r.2, "topic": r.3, "read_only": r.4}))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct NewChannel {
    slug: String,
    name: String,
    #[serde(default)]
    topic: String,
    #[serde(default)]
    read_only: bool,
}

fn slug_ok(s: &str) -> bool {
    (2..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `POST /api/channels` (staff)
pub async fn create_channel(State(app): State<Shared>, Member(v): Member, Json(b): Json<NewChannel>) -> Result<Json<Value>> {
    if v.role < Role::Staff {
        return Err(Error::Forbidden);
    }
    let name = text::name(&b.name);
    let topic = text::reason(&b.topic).ok_or(Error::Bad("topic_too_long"))?;
    if !slug_ok(&b.slug) {
        return Err(Error::Bad("bad_slug"));
    }
    let row: Option<(i64,)> = sqlx::query_as(
        "INSERT INTO channels (slug, name, topic, read_only, position)
         VALUES ($1, $2, $3, $4, (SELECT coalesce(max(position), 0) + 1 FROM channels))
         ON CONFLICT (slug) DO NOTHING RETURNING id",
    )
    .bind(&b.slug)
    .bind(&name)
    .bind(&topic)
    .bind(b.read_only)
    .fetch_optional(&app.db)
    .await?;
    let Some((id,)) = row else { return Err(Error::Conflict("slug_taken")) };
    crate::moderation::log(&app, v.account_id, "channel_create", None, None, "", json!({"slug": b.slug})).await?;
    let c = json!({"id": id, "slug": b.slug, "name": name, "topic": topic, "read_only": b.read_only});
    app.hub.everyone(json!({"type": "channel", "channel": c}));
    Ok(Json(c))
}

#[derive(Deserialize)]
pub struct Page {
    before: Option<i64>,
    limit: Option<i64>,
}

/// `GET /api/channels/{id}/messages?before=<id>&limit=<n>`: the newest page
/// first, each page oldest to newest.
pub async fn history(
    State(app): State<Shared>,
    Member(_): Member,
    Path(channel): Path<i64>,
    Query(p): Query<Page>,
) -> Result<Json<Value>> {
    let limit = p.limit.unwrap_or(50).clamp(1, 100);
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM channels WHERE id = $1").bind(channel).fetch_optional(&app.db).await?;
    if exists.is_none() {
        return Err(Error::NotFound);
    }
    let mut rows: Vec<MsgRow> = sqlx::query_as(&format!(
        "{MSG_SELECT} WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND ($2::bigint IS NULL OR m.id < $2)
         ORDER BY m.id DESC LIMIT $3"
    ))
    .bind(channel)
    .bind(p.before)
    .bind(limit + 1)
    .fetch_all(&app.db)
    .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    rows.reverse();
    Ok(Json(json!({"messages": rows.iter().map(message_json).collect::<Vec<_>>(), "more": more})))
}

#[derive(Deserialize)]
pub struct NewMessage {
    body: String,
}

/// `POST /api/channels/{id}/messages`
pub async fn post_message(
    State(app): State<Shared>,
    Member(v): Member,
    Path(channel): Path<i64>,
    Json(b): Json<NewMessage>,
) -> Result<Json<Value>> {
    if let Some(e) = v.muted() {
        return Err(e);
    }
    let body = text::message(&b.body).ok_or(Error::Bad("bad_message"))?;
    let ch: Option<(bool,)> = sqlx::query_as("SELECT read_only FROM channels WHERE id = $1").bind(channel).fetch_optional(&app.db).await?;
    let Some((read_only,)) = ch else { return Err(Error::NotFound) };
    if read_only && v.role < Role::Moderator {
        return Err(Error::Forbidden);
    }
    if !app.limits.allow(&format!("msg:{}", v.account_id), ratelimit::MESSAGE) {
        return Err(Error::TooFast);
    }
    let (id, created): (i64, OffsetDateTime) =
        sqlx::query_as("INSERT INTO messages (channel_id, author_id, body) VALUES ($1, $2, $3) RETURNING id, created_at")
            .bind(channel)
            .bind(v.account_id)
            .bind(&body)
            .fetch_one(&app.db)
            .await?;
    let m = message_json(&(id, channel, v.account_id, v.name.clone(), v.role.as_str().into(), body, created, v.badges.clone()));
    app.hub.everyone(json!({"type": "message", "message": m}));
    Ok(Json(m))
}

/// `DELETE /api/messages/{id}`: the author, or a moderator.
pub async fn delete_message(State(app): State<Shared>, Member(v): Member, Path(id): Path<i64>) -> Result<Json<Value>> {
    let row: Option<(i64, Uuid, String, String)> = sqlx::query_as(
        "SELECT m.channel_id, m.author_id, m.body, a.role FROM messages m JOIN members a ON a.account_id = m.author_id
         WHERE m.id = $1 AND m.deleted_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&app.db)
    .await?;
    let Some((channel, author, body, author_role)) = row else { return Err(Error::NotFound) };
    let own = author == v.account_id;
    let author_role = Role::parse(&author_role).unwrap_or(Role::Member);
    if !own && (v.role < Role::Moderator || author_role >= v.role) {
        return Err(Error::Forbidden);
    }
    sqlx::query("UPDATE messages SET deleted_at = now(), deleted_by = $2, body = '' WHERE id = $1")
        .bind(id)
        .bind(v.account_id)
        .execute(&app.db)
        .await?;
    if !own {
        // The text is kept in the log, for appeals and repeated abuse.
        crate::moderation::log(&app, v.account_id, "message_delete", Some(author), Some(id), "", json!({"body": body}))
            .await?;
    }
    app.hub.everyone(json!({"type": "message_deleted", "id": id, "channel_id": channel}));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct NewReport {
    #[serde(default)]
    reason: String,
}

/// `POST /api/messages/{id}/report`
pub async fn report(State(app): State<Shared>, Member(v): Member, Path(id): Path<i64>, Json(b): Json<NewReport>) -> Result<Json<Value>> {
    let reason = text::reason(&b.reason).ok_or(Error::Bad("reason_too_long"))?;
    let row: Option<(Uuid,)> =
        sqlx::query_as("SELECT author_id FROM messages WHERE id = $1 AND deleted_at IS NULL").bind(id).fetch_optional(&app.db).await?;
    let Some((author,)) = row else { return Err(Error::NotFound) };
    if author == v.account_id {
        return Err(Error::Bad("own_message"));
    }
    if !app.limits.allow(&format!("report:{}", v.account_id), ratelimit::REPORT) {
        return Err(Error::TooFast);
    }
    let done = sqlx::query("INSERT INTO reports (message_id, reporter_id, reason) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(v.account_id)
        .bind(&reason)
        .execute(&app.db)
        .await?
        .rows_affected();
    if done == 0 {
        return Err(Error::Conflict("already_reported"));
    }
    crate::moderation::notify_moderators(&app, json!({"type": "report"})).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct Search {
    q: String,
}

/// `GET /api/users?q=`: people of the community whose name starts with q.
pub async fn search_users(State(app): State<Shared>, Member(v): Member, Query(s): Query<Search>) -> Result<Json<Value>> {
    if !app.limits.allow(&format!("search:{}", v.account_id), ratelimit::SEARCH) {
        return Err(Error::TooFast);
    }
    let q = text::name(&s.q).to_lowercase();
    if q.chars().count() < 2 {
        return Ok(Json(json!([])));
    }
    let pattern = format!("{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let rows: Vec<(Uuid, String, String, Vec<String>)> = sqlx::query_as(
        "SELECT account_id, name, role, badges FROM members WHERE lower(name) LIKE $1 ESCAPE '\\'
         AND (banned_until IS NULL OR banned_until < now()) ORDER BY lower(name) LIMIT 20",
    )
    .bind(pattern)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(json!(rows.iter().map(|r| json!({"id": r.0, "name": r.1, "role": r.2, "badges": r.3})).collect::<Vec<_>>())))
}

/// `GET /api/users/{id}`
pub async fn user(State(app): State<Shared>, Member(v): Member, Path(id): Path<Uuid>) -> Result<Json<Value>> {
    let row: Option<(String, String, OffsetDateTime, Vec<String>)> =
        sqlx::query_as("SELECT name, role, created_at, badges FROM members WHERE account_id = $1").bind(id).fetch_optional(&app.db).await?;
    let Some((name, role, since, badges)) = row else { return Err(Error::NotFound) };
    let relation = crate::friends::relation(&app, v.account_id, id).await?;
    let mut j = json!({"id": id, "name": name, "role": role, "badges": badges, "member_since": rfc3339(since), "friend": relation});
    if relation == "friends" {
        j["online"] = json!(app.hub.online(&id));
    }
    Ok(Json(j))
}
