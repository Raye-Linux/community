//! Discord-style Server Settings API: manage global roles, member role
//! assignments, categories, channels, and per-channel permissions in real time.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::process::{Command, Stdio};

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::{Member, Role};
use crate::error::{Error, Result};
use crate::Shared;

#[derive(Serialize, Deserialize, Clone)]
pub struct ServerRole {
    pub id: String,
    pub name: String,
    pub color: String,
    pub power_level: i32,
    pub permissions: Value,
    pub is_system: bool,
}

#[derive(Serialize)]
pub struct MemberEntry {
    pub account_id: Uuid,
    pub name: String,
    pub localpart: Option<String>,
    pub mxid: Option<String>,
    pub role: String,
    pub badges: Vec<String>,
    pub role_ids: Vec<String>,
    pub effective_pl: i32,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct ChannelOverride {
    pub room_id: String,
    pub role_id: String,
    pub allow_view: Option<bool>,
    pub allow_send: Option<bool>,
}

#[derive(Serialize)]
pub struct ChannelEntry {
    pub room_id: String,
    pub alias: Option<String>,
    pub name: String,
    pub topic: String,
    pub is_space: bool,
    pub category_id: Option<String>,
    pub is_private: bool,
    pub events_default: i64,
    pub overrides: Vec<ChannelOverride>,
}

#[derive(Serialize)]
pub struct ServerStateResponse {
    pub roles: Vec<ServerRole>,
    pub members: Vec<MemberEntry>,
    pub channels: Vec<ChannelEntry>,
}

#[derive(Deserialize)]
pub struct RoleUpsert {
    pub name: String,
    pub color: String,
    pub power_level: i32,
    #[serde(default)]
    pub permissions: Value,
}

#[derive(Deserialize)]
pub struct SetMemberRoles {
    pub role_ids: Vec<String>,
}

#[derive(Deserialize)]
pub struct CreateCategoryReq {
    pub name: String,
    #[serde(default)]
    pub private: bool,
}

#[derive(Deserialize)]
pub struct CreateChannelReq {
    pub name: String,
    #[serde(default)]
    pub topic: String,
    pub category_id: Option<String>,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub events_default: i64,
    #[serde(default)]
    pub view_role_ids: Vec<String>,
}

#[derive(Deserialize)]
pub struct UpdateChannelReq {
    pub name: Option<String>,
    pub topic: Option<String>,
    pub private: Option<bool>,
    pub events_default: Option<i64>,
    pub overrides: Option<Vec<ChannelOverrideInput>>,
}

#[derive(Deserialize)]
pub struct ChannelOverrideInput {
    pub role_id: String,
    pub allow_view: Option<bool>,
    pub allow_send: Option<bool>,
}

fn pct(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in input.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').chars().take(36).collect()
}

async fn mx_req(
    hs: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> std::result::Result<Value, String> {
    let url = format!("{}{}", hs.trim_end_matches('/'), path);
    let method = method.to_owned();
    let token = token.to_owned();
    let payload = body.map(|v| serde_json::to_vec(&v).unwrap_or_default());
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new("curl");
        cmd.args(["-sS", "--max-time", "15", "-w", "\n%{http_code}", "-X", &method]);
        cmd.args(["-H", &format!("Authorization: Bearer {token}")]);
        if payload.is_some() {
            cmd.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd.arg(&url);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("spawn curl: {e}"))?;
        if let Some(bytes) = payload {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&bytes);
            }
        }
        let out = child.wait_with_output().map_err(|e| format!("wait curl: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (body_str, code_str) = text.rsplit_once('\n').unwrap_or((&text, "0"));
        let code: u16 = code_str.trim().parse().unwrap_or(0);
        if code >= 400 || code == 0 {
            return Err(format!("HTTP {code}: {body_str}"));
        }
        if body_str.trim().is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_str(body_str).map_err(|e| format!("json: {e}"))
    })
    .await
    .map_err(|e| format!("join: {e}"))?
}

