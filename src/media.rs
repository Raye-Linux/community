//! Raye Flow storage: quota reservations, attachment references and garbage
//! collection of unreferenced media.
//!
//! Lifecycle of a media object:
//! 1. `reserve`: before uploading, the client asks for N bytes. The plan's
//!    per-file limit and the storage quota are checked under a lock on the
//!    member row, so parallel reservations cannot overshoot. Abandoned
//!    reservations expire on their own and stop counting.
//! 2. `commit`: after the upload, the object becomes live with its stored size
//!    (never more than reserved). It must gain a reference within the grace period.
//! 3. `add_ref` / `drop_refs`: each message pointing at the media is a reference.
//!    Deleting a message drops its references; the last one starts the retention delay.
//! 4. `collect`: expired reservations are purged; live objects without references
//!    whose deadline passed become `deleted` (inaccessible, quota released), and
//!    the storage executor purges their files, then confirms with `purged`.
//!
//! Race safety: adding a reference locks the object row and pushes its deadline,
//! and collection is one UPDATE whose `expires_at < now()` condition Postgres
//! re-checks on the locked row. A reference added concurrently either lands
//! first (the object survives) or finds it deleted and fails with 410.
//!
//! The server never sees attachment keys: for encrypted rooms the object is the
//! ciphertext. Copies already downloaded by recipients are outside its reach.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use time::Duration;

use crate::auth::Member;
use crate::error::{Error, Result};
use crate::Shared;

fn minutes(var: &str, default: i64) -> Duration {
    Duration::minutes(std::env::var(var).ok().and_then(|s| s.parse().ok()).filter(|n: &i64| *n >= 0).unwrap_or(default))
}

/// How long a reservation waits for its upload.
fn reservation_ttl() -> Duration {
    minutes("RAYE_MEDIA_RESERVATION_MINUTES", 60)
}
/// How long a committed upload waits for its first message.
fn unreferenced_grace() -> Duration {
    minutes("RAYE_MEDIA_UNREFERENCED_MINUTES", 30)
}
/// How long an object stays recoverable after its last reference is deleted.
fn retention() -> Duration {
    minutes("RAYE_MEDIA_RETENTION_MINUTES", 24 * 60)
}
const MAX_OPEN_RESERVATIONS: i64 = 20;

/// Bytes the attachment store may hold (`RAYE_MEDIA_STORAGE_CAP_BYTES`, e.g. 1.3 TB of the 2 TB volume).
fn storage_cap() -> Option<i64> {
    std::env::var("RAYE_MEDIA_STORAGE_CAP_BYTES").ok().and_then(|s| s.parse().ok()).filter(|n: &i64| *n > 0)
}

/// Bytes counting against the quota: live objects and unexpired reservations.
const USED: &str = "SELECT coalesce(sum(bytes), 0)::bigint FROM media_objects
    WHERE owner = $1 AND (state = 'live' OR (state = 'reserved' AND expires_at > now()))";

/// `GET /api/me/storage`
pub async fn usage(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let limits = crate::entitlements::of(&app, v.account_id).await?.limits;
    let used: i64 = sqlx::query_scalar(USED).bind(v.account_id).fetch_one(&app.db).await?;
    Ok(Json(json!({
        "used_bytes": used,
        "quota_bytes": limits.storage_quota_bytes,
        "max_upload_bytes": limits.max_upload_bytes,
    })))
}

#[derive(Deserialize)]
pub struct Reserve {
    pub bytes: i64,
}

