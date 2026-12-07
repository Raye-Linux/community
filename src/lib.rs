//! Raye Community: the chat of Raye Linux. Channels, live messages, roles,
//! moderation and friends, signed in with the Raye account.

pub mod auth;
pub mod calls;
pub mod chat;
pub mod config;
pub mod entitlements;
pub mod error;
pub mod friends;
pub mod hub;
pub mod media;
mod matrix;
pub mod moderation;
pub mod platform;
pub mod ratelimit;
pub mod server_admin;
pub mod text;
pub mod ticket;
pub mod topology;
pub mod web;
pub mod ws;

use std::sync::atomic::AtomicI64;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use sqlx::PgPool;
use tower_http::set_header::SetResponseHeaderLayer;

pub use config::Config;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

const BODY_LIMIT: usize = 16 * 1024;

pub struct AppState {
    pub db: PgPool,
    pub config: Config,
    pub limits: ratelimit::Limits,
    pub hub: hub::Hub,
    pub calls: calls::CallHub,
    /// Verifies Matrix room membership before a member may join a call.
    pub membership: Arc<dyn calls::MembershipOracle>,
    /// Unix time of the last channel metadata refresh from Matrix.
    pub meta_refreshed_at: AtomicI64,
}

pub type Shared = Arc<AppState>;

impl AppState {
    /// Production state: Matrix membership is checked against the homeserver
    /// and refused when no admin token is configured (fails closed).
    pub fn new(db: PgPool, config: Config) -> Shared {
        Self::with_membership(db, config, Arc::new(calls::MatrixMembership))
    }

    pub fn with_membership(db: PgPool, config: Config, membership: Arc<dyn calls::MembershipOracle>) -> Shared {
        Arc::new(AppState {
            db,
            config,
            limits: Default::default(),
            hub: Default::default(),
            calls: Default::default(),
            membership,
            meta_refreshed_at: AtomicI64::new(0),
        })
    }
}

