//! Account entitlements: plan tier, configurable limits, badges and Raye Sparks.
//!
//! There is no billing here. A Raye Plus period is a `subscriptions` row written
//! by a server administrator (development and testing grants) or, later, by a
//! separate payment service; everyone else is on Free. Everything a client is
//! allowed to do is computed here, on the server: the web client only displays it.
//! Encryption, privacy, calls, DMs and security features are never tiered.

use std::sync::OnceLock;

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::auth::{Member, Viewer};
use crate::error::{Error, Result};
use crate::Shared;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Limits {
    pub max_upload_bytes: u64,
    pub storage_quota_bytes: u64,
    /// Highest screen share preset the client may request ("1080p60", "4k120", "source").
    pub max_stream_quality: String,
    pub sparks: i64,
    pub animated_avatar: bool,
    pub animated_banner: bool,
    pub profile_decorations: bool,
    pub profile_effects: bool,
    pub custom_profile_colors: bool,
    pub extra_themes: bool,
    pub custom_emoji: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits::free()
    }
}

const MB: u64 = 1024 * 1024;
const GB: u64 = 1024 * MB;

impl Limits {
    pub fn free() -> Self {
        Limits {
            max_upload_bytes: 250 * MB,
            storage_quota_bytes: 2 * GB,
            max_stream_quality: "1080p60".into(),
            sparks: 0,
            animated_avatar: false,
            animated_banner: false,
            profile_decorations: false,
            profile_effects: false,
            custom_profile_colors: false,
            extra_themes: false,
            custom_emoji: false,
        }
    }

    pub fn plus() -> Self {
        Limits {
            max_upload_bytes: 5 * GB,
            storage_quota_bytes: 25 * GB,
            max_stream_quality: "source".into(),
            sparks: 2,
            animated_avatar: true,
            animated_banner: true,
            profile_decorations: true,
            profile_effects: true,
            custom_profile_colors: true,
            extra_themes: true,
            custom_emoji: true,
        }
    }
}

/// Operator policy, from the environment (all optional):
/// `RAYE_COMMUNITY_TIER_LIMITS` = `{"free": {...}, "plus": {...}}` (partial objects),
/// `RAYE_COMMUNITY_PLUS_GRACE_DAYS`, `RAYE_COMMUNITY_SPARK_COOLDOWN_DAYS`,
/// `RAYE_COMMUNITY_SPARK_LEVELS` (comma-separated thresholds),
/// `RAYE_COMMUNITY_EARLY_MEMBER_UNTIL`, `RAYE_COMMUNITY_EARLY_SUPPORTER_UNTIL` (RFC 3339).
#[derive(Clone, Debug)]
pub struct Policy {
    pub free: Limits,
    pub plus: Limits,
    pub grace: Duration,
    pub spark_cooldown: Duration,
    pub spark_levels: Vec<i64>,
    pub early_member_until: Option<OffsetDateTime>,
    pub early_supporter_until: Option<OffsetDateTime>,
}

/// Raye Plus milestones in months, one badge level each.
pub const PLUS_MILESTONES: [i64; 7] = [1, 3, 6, 12, 24, 36, 60];

fn merge(base: Limits, patch: Option<&Value>) -> Limits {
    let Some(patch) = patch else { return base };
    let mut v = serde_json::to_value(&base).unwrap_or_default();
    if let (Some(obj), Some(p)) = (v.as_object_mut(), patch.as_object()) {
        for (k, x) in p {
            if obj.contains_key(k) {
                obj.insert(k.clone(), x.clone());
            }
        }
    }
    serde_json::from_value(v).unwrap_or(base)
}

