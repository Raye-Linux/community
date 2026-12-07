use std::net::SocketAddr;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{SigningKey, VerifyingKey};
use uuid::Uuid;

pub fn default_stun_urls() -> Vec<String> {
    vec![
        "stun:stun.l.google.com:19302".into(),
        "stun:stun1.l.google.com:19302".into(),
        "stun:stun.cloudflare.com:3478".into(),
    ]
}

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub listen: SocketAddr,
    /// Where people reach this server, without a trailing slash. Also the
    /// only Origin a browser may send (WebSocket and every write).
    pub base_url: String,
    /// The account website, without a trailing slash.
    pub account_url: String,
    /// The public half of the key the account server signs tickets with.
    pub ticket_key: VerifyingKey,
    pub matrix_key: Option<SigningKey>,
    /// Internal Matrix homeserver URL (loopback) for server-side Raye Account profile sync.
    pub matrix_homeserver: String,
    /// Matrix server_name domain for user ID verification.
    pub matrix_domain: String,
    /// Optional Matrix admin token for instant server-side role & private room sync on login.
    pub matrix_admin_token: Option<String>,
    /// Path to tools/matrix-rooms.py for instant single-user role sync.
    pub matrix_rooms_script: Option<String>,
    /// Behind nginx, the client address is X-Real-IP. Off by default:
    /// trusting the header without a proxy lets anyone pick an address.
    pub trust_proxy: bool,
    /// Immutable platform owner account identifier. No username/localpart is used for ownership.
    pub platform_owner_id: Option<Uuid>,
    /// Accounts made staff at sign-in, only when the ticket carries no role
    /// (an account server older than roles). The account's role wins.
    pub staff: Vec<Uuid>,
    /// STUN server URLs advertised to WebRTC peers.
    pub stun_urls: Vec<String>,
    /// TURN server URLs (coturn REST auth) for restrictive NAT/firewall fallback.
    pub turn_urls: Vec<String>,
    /// Shared HMAC secret with coturn (`static-auth-secret`) for short-lived TURN credentials.
    pub turn_secret: Option<String>,
    /// Short-lived TURN credential TTL in seconds.
    pub turn_ttl_secs: u64,
}

/// Plain http only on the loopback.
pub fn url_ok(url: &str) -> bool {
    (url.starts_with("https://") && url.len() > 8)
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:")
}

pub fn parse_public_key(s: &str) -> Result<VerifyingKey, String> {
    let bytes = URL_SAFE_NO_PAD.decode(s.trim()).map_err(|_| "not base64url".to_string())?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| "want 32 bytes".to_string())?;
    VerifyingKey::from_bytes(&arr).map_err(|e| e.to_string())
}

impl Config {
    pub fn https(&self) -> bool {
        self.base_url.starts_with("https://")
    }

    pub fn from_env() -> Result<Config, String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let need = |k: &str| var(k).ok_or(format!("{k} is not set"));
        let url = |k: &str| -> Result<String, String> {
            let u = need(k)?.trim_end_matches('/').to_owned();
            if url_ok(&u) {
                Ok(u)
            } else {
                Err(format!("{k}: {u} is not https (or loopback)"))
            }
        };
        let platform_owner_id = var("RAYE_PLATFORM_OWNER_ID")
            .map(|s| s.parse::<Uuid>().map_err(|e| format!("RAYE_PLATFORM_OWNER_ID: {e}")))
            .transpose()?;
        let staff = match var("RAYE_COMMUNITY_STAFF") {
            None => vec![],
            Some(s) => s
                .split(',')
                .map(|p| p.trim().parse::<Uuid>().map_err(|e| format!("RAYE_COMMUNITY_STAFF: {e}")))
                .collect::<Result<_, _>>()?,
        };
        let matrix_key = var("RAYE_COMMUNITY_MATRIX_SEED")
            .map(|seed| {
                let bytes = URL_SAFE_NO_PAD.decode(seed.trim())
                    .map_err(|_| "RAYE_COMMUNITY_MATRIX_SEED: invalid base64url")?;
                let bytes = bytes.try_into()
                    .map_err(|_| "RAYE_COMMUNITY_MATRIX_SEED: expected 32 bytes")?;
                Ok::<_, &str>(SigningKey::from_bytes(&bytes))
            })
            .transpose()?;
        let stun_urls = match var("RAYE_COMMUNITY_STUN_URLS") {
            Some(raw) => raw.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
            None => default_stun_urls(),
        };
        let turn_urls = match var("RAYE_COMMUNITY_TURN_URLS") {
            Some(raw) => raw.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
            None => vec![],
        };
        let turn_ttl_secs = match var("RAYE_COMMUNITY_TURN_TTL_SECS") {
            Some(raw) => raw.parse::<u64>().map_err(|e| format!("RAYE_COMMUNITY_TURN_TTL_SECS: {e}"))?.clamp(60, 86400),
            None => 3600,
        };
        Ok(Config {
            database_url: need("RAYE_COMMUNITY_DATABASE_URL")?,
            listen: var("RAYE_COMMUNITY_LISTEN")
                .unwrap_or_else(|| "127.0.0.1:8790".into())
                .parse()
                .map_err(|e| format!("RAYE_COMMUNITY_LISTEN: {e}"))?,
            base_url: url("RAYE_COMMUNITY_BASE_URL")?,
            account_url: url("RAYE_COMMUNITY_ACCOUNT_URL")?,
            ticket_key: parse_public_key(&need("RAYE_COMMUNITY_TICKET_PUBKEY")?)
                .map_err(|e| format!("RAYE_COMMUNITY_TICKET_PUBKEY: {e}"))?,
            trust_proxy: matches!(var("RAYE_COMMUNITY_TRUST_PROXY").as_deref(), Some("1" | "true" | "yes")),
            platform_owner_id,
            staff,
            matrix_key,
            matrix_homeserver: var("RAYE_COMMUNITY_MATRIX_HOMESERVER")
                .unwrap_or_else(|| "http://127.0.0.1:8008".into())
                .trim_end_matches('/')
                .to_owned(),
            matrix_domain: var("RAYE_COMMUNITY_MATRIX_DOMAIN")
                .unwrap_or_else(|| "rayelinux.com".into()),
            matrix_admin_token: var("RAYE_MATRIX_ADMIN_TOKEN"),
            matrix_rooms_script: var("RAYE_MATRIX_ROOMS_SCRIPT"),
            stun_urls,
            turn_urls,
            turn_secret: var("RAYE_COMMUNITY_TURN_SECRET"),
            turn_ttl_secs,
        })
    }
}
