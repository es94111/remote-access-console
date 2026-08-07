//! 管理端點 — 管理角色（Admin Roles）權限委派。
//! 讓非管理員也能獲得部分主控台權限。權限鍵以逗號分隔存於 perms 欄位。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::models::AdminRole;

#[derive(Deserialize)]
pub struct CreateRoleReq {
    pub name: String,
    #[serde(default)]
    pub perms: String, // 逗號分隔權限鍵
}

#[derive(Serialize)]
pub struct RoleOut {
    pub guid: String,
    pub name: String,
    pub perms: String,
}

impl From<AdminRole> for RoleOut {
    fn from(r: AdminRole) -> Self {
        Self {
            guid: r.guid,
            name: r.name,
            perms: r.perms,
        }
    }
}

pub async fn list_roles(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<RoleOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "roles:list").await?;
    let roles: Vec<AdminRole> = sqlx::query_as("SELECT * FROM admin_roles ORDER BY id")
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(roles.into_iter().map(RoleOut::from).collect()))
}

pub async fn create_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateRoleReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "roles:create").await?;
    if body.name.is_empty() {
        return Err(ApiError::bad_request("name 不能为空"));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO admin_roles (guid, name, perms) VALUES (?, ?, ?)")
        .bind(&guid)
        .bind(&body.name)
        .bind(&body.perms)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "roles:delete").await?;
    let res = sqlx::query("DELETE FROM admin_roles WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("角色不存在"));
    }
    Ok(Json(json!({})))
}

pub async fn update_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
    Json(body): Json<CreateRoleReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "roles:update").await?;
    let res = sqlx::query("UPDATE admin_roles SET name = ?, perms = ? WHERE guid = ?")
        .bind(&body.name)
        .bind(&body.perms)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("角色不存在"));
    }
    Ok(Json(json!({})))
}
