//! Test harness: a throwaway database per test (RAYE_COMMUNITY_TEST_DB is
//! an admin URL of a throwaway server; without it the tests say so and
//! return), the router, and tickets signed with a test key.
#![allow(dead_code)]

use std::collections::HashSet;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use http_body_util::BodyExt;
use raye_community::calls::MembershipOracle;
use raye_community::{router, AppState, Config, Shared, MIGRATOR};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

pub const BASE: &str = "http://127.0.0.1:8790";
pub const ACCOUNT: &str = "http://127.0.0.1:8787";

pub fn key() -> SigningKey {
    SigningKey::from_bytes(&[42u8; 32])
}

pub struct App {
    pub router: Router,
    pub state: Shared,
    pub pool: PgPool,
    admin_url: String,
    name: String,
}

fn with_db(url: &str, name: &str) -> String {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let base = base.rsplit_once('/').map(|(b, _)| b).unwrap_or(base);
    format!("{base}/{name}?{query}")
}

pub async fn app_with(staff: Vec<Uuid>) -> Option<App> {
    build(staff, None, None, None).await
}

/// The same, with a Matrix signing key, so the token route is mounted.
pub async fn app_matrix() -> Option<App> {
    build(vec![], Some(SigningKey::from_bytes(&[9u8; 32])), None, None).await
}

/// Test-only Matrix membership: a fixed table instead of the homeserver.
/// Production never uses it (`AppState::new` asks Matrix and fails closed).
#[derive(Default)]
pub struct FakeMembership(pub Mutex<HashSet<(String, String)>>);

impl MembershipOracle for FakeMembership {
    fn is_joined<'a>(&'a self, _: &'a AppState, room: &'a str, mxid: &'a str) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        let ok = self.0.lock().unwrap().contains(&(room.to_owned(), mxid.to_owned()));
        Box::pin(async move { ok })
    }
}

/// Matrix routes mounted, Matrix membership answered by `joined`.
pub async fn app_calls(joined: Arc<FakeMembership>) -> Option<App> {
    build(vec![], Some(SigningKey::from_bytes(&[9u8; 32])), Some(joined), None).await
}

pub async fn app_platform(owner: Uuid) -> Option<App> {
    build(vec![], None, None, Some(owner)).await
}

async fn build(
    staff: Vec<Uuid>,
    matrix_key: Option<SigningKey>,
    joined: Option<Arc<FakeMembership>>,
    platform_owner_id: Option<Uuid>,
) -> Option<App> {
    let Ok(admin_url) = std::env::var("RAYE_COMMUNITY_TEST_DB") else {
        eprintln!("RAYE_COMMUNITY_TEST_DB is not set, skipping");
        return None;
    };
    let name = format!("c_{}", Uuid::new_v4().simple());
    let mut admin = PgConnection::connect(&admin_url).await.unwrap();
    sqlx::query(&format!("CREATE DATABASE {name}")).execute(&mut admin).await.unwrap();
    let pool = PgPoolOptions::new().max_connections(4).connect(&with_db(&admin_url, &name)).await.unwrap();
    MIGRATOR.run(&pool).await.unwrap();
    let config = Config {
        database_url: String::new(),
        listen: "127.0.0.1:0".parse().unwrap(),
        base_url: BASE.into(),
        account_url: ACCOUNT.into(),
        ticket_key: key().verifying_key(),
        trust_proxy: false,
        platform_owner_id,
        matrix_key,
        matrix_homeserver: "http://127.0.0.1:8008".into(),
        matrix_domain: "rayelinux.com".into(),
        matrix_admin_token: None,
        matrix_rooms_script: None,
        staff,
        stun_urls: raye_community::config::default_stun_urls(),
        turn_urls: vec![],
        turn_secret: None,
        turn_ttl_secs: 3600,
    };
    let state = match joined {
        Some(j) => AppState::with_membership(pool.clone(), config, j),
        None => AppState::new(pool.clone(), config),
    };
    let router = router(state.clone());
    Some(App { router, state, pool, admin_url, name })
}

pub async fn app() -> Option<App> {
    app_with(vec![]).await
}

