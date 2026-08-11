//! 管理端點 — 目前登入者的個人偏好。路徑掛在 /api/admin/me 底下。

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{AppState, ConsoleUser};
use crate::error::ApiError;

/// 目前登入者偏好（目前只有時區；空字串 = 未設定）。
pub async fn get_my_timezone(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let tz: (String,) = sqlx::query_as("SELECT timezone FROM users WHERE id = ?")
        .bind(user.0.sub)
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(json!({ "timezone": tz.0 })))
}

#[derive(Deserialize)]
pub struct SetTimezoneReq {
    /// IANA 時區名稱；空字串表示清除（使用瀏覽器預設）
    #[serde(default)]
    pub timezone: String,
}

/// 更新目前登入者的時區偏好。
pub async fn set_my_timezone(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SetTimezoneReq>,
) -> Result<Json<Value>, ApiError> {
    let tz: String = body.timezone.trim().chars().take(64).collect();
    sqlx::query("UPDATE users SET timezone = ? WHERE id = ?")
        .bind(&tz)
        .bind(user.0.sub)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "user_update_timezone",
        &format!(
            "更新時區偏好為「{}」",
            if tz.is_empty() {
                "瀏覽器預設"
            } else {
                &tz
            }
        ),
    )
    .await;
    Ok(Json(json!({ "timezone": tz })))
}