impl Policy {
    pub fn from_env() -> Policy {
        let var = |k: &str| std::env::var(k).ok().filter(|s| !s.trim().is_empty());
        let days = |k: &str, d: i64| var(k).and_then(|s| s.parse::<i64>().ok()).filter(|n| *n >= 0).unwrap_or(d);
        let date = |k: &str| {
            var(k).and_then(|s| OffsetDateTime::parse(&s, &time::format_description::well_known::Rfc3339).ok())
        };
        let tiers: Value = var("RAYE_COMMUNITY_TIER_LIMITS")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null);
        let mut levels: Vec<i64> = var("RAYE_COMMUNITY_SPARK_LEVELS")
            .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
            .unwrap_or_else(|| vec![2, 7, 14, 30]);
        levels.sort_unstable();
        Policy {
            free: merge(Limits::free(), tiers.get("free")),
            plus: merge(Limits::plus(), tiers.get("plus")),
            grace: Duration::days(days("RAYE_COMMUNITY_PLUS_GRACE_DAYS", 3)),
            spark_cooldown: Duration::days(days("RAYE_COMMUNITY_SPARK_COOLDOWN_DAYS", 7)),
            spark_levels: levels,
            early_member_until: date("RAYE_COMMUNITY_EARLY_MEMBER_UNTIL"),
            early_supporter_until: date("RAYE_COMMUNITY_EARLY_SUPPORTER_UNTIL"),
        }
    }
}

pub fn policy() -> &'static Policy {
    static P: OnceLock<Policy> = OnceLock::new();
    P.get_or_init(Policy::from_env)
}

/// Community level for a number of active Sparks (0 when below the first threshold).
pub fn spark_level(levels: &[i64], sparks: i64) -> usize {
    levels.iter().take_while(|t| sparks >= **t).count()
}

/// Months of uninterrupted Raye Plus ending now, from (start, end) periods:
/// a gap no longer than the grace period does not break the run.
pub fn continuous_months(mut periods: Vec<(OffsetDateTime, OffsetDateTime)>, now: OffsetDateTime, grace: Duration) -> i64 {
    periods.retain(|(s, _)| *s <= now);
    periods.sort_by_key(|(s, _)| *s);
    let mut run: Option<(OffsetDateTime, OffsetDateTime)> = None;
    for (s, e) in periods {
        run = match run {
            Some((rs, re)) if s <= re + grace => Some((rs, re.max(e))),
            _ => Some((s, e)),
        };
    }
    match run {
        Some((start, end)) if end + grace > now => (now - start).whole_days() / 30,
        _ => 0,
    }
}

/// The lower of two stream presets, in the server's quality order.
pub fn cap_quality<'a>(channel: &'a str, plan: &'a str) -> &'a str {
    let rank = |q: &str| crate::server_admin::VIDEO_QUALITIES.iter().position(|x| *x == q).unwrap_or(4);
    if rank(plan) < rank(channel) {
        plan
    } else {
        channel
    }
}

pub fn plus_level(months: i64) -> usize {
    PLUS_MILESTONES.iter().take_while(|m| months >= **m).count()
}

#[derive(Debug, Serialize)]
pub struct Entitlements {
    pub tier: &'static str,
    pub limits: Limits,
    pub plus_until: Option<String>,
    pub plus_months: i64,
    pub plus_level: usize,
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339).unwrap_or_default()
}

pub async fn of(app: &Shared, account: Uuid) -> Result<Entitlements> {
    let p = policy();
    let rows: Vec<(OffsetDateTime, OffsetDateTime)> = sqlx::query_as(
        "SELECT started_at, CASE WHEN status = 'revoked' THEN least(expires_at, created_at) ELSE expires_at END
         FROM subscriptions WHERE account_id = $1 AND tier = 'plus' AND status <> 'revoked'",
    )
    .bind(account)
    .fetch_all(&app.db)
    .await?;
    let now = OffsetDateTime::now_utc();
    let current = rows.iter().filter(|(s, e)| *s <= now && *e + p.grace > now).map(|(_, e)| *e).max();
    let months = continuous_months(rows, now, p.grace);
    Ok(match current {
        Some(until) => Entitlements {
            tier: "plus",
            limits: p.plus.clone(),
            plus_until: Some(rfc3339(until)),
            plus_months: months,
            plus_level: plus_level(months),
        },
        None => Entitlements { tier: "free", limits: p.free.clone(), plus_until: None, plus_months: 0, plus_level: 0 },
    })
}

/// SQL condition: `$a` currently has Raye Plus (grace included), `$g` the grace interval.
const ENTITLED: &str = "EXISTS (SELECT 1 FROM subscriptions s WHERE s.account_id = a.account_id AND s.tier = 'plus'
    AND s.status <> 'revoked' AND s.started_at <= now() AND s.expires_at + $2 > now())";

