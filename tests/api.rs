//! The API, against a real PostgreSQL: signing in with a Raye account
//! ticket, messages, moderation, friends, and what must be refused.

mod common;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use common::*;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use uuid::Uuid;

#[tokio::test]
async fn a_ticket_signs_in_once_and_only_in_the_browser_that_asked() {
    let Some(app) = app().await else { return };
    let (sc, state) = app.start().await;
    assert!(sc.len() > 30);
    let id = Uuid::new_v4();
    let t = ticket_with(id, "Ana\u{202E} Tremblay", &state, |_| {});
    // Another browser (no state cookie, or a different one) cannot use it.
    assert_eq!(app.exchange("", &t).await.0, StatusCode::BAD_REQUEST);
    let (other, _) = app.start().await;
    assert_eq!(app.exchange(&other, &t).await.2["error"], "bad_state");
    let (s, _, _) = app.exchange(&sc, &t).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(app.exchange(&sc, &t).await.2["error"], "bad_ticket", "replay");

    let u = app.sign_in_as(id, "Ana Tremblay").await;
    let (s, me) = app.req(&u, Method::GET, "/api/me", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me["name"], "Ana Tremblay");
    assert_eq!(me["role"], "member");
    app.drop_db().await;
}

#[tokio::test]
async fn forged_expired_and_foreign_tickets_are_refused() {
    let Some(app) = app().await else { return };
    let (sc, state) = app.start().await;
    let id = Uuid::new_v4();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    for (what, t) in [
        ("expired", ticket_with(id, "A", &state, |p| { p["iat"] = json!(now - 400); p["exp"] = json!(now - 280); })),
        ("from the future", ticket_with(id, "A", &state, |p| { p["iat"] = json!(now + 600); p["exp"] = json!(now + 700); })),
        ("too long-lived", ticket_with(id, "A", &state, |p| { p["exp"] = json!(now + 86400); })),
        ("other audience", ticket_with(id, "A", &state, |p| { p["aud"] = json!("raye-store"); })),
        ("garbage", "rc1.e30.AAAA".to_string()),
    ] {
        assert_eq!(app.exchange(&sc, &t).await.0, StatusCode::BAD_REQUEST, "{what}");
    }
    // Signed with another key.
    let body = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD,
        json!({"aud":"raye-community","sub":id,"name":"A","state":state,"iat":now,"exp":now+60,"nonce":"0123456789abcdefg"}).to_string());
    let sig = SigningKey::from_bytes(&[1u8; 32]).sign(format!("raye-community-ticket-v1.{body}").as_bytes());
    let t = format!("rc1.{body}.{}", base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, sig.to_bytes()));
    assert_eq!(app.exchange(&sc, &t).await.0, StatusCode::BAD_REQUEST, "foreign key");
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM sessions").fetch_one(&app.pool).await.unwrap();
    assert_eq!(n, 0);
    app.drop_db().await;
}

#[tokio::test]
async fn signing_in_is_rate_limited_per_address() {
    let Some(app) = app().await else { return };
    let (sc, _) = app.start().await;
    let mut codes = vec![];
    for _ in 0..12 {
        codes.push(app.exchange(&sc, "rc1.x.y").await.0);
    }
    assert!(codes.contains(&StatusCode::TOO_MANY_REQUESTS), "{codes:?}");
    app.drop_db().await;
}

