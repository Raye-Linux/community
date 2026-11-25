//! Moderators and staff: mute, ban, roles, reports, and the log of it all.
//! Nobody acts on themself or on someone of the same rank or higher.

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::auth::{ban_end, rfc3339, Member, Role, Viewer};
use crate::error::{Error, Result};
use crate::hub::Personal;
use crate::{ratelimit, text, Shared};

/// The longest mute, and the longest ban a moderator (not staff) may give.
const MUTE_MAX_MINUTES: i64 = 28 * 24 * 60;
const MOD_BAN_MAX_MINUTES: i64 = 7 * 24 * 60;

pub async fn log(
    app: &Shared,
    actor: Uuid,
    action: &str,
    target_account: Option<Uuid>,
    target_message: Option<i64>,
    reason: &str,
    details: Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO mod_log (actor_id, action, target_account, target_message, reason, details) VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(actor)
    .bind(action)
    .bind(target_account)
    .bind(target_message)
    .bind(reason)
    .bind(details)
    .execute(&app.db)
    .await?;
    Ok(())
}

pub async fn notify_moderators(app: &Shared, event: Value) {
    let rows: Vec<(Uuid,)> = sqlx::query_as("SELECT account_id FROM members WHERE role IN ('moderator', 'staff')")
        .fetch_all(&app.db)
        .await
        .unwrap_or_default();
    for (id,) in rows {
        app.hub.to(&id, Personal::Event(event.clone()));
    }
}

fn moderator(v: &Viewer) -> Result<()> {
    if v.role < Role::Moderator {
        return Err(Error::Forbidden);
    }
    Ok(())
}

/// The target, checked against the actor's rank.
async fn target(app: &Shared, v: &Viewer, id: Uuid) -> Result<Role> {
    moderator(v)?;
    if !app.limits.allow(&format!("mod:{}", v.account_id), ratelimit::MODERATE) {
        return Err(Error::TooFast);
    }
    if id == v.account_id {
        return Err(Error::Bad("self"));
    }
    let row: Option<(String,)> = sqlx::query_as("SELECT role FROM members WHERE account_id = $1").bind(id).fetch_optional(&app.db).await?;
    let Some((role,)) = row else { return Err(Error::NotFound) };
    let role = Role::parse(&role).unwrap_or(Role::Member);
    if role >= v.role {
        return Err(Error::Forbidden);
    }
    Ok(role)
}

#[derive(Deserialize)]
pub struct Sanction {
    /// None (or absent) for a ban: permanent. Required for a mute.
    minutes: Option<i64>,
    #[serde(default)]
    reason: String,
}

/// `POST /api/mod/users/{id}/mute`
pub async fn mute(State(app): State<Shared>, Member(v): Member, Path(id): Path<Uuid>, Json(b): Json<Sanction>) -> Result<Json<Value>> {
    target(&app, &v, id).await?;
    let minutes = b.minutes.filter(|m| (1..=MUTE_MAX_MINUTES).contains(m)).ok_or(Error::Bad("bad_duration"))?;
    let reason = text::reason(&b.reason).ok_or(Error::Bad("reason_too_long"))?;
    let until = OffsetDateTime::now_utc() + Duration::minutes(minutes);
    sqlx::query("UPDATE members SET muted_until = $2, mute_reason = $3 WHERE account_id = $1")
        .bind(id)
        .bind(until)
        .bind(&reason)
        .execute(&app.db)
        .await?;
    log(&app, v.account_id, "mute", Some(id), None, &reason, json!({"minutes": minutes})).await?;
    app.hub.to(&id, Personal::Event(json!({"type": "muted", "until": rfc3339(until), "reason": reason})));
    Ok(Json(json!({"ok": true, "until": rfc3339(until)})))
}

/// `POST /api/mod/users/{id}/unmute`
pub async fn unmute(State(app): State<Shared>, Member(v): Member, Path(id): Path<Uuid>) -> Result<Json<Value>> {
    target(&app, &v, id).await?;
    sqlx::query("UPDATE members SET muted_until = NULL, mute_reason = NULL WHERE account_id = $1").bind(id).execute(&app.db).await?;
    log(&app, v.account_id, "unmute", Some(id), None, "", json!({})).await?;
    app.hub.to(&id, Personal::Event(json!({"type": "unmuted"})));
    Ok(Json(json!({"ok": true})))
}

/// `POST /api/mod/users/{id}/ban`: a moderator up to 7 days, staff for
/// any length or for good. The person's open pages are closed at once.
pub async fn ban(State(app): State<Shared>, Member(v): Member, Path(id): Path<Uuid>, Json(b): Json<Sanction>) -> Result<Json<Value>> {
    target(&app, &v, id).await?;
    let reason = text::reason(&b.reason).ok_or(Error::Bad("reason_too_long"))?;
    let until = match b.minutes {
        Some(m) if m >= 1 && (v.role == Role::Staff || m <= MOD_BAN_MAX_MINUTES) && m <= 100 * 365 * 24 * 60 => {
            OffsetDateTime::now_utc() + Duration::minutes(m)
        }
        None if v.role == Role::Staff => time::macros::datetime!(9999-12-31 0:00 UTC),
        None => return Err(Error::Forbidden),
        Some(_) => return Err(Error::Bad("bad_duration")),
    };
    sqlx::query("UPDATE members SET banned_until = $2, ban_reason = $3 WHERE account_id = $1")
        .bind(id)
        .bind(until)
        .bind(&reason)
        .execute(&app.db)
        .await?;
    log(&app, v.account_id, "ban", Some(id), None, &reason, json!({"minutes": b.minutes})).await?;
    app.hub.to(&id, Personal::Close(json!({"type": "banned", "until": ban_end(until), "reason": reason})));
    Ok(Json(json!({"ok": true, "until": ban_end(until)})))
}