/// Launch badges, awarded once and kept. Called at sign-in; idempotent.
pub async fn award_launch_badges(app: &Shared, account: Uuid) -> Result<()> {
    let p = policy();
    if let Some(until) = p.early_member_until {
        sqlx::query(
            "INSERT INTO account_badges (account_id, badge_id)
             SELECT account_id, 'early-member' FROM members WHERE account_id = $1 AND created_at <= $2
             ON CONFLICT DO NOTHING",
        )
        .bind(account)
        .bind(until)
        .execute(&app.db)
        .await?;
    }
    if let Some(until) = p.early_supporter_until {
        sqlx::query(
            "INSERT INTO account_badges (account_id, badge_id)
             SELECT $1, 'early-supporter' WHERE EXISTS (
                 SELECT 1 FROM subscriptions WHERE account_id = $1 AND tier = 'plus' AND status <> 'revoked'
                   AND source <> 'dev' AND started_at <= $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(account)
        .bind(until)
        .execute(&app.db)
        .await?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct ShownBadge {
    pub id: String,
    pub name: String,
    pub description: String,
    pub level: i32,
    pub awarded_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
}

/// Badges shown on a profile: stored ones still valid and not hidden, plus derived ones.
pub async fn badges_of(app: &Shared, account: Uuid) -> Result<Vec<ShownBadge>> {
    badges_for(app, account, false).await
}

async fn badges_for(app: &Shared, account: Uuid, include_hidden: bool) -> Result<Vec<ShownBadge>> {
    let rows: Vec<(String, String, String, i32, OffsetDateTime, bool)> = sqlx::query_as(
        "SELECT b.id, b.name, b.description, ab.level, ab.awarded_at, ab.hidden
         FROM account_badges ab JOIN badges b ON b.id = ab.badge_id
         WHERE ab.account_id = $1 AND ab.revoked_at IS NULL AND ($2 OR NOT ab.hidden)
           AND (ab.expires_at IS NULL OR ab.expires_at > now()) AND NOT b.derived
         ORDER BY b.sort",
    )
    .bind(account)
    .bind(include_hidden)
    .fetch_all(&app.db)
    .await?;
    let mut out: Vec<ShownBadge> = rows
        .into_iter()
        .map(|(id, name, description, level, at, hidden)| ShownBadge { id, name, description, level, awarded_at: Some(rfc3339(at)), visible: include_hidden.then_some(!hidden) })
        .collect();
    let hidden: Vec<String> = sqlx::query_scalar("SELECT badge_id FROM account_badges WHERE account_id = $1 AND hidden")
        .bind(account)
        .fetch_all(&app.db)
        .await?;
    let ent = of(app, account).await?;
    let derived = |id: &str| -> Option<(String, String, Option<bool>)> {
        let visible = !hidden.iter().any(|h| h == id);
        if !visible && !include_hidden {
            return None;
        }
        match id {
            "raye-plus" => Some(("Raye Plus".into(), "Supports Raye with a Raye Plus membership.".into(), include_hidden.then_some(visible))),
            _ => Some(("Spark Supporter".into(), "Gives Sparks to a community.".into(), include_hidden.then_some(visible))),
        }
    };
    if ent.tier == "plus" {
        if let Some((name, description, visible)) = derived("raye-plus") {
            out.push(ShownBadge { id: "raye-plus".into(), name, description, level: ent.plus_level as i32, awarded_at: None, visible });
        }
        let sparking: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM spark_allocations WHERE account_id = $1 AND released_at IS NULL)")
            .bind(account)
            .fetch_one(&app.db)
            .await?;
        if sparking {
            if let Some((name, description, visible)) = derived("spark-supporter") {
                out.push(ShownBadge { id: "spark-supporter".into(), name, description, level: 0, awarded_at: None, visible });
            }
        }
    }
    Ok(out)
}

/// Active badges and their display preference, scoped to the signed-in account.
pub async fn my_badges(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    Ok(Json(json!({ "badges": badges_for(&app, v.account_id, true).await? })))
}

/// Active Sparks of a community: only allocations of people whose Raye Plus is
/// still valid count, so an expired or cancelled membership stops counting on
/// its own and counts again if renewed.
pub async fn community_sparks(app: &Shared, community: &str) -> Result<i64> {
    let q = format!("SELECT count(*) FROM spark_allocations a WHERE a.community_id = $1 AND a.released_at IS NULL AND {ENTITLED}");
    Ok(sqlx::query_scalar(&q).bind(community).bind(policy().grace).fetch_one(&app.db).await?)
}

// --- HTTP -------------------------------------------------------------------------

/// `GET /api/me/entitlements`
pub async fn mine(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let e = of(&app, v.account_id).await?;
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM spark_allocations WHERE account_id = $1 AND released_at IS NULL")
        .bind(v.account_id)
        .fetch_one(&app.db)
        .await?;
    Ok(Json(json!({
        "tier": e.tier,
        "limits": e.limits,
        "plus_until": e.plus_until,
        "plus_months": e.plus_months,
        "plus_level": e.plus_level,
        "plus_milestones": PLUS_MILESTONES,
        "sparks": { "total": e.limits.sparks, "used": used },
        "billing": "unavailable",
    })))
}

/// `GET /api/plans`: what each plan includes, for the Raye Plus page. Prices are
/// display values (`RAYE_COMMUNITY_PLUS_PRICES`, e.g. "CAD 4.99/month,CAD 49.99/year");
/// nothing can be bought yet.
pub async fn plans(Member(_): Member) -> Json<Value> {
    let p = policy();
    let prices: Vec<String> = std::env::var("RAYE_COMMUNITY_PLUS_PRICES")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.split(',').map(|x| x.trim().to_owned()).collect())
        .unwrap_or_else(|| vec!["CAD 4.99/month".into(), "CAD 49.99/year".into()]);
    Json(json!({
        "free": p.free,
        "plus": p.plus,
        "plus_prices": prices,
        "purchase": "unavailable",
        "spark_levels": p.spark_levels,
        "spark_cooldown_days": p.spark_cooldown.whole_days(),
        "plus_milestones": PLUS_MILESTONES,
    }))
}

/// `GET /api/badges`: the catalog.
pub async fn catalog(State(app): State<Shared>, Member(_): Member) -> Result<Json<Value>> {
    let rows: Vec<(String, String, String, bool, bool, i32)> =
        sqlx::query_as("SELECT id, name, description, permanent, derived, max_level FROM badges ORDER BY sort")
            .fetch_all(&app.db)
            .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, description, permanent, derived, max_level)| json!({"id": id, "name": name, "description": description, "permanent": permanent, "derived": derived, "max_level": max_level}))
        .collect();
    Ok(Json(json!({ "badges": list })))
}