#[tokio::test]
async fn messages_are_kept_as_text_and_paged() {
    let Some(app) = app().await else { return };
    let a = app.sign_in("Ana").await;
    let general = app.channel("general").await;
    let path = format!("/api/channels/{general}/messages");
    let (s, m) = app.req(&a, Method::POST, &path, Some(json!({"body": "  <img src=x onerror=alert(1)>  "}))).await;
    assert_eq!(s, StatusCode::OK, "{m}");
    assert_eq!(m["body"], "<img src=x onerror=alert(1)>", "stored and sent as the text typed");
    assert_eq!(m["author"]["name"], "Ana");
    for bad in ["", "   ", &"x".repeat(2001)] {
        assert_eq!(app.req(&a, Method::POST, &path, Some(json!({"body": bad}))).await.0, StatusCode::BAD_REQUEST);
    }
    // 60 more, written straight to the base (the pace limit is tested apart).
    for i in 0..60 {
        sqlx::query("INSERT INTO messages (channel_id, author_id, body) VALUES ($1, $2, $3)")
            .bind(general).bind(a.id).bind(format!("n{i}")).execute(&app.pool).await.unwrap();
    }
    let (_, page) = app.req(&a, Method::GET, &path, None).await;
    let msgs = page["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 50);
    assert_eq!(page["more"], true);
    assert_eq!(msgs.last().unwrap()["body"], "n59", "the newest last");
    let oldest = msgs[0]["id"].as_i64().unwrap();
    let (_, older) = app.req(&a, Method::GET, &format!("{path}?before={oldest}"), None).await;
    assert_eq!(older["messages"].as_array().unwrap().len(), 11);
    assert_eq!(older["more"], false);
    assert_eq!(older["messages"][0]["body"], "<img src=x onerror=alert(1)>");
    app.drop_db().await;
}

#[tokio::test]
async fn posting_fast_is_slowed_down() {
    let Some(app) = app().await else { return };
    let a = app.sign_in("Ana").await;
    let path = format!("/api/channels/{}/messages", app.channel("general").await);
    let mut codes = vec![];
    for i in 0..7 {
        codes.push(app.req(&a, Method::POST, &path, Some(json!({"body": format!("m{i}")}))).await.0);
    }
    assert_eq!(&codes[..5], &[StatusCode::OK; 5]);
    assert_eq!(codes[5], StatusCode::TOO_MANY_REQUESTS);
    app.drop_db().await;
}

#[tokio::test]
async fn writes_need_the_csrf_token_and_our_own_origin() {
    let Some(app) = app().await else { return };
    let a = app.sign_in("Ana").await;
    let path = format!("/api/channels/{}/messages", app.channel("general").await);
    let no_csrf = User { csrf: "nope".into(), ..a.clone() };
    let (s, e) = app.req(&no_csrf, Method::POST, &path, Some(json!({"body": "hi"}))).await;
    assert_eq!((s, e["error"].as_str()), (StatusCode::FORBIDDEN, Some("csrf")));
    let req = Request::post(&path)
        .header(header::COOKIE, &a.cookie)
        .header("x-raye-csrf", &a.csrf)
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"body": "hi"}).to_string()))
        .unwrap();
    assert_eq!(app.call(req).await.0, StatusCode::FORBIDDEN);
    let (s, _) = app.req(&User { cookie: String::new(), ..a.clone() }, Method::GET, "/api/channels", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM messages").fetch_one(&app.pool).await.unwrap();
    assert_eq!(n, 0);
    app.drop_db().await;
}