async fn require_server_admin(app: &Shared, v: &crate::auth::Viewer) -> Result<String> {
    let is_account_admin = v.role == Role::Staff
        || v.badges.iter().any(|b| b == "admin" || b == "raye-team");
    let is_db_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM member_roles mr
            JOIN server_roles sr ON sr.id = mr.role_id
            WHERE mr.account_id = $1
              AND (sr.power_level >= 70 OR COALESCE((sr.permissions->>'administrator')::boolean, false))
        )",
    )
    .bind(v.account_id)
    .fetch_one(&app.db)
    .await
    .unwrap_or(false);

    if !is_account_admin && !is_db_admin {
        return Err(Error::Forbidden);
    }
    app.config
        .matrix_admin_token
        .clone()
        .ok_or(Error::NotFound)
}

async fn load_roles(app: &Shared) -> Result<Vec<ServerRole>> {
    let rows = sqlx::query_as::<_, (String, String, String, i32, Value, bool)>(
        "SELECT id, name, color, power_level, permissions, is_system
         FROM server_roles
         ORDER BY power_level DESC, name ASC",
    )
    .fetch_all(&app.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, color, power_level, permissions, is_system)| ServerRole {
            id,
            name,
            color,
            power_level,
            permissions,
            is_system,
        })
        .collect())
}

fn build_tags_json(roles: &[ServerRole]) -> Value {
    let mut map = serde_json::Map::new();
    // Owner PL 100 always maps to Raye Team
    map.insert(
        "100".to_owned(),
        json!({ "name": "Raye Team", "color": "#7b3cff" }),
    );
    for r in roles {
        if r.power_level == 100 {
            continue;
        }
        let mut obj = serde_json::Map::new();
        obj.insert("name".to_owned(), json!(r.name));
        if !r.color.is_empty() && r.power_level != 0 {
            obj.insert("color".to_owned(), json!(r.color));
        }
        map.insert(r.power_level.to_string(), Value::Object(obj));
    }
    Value::Object(map)
}

async fn list_community_rooms(hs: &str, token: &str) -> Vec<String> {
    let Ok(val) = mx_req(hs, token, "GET", "/_matrix/client/v3/joined_rooms", None).await else {
        return vec![];
    };
    let mut out = Vec::new();
    if let Some(arr) = val.get("joined_rooms").and_then(Value::as_array) {
        for item in arr {
            if let Some(rid) = item.as_str() {
                // Skip Tuwunel's internal server admin room
                if let Ok(name_v) = mx_req(
                    hs,
                    token,
                    "GET",
                    &format!("/_matrix/client/v3/rooms/{}/state/m.room.name", pct(rid)),
                    None,
                )
                .await
                {
                    if name_v
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| n.contains("Admin Room"))
                    {
                        continue;
                    }
                }
                out.push(rid.to_owned());
            }
        }
    }
    out
}

async fn push_tags_all_rooms(hs: &str, token: &str, roles: &[ServerRole]) {
    let tags = build_tags_json(roles);
    let rooms = list_community_rooms(hs, token).await;
    for rid in rooms {
        let _ = mx_req(
            hs,
            token,
            "PUT",
            &format!(
                "/_matrix/client/v3/rooms/{}/state/in.cinny.room.power_level_tags",
                pct(&rid)
            ),
            Some(tags.clone()),
        )
        .await;
    }
}

fn infer_legacy_role_ids(role: &str, badges: &[String]) -> Vec<String> {
    let mut ids = Vec::new();
    if role == "staff" || badges.iter().any(|b| b == "raye-team") {
        ids.push("raye-team".to_owned());
    }
    if role == "admin" || badges.iter().any(|b| b == "admin") {
        ids.push("admin".to_owned());
    }
    if role == "moderator" || badges.iter().any(|b| b == "moderator") {
        ids.push("moderator".to_owned());
    }
    for b in badges {
        match b.as_str() {
            "developer" | "translator" | "designer" | "contributor" | "beta-tester" | "og-tester" => {
                if !ids.iter().any(|x| x == b) {
                    ids.push(b.clone());
                }
            }
            "beta-tester-dev" => {
                if !ids.iter().any(|x| x == "beta-tester") {
                    ids.push("beta-tester".to_owned());
                }
            }
            _ => {}
        }
    }
    ids
}

fn compute_effective_pl(role_ids: &[String], role_pl_map: &HashMap<String, i32>, localpart: Option<&str>) -> i32 {
    if let Some(lp) = localpart {
        if lp.eq_ignore_ascii_case("raye-techoraye") || lp.eq_ignore_ascii_case("techoraye") {
            return 100;
        }
    }
    if role_ids.iter().any(|r| r == "muted") {
        return -1;
    }
    let mut best = 0;
    for r in role_ids {
        if let Some(&pl) = role_pl_map.get(r) {
            if pl > best {
                best = pl;
            }
        }
    }
    best
}