/// `GET /api/users/{id}/badges`
pub async fn of_user(State(app): State<Shared>, Member(_): Member, Path(id): Path<Uuid>) -> Result<Json<Value>> {
    Ok(Json(json!({ "badges": badges_of(&app, id).await? })))
}

/// `GET /api/badges/by-mxid/{mxid}`: badges of a Matrix user, for profile popovers.
pub async fn of_mxid(State(app): State<Shared>, Member(_): Member, Path(mxid): Path<String>) -> Result<Json<Value>> {
    let localpart = mxid.trim_start_matches('@').split(':').next().unwrap_or_default().to_owned();
    let account: Option<Uuid> = sqlx::query_scalar("SELECT account_id FROM matrix_users WHERE localpart = $1")
        .bind(&localpart)
        .fetch_optional(&app.db)
        .await?;
    let Some(account) = account else { return Ok(Json(json!({ "badges": [] }))) };
    let since: Option<OffsetDateTime> = sqlx::query_scalar("SELECT created_at FROM members WHERE account_id = $1")
        .bind(account)
        .fetch_optional(&app.db)
        .await?;
    Ok(Json(json!({ "badges": badges_of(&app, account).await?, "member_since": since.map(rfc3339) })))
}

#[derive(Deserialize)]
pub struct Display {
    pub visible: bool,
}

