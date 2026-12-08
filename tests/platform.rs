//! Platform authority is separate from community authority; global sanctions
//! revoke sessions and the moderation audit cannot be edited through SQL DML.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use uuid::Uuid;

async fn platform_role(app: &App, account: Uuid, role: &str, by: Uuid) {
    sqlx::query("INSERT INTO platform_roles (account_id, role, assigned_by) VALUES ($1, $2, $3)")
        .bind(account).bind(role).bind(by).execute(&app.pool).await.unwrap();
}

#[tokio::test]
async fn community_admin_cannot_reach_platform_safety() {
    let Some(app) = app().await else { return };
    let community_admin = app.sign_in("Community Admin").await;
    sqlx::query("INSERT INTO member_roles (account_id, role_id) VALUES ($1, 'admin')")
        .bind(community_admin.id).execute(&app.pool).await.unwrap();
    assert_eq!(app.req(&community_admin, Method::GET, "/api/platform/state", None).await.0, StatusCode::FORBIDDEN);
    let target = app.sign_in("Target").await;
    assert_eq!(app.req(&community_admin, Method::POST, &format!("/api/platform/sanctions/{}", target.id), Some(json!({"kind":"suspension","minutes":5,"reason":"x"}))).await.0, StatusCode::FORBIDDEN);
    app.drop_db().await;
}

#[tokio::test]
async fn platform_owner_staff_scopes_and_self_promotion_are_enforced() {
    let owner_id = Uuid::new_v4();
    let Some(app) = app_platform(owner_id).await else { return };
    let owner = app.sign_in_as(owner_id, "Owner").await;
    let safety = app.sign_in("Safety").await;
    let support = app.sign_in("Support").await;
    let target = app.sign_in("Target").await;
    let former_owner = app.sign_in("Former Owner").await;
    platform_role(&app, former_owner.id, "platform_owner", owner.id).await;
    assert_eq!(app.req(&former_owner, Method::GET, "/api/platform/state", None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&former_owner, Method::PUT, &format!("/api/platform/staff/{}", target.id), Some(json!({"role":"support"}))).await.0, StatusCode::FORBIDDEN);
    platform_role(&app, safety.id, "trust_safety", owner.id).await;
    platform_role(&app, support.id, "support", owner.id).await;

    assert_eq!(app.req(&support, Method::POST, &format!("/api/platform/sanctions/{}", target.id), Some(json!({"kind":"suspension","minutes":5,"reason":"x"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&safety, Method::POST, &format!("/api/platform/sanctions/{}", target.id), Some(json!({"kind":"suspension","minutes":5,"reason":"x"}))).await.0, StatusCode::OK);
    assert_eq!(app.req(&safety, Method::POST, &format!("/api/platform/sanctions/{}", target.id), Some(json!({"kind":"permanent_ban","reason":"x"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&owner, Method::POST, &format!("/api/platform/sanctions/{}", owner.id), Some(json!({"kind":"permanent_ban","reason":"self"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&owner, Method::PUT, &format!("/api/platform/staff/{}", owner.id), Some(json!({"role":"platform_admin"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&owner, Method::PUT, &format!("/api/platform/staff/{}", target.id), Some(json!({"role":"support"}))).await.0, StatusCode::OK);
    assert_eq!(app.req(&support, Method::GET, "/api/platform/state", None).await.0, StatusCode::OK);

    let (_, state) = app.req(&support, Method::GET, "/api/platform/state", None).await;
    assert_eq!(state["role"], "support");
    assert!(state["staff"].is_null());
    let (_, owner_state) = app.req(&owner, Method::GET, "/api/platform/state", None).await;
    assert_eq!(owner_state["role"], "platform_owner");
    assert!(owner_state["staff"].as_array().unwrap().iter().any(|entry| entry["id"] == target.id.to_string()));
    assert!(state["audit"].as_array().unwrap().iter().any(|e| e["action"] == "platform_sanction"));
    let update = sqlx::query("UPDATE mod_log SET reason = 'tampered' WHERE scope = 'platform'").execute(&app.pool).await;
    assert!(update.is_err(), "audit must reject UPDATE");
    let delete = sqlx::query("DELETE FROM mod_log WHERE scope = 'platform'").execute(&app.pool).await;
    assert!(delete.is_err(), "audit must reject DELETE");
    app.drop_db().await;
}

#[tokio::test]
async fn global_suspension_revokes_sessions_and_is_not_bypassable_by_old_cookie() {
    let owner_id = Uuid::new_v4();
    let Some(app) = app_platform(owner_id).await else { return };
    let owner = app.sign_in_as(owner_id, "Owner").await;
    let target = app.sign_in("Target").await;
    assert_eq!(app.req(&owner, Method::POST, &format!("/api/platform/sanctions/{}", target.id), Some(json!({"kind":"suspension","minutes":10,"reason":"  "}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(app.req(&target, Method::GET, "/api/channels", None).await.0, StatusCode::OK);
    assert_eq!(app.req(&owner, Method::POST, &format!("/api/platform/sanctions/{}", target.id), Some(json!({"kind":"suspension","minutes":10,"reason":"abuse"}))).await.0, StatusCode::OK);
    assert_eq!(app.req(&target, Method::GET, "/api/channels", None).await.0, StatusCode::UNAUTHORIZED, "the sanction revokes the existing session");
    app.drop_db().await;
}
