//! 管理端點 — 儀表板統計。
//! 提供使用者/設備/通訊錄/審計的總覽計數與近期活動。

use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

pub async fn stats(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "dashboard:view").await?;
    let users: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await?;
    let devices: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM devices")
        .fetch_one(&state.pool)
        .await?;
    let online_devices: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM devices WHERE last_online > NOW() - INTERVAL 5 MINUTE",
    )
    .fetch_one(&state.pool)
    .await?;
    let abs: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM address_books")
        .fetch_one(&state.pool)
        .await?;
    let audits: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_logs")
        .fetch_one(&state.pool)
        .await?;

    // 近期連線審計（最近 10 筆）
    let recent = sqlx::query_as::<_, (i64, String, String, String, Option<String>)>(
        "SELECT id, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                kind, action, detail FROM audit_logs ORDER BY id DESC LIMIT 10",
    )
    .fetch_all(&state.pool)
    .await?;
    let recent: Vec<Value> = recent
        .into_iter()
        .map(|(id, created_at, kind, action, detail)| {
            json!({ "id": id, "created_at": created_at, "kind": kind, "action": action, "detail": detail })
        })
        .collect();

    Ok(Json(json!({
        "users": users.0,
        "devices": devices.0,
        "online_devices": online_devices.0,
        "address_books": abs.0,
        "audit_logs": audits.0,
        "recent_audits": recent,
    })))
}
