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
    #[serde(default)]
    pub allow_connect: Option<bool>,
    #[serde(default)]
    pub allow_speak: Option<bool>,
    #[serde(default)]
    pub allow_video: Option<bool>,
    #[serde(default)]
    pub allow_screen: Option<bool>,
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
    pub channel_type: String,
    pub position: i32,
    pub user_limit: i32,
    pub max_bitrate_kbps: i32,
    pub max_video_quality: String,
    pub allow_video: bool,
    pub allow_screen: bool,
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
    /// "text" (default) or "voice".
    #[serde(default)]
    pub channel_type: Option<String>,
    #[serde(default)]
    pub user_limit: Option<i32>,
    #[serde(default)]
    pub max_bitrate_kbps: Option<i32>,
    #[serde(default)]
    pub max_video_quality: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateChannelReq {
    pub name: Option<String>,
    pub topic: Option<String>,
    pub private: Option<bool>,
    pub events_default: Option<i64>,
    pub overrides: Option<Vec<ChannelOverrideInput>>,
    /// Move under another category ("" or the root space id for uncategorized).
    pub category_id: Option<String>,
    pub user_limit: Option<i32>,
    pub max_bitrate_kbps: Option<i32>,
    pub max_video_quality: Option<String>,
    pub allow_video: Option<bool>,
    pub allow_screen: Option<bool>,
}

#[derive(Deserialize)]
pub struct ChannelOverrideInput {
    pub role_id: String,
    pub allow_view: Option<bool>,
    pub allow_send: Option<bool>,
    #[serde(default)]
    pub allow_connect: Option<bool>,
    #[serde(default)]
    pub allow_speak: Option<bool>,
    #[serde(default)]
    pub allow_video: Option<bool>,
    #[serde(default)]
    pub allow_screen: Option<bool>,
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
    if !is_server_admin(app, v).await {
        return Err(Error::Forbidden);
    }
    app.config
        .matrix_admin_token
        .clone()
        .ok_or(Error::NotFound)
}

