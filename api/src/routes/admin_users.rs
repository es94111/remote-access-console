//! 管理端點 — 使用者管理。路徑掛在 /api/users 底下。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{AdminUser, AppState};
use crate::error::ApiError;
use crate::models::{User, UserOut};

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
    let users: Vec<User> = sqlx::query_as("SELECT * FROM users ORDER BY id")
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(UserList {
        users: users.into_iter().map(UserOut::from).collect(),
    }))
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
