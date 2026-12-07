//! Sign-in to the Matrix server with the Raye account: a signed-in member
//! gets a JWT the homeserver accepts (`org.matrix.login.jwt`, EdDSA).
//! Audience `raye-matrix`, issuer `raye-community`, two minutes of life.

use axum::extract::State;
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::auth::Member;
use crate::ratelimit;
use crate::error::{Error, Result};
use crate::Shared;

pub const AUDIENCE: &str = "raye-matrix";
pub const ISSUER: &str = "raye-community";
const LIFE_SECS: i64 = 120;
const MAX_LEN: usize = 32;
const PREFIX: &str = "raye-";

// Every new member is offered these rooms. Include only public rooms.
const WELCOME_ROOMS: &[&str] = &[
    "raye-linux",
    "rules",
    "welcome",
    "announcements",
    "release-notes",
    "videos",
    "roadmap",
    "general",
    "general-fr",
    "media",
    "show-your-desktop",
    "off-topic",
    "join-the-team",
    "help",
    "faq",
    "support",
    "bugs",
    "ideas",
    "game-optimization-requests",
    "gaming",
    "windows-apps",
    "development",
    "public-beta",
];

// Public sub-spaces (categories) matching the Discord server layout.
const WELCOME_SUBSPACES: &[&str] = &[
    "welcome-hub",
    "news",
    "community",
    "help-hub",
    "feedback",
    "gaming-apps",
    "development-hub",
    "beta-program",
];

#[derive(Serialize)]
pub struct TokenGrant {
    // Keep the existing response's serialized field order.
    display_name: String,
    localpart: String,
    token: String,
    rooms: &'static [&'static str],
    first_sign_in: bool,
    subspaces: &'static [&'static str],
    role: String,
    badges: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar_etag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar_token: Option<String>,
}

/// The name's letters and digits in lowercase, `.`/`_`/`-` kept, the rest
/// dropped; a name with nothing left gets one from the account id.
pub fn base_localpart(name: &str, account: Uuid) -> String {
    let mut s: String = name
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
        .take(MAX_LEN)
        .collect();
    s = s.trim_matches(|c| matches!(c, '.' | '_' | '-')).to_string();
    if s.len() < 2 {
        s = format!("u{}", &account.simple().to_string()[..8]);
    }
    format!("{PREFIX}{s}")
}

pub fn jwt(key: &SigningKey, localpart: &str, now: i64) -> String {
    let b = |v: &Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let head = b(&json!({"alg": "EdDSA", "typ": "JWT"}));
    let body = b(&json!({"iss": ISSUER, "aud": AUDIENCE, "sub": localpart, "iat": now, "exp": now + LIFE_SECS}));
    let signed = format!("{head}.{body}");
    let sig = URL_SAFE_NO_PAD.encode(key.sign(signed.as_bytes()).to_bytes());
    format!("{signed}.{sig}")
}