/// `POST /api/media/reserve`
pub async fn reserve(State(app): State<Shared>, Member(v): Member, Json(r): Json<Reserve>) -> Result<Json<Value>> {
    let limits = crate::entitlements::of(&app, v.account_id).await?.limits;
    if r.bytes <= 0 {
        return Err(Error::Bad("bytes"));
    }
    if r.bytes as u64 > limits.max_upload_bytes {
        return Err(Error::Conflict("file_too_large"));
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT 1 FROM members WHERE account_id = $1 FOR UPDATE").bind(v.account_id).execute(&mut *tx).await?;
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM media_objects WHERE owner = $1 AND state = 'reserved' AND expires_at > now()")
        .bind(v.account_id)
        .fetch_one(&mut *tx)
        .await?;
    if open >= MAX_OPEN_RESERVATIONS {
        return Err(Error::TooFast);
    }
    let used: i64 = sqlx::query_scalar(USED).bind(v.account_id).fetch_one(&mut *tx).await?;
    if (used + r.bytes) as u64 > limits.storage_quota_bytes {
        return Err(Error::Conflict("quota_exceeded"));
    }
    // Capacity: everything on disk or about to be, including objects deleted but
    // not purged yet (their space is not back until the homeserver removes them).
    // Near capacity, uploads are refused; stored files are never evicted for room.
    if let Some(cap) = storage_cap() {
        let held: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(bytes), 0)::bigint FROM media_objects
             WHERE state IN ('live', 'deleted') OR (state = 'reserved' AND expires_at > now())",
        )
        .fetch_one(&mut *tx)
        .await?;
        if held + r.bytes > cap {
            return Err(Error::Conflict("storage_full"));
        }
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO media_objects (owner, bytes, state, expires_at) VALUES ($1, $2, 'reserved', now() + $3) RETURNING id",
    )
    .bind(v.account_id)
    .bind(r.bytes)
    .bind(reservation_ttl())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id, "bytes": r.bytes })))
}

#[derive(Deserialize)]
pub struct Commit {
    pub mxc: String,
    pub bytes: i64,
}

/// `POST /api/media/{id}/commit`: the upload is stored; it costs its real size.
pub async fn commit(State(app): State<Shared>, Member(v): Member, Path(id): Path<i64>, Json(c): Json<Commit>) -> Result<Json<Value>> {
    let local = format!("mxc://{}/", app.config.matrix_domain);
    let media_id = c.mxc.strip_prefix(&local).unwrap_or_default();
    if media_id.is_empty() || !media_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(Error::Bad("mxc"));
    }
    let n = sqlx::query(
        "UPDATE media_objects SET state = 'live', mxc = $3, bytes = $4, expires_at = now() + $5
         WHERE id = $1 AND owner = $2 AND state = 'reserved' AND expires_at > now() AND $4 BETWEEN 0 AND bytes",
    )
    .bind(id)
    .bind(v.account_id)
    .bind(&c.mxc)
    .bind(c.bytes)
    .bind(unreferenced_grace())
    .execute(&app.db)
    .await
    .map_err(|e| if e.as_database_error().is_some_and(|d| d.is_unique_violation()) { Error::Conflict("mxc_taken") } else { e.into() })?
    .rows_affected();
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /api/media/{id}`: cancels an upload in progress (quota released at once).
pub async fn cancel(State(app): State<Shared>, Member(v): Member, Path(id): Path<i64>) -> Result<Json<Value>> {
    let n = sqlx::query("UPDATE media_objects SET state = 'purged', deleted_at = now() WHERE id = $1 AND owner = $2 AND state = 'reserved'")
        .bind(id)
        .bind(v.account_id)
        .execute(&app.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Ref {
    pub mxc: String,
    pub room_id: String,
    pub event_id: String,
}

/// `POST /api/media/refs`: a message in a room the caller has joined points at the media.
/// Forwarding someone else's file is allowed; it keeps the file alive, not its quota.
pub async fn add_ref(State(app): State<Shared>, Member(v): Member, Json(r): Json<Ref>) -> Result<StatusCode> {
    if !r.event_id.starts_with('$') || !r.room_id.starts_with('!') {
        return Err(Error::Bad("ids"));
    }
    let mxid = crate::calls::mxid_of_account(&app, v.account_id).await?.ok_or(Error::Forbidden)?;
    if !app.membership.is_joined(&app, &r.room_id, &mxid).await {
        return Err(Error::Forbidden);
    }
    let mut tx = app.db.begin().await?;
    let row: Option<(i64, String)> = sqlx::query_as("SELECT id, state FROM media_objects WHERE mxc = $1 FOR UPDATE")
        .bind(&r.mxc)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((id, state)) = row else { return Err(Error::NotFound) };
    if state != "live" {
        return Err(Error::Conflict("media_deleted"));
    }
    sqlx::query("INSERT INTO media_refs (media_id, room_id, event_id, added_by) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(&r.room_id)
        .bind(&r.event_id)
        .bind(v.account_id)
        .execute(&mut *tx)
        .await?;
    // Pushing the deadline is what makes a concurrent collection skip this row.
    sqlx::query("UPDATE media_objects SET expires_at = greatest(expires_at, now() + $2) WHERE id = $1")
        .bind(id)
        .bind(retention())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/media/refs/{event_id}`: the message was deleted (redacted). Only the