/// `PUT /api/me/badges/{badge}`: show or hide one of my badges on my profile.
pub async fn set_display(State(app): State<Shared>, Member(v): Member, Path(badge): Path<String>, Json(d): Json<Display>) -> Result<Json<Value>> {
    let derived: Option<bool> = sqlx::query_scalar("SELECT derived FROM badges WHERE id = $1").bind(&badge).fetch_optional(&app.db).await?;
    let Some(derived) = derived else { return Err(Error::NotFound) };
    if derived {
        // Display preference only: a revoked row keeps a derived badge from ever being "owned".
        sqlx::query(
            "INSERT INTO account_badges (account_id, badge_id, hidden, revoked_at) VALUES ($1, $2, $3, now())
             ON CONFLICT (account_id, badge_id) DO UPDATE SET hidden = $3",
        )
        .bind(v.account_id)
        .bind(&badge)
        .bind(!d.visible)
        .execute(&app.db)
        .await?;
    } else {
        let n = sqlx::query("UPDATE account_badges SET hidden = $3 WHERE account_id = $1 AND badge_id = $2 AND revoked_at IS NULL")
            .bind(v.account_id)
            .bind(&badge)
            .bind(!d.visible)
            .execute(&app.db)
            .await?
            .rows_affected();
        if n == 0 {
            return Err(Error::NotFound);
        }
    }
    Ok(Json(json!({ "ok": true })))
}

