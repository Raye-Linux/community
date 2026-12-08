//! Who is asking. Signing in is done by the Raye account: this server only
//! turns a ticket from it into a session cookie of its own.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::hub::Personal;
use crate::{ratelimit, text, ticket, Shared};

const SESSION_DAYS: i64 = 30;
const STATE_SECS: i64 = 600;
pub const CSRF_HEADER: &str = "x-raye-csrf";

pub fn random_token() -> String {
    use base64::Engine;
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

pub fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

/// Banned until this moment; None for a permanent ban.
pub fn ban_end(t: OffsetDateTime) -> Option<String> {
    (t.year() < 9000).then(|| rfc3339(t))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Member,
    Moderator,
    Staff,
    Admin,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "member" => Some(Role::Member),
            "moderator" => Some(Role::Moderator),
            "staff" => Some(Role::Staff),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Member => "member",
            Role::Moderator => "moderator",
            Role::Staff => "staff",
            Role::Admin => "admin",
        }
    }
}

fn cookie_name(app: &Shared, base: &'static str) -> String {
    if app.config.https() {
        format!("__Host-{base}")
    } else {
        base.to_owned()
    }
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|v| {
        v.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v)
    })
}

fn set_cookie(app: &Shared, res: &mut Response, name: &str, value: &str, max_age: i64, same_site: &str) {
    let secure = if app.config.https() { "; Secure" } else { "" };
    let v = format!("{name}={value}; Path=/; HttpOnly; SameSite={same_site}; Max-Age={max_age}{secure}");
    res.headers_mut().append(header::SET_COOKIE, HeaderValue::from_str(&v).unwrap());
}

/// The client address, for the per-address limits.
pub struct ClientIp(pub IpAddr);

impl FromRequestParts<Shared> for ClientIp {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self> {
        if app.config.trust_proxy {
            if let Some(ip) = parts.headers.get("x-real-ip").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()) {
                return Ok(ClientIp(ip));
            }
        }
        let ConnectInfo(addr) = ConnectInfo::<SocketAddr>::from_request_parts(parts, app)
            .await
            .map_err(|_| Error::Internal("no peer address".into()))?;
        Ok(ClientIp(addr.ip()))
    }
}

/// Anyone signed in, banned or not (a banned person still sees why).
#[derive(Clone, Debug)]
pub struct Viewer {
    pub account_id: Uuid,
    pub name: String,
    pub role: Role,
    pub badges: Vec<String>,
    pub csrf: String,
    pub avatar_etag: Option<String>,
    pub avatar_token: Option<String>,
    pub muted_until: Option<OffsetDateTime>,
    pub mute_reason: Option<String>,
    pub banned_until: Option<OffsetDateTime>,
    pub ban_reason: Option<String>,
    pub platform_sanction_kind: Option<String>,
    pub platform_sanction_until: Option<OffsetDateTime>,
    pub platform_sanction_reason: Option<String>,
    token_hash: Vec<u8>,
}

impl Viewer {
    pub fn banned(&self) -> Option<Error> {
        let until = self.banned_until?;
        (until > OffsetDateTime::now_utc())
            .then(|| Error::Banned { until: ban_end(until), reason: self.ban_reason.clone().unwrap_or_default() })
    }
    pub fn muted(&self) -> Option<Error> {
        let until = self.muted_until?;
        (until > OffsetDateTime::now_utc()).then(|| Error::Muted { until: rfc3339(until) })
    }
    pub fn platform_restricted(&self) -> Option<Error> {
        match self.platform_sanction_kind.as_deref() {
            Some("permanent_ban") => Some(Error::Banned { until: None, reason: self.platform_sanction_reason.clone().unwrap_or_default() }),
            Some("suspension") => Some(Error::PlatformSuspended { until: self.platform_sanction_until.map(rfc3339), reason: self.platform_sanction_reason.clone().unwrap_or_default() }),
            _ => None,
        }
    }
}

