//! Raye Plus, badges and Sparks: everything is decided on the server, nobody
//! grants themselves anything, and an ended membership stops counting by itself.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use uuid::Uuid;

fn launch_window() {
    // Read once per process by the policy; every test sets the same value.
    std::env::set_var("RAYE_COMMUNITY_EARLY_SUPPORTER_UNTIL", "2099-01-01T00:00:00Z");
}

#[tokio::test]
async fn everyone_starts_free_and_nobody_grants_themselves_anything() {
    launch_window();
    let admin_id = Uuid::new_v4();
    let Some(app) = app_with(vec![admin_id]).await else { return };
    let admin = app.sign_in_as(admin_id, "Admin").await;
    let ana = app.sign_in("Ana").await;

    let (s, e) = app.req(&ana, Method::GET, "/api/me/entitlements", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((e["tier"].as_str(), e["sparks"]["total"].as_i64()), (Some("free"), Some(0)));
    assert_eq!(e["limits"]["max_upload_bytes"], 250 * 1024 * 1024);
    assert_eq!(e["limits"]["max_stream_quality"], "1080p60");
    assert_eq!(e["billing"], "unavailable");

    let grant = json!({"months": 1, "source": "dev"});
    for (who, target) in [(&ana, ana.id), (&ana, admin.id), (&admin, admin.id)] {
        let (s, _) = app.req(who, Method::POST, &format!("/api/admin/accounts/{target}/plus"), Some(grant.clone())).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "plus grant to {target}");
        let (s, _) = app.req(who, Method::POST, &format!("/api/admin/accounts/{target}/badges"), Some(json!({"badge_id": "founder"}))).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "badge to {target}");
    }
    let (s, _) = app.req(&ana, Method::POST, "/api/sparks", Some(json!({"community_id": "!c:rayelinux.com"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "free accounts have no Sparks");
    let (s, _) = app.req(&ana, Method::PUT, "/api/admin/communities/!c:rayelinux.com", Some(json!({"name": "Mine"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "members do not register communities");
    app.drop_db().await;
}

#[tokio::test]
async fn sparks_follow_the_membership() {
    launch_window();
    let admin_id = Uuid::new_v4();
    let Some(app) = app_with(vec![admin_id]).await else { return };
    let admin = app.sign_in_as(admin_id, "Admin").await;
    let ana = app.sign_in("Ana").await;
    let community = "!c:rayelinux.com";

    let (s, _) = app.req(&admin, Method::POST, &format!("/api/admin/accounts/{}/plus", ana.id), Some(json!({"months": 1, "source": "grant"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, e) = app.req(&ana, Method::GET, "/api/me/entitlements", None).await;
    assert_eq!((e["tier"].as_str(), e["sparks"]["total"].as_i64()), (Some("plus"), Some(2)));
    assert_eq!(e["limits"]["max_upload_bytes"], 5u64 * 1024 * 1024 * 1024);

    let give = json!({"community_id": community});
    let (s, _) = app.req(&ana, Method::POST, "/api/sparks", Some(give.clone())).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "only registered communities receive Sparks");
    let (s, _) = app.req(&admin, Method::PUT, &format!("/api/admin/communities/{community}"), Some(json!({"name": "Raye Linux"}))).await;
    assert_eq!(s, StatusCode::OK);

    // Parallel requests cannot spend more Sparks than the plan gives.
    let tries = futures_util::future::join_all((0..4).map(|_| app.req(&ana, Method::POST, "/api/sparks", Some(give.clone())))).await;
    assert_eq!(tries.iter().filter(|(s, _)| *s == StatusCode::OK).count(), 2);
    assert!(tries.iter().all(|(s, _)| *s == StatusCode::OK || *s == StatusCode::CONFLICT));

    let (_, c) = app.req(&ana, Method::GET, &format!("/api/communities/{community}/sparks"), None).await;
    assert_eq!((c["sparks"].as_i64(), c["level"].as_i64(), c["next_level_at"].as_i64()), (Some(2), Some(1), Some(7)));

    let (_, mine) = app.req(&ana, Method::GET, "/api/me/sparks", None).await;
    let first = mine["allocations"][0]["id"].as_i64().unwrap();
    let (s, _) = app.req(&ana, Method::DELETE, &format!("/api/sparks/{first}"), None).await;
    assert_eq!(s, StatusCode::CONFLICT, "Sparks stay for the cooldown");
    sqlx::query("UPDATE spark_allocations SET assigned_at = now() - interval '8 days' WHERE id = $1").bind(first).execute(&app.pool).await.unwrap();
    let (s, _) = app.req(&ana, Method::DELETE, &format!("/api/sparks/{first}"), None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = app.req(&ana, Method::DELETE, &format!("/api/sparks/{first}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "a Spark is taken back once");

    // Ending the membership: the remaining Spark stops counting, the history stays.
    let (s, _) = app.req(&admin, Method::DELETE, &format!("/api/admin/accounts/{}/plus", ana.id), None).await;
    assert_eq!(s, StatusCode::OK);
    let (_, c) = app.req(&ana, Method::GET, &format!("/api/communities/{community}/sparks"), None).await;
    assert_eq!((c["sparks"].as_i64(), c["level"].as_i64()), (Some(0), Some(0)));
    let (_, e) = app.req(&ana, Method::GET, "/api/me/entitlements", None).await;
    assert_eq!(e["tier"], "free");
    let (_, mine) = app.req(&ana, Method::GET, "/api/me/sparks", None).await;
    assert_eq!(mine["allocations"].as_array().unwrap().len(), 2);
    app.drop_db().await;
}

#[tokio::test]
async fn badges_are_awarded_by_administrators_and_early_supporter_is_kept() {
    launch_window();
    let admin_id = Uuid::new_v4();
    let Some(app) = app_with(vec![admin_id]).await else { return };
    let admin = app.sign_in_as(admin_id, "Admin").await;
    let ana = app.sign_in("Ana").await;
    let badges = |u: &User| format!("/api/users/{}/badges", u.id);
    let ids = |v: &serde_json::Value| v["badges"].as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();

    let award = format!("/api/admin/accounts/{}/badges", ana.id);
    let (s, _) = app.req(&admin, Method::POST, &award, Some(json!({"badge_id": "raye-plus"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "derived badges come from state, not from a grant");
    let (s, _) = app.req(&admin, Method::POST, &award, Some(json!({"badge_id": "bug-hunter", "level": 9}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = app.req(&admin, Method::POST, &award, Some(json!({"badge_id": "bug-hunter", "level": 2}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, b) = app.req(&admin, Method::GET, &badges(&ana), None).await;
    assert_eq!(ids(&b), ["bug-hunter"]);
    assert_eq!(b["badges"][0]["level"], 2);

    // Hiding is a display preference of the owner only.
    let (s, _) = app.req(&ana, Method::PUT, "/api/me/badges/bug-hunter", Some(json!({"visible": false}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, b) = app.req(&admin, Method::GET, &badges(&ana), None).await;
    assert!(ids(&b).is_empty());
    let (status, mine) = app.req(&ana, Method::GET, "/api/me/badges", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(mine["badges"].as_array().unwrap().iter().any(|b| b["id"] == "bug-hunter" && b["visible"] == false));
    let (_, others) = app.req(&admin, Method::GET, "/api/me/badges", None).await;
    assert!(!ids(&others).contains(&"bug-hunter".to_owned()));
    assert_eq!(app.req(&ana, Method::PUT, "/api/me/badges/bug-hunter", Some(json!({"visible": true}))).await.0, StatusCode::OK);
    let (_, public) = app.req(&admin, Method::GET, &badges(&ana), None).await;
    assert!(ids(&public).contains(&"bug-hunter".to_owned()));
    assert!(public["badges"][0].get("visible").is_none());
    let (s, _) = app.req(&ana, Method::PUT, "/api/me/badges/founder", Some(json!({"visible": true}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "showing a badge one does not own");
    let (s, _) = app.req(&ana, Method::PUT, "/api/me/badges/raye-plus", Some(json!({"visible": true}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, b) = app.req(&admin, Method::GET, &badges(&ana), None).await;
    assert!(!ids(&b).contains(&"raye-plus".to_owned()), "a display preference never grants a derived badge");

    // A gifted membership in the launch window earns Early Supporter, kept after it ends.
    app.req(&admin, Method::POST, &format!("/api/admin/accounts/{}/plus", ana.id), Some(json!({"months": 1, "source": "grant"}))).await;
    let (_, b) = app.req(&admin, Method::GET, &badges(&ana), None).await;
    assert!(ids(&b).contains(&"early-supporter".to_owned()) && ids(&b).contains(&"raye-plus".to_owned()), "{b}");
    app.req(&admin, Method::DELETE, &format!("/api/admin/accounts/{}/plus", ana.id), None).await;
    let (_, b) = app.req(&admin, Method::GET, &badges(&ana), None).await;
    assert!(ids(&b).contains(&"early-supporter".to_owned()));
    assert!(!ids(&b).contains(&"raye-plus".to_owned()));

    // Development grants never earn launch badges.
    let bob = app.sign_in(&"Bob").await;
    app.req(&admin, Method::POST, &format!("/api/admin/accounts/{}/plus", bob.id), Some(json!({"months": 1, "source": "dev"}))).await;
    let (_, b) = app.req(&admin, Method::GET, &badges(&bob), None).await;
    assert_eq!(ids(&b), ["raye-plus"]);
    app.drop_db().await;
}