/// `POST /api/mod/users/{id}/unban`
pub async fn unban(State(app): State<Shared>, Member(v): Member, Path(id): Path<Uuid>) -> Result<Json<Value>> {
    target(&app, &v, id).await?;
    sqlx::query("UPDATE members SET banned_until = NULL, ban_reason = NULL WHERE account_id = $1").bind(id).execute(&app.db).await?;
    log(&app, v.account_id, "unban", Some(id), None, "", json!({})).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct SetRole {
    role: String,
}

/// `POST /api/staff/users/{id}/role` (staff): member or moderator. Staff is
/// given in the server configuration only, by the owner.
pub async fn set_role(State(app): State<Shared>, Member(v): Member, Path(id): Path<Uuid>, Json(b): Json<SetRole>) -> Result<Json<Value>> {
    if v.role < Role::Staff {
        return Err(Error::Forbidden);
    }
    let role = Role::parse(&b.role).filter(|r| *r < Role::Staff).ok_or(Error::Bad("bad_role"))?;
    let old = target(&app, &v, id).await?;
    sqlx::query("UPDATE members SET role = $2 WHERE account_id = $1").bind(id).bind(role.as_str()).execute(&app.db).await?;
    log(&app, v.account_id, "role", Some(id), None, "", json!({"from": old.as_str(), "to": role.as_str()})).await?;
    app.hub.to(&id, Personal::Event(json!({"type": "role", "role": role.as_str()})));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct ReportFilter {
    status: Option<String>,
}

/// `GET /api/mod/reports?status=open`
pub async fn reports(State(app): State<Shared>, Member(v): Member, Query(f): Query<ReportFilter>) -> Result<Json<Value>> {
    moderator(&v)?;
    let status = f.status.unwrap_or_else(|| "open".into());
    if !["open", "resolved", "dismissed"].contains(&status.as_str()) {
        return Err(Error::Bad("bad_status"));
    }
    type Row = (i64, String, String, OffsetDateTime, i64, i64, String, Option<OffsetDateTime>, Uuid, String, Uuid, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.id, r.reason, r.status, r.created_at, m.id, m.channel_id, m.body, m.deleted_at,
                a.account_id, a.name, p.account_id, p.name
         FROM reports r JOIN messages m ON m.id = r.message_id
              JOIN members a ON a.account_id = m.author_id JOIN members p ON p.account_id = r.reporter_id
         WHERE r.status = $1 ORDER BY r.id DESC LIMIT 200",
    )
    .bind(&status)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|r| json!({
            "id": r.0, "reason": r.1, "status": r.2, "created_at": rfc3339(r.3),
            "message": {"id": r.4, "channel_id": r.5, "body": r.6, "deleted": r.7.is_some()},
            "author": {"id": r.8, "name": r.9},
            "reporter": {"id": r.10, "name": r.11},
        }))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct Handle {
    status: String,
}

/// `POST /api/mod/reports/{id}`: resolved or dismissed.
pub async fn handle_report(State(app): State<Shared>, Member(v): Member, Path(id): Path<i64>, Json(b): Json<Handle>) -> Result<Json<Value>> {
    moderator(&v)?;
    if !["resolved", "dismissed"].contains(&b.status.as_str()) {
        return Err(Error::Bad("bad_status"));
    }
    let n = sqlx::query("UPDATE reports SET status = $2, handled_by = $3, handled_at = now() WHERE id = $1 AND status = 'open'")
        .bind(id)
        .bind(&b.status)
        .bind(v.account_id)
        .execute(&app.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(Error::NotFound);
    }
    log(&app, v.account_id, &format!("report_{}", b.status), None, None, "", json!({"report": id})).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct LogPage {
    before: Option<i64>,
}

/// `GET /api/mod/log?before=<id>`
pub async fn mod_log(State(app): State<Shared>, Member(v): Member, Query(p): Query<LogPage>) -> Result<Json<Value>> {
    moderator(&v)?;
    type Row = (i64, Uuid, Option<String>, String, Option<Uuid>, Option<String>, Option<i64>, String, Value, OffsetDateTime);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT l.id, l.actor_id, a.name, l.action, l.target_account, t.name, l.target_message, l.reason, l.details, l.created_at
         FROM mod_log l LEFT JOIN members a ON a.account_id = l.actor_id LEFT JOIN members t ON t.account_id = l.target_account
         WHERE ($1::bigint IS NULL OR l.id < $1) ORDER BY l.id DESC LIMIT 100",
    )
    .bind(p.before)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|r| json!({
            "id": r.0, "actor": {"id": r.1, "name": r.2}, "action": r.3,
            "target": r.4.map(|id| json!({"id": id, "name": r.5})), "message": r.6,
            "reason": r.7, "details": r.8, "created_at": rfc3339(r.9),
        }))
        .collect::<Vec<_>>())))
}
