//! Sign-in to the Matrix server with the Raye account: a signed-in member
//! gets a JWT the homeserver accepts (`org.matrix.login.jwt`, EdDSA).
//! Audience `raye-matrix`, issuer `raye-community`, two minutes of life.

use axum::extract::State;
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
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

/// The account's Matrix name: the one it already has, or a free one now.
async fn localpart_of(app: &Shared, account: Uuid, name: &str) -> Result<String> {
    if let Some(l) = sqlx::query_scalar::<_, String>("SELECT localpart FROM matrix_users WHERE account_id = $1")
        .bind(account)
        .fetch_optional(&app.db)
        .await?
    {
        return Ok(l);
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
            return Ok(candidate);
        }
        // Another request for the same account may have won the race.
        if let Some(l) = sqlx::query_scalar::<_, String>("SELECT localpart FROM matrix_users WHERE account_id = $1")
            .bind(account)
            .fetch_optional(&app.db)
            .await?
        {
            return Ok(l);
        }
    }
    Err(Error::Conflict("matrix_name_taken"))
}

/// `POST /api/matrix/token`: `{"token", "localpart", "display_name"}`.
pub async fn token(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    let Some(key) = app.config.matrix_key.as_ref() else {
        return Err(Error::NotFound);
    };
    // The cap goes before the database work and the signing: a signed-in
    // member always succeeds here, so what is counted is the call itself.
    if !app.limits.allow(&format!("matrix:{}", v.account_id), ratelimit::MATRIX_TOKEN) {
        return Err(Error::TooFast);
    }
    let localpart = localpart_of(&app, v.account_id, &v.name).await?;
    let token = jwt(key, &localpart, OffsetDateTime::now_utc().unix_timestamp());
    Ok(Json(json!({"token": token, "localpart": localpart, "display_name": v.name})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier};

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
