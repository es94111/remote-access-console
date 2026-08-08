//! 管理端點 — 控制角色（Control Role）。
//! 決定「連線後」控制端可執行哪些操作（12 權限 × 3 態）。
//! 注意：實際同步需 Pro 版 hbbs；OSS hbbs 無此通道，
//! 故此管理介面可完整建立/編輯/指派控制角色資料，但不會推送給用戶端。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

#[derive(Serialize, sqlx::FromRow)]
pub struct ControlRole {
    pub guid: String,
    pub name: String,
    pub perms: String,
}

#[derive(Deserialize)]
pub struct CreateControlRoleReq {
    pub name: String,
    /// JSON：12 權限鍵 → "default"|"enabled"|"disabled"
    #[serde(default)]
    pub perms: String,
}

/// 列出所有控制角色。
pub async fn list_control_roles(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<ControlRole>>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "control-roles:list",
    )
    .await?;
    let rows: Vec<ControlRole> =
        sqlx::query_as("SELECT guid, name, perms FROM control_roles ORDER BY id")
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(rows))
}

/// 建立控制角色。
pub async fn create_control_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateControlRoleReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "control-roles:edit",
    )
    .await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    let perms = if body.perms.trim().is_empty() {
        default_perms_json()
    } else {
        serde_json::from_str::<Value>(&body.perms)
            .map_err(|e| ApiError::bad_request(format!("perms 非合法 JSON: {e}")))?;
        body.perms
    };
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO control_roles (guid, name, perms) VALUES (?, ?, ?)")
        .bind(&guid)
        .bind(body.name.trim())
        .bind(&perms)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "control_role_create",
        &format!("建立控制角色 {}", body.name.trim()),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

/// 更新控制角色。
pub async fn update_control_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
    Json(body): Json<CreateControlRoleReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "control-roles:edit",
    )
    .await?;
    let perms = if body.perms.trim().is_empty() {
        default_perms_json()
    } else {
        serde_json::from_str::<Value>(&body.perms)
            .map_err(|e| ApiError::bad_request(format!("perms 非合法 JSON: {e}")))?;
        body.perms
    };
    let res = sqlx::query("UPDATE control_roles SET name = ?, perms = ? WHERE guid = ?")
        .bind(body.name.trim())
        .bind(&perms)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("控制角色不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "control_role_update",
        &format!("更新控制角色 {}", body.name.trim()),
    )
    .await;
    Ok(Json(json!({})))
}

/// 刪除控制角色。
pub async fn delete_control_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "control-roles:edit",
    )
    .await?;
    let res = sqlx::query("DELETE FROM control_roles WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("控制角色不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "control_role_delete",
        &format!("刪除控制角色 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct AssignControlRoleReq {
    /// 控制 role guid；空字串表示移除
    #[serde(default)]
    pub control_role_guid: String,
}

/// 指派控制角色給使用者（每人一個）。
pub async fn assign_user_control_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(user_guid): Path<String>,
    Json(body): Json<AssignControlRoleReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "users:assign_control_role",
    )
    .await?;
    let uid: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
        .bind(&user_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    if body.control_role_guid.trim().is_empty() {
        sqlx::query("DELETE FROM user_control_roles WHERE user_id = ?")
            .bind(uid.0)
            .execute(&state.pool)
            .await?;
        super::log_console(
            &state.pool,
            user.0.sub,
            "control_role_assign",
            &format!("移除使用者 {user_guid} 的控制角色"),
        )
        .await;
        return Ok(Json(json!({})));
    }
    let crid: (i64,) = sqlx::query_as("SELECT id FROM control_roles WHERE guid = ?")
        .bind(&body.control_role_guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("控制角色不存在"))?;
    sqlx::query(
        "INSERT INTO user_control_roles (user_id, control_role_id) VALUES (?, ?)
         ON DUPLICATE KEY UPDATE control_role_id = VALUES(control_role_id)",
    )
    .bind(uid.0)
    .bind(crid.0)
    .execute(&state.pool)
    .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "control_role_assign",
        &format!("指派控制角色給使用者 {user_guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 查詢某使用者的控制角色。
pub async fn get_user_control_role(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(user_guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "control-roles:list",
    )
    .await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT cr.guid, cr.name FROM user_control_roles ucr
         JOIN control_roles cr ON cr.id = ucr.control_role_id
         WHERE ucr.user_id = (SELECT id FROM users WHERE guid = ?)",
    )
    .bind(&user_guid)
    .fetch_optional(&state.pool)
    .await?;
    Ok(Json(json!({
        "control_role_guid": row.as_ref().map(|(g, _)| g.as_str()).unwrap_or(""),
        "control_role_name": row.map(|(_, n)| n).unwrap_or_default(),
    })))
}

/// 12 權限 × 3 態的目錄（供前端勾選 UI）。
pub async fn catalog(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "control-roles:list",
    )
    .await?;
    let perms: Vec<Value> = CONTROL_PERMS
        .iter()
        .map(|(k, label)| json!({ "key": k, "label": label }))
        .collect();
    Ok(Json(json!({
        "perms": perms,
        "states": [
            { "key": "default", "label": "使用用戶端設定" },
            { "key": "enabled", "label": "啟用" },
            { "key": "disabled", "label": "停用" },
        ]
    })))
}

/// 12 個控制權限鍵與標籤。
const CONTROL_PERMS: &[(&str, &str)] = &[
    ("keyboard", "鍵盤/滑鼠"),
    ("printer", "遠端印表機"),
    ("clipboard", "剪貼簿"),
    ("file_transfer", "檔案傳輸"),
    ("audio", "音訊"),
    ("camera", "攝影機"),
    ("terminal", "終端機"),
    ("tcp_tunnel", "TCP 通道"),
    ("remote_restart", "遠端重新啟動"),
    ("record_session", "錄製工作階段"),
    ("block_user_input", "封鎖使用者輸入"),
    ("remote_config_modification", "遠端配置修改"),
];

/// 預設 perms：全部 default（用戶端設定）。
fn default_perms_json() -> String {
    let mut map = serde_json::Map::new();
    for (k, _) in CONTROL_PERMS {
        map.insert(k.to_string(), Value::String("default".into()));
    }
    Value::Object(map).to_string()
}