impl FromRequestParts<Shared> for Viewer {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self> {
        let Some(token) = cookie(&parts.headers, &cookie_name(app, "raye_community")) else { return Err(Error::SignedOut) };
        if token.len() != 43 {
            return Err(Error::SignedOut);
        }
        let h = hash(token);
        type Row = (
            Uuid,
            String,
            String,
            String,
            Option<OffsetDateTime>,
            Option<String>,
            Option<OffsetDateTime>,
            Option<String>,
            Option<String>,
            Option<OffsetDateTime>,
            Option<String>,
            Vec<String>,
            Option<String>,
            Option<String>,
        );
        let row: Option<Row> = sqlx::query_as(
            "SELECT m.account_id, m.name, m.role, s.csrf, m.muted_until, m.mute_reason, m.banned_until, m.ban_reason,
                    ps.kind, ps.expires_at, ps.reason, m.badges, m.avatar_etag,
                    CASE WHEN s.avatar_token_expires_at > now() THEN s.avatar_token ELSE NULL END
             FROM sessions s JOIN members m ON m.account_id = s.account_id
             LEFT JOIN LATERAL (
               SELECT kind, expires_at, reason FROM platform_sanctions
               WHERE account_id = m.account_id AND revoked_at IS NULL AND starts_at <= now()
                 AND (expires_at IS NULL OR expires_at > now())
               ORDER BY CASE kind WHEN 'permanent_ban' THEN 0 WHEN 'suspension' THEN 1 ELSE 2 END, created_at DESC
               LIMIT 1
             ) ps ON true
             WHERE s.token_hash = $1 AND s.expires_at > now()",
        )
        .bind(&h)
        .fetch_optional(&app.db)
        .await?;
        let Some((account_id, name, role, csrf, muted_until, mute_reason, banned_until, ban_reason, platform_sanction_kind, platform_sanction_until, platform_sanction_reason, badges, avatar_etag, avatar_token)) = row else {
            return Err(Error::SignedOut);
        };
        // Every write proves it comes from our own pages: a cookie alone is
        // what another site could make a browser send.
        if !matches!(parts.method, Method::GET | Method::HEAD) {
            let presented = parts.headers.get(CSRF_HEADER).map(|v| v.as_bytes()).unwrap_or_default();
            if !ct_eq(presented, csrf.as_bytes()) {
                return Err(Error::Csrf);
            }
        }
        Ok(Viewer {
            account_id,
            name,
            role: Role::parse(&role).unwrap_or(Role::Member),
            badges,
            csrf,
            avatar_etag,
            avatar_token,
            muted_until,
            mute_reason,
            banned_until,
            ban_reason,
            platform_sanction_kind,
            platform_sanction_until,
            platform_sanction_reason,
            token_hash: h,
        })
    }
}

/// Signed in and not banned: what every action needs.
#[derive(Clone, Debug)]
pub struct Member(pub Viewer);

impl FromRequestParts<Shared> for Member {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self> {
        let v = Viewer::from_request_parts(parts, app).await?;
        if let Some(e) = v.banned().or_else(|| v.platform_restricted()) {
            return Err(e);
        }
        Ok(Member(v))
    }
}

#[derive(Deserialize)]
pub struct StartQuery {
    silent: Option<String>,
    screen: Option<String>,
}