async fn require_admin_over(app: &Shared, v: &Viewer, target: Uuid) -> Result<()> {
    if !crate::server_admin::is_server_admin(app, v).await {
        return Err(Error::Forbidden);
    }
    // Nobody grants themselves badges or Raye Plus, administrators included.
    if v.account_id == target {
        return Err(Error::Forbidden);
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members WHERE account_id = $1)").bind(target).fetch_one(&app.db).await?;
    if !exists {
        return Err(Error::NotFound);
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Award {
    pub badge_id: String,
    #[serde(default)]
    pub level: i32,
    pub expires_at: Option<String>,
}

/// `POST /api/admin/accounts/{id}/badges`
pub async fn award(State(app): State<Shared>, Member(v): Member, Path(target): Path<Uuid>, Json(a): Json<Award>) -> Result<Json<Value>> {
    require_admin_over(&app, &v, target).await?;
    let row: Option<(bool, i32)> = sqlx::query_as("SELECT derived, max_level FROM badges WHERE id = $1").bind(&a.badge_id).fetch_optional(&app.db).await?;
    let Some((derived, max_level)) = row else { return Err(Error::NotFound) };
    if a.badge_id == "founder" {
        return Err(Error::Forbidden);
    }
    if derived {
        return Err(Error::Bad("derived_badge"));
    }
    if a.level < 0 || a.level > max_level {
        return Err(Error::Bad("level"));
    }
    let expires = match &a.expires_at {
        Some(s) => Some(OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).map_err(|_| Error::Bad("expires_at"))?),
        None => None,
    };
    sqlx::query(
        "INSERT INTO account_badges (account_id, badge_id, level, expires_at, awarded_by)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (account_id, badge_id) DO UPDATE
           SET level = $3, expires_at = $4, awarded_by = $5, revoked_at = NULL, awarded_at = now()",
    )
    .bind(target)
    .bind(&a.badge_id)
    .bind(a.level)
    .bind(expires)
    .bind(v.account_id)
    .execute(&app.db)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /api/admin/accounts/{id}/badges/{badge}`
pub async fn revoke(State(app): State<Shared>, Member(v): Member, Path((target, badge)): Path<(Uuid, String)>) -> Result<Json<Value>> {
    require_admin_over(&app, &v, target).await?;
    if badge == "founder" {
        return Err(Error::Forbidden);
    }
    sqlx::query("UPDATE account_badges SET revoked_at = now() WHERE account_id = $1 AND badge_id = $2 AND revoked_at IS NULL")
        .bind(target)
        .bind(&badge)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Grant {
    /// Length of the grant, 1 to 24 months.
    pub months: i64,
    /// "dev" for development and testing, "grant" for a gifted membership.
    pub source: String,
}

/// `POST /api/admin/accounts/{id}/plus`: a development, testing or gifted Raye Plus period.
pub async fn grant_plus(State(app): State<Shared>, Member(v): Member, Path(target): Path<Uuid>, Json(g): Json<Grant>) -> Result<Json<Value>> {
    require_admin_over(&app, &v, target).await?;
    if !(1..=24).contains(&g.months) {
        return Err(Error::Bad("months"));
    }
    if g.source != "dev" && g.source != "grant" {
        return Err(Error::Bad("source"));
    }
    sqlx::query(
        "INSERT INTO subscriptions (account_id, tier, status, source, started_at, expires_at, granted_by)
         VALUES ($1, 'plus', 'canceled', $2, now(), now() + make_interval(days => $3::int), $4)",
    )
    .bind(target)
    .bind(&g.source)
    .bind((g.months * 30) as i32)
    .bind(v.account_id)
    .execute(&app.db)
    .await?;
    award_launch_badges(&app, target).await?;
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /api/admin/accounts/{id}/plus`: ends every running grant now.
pub async fn revoke_plus(State(app): State<Shared>, Member(v): Member, Path(target): Path<Uuid>) -> Result<Json<Value>> {
    require_admin_over(&app, &v, target).await?;
    sqlx::query("UPDATE subscriptions SET status = 'revoked' WHERE account_id = $1 AND status <> 'revoked' AND source <> 'provider'")
        .bind(target)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct CommunityReq {
    pub name: String,
    #[serde(default = "yes")]
    pub sparks_eligible: bool,
}
fn yes() -> bool {
    true
}

/// `PUT /api/admin/communities/{id}`: registers a provisioned community for Sparks.
pub async fn put_community(State(app): State<Shared>, Member(v): Member, Path(id): Path<String>, Json(c): Json<CommunityReq>) -> Result<Json<Value>> {
    if !crate::server_admin::is_server_admin(&app, &v).await {
        return Err(Error::Forbidden);
    }
    let name = crate::text::name(&c.name);
    if !id.starts_with('!') || name.is_empty() {
        return Err(Error::Bad("community"));
    }
    sqlx::query(
        "INSERT INTO communities (id, name, sparks_eligible) VALUES ($1, $2, $3)
         ON CONFLICT (id) DO UPDATE SET name = $2, sparks_eligible = $3",
    )
    .bind(&id)
    .bind(&name)
    .bind(c.sparks_eligible)
    .execute(&app.db)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

/// `GET /api/communities/{id}/sparks`
pub async fn community(State(app): State<Shared>, Member(_): Member, Path(id): Path<String>) -> Result<Json<Value>> {
    let eligible: Option<bool> = sqlx::query_scalar("SELECT sparks_eligible FROM communities WHERE id = $1").bind(&id).fetch_optional(&app.db).await?;
    let Some(eligible) = eligible else { return Err(Error::NotFound) };
    let p = policy();
    let sparks = community_sparks(&app, &id).await?;
    let level = spark_level(&p.spark_levels, sparks);
    let q = format!(
        "SELECT m.name, min(a.assigned_at), count(*) FROM spark_allocations a JOIN members m ON m.account_id = a.account_id
         WHERE a.community_id = $1 AND a.released_at IS NULL AND {ENTITLED}
         GROUP BY m.name ORDER BY min(a.assigned_at) LIMIT 100"
    );
    let supporters: Vec<(String, OffsetDateTime, i64)> = sqlx::query_as(&q).bind(&id).bind(p.grace).fetch_all(&app.db).await?;
    Ok(Json(json!({
        "eligible": eligible,
        "sparks": sparks,
        "level": level,
        "levels": p.spark_levels,
        "next_level_at": p.spark_levels.get(level),
        "supporters": supporters.into_iter().map(|(name, since, n)| json!({"name": name, "since": rfc3339(since), "sparks": n})).collect::<Vec<_>>(),
    })))
}

/// `GET /api/me/sparks`: my allocations, current and past.
pub async fn my_sparks(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let rows: Vec<(i64, String, String, OffsetDateTime, Option<OffsetDateTime>)> = sqlx::query_as(
        "SELECT a.id, a.community_id, c.name, a.assigned_at, a.released_at
         FROM spark_allocations a JOIN communities c ON c.id = a.community_id
         WHERE a.account_id = $1 ORDER BY a.assigned_at DESC LIMIT 100",
    )
    .bind(v.account_id)
    .fetch_all(&app.db)
    .await?;
    let cooldown = policy().spark_cooldown;
    Ok(Json(json!({
        "allocations": rows.into_iter().map(|(id, cid, name, at, rel)| json!({
            "id": id, "community_id": cid, "community": name, "assigned_at": rfc3339(at),
            "released_at": rel.map(rfc3339), "movable_at": rfc3339(at + cooldown),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct Give {
    pub community_id: String,
}

/// `POST /api/sparks`: gives one of my Sparks to a community.
pub async fn give(State(app): State<Shared>, Member(v): Member, Json(g): Json<Give>) -> Result<Json<Value>> {
    let ent = of(&app, v.account_id).await?;
    if ent.limits.sparks <= 0 {
        return Err(Error::Forbidden);
    }
    let mut tx = app.db.begin().await?;
    // Serializes this person's allocations: two parallel requests cannot both pass the count.
    sqlx::query("SELECT 1 FROM members WHERE account_id = $1 FOR UPDATE").bind(v.account_id).execute(&mut *tx).await?;
    let eligible: Option<bool> = sqlx::query_scalar("SELECT sparks_eligible FROM communities WHERE id = $1").bind(&g.community_id).fetch_optional(&mut *tx).await?;
    if eligible != Some(true) {
        return Err(Error::NotFound);
    }
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM spark_allocations WHERE account_id = $1 AND released_at IS NULL")
        .bind(v.account_id)
        .fetch_one(&mut *tx)
        .await?;
    if used >= ent.limits.sparks {
        return Err(Error::Conflict("no_spark_left"));
    }
    let id: i64 = sqlx::query_scalar("INSERT INTO spark_allocations (account_id, community_id) VALUES ($1, $2) RETURNING id")
        .bind(v.account_id)
        .bind(&g.community_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id })))
}

/// `DELETE /api/sparks/{id}`: takes a Spark back, once the cooldown has passed.
pub async fn take_back(State(app): State<Shared>, Member(v): Member, Path(id): Path<i64>) -> Result<Json<Value>> {
    let row: Option<OffsetDateTime> = sqlx::query_scalar("SELECT assigned_at FROM spark_allocations WHERE id = $1 AND account_id = $2 AND released_at IS NULL")
        .bind(id)
        .bind(v.account_id)
        .fetch_optional(&app.db)
        .await?;
    let Some(at) = row else { return Err(Error::NotFound) };
    if OffsetDateTime::now_utc() < at + policy().spark_cooldown {
        return Err(Error::Conflict("cooldown"));
    }
    sqlx::query("UPDATE spark_allocations SET released_at = now() WHERE id = $1 AND released_at IS NULL").bind(id).execute(&app.db).await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(days: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + Duration::days(days)
    }

    #[test]
    fn levels_follow_thresholds() {
        let l = [2, 7, 14, 30];
        assert_eq!([0, 1, 6, 7, 29, 30, 100].map(|n| spark_level(&l, n)), [0, 0, 1, 2, 3, 4, 4]);
        assert_eq!([0, 1, 2, 11, 12, 59, 60].map(plus_level), [0, 1, 1, 3, 4, 6, 7]);
    }

    #[test]
    fn membership_runs_survive_short_gaps_only() {
        let g = Duration::days(3);
        // Two monthly periods with a 2-day gap: one run of ~2 months.
        let p = vec![(at(0), at(30)), (at(32), at(62))];
        assert_eq!(continuous_months(p, at(61), g), 2);
        // A 10-day gap restarts the run.
        let p = vec![(at(0), at(30)), (at(40), at(70))];
        assert_eq!(continuous_months(p, at(69), g), 0);
        // Expired beyond grace: no run.
        assert_eq!(continuous_months(vec![(at(0), at(30))], at(40), g), 0);
        // Within grace after expiry still counts.
        assert_eq!(continuous_months(vec![(at(0), at(60))], at(62), g), 2);
    }

    #[test]
    fn operators_override_limits_partially() {
        let patched = merge(Limits::free(), Some(&json!({"max_upload_bytes": 1, "unknown": true})));
        assert_eq!(patched.max_upload_bytes, 1);
        assert_eq!(patched.storage_quota_bytes, Limits::free().storage_quota_bytes);
        assert_eq!(Limits::free().max_stream_quality, "1080p60");
        assert_eq!(Limits::plus().sparks, 2);
        assert_eq!(cap_quality("source", "1080p60"), "1080p60");
        assert_eq!(cap_quality("720p30", "source"), "720p30");
    }
}
