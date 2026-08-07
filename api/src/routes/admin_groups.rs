//! 管理端點 — 群組與跨群組存取控制。
//! 對齊官方 RustDesk Server Pro 的 permissions 章節：
//! 使用者群組、設備群組、跨群組存取規則。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

// ---------- 使用者群組 ----------

#[derive(Serialize)]
pub struct UserGroupOut {
    pub guid: String,
    pub name: String,
    pub note: Option<String>,
    pub member_count: i64,
}

#[derive(Deserialize)]
pub struct CreateGroupReq {
    pub name: String,
    #[serde(default)]
    pub note: String,
}

/// 列表（含成員數）。
pub async fn list_user_groups(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<UserGroupOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:list").await?;
    let rows = sqlx::query_as::<_, (String, String, Option<String>, i64)>(
        "SELECT g.guid, g.name, g.note, COUNT(u.id) AS member_count
         FROM user_groups g
         LEFT JOIN users u ON u.group_id = g.id
         GROUP BY g.id, g.guid, g.name, g.note
         ORDER BY g.id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(guid, name, note, member_count)| UserGroupOut {
                guid,
                name,
                note,
                member_count,
            })
            .collect(),
    ))
}

pub async fn create_user_group(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:create").await?;
    if body.name.is_empty() {
        return Err(ApiError::bad_request("name 不能为空"));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO user_groups (guid, name, note) VALUES (?, ?, ?)")
        .bind(&guid)
        .bind(&body.name)
        .bind(if body.note.is_empty() {
            None
        } else {
            Some(&body.note)
        })
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_user_group(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:delete").await?;
    let res = sqlx::query("DELETE FROM user_groups WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("用户群组不存在"));
    }
    Ok(Json(json!({})))
}

// ---------- 設備群組 ----------

#[derive(Serialize)]
pub struct DeviceGroupOut {
    pub guid: String,
    pub name: String,
    pub note: Option<String>,
    pub device_count: i64,
}

/// 列表（含設備數）。
pub async fn list_device_groups(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<DeviceGroupOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:list").await?;
    let rows = sqlx::query_as::<_, (String, String, Option<String>, i64)>(
        "SELECT g.guid, g.name, g.note, COUNT(d.id) AS device_count
         FROM device_groups g
         LEFT JOIN devices d ON d.device_group_id = g.id
         GROUP BY g.id, g.guid, g.name, g.note
         ORDER BY g.id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(guid, name, note, device_count)| DeviceGroupOut {
                guid,
                name,
                note,
                device_count,
            })
            .collect(),
    ))
}

pub async fn create_device_group(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:create").await?;
    if body.name.is_empty() {
        return Err(ApiError::bad_request("name 不能为空"));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO device_groups (guid, name, note) VALUES (?, ?, ?)")
        .bind(&guid)
        .bind(&body.name)
        .bind(if body.note.is_empty() {
            None
        } else {
            Some(&body.note)
        })
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_device_group(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:delete").await?;
    let res = sqlx::query("DELETE FROM device_groups WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("设备群组不存在"));
    }
    Ok(Json(json!({})))
}

// ---------- 跨群組存取規則 ----------

#[derive(Serialize)]
pub struct GroupAccessOut {
    pub id: i64,
    pub from_group_guid: String,
    pub from_group_name: String,
    pub to_group_guid: String,
    pub to_group_name: String,
}

#[derive(Deserialize)]
pub struct AccessReq {
    pub from_group_guid: String,
    pub to_group_guid: String,
}

/// 列出所有跨群組存取規則（含群組名稱）。
pub async fn list_access(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<GroupAccessOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:list").await?;
    let rows = sqlx::query_as::<_, (i64, String, String, String, String)>(
        "SELECT ga.id, f.guid, f.name, t.guid, t.name
         FROM group_access ga
         JOIN user_groups f ON f.id = ga.from_group_id
         JOIN user_groups t ON t.id = ga.to_group_id
         ORDER BY ga.id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, fg, fn_, tg, tn)| GroupAccessOut {
                id,
                from_group_guid: fg,
                from_group_name: fn_,
                to_group_guid: tg,
                to_group_name: tn,
            })
            .collect(),
    ))
}

/// 新增一條跨群組存取規則。
pub async fn add_access(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<AccessReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:update").await?;
    if body.from_group_guid == body.to_group_guid {
        return Err(ApiError::bad_request("不能设置群组访问自身"));
    }
    let from_id: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
        .bind(&body.from_group_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("来源群组不存在"))?;
    let to_id: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
        .bind(&body.to_group_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("目标群组不存在"))?;

    sqlx::query("INSERT IGNORE INTO group_access (from_group_id, to_group_id) VALUES (?, ?)")
        .bind(from_id.0)
        .bind(to_id.0)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({})))
}

/// 移除一條跨群組存取規則。
pub async fn remove_access(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<AccessReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "groups:update").await?;
    let from_id: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
        .bind(&body.from_group_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("来源群组不存在"))?;
    let to_id: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
        .bind(&body.to_group_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("目标群组不存在"))?;

    sqlx::query("DELETE FROM group_access WHERE from_group_id = ? AND to_group_id = ?")
        .bind(from_id.0)
        .bind(to_id.0)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({})))
}