/// Raye staff on the account side, or an administrator role on this server.
pub async fn is_server_admin(app: &Shared, v: &crate::auth::Viewer) -> bool {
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
    is_account_admin || is_db_admin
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

async fn primary_room_ids(app: &Shared, token: &str) -> Result<Vec<String>> {
    let root = root_space_id(app, token).await.ok_or(Error::NotFound)?;
    ensure_metadata(app).await;
    let mut rooms: Vec<String> = sqlx::query_scalar("SELECT room_id FROM channel_metadata")
        .fetch_all(&app.db)
        .await?;
    rooms.push(root);
    Ok(rooms)
}

async fn push_tags_all_rooms(app: &Shared, token: &str, roles: &[ServerRole]) {
    let tags = build_tags_json(roles);
    let Ok(rooms) = primary_room_ids(app, token).await else { return };
    let hs = &app.config.matrix_homeserver;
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

    let mut ov_map = load_overrides(&app, None).await?;
    let mut meta_map: HashMap<String, ChannelMeta> =
        load_meta(&app).await?.into_iter().map(|m| (m.room_id.clone(), m)).collect();

    // Load live channels & categories from Tuwunel
    let hs = &app.config.matrix_homeserver;
    let rooms = primary_room_ids(&app, &token).await?;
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
            let meta = meta_map.remove(&rid).unwrap_or_else(|| ChannelMeta::new(&rid, if is_space { "category" } else { "text" }));
            ChannelEntry {
                channel_type: meta.channel_type,
                position: meta.position,
                user_limit: meta.user_limit,
                max_bitrate_kbps: meta.max_bitrate_kbps,
                max_video_quality: meta.max_video_quality,
                allow_video: meta.allow_video,
                allow_screen: meta.allow_screen,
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
    channels.sort_by(|a, b| {
        b.is_space.cmp(&a.is_space).then(a.position.cmp(&b.position)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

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
    push_tags_all_rooms(&app, &token, &roles).await;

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
    push_tags_all_rooms(&app, &token, &roles).await;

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
    push_tags_all_rooms(&app, &token, &roles).await;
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
    // Matrix propagation walks every room (hundreds of homeserver calls): it runs
    // after the answer, so the request never times out behind the proxy while
    // the database change is already done.
    let bg = app.clone();
    let ids = clean_ids.clone();
    tokio::spawn(async move {
        propagate_roles(&bg, &token, account_id, &ids, eff_pl, lp).await;
        bg.hub.to(&account_id, crate::hub::Personal::Event(json!({"type": "channels_updated"})));
        channels_updated(&bg);
    });

    Ok(Json(json!({ "ok": true, "role_ids": clean_ids, "effective_pl": eff_pl })))
}


/// Applies a member's roles in Matrix: power levels everywhere, invites to the
/// private rooms they may now see (admins: all of them, as in Discord), kicks
/// from those they may not, and lifts Matrix bans left over from an old ban.
async fn propagate_roles(app: &Shared, token: &str, account_id: Uuid, clean_ids: &[String], eff_pl: i32, lp: Option<String>) {
    let token = token.to_owned();
    let banned_in_db: bool = sqlx::query_scalar("SELECT coalesce(banned_until > now(), false) FROM members WHERE account_id = $1")
        .bind(account_id)
        .fetch_optional(&app.db)
        .await
        .ok()
        .flatten()
        .unwrap_or(false);
    if let Some(localpart) = lp {
        let uid = format!("@{localpart}:{}", app.config.matrix_domain);
        let hs = &app.config.matrix_homeserver;
        let owner = mx_req(hs, &token, "GET", "/_matrix/client/v3/account/whoami", None)
            .await
            .ok()
            .and_then(|w| w.get("user_id").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        // Private conversations are not channels: never touched by role changes.
        let dms: HashSet<String> = sqlx::query_scalar::<_, String>("SELECT room_id FROM dm_rooms UNION SELECT room_id FROM group_dm_rooms")
            .fetch_all(&app.db)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        let Ok(rooms) = primary_room_ids(app, &token).await else {
            return;
        };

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

        for rid in rooms.into_iter().filter(|id| !dms.contains(id)) {
            let q = pct(&rid);
            if !banned_in_db {
                // Only bans this server made (mirrors of a database ban): a
                // moderator's ban through the staff bot is not ours to lift.
                let banned_here = mx_req(hs, &token, "GET", &format!("/_matrix/client/v3/rooms/{q}/members?membership=ban"), None)
                    .await
                    .ok()
                    .and_then(|m| m.get("chunk").and_then(Value::as_array).cloned())
                    .unwrap_or_default()
                    .iter()
                    .any(|ev| {
                        ev.get("state_key").and_then(Value::as_str) == Some(uid.as_str())
                            && ev.get("sender").and_then(Value::as_str) == Some(owner.as_str())
                    });
                if banned_here {
                    let _ = mx_req(hs, &token, "POST", &format!("/_matrix/client/v3/rooms/{q}/unban"), Some(json!({"user_id": uid, "reason": "No longer banned"}))).await;
                }
            }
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
                        for r_id in clean_ids {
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

}

// --- Channel metadata, voice channels and computed permissions -----------------

/// Matrix `RoomType.Call`: Cinny's `room.isCallRoom()` recognises it.
pub const VOICE_ROOM_TYPE: &str = "org.matrix.msc3417.call";
/// Voice limits mirrored into room state so any client can read them.
pub const CHANNEL_META_EVENT: &str = "com.rayelinux.channel_meta";
pub const VIDEO_QUALITIES: &[&str] = &["480p30", "720p30", "720p60", "1080p30", "1080p60", "1440p60", "4k30", "source"];
/// Metadata older than this is refreshed from Matrix in the background.
const META_REFRESH_SECS: i64 = 120;

#[derive(Clone, Debug, Serialize)]
pub struct ChannelMeta {
    pub room_id: String,
    pub channel_type: String,
    pub name: String,
    pub is_private: bool,
    pub category_id: Option<String>,
    pub position: i32,
    pub user_limit: i32,
    pub max_bitrate_kbps: i32,
    pub max_video_quality: String,
    pub allow_video: bool,
    pub allow_screen: bool,
}

impl ChannelMeta {
    pub fn new(room_id: &str, channel_type: &str) -> Self {
        ChannelMeta {
            room_id: room_id.to_owned(),
            channel_type: channel_type.to_owned(),
            name: String::new(),
            is_private: false,
            category_id: None,
            position: 0,
            user_limit: 0,
            max_bitrate_kbps: 96,
            max_video_quality: "1080p60".into(),
            allow_video: true,
            allow_screen: true,
        }
    }
}

type MetaRow = (String, String, String, bool, Option<String>, i32, i32, i32, String, bool, bool);
const META_COLS: &str = "room_id, channel_type, name, is_private, category_id, position, user_limit, max_bitrate_kbps, max_video_quality, allow_video, allow_screen";

fn meta_of(r: MetaRow) -> ChannelMeta {
    ChannelMeta {
        room_id: r.0,
        channel_type: r.1,
        name: r.2,
        is_private: r.3,
        category_id: r.4,
        position: r.5,
        user_limit: r.6,
        max_bitrate_kbps: r.7,
        max_video_quality: r.8,
        allow_video: r.9,
        allow_screen: r.10,
    }
}

pub async fn load_meta(app: &Shared) -> Result<Vec<ChannelMeta>> {
    let rows: Vec<MetaRow> = sqlx::query_as(&format!("SELECT {META_COLS} FROM channel_metadata ORDER BY position, lower(name)"))
        .fetch_all(&app.db)
        .await?;
    Ok(rows.into_iter().map(meta_of).collect())
}

pub async fn meta_for(app: &Shared, room_id: &str) -> Result<Option<ChannelMeta>> {
    let row: Option<MetaRow> = sqlx::query_as(&format!("SELECT {META_COLS} FROM channel_metadata WHERE room_id = $1"))
        .bind(room_id)
        .fetch_optional(&app.db)
        .await?;
    Ok(row.map(meta_of))
}

pub async fn load_overrides(app: &Shared, room: Option<&str>) -> Result<HashMap<String, Vec<ChannelOverride>>> {
    type Row = (String, String, Option<bool>, Option<bool>, Option<bool>, Option<bool>, Option<bool>, Option<bool>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT room_id, role_id, allow_view, allow_send, allow_connect, allow_speak, allow_video, allow_screen
         FROM channel_overrides WHERE $1::text IS NULL OR room_id = $1",
    )
    .bind(room)
    .fetch_all(&app.db)
    .await?;
    let mut map: HashMap<String, Vec<ChannelOverride>> = HashMap::new();
    for (room_id, role_id, allow_view, allow_send, allow_connect, allow_speak, allow_video, allow_screen) in rows {
        map.entry(room_id.clone()).or_default().push(ChannelOverride {
            room_id,
            role_id,
            allow_view,
            allow_send,
            allow_connect,
            allow_speak,
            allow_video,
            allow_screen,
        });
    }
    Ok(map)
}

/// Who a permission is computed for.
#[derive(Clone, Debug)]
pub struct Subject {
    pub account_id: Uuid,
    pub name: String,
    pub role: String,
    pub badges: Vec<String>,
    pub localpart: Option<String>,
    pub explicit_roles: Vec<String>,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ServerPerms {
    pub is_admin: bool,
    pub can_manage_channels: bool,
    pub can_mute_members: bool,
    pub can_deafen_members: bool,
    pub can_move_members: bool,
    pub can_disconnect_members: bool,
    #[serde(skip)]
    pub role_ids: Vec<String>,
    #[serde(skip)]
    pub flags: HashSet<String>,
    #[serde(skip)]
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ChannelPerms {
    pub can_view: bool,
    pub can_connect: bool,
    pub can_speak: bool,
    pub can_video: bool,
    pub can_screen: bool,
}

pub fn compute_perms(sub: &Subject, roles: &[ServerRole]) -> ServerPerms {
    let mut role_ids = if sub.explicit_roles.is_empty() {
        infer_legacy_role_ids(&sub.role, &sub.badges)
    } else {
        sub.explicit_roles.clone()
    };
    if !role_ids.iter().any(|r| r == "members") {
        role_ids.push("members".into());
    }
    let mut flags = HashSet::new();
    let mut high_role = false;
    for r in roles.iter().filter(|r| role_ids.contains(&r.id)) {
        if let Some(obj) = r.permissions.as_object() {
            for (k, v) in obj {
                if v.as_bool() == Some(true) {
                    flags.insert(k.clone());
                }
            }
        }
        high_role |= r.power_level >= 70;
    }
    let is_admin = sub.role == "staff"
        || sub.role == "admin"
        || sub.badges.iter().any(|b| b == "admin" || b == "raye-team")
        || high_role
        || flags.contains("administrator");
    let muted = sub.muted || role_ids.iter().any(|r| r == "muted");
    let has = |k: &str| is_admin || flags.contains(k);
    ServerPerms {
        is_admin,
        can_manage_channels: has("manage_channels"),
        can_mute_members: has("mute_members"),
        can_deafen_members: has("deafen_members"),
        can_move_members: has("move_members"),
        can_disconnect_members: has("disconnect_members"),
        role_ids,
        flags,
        muted,
    }
}

/// Allow wins over deny across the member's roles, as in Discord; no
/// override for any of them leaves the role-level permission in place.
fn override_for(p: &ServerPerms, ovs: &[ChannelOverride], pick: fn(&ChannelOverride) -> Option<bool>) -> Option<bool> {
    let mut deny = false;
    for o in ovs.iter().filter(|o| p.role_ids.contains(&o.role_id)) {
        match pick(o) {
            Some(true) => return Some(true),
            Some(false) => deny = true,
            None => {}
        }
    }
    deny.then_some(false)
}

pub fn channel_perms(p: &ServerPerms, meta: &ChannelMeta, ovs: &[ChannelOverride]) -> ChannelPerms {
    let ov = |pick: fn(&ChannelOverride) -> Option<bool>| override_for(p, ovs, pick);
    let can_view = p.is_admin
        || if meta.is_private { ov(|o| o.allow_view) == Some(true) } else { ov(|o| o.allow_view) != Some(false) };
    let flag = |k: &str| p.flags.contains(k);
    let can_connect = meta.channel_type == "voice"
        && can_view
        && (p.is_admin || ov(|o| o.allow_connect).unwrap_or(flag("connect_voice")));
    let can_speak = can_connect && !p.muted && (p.is_admin || ov(|o| o.allow_speak).unwrap_or(flag("speak_voice")));
    let can_video = can_connect
        && meta.allow_video
        && !p.muted
        && (p.is_admin || ov(|o| o.allow_video).unwrap_or(flag("stream_video")));
    let can_screen = can_connect
        && meta.allow_screen
        && !p.muted
        && (p.is_admin || ov(|o| o.allow_screen).unwrap_or(flag("share_screen")));
    ChannelPerms { can_view, can_connect, can_speak, can_video, can_screen }
}

type SubjectRow = (Uuid, String, String, Vec<String>, Option<String>, bool);

async fn subjects(app: &Shared, only: Option<Uuid>) -> Result<Vec<Subject>> {
    let rows: Vec<SubjectRow> = sqlx::query_as(
        "SELECT m.account_id, m.name, m.role, m.badges, u.localpart, coalesce(m.muted_until > now(), false)
         FROM members m LEFT JOIN matrix_users u ON u.account_id = m.account_id
         WHERE ($1::uuid IS NULL OR m.account_id = $1) AND (m.banned_until IS NULL OR m.banned_until <= now())",
    )
    .bind(only)
    .fetch_all(&app.db)
    .await?;
    let mr: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT account_id, role_id FROM member_roles WHERE $1::uuid IS NULL OR account_id = $1")
            .bind(only)
            .fetch_all(&app.db)
            .await?;
    let mut mr_map: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (a, r) in mr {
        mr_map.entry(a).or_default().push(r);
    }
    Ok(rows
        .into_iter()
        .map(|(account_id, name, role, badges, localpart, muted)| Subject {
            explicit_roles: mr_map.remove(&account_id).unwrap_or_default(),
            account_id,
            name,
            role,
            badges,
            localpart,
            muted,
        })
        .collect())
}

pub async fn perms_of(app: &Shared, account_id: Uuid) -> Result<(Subject, ServerPerms)> {
    let sub = subjects(app, Some(account_id)).await?.pop().ok_or(Error::Forbidden)?;
    let roles = load_roles(app).await?;
    let p = compute_perms(&sub, &roles);
    Ok((sub, p))
}

/// Every member allowed to see a channel (for private live events and invites).
pub async fn audience_of(app: &Shared, meta: &ChannelMeta) -> Result<Vec<Subject>> {
    let roles = load_roles(app).await?;
    let ovs = load_overrides(app, Some(&meta.room_id)).await?.remove(&meta.room_id).unwrap_or_default();
    Ok(subjects(app, None)
        .await?
        .into_iter()
        .filter(|s| channel_perms(&compute_perms(s, &roles), meta, &ovs).can_view)
        .collect())
}

async fn require_channel_manager(app: &Shared, v: &crate::auth::Viewer) -> Result<String> {
    let (_, p) = perms_of(app, v.account_id).await?;
    if !p.can_manage_channels {
        return Err(Error::Forbidden);
    }
    app.config.matrix_admin_token.clone().ok_or(Error::NotFound)
}

fn channels_updated(app: &Shared) {
    app.hub.everyone(json!({"type": "channels_updated"}));
}

async fn root_space_id(app: &Shared, token: &str) -> Option<String> {
    let alias = format!("#raye-linux:{}", app.config.matrix_domain);
    mx_req(&app.config.matrix_homeserver, token, "GET", &format!("/_matrix/client/v3/directory/room/{}", pct(&alias)), None)
        .await
        .ok()
        .and_then(|v| v.get("room_id").and_then(Value::as_str).map(str::to_owned))
}

/// Re-reads the space hierarchy from Matrix into `channel_metadata`. Limits set
/// in the database are kept; a new row takes them from the room's
/// `com.rayelinux.channel_meta` state (provisioned voice channels).
pub async fn refresh_metadata(app: &Shared, token: &str) -> Result<()> {
    let hs = &app.config.matrix_homeserver;
    let Some(root) = root_space_id(app, token).await else { return Ok(()) };
    struct Seen {
        kind: &'static str,
        name: String,
        private: bool,
        meta: Value,
    }
    let mut seen: HashMap<String, Seen> = HashMap::new();
    let mut children: HashMap<String, Vec<(String, i32)>> = HashMap::new();
    for rid in list_community_rooms(hs, token).await {
        let Ok(Value::Array(events)) = mx_req(hs, token, "GET", &format!("/_matrix/client/v3/rooms/{}/state", pct(&rid)), None).await else {
            continue;
        };
        let mut s = Seen { kind: "text", name: String::new(), private: true, meta: Value::Null };
        for ev in &events {
            let content = ev.get("content").unwrap_or(&Value::Null);
            match ev.get("type").and_then(Value::as_str).unwrap_or("") {
                "m.room.create" => match content.get("type").and_then(Value::as_str) {
                    Some("m.space") => s.kind = "category",
                    Some(VOICE_ROOM_TYPE) => s.kind = "voice",
                    _ => {}
                },
                "m.room.name" => s.name = content.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
                "m.room.join_rules" => s.private = content.get("join_rule").and_then(Value::as_str) != Some("public"),
                CHANNEL_META_EVENT => s.meta = content.clone(),
                "m.space.child" => {
                    if let (Some(child), Some(_)) = (ev.get("state_key").and_then(Value::as_str), content.get("via")) {
                        let order = content.get("order").and_then(Value::as_str).and_then(|o| o.parse().ok()).unwrap_or(9999);
                        children.entry(rid.clone()).or_default().push((child.to_owned(), order));
                    }
                }
                _ => {}
            }
        }
        seen.insert(rid, s);
    }
    // Root -> categories -> channels; channels may also sit directly under the root.
    let mut placed: Vec<(String, Option<String>, i32)> = vec![];
    for (child, order) in children.get(&root).cloned().unwrap_or_default() {
        let Some(s) = seen.get(&child) else { continue };
        if s.kind == "category" {
            placed.push((child.clone(), None, order));
            for (grand, o) in children.get(&child).cloned().unwrap_or_default() {
                if seen.get(&grand).is_some_and(|g| g.kind != "category") {
                    placed.push((grand, Some(child.clone()), o));
                }
            }
        } else {
            placed.push((child, None, order));
        }
    }
    let mut tx = app.db.begin().await?;
    let keep: Vec<String> = placed.iter().map(|(r, _, _)| r.clone()).collect();
    for (rid, cat, pos) in &placed {
        let s = &seen[rid];
        let m = &s.meta;
        let int = |k: &str, d: i64, lo: i64, hi: i64| m.get(k).and_then(Value::as_i64).unwrap_or(d).clamp(lo, hi) as i32;
        let quality = m
            .get("max_video_quality")
            .and_then(Value::as_str)
            .filter(|q| VIDEO_QUALITIES.contains(q))
            .unwrap_or("1080p60");
        sqlx::query(
            "INSERT INTO channel_metadata (room_id, channel_type, name, is_private, category_id, position,
                                           user_limit, max_bitrate_kbps, max_video_quality, allow_video, allow_screen)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
             ON CONFLICT (room_id) DO UPDATE SET channel_type = EXCLUDED.channel_type, name = EXCLUDED.name,
                 is_private = EXCLUDED.is_private, category_id = EXCLUDED.category_id, position = EXCLUDED.position,
                 updated_at = now()",
        )
        .bind(rid)
        .bind(s.kind)
        .bind(&s.name)
        .bind(s.private)
        .bind(cat)
        .bind(pos)
        .bind(int("user_limit", 0, 0, 99))
        .bind(int("max_bitrate_kbps", 96, 16, 512))
        .bind(quality)
        .bind(m.get("allow_video").and_then(Value::as_bool).unwrap_or(true))
        .bind(m.get("allow_screen").and_then(Value::as_bool).unwrap_or(true))
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("DELETE FROM channel_metadata WHERE NOT (room_id = ANY($1))").bind(&keep).execute(&mut *tx).await?;
    tx.commit().await?;
    app.meta_refreshed_at.store(time::OffsetDateTime::now_utc().unix_timestamp(), std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Refreshes in the background when stale; waits for it when nothing is known yet.
pub async fn ensure_metadata(app: &Shared) {
    use std::sync::atomic::Ordering::Relaxed;
    static FIRST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Some(token) = app.config.matrix_admin_token.clone() else { return };
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let last = app.meta_refreshed_at.load(Relaxed);
    if now - last < META_REFRESH_SECS {
        return;
    }
    if last == 0 {
        // Nothing known yet: everyone waits for the one first refresh, otherwise
        // concurrent requests would read an empty table and refuse valid joins.
        let _first = FIRST.lock().await;
        if app.meta_refreshed_at.load(Relaxed) != 0 {
            return;
        }
        if let Err(e) = refresh_metadata(app, &token).await {
            tracing::warn!(?e, "channel metadata refresh failed");
        }
    } else {
        // Claim the refresh so concurrent requests do not start their own.
        app.meta_refreshed_at.store(now, Relaxed);
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(e) = refresh_metadata(&app, &token).await {
                tracing::warn!(?e, "channel metadata refresh failed");
            }
        });
    }
}

/// `GET /api/channels/meta`: the channels this member may see, with their own permissions.
pub async fn channels_meta(State(app): State<Shared>, Member(v): Member) -> Result<Json<Value>> {
    ensure_metadata(&app).await;
    let (_, p) = perms_of(&app, v.account_id).await?;
    let mut ovs = load_overrides(&app, None).await?;
    let channels: Vec<Value> = load_meta(&app)
        .await?
        .into_iter()
        .filter_map(|m| {
            let cp = channel_perms(&p, &m, &ovs.remove(&m.room_id).unwrap_or_default());
            // Categories carry no secrets of their own but private ones are hidden too.
            (cp.can_view || (m.channel_type == "category" && !m.is_private)).then(|| {
                let mut j = serde_json::to_value(&m).unwrap_or_default();
                j["perms"] = serde_json::to_value(cp).unwrap_or_default();
                j
            })
        })
        .collect();
    Ok(Json(json!({ "permissions": p, "channels": channels })))
}

/// Invites everyone allowed into a private room and removes who no longer is.
async fn reconcile_private(app: &Shared, token: &str, meta: &ChannelMeta) {
    if !meta.is_private {
        return;
    }
    let hs = &app.config.matrix_homeserver;
    let domain = &app.config.matrix_domain;
    let Ok(allowed) = audience_of(app, meta).await else { return };
    let allowed: HashSet<String> =
        allowed.into_iter().filter_map(|s| s.localpart.map(|l| format!("@{l}:{domain}"))).collect();
    let q = pct(&meta.room_id);
    let joined: HashSet<String> = mx_req(hs, token, "GET", &format!("/_matrix/client/v3/rooms/{q}/joined_members"), None)
        .await
        .ok()
        .and_then(|j| j.get("joined").and_then(Value::as_object).map(|m| m.keys().cloned().collect()))
        .unwrap_or_default();
    let owner_localpart: Option<String> = if let Some(id) = app.config.platform_owner_id {
        sqlx::query_scalar("SELECT localpart FROM matrix_users WHERE account_id = $1").bind(id).fetch_optional(&app.db).await.unwrap_or(None)
    } else { None };
    let known: Vec<(String,)> = sqlx::query_as("SELECT localpart FROM matrix_users").fetch_all(&app.db).await.unwrap_or_default();
    for (lp,) in known {
        let uid = format!("@{lp}:{domain}");
        if allowed.contains(&uid) && !joined.contains(&uid) {
            let _ = mx_req(hs, token, "POST", &format!("/_matrix/client/v3/rooms/{q}/invite"), Some(json!({"user_id": uid}))).await;
        } else if !allowed.contains(&uid) && joined.contains(&uid) && owner_localpart.as_deref() != Some(lp.as_str()) {
            let _ = mx_req(hs, token, "POST", &format!("/_matrix/client/v3/rooms/{q}/kick"), Some(json!({"user_id": uid, "reason": "Channel permissions updated"}))).await;
        }
    }
}

async fn set_child(app: &Shared, token: &str, parent: &str, child: &str, order: i32, suggested: bool) {
    let path = format!("/_matrix/client/v3/rooms/{}/state/m.space.child/{}", pct(parent), pct(child));
    let body = json!({ "via": [app.config.matrix_domain], "order": format!("{:04}", order.clamp(0, 9999)), "suggested": suggested });
    let _ = mx_req(&app.config.matrix_homeserver, token, "PUT", &path, Some(body)).await;
}

async fn unset_child(app: &Shared, token: &str, parent: &str, child: &str) {
    let path = format!("/_matrix/client/v3/rooms/{}/state/m.space.child/{}", pct(parent), pct(child));
    let _ = mx_req(&app.config.matrix_homeserver, token, "PUT", &path, Some(json!({}))).await;
}

async fn next_position(app: &Shared, category: Option<&str>) -> i32 {
    sqlx::query_scalar::<_, Option<i32>>(
        "SELECT max(position) FROM channel_metadata WHERE category_id IS NOT DISTINCT FROM $1 AND channel_type <> 'category'",
    )
    .bind(category)
    .fetch_one(&app.db)
    .await
    .ok()
    .flatten()
    .map_or(0, |p| p + 1)
}

/// Creates a room under an alias, adding -2, -3... when the alias is taken.
async fn create_with_alias(app: &Shared, token: &str, base_alias: &str, mut body: Value) -> Result<String> {
    let hs = &app.config.matrix_homeserver;
    for n in 0..6 {
        let alias = if n == 0 { base_alias.to_owned() } else { format!("{base_alias}-{}", n + 1) };
        body["room_alias_name"] = json!(alias);
        match mx_req(hs, token, "POST", "/_matrix/client/v3/createRoom", Some(body.clone())).await {
            Ok(v) => {
                return v.get("room_id").and_then(Value::as_str).map(str::to_owned).ok_or(Error::Bad("create_channel_failed"));
            }
            Err(e) if e.contains("M_ROOM_IN_USE") || e.contains("in use") || e.contains("exists") => continue,
            Err(e) => {
                tracing::warn!(error = %e, "createRoom failed");
                return Err(Error::Bad("create_channel_failed"));
            }
        }
    }
    Err(Error::Conflict("alias_taken"))
}

fn quality_ok(q: &str) -> bool {
    VIDEO_QUALITIES.contains(&q)
}

pub async fn create_category(State(app): State<Shared>, Member(v): Member, Json(req): Json<CreateCategoryReq>) -> Result<Json<Value>> {
    let token = require_channel_manager(&app, &v).await?;
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(Error::Bad("invalid_name"));
    }
    let tags = build_tags_json(&load_roles(&app).await?);
    let room_id = create_with_alias(
        &app,
        &token,
        &format!("cat-{}", slugify(name)),
        json!({
            "name": name,
            "preset": if req.private { "private_chat" } else { "public_chat" },
            "visibility": if req.private { "private" } else { "public" },
            "creation_content": { "type": "m.space" },
            "initial_state": [{ "type": "in.cinny.room.power_level_tags", "state_key": "", "content": tags }]
        }),
    )
    .await?;
    let position: i32 = sqlx::query_scalar::<_, Option<i32>>("SELECT max(position) FROM channel_metadata WHERE channel_type = 'category'")
        .fetch_one(&app.db)
        .await?
        .map_or(0, |p| p + 1);
    if let Some(root) = root_space_id(&app, &token).await {
        set_child(&app, &token, &root, &room_id, position, !req.private).await;
    }
    sqlx::query(
        "INSERT INTO channel_metadata (room_id, channel_type, name, is_private, position) VALUES ($1, 'category', $2, $3, $4)
         ON CONFLICT (room_id) DO NOTHING",
    )
    .bind(&room_id)
    .bind(name)
    .bind(req.private)
    .bind(position)
    .execute(&app.db)
    .await?;
    channels_updated(&app);
    Ok(Json(json!({ "ok": true, "room_id": room_id, "name": name })))
}

#[derive(Deserialize)]
pub struct UpdateCategoryReq {
    pub name: Option<String>,
    pub private: Option<bool>,
    pub position: Option<i32>,
}

pub async fn update_category(
    State(app): State<Shared>,
    Member(v): Member,
    Path(room_id): Path<String>,
    Json(req): Json<UpdateCategoryReq>,
) -> Result<Json<Value>> {
    let token = require_channel_manager(&app, &v).await?;
    let meta = meta_for(&app, &room_id).await?.filter(|m| m.channel_type == "category").ok_or(Error::NotFound)?;
    let hs = &app.config.matrix_homeserver;
    let q = pct(&room_id);
    let mut name = meta.name.clone();
    if let Some(n) = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if n.chars().count() > 60 {
            return Err(Error::Bad("invalid_name"));
        }
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.name"), Some(json!({"name": n}))).await;
        name = n.to_owned();
    }
    let private = req.private.unwrap_or(meta.is_private);
    if req.private.is_some() {
        let jr = if private { "invite" } else { "public" };
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.join_rules"), Some(json!({"join_rule": jr}))).await;
    }
    let position = req.position.unwrap_or(meta.position).clamp(0, 9999);
    if let Some(root) = root_space_id(&app, &token).await {
        set_child(&app, &token, &root, &room_id, position, !private).await;
    }
    sqlx::query("UPDATE channel_metadata SET name = $2, is_private = $3, position = $4, updated_at = now() WHERE room_id = $1")
        .bind(&room_id)
        .bind(&name)
        .bind(private)
        .bind(position)
        .execute(&app.db)
        .await?;
    channels_updated(&app);
    Ok(Json(json!({ "ok": true })))
}

/// Deleting a category keeps its channels: they move to the top level, as in Discord.
pub async fn delete_category(State(app): State<Shared>, Member(v): Member, Path(room_id): Path<String>) -> Result<Json<Value>> {
    let token = require_channel_manager(&app, &v).await?;
    meta_for(&app, &room_id).await?.filter(|m| m.channel_type == "category").ok_or(Error::NotFound)?;
    let root = root_space_id(&app, &token).await.ok_or(Error::NotFound)?;
    let kids: Vec<(String, i32, bool)> =
        sqlx::query_as("SELECT room_id, position, is_private FROM channel_metadata WHERE category_id = $1 ORDER BY position")
            .bind(&room_id)
            .fetch_all(&app.db)
            .await?;
    let base = next_position(&app, None).await;
    for (i, (kid, _, private)) in kids.iter().enumerate() {
        let pos = base + i as i32;
        set_child(&app, &token, &root, kid, pos, !private).await;
        unset_child(&app, &token, &room_id, kid).await;
        sqlx::query("UPDATE channel_metadata SET category_id = NULL, position = $2, updated_at = now() WHERE room_id = $1")
            .bind(kid)
            .bind(pos)
            .execute(&app.db)
            .await?;
    }
    unset_child(&app, &token, &root, &room_id).await;
    sqlx::query("DELETE FROM channel_metadata WHERE room_id = $1").bind(&room_id).execute(&app.db).await?;
    channels_updated(&app);
    Ok(Json(json!({ "ok": true, "moved": kids.len() })))
}

async fn save_overrides(app: &Shared, room_id: &str, overrides: &[ChannelOverrideInput]) -> Result<()> {
    let mut tx = app.db.begin().await?;
    sqlx::query("DELETE FROM channel_overrides WHERE room_id = $1").bind(room_id).execute(&mut *tx).await?;
    for ov in overrides {
        let any = [ov.allow_view, ov.allow_send, ov.allow_connect, ov.allow_speak, ov.allow_video, ov.allow_screen]
            .iter()
            .any(Option::is_some);
        if any {
            sqlx::query(
                "INSERT INTO channel_overrides (room_id, role_id, allow_view, allow_send, allow_connect, allow_speak, allow_video, allow_screen)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT (room_id, role_id) DO UPDATE SET allow_view = EXCLUDED.allow_view, allow_send = EXCLUDED.allow_send,
                     allow_connect = EXCLUDED.allow_connect, allow_speak = EXCLUDED.allow_speak,
                     allow_video = EXCLUDED.allow_video, allow_screen = EXCLUDED.allow_screen",
            )
            .bind(room_id)
            .bind(&ov.role_id)
            .bind(ov.allow_view)
            .bind(ov.allow_send)
            .bind(ov.allow_connect)
            .bind(ov.allow_speak)
            .bind(ov.allow_video)
            .bind(ov.allow_screen)
            .execute(&mut *tx)
            .await
            .map_err(|_| Error::Bad("unknown_role"))?;
        }
    }
    tx.commit().await?;
    Ok(())
}

fn meta_state(m: &ChannelMeta) -> Value {
    json!({
        "channel_type": m.channel_type,
        "user_limit": m.user_limit,
        "max_bitrate_kbps": m.max_bitrate_kbps,
        "max_video_quality": m.max_video_quality,
        "allow_video": m.allow_video,
        "allow_screen": m.allow_screen,
    })
}

pub async fn create_channel(State(app): State<Shared>, Member(v): Member, Json(req): Json<CreateChannelReq>) -> Result<Json<Value>> {
    let token = require_channel_manager(&app, &v).await?;
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(Error::Bad("invalid_name"));
    }
    let voice = match req.channel_type.as_deref().unwrap_or("text") {
        "text" => false,
        "voice" => true,
        _ => return Err(Error::Bad("invalid_channel_type")),
    };
    let mut meta = ChannelMeta::new("", if voice { "voice" } else { "text" });
    meta.name = name.to_owned();
    meta.is_private = req.private;
    meta.user_limit = req.user_limit.unwrap_or(0);
    meta.max_bitrate_kbps = req.max_bitrate_kbps.unwrap_or(96);
    if let Some(q) = req.max_video_quality.as_deref() {
        meta.max_video_quality = q.to_owned();
    }
    if !(0..=99).contains(&meta.user_limit) || !(16..=512).contains(&meta.max_bitrate_kbps) || !quality_ok(&meta.max_video_quality) {
        return Err(Error::Bad("invalid_voice_limits"));
    }
    let root = root_space_id(&app, &token).await;
    let category = match req.category_id.filter(|s| !s.is_empty()) {
        Some(c) if Some(&c) == root.as_ref() => None,
        Some(c) => {
            meta_for(&app, &c).await?.filter(|m| m.channel_type == "category").ok_or(Error::Bad("unknown_category"))?;
            Some(c)
        }
        None => None,
    };
    meta.category_id = category.clone();
    meta.position = next_position(&app, category.as_deref()).await;

    let tags = build_tags_json(&load_roles(&app).await?);
    let mut initial_state = vec![json!({ "type": "in.cinny.room.power_level_tags", "state_key": "", "content": tags })];
    let mut body = json!({
        "name": name,
        "topic": req.topic.trim(),
        "preset": if req.private { "private_chat" } else { "public_chat" },
        "visibility": if req.private { "private" } else { "public" },
        "power_level_content_override": {
            "events_default": req.events_default,
            "invite": 50, "kick": 50, "ban": 50, "redact": 50, "state_default": 50,
        },
    });
    // Voice channels and text channels never share an alias: #general vs #voice-general.
    let alias = if voice {
        body["creation_content"] = json!({ "type": VOICE_ROOM_TYPE });
        initial_state.push(json!({ "type": CHANNEL_META_EVENT, "state_key": "", "content": meta_state(&meta) }));
        format!("voice-{}", slugify(name))
    } else {
        slugify(name)
    };
    body["initial_state"] = Value::Array(initial_state);
    let room_id = create_with_alias(&app, &token, &alias, body).await?;
    meta.room_id = room_id.clone();

    let parent = category.clone().or(root);
    if let Some(pid) = parent {
        set_child(&app, &token, &pid, &room_id, meta.position, !req.private).await;
    }
    sqlx::query(
        "INSERT INTO channel_metadata (room_id, channel_type, name, is_private, category_id, position, user_limit,
                                       max_bitrate_kbps, max_video_quality, allow_video, allow_screen)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(&meta.room_id)
    .bind(&meta.channel_type)
    .bind(&meta.name)
    .bind(meta.is_private)
    .bind(&meta.category_id)
    .bind(meta.position)
    .bind(meta.user_limit)
    .bind(meta.max_bitrate_kbps)
    .bind(&meta.max_video_quality)
    .bind(meta.allow_video)
    .bind(meta.allow_screen)
    .execute(&app.db)
    .await?;
    let ovs: Vec<ChannelOverrideInput> = req
        .view_role_ids
        .iter()
        .map(|r| ChannelOverrideInput {
            role_id: r.clone(),
            allow_view: Some(true),
            allow_send: None,
            allow_connect: None,
            allow_speak: None,
            allow_video: None,
            allow_screen: None,
        })
        .collect();
    save_overrides(&app, &room_id, &ovs).await?;

    let hs = &app.config.matrix_homeserver;
    let domain = &app.config.matrix_domain;
    for bot in [format!("@raye-staff:{domain}"), format!("@raye-assistant:{domain}")] {
        let _ = mx_req(hs, &token, "POST", &format!("/_matrix/client/v3/rooms/{}/invite", pct(&room_id)), Some(json!({"user_id": bot}))).await;
    }
    reconcile_private(&app, &token, &meta).await;
    channels_updated(&app);
    Ok(Json(json!({ "ok": true, "room_id": room_id, "name": name, "channel_type": meta.channel_type, "position": meta.position })))
}

pub async fn update_channel(
    State(app): State<Shared>,
    Member(v): Member,
    Path(room_id): Path<String>,
    Json(req): Json<UpdateChannelReq>,
) -> Result<Json<Value>> {
    let token = require_channel_manager(&app, &v).await?;
    ensure_metadata(&app).await;
    let mut meta = meta_for(&app, &room_id).await?.filter(|m| m.channel_type != "category").ok_or(Error::NotFound)?;
    let hs = &app.config.matrix_homeserver;
    let q = pct(&room_id);
    let root = root_space_id(&app, &token).await;

    if let Some(name) = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if name.chars().count() > 60 {
            return Err(Error::Bad("invalid_name"));
        }
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.name"), Some(json!({"name": name}))).await;
        meta.name = name.to_owned();
    }
    if let Some(topic) = req.topic.as_deref() {
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.topic"), Some(json!({"topic": topic.trim()}))).await;
    }
    if let Some(private) = req.private {
        let jr = if private { "invite" } else { "public" };
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.join_rules"), Some(json!({"join_rule": jr}))).await;
        meta.is_private = private;
    }
    if let Some(ev_def) = req.events_default {
        if let Ok(mut pl) = mx_req(hs, &token, "GET", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.power_levels"), None).await {
            if let Some(obj) = pl.as_object_mut() {
                obj.insert("events_default".to_owned(), json!(ev_def));
                let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/m.room.power_levels"), Some(pl)).await;
            }
        }
    }
    if let Some(l) = req.user_limit {
        meta.user_limit = l;
    }
    if let Some(b) = req.max_bitrate_kbps {
        meta.max_bitrate_kbps = b;
    }
    if let Some(q) = req.max_video_quality.clone() {
        meta.max_video_quality = q;
    }
    if let Some(a) = req.allow_video {
        meta.allow_video = a;
    }
    if let Some(a) = req.allow_screen {
        meta.allow_screen = a;
    }
    if !(0..=99).contains(&meta.user_limit) || !(16..=512).contains(&meta.max_bitrate_kbps) || !quality_ok(&meta.max_video_quality) {
        return Err(Error::Bad("invalid_voice_limits"));
    }
    if let Some(cat) = req.category_id.as_deref() {
        let target = if cat.is_empty() || Some(cat) == root.as_deref() {
            None
        } else {
            meta_for(&app, cat).await?.filter(|m| m.channel_type == "category").ok_or(Error::Bad("unknown_category"))?;
            Some(cat.to_owned())
        };
        if target != meta.category_id {
            let old_parent = meta.category_id.clone().or(root.clone());
            meta.position = next_position(&app, target.as_deref()).await;
            if let Some(np) = target.clone().or(root.clone()) {
                set_child(&app, &token, &np, &room_id, meta.position, !meta.is_private).await;
            }
            if let Some(op) = old_parent {
                unset_child(&app, &token, &op, &room_id).await;
            }
            meta.category_id = target;
        }
    }
    if meta.channel_type == "voice" {
        let _ = mx_req(hs, &token, "PUT", &format!("/_matrix/client/v3/rooms/{q}/state/{CHANNEL_META_EVENT}"), Some(meta_state(&meta))).await;
    }
    sqlx::query(
        "UPDATE channel_metadata SET name = $2, is_private = $3, category_id = $4, position = $5, user_limit = $6,
             max_bitrate_kbps = $7, max_video_quality = $8, allow_video = $9, allow_screen = $10, updated_at = now()
         WHERE room_id = $1",
    )
    .bind(&room_id)
    .bind(&meta.name)
    .bind(meta.is_private)
    .bind(&meta.category_id)
    .bind(meta.position)
    .bind(meta.user_limit)
    .bind(meta.max_bitrate_kbps)
    .bind(&meta.max_video_quality)
    .bind(meta.allow_video)
    .bind(meta.allow_screen)
    .execute(&app.db)
    .await?;
    if let Some(overrides) = req.overrides.as_deref() {
        save_overrides(&app, &room_id, overrides).await?;
    }
    if req.private.is_some() || req.overrides.is_some() {
        reconcile_private(&app, &token, &meta).await;
    }
    channels_updated(&app);
    Ok(Json(json!({ "ok": true, "channel": meta })))
}

pub async fn delete_channel(State(app): State<Shared>, Member(v): Member, Path(room_id): Path<String>) -> Result<Json<Value>> {
    let token = require_channel_manager(&app, &v).await?;
    let root = root_space_id(&app, &token).await.ok_or(Error::NotFound)?;
    ensure_metadata(&app).await;
    meta_for(&app, &room_id)
        .await?
        .filter(|meta| meta.channel_type != "category")
        .ok_or(Error::NotFound)?;
    let mut parents: Vec<String> = sqlx::query_scalar(
        "SELECT room_id FROM channel_metadata WHERE channel_type = 'category'",
    )
    .fetch_all(&app.db)
    .await?;
    parents.push(root);
    let hs = &app.config.matrix_homeserver;
    for rid in parents {
        let path = format!("/_matrix/client/v3/rooms/{}/state/m.space.child/{}", pct(&rid), pct(&room_id));
        if mx_req(hs, &token, "GET", &path, None).await.is_ok() {
            let _ = mx_req(hs, &token, "PUT", &path, Some(json!({}))).await;
        }
    }
    sqlx::query("DELETE FROM channel_overrides WHERE room_id = $1").bind(&room_id).execute(&app.db).await?;
    sqlx::query("DELETE FROM channel_metadata WHERE room_id = $1").bind(&room_id).execute(&app.db).await?;
    channels_updated(&app);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ReorderItem {
    pub room_id: String,
    /// None or "" for the top level.
    pub category_id: Option<String>,
    pub position: i32,
}

#[derive(Deserialize)]
pub struct ReorderReq {
    pub items: Vec<ReorderItem>,
}

/// `POST /api/server/channels/reorder`: drag and drop within and across categories.
pub async fn reorder_channels(State(app): State<Shared>, Member(v): Member, Json(req): Json<ReorderReq>) -> Result<Json<Value>> {
    let token = require_channel_manager(&app, &v).await?;
    if req.items.is_empty() || req.items.len() > 200 {
        return Err(Error::Bad("invalid_items"));
    }
    let root = root_space_id(&app, &token).await;
    let known: HashMap<String, ChannelMeta> = load_meta(&app).await?.into_iter().map(|m| (m.room_id.clone(), m)).collect();
    // Validate everything before touching anything.
    for it in &req.items {
        let m = known.get(&it.room_id).ok_or(Error::Bad("unknown_channel"))?;
        if !(0..=9999).contains(&it.position) {
            return Err(Error::Bad("invalid_position"));
        }
        let target = it.category_id.as_deref().filter(|c| !c.is_empty() && Some(*c) != root.as_deref());
        if m.channel_type == "category" && target.is_some() {
            return Err(Error::Bad("category_in_category"));
        }
        if let Some(c) = target {
            if known.get(c).map(|k| k.channel_type.as_str()) != Some("category") {
                return Err(Error::Bad("unknown_category"));
            }
        }
    }
    for it in &req.items {
        let m = &known[&it.room_id];
        let target = it.category_id.clone().filter(|c| !c.is_empty() && Some(c) != root.as_ref());
        if let Some(parent) = target.clone().or(root.clone()) {
            set_child(&app, &token, &parent, &it.room_id, it.position, !m.is_private).await;
        }
        if m.category_id != target {
            if let Some(old) = m.category_id.clone().or(root.clone()) {
                unset_child(&app, &token, &old, &it.room_id).await;
            }
        }
        sqlx::query("UPDATE channel_metadata SET category_id = $2, position = $3, updated_at = now() WHERE room_id = $1")
            .bind(&it.room_id)
            .bind(&target)
            .bind(it.position)
            .execute(&app.db)
            .await?;
    }
    channels_updated(&app);
    Ok(Json(json!({ "ok": true, "updated": req.items.len() })))
}

#[cfg(test)]
mod perm_tests {
    use super::*;

    fn roles() -> Vec<ServerRole> {
        let r = |id: &str, pl: i32, p: Value| ServerRole { id: id.into(), name: id.into(), color: String::new(), power_level: pl, permissions: p, is_system: true };
        vec![
            r("admin", 70, json!({"administrator": true})),
            r("moderator", 50, json!({"mute_members": true, "move_members": true})),
            r("beta-tester", 15, json!({})),
            r("members", 0, json!({"connect_voice": true, "speak_voice": true, "stream_video": true, "share_screen": true})),
            r("muted", -1, json!({"connect_voice": false})),
        ]
    }

    fn who(roles: &[&str]) -> Subject {
        Subject {
            account_id: Uuid::nil(),
            name: "x".into(),
            role: "member".into(),
            badges: vec![],
            localpart: Some("raye-x".into()),
            explicit_roles: roles.iter().map(|s| s.to_string()).collect(),
            muted: false,
        }
    }

    fn voice(private: bool) -> ChannelMeta {
        ChannelMeta { is_private: private, ..ChannelMeta::new("!v", "voice") }
    }

    fn ov(role: &str, f: impl FnOnce(&mut ChannelOverride)) -> ChannelOverride {
        let mut o = ChannelOverride {
            room_id: "!v".into(),
            role_id: role.into(),
            allow_view: None,
            allow_send: None,
            allow_connect: None,
            allow_speak: None,
            allow_video: None,
            allow_screen: None,
        };
        f(&mut o);
        o
    }

    #[test]
    fn members_join_public_voice_but_not_private() {
        let p = compute_perms(&who(&[]), &roles());
        assert!(!p.is_admin && !p.can_mute_members);
        assert!(channel_perms(&p, &voice(false), &[]).can_connect);
        assert_eq!(channel_perms(&p, &voice(true), &[]), ChannelPerms::default());
        let text = channel_perms(&p, &ChannelMeta::new("!t", "text"), &[]);
        assert!(text.can_view && !text.can_connect);
    }

    #[test]
    fn overrides_grant_and_deny_per_role() {
        let beta = compute_perms(&who(&["beta-tester"]), &roles());
        let ovs = [ov("beta-tester", |o| o.allow_view = Some(true))];
        assert!(channel_perms(&beta, &voice(true), &ovs).can_connect);
        let deny = [ov("members", |o| { o.allow_speak = Some(false); o.allow_screen = Some(false) })];
        let c = channel_perms(&beta, &voice(false), &deny);
        assert!(c.can_connect && !c.can_speak && !c.can_screen && c.can_video);
        // Allow on one role wins over deny on another.
        let both = [ov("members", |o| o.allow_speak = Some(false)), ov("beta-tester", |o| o.allow_speak = Some(true))];
        assert!(channel_perms(&beta, &voice(false), &both).can_speak);
        let hidden = [ov("members", |o| o.allow_view = Some(false))];
        assert!(!channel_perms(&beta, &voice(false), &hidden).can_view);
    }

    #[test]
    fn muted_cannot_speak_and_admins_see_everything() {
        let m = compute_perms(&who(&["muted"]), &roles());
        let c = channel_perms(&m, &voice(false), &[]);
        assert!(c.can_connect && !c.can_speak && !c.can_video);
        let a = compute_perms(&who(&["admin"]), &roles());
        assert!(a.is_admin && a.can_disconnect_members && a.can_manage_channels);
        let no_video = ChannelMeta { allow_video: false, ..voice(true) };
        let c = channel_perms(&a, &no_video, &[ov("members", |o| o.allow_view = Some(false))]);
        assert!(c.can_connect && c.can_speak && !c.can_video, "channel limits apply to admins too");
        let moder = compute_perms(&who(&["moderator"]), &roles());
        assert!(moder.can_mute_members && moder.can_move_members && !moder.can_disconnect_members);
    }
}
