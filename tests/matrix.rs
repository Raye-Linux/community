mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use raye_community::{router, AppState, Config};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

#[tokio::test]
async fn matrix_is_not_routed_without_a_signing_key() {
    let config = Config {
        database_url: String::new(),
        listen: "127.0.0.1:0".parse().unwrap(),
        base_url: common::BASE.into(),
        account_url: common::ACCOUNT.into(),
        ticket_key: common::key().verifying_key(),
        trust_proxy: false,
        staff: vec![],
        matrix_key: None,
    };
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://localhost/unused")
        .unwrap();
    let response = router(AppState::new(pool, config))
        .oneshot(Request::post("/api/matrix/token").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
