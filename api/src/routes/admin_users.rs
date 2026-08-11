//! 管理端點 — 使用者管理。路徑掛在 /api/users 底下。

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::models::UserOut;

#[derive(Deserialize)]
pub struct CreateUserReq {
    pub name: String,
    pub password: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub is_admin: bool,
}

#[derive(Default, Deserialize)]
pub struct UserListQuery {
    pub current: Option<usize>,
    #[serde(rename = "pageSize")]
    pub page_size: Option<usize>,
    // RustDesk 群組面板會以 `accessible=` 取得目前帳號可存取的使用者。
    pub accessible: Option<String>,
    pub status: Option<i8>,
}

type AccessibleUserRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i8,
    bool,
);

pub async fn list_users(
    State(state): State<AppState>,
    user: ConsoleUser,
    Query(query): Query<UserListQuery>,
) -> Result<Json<Value>, ApiError> {
    if query.accessible.is_some() {
        let status = query.status.unwrap_or(1);
        let rows: Vec<AccessibleUserRow> = if user.0.is_admin {
            sqlx::query_as(
                "SELECT name, display_name, avatar, email, guid, note, status, is_admin
                     FROM users WHERE status = ? ORDER BY id",
            )
            .bind(status)
            .fetch_all(&state.pool)
            .await?
        } else {
            sqlx::query_as(
                "SELECT DISTINCT u.name, u.display_name, u.avatar, u.email, u.guid,
                            u.note, u.status, u.is_admin
                     FROM users u
                     JOIN users me ON me.id = ?
                     LEFT JOIN group_access ga
                       ON ga.from_group_id = me.group_id AND ga.to_group_id = u.group_id
                     WHERE u.status = ?
                       AND (u.id = me.id
                            OR (me.group_id IS NOT NULL AND u.group_id = me.group_id)
                            OR ga.id IS NOT NULL)
                     ORDER BY u.name",
            )
            .bind(user.0.sub)
            .bind(status)
            .fetch_all(&state.pool)
            .await?
        };

        let total = rows.len();
        let page_size = query.page_size.unwrap_or(100).clamp(1, 500);
        let current = query.current.unwrap_or(1).max(1);
        let start = (current - 1).saturating_mul(page_size).min(total);
        let data: Vec<Value> = rows
            .into_iter()
            .skip(start)
            .take(page_size)
            .map(
                |(name, display_name, avatar, email, guid, note, status, is_admin)| {
                    json!({
                        "name": name,
                        "display_name": display_name,
                        "avatar": avatar,
                        "email": email,
                        "guid": guid,
                        "note": note,
                        "status": status,
                        "is_admin": is_admin,
                    })
                },
            )
            .collect();
        return Ok(Json(json!({ "total": total, "data": data })));
    }

    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:list").await?;
    #[derive(sqlx::FromRow)]
    struct UserListRow {
        guid: String,
        name: String,
        display_name: String,
        avatar: String,
        email: String,
        note: Option<String>,
        is_admin: bool,
        status: i8,
        tfa_enabled: bool,
        tfa_enabled_at: Option<chrono::NaiveDateTime>,
        email_verified: bool,
        group_id: Option<i64>,
        group_name: Option<String>,
        role_id: Option<i64>,
        token_version: i32,
        ip_whitelist: Option<String>,
        timezone: String,
    }
    let rows: Vec<UserListRow> = sqlx::query_as(
        "SELECT u.guid, u.name, u.display_name, u.avatar, u.email, u.note,
                u.is_admin, u.status, u.tfa_enabled, u.tfa_enabled_at, u.email_verified, u.group_id,
                g.name AS group_name, u.role_id, u.token_version, u.ip_whitelist, u.timezone
         FROM users u
         LEFT JOIN user_groups g ON g.id = u.group_id
         ORDER BY u.id",
    )
    .fetch_all(&state.pool)
    .await?;
    let now = chrono::Utc::now().naive_utc();
    let users: Vec<UserOut> = rows
        .into_iter()
        .map(
            |UserListRow {
                 guid,
                 name,
                 display_name,
                 avatar,
                 email,
                 note,
                 is_admin,
                 status,
                 tfa_enabled,
                 tfa_enabled_at,
                 email_verified,
                 group_id,
                 group_name,
                 role_id,
                 token_version,
                 ip_whitelist,
                 timezone,
             }| UserOut {
                guid,
                name,
                display_name,
                avatar,
                email,
                note,
                is_admin,
                status,
                tfa_enabled,
                // 已啟用且啟用時間超過 180 天視為已過期
                tfa_expired: tfa_enabled
                    && tfa_enabled_at.is_some_and(|t| (now - t).num_days() > 180),
                email_verified,
                group_id,
                group_name,
                role_id,
                token_version,
                ip_whitelist,
                timezone,
            },
        )
        .collect();
    Ok(Json(json!({ "users": users })))
}

