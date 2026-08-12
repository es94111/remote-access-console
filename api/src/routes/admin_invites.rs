//! 管理端點 — 使用者邀請。
//! 管理員建立邀請連結（可指定名稱/email/角色/群組），受邀者用 token 自助註冊。
//! 邀請具過期時間，用過即失效，也可撤銷。

use axum::extract::{Path, State};
use axum::Json;
use chrono::Duration;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

#[derive(Serialize)]
pub struct InviteOut {
    pub token: String,
    pub name: String,
    pub email: String,
    pub is_admin: bool,
    pub expires_at: String,
    pub used: bool,
}

#[derive(Deserialize)]
pub struct CreateInviteReq {
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub role_guid: String,
    #[serde(default)]
    pub group_guid: String,
    #[serde(default)]
    pub is_admin: bool,
    /// 有效天數（預設 7 天）
    #[serde(default)]
    pub days: Option<i64>,
}

/// 建立邀請。回 token 與邀請連結（不含主機前綴，前端自行組）。
pub async fn create_invite(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateInviteReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:invite").await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }

    // 解析角色 / 群組 guid → id
    let role_id: Option<i64> = if body.role_guid.is_empty() {
        None
    } else {
        let r: Option<(i64,)> = sqlx::query_as("SELECT id FROM admin_roles WHERE guid = ?")
            .bind(&body.role_guid)
            .fetch_optional(&state.pool)
            .await?;
        r.map(|x| x.0)
    };
    let group_id: Option<i64> = if body.group_guid.is_empty() {
        None
    } else {
        let g: Option<(i64,)> = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
            .bind(&body.group_guid)
            .fetch_optional(&state.pool)
            .await?;
        g.map(|x| x.0)
    };

    let token = uuid::Uuid::new_v4().to_string();
    let days = body.days.unwrap_or(7).clamp(1, 90);
    let expires_at = chrono::Utc::now().naive_utc() + Duration::days(days);

    // 安全：只有真正的管理員才能建立管理員邀請。否則具 users:invite 權限的
    // 委派使用者可建立 is_admin=true 的邀請，受邀者註冊後即成為管理員（提權）。
    let is_admin = user.0.is_admin && body.is_admin;
    sqlx::query(
        "INSERT INTO invites (token, name, email, role_id, group_id, is_admin, expires_at, used)
         VALUES (?, ?, ?, ?, ?, ?, ?, FALSE)",
    )
    .bind(&token)
    .bind(body.name.trim())
    .bind(&body.email)
    .bind(role_id)
    .bind(group_id)
    .bind(is_admin)
    .bind(expires_at)
    .execute(&state.pool)
    .await?;

    super::log_console(
        &state.pool,
        user.0.sub,
        "invite_create",
        &format!("建立使用者邀請 {}", body.name.trim()),
    )
    .await;
    Ok(Json(json!({
        "token": token,
        "link": format!("/register?token={token}"),
        "name": body.name.trim(),
        "expires_at": expires_at.to_string(),
    })))
}

/// 列出所有邀請。
pub async fn list_invites(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<InviteOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:invite").await?;
    let rows = sqlx::query_as::<_, (String, String, String, bool, chrono::NaiveDateTime, bool)>(
        "SELECT token, name, email, is_admin, expires_at, used FROM invites ORDER BY id DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(token, name, email, is_admin, expires_at, used)| InviteOut {
                    token,
                    name,
                    email,
                    is_admin,
                    expires_at: expires_at.to_string(),
                    used,
                },
            )
            .collect(),
    ))
}

/// 撤銷邀請（刪除）。
pub async fn revoke_invite(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(token): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:invite").await?;
    let res = sqlx::query("DELETE FROM invites WHERE token = ? AND used = FALSE")
        .bind(&token)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("邀請不存在或已使用"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "invite_revoke",
        &format!("撤銷使用者邀請 {token}"),
    )
    .await;
    Ok(Json(json!({})))
}

// ---------- 受邀者自助註冊（不需登入） ----------

#[derive(Deserialize)]
pub struct RegisterReq {
    pub token: String,
    pub name: String,
    pub password: String,
    #[serde(default)]
    pub display_name: String,
}

/// 受邀者用 token 註冊。驗證邀請有效 → 建立使用者 → 標記邀請已用。
/// 會套用登入策略的密碼強度檢查（若已設定）。
pub async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterReq>,
) -> Result<Json<Value>, ApiError> {
    if body.token.trim().is_empty() || body.name.trim().is_empty() || body.password.is_empty() {
        return Err(ApiError::bad_request("token/name/password 不能為空"));
    }

    // 檢查密碼強度（登入策略）
    validate_password_policy(&state, &body.password).await?;

    let invite: crate::models::Invite = sqlx::query_as("SELECT * FROM invites WHERE token = ?")
        .bind(&body.token)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::bad_request("邀請連結無效"))?;

    if invite.used {
        return Err(ApiError::bad_request("邀請連結已使用"));
    }
    if invite.expires_at < chrono::Utc::now().naive_utc() {
        return Err(ApiError::bad_request("邀請連結已過期"));
    }

    // 檢查名稱是否重複
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(&body.name)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_some() {
        return Err(ApiError::bad_request("使用者名稱已存在"));
    }

    let guid = uuid::Uuid::new_v4().to_string();
    let hash = crate::auth::hash_password(&body.password)?;
    sqlx::query(
        "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status, role_id, group_id)
         VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&guid)
    .bind(body.name.trim())
    .bind(&hash)
    .bind(&invite.email)
    .bind(if body.display_name.trim().is_empty() {
        body.name.trim()
    } else {
        body.display_name.trim()
    })
    .bind(invite.is_admin)
    .bind(invite.role_id)
    .bind(invite.group_id)
    .execute(&state.pool)
    .await?;

    // 標記邀請已用
    sqlx::query("UPDATE invites SET used = TRUE WHERE id = ?")
        .bind(invite.id)
        .execute(&state.pool)
        .await?;

    Ok(Json(json!({ "guid": guid, "name": body.name.trim() })))
}

/// 依登入策略檢查密碼強度（密碼長度、是否需特殊字元）。
pub async fn validate_password_policy(state: &AppState, password: &str) -> Result<(), ApiError> {
    let min_len = super::admin_settings::get_setting(&state.pool, "password_min_length")
        .await
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(8);
    let require_special =
        super::admin_settings::get_setting(&state.pool, "password_require_special")
            .await
            .and_then(|s| s.parse::<bool>().ok())
            .unwrap_or(false);

    if password.len() < min_len {
        return Err(ApiError::bad_request(format!("密碼長度至少 {min_len} 位")));
    }
    if require_special && !password.chars().any(|c| !c.is_alphanumeric()) {
        return Err(ApiError::bad_request("密碼需包含特殊字元"));
    }
    Ok(())
}