/// `GET /auth/start`: a state only this browser holds, then the account site.
/// When `?silent=1` is passed, asks the account site for `prompt=none` so an
/// already-signed-in browser session connects automatically without showing a login form.
pub async fn start(State(app): State<Shared>, Query(q): Query<StartQuery>) -> Response {
    let state = random_token();
    let silent = matches!(q.silent.as_deref(), Some("1" | "true"));
    let signup = !silent && q.screen.as_deref() == Some("signup");
    let to = if silent {
        format!("{}/account/community/ticket?state={state}&prompt=none", app.config.account_url)
    } else if signup {
        format!("{}/account/community/ticket?state={state}&screen=signup", app.config.account_url)
    } else {
        format!("{}/account/community/ticket?state={state}", app.config.account_url)
    };
    let mut res = Redirect::to(&to).into_response();
    // Lax: it has to come back with the top-level navigation from the account site.
    set_cookie(&app, &mut res, &cookie_name(&app, "raye_community_state"), &state, STATE_SECS, "Lax");
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// `POST /api/auth/state`: issues a fresh sign-in state cookie and returns it as
/// JSON so the Raye Linux desktop window can ask the local Raye Account daemon
/// for a signed ticket without opening the browser login page.
pub async fn issue_state(State(app): State<Shared>, ClientIp(ip): ClientIp) -> Result<Response> {
    if !app.limits.allow(&format!("signin:{ip}"), ratelimit::SIGN_IN) {
        return Err(Error::TooFast);
    }
    let state = random_token();
    let mut res = (StatusCode::OK, Json(json!({"state": state}))).into_response();
    set_cookie(&app, &mut res, &cookie_name(&app, "raye_community_state"), &state, STATE_SECS, "Lax");
    Ok(res)
}

#[derive(Deserialize)]
pub struct TicketBody {
    ticket: String,
}

/// `POST /api/auth/ticket`: the page of /auth/callback posts the ticket it
/// found in its address.
pub async fn exchange(
    State(app): State<Shared>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(b): Json<TicketBody>,
) -> Result<Response> {
    if !app.limits.allow(&format!("signin:{ip}"), ratelimit::SIGN_IN) {
        return Err(Error::TooFast);
    }
    let now = OffsetDateTime::now_utc();
    let t = ticket::verify(&app.config.ticket_key, &b.ticket, now.unix_timestamp()).map_err(|r| {
        tracing::info!(?r, %ip, "ticket refused");
        Error::Bad("bad_ticket")
    })?;
    // The state cookie this browser got from /auth/start: without it, a
    // ticket of someone else's account could be slipped into this browser.
    let state_cookie = cookie(&headers, &cookie_name(&app, "raye_community_state")).unwrap_or_default();
    if state_cookie.is_empty() || !ct_eq(state_cookie.as_bytes(), t.state.as_bytes()) {
        return Err(Error::Bad("bad_state"));
    }
    sqlx::query("DELETE FROM used_tickets WHERE expires_at < now()").execute(&app.db).await?;
    let fresh = sqlx::query("INSERT INTO used_tickets (nonce, expires_at) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(&t.nonce)
        .bind(now + Duration::seconds(600))
        .execute(&app.db)
        .await?
        .rows_affected();
    if fresh == 0 {
        return Err(Error::Bad("bad_ticket"));
    }
    let name = text::name(&t.name);
    let badges = ticket::clean_badges(&t.badges);
    // The role is the Raye account's: written at every sign-in, so a change
    // made on the account site takes effect at the next one. Only a ticket
    // from an account server without roles falls back on RAYE_COMMUNITY_STAFF;
    // a role this server does not know counts as member.
    let from_account = t.role.as_deref().map(|r| Role::parse(r).unwrap_or(Role::Member).as_str());
    let staff = app.config.staff.contains(&t.sub);
    let avatar_etag = t.avatar_etag.as_deref().filter(|s| !s.is_empty() && s.len() <= 64);
    let avatar_token = t.avatar_token.as_deref().filter(|s| s.starts_with("av1.") && s.len() <= 2048);
    let avatar_token_exp = avatar_token.map(|_| now + Duration::seconds(300));
    sqlx::query(
        "INSERT INTO members (account_id, name, role, badges, avatar_etag)
              VALUES ($1, $2, coalesce($4, CASE WHEN $3 THEN 'staff' ELSE 'member' END), $5, $6)
         ON CONFLICT (account_id) DO UPDATE SET name = EXCLUDED.name, last_seen_at = now(), badges = EXCLUDED.badges,
             avatar_etag = EXCLUDED.avatar_etag,
             role = coalesce($4, CASE WHEN $3 THEN 'staff' ELSE members.role END)",
    )
    .bind(t.sub)
    .bind(&name)
    .bind(staff)
    .bind(from_account)
    .bind(&badges)
    .bind(avatar_etag)
    .execute(&app.db)
    .await?;
    crate::entitlements::award_launch_badges(&app, t.sub).await?;
    let token = random_token();
    sqlx::query("DELETE FROM sessions WHERE expires_at < now()").execute(&app.db).await?;
    sqlx::query(
        "INSERT INTO sessions (token_hash, account_id, csrf, expires_at, avatar_token, avatar_token_expires_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
        .bind(hash(&token))
        .bind(t.sub)
        .bind(random_token())
        .bind(now + Duration::days(SESSION_DAYS))
        .bind(avatar_token)
        .bind(avatar_token_exp)
        .execute(&app.db)
        .await?;
    let mut res = (StatusCode::OK, Json(json!({"ok": true}))).into_response();
    set_cookie(&app, &mut res, &cookie_name(&app, "raye_community"), &token, SESSION_DAYS * 86400, "Strict");
    set_cookie(&app, &mut res, &cookie_name(&app, "raye_community_state"), "", 0, "Lax");
    Ok(res)
}

/// `POST /api/auth/signout`
pub async fn signout(State(app): State<Shared>, v: Viewer) -> Result<Response> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1").bind(&v.token_hash).execute(&app.db).await?;
    let mut res = Json(json!({"ok": true})).into_response();
    set_cookie(&app, &mut res, &cookie_name(&app, "raye_community"), "", 0, "Strict");
    // Pages of this session still open elsewhere: stop their live feed.
    let still: (i64,) = sqlx::query_as("SELECT count(*) FROM sessions WHERE account_id = $1")
        .bind(v.account_id)
        .fetch_one(&app.db)
        .await?;
    if still.0 == 0 {
        app.hub.to(&v.account_id, Personal::Close(json!({"type": "signed_out"})));
    }
    Ok(res)
}

pub fn me_json(v: &Viewer) -> Value {
    let now = OffsetDateTime::now_utc();
    json!({
        "id": v.account_id,
        "name": v.name,
        "role": v.role.as_str(),
        "badges": v.badges,
        "csrf": v.csrf,
        "muted_until": v.muted_until.filter(|t| *t > now).map(rfc3339),
        "mute_reason": v.muted_until.filter(|t| *t > now).and(v.mute_reason.clone()),
        "banned": v.banned_until.is_some_and(|t| t > now),
        "banned_until": v.banned_until.filter(|t| *t > now).and_then(ban_end),
        "ban_reason": v.banned_until.filter(|t| *t > now).and(v.ban_reason.clone()),
    })
}

/// `GET /api/me`: who the page is talking for, and the CSRF token it must
/// send back on every write.
pub async fn me(State(app): State<Shared>, v: Viewer) -> Json<Value> {
    let mut j = me_json(&v);
    j["account_url"] = json!(app.config.account_url);
    Json(j)
}
