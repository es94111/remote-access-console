//! 管理端點 — 群組與跨群組存取控制。
//! 對齊官方 RustDesk Server Pro 的 permissions 章節：
//! 使用者群組、設備群組、跨群組存取規則。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{AppState, Session};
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
    /// 設備群組專用：綁定的中繼區域標籤（ISO 國碼或自訂標籤）；使用者群組忽略此欄。
    #[serde(default)]
    pub relay_region: String,
}

/// 列表（含成員數）。
pub async fn list_user_groups(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<UserGroupOut>>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:list").await?;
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
    session: Session,
    Json(body): Json<CreateGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:create").await?;
    if body.name.is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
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
    super::log_console(
        &state.pool,
        session.sub,
        "group_create",
        &format!("建立使用者群組 {}", body.name),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_user_group(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:delete").await?;
    // E-02：只能刪除自己管理範圍內的使用者群組。
    let _ = session
        .require_user_group_in_scope(&state.pool, &guid)
        .await?;
    let res = sqlx::query("DELETE FROM user_groups WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者群組不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "group_delete",
        &format!("刪除使用者群組 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

// ---------- 設備群組 ----------

#[derive(Serialize)]
pub struct DeviceGroupOut {
    pub guid: String,
    pub name: String,
    pub note: Option<String>,
    pub device_count: i64,
    /// 綁定的中繼區域標籤（空字串 = 未指派，走自動 IP 判定）
    pub relay_region: String,
}

/// 列表（含設備數）。
pub async fn list_device_groups(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<DeviceGroupOut>>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:list").await?;
    let rows = sqlx::query_as::<_, (String, String, Option<String>, i64, String)>(
        "SELECT g.guid, g.name, g.note, COUNT(d.id) AS device_count, g.relay_region
         FROM device_groups g
         LEFT JOIN devices d ON d.device_group_id = g.id
         GROUP BY g.id, g.guid, g.name, g.note, g.relay_region
         ORDER BY g.id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(guid, name, note, device_count, relay_region)| DeviceGroupOut {
                    guid,
                    name,
                    note,
                    device_count,
                    relay_region,
                },
            )
            .collect(),
    ))
}

pub async fn create_device_group(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<CreateGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:create").await?;
    if body.name.is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    let region = body.relay_region.trim().to_uppercase();
    sqlx::query("INSERT INTO device_groups (guid, name, note, relay_region) VALUES (?, ?, ?, ?)")
        .bind(&guid)
        .bind(&body.name)
        .bind(if body.note.is_empty() {
            None
        } else {
            Some(&body.note)
        })
        .bind(&region)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "device_group_create",
        &format!("建立設備群組 {}", body.name),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

/// 更新設備群組（目前用於設定中繼區域；名稱/備註一併可改）。
pub async fn update_device_group(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<CreateGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:update").await?;
    // E-02：只能更新自己管理範圍內的設備群組。
    let _ = session
        .require_device_group_in_scope(&state.pool, &guid)
        .await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    let region = body.relay_region.trim().to_uppercase();
    let res =
        sqlx::query("UPDATE device_groups SET name = ?, note = ?, relay_region = ? WHERE guid = ?")
            .bind(body.name.trim())
            .bind(if body.note.is_empty() {
                None
            } else {
                Some(body.note.as_str())
            })
            .bind(&region)
            .bind(&guid)
            .execute(&state.pool)
            .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("設備群組不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "device_group_update",
        &format!(
            "更新設備群組 {}（中繼區域: {}）",
            body.name.trim(),
            if region.is_empty() {
                "自動"
            } else {
                region.as_str()
            }
        ),
    )
    .await;
    Ok(Json(json!({})))
}

pub async fn delete_device_group(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:delete").await?;
    // E-02：只能刪除自己管理範圍內的設備群組。
    let _ = session
        .require_device_group_in_scope(&state.pool, &guid)
        .await?;
    let res = sqlx::query("DELETE FROM device_groups WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("設備群組不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "device_group_delete",
        &format!("刪除設備群組 {guid}"),
    )
    .await;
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
    session: Session,
) -> Result<Json<Vec<GroupAccessOut>>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:list").await?;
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
/// 呼叫者所屬的使用者群組 id（users.group_id；未分組回 None）。
async fn caller_group_id(state: &AppState, user_id: i64) -> Result<Option<i64>, ApiError> {
    let row: Option<(Option<i64>,)> = sqlx::query_as("SELECT group_id FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(&state.pool)
        .await?;
    Ok(row.and_then(|(group_id,)| group_id))
}

pub async fn add_access(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<AccessReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:update").await?;
    if body.from_group_guid == body.to_group_guid {
        return Err(ApiError::bad_request("不能設定群組存取自身"));
    }
    // R2-N1：來源群組若是呼叫者自己的群組，等於間接自我授權（把自己群組
    // 開放給另一群組的設備）；非管理員不得這麼做，應由上級或管理員授權。
    if !session.is_admin {
        if let Some(own_group_id) = caller_group_id(&state, session.sub).await? {
            let from_id: Option<(i64,)> =
                sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
                    .bind(&body.from_group_guid)
                    .fetch_optional(&state.pool)
                    .await?;
            if from_id.is_some_and(|(id,)| id == own_group_id) {
                return Err(ApiError::forbidden(
                    "不能將自己所屬群組設為跨群組存取的來源（間接自我授權）",
                ));
            }
        }
    }
    // E-02：來源與目標群組都須在管理範圍內，否則可藉跨群組規則
    // 把自己管理的群組開放給範圍外的群組（或反向）。
    let _ = session
        .require_user_group_in_scope(&state.pool, &body.from_group_guid)
        .await?;
    let _ = session
        .require_user_group_in_scope(&state.pool, &body.to_group_guid)
        .await?;
    let from_id: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
        .bind(&body.from_group_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("來源群組不存在"))?;
    let to_id: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
        .bind(&body.to_group_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("目標群組不存在"))?;

    sqlx::query("INSERT IGNORE INTO group_access (from_group_id, to_group_id) VALUES (?, ?)")
        .bind(from_id.0)
        .bind(to_id.0)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "group_access_add",
        &format!(
            "新增跨群組存取規則 {} → {}",
            body.from_group_guid, body.to_group_guid
        ),
    )
    .await;
    Ok(Json(json!({})))
}

/// 移除一條跨群組存取規則。
pub async fn remove_access(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<AccessReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:update").await?;
    // E-02：來源與目標群組都須在管理範圍內（與 add_access 一致）。
    let from_id = session
        .require_user_group_in_scope(&state.pool, &body.from_group_guid)
        .await?;
    let to_id = session
        .require_user_group_in_scope(&state.pool, &body.to_group_guid)
        .await?;

    sqlx::query("DELETE FROM group_access WHERE from_group_id = ? AND to_group_id = ?")
        .bind(from_id)
        .bind(to_id)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "group_access_remove",
        &format!(
            "移除跨群組存取規則 {} → {}",
            body.from_group_guid, body.to_group_guid
        ),
    )
    .await;
    Ok(Json(json!({})))
}

// ---------- 設備群組存取權限 ----------

#[derive(Serialize)]
pub struct DeviceGroupAccessOut {
    pub id: i64,
    pub device_group_guid: String,
    pub device_group_name: String,
    pub target_type: String, // user/group
    pub target_guid: String,
    pub target_name: String,
}

#[derive(Deserialize)]
pub struct DeviceGroupAccessReq {
    pub device_group_guid: String,
    /// "user" | "group"
    pub target_type: String,
    pub target_guid: String,
}

/// 列出所有設備群組存取規則。
pub async fn list_device_group_access(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<DeviceGroupAccessOut>>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:list").await?;
    let rows = sqlx::query_as::<_, (i64, String, String, String, String, String)>(
        "SELECT dga.id, dg.guid, dg.name, dga.target_type,
                COALESCE(u.guid, g.guid) AS target_guid,
                COALESCE(u.name, g.name) AS target_name
         FROM device_group_access dga
         JOIN device_groups dg ON dg.id = dga.device_group_id
         LEFT JOIN users u ON u.id = dga.target_id AND dga.target_type = 'user'
         LEFT JOIN user_groups g ON g.id = dga.target_id AND dga.target_type = 'group'
         ORDER BY dga.id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(id, dg_guid, dg_name, target_type, target_guid, target_name)| {
                    DeviceGroupAccessOut {
                        id,
                        device_group_guid: dg_guid,
                        device_group_name: dg_name,
                        target_type,
                        target_guid,
                        target_name,
                    }
                },
            )
            .collect(),
    ))
}

/// 新增設備群組存取規則。
pub async fn add_device_group_access(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<DeviceGroupAccessReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:update").await?;
    // E-02：設備群組須在管理範圍內；目標使用者須在範圍內、目標群組須在範圍內。
    let dg_id = session
        .require_device_group_in_scope(&state.pool, &body.device_group_guid)
        .await?;
    let target_id: i64 = if body.target_type == "user" {
        let target_id = session
            .require_user_in_scope(&state.pool, &body.target_guid)
            .await?;
        // 授予自己存取權等於自我授權：範圍內管理員不得把自己加進
        // 自己管理的設備群組（應由上級或管理員授權）。
        // R2-N2：系統管理員豁免（管理員本應能做任何授權）。
        if target_id == session.sub && !session.is_admin {
            return Err(ApiError::forbidden("不能將自己加入設備群組存取權限"));
        }
        target_id
    } else if body.target_type == "group" {
        let group_id = session
            .require_user_group_in_scope(&state.pool, &body.target_guid)
            .await?;
        // R2-N1：目標群組若是呼叫者自己的群組，等於把整個自己群組
        // （含自己）加進設備群組，間接自我授權；非管理員不得這麼做。
        if !session.is_admin
            && caller_group_id(&state, session.sub)
                .await?
                .is_some_and(|own| own == group_id)
        {
            return Err(ApiError::forbidden(
                "不能將自己所屬群組加入設備群組存取權限（間接自我授權）",
            ));
        }
        group_id
    } else {
        return Err(ApiError::bad_request("target_type 須為 user/group"));
    };
    sqlx::query(
        "INSERT IGNORE INTO device_group_access (device_group_id, target_type, target_id)
         VALUES (?, ?, ?)",
    )
    .bind(dg_id)
    .bind(&body.target_type)
    .bind(target_id)
    .execute(&state.pool)
    .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "device_group_access_add",
        &format!(
            "新增設備群組 {} 的存取權限給 {} {}",
            body.device_group_guid, body.target_type, body.target_guid
        ),
    )
    .await;
    Ok(Json(json!({})))
}

/// 移除設備群組存取規則。
pub async fn remove_device_group_access(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<DeviceGroupAccessReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "groups:update").await?;
    // E-02：設備群組與目標都須在管理範圍內（與新增一致）。
    let dg_id = session
        .require_device_group_in_scope(&state.pool, &body.device_group_guid)
        .await?;
    let target_id: i64 = if body.target_type == "user" {
        session
            .require_user_in_scope(&state.pool, &body.target_guid)
            .await?
    } else if body.target_type == "group" {
        session
            .require_user_group_in_scope(&state.pool, &body.target_guid)
            .await?
    } else {
        return Err(ApiError::bad_request("target_type 須為 user/group"));
    };
    sqlx::query(
        "DELETE FROM device_group_access WHERE device_group_id = ? AND target_type = ? AND target_id = ?",
    )
    .bind(dg_id)
    .bind(&body.target_type)
    .bind(target_id)
    .execute(&state.pool)
    .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "device_group_access_remove",
        &format!(
            "移除設備群組 {} 對 {} {} 的存取權限",
            body.device_group_guid, body.target_type, body.target_guid
        ),
    )
    .await;
    Ok(Json(json!({})))
}
