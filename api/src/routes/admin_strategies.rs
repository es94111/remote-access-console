//! 管理端點 — 策略（Strategy）。
//! 批次同步用戶端設定到使用者/設備/設備群組。
//! 注意：實際同步到用戶端需 Pro 版 hbbs 通道；OSS hbbs 無此功能，
//! 故此管理介面可完整建立/編輯/指派策略資料，但不會主動推送給用戶端。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{AppState, Session};
use crate::error::ApiError;

#[derive(Serialize, sqlx::FromRow)]
pub struct Strategy {
    pub guid: String,
    pub name: String,
    pub enabled: bool,
    pub settings: String,
}

#[derive(Deserialize)]
pub struct CreateStrategyReq {
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub settings: String,
}

#[derive(Deserialize)]
pub struct AssignReq {
    /// "user" | "device" | "device_group"
    pub target_type: String,
    pub target_guid: String,
}

/// 列出所有策略。
pub async fn list_strategies(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<Strategy>>, ApiError> {
    let _ = session.require_perm(&state.pool, "strategies:list").await?;
    let rows: Vec<Strategy> =
        sqlx::query_as("SELECT guid, name, enabled, settings FROM strategies ORDER BY id")
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(rows))
}

/// 建立策略。
pub async fn create_strategy(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<CreateStrategyReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "strategies:create")
        .await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    // 驗證 settings 是合法 JSON
    let settings = if body.settings.trim().is_empty() {
        "{}".to_string()
    } else {
        serde_json::from_str::<Value>(&body.settings)
            .map_err(|e| ApiError::bad_request(format!("settings 非合法 JSON: {e}")))?;
        body.settings
    };
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO strategies (guid, name, enabled, settings) VALUES (?, ?, ?, ?)")
        .bind(&guid)
        .bind(body.name.trim())
        .bind(body.enabled)
        .bind(&settings)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "strategy_create",
        &format!("建立策略 {}", body.name.trim()),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

/// 更新策略（含 enabled）。
pub async fn update_strategy(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<CreateStrategyReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "strategies:update")
        .await?;
    let settings = if body.settings.trim().is_empty() {
        "{}".to_string()
    } else {
        serde_json::from_str::<Value>(&body.settings)
            .map_err(|e| ApiError::bad_request(format!("settings 非合法 JSON: {e}")))?;
        body.settings
    };
    let res =
        sqlx::query("UPDATE strategies SET name = ?, enabled = ?, settings = ? WHERE guid = ?")
            .bind(body.name.trim())
            .bind(body.enabled)
            .bind(&settings)
            .bind(&guid)
            .execute(&state.pool)
            .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("策略不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "strategy_update",
        &format!("更新策略 {}", body.name.trim()),
    )
    .await;
    Ok(Json(json!({})))
}

/// 刪除策略（指派關係會因 FK CASCADE 自動清除）。
pub async fn delete_strategy(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "strategies:delete")
        .await?;
    let res = sqlx::query("DELETE FROM strategies WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("策略不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "strategy_delete",
        &format!("刪除策略 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 複製策略：以新名稱建立相同設定的新策略（不複製指派關係）。
pub async fn duplicate_strategy(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<DuplicateStrategyReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "strategies:create")
        .await?;
    let src: Option<(String, bool, String)> =
        sqlx::query_as("SELECT name, enabled, settings FROM strategies WHERE guid = ?")
            .bind(&guid)
            .fetch_optional(&state.pool)
            .await?;
    let Some((src_name, enabled, settings)) = src else {
        return Err(ApiError::not_found("策略不存在"));
    };
    let new_name = if body.name.trim().is_empty() {
        format!("{} (複本)", src_name)
    } else {
        body.name.trim().to_string()
    };
    let new_guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO strategies (guid, name, enabled, settings) VALUES (?, ?, ?, ?)")
        .bind(&new_guid)
        .bind(&new_name)
        .bind(enabled)
        .bind(&settings)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "strategy_duplicate",
        &format!("複製策略 {guid} 為 {new_name}"),
    )
    .await;
    Ok(Json(json!({ "guid": new_guid })))
}