/// The account's Matrix name and whether this call created its mapping.
async fn localpart_of(app: &Shared, account: Uuid, name: &str) -> Result<(String, bool)> {
    if let Some(l) = sqlx::query_scalar::<_, String>("SELECT localpart FROM matrix_users WHERE account_id = $1")
        .bind(account)
        .fetch_optional(&app.db)
        .await?
    {
        return Ok((l, false));
    }
    let base = base_localpart(name, account);
    for n in 0..20u32 {
        let candidate = if n == 0 { base.clone() } else { format!("{base}{}", n + 1) };
        let done = sqlx::query("INSERT INTO matrix_users (account_id, localpart) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(account)
            .bind(&candidate)
            .execute(&app.db)
            .await?
            .rows_affected();
        if done == 1 {
            return Ok((candidate, true));
        }
        // Another request for the same account may have won the race.
        if let Some(l) = sqlx::query_scalar::<_, String>("SELECT localpart FROM matrix_users WHERE account_id = $1")
            .bind(account)
            .fetch_optional(&app.db)
            .await?
        {
            return Ok((l, false));
        }
    }
    Err(Error::Conflict("matrix_name_taken"))
}

/// Issue a Matrix JWT and tell the sign-in page whether to join the welcome rooms.
pub async fn token(State(app): State<Shared>, Member(v): Member) -> Result<Json<TokenGrant>> {
    let Some(key) = app.config.matrix_key.as_ref() else {
        return Err(Error::NotFound);
    };
    // The cap goes before the database work and the signing: a signed-in
    // member always succeeds here, so what is counted is the call itself.
    if !app.limits.allow(&format!("matrix:{}", v.account_id), ratelimit::MATRIX_TOKEN) {
        return Err(Error::TooFast);
    }
    let (localpart, first_sign_in) = localpart_of(&app, v.account_id, &v.name).await?;
    let token = jwt(key, &localpart, OffsetDateTime::now_utc().unix_timestamp());
    let avatar_url = v.avatar_token.as_ref().map(|_| format!("{}/v1/community/avatar", app.config.account_url));
    Ok(Json(TokenGrant {
        display_name: v.name,
        localpart,
        token,
        rooms: WELCOME_ROOMS,
        first_sign_in,
        subspaces: WELCOME_SUBSPACES,
        role: v.role.as_str().to_owned(),
        badges: v.badges,
        avatar_etag: v.avatar_etag,
        avatar_url,
        avatar_token: v.avatar_token,
    }))
}

#[derive(Deserialize)]
pub struct SyncProfileRequest {
    matrix_token: String,
    #[serde(default)]
    previous_avatar_etag: Option<String>,
}

#[derive(Serialize)]
pub struct SyncProfileResponse {
    ok: bool,
    display_name: String,
    avatar_synced: bool,
    role: String,
    badges: Vec<String>,
    roles_sync_triggered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar_etag: Option<String>,
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

async fn curl_request(
    method: &str,
    url: &str,
    bearer: Option<&str>,
    content_type: Option<&str>,
    body: Option<&[u8]>,
) -> std::result::Result<Vec<u8>, String> {
    let method = method.to_owned();
    let url = url.to_owned();
    let bearer = bearer.map(str::to_owned);
    let content_type = content_type.map(str::to_owned);
    let body = body.map(|b| b.to_vec());
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new("curl");
        cmd.args(["-fsS", "--max-time", "15", "--max-filesize", "2097152", "-X", &method]);
        if let Some(tok) = bearer {
            cmd.args(["-H", &format!("Authorization: Bearer {tok}")]);
        }
        if let Some(ct) = content_type {
            cmd.args(["-H", &format!("Content-Type: {ct}")]);
        }
        if body.is_some() {
            cmd.args(["--data-binary", "@-"]);
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd.arg(&url);
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("spawn curl: {e}"))?;
        if let Some(bytes) = body {
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(&bytes).map_err(|e| format!("write curl stdin: {e}"))?;
            }
        }
        let out = child.wait_with_output().map_err(|e| format!("wait curl: {e}"))?;
        if !out.status.success() {
            return Err(format!("curl {method} failed ({})", out.status));
        }
        Ok(out.stdout)
    })
    .await
    .map_err(|e| format!("join curl: {e}"))?
}