/// A ticket like the account server makes; `edit` can spoil it.
pub fn ticket_with(sub: Uuid, name: &str, state: &str, edit: impl FnOnce(&mut Value)) -> String {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut p = json!({"aud": "raye-community", "sub": sub, "name": name, "state": state,
        "iat": now, "exp": now + 120, "nonce": Uuid::new_v4().simple().to_string()});
    edit(&mut p);
    let body = URL_SAFE_NO_PAD.encode(p.to_string());
    let sig = key().sign(format!("raye-community-ticket-v1.{body}").as_bytes());
    format!("rc1.{body}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
}

#[derive(Clone)]
pub struct User {
    pub id: Uuid,
    pub cookie: String,
    pub csrf: String,
}

fn cookie_of(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::SET_COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|v| {
        let first = v.split(';').next()?;
        first.starts_with(&format!("{name}=")).then(|| first.to_owned())
    })
}

impl App {
    pub async fn drop_db(self) {
        self.pool.close().await;
        let mut admin = PgConnection::connect(&self.admin_url).await.unwrap();
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name)).execute(&mut admin).await.unwrap();
    }

    pub async fn call(&self, req: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let res = self
            .router
            .clone()
            .layer(MockConnectInfo(SocketAddr::from(([192, 0, 2, 7], 4000))))
            .oneshot(req)
            .await
            .unwrap();
        let (s, h) = (res.status(), res.headers().clone());
        (s, h, res.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    /// The state cookie from /auth/start, and the state itself.
    pub async fn start(&self) -> (String, String) {
        let (s, h, _) = self.call(Request::get("/auth/start").body(Body::empty()).unwrap()).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let loc = h[header::LOCATION].to_str().unwrap().to_owned();
        let state = loc.strip_prefix(&format!("{ACCOUNT}/account/community/ticket?state=")).expect(&loc).to_owned();
        (cookie_of(&h, "raye_community_state").unwrap(), state)
    }

    pub async fn exchange(&self, state_cookie: &str, ticket: &str) -> (StatusCode, HeaderMap, Value) {
        let req = Request::post("/api/auth/ticket")
            .header(header::COOKIE, state_cookie)
            .header(header::ORIGIN, BASE)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"ticket": ticket}).to_string()))
            .unwrap();
        let (s, h, b) = self.call(req).await;
        (s, h, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    pub async fn sign_in_as(&self, id: Uuid, name: &str) -> User {
        self.sign_in_with(id, name, |_| {}).await
    }

    /// A sign-in whose ticket `edit` changes (a role, badges...).
    pub async fn sign_in_with(&self, id: Uuid, name: &str, edit: impl FnOnce(&mut Value)) -> User {
        let (sc, state) = self.start().await;
        let (s, h, body) = self.exchange(&sc, &ticket_with(id, name, &state, edit)).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let cookie = cookie_of(&h, "raye_community").unwrap();
        let mut u = User { id, cookie, csrf: String::new() };
        let (_, me) = self.req(&u, Method::GET, "/api/me", None).await;
        u.csrf = me["csrf"].as_str().unwrap().to_owned();
        u
    }

    pub async fn sign_in(&self, name: &str) -> User {
        self.sign_in_as(Uuid::new_v4(), name).await
    }

    pub async fn req(&self, u: &User, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut b = Request::builder().method(method).uri(uri).header(header::COOKIE, &u.cookie).header("x-raye-csrf", &u.csrf);
        let body = match body {
            Some(v) => {
                b = b.header(header::CONTENT_TYPE, "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let (s, _, bytes) = self.call(b.body(body).unwrap()).await;
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    pub async fn channel(&self, slug: &str) -> i64 {
        sqlx::query_as::<_, (i64,)>("SELECT id FROM channels WHERE slug = $1").bind(slug).fetch_one(&self.pool).await.unwrap().0
    }

    pub async fn set_role(&self, u: &User, role: &str) {
        sqlx::query("UPDATE members SET role = $2 WHERE account_id = $1").bind(u.id).bind(role).execute(&self.pool).await.unwrap();
    }
}