/// A write sent from another site is refused before anything reads it.
async fn same_origin(State(app): State<Shared>, req: Request, next: Next) -> Response {
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        if let Some(o) = req.headers().get(header::ORIGIN) {
            if o.as_bytes() != app.config.base_url.as_bytes() {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    }
    let api = req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    if api {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

pub fn router(state: Shared) -> Router {
    let h = |name: &'static str, v: &'static str| {
        SetResponseHeaderLayer::overriding(header::HeaderName::from_static(name), HeaderValue::from_static(v))
    };
    let mut routes = Router::new();
    if state.config.matrix_key.is_some() {
        routes = routes
            .route("/api/matrix/token", post(matrix::token))
            .route("/api/matrix/sync-profile", post(matrix::sync_profile))
            .route("/api/server/state", get(server_admin::get_state))
            .route("/api/server/roles", post(server_admin::create_role))
            .route("/api/server/roles/{id}", put(server_admin::update_role).delete(server_admin::delete_role))
            .route("/api/server/members/{account_id}/roles", put(server_admin::set_member_roles))
            .route("/api/server/categories", post(server_admin::create_category))
            .route("/api/server/categories/{room_id}", put(server_admin::update_category).delete(server_admin::delete_category))
            .route("/api/server/channels", post(server_admin::create_channel))
            .route("/api/server/channels/reorder", post(server_admin::reorder_channels))
            .route("/api/server/channels/{room_id}", put(server_admin::update_channel).delete(server_admin::delete_channel))
            .route("/api/channels/meta", get(server_admin::channels_meta))
            .route("/api/dm/members", get(calls::dm_members))
            .route("/api/dm/list", get(calls::dm_list))
            .route("/api/dm/open", post(calls::dm_open))
            .route("/api/dm/group", post(calls::dm_group))
            .route("/api/dm/{room_id}/participants", post(calls::dm_add_participants))
            .route("/api/call/active", get(calls::active_calls))
            .route("/api/call/ws", get(calls::call_ws))
            .route("/api/call/ice", get(calls::ice))
            .route("/api/call/metrics", get(calls::metrics))
            .route("/api/call/moderate", post(calls::moderate))
            .route("/api/call/ring", post(calls::ring))
            .route("/api/call/respond", post(calls::respond))
            .route("/api/call/history", get(calls::history))
            .route("/api/call/history/ack", post(calls::history_ack));
    }
    routes
        .route("/api/platform/state", get(platform::platform_state))
        .route("/api/platform/staff/{account_id}", put(platform::set_staff).delete(platform::revoke_staff))
        .route("/api/platform/sanctions/{account_id}", post(platform::sanction))
        .route("/api/platform/sanctions/id/{id}", delete(platform::revoke_sanction))
        .route("/api/platform/cases", get(platform::list_cases).post(platform::create_case))
        .route("/api/platform/reports", get(platform::reports))
        .route("/api/platform/reports/{id}", post(platform::handle_report))
        .route("/api/platform/appeals", get(platform::appeals).post(platform::create_appeal))
        .route("/api/auth/state", post(auth::issue_state))
        .route("/api/auth/ticket", post(auth::exchange))
        .route("/api/auth/signout", post(auth::signout))
        .route("/api/me", get(auth::me))
        .route("/api/me/entitlements", get(entitlements::mine))
        .route("/api/me/badges", get(entitlements::my_badges))
        .route("/api/me/badges/{badge}", put(entitlements::set_display))
        .route("/api/me/sparks", get(entitlements::my_sparks))
        .route("/api/badges", get(entitlements::catalog))
        .route("/api/plans", get(entitlements::plans))
        .route("/api/me/storage", get(media::usage))
        .route("/api/media/reserve", post(media::reserve))
        .route("/api/media/{id}/commit", post(media::commit))
        .route("/api/media/{id}", delete(media::cancel))
        .route("/api/media/refs", post(media::add_ref))
        .route("/api/media/refs/{event_id}", delete(media::drop_refs))
        .route("/api/storage/collect", post(media::executor_collect))
        .route("/api/storage/purged", post(media::executor_purged))
        .route("/api/storage/accessible", get(media::executor_accessible))
        .route("/api/badges/by-mxid/{mxid}", get(entitlements::of_mxid))
        .route("/api/users/{id}/badges", get(entitlements::of_user))
        .route("/api/sparks", post(entitlements::give))
        .route("/api/sparks/{id}", delete(entitlements::take_back))
        .route("/api/communities/{id}/sparks", get(entitlements::community))
        .route("/api/admin/communities/{id}", put(entitlements::put_community))
        .route("/api/admin/accounts/{id}/badges", post(entitlements::award))
        .route("/api/admin/accounts/{id}/badges/{badge}", delete(entitlements::revoke))
        .route("/api/admin/accounts/{id}/plus", post(entitlements::grant_plus).delete(entitlements::revoke_plus))
        .route("/api/stats", get(matrix::stats))
        .route("/api/ws", get(ws::upgrade))
        .route("/api/channels", get(chat::channels).post(chat::create_channel))
        .route("/api/channels/{id}/messages", get(chat::history).post(chat::post_message))
        .route("/api/messages/{id}", delete(chat::delete_message))
        .route("/api/messages/{id}/report", post(chat::report))
        .route("/api/users", get(chat::search_users))
        .route("/api/users/{id}", get(chat::user))
        .route("/api/friends", get(friends::list))
        .route("/api/friends/requests", post(friends::request))
        .route("/api/friends/requests/{id}/accept", post(friends::accept))
        .route("/api/friends/requests/{id}", delete(friends::drop_request))
        .route("/api/friends/{id}", delete(friends::remove))
        .route("/api/mod/users/{id}/mute", post(moderation::mute))
        .route("/api/mod/users/{id}/unmute", post(moderation::unmute))
        .route("/api/mod/users/{id}/ban", post(moderation::ban))
        .route("/api/mod/users/{id}/unban", post(moderation::unban))
        // No role route: roles come from the Raye account, in the sign-in ticket.
        .route("/api/mod/reports", get(moderation::reports))
        .route("/api/mod/reports/{id}", post(moderation::handle_report))
        .route("/api/mod/log", get(moderation::mod_log))
        .route("/auth/start", get(auth::start))
        .route("/auth/callback", get(web::index))
        .route("/", get(web::index))
        .route("/static/app.js", get(web::script))
        .route("/static/app.css", get(web::style))
        .route("/static/logo.png", get(web::logo))
        .route("/healthz", get(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(state.clone(), same_origin))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(h("content-security-policy", web::CSP))
        .layer(h("x-content-type-options", "nosniff"))
        .layer(h("referrer-policy", "no-referrer"))
        .layer(h("x-frame-options", "DENY"))
        .with_state(state)
}