#[tokio::test]
async fn announcements_are_read_only_for_members() {
    let staff_id = Uuid::new_v4();
    let Some(app) = app_with(vec![staff_id]).await else { return };
    let m = app.sign_in("Ana").await;
    let s = app.sign_in_as(staff_id, "Raye Team").await;
    let path = format!("/api/channels/{}/messages", app.channel("announcements").await);
    assert_eq!(app.req(&m, Method::POST, &path, Some(json!({"body": "hi"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&s, Method::POST, &path, Some(json!({"body": "V1 is out"}))).await.0, StatusCode::OK);
    let (_, me) = app.req(&s, Method::GET, "/api/me", None).await;
    assert_eq!(me["role"], "staff", "staff from the configuration");
    let (st, _) = app.req(&m, Method::POST, "/api/channels", Some(json!({"slug": "x-y", "name": "x"}))).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, c) = app.req(&s, Method::POST, "/api/channels", Some(json!({"slug": "linux-help", "name": "Linux help"}))).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    app.drop_db().await;
}

#[tokio::test]
async fn moderation_delete_report_mute_ban_and_the_log() {
    let Some(app) = app().await else { return };
    let bad = app.sign_in("Spammer").await;
    let ana = app.sign_in("Ana").await;
    let modr = app.sign_in("Mod").await;
    app.set_role(&modr, "moderator").await;
    let path = format!("/api/channels/{}/messages", app.channel("general").await);
    let (_, m) = app.req(&bad, Method::POST, &path, Some(json!({"body": "buy cheap stuff"}))).await;
    let mid = m["id"].as_i64().unwrap();

    // A member cannot delete someone else's message, but can report it once.
    assert_eq!(app.req(&ana, Method::DELETE, &format!("/api/messages/{mid}"), None).await.0, StatusCode::FORBIDDEN);
    let rp = format!("/api/messages/{mid}/report");
    assert_eq!(app.req(&ana, Method::POST, &rp, Some(json!({"reason": "spam"}))).await.0, StatusCode::OK);
    assert_eq!(app.req(&ana, Method::POST, &rp, Some(json!({"reason": "spam"}))).await.0, StatusCode::CONFLICT);
    assert_eq!(app.req(&bad, Method::POST, &rp, Some(json!({}))).await.0, StatusCode::BAD_REQUEST, "own message");
    assert_eq!(app.req(&ana, Method::GET, "/api/mod/reports", None).await.0, StatusCode::FORBIDDEN);
    let (_, reports) = app.req(&modr, Method::GET, "/api/mod/reports", None).await;
    assert_eq!(reports[0]["message"]["body"], "buy cheap stuff");
    assert_eq!(reports[0]["reporter"]["name"], "Ana");
    let rid = reports[0]["id"].as_i64().unwrap();

    // The moderator deletes it; the text stays in the log only.
    assert_eq!(app.req(&modr, Method::DELETE, &format!("/api/messages/{mid}"), None).await.0, StatusCode::OK);
    let (_, page) = app.req(&ana, Method::GET, &path, None).await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 0);
    let (body,): (String,) = sqlx::query_as("SELECT body FROM messages WHERE id = $1").bind(mid).fetch_one(&app.pool).await.unwrap();
    assert_eq!(body, "");
    assert_eq!(app.req(&modr, Method::POST, &format!("/api/mod/reports/{rid}"), Some(json!({"status": "resolved"}))).await.0, StatusCode::OK);

    // Mute: reads, cannot post.
    let target = |a: &str| format!("/api/mod/users/{}/{a}", bad.id);
    assert_eq!(app.req(&ana, Method::POST, &target("mute"), Some(json!({"minutes": 10}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&modr, Method::POST, &target("mute"), Some(json!({"minutes": 0}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(app.req(&modr, Method::POST, &target("mute"), Some(json!({"minutes": 60, "reason": "spam"}))).await.0, StatusCode::OK);
    let (s, e) = app.req(&bad, Method::POST, &path, Some(json!({"body": "again"}))).await;
    assert_eq!((s, e["error"].as_str()), (StatusCode::FORBIDDEN, Some("muted")));
    assert_eq!(app.req(&bad, Method::GET, &path, None).await.0, StatusCode::OK);

    // Ban: a moderator up to 7 days, never for good; then nothing works,
    // but the person still sees why.
    assert_eq!(app.req(&modr, Method::POST, &target("ban"), Some(json!({"reason": "x"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&modr, Method::POST, &target("ban"), Some(json!({"minutes": 30 * 24 * 60}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(app.req(&modr, Method::POST, &target("ban"), Some(json!({"minutes": 1440, "reason": "spam"}))).await.0, StatusCode::OK);
    let (s, e) = app.req(&bad, Method::GET, "/api/channels", None).await;
    assert_eq!((s, e["error"].as_str(), e["reason"].as_str()), (StatusCode::FORBIDDEN, Some("banned"), Some("spam")));
    let (s, me) = app.req(&bad, Method::GET, "/api/me", None).await;
    assert_eq!((s, me["banned"].as_bool()), (StatusCode::OK, Some(true)));
    assert_eq!(app.req(&modr, Method::POST, &target("unban"), None).await.0, StatusCode::OK);
    assert_eq!(app.req(&bad, Method::GET, "/api/channels", None).await.0, StatusCode::OK);

    // Nobody acts on themself or on the same rank.
    let other_mod = app.sign_in("Mod 2").await;
    app.set_role(&other_mod, "moderator").await;
    let on = |u: &User| format!("/api/mod/users/{}/ban", u.id);
    assert_eq!(app.req(&modr, Method::POST, &on(&other_mod), Some(json!({"minutes": 5}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&modr, Method::POST, &on(&modr), Some(json!({"minutes": 5}))).await.0, StatusCode::BAD_REQUEST);
    // (no role route at all: roles come from the Raye account)
    assert_eq!(app.req(&modr, Method::POST, &format!("/api/staff/users/{}/role", ana.id), Some(json!({"role": "moderator"}))).await.0, StatusCode::NOT_FOUND);

    let (_, log) = app.req(&modr, Method::GET, "/api/mod/log", None).await;
    let actions: Vec<&str> = log.as_array().unwrap().iter().map(|l| l["action"].as_str().unwrap()).collect();
    assert_eq!(actions, ["unban", "ban", "mute", "report_resolved", "message_delete"]);
    assert_eq!(log[4]["details"]["body"], "buy cheap stuff");
    assert_eq!(log[1]["target"]["name"], "Spammer");
    app.drop_db().await;
}

#[tokio::test]
async fn staff_bans_for_good_and_sets_roles_but_never_makes_staff() {
    let staff_id = Uuid::new_v4();
    let Some(app) = app_with(vec![staff_id]).await else { return };
    let s = app.sign_in_as(staff_id, "Owner").await;
    let ana = app.sign_in("Ana").await;
    // Roles are not set here any more: they come from the Raye account.
    let role = format!("/api/staff/users/{}/role", ana.id);
    for r in ["staff", "moderator"] {
        let (st, _) = app.req(&s, Method::POST, &role, Some(json!({"role": r}))).await;
        assert!(st == StatusCode::NOT_FOUND || st == StatusCode::METHOD_NOT_ALLOWED, "{st}");
    }
    app.set_role(&ana, "moderator").await;
    let (_, me) = app.req(&ana, Method::GET, "/api/me", None).await;
    assert_eq!(me["role"], "moderator");
    // A moderator cannot touch staff, nor delete what staff or another
    // moderator wrote; staff can delete a moderator's message.
    assert_eq!(app.req(&ana, Method::POST, &format!("/api/mod/users/{staff_id}/mute"), Some(json!({"minutes": 5}))).await.0, StatusCode::FORBIDDEN);
    let path = format!("/api/channels/{}/messages", app.channel("general").await);
    let (_, m) = app.req(&s, Method::POST, &path, Some(json!({"body": "from staff"}))).await;
    let staff_msg = format!("/api/messages/{}", m["id"].as_i64().unwrap());
    assert_eq!(app.req(&ana, Method::DELETE, &staff_msg, None).await.0, StatusCode::FORBIDDEN);
    let other = app.sign_in("Mod 2").await;
    app.set_role(&other, "moderator").await;
    let (_, m) = app.req(&other, Method::POST, &path, Some(json!({"body": "from a moderator"}))).await;
    let mod_msg = format!("/api/messages/{}", m["id"].as_i64().unwrap());
    assert_eq!(app.req(&ana, Method::DELETE, &mod_msg, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.req(&s, Method::DELETE, &mod_msg, None).await.0, StatusCode::OK);
    assert_eq!(app.req(&s, Method::POST, &format!("/api/mod/users/{}/ban", ana.id), Some(json!({"reason": "for good"}))).await.0, StatusCode::OK);
    let (_, me) = app.req(&ana, Method::GET, "/api/me", None).await;
    assert_eq!((me["banned"].as_bool(), me["banned_until"].is_null()), (Some(true), true), "{me}");
    app.drop_db().await;
}

#[tokio::test]
async fn friends_ask_accept_list_and_remove() {
    let Some(app) = app().await else { return };
    let a = app.sign_in("Ana").await;
    let b = app.sign_in("Ben").await;
    let c = app.sign_in("Chloé").await;
    let ask = |to: &User| Some(json!({"to": to.id}));
    assert_eq!(app.req(&a, Method::POST, "/api/friends/requests", Some(json!({"to": a.id}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(app.req(&a, Method::POST, "/api/friends/requests", Some(json!({"to": Uuid::new_v4()}))).await.0, StatusCode::NOT_FOUND);
    assert_eq!(app.req(&a, Method::POST, "/api/friends/requests", ask(&b)).await.0, StatusCode::OK);
    assert_eq!(app.req(&a, Method::POST, "/api/friends/requests", ask(&b)).await.0, StatusCode::CONFLICT);
    let (_, lb) = app.req(&b, Method::GET, "/api/friends", None).await;
    assert_eq!(lb["incoming"][0]["name"], "Ana");
    assert_eq!(app.req(&b, Method::POST, &format!("/api/friends/requests/{}/accept", a.id), None).await.0, StatusCode::OK);
    let (_, la) = app.req(&a, Method::GET, "/api/friends", None).await;
    assert_eq!(la["friends"][0]["name"], "Ben");
    assert_eq!(la["friends"][0]["online"], false);
    // Asking someone who asked you accepts.
    assert_eq!(app.req(&c, Method::POST, "/api/friends/requests", ask(&a)).await.0, StatusCode::OK);
    let (_, r) = app.req(&a, Method::POST, "/api/friends/requests", ask(&c)).await;
    assert_eq!(r["friend"], "friends");
    let (_, u) = app.req(&c, Method::GET, &format!("/api/users/{}", a.id), None).await;
    assert_eq!(u["friend"], "friends");
    // Search by name, LIKE wildcards are plain characters.
    let (_, found) = app.req(&a, Method::GET, "/api/users?q=ch", None).await;
    assert_eq!(found[0]["name"], "Chloé");
    let (_, none) = app.req(&a, Method::GET, "/api/users?q=%25%25", None).await;
    assert_eq!(none.as_array().unwrap().len(), 0);
    assert_eq!(app.req(&a, Method::DELETE, &format!("/api/friends/{}", b.id), None).await.0, StatusCode::OK);
    let (_, la) = app.req(&a, Method::GET, "/api/friends", None).await;
    assert_eq!(la["friends"].as_array().unwrap().len(), 1);
    app.drop_db().await;
}

#[tokio::test]
async fn pages_are_served_with_a_strict_policy_and_build_no_html_from_data() {
    let Some(app) = app().await else { return };
    let (s, h, body) = app.call(Request::get("/").body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    let csp = h["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("script-src 'self'") && !csp.contains("unsafe"), "{csp}");
    assert_eq!(h["x-frame-options"], "DENY");
    let html = String::from_utf8(body).unwrap();
    assert!(!html.contains("<script>"), "no inline script");
    let handler = html.split(|c: char| c.is_whitespace()).any(|w| w.starts_with("on") && w.contains('='));
    assert!(!handler, "no inline handler");
    app.drop_db().await;
}

#[test]
fn the_script_never_turns_data_into_markup() {
    let js = raye_community::web::APP_JS;
    for sink in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "srcdoc"] {
        assert!(!js.contains(sink), "app.js uses {sink}");
    }
    assert!(js.contains("textContent"));
}

#[tokio::test]
async fn the_role_and_the_badges_come_from_the_raye_account() {
    // Configured as staff here, but the account says member: the account wins.
    let id = Uuid::new_v4();
    let Some(app) = app_with(vec![id]).await else { return };
    let u = app.sign_in_with(id, "Ana", |p| {
        p["role"] = json!("member");
        p["badges"] = json!(["og-tester", "beta-tester", "<b>bad</b>", "og-tester"]);
    })
    .await;
    let (_, me) = app.req(&u, Method::GET, "/api/me", None).await;
    assert_eq!(me["role"], "member", "the account decides, not RAYE_COMMUNITY_STAFF");
    assert_eq!(me["badges"], json!(["og-tester", "beta-tester"]));

    // Made a moderator on the account site: a moderator at the next sign-in.
    let u = app.sign_in_with(id, "Ana", |p| {
        p["role"] = json!("moderator");
        p["badges"] = json!(["developer"]);
    })
    .await;
    let (_, me) = app.req(&u, Method::GET, "/api/me", None).await;
    assert_eq!(me["role"], "moderator");
    assert_eq!(me["badges"], json!(["developer"]), "badges taken away on the account are gone here too");

    // The badges are next to the name, in messages and on the person.
    let path = format!("/api/channels/{}/messages", app.channel("general").await);
    let (st, m) = app.req(&u, Method::POST, &path, Some(json!({"body": "hello"}))).await;
    assert_eq!(st, StatusCode::OK, "{m}");
    assert_eq!(m["author"]["badges"], json!(["developer"]));
    let (_, page) = app.req(&u, Method::GET, &path, None).await;
    assert_eq!(page["messages"][0]["author"]["badges"], json!(["developer"]));
    let other = app.sign_in("Bob").await;
    let (_, person) = app.req(&other, Method::GET, &format!("/api/users/{id}"), None).await;
    assert_eq!(person["badges"], json!(["developer"]));
    assert_eq!(person["role"], "moderator");
    let (_, found) = app.req(&other, Method::GET, "/api/users?q=an", None).await;
    assert_eq!(found[0]["badges"], json!(["developer"]));

    // Demoted on the account: demoted here at the next sign-in; an unknown role is ignored.
    let u = app.sign_in_with(id, "Ana", |p| p["role"] = json!("king")).await;
    let (_, me) = app.req(&u, Method::GET, "/api/me", None).await;
    assert_eq!(me["role"], "member", "a role this server does not know is member, never the configuration's staff");
    // Only a ticket from an account server older than roles falls back on RAYE_COMMUNITY_STAFF.
    let u = app.sign_in_as(id, "Ana").await;
    let (_, me) = app.req(&u, Method::GET, "/api/me", None).await;
    assert_eq!(me["role"], "staff");
    app.drop_db().await;
}
