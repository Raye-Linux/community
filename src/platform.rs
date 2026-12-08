//! Platform-wide authority and Safety Center primitives.
//!
//! This module is deliberately separate from `server_admin` (community roles)
//! and `moderation` (legacy primary-community sanctions). Platform roles never
//! come from a community role or a public badge. The owner is configured by an
//! immutable account UUID (`RAYE_PLATFORM_OWNER_ID`), not a username.

use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::auth::{Member, Viewer};
use crate::error::{Error, Result};
use crate::text;
use crate::Shared;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlatformRole {
    None,
    Support,
    TrustSafety,
    Administrator,
    Owner,
}

impl PlatformRole {
    pub fn parse(s: &str) -> Self {
        match s {
            "support" => Self::Support,
            "trust_safety" => Self::TrustSafety,
            "platform_admin" => Self::Administrator,
            "platform_owner" => Self::Owner,
            _ => Self::None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Support => "support",
            Self::TrustSafety => "trust_safety",
            Self::Administrator => "platform_admin",
            Self::Owner => "platform_owner",
            Self::None => "none",
        }
    }
}

/// The configured UUID is the only owner identity. It is read at startup and
/// cannot be changed through any endpoint.
pub fn owner_id(app: &Shared) -> Option<Uuid> {
    app.config.platform_owner_id
}

pub async fn role(app: &Shared, account: Uuid) -> Result<PlatformRole> {
    if owner_id(app) == Some(account) {
        return Ok(PlatformRole::Owner);
    }
    let r: Option<(String,)> = sqlx::query_as(
        "SELECT role FROM platform_roles WHERE account_id = $1 AND revoked_at IS NULL AND role <> 'platform_owner'",
    )
    .bind(account)
    .fetch_optional(&app.db)
    .await?;
    Ok(r.map(|x| PlatformRole::parse(&x.0)).unwrap_or(PlatformRole::None))
}

pub async fn require(app: &Shared, v: &Viewer, minimum: PlatformRole) -> Result<PlatformRole> {
    let r = role(app, v.account_id).await?;
    if r < minimum {
        return Err(Error::Forbidden);
    }
    Ok(r)
}

pub async fn require_owner(app: &Shared, v: &Viewer) -> Result<()> {
    if role(app, v.account_id).await? != PlatformRole::Owner {
        return Err(Error::Forbidden);
    }
    Ok(())
}

/// Community scope is separate even when the current product has one centrally
/// managed community. Future communities use their own row and never inherit a
/// platform role.
pub async fn community_role(app: &Shared, community: &str, account: Uuid) -> Result<String> {
    Ok(sqlx::query_scalar(
        "SELECT role FROM community_memberships WHERE community_id = $1 AND account_id = $2 AND revoked_at IS NULL",
    )
    .bind(community)
    .bind(account)
    .fetch_optional(&app.db)
    .await?
    .unwrap_or_else(|| "member".into()))
}

fn audit_reason(reason: &str) -> Result<String> {
    text::reason(reason).ok_or(Error::Bad("reason_too_long"))
}

