//! 管理端點 — 使用者管理。路徑掛在 /api/users 底下。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{AdminUser, AppState};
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

#[derive(Serialize)]
pub struct UserList {
    pub users: Vec<UserOut>,
}

pub async fn list_users(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<UserList>, ApiError> {
    let rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            String,
            String,
            Option<String>,
            bool,
            i8,
            bool,
            bool,
            Option<i64>,
            Option<String>,
        ),
    >(
        "SELECT u.guid, u.name, u.display_name, u.avatar, u.email, u.note,
                u.is_admin, u.status, u.tfa_enabled, u.email_verified, u.group_id,
                g.name AS group_name
         FROM users u
         LEFT JOIN user_groups g ON g.id = u.group_id
         ORDER BY u.id",
    )
    .fetch_all(&state.pool)
    .await?;
    let users: Vec<UserOut> = rows
        .into_iter()
        .map(
            |(
                guid,
                name,
                display_name,
                avatar,
                email,
                note,
                is_admin,
                status,
                tfa_enabled,
                email_verified,
                group_id,
                group_name,
            )| UserOut {
                guid,
                name,
                display_name,
                avatar,
                email,
                note,
                is_admin,
                status,
                tfa_enabled,
                email_verified,
                group_id,
                group_name,
            },
        )
        .collect();
    Ok(Json(UserList { users }))
}

pub async fn create_user(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(body): Json<CreateUserReq>,
) -> Result<Json<Value>, ApiError> {
    if body.name.is_empty() || body.password.is_empty() {
        return Err(ApiError::bad_request("name 和 password 不能为空"));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    let hash = crate::auth::hash_password(&body.password)?;

    // 檢查重複
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(&body.name)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_some() {
        return Err(ApiError::bad_request("用户名已存在"));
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

    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_user(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let res = sqlx::query("DELETE FROM users WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("用户不存在"));
    }
    Ok(Json(json!({})))
}

async fn set_user_status(state: &AppState, guid: &str, status: i8) -> Result<(), ApiError> {
    let res = sqlx::query("UPDATE users SET status = ? WHERE guid = ?")
        .bind(status)
        .bind(guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("用户不存在"));
    }
    Ok(())
}

pub async fn disable_user(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    set_user_status(&state, &guid, 0).await?;
    Ok(Json(json!({})))
}

pub async fn enable_user(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    set_user_status(&state, &guid, 1).await?;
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
    _admin: AdminUser,
    Path(guid): Path<String>,
    Json(body): Json<AssignGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let group_id: Option<i64> = if body.group_guid.is_empty() {
        None
    } else {
        let g: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
            .bind(&body.group_guid)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("群组不存在"))?;
        Some(g.0)
    };
    let res = sqlx::query("UPDATE users SET group_id = ? WHERE guid = ?")
        .bind(group_id)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("用户不存在"));
    }
    Ok(Json(json!({})))
}