#[derive(Deserialize)]
pub struct DuplicateStrategyReq {
    #[serde(default)]
    pub name: String,
}

/// 指派策略給使用者/設備/設備群組。每個目標同時只受一個策略管理。
pub async fn assign_strategy(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<AssignReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "strategies:update")
        .await?;
    let strategy_id: (i64,) = sqlx::query_as("SELECT id FROM strategies WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("策略不存在"))?;
    let sid = strategy_id.0;
    // E-03：指派目標須在管理範圍內；device 分支舊版連設備存在都不查。
    match body.target_type.as_str() {
        "user" => {
            let uid = session
                .require_user_in_scope(&state.pool, &body.target_guid)
                .await?;
            sqlx::query(
                "INSERT INTO user_strategies (user_id, strategy_id) VALUES (?, ?)
                 ON DUPLICATE KEY UPDATE strategy_id = VALUES(strategy_id)",
            )
            .bind(uid)
            .bind(sid)
            .execute(&state.pool)
            .await?;
        }
        "device" => {
            let _ = session
                .require_device_in_scope(&state.pool, &body.target_guid)
                .await?;
            sqlx::query(
                "INSERT INTO device_strategies (device_guid, strategy_id) VALUES (?, ?)
                 ON DUPLICATE KEY UPDATE strategy_id = VALUES(strategy_id)",
            )
            .bind(&body.target_guid)
            .bind(sid)
            .execute(&state.pool)
            .await?;
        }
        "device_group" => {
            let gid = session
                .require_device_group_in_scope(&state.pool, &body.target_guid)
                .await?;
            sqlx::query(
                "INSERT INTO device_group_strategies (device_group_id, strategy_id) VALUES (?, ?)
                 ON DUPLICATE KEY UPDATE strategy_id = VALUES(strategy_id)",
            )
            .bind(gid)
            .bind(sid)
            .execute(&state.pool)
            .await?;
        }
        _ => {
            return Err(ApiError::bad_request(
                "target_type 須為 user/device/device_group",
            ))
        }
    }
    super::log_console(
        &state.pool,
        session.sub,
        "strategy_assign",
        &format!(
            "指派策略 {guid} 給 {} {}",
            body.target_type, body.target_guid
        ),
    )
    .await;
    Ok(Json(json!({})))
}

/// 移除指派。
pub async fn unassign_strategy(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<AssignReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "strategies:update")
        .await?;
    // E-03：舊版 unassign 完全忽略路徑上的策略 guid，DELETE 時也未加
    // strategy_id 條件——呼叫者可移除目標上「任何」策略的指派。
    // 現改為：先查路徑 guid 對應的策略（不存在回 404），再對目標做
    // 範圍檢查，DELETE 加 AND strategy_id = ?。
    let strategy_id: (i64,) = sqlx::query_as("SELECT id FROM strategies WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("策略不存在"))?;
    let sid = strategy_id.0;
    match body.target_type.as_str() {
        "user" => {
            let uid = session
                .require_user_in_scope(&state.pool, &body.target_guid)
                .await?;
            sqlx::query("DELETE FROM user_strategies WHERE user_id = ? AND strategy_id = ?")
                .bind(uid)
                .bind(sid)
                .execute(&state.pool)
                .await?;
        }
        "device" => {
            let _ = session
                .require_device_in_scope(&state.pool, &body.target_guid)
                .await?;
            sqlx::query("DELETE FROM device_strategies WHERE device_guid = ? AND strategy_id = ?")
                .bind(&body.target_guid)
                .bind(sid)
                .execute(&state.pool)
                .await?;
        }
        "device_group" => {
            let gid = session
                .require_device_group_in_scope(&state.pool, &body.target_guid)
                .await?;
            sqlx::query(
                "DELETE FROM device_group_strategies WHERE device_group_id = ? AND strategy_id = ?",
            )
            .bind(gid)
            .bind(sid)
            .execute(&state.pool)
            .await?;
        }
        _ => {
            return Err(ApiError::bad_request(
                "target_type 須為 user/device/device_group",
            ))
        }
    }
    super::log_console(
        &state.pool,
        session.sub,
        "strategy_unassign",
        &format!(
            "移除策略 {guid} 對 {} {} 的指派",
            body.target_type, body.target_guid
        ),
    )
    .await;
    Ok(Json(json!({})))
}