/// person who recorded the reference or a server administrator may drop it.
/// Objects left without references stay recoverable for the retention period.
pub async fn drop_refs(State(app): State<Shared>, Member(v): Member, Path(event_id): Path<String>) -> Result<Json<Value>> {
    let admin = crate::server_admin::is_server_admin(&app, &v).await;
    let mut tx = app.db.begin().await?;
    let dropped: Vec<i64> = sqlx::query_scalar(
        "DELETE FROM media_refs WHERE event_id = $1 AND (added_by = $2 OR $3) RETURNING media_id",
    )
    .bind(&event_id)
    .bind(v.account_id)
    .bind(admin)
    .fetch_all(&mut *tx)
    .await?;
    if dropped.is_empty() {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM media_refs WHERE event_id = $1)").bind(&event_id).fetch_one(&mut *tx).await?;
        return Err(if exists { Error::Forbidden } else { Error::NotFound });
    }
    sqlx::query(
        "UPDATE media_objects o SET expires_at = now() + $2
         WHERE o.id = ANY($1) AND o.state = 'live' AND NOT EXISTS (SELECT 1 FROM media_refs r WHERE r.media_id = o.id)",
    )
    .bind(&dropped)
    .bind(retention())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "dropped": dropped.len() })))
}

/// One collection pass. Returns the mxc URIs that just became inaccessible.
pub async fn collect(app: &Shared) -> Result<Vec<String>> {
    // Abandoned reservations: nothing stored under them, gone for good.
    sqlx::query("UPDATE media_objects SET state = 'purged', deleted_at = now() WHERE state = 'reserved' AND expires_at < now()")
        .execute(&app.db)
        .await?;
    let gone: Vec<String> = sqlx::query_scalar(
        "UPDATE media_objects o SET state = 'deleted', deleted_at = now()
         WHERE o.state = 'live' AND o.expires_at < now()
           AND NOT EXISTS (SELECT 1 FROM media_refs r WHERE r.media_id = o.id)
         RETURNING o.mxc",
    )
    .fetch_all(&app.db)
    .await?;
    Ok(gone)
}

/// Is this mxc still downloadable? The media proxy asks before serving (fail closed
/// for deleted objects; untracked legacy media stays served).
pub async fn accessible(app: &Shared, mxc: &str) -> Result<bool> {
    let state: Option<String> = sqlx::query_scalar("SELECT state FROM media_objects WHERE mxc = $1").bind(mxc).fetch_optional(&app.db).await?;
    Ok(!matches!(state.as_deref(), Some("deleted" | "purged")))
}

