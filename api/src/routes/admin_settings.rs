//! 管理端點 — 全域設定（settings 表）。
//! 目前存放審計日誌輪替天數。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

const AUDIT_RETENTION_KEY: &str = "audit_retention_days";

/// 讀取一個設定值。
pub async fn get_setting(pool: &sqlx::MySqlPool, key: &str) -> Option<String> {
    let row: Option<(String,)> = sqlx::query_as("SELECT svalue FROM settings WHERE skey = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()?;
    row.map(|(v,)| v)
}

/// 寫入一個設定值。
pub async fn set_setting(pool: &sqlx::MySqlPool, key: &str, value: &str) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO settings (skey, svalue) VALUES (?, ?)
         ON DUPLICATE KEY UPDATE svalue = VALUES(svalue)",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Serialize)]
pub struct SettingsOut {
    pub audit_retention_days: i64,
}

#[derive(Deserialize)]
pub struct AuditRetentionReq {
    pub days: i64,
}

/// 讀取審計輪替天數（預設 90）。
pub async fn get_audit_retention(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<SettingsOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let days = get_setting(&state.pool, AUDIT_RETENTION_KEY)
        .await
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(90);
    Ok(Json(SettingsOut {
        audit_retention_days: days,
    }))
}

/// 設定審計輪替天數。
pub async fn set_audit_retention(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<AuditRetentionReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    let days = body.days.clamp(1, 3650);
    set_setting(&state.pool, AUDIT_RETENTION_KEY, &days.to_string()).await?;
    Ok(Json(json!({ "audit_retention_days": days })))
}