/// 查詢某策略目前的指派對象。
pub async fn list_assignments(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "strategies:list").await?;
    let sid: (i64,) = sqlx::query_as("SELECT id FROM strategies WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("策略不存在"))?;
    let users: Vec<(String,)> =
        sqlx::query_as("SELECT u.guid FROM user_strategies us JOIN users u ON u.id = us.user_id WHERE us.strategy_id = ?")
            .bind(sid.0)
            .fetch_all(&state.pool)
            .await?;
    let devices: Vec<(String,)> =
        sqlx::query_as("SELECT device_guid FROM device_strategies WHERE strategy_id = ?")
            .bind(sid.0)
            .fetch_all(&state.pool)
            .await?;
    let groups: Vec<(String,)> =
        sqlx::query_as("SELECT dg.guid FROM device_group_strategies dgs JOIN device_groups dg ON dg.id = dgs.device_group_id WHERE dgs.strategy_id = ?")
            .bind(sid.0)
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(json!({
        "users": users.into_iter().map(|(g,)| g).collect::<Vec<_>>(),
        "devices": devices.into_iter().map(|(g,)| g).collect::<Vec<_>>(),
        "device_groups": groups.into_iter().map(|(g,)| g).collect::<Vec<_>>(),
    })))
}

/// 可用的用戶端設定鍵目錄（供前端勾選/填寫）。
pub(crate) const ALLOWED_DEVICE_SETTINGS: &[&str] = &[
    "enable-keyboard",
    "enable-clipboard",
    "enable-file-transfer",
    "enable-audio",
    "enable-camera",
    "enable-terminal",
    "enable-tunnel",
    "enable-remote-restart",
    "allow-remote-config-modification",
    "allow-auto-disconnect",
    "auto-disconnect-timeout",
    "enable-remote-printer",
    "enable-privacy-mode",
    "enable-record-session",
    "enable-block-input",
    "allow-auto-record-incoming",
    "id-whitelist",
];

pub(crate) const LEGACY_DEVICE_SETTINGS: &[(&str, &str)] = &[
    ("allow-clipboard", "enable-clipboard"),
    ("allow-file-transfer", "enable-file-transfer"),
    ("allow-restart", "enable-remote-restart"),
    ("allow-remote-restart", "enable-remote-restart"),
    ("enable-record", "enable-record-session"),
    ("block-input", "enable-block-input"),
    ("allow-remote-printing", "enable-remote-printer"),
    ("allow-auto-record", "allow-auto-record-incoming"),
];

pub async fn catalog(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "strategies:list").await?;
    // 常見的用戶端設定鍵（對應 RustDesk 用戶端「安全/其他」設定）
    Ok(Json(json!({
        "options": [
            { "key": "enable-clipboard", "label": "允許剪貼簿", "type": "bool" },
            { "key": "enable-file-transfer", "label": "允許檔案傳輸", "type": "bool" },
            { "key": "enable-audio", "label": "啟用音訊", "type": "bool" },
            { "key": "enable-camera", "label": "啟用攝影機", "type": "bool" },
            { "key": "enable-terminal", "label": "啟用終端機", "type": "bool" },
            { "key": "enable-tunnel", "label": "啟用 TCP 通道", "type": "bool" },
            { "key": "enable-remote-restart", "label": "允許遠端重新啟動", "type": "bool" },
            { "key": "enable-record-session", "label": "允許錄製工作階段", "type": "bool" },
            { "key": "enable-block-input", "label": "封鎖使用者輸入", "type": "bool" },
            { "key": "allow-remote-config-modification", "label": "允許遠端配置修改", "type": "bool" },
        ]
    })))
}
