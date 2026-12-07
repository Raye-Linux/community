//! Sign-in to the Matrix server with the Raye account: a signed-in member
//! gets a JWT the homeserver accepts (`org.matrix.login.jwt`, EdDSA).
//! Audience `raye-matrix`, issuer `raye-community`, two minutes of life.

use axum::extract::State;
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde::Serialize;
use serde_json::{json, Value};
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