pub async fn create_user(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateUserReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:create").await?;
    if body.name.is_empty() || body.password.is_empty() {
        return Err(ApiError::bad_request("name 和 password 不能為空"));
    }
    // 密碼強度檢查（登入策略）
    super::admin_invites::validate_password_policy(&state, &body.password).await?;
    let guid = uuid::Uuid::new_v4().to_string();
    let hash = crate::auth::hash_password(&body.password)?;

    // 檢查重複
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(&body.name)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_some() {
        return Err(ApiError::bad_request("使用者名稱已存在"));
    }

    sqlx::query(
        "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status)
         VALUES (?, ?, ?, ?, ?, ?, 1)",
    )
    .bind(&guid)
    .bind(&body.name)
    .bind(&hash)
    .bind(&body.email)
    .bind(&body.display_name)
    .bind(body.is_admin)
    .execute(&state.pool)
    .await?;

    super::log_console(
        &state.pool,
        user.0.sub,
        "user_create",
        &format!("建立使用者 {}", body.name),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_user(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:delete").await?;
    let res = sqlx::query("DELETE FROM users WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_delete",
        &format!("刪除使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

async fn set_user_status(state: &AppState, guid: &str, status: i8) -> Result<(), ApiError> {
    let res = sqlx::query("UPDATE users SET status = ? WHERE guid = ?")
        .bind(status)
        .bind(guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    Ok(())
}

pub async fn disable_user(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "users:enable_disable",
    )
    .await?;
    set_user_status(&state, &guid, 0).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_disable",
        &format!("停用使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

pub async fn enable_user(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "users:enable_disable",
    )
    .await?;
    set_user_status(&state, &guid, 1).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_enable",
        &format!("啟用使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct AssignGroupReq {
    /// 群組 guid；空字串表示移除群組
    #[serde(default)]
    pub group_guid: String,
}

/// 指派使用者到群組（group_guid 為空則移除）。
pub async fn assign_user_group(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
    Json(body): Json<AssignGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "users:update_group",
    )
    .await?;
    let group_id: Option<i64> = if body.group_guid.is_empty() {
        None
    } else {
        let g: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
            .bind(&body.group_guid)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("群組不存在"))?;
        Some(g.0)
    };
    let res = sqlx::query("UPDATE users SET group_id = ? WHERE guid = ?")
        .bind(group_id)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_update_group",
        &format!("變更使用者 {guid} 的群組"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 強制登出：遞增 token_version，使該使用者所有既有 JWT 失效。
pub async fn force_logout(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "users:force_logout",
    )
    .await?;
    let res = sqlx::query("UPDATE users SET token_version = token_version + 1 WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_force_logout",
        &format!("強制登出使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct AssignRoleReq {
    /// 角色 guid；空字串表示移除角色
    #[serde(default)]
    pub role_guid: String,
}

/// 指派管理角色給使用者（role_guid 為空則移除）。
pub async fn assign_user_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
    Json(body): Json<AssignRoleReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "users:update_role",
    )
    .await?;
    let role_id: Option<i64> = if body.role_guid.is_empty() {
        None
    } else {
        let r: (i64,) = sqlx::query_as("SELECT id FROM admin_roles WHERE guid = ?")
            .bind(&body.role_guid)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("角色不存在"))?;
        Some(r.0)
    };
    let res = sqlx::query("UPDATE users SET role_id = ? WHERE guid = ?")
        .bind(role_id)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_update_role",
        &format!("變更使用者 {guid} 的管理角色"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct IpWhitelistReq {
    /// 逗號分隔的 IP / CIDR；空字串表示清除白名單
    #[serde(default)]
    pub whitelist: String,
}

/// 設定使用者的 IP 白名單（逗號分隔 IP/CIDR）。
pub async fn set_ip_whitelist(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
    Json(body): Json<IpWhitelistReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:edit").await?;
    let whitelist = if body.whitelist.trim().is_empty() {
        None
    } else {
        Some(body.whitelist.trim().to_string())
    };
    let res = sqlx::query("UPDATE users SET ip_whitelist = ? WHERE guid = ?")
        .bind(&whitelist)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_update_ip_whitelist",
        &format!("變更使用者 {guid} 的 IP 白名單"),
    )
    .await;
    Ok(Json(json!({})))
}