fn executor(app: &Shared, headers: &HeaderMap) -> Result<()> {
    let want = std::env::var("RAYE_MEDIA_EXECUTOR_TOKEN").ok().filter(|t| t.len() >= 32).ok_or(Error::NotFound)?;
    let got = headers.get("authorization").and_then(|h| h.to_str().ok()).and_then(|h| h.strip_prefix("Bearer ")).unwrap_or_default();
    let _ = app;
    if crate::auth::ct_eq(got.as_bytes(), want.as_bytes()) {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}

/// `POST /api/storage/collect` (storage executor): runs a pass and lists every
/// object whose file may now be removed from the homeserver's media store.
pub async fn executor_collect(State(app): State<Shared>, headers: HeaderMap) -> Result<Json<Value>> {
    executor(&app, &headers)?;
    collect(&app).await?;
    let pending: Vec<String> = sqlx::query_scalar("SELECT mxc FROM media_objects WHERE state = 'deleted' ORDER BY deleted_at LIMIT 1000")
        .fetch_all(&app.db)
        .await?;
    Ok(Json(json!({ "purge": pending })))
}

#[derive(Deserialize)]
pub struct Purged {
    pub mxc: Vec<String>,
}

/// `POST /api/storage/purged` (storage executor): files removed.
pub async fn executor_purged(State(app): State<Shared>, headers: HeaderMap, Json(p): Json<Purged>) -> Result<Json<Value>> {
    executor(&app, &headers)?;
    let n = sqlx::query("UPDATE media_objects SET state = 'purged' WHERE state = 'deleted' AND mxc = ANY($1)")
        .bind(&p.mxc)
        .execute(&app.db)
        .await?
        .rows_affected();
    Ok(Json(json!({ "purged": n })))
}

/// `GET /api/storage/accessible?mxc=` (storage executor, called by the media proxy).
pub async fn executor_accessible(
    State(app): State<Shared>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<StatusCode> {
    executor(&app, &headers)?;
    let mxc = q.get("mxc").ok_or(Error::Bad("mxc"))?;
    // 403, not 410: nginx auth_request only understands 2xx, 401 and 403.
    Ok(if accessible(&app, mxc).await? { StatusCode::NO_CONTENT } else { StatusCode::FORBIDDEN })
}

/// Physical purge through the homeserver's admin room (`!admin media delete --mxc`),
/// the supported Tuwunel mechanism: it removes the file and its metadata. An object
/// is marked `purged` only once a download of it returns 404.
pub async fn purge_pass(app: &Shared) -> Result<usize> {
    let Some(token) = app.config.matrix_admin_token.clone() else { return Ok(0) };
    collect(app).await?;
    let pending: Vec<String> = sqlx::query_scalar("SELECT mxc FROM media_objects WHERE state = 'deleted' ORDER BY deleted_at LIMIT 50")
        .fetch_all(&app.db)
        .await?;
    if pending.is_empty() {
        return Ok(0);
    }
    let hs = app.config.matrix_homeserver.as_str();
    let req = crate::calls::mx_admin_req;
    let alias = format!("#admins:{}", app.config.matrix_domain);
    let room = req(hs, &token, "GET", &format!("/_matrix/client/v3/directory/room/{}", urlencoding(&alias)), None)
        .await
        .map_err(Error::Internal)?["room_id"]
        .as_str()
        .ok_or_else(|| Error::Internal("admin room not found".into()))?
        .to_owned();
    let mut done = Vec::new();
    for mxc in pending {
        let Some((server, id)) = mxc.strip_prefix("mxc://").and_then(|r| r.split_once('/')) else { continue };
        let txn = uuid::Uuid::new_v4().simple().to_string();
        let body = json!({"msgtype": "m.text", "body": format!("!admin media delete --mxc {mxc}")});
        if req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{}/send/m.room.message/{txn}", urlencoding(&room)), Some(body)).await.is_err() {
            continue;
        }
        // The command runs asynchronously; confirm before recording the purge.
        for _ in 0..10 {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            match req(hs, &token, "GET", &format!("/_matrix/client/v1/media/download/{server}/{id}"), None).await {
                Err(e) if e.starts_with("HTTP 404") => {
                    done.push(mxc.clone());
                    break;
                }
                // A media download is not JSON: success means still there.
                _ => {}
            }
        }
    }
    sqlx::query("UPDATE media_objects SET state = 'purged' WHERE state = 'deleted' AND mxc = ANY($1)")
        .bind(&done)
        .execute(&app.db)
        .await?;
    Ok(done.len())
}

fn urlencoding(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Runs a collection and purge pass every `RAYE_MEDIA_PURGE_SECONDS` (300).
pub fn spawn_purge_loop(app: Shared) {
    let every = std::env::var("RAYE_MEDIA_PURGE_SECONDS").ok().and_then(|s| s.parse().ok()).filter(|n: &u64| *n >= 10).unwrap_or(300);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(every)).await;
            match purge_pass(&app).await {
                Ok(n) if n > 0 => tracing::info!(purged = n, "media purge"),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = ?e, "media purge failed"),
            }
        }
    });
}
