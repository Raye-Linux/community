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
        platform_owner_id: None,
        staff: vec![],
        matrix_key: None,
        matrix_homeserver: "http://127.0.0.1:8008".into(),
        matrix_domain: "rayelinux.com".into(),
        matrix_admin_token: None,
        matrix_rooms_script: None,
        stun_urls: raye_community::config::default_stun_urls(),
        turn_urls: vec![],
        turn_secret: None,
        turn_ttl_secs: 3600,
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

#[tokio::test]
async fn asking_for_matrix_tokens_too_fast_is_slowed_down() {
    let Some(app) = common::app_matrix().await else { return };
    let a = app.sign_in("Ana").await;
    let mut codes = vec![];
    for _ in 0..12 {
        codes.push(app.req(&a, axum::http::Method::POST, "/api/matrix/token", Some(serde_json::json!({}))).await.0);
    }
    assert_eq!(&codes[..10], &[StatusCode::OK; 10], "ten in a row are plenty for a person");
    assert_eq!(codes[10], StatusCode::TOO_MANY_REQUESTS);
    app.drop_db().await;
}

#[tokio::test]
async fn the_route_keeps_the_same_matrix_name_for_an_account() {
    let Some(app) = common::app_matrix().await else { return };
    let a = app.sign_in("Ana").await;
    let first = app.req(&a, axum::http::Method::POST, "/api/matrix/token", Some(serde_json::json!({}))).await.1;
    let again = app.req(&a, axum::http::Method::POST, "/api/matrix/token", Some(serde_json::json!({}))).await.1;
    assert_eq!(first["localpart"], again["localpart"]);
    assert_eq!(first["localpart"], "raye-ana");
    app.drop_db().await;
}
