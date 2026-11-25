//! The ticket the account server hands over (see account/server/src/community.rs
//! for the other half): "rc1." + b64url(payload) + "." + b64url(ed25519 signature
//! over "raye-community-ticket-v1." + b64url(payload)).

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use uuid::Uuid;

pub const AUDIENCE: &str = "raye-community";
pub const SIGNED_PREFIX: &str = "raye-community-ticket-v1.";
/// Clocks of the two servers may differ a little.
const SKEW_SECS: i64 = 30;
/// Longer than the issuer's two minutes is refused, whatever it says.
const MAX_LIFE_SECS: i64 = 300;

#[derive(Debug, Deserialize)]
pub struct Ticket {
    pub aud: String,
    pub sub: Uuid,
    pub name: String,
    pub state: String,
    pub iat: i64,
    pub exp: i64,
    pub nonce: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Malformed,
    Signature,
    Audience,
    Expired,
}

pub fn verify(key: &VerifyingKey, raw: &str, now: i64) -> Result<Ticket, Refusal> {
    if raw.len() > 4096 {
        return Err(Refusal::Malformed);
    }
    let mut parts = raw.split('.');
    let (Some("rc1"), Some(body), Some(sig), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(Refusal::Malformed);
    };
    let sig = URL_SAFE_NO_PAD.decode(sig).map_err(|_| Refusal::Malformed)?;
    let sig = Signature::from_slice(&sig).map_err(|_| Refusal::Malformed)?;
    key.verify_strict(format!("{SIGNED_PREFIX}{body}").as_bytes(), &sig).map_err(|_| Refusal::Signature)?;
    // Only a signed payload is ever parsed.
    let bytes = URL_SAFE_NO_PAD.decode(body).map_err(|_| Refusal::Malformed)?;
    let t: Ticket = serde_json::from_slice(&bytes).map_err(|_| Refusal::Malformed)?;
    if t.aud != AUDIENCE {
        return Err(Refusal::Audience);
    }
    if t.iat > now + SKEW_SECS || t.exp < now - SKEW_SECS || t.exp - t.iat > MAX_LIFE_SECS || t.nonce.len() < 16 {
        return Err(Refusal::Expired);
    }
    Ok(t)
}