pub async fn get_state(State(app): State<Shared>, Member(v): Member) -> Result<Json<ServerStateResponse>> {
    let token = require_server_admin(&app, &v).await?;
    let roles = load_roles(&app).await?;
    let role_pl_map: HashMap<String, i32> = roles.iter().map(|r| (r.id.clone(), r.power_level)).collect();

    // Load members + explicit member_roles
    let member_rows = sqlx::query_as::<_, (Uuid, String, String, Vec<String>, Option<String>)>(
        "SELECT m.account_id, m.name, m.role, m.badges, u.localpart
         FROM members m
         LEFT JOIN matrix_users u ON u.account_id = m.account_id
         ORDER BY lower(m.name) ASC",
    )
    .fetch_all(&app.db)
    .await?;

    let mr_rows = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT account_id, role_id FROM member_roles",
    )
    .fetch_all(&app.db)
    .await?;
    let mut mr_map: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (aid, rid) in mr_rows {
        mr_map.entry(aid).or_default().push(rid);
    }

    let domain = &app.config.matrix_domain;
    let mut members = Vec::with_capacity(member_rows.len());
    for (aid, name, role, badges, lp) in member_rows {
        let mut role_ids = mr_map.remove(&aid).unwrap_or_default();
        if role_ids.is_empty() {
            role_ids = infer_legacy_role_ids(&role, &badges);
        }
        let eff = compute_effective_pl(&role_ids, &role_pl_map, lp.as_deref());
        let mxid = lp.as_ref().map(|l| format!("@{l}:{domain}"));
        members.push(MemberEntry {
            account_id: aid,
            name,
            localpart: lp,
            mxid,
            role,
            badges,
            role_ids,
            effective_pl: eff,
        });
    }

    // Load overrides
    let ov_rows = sqlx::query_as::<_, (String, String, Option<bool>, Option<bool>)>(
        "SELECT room_id, role_id, allow_view, allow_send FROM channel_overrides",
    )
    .fetch_all(&app.db)
    .await?;
    let mut ov_map: HashMap<String, Vec<ChannelOverride>> = HashMap::new();
    for (room_id, role_id, allow_view, allow_send) in ov_rows {
        ov_map.entry(room_id.clone()).or_default().push(ChannelOverride {
            room_id,
            role_id,
            allow_view,
            allow_send,
        });
    }

    // Load live channels & categories from Tuwunel
    let hs = &app.config.matrix_homeserver;
    let rooms = list_community_rooms(hs, &token).await;
    let mut parent_of: HashMap<String, String> = HashMap::new();
    let mut raw_channels: Vec<(String, Option<String>, String, String, bool, bool, i64)> = Vec::new();

    for rid in &rooms {
        let q = pct(rid);
        let state_v = mx_req(hs, &token, "GET", &format!("/_matrix/client/v3/rooms/{q}/state"), None).await;
        let Ok(Value::Array(events)) = state_v else {
            continue;
        };
        let mut name = rid.clone();
        let mut topic = String::new();
        let mut alias: Option<String> = None;
        let mut is_space = false;
        let mut is_private = false;
        let mut events_default: i64 = 0;

        for ev in &events {
            let et = ev.get("type").and_then(Value::as_str).unwrap_or("");
            let content = ev.get("content").unwrap_or(&Value::Null);
            match et {
                "m.room.create" => {
                    if content.get("type").and_then(Value::as_str) == Some("m.space") {
                        is_space = true;
                    }
                }
                "m.room.name" => {
                    if let Some(n) = content.get("name").and_then(Value::as_str) {
                        name = n.to_owned();
                    }
                }
                "m.room.topic" => {
                    if let Some(t) = content.get("topic").and_then(Value::as_str) {
                        topic = t.to_owned();
                    }
                }
                "m.room.canonical_alias" => {
                    alias = content.get("alias").and_then(Value::as_str).map(str::to_owned);
                }
                "m.room.join_rules" => {
                    let jr = content.get("join_rule").and_then(Value::as_str).unwrap_or("invite");
                    is_private = jr != "public";
                }
                "m.room.power_levels" => {
                    events_default = content.get("events_default").and_then(Value::as_i64).unwrap_or(0);
                }
                "m.space.child" => {
                    if let Some(child_id) = ev.get("state_key").and_then(Value::as_str) {
                        if content.get("via").is_some() {
                            parent_of.insert(child_id.to_owned(), rid.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        raw_channels.push((rid.clone(), alias, name, topic, is_space, is_private, events_default));
    }

    let mut channels: Vec<ChannelEntry> = raw_channels
        .into_iter()
        .map(|(rid, alias, name, topic, is_space, is_private, events_default)| {
            let category_id = parent_of.get(&rid).cloned();
            let overrides = ov_map.remove(&rid).unwrap_or_default();
            ChannelEntry {
                room_id: rid,
                alias,
                name,
                topic,
                is_space,
                category_id,
                is_private,
                events_default,
                overrides,
            }
        })
        .collect();
    channels.sort_by(|a, b| b.is_space.cmp(&a.is_space).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));

    Ok(Json(ServerStateResponse { roles, members, channels }))
}

pub async fn create_role(
    State(app): State<Shared>,
    Member(v): Member,
    Json(req): Json<RoleUpsert>,
) -> Result<Json<ServerRole>> {
    let token = require_server_admin(&app, &v).await?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 40 {
        return Err(Error::Bad("invalid_role_name"));
    }
    if req.power_level < -1 || req.power_level >= 100 {
        return Err(Error::Bad("invalid_power_level"));
    }
    let id = slugify(name);
    if id.is_empty() {
        return Err(Error::Bad("invalid_role_id"));
    }
    let color = if req.color.starts_with('#') && (req.color.len() == 4 || req.color.len() == 7) {
        req.color.clone()
    } else {
        "#8d55ff".to_owned()
    };
    let perms = if req.permissions.is_object() { req.permissions } else { json!({"send_messages": true}) };

    sqlx::query(
        "INSERT INTO server_roles (id, name, color, power_level, permissions, is_system)
         VALUES ($1, $2, $3, $4, $5, false)",
    )
    .bind(&id)
    .bind(name)
    .bind(&color)
    .bind(req.power_level)
    .bind(&perms)
    .execute(&app.db)
    .await
    .map_err(|_| Error::Conflict("role_exists_or_power_level_taken"))?;

    let roles = load_roles(&app).await?;
    push_tags_all_rooms(&app.config.matrix_homeserver, &token, &roles).await;

    Ok(Json(ServerRole {
        id,
        name: name.to_owned(),
        color,
        power_level: req.power_level,
        permissions: perms,
        is_system: false,
    }))
}

pub async fn update_role(
    State(app): State<Shared>,
    Member(v): Member,
    Path(id): Path<String>,
    Json(req): Json<RoleUpsert>,
) -> Result<Json<ServerRole>> {
    let token = require_server_admin(&app, &v).await?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 40 {
        return Err(Error::Bad("invalid_role_name"));
    }
    if req.power_level < -1 || req.power_level >= 100 {
        return Err(Error::Bad("invalid_power_level"));
    }
    let color = if req.color.starts_with('#') && (req.color.len() == 4 || req.color.len() == 7) {
        req.color.clone()
    } else {
        "#8d55ff".to_owned()
    };
    let perms = if req.permissions.is_object() { req.permissions } else { json!({}) };

    let updated = sqlx::query_scalar::<_, bool>(
        "UPDATE server_roles
         SET name = $2, color = $3, power_level = $4, permissions = $5
         WHERE id = $1
         RETURNING is_system",
    )
    .bind(&id)
    .bind(name)
    .bind(&color)
    .bind(req.power_level)
    .bind(&perms)
    .fetch_optional(&app.db)
    .await
    .map_err(|_| Error::Conflict("power_level_taken"))?;

    let Some(is_system) = updated else {
        return Err(Error::NotFound);
    };

    let roles = load_roles(&app).await?;
    push_tags_all_rooms(&app.config.matrix_homeserver, &token, &roles).await;

    Ok(Json(ServerRole {
        id,
        name: name.to_owned(),
        color,
        power_level: req.power_level,
        permissions: perms,
        is_system,
    }))
}

pub async fn delete_role(
    State(app): State<Shared>,
    Member(v): Member,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let token = require_server_admin(&app, &v).await?;
    let res = sqlx::query("DELETE FROM server_roles WHERE id = $1 AND is_system = false")
        .bind(&id)
        .execute(&app.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(Error::Bad("cannot_delete_system_role"));
    }
    let roles = load_roles(&app).await?;
    push_tags_all_rooms(&app.config.matrix_homeserver, &token, &roles).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn set_member_roles(
    State(app): State<Shared>,
    Member(v): Member,
    Path(account_id): Path<Uuid>,
    Json(req): Json<SetMemberRoles>,
) -> Result<Json<Value>> {
    let token = require_server_admin(&app, &v).await?;
    let roles = load_roles(&app).await?;
    let valid_ids: HashSet<&str> = roles.iter().map(|r| r.id.as_str()).collect();
    let role_pl_map: HashMap<String, i32> = roles.iter().map(|r| (r.id.clone(), r.power_level)).collect();

    let clean_ids: Vec<String> = req
        .role_ids
        .into_iter()
        .filter(|r| valid_ids.contains(r.as_str()) && r != "members")
        .collect();

    let mut tx = app.db.begin().await?;
    sqlx::query("DELETE FROM member_roles WHERE account_id = $1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    for rid in &clean_ids {
        sqlx::query("INSERT INTO member_roles (account_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(account_id)
            .bind(rid)
            .execute(&mut *tx)
            .await?;
    }
    // Keep legacy members.badges synced for compatibility with matrix-rooms.py
    let legacy_badges: Vec<String> = clean_ids
        .iter()
        .filter(|r| matches!(r.as_str(), "raye-team" | "admin" | "moderator" | "developer" | "translator" | "designer" | "contributor" | "beta-tester" | "og-tester"))
        .cloned()
        .collect();
    sqlx::query("UPDATE members SET badges = $2 WHERE account_id = $1")
        .bind(account_id)
        .bind(&legacy_badges)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let lp: Option<String> = sqlx::query_scalar("SELECT localpart FROM matrix_users WHERE account_id = $1")
        .bind(account_id)
        .fetch_optional(&app.db)
        .await?;

    let eff_pl = compute_effective_pl(&clean_ids, &role_pl_map, lp.as_deref());

    if let Some(localpart) = lp {
        let uid = format!("@{localpart}:{}", app.config.matrix_domain);
        let hs = &app.config.matrix_homeserver;
        let rooms = list_community_rooms(hs, &token).await;

        // Load overrides to know which private rooms this member can view
        let ov_rows = sqlx::query_as::<_, (String, String, Option<bool>)>(
            "SELECT room_id, role_id, allow_view FROM channel_overrides",
        )
        .fetch_all(&app.db)
        .await
        .unwrap_or_default();
        let mut ov_view: HashMap<String, HashMap<String, bool>> = HashMap::new();
        for (room_id, role_id, av) in ov_rows {
            if let Some(allow) = av {
                ov_view.entry(room_id).or_default().insert(role_id, allow);
            }
        }

        for rid in rooms {
            let q = pct(&rid);
            if let Ok(mut pl) = mx_req(hs, &token, "GET", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.power_levels"), None).await {
                let users = pl.as_object_mut().and_then(|o| o.get_mut("users")).and_then(Value::as_object_mut);
                if let Some(u_map) = users {
                    let cur = u_map.get(&uid).and_then(Value::as_i64).unwrap_or(0);
                    if cur < 100 {
                        let changed = if eff_pl == 0 {
                            u_map.remove(&uid).is_some()
                        } else if cur != eff_pl as i64 {
                            u_map.insert(uid.clone(), json!(eff_pl));
                            true
                        } else {
                            false
                        };
                        if changed {
                            let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.power_levels"), Some(pl)).await;
                        }
                    }
                }
            }
            // Private room invite / kick reconciliation
            if let Ok(jr) = mx_req(hs, &token, "GET", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.join_rules"), None).await {
                if jr.get("join_rule").and_then(Value::as_str) != Some("public") {
                    let mut allowed = eff_pl >= 70;
                    if let Some(r_ov) = ov_view.get(&rid) {
                        for r_id in &clean_ids {
                            if r_ov.get(r_id) == Some(&true) {
                                allowed = true;
                            }
                        }
                    }
                    if let Ok(jm) = mx_req(hs, &token, "GET", &format!("/_matrix/client/v3/rooms/{q}/joined_members"), None).await {
                        let in_room = jm.get("joined").and_then(Value::as_object).is_some_and(|m| m.contains_key(&uid));
                        if allowed && !in_room {
                            let _ = mx_req(hs, &token, "POST", &format!("/_matrix/client/v3/rooms/{q}/invite"), Some(json!({"user_id": uid}))).await;
                        } else if !allowed && in_room && eff_pl < 100 {
                            let _ = mx_req(hs, &token, "POST", &format!("/_matrix/client/v3/rooms/{q}/kick"), Some(json!({"user_id": uid, "reason": "Role updated"}))).await;
                        }
                    }
                }
            }
        }
    }

    Ok(Json(json!({ "ok": true, "role_ids": clean_ids, "effective_pl": eff_pl })))
}

pub async fn create_category(
    State(app): State<Shared>,
    Member(v): Member,
    Json(req): Json<CreateCategoryReq>,
) -> Result<Json<Value>> {
    let token = require_server_admin(&app, &v).await?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 60 {
        return Err(Error::Bad("invalid_name"));
    }
    let hs = &app.config.matrix_homeserver;
    let domain = &app.config.matrix_domain;
    let roles = load_roles(&app).await?;
    let tags = build_tags_json(&roles);
    let alias_local = format!("cat-{}", slugify(name));

    let created = mx_req(
        hs,
        &token,
        "POST",
        "/_matrix/client/v3/createRoom",
        Some(json!({
            "name": name,
            "room_alias_name": alias_local,
            "preset": if req.private { "private_chat" } else { "public_chat" },
            "visibility": if req.private { "private" } else { "public" },
            "creation_content": { "type": "m.space" },
            "initial_state": [
                { "type": "in.cinny.room.power_level_tags", "state_key": "", "content": tags }
            ]
        })),
    )
    .await
    .map_err(|_| Error::Bad("create_category_failed"))?;

    let room_id = created.get("room_id").and_then(Value::as_str).unwrap_or("").to_owned();
    // Attach under #raye-linux root space
    if let Ok(root) = mx_req(
        hs,
        &token,
        "GET",
        &format!("/_matrix/client/v3/directory/room/{}", pct(&format!("#raye-linux:{domain}"))),
        None,
    )
    .await
    {
        if let Some(root_id) = root.get("room_id").and_then(Value::as_str) {
            let _ = mx_req(
                hs,
                &token,
                "PUT",
                &format!("/_matrix/client/v3/rooms/{}/state/m.space.child/{}", pct(root_id), pct(&room_id)),
                Some(json!({ "via": [domain], "suggested": !req.private })),
            )
            .await;
        }
    }

    Ok(Json(json!({ "ok": true, "room_id": room_id, "name": name })))
}

pub async fn create_channel(
    State(app): State<Shared>,
    Member(v): Member,
    Json(req): Json<CreateChannelReq>,
) -> Result<Json<Value>> {
    let token = require_server_admin(&app, &v).await?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 60 {
        return Err(Error::Bad("invalid_name"));
    }
    let hs = &app.config.matrix_homeserver;
    let domain = &app.config.matrix_domain;
    let roles = load_roles(&app).await?;
    let tags = build_tags_json(&roles);
    let alias_local = slugify(name);

    let created = mx_req(
        hs,
        &token,
        "POST",
        "/_matrix/client/v3/createRoom",
        Some(json!({
            "name": name,
            "topic": req.topic.trim(),
            "room_alias_name": alias_local,
            "preset": if req.private { "private_chat" } else { "public_chat" },
            "visibility": if req.private { "private" } else { "public" },
            "power_level_content_override": {
                "events_default": req.events_default,
                "invite": 50,
                "kick": 50,
                "ban": 50,
                "redact": 50,
                "state_default": 50,
            },
            "initial_state": [
                { "type": "in.cinny.room.power_level_tags", "state_key": "", "content": tags }
            ]
        })),
    )
    .await
    .map_err(|_| Error::Bad("create_channel_failed"))?;

    let room_id = created.get("room_id").and_then(Value::as_str).unwrap_or("").to_owned();

    // Save private view overrides
    for role_id in &req.view_role_ids {
        let _ = sqlx::query(
            "INSERT INTO channel_overrides (room_id, role_id, allow_view, allow_send)
             VALUES ($1, $2, true, NULL)
             ON CONFLICT (room_id, role_id) DO UPDATE SET allow_view = true",
        )
        .bind(&room_id)
        .bind(role_id)
        .execute(&app.db)
        .await;
    }

    // Attach to category (or root #raye-linux space)
    let parent_id = if let Some(cid) = req.category_id.filter(|s| !s.is_empty()) {
        Some(cid)
    } else {
        mx_req(
            hs,
            &token,
            "GET",
            &format!("/_matrix/client/v3/directory/room/{}", pct(&format!("#raye-linux:{domain}"))),
            None,
        )
        .await
        .ok()
        .and_then(|v| v.get("room_id").and_then(Value::as_str).map(str::to_owned))
    };

    if let Some(pid) = parent_id {
        let _ = mx_req(
            hs,
            &token,
            "PUT",
            &format!("/_matrix/client/v3/rooms/{}/state/m.space.child/{}", pct(&pid), pct(&room_id)),
            Some(json!({ "via": [domain], "suggested": !req.private })),
        )
        .await;
    }

    // Invite staff & assistant bots so moderation/role-sync works immediately
    for bot in [format!("@raye-staff:{domain}"), format!("@raye-assistant:{domain}")] {
        let _ = mx_req(hs, &token, "POST", &format!("/_matrix/client/v3/rooms/{}/invite", pct(&room_id)), Some(json!({"user_id": bot}))).await;
    }

    Ok(Json(json!({ "ok": true, "room_id": room_id, "name": name })))
}

pub async fn update_channel(
    State(app): State<Shared>,
    Member(v): Member,
    Path(room_id): Path<String>,
    Json(req): Json<UpdateChannelReq>,
) -> Result<Json<Value>> {
    let token = require_server_admin(&app, &v).await?;
    let hs = &app.config.matrix_homeserver;
    let q = pct(&room_id);

    if let Some(name) = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.name"), Some(json!({"name": name}))).await;
    }
    if let Some(topic) = req.topic.as_deref() {
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.topic"), Some(json!({"topic": topic.trim()}))).await;
    }
    if let Some(private) = req.private {
        let jr = if private { "invite" } else { "public" };
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.join_rules"), Some(json!({"join_rule": jr}))).await;
    }
    if let Some(ev_def) = req.events_default {
        if let Ok(mut pl) = mx_req(hs, &token, "GET", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.power_levels"), None).await {
            if let Some(obj) = pl.as_object_mut() {
                obj.insert("events_default".to_owned(), json!(ev_def));
                let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.power_levels"), Some(pl)).await;
            }
        }
    }
    if let Some(overrides) = req.overrides {
        let mut tx = app.db.begin().await?;
        sqlx::query("DELETE FROM channel_overrides WHERE room_id = $1")
            .bind(&room_id)
            .execute(&mut *tx)
            .await?;
        for ov in &overrides {
            if ov.allow_view.is_some() || ov.allow_send.is_some() {
                let _ = sqlx::query(
                    "INSERT INTO channel_overrides (room_id, role_id, allow_view, allow_send)
                     VALUES ($1, $2, $3, $4)",
                )
                .bind(&room_id)
                .bind(&ov.role_id)
                .bind(ov.allow_view)
                .bind(ov.allow_send)
                .execute(&mut *tx)
                .await;
            }
        }
        tx.commit().await?;
    }

    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_channel(
    State(app): State<Shared>,
    Member(v): Member,
    Path(room_id): Path<String>,
) -> Result<Json<Value>> {
    let token = require_server_admin(&app, &v).await?;
    let hs = &app.config.matrix_homeserver;
    // Detach from any parent space (setting empty content removes the m.space.child link)
    let rooms = list_community_rooms(hs, &token).await;
    for rid in rooms {
        if rid == room_id {
            continue;
        }
        let path = format!("/_matrix/client/v3/rooms/{}/state/m.space.child/{}", pct(&rid), pct(&room_id));
        if mx_req(hs, &token, "GET", &path, None).await.is_ok() {
            let _ = mx_req(hs, &token, "PUT", &path, Some(json!({}))).await;
        }
    }
    let _ = sqlx::query("DELETE FROM channel_overrides WHERE room_id = $1")
        .bind(&room_id)
        .execute(&app.db)
        .await;
    Ok(Json(json!({ "ok": true })))
}