/// Server-side profile sync: pushes the signed-in member's verified Raye Account
/// display name and avatar directly to the loopback homeserver so external clients
/// can be locked out of editing profiles directly.
pub async fn sync_profile(
    State(app): State<Shared>,
    Member(v): Member,
    Json(req): Json<SyncProfileRequest>,
) -> Result<Json<SyncProfileResponse>> {
    if app.config.matrix_key.is_none() {
        return Err(Error::NotFound);
    }
    let token = req.matrix_token.trim();
    if token.is_empty() || token.len() > 2048 || token.contains(['\r', '\n']) {
        return Err(Error::Bad("invalid_matrix_token"));
    }
    if !app.limits.allow(&format!("matrix-profile:{}", v.account_id), ratelimit::MATRIX_TOKEN) {
        return Err(Error::TooFast);
    }
    let (localpart, _) = localpart_of(&app, v.account_id, &v.name).await?;
    let expected_uid = format!("@{localpart}:{}", app.config.matrix_domain);
    let hs = &app.config.matrix_homeserver;

    let whoami_raw = curl_request("GET", &format!("{hs}/_matrix/client/v3/account/whoami"), Some(token), None, None)
        .await
        .map_err(|_| Error::SignedOut)?;
    let whoami: Value = serde_json::from_slice(&whoami_raw).map_err(|_| Error::SignedOut)?;
    if whoami.get("user_id").and_then(Value::as_str) != Some(expected_uid.as_str()) {
        return Err(Error::Forbidden);
    }

    let profile_base = format!("{hs}/_matrix/client/v3/profile/{}", percent_encode(&expected_uid));
    let dn_body = serde_json::to_vec(&json!({ "displayname": v.name })).map_err(|_| Error::Bad("encode"))?;
    let _ = curl_request("PUT", &format!("{profile_base}/displayname"), Some(token), Some("application/json"), Some(&dn_body)).await;

    let mut avatar_synced = false;
    match (v.avatar_etag.as_deref(), v.avatar_token.as_deref()) {
        (Some(etag), Some(av_tok)) if req.previous_avatar_etag.as_deref() != Some(etag) => {
            let av_url = format!("{}/v1/community/avatar", app.config.account_url);
            if let Ok(png) = curl_request("GET", &av_url, Some(av_tok), None, None).await {
                if !png.is_empty() {
                    let up_url = format!("{hs}/_matrix/media/v3/upload?filename=avatar.png");
                    if let Ok(up_raw) = curl_request("POST", &up_url, Some(token), Some("image/png"), Some(&png)).await {
                        if let Some(mxc) = serde_json::from_slice::<Value>(&up_raw)
                            .ok()
                            .and_then(|val| val.get("content_uri").and_then(Value::as_str).map(str::to_owned))
                        {
                            if let Ok(av_body) = serde_json::to_vec(&json!({ "avatar_url": mxc })) {
                                if curl_request("PUT", &format!("{profile_base}/avatar_url"), Some(token), Some("application/json"), Some(&av_body)).await.is_ok() {
                                    avatar_synced = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        (None, _) if req.previous_avatar_etag.is_some() => {
            if let Ok(av_body) = serde_json::to_vec(&json!({ "avatar_url": "" })) {
                if curl_request("PUT", &format!("{profile_base}/avatar_url"), Some(token), Some("application/json"), Some(&av_body)).await.is_ok() {
                    avatar_synced = true;
                }
            }
        }
        _ => {}
    }

    let roles_sync_triggered = if let (Some(admin_tok), Some(script)) = (
        app.config.matrix_admin_token.clone(),
        app.config.matrix_rooms_script.clone(),
    ) {
        let hs_bg = app.config.matrix_homeserver.clone();
        let dom_bg = app.config.matrix_domain.clone();
        let db_bg = app.config.database_url.clone();
        let lp_bg = localpart.clone();
        tokio::task::spawn_blocking(move || {
            let mut cmd = Command::new("python3");
            cmd.args(["-E", "-s", "-B", &script, "sync", "--homeserver", &hs_bg, "--domain", &dom_bg, "--user", &lp_bg])
                .env("RAYE_MATRIX_ADMIN_TOKEN", admin_tok);
            if !db_bg.is_empty() {
                cmd.env("RAYE_MATRIX_DATABASE_URL", db_bg);
            }
            let _ = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        });
        true
    } else {
        false
    };

    Ok(Json(SyncProfileResponse {
        ok: true,
        display_name: v.name,
        avatar_synced,
        role: v.role.as_str().to_owned(),
        badges: v.badges,
        roles_sync_triggered,
        avatar_etag: v.avatar_etag,
    }))
}

#[derive(Serialize)]
pub struct CommunityStats {
    ok: bool,
    name: &'static str,
    members: i64,
    matrix_members: i64,
    url: String,
}

/// Public community counters for rayelinux.com (replaces Discord invite stats).
pub async fn stats(State(app): State<Shared>) -> Result<Json<CommunityStats>> {
    let (members,): (i64,) = sqlx::query_as("SELECT count(*) FROM members").fetch_one(&app.db).await?;
    let (matrix_members,): (i64,) = sqlx::query_as("SELECT count(*) FROM matrix_users").fetch_one(&app.db).await?;
    Ok(Json(CommunityStats {
        ok: true,
        name: "Raye Linux",
        members: members.max(matrix_members),
        matrix_members,
        url: app.config.base_url.clone(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier};

    #[test]
    fn welcome_rooms_match_provisioning() {
        let script = include_str!("../tools/matrix-rooms.py");
        let tuple = script.lines()
            .find_map(|line| line.strip_prefix("ROOMS = ("))
            .and_then(|line| line.trim().strip_suffix(')'))
            .expect("expected a ROOMS tuple in matrix-rooms.py");
        let space = script.lines()
            .find_map(|line| line.trim().strip_prefix("space = matrix.ensure(\""))
            .and_then(|line| line.split_once('"'))
            .map(|(alias, _)| alias)
            .expect("expected a provisioned space alias in matrix-rooms.py");
        let mut provisioned = vec![space];
        for entry in tuple.trim_end_matches(',').split(',') {
            let alias = entry.trim().strip_prefix('"').and_then(|entry| entry.strip_suffix('"'))
                .expect("expected a quoted room alias in ROOMS");
            provisioned.push(alias);
        }
        assert_eq!(WELCOME_ROOMS, provisioned.as_slice());
    }

    #[test]
    fn a_name_becomes_a_matrix_localpart() {
        let id = Uuid::nil();
        assert_eq!(base_localpart("Techoraye", id), "raye-techoraye");
        assert_eq!(base_localpart("  Élise B. ", id), "raye-liseb");
        assert_eq!(base_localpart("!!", id), "raye-u00000000");
        assert_eq!(base_localpart(&"a".repeat(80), id).len(), MAX_LEN + PREFIX.len());
    }

    #[test]
    fn the_token_verifies_and_says_who_and_for_whom() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let t = jwt(&key, "techoraye", 1000);
        let parts: Vec<&str> = t.split('.').collect();
        assert_eq!(parts.len(), 3);
        let sig = Signature::from_slice(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap()).unwrap();
        key.verifying_key().verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig).unwrap();
        let body: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(body["aud"], AUDIENCE);
        assert_eq!(body["iss"], ISSUER);
        assert_eq!(body["sub"], "techoraye");
        assert_eq!(body["exp"], 1000 + LIFE_SECS);
    }
}