pub async fn audit(
    app: &Shared,
    actor: Uuid,
    action: &str,
    target: Option<Uuid>,
    reason: &str,
    case_id: Option<Uuid>,
    details: Value,
) -> Result<()> {
    let reason = audit_reason(reason)?;
    sqlx::query(
        "INSERT INTO mod_log (actor_id, action, target_account, reason, details, scope, case_id, permission_scope)
         VALUES ($1, $2, $3, $4, $5, 'platform', $6, 'platform.safety')",
    )
    .bind(actor)
    .bind(action)
    .bind(target)
    .bind(reason)
    .bind(details)
    .bind(case_id)
    .execute(&app.db)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct StaffChange {
    pub role: String,
}

/// Owner-only staff assignment. A platform admin cannot promote anyone, and
/// no endpoint can replace or revoke the configured owner.
pub async fn set_staff(State(app): State<Shared>, Member(v): Member, Path(account): Path<Uuid>, Json(req): Json<StaffChange>) -> Result<Json<Value>> {
    require_owner(&app, &v).await?;
    let r = PlatformRole::parse(&req.role);
    if matches!(r, PlatformRole::None | PlatformRole::Owner) || owner_id(&app) == Some(account) || account == v.account_id {
        return Err(Error::Forbidden);
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members WHERE account_id = $1)").bind(account).fetch_one(&app.db).await?;
    if !exists {
        return Err(Error::NotFound);
    }
    sqlx::query(
        "INSERT INTO platform_roles (account_id, role, assigned_by) VALUES ($1, $2, $3)
         ON CONFLICT (account_id) DO UPDATE SET role = $2, assigned_by = $3, assigned_at = now(), revoked_at = NULL",
    )
    .bind(account)
    .bind(r.as_str())
    .bind(v.account_id)
    .execute(&app.db)
    .await?;
    audit(&app, v.account_id, "platform_staff_assign", Some(account), "", None, json!({"role": r.as_str()})).await?;
    Ok(Json(json!({"ok": true, "role": r.as_str()})))
}

pub async fn revoke_staff(State(app): State<Shared>, Member(v): Member, Path(account): Path<Uuid>) -> Result<Json<Value>> {
    require_owner(&app, &v).await?;
    if owner_id(&app) == Some(account) || account == v.account_id {
        return Err(Error::Forbidden);
    }
    sqlx::query("UPDATE platform_roles SET revoked_at = now() WHERE account_id = $1 AND revoked_at IS NULL").bind(account).execute(&app.db).await?;
    audit(&app, v.account_id, "platform_staff_revoke", Some(account), "", None, json!({})).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct SanctionRequest {
    pub kind: String,
    pub minutes: Option<i64>,
    pub reason: String,
    pub case_id: Option<Uuid>,
}

fn sanction_rank(kind: &str) -> Option<PlatformRole> {
    match kind {
        "warning" => Some(PlatformRole::Support),
        "suspension" => Some(PlatformRole::TrustSafety),
        "permanent_ban" => Some(PlatformRole::Administrator),
        _ => None,
    }
}

/// Global sanctions are separate from community sanctions and immediately
/// invalidate all sessions. The Viewer/Member extractor enforces them on every
/// authenticated endpoint, including Matrix token, calls and media APIs.
pub async fn sanction(State(app): State<Shared>, Member(v): Member, Path(account): Path<Uuid>, Json(req): Json<SanctionRequest>) -> Result<Json<Value>> {
    let actor_role = require(&app, &v, sanction_rank(&req.kind).ok_or(Error::Bad("kind"))?).await?;
    if account == v.account_id || owner_id(&app) == Some(account) {
        return Err(Error::Forbidden);
    }
    let target_role = role(&app, account).await?;
    if target_role >= actor_role && target_role != PlatformRole::None {
        return Err(Error::Forbidden);
    }
    let reason = audit_reason(&req.reason)?;
    if reason.trim().is_empty() {
        return Err(Error::Bad("reason_required"));
    }
    let expires = match req.kind.as_str() {
        "warning" => None,
        "suspension" => Some(OffsetDateTime::now_utc() + Duration::minutes(req.minutes.filter(|n| (1..=525600).contains(n)).ok_or(Error::Bad("bad_duration"))?)),
        "permanent_ban" => None,
        _ => unreachable!(),
    };
    let id = Uuid::new_v4();
    let mut tx = app.db.begin().await?;
    sqlx::query(
        "INSERT INTO platform_sanctions (id, account_id, kind, expires_at, reason, actor_id, case_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(account)
    .bind(&req.kind)
    .bind(expires)
    .bind(&reason)
    .bind(v.account_id)
    .bind(req.case_id)
    .execute(&mut *tx)
    .await?;
    let sessions: Vec<(Vec<u8>,)> = sqlx::query_as("DELETE FROM sessions WHERE account_id = $1 RETURNING token_hash").bind(account).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    audit(&app, v.account_id, "platform_sanction", Some(account), &reason, req.case_id, json!({"kind": req.kind, "minutes": req.minutes})).await?;
    app.hub.to(&account, crate::hub::Personal::Close(json!({"type": "platform_sanction", "kind": req.kind, "reason": reason})));
    Ok(Json(json!({"id": id, "sessions_revoked": sessions.len(), "expires_at": expires.map(crate::auth::rfc3339)})))
}

pub async fn revoke_sanction(State(app): State<Shared>, Member(v): Member, Path(id): Path<Uuid>) -> Result<Json<Value>> {
    require(&app, &v, PlatformRole::TrustSafety).await?;
    let n = sqlx::query("UPDATE platform_sanctions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL").bind(id).execute(&app.db).await?.rows_affected();
    if n == 0 { return Err(Error::NotFound); }
    audit(&app, v.account_id, "platform_sanction_revoke", None, "", None, json!({"sanction_id": id})).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct CaseRequest {
    pub target_account: Uuid,
    #[serde(default = "default_scope")]
    pub scope: String,
    pub community_id: Option<String>,
    pub reason: String,
    #[serde(default = "default_severity")]
    pub severity: String,
}
fn default_scope() -> String { "platform".into() }
fn default_severity() -> String { "normal".into() }

pub async fn create_case(State(app): State<Shared>, Member(v): Member, Json(req): Json<CaseRequest>) -> Result<Json<Value>> {
    require(&app, &v, if req.scope == "platform" { PlatformRole::TrustSafety } else { PlatformRole::None }).await?;
    if req.scope == "community" {
        let community = req.community_id.as_deref().ok_or(Error::Bad("community_id"))?;
        let cr = community_role(&app, community, v.account_id).await?;
        if !matches!(cr.as_str(), "owner" | "admin" | "moderator") { return Err(Error::Forbidden); }
    } else if req.scope != "platform" {
        return Err(Error::Bad("scope"));
    }
    if !["low", "normal", "high", "critical"].contains(&req.severity.as_str()) { return Err(Error::Bad("severity")); }
    let reason = audit_reason(&req.reason)?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO moderation_cases (id, scope, community_id, target_account, created_by, reason, severity) VALUES ($1,$2,$3,$4,$5,$6,$7)")
        .bind(id).bind(&req.scope).bind(req.community_id).bind(req.target_account).bind(v.account_id).bind(&reason).bind(&req.severity).execute(&app.db).await?;
    audit(&app, v.account_id, "case_create", Some(req.target_account), &reason, Some(id), json!({"scope": req.scope, "severity": req.severity})).await?;
    Ok(Json(json!({"id": id})))
}

pub async fn list_cases(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    require(&app, &v, PlatformRole::TrustSafety).await?;
    let rows: Vec<(Uuid,String,Option<String>,Uuid,String,String,String,OffsetDateTime)> = sqlx::query_as("SELECT id,scope,community_id,target_account,status,severity,reason,created_at FROM moderation_cases WHERE status <> 'closed' ORDER BY created_at DESC LIMIT 200").fetch_all(&app.db).await?;
    Ok(Json(json!(rows.iter().map(|r| json!({"id":r.0,"scope":r.1,"community_id":r.2,"target_account":r.3,"status":r.4,"severity":r.5,"reason":r.6,"created_at":crate::auth::rfc3339(r.7)})).collect::<Vec<_>>())))
}

pub async fn platform_state(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let role = require(&app, &v, PlatformRole::Support).await?;
    let staff = if role == PlatformRole::Owner {
        let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT m.account_id, m.name, p.role FROM platform_roles p
             JOIN members m ON m.account_id = p.account_id
             WHERE p.revoked_at IS NULL AND p.role <> 'platform_owner' AND m.account_id <> $1
             ORDER BY m.name, m.account_id",
        )
        .bind(v.account_id)
        .fetch_all(&app.db)
        .await?;
        Some(rows.into_iter().map(|(id, name, role)| json!({"id": id, "name": name, "role": role})).collect::<Vec<_>>())
    } else {
        None
    };
    let members: i64 = sqlx::query_scalar("SELECT count(*) FROM members").fetch_one(&app.db).await?;
    let open_cases: i64 = sqlx::query_scalar("SELECT count(*) FROM moderation_cases WHERE status NOT IN ('closed','resolved')").fetch_one(&app.db).await?;
    let open_reports: i64 = sqlx::query_scalar("SELECT count(*) FROM reports WHERE status = 'open'").fetch_one(&app.db).await?;
    let audit: Vec<Value> = sqlx::query_as::<_, (i64,Uuid,Option<Uuid>,String,String,Value,OffsetDateTime)>("SELECT id,actor_id,target_account,action,reason,details,created_at FROM mod_log WHERE scope = 'platform' ORDER BY id DESC LIMIT 100").fetch_all(&app.db).await?.into_iter().map(|r| json!({"id":r.0,"actor_id":r.1,"target_account":r.2,"action":r.3,"reason":r.4,"details":r.5,"created_at":crate::auth::rfc3339(r.6)})).collect();
    Ok(Json(json!({"role": role.as_str(), "staff": staff, "members": members, "open_cases": open_cases, "open_reports": open_reports, "audit": audit})))
}


#[derive(Deserialize)]
pub struct ReportFilter {
    pub status: Option<String>,
}

/// Global Safety Center report queue. It reuses the existing report records,
/// but requires Trust & Safety rather than a community moderator role.
pub async fn reports(State(app): State<Shared>, Member(v): Member, axum::extract::Query(f): axum::extract::Query<ReportFilter>) -> Result<Json<Value>> {
    require(&app, &v, PlatformRole::TrustSafety).await?;
    let status = f.status.unwrap_or_else(|| "open".into());
    if !["open", "resolved", "dismissed"].contains(&status.as_str()) { return Err(Error::Bad("bad_status")); }
    let rows: Vec<(i64,String,String,OffsetDateTime,i64,i64,String,Option<OffsetDateTime>,Uuid,String,Uuid,String)> = sqlx::query_as(
        "SELECT r.id,r.reason,r.status,r.created_at,m.id,m.channel_id,m.body,m.deleted_at,a.account_id,a.name,p.account_id,p.name
         FROM reports r JOIN messages m ON m.id=r.message_id JOIN members a ON a.account_id=m.author_id JOIN members p ON p.account_id=r.reporter_id
         WHERE r.status=$1 ORDER BY r.id DESC LIMIT 200")
        .bind(&status).fetch_all(&app.db).await?;
    Ok(Json(json!(rows.iter().map(|r| json!({
        "id":r.0,"reason":r.1,"status":r.2,"created_at":crate::auth::rfc3339(r.3),
        "message":{"id":r.4,"channel_id":r.5,"body":r.6,"deleted":r.7.is_some()},
        "author":{"id":r.8,"name":r.9},"reporter":{"id":r.10,"name":r.11}
    })).collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct ReportDecision { pub status: String, #[serde(default)] pub reason: String, pub case_id: Option<Uuid> }

pub async fn handle_report(State(app): State<Shared>, Member(v): Member, Path(id): Path<i64>, Json(b): Json<ReportDecision>) -> Result<Json<Value>> {
    require(&app, &v, PlatformRole::TrustSafety).await?;
    if !["resolved", "dismissed"].contains(&b.status.as_str()) { return Err(Error::Bad("bad_status")); }
    let n = sqlx::query("UPDATE reports SET status=$2, handled_by=$3, handled_at=now() WHERE id=$1 AND status='open'")
        .bind(id).bind(&b.status).bind(v.account_id).execute(&app.db).await?.rows_affected();
    if n == 0 { return Err(Error::NotFound); }
    audit(&app, v.account_id, &format!("platform_report_{}", b.status), None, &b.reason, b.case_id, json!({"report_id": id})).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct AppealRequest { pub case_id: Uuid, pub statement: String }

/// Users may appeal their own platform case; staff can read the queue.
pub async fn create_appeal(State(app): State<Shared>, Member(v): Member, Json(a): Json<AppealRequest>) -> Result<Json<Value>> {
    let reason = audit_reason(&a.statement)?;
    let target: Option<Uuid> = sqlx::query_scalar("SELECT target_account FROM moderation_cases WHERE id=$1 AND scope='platform'").bind(a.case_id).fetch_optional(&app.db).await?;
    if target != Some(v.account_id) { return Err(Error::Forbidden); }
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO moderation_appeals (id,case_id,appellant,statement) VALUES ($1,$2,$3,$4)")
        .bind(id).bind(a.case_id).bind(v.account_id).bind(&reason).execute(&app.db).await?;
    audit(&app, v.account_id, "appeal_create", Some(v.account_id), &reason, Some(a.case_id), json!({"appeal_id": id})).await?;
    Ok(Json(json!({"id": id})))
}

pub async fn appeals(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    require(&app, &v, PlatformRole::TrustSafety).await?;
    let rows: Vec<(Uuid,Uuid,Uuid,String,String,OffsetDateTime)> = sqlx::query_as("SELECT id,case_id,appellant,statement,status,created_at FROM moderation_appeals WHERE status='open' ORDER BY created_at DESC LIMIT 200").fetch_all(&app.db).await?;
    Ok(Json(json!(rows.iter().map(|r| json!({"id":r.0,"case_id":r.1,"appellant":r.2,"statement":r.3,"status":r.4,"created_at":crate::auth::rfc3339(r.5)})).collect::<Vec<_>>())))
}
