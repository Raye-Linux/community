//! The pages, built into the binary: one HTML shell, one script, one style
//! sheet, the logo. The script builds every element with textContent.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

pub const INDEX: &str = include_str!("../web/index.html");
pub const APP_JS: &str = include_str!("../web/app.js");
pub const APP_CSS: &str = include_str!("../web/app.css");
pub const LOGO: &[u8] = include_bytes!("../web/logo.svg");

fn asset(body: impl IntoResponse, kind: &'static str) -> Response {
    let mut r = (StatusCode::OK, body).into_response();
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r
}

pub async fn index() -> Response {
    asset(INDEX, "text/html; charset=utf-8")
}
pub async fn script() -> Response {
    asset(APP_JS, "text/javascript; charset=utf-8")
}
pub async fn style() -> Response {
    asset(APP_CSS, "text/css; charset=utf-8")
}
pub async fn logo() -> Response {
    asset(LOGO, "image/svg+xml")
}

/// Sent with every response.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
    connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
