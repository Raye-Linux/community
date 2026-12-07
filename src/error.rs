use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// Every refusal is a JSON object with a stable `error` code the pages
/// translate; nothing internal is ever sent to the browser.
#[derive(Debug)]
pub enum Error {
    SignedOut,
    Csrf,
    Forbidden,
    NotFound,
    Bad(&'static str),
    Conflict(&'static str),
    TooFast,
    Muted { until: String },
    Banned { until: Option<String>, reason: String },
    PlatformSuspended { until: Option<String>, reason: String },
    Internal(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Error::Internal(e.to_string())
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            Error::SignedOut => (StatusCode::UNAUTHORIZED, json!({"error": "signed_out"})),
            Error::Csrf => (StatusCode::FORBIDDEN, json!({"error": "csrf"})),
            Error::Forbidden => (StatusCode::FORBIDDEN, json!({"error": "forbidden"})),
            Error::NotFound => (StatusCode::NOT_FOUND, json!({"error": "not_found"})),
            Error::Bad(code) => (StatusCode::BAD_REQUEST, json!({"error": code})),
            Error::Conflict(code) => (StatusCode::CONFLICT, json!({"error": code})),
            Error::TooFast => (StatusCode::TOO_MANY_REQUESTS, json!({"error": "too_fast"})),
            Error::Muted { until } => (StatusCode::FORBIDDEN, json!({"error": "muted", "until": until})),
            Error::Banned { until, reason } => {
                (StatusCode::FORBIDDEN, json!({"error": "banned", "until": until, "reason": reason}))
            }
            Error::PlatformSuspended { until, reason } => {
                (StatusCode::FORBIDDEN, json!({"error": "platform_suspended", "until": until, "reason": reason}))
            }
            Error::Internal(e) => {
                tracing::error!(error = %e, "internal error");
                (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": "internal"}))
            }
        };
        (status, Json(body)).into_response()
    }
}
