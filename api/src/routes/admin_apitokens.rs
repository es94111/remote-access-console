//! 管理端點 — API Token（程式化查詢稽核日誌用）。
//! token 明文只在建立時回傳一次；之後以 hash 比對。
//! 查詢時帶 ?api_token=<明文> 即可（不需 Bearer）。

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

#[derive(Serialize, sqlx::FromRow)]
pub struct ApiTokenOut {
    pub guid: String,
    pub name: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateTokenReq {
    pub name: String,
}

/// 列出所有 token（不含 hash）。
pub async fn list_tokens(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<ApiTokenOut>>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "api-tokens:manage",
    )
    .await?;
    let rows: Vec<ApiTokenOut> = if user.0.is_admin {
        sqlx::query_as(
            "SELECT guid, name, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    DATE_FORMAT(last_used_at, '%Y-%m-%dT%H:%i:%s') AS last_used_at
             FROM api_tokens ORDER BY id DESC",
        )
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT guid, name, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    DATE_FORMAT(last_used_at, '%Y-%m-%dT%H:%i:%s') AS last_used_at
             FROM api_tokens WHERE created_by = ? ORDER BY id DESC",
        )
        .bind(user.0.sub)
        .fetch_all(&state.pool)
        .await?
    };
    Ok(Json(rows))
}

/// 建立 token。回明文一次。
pub async fn create_token(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateTokenReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "api-tokens:manage",
    )
    .await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    // 產生隨機明文 token（48 bytes base64url），用 OsRng 避免版本相依
    let token = {
        let mut bytes = [0u8; 48];
        use rand::RngCore;
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    };
    let hash = crate::tfa::hash_code(&token).map_err(|e| ApiError::internal(e.to_string()))?;
    sqlx::query("INSERT INTO api_tokens (guid, name, token_hash, created_by) VALUES (?, ?, ?, ?)")
        .bind(&guid)
        .bind(body.name.trim())
        .bind(&hash)
        .bind(user.0.sub)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "api_token_create",
        &format!("建立 API Token {}", body.name.trim()),
    )
    .await;
    Ok(Json(
        json!({ "guid": guid, "name": body.name.trim(), "token": token }),
    ))
}

/// 刪除 token。
pub async fn delete_token(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "api-tokens:manage",
    )
    .await?;
    let res = if user.0.is_admin {
        sqlx::query("DELETE FROM api_tokens WHERE guid = ?")
            .bind(&guid)
            .execute(&state.pool)
            .await?
    } else {
        sqlx::query("DELETE FROM api_tokens WHERE guid = ? AND created_by = ?")
            .bind(&guid)
            .bind(user.0.sub)
            .execute(&state.pool)
            .await?
    };
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("token 不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "api_token_delete",
        &format!("刪除 API Token {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct ApiTokenQuery {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
    #[serde(default)]
    pub kind: Option<String>,
}

/// 比對 API token 明文，回傳對應的 token id；無匹配回 None。
/// 供 `/api/devices/cli`、`/api/devices/deploy` 等用戶端指令列端點共用。
pub async fn verify_api_token(pool: &sqlx::MySqlPool, token: &str) -> Option<i64> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, token_hash FROM api_tokens ORDER BY id DESC LIMIT 100")
            .fetch_all(pool)
            .await
            .ok()?;
    for (id, hash) in rows {
        if crate::tfa::verify_code(token, &hash) {
            return Some(id);
        }
    }
    None
}

/// 以 API token 查詢稽核日誌（程式化存取，不需 Bearer）。
/// token 改經 `X-API-Token` header 傳遞（不放 query string，
/// 避免長期 token 洩漏到 Web server access log、瀏覽器歷史或 Referrer）。
/// 回傳與 /api/audits/:kind 相同形狀。
pub async fn query_by_token(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(q): Query<ApiTokenQuery>,
) -> Result<Json<Value>, ApiError> {
    let api_token = headers
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    let token_id = match verify_api_token(&state.pool, &api_token).await {
        Some(id) => id,
        None => return Err(ApiError::unauthorized("Invalid token")),
    };

    let creator: Option<(i64, bool, i8)> = sqlx::query_as(
        "SELECT u.id, u.is_admin, u.status
         FROM api_tokens t
         JOIN users u ON u.id = t.created_by
         WHERE t.id = ?",
    )
    .bind(token_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((user_id, is_admin, status)) = creator else {
        return Err(ApiError::unauthorized("Invalid token"));
    };
    if status == 0 {
        return Err(ApiError::unauthorized("Invalid token"));
    }
    let _ = require_perm(&state.pool, user_id, is_admin, "logs:view").await?;
    let only_admin = super::admin_settings::get_setting(&state.pool, "only_admin_can_view_logs")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if only_admin && !is_admin {
        return Err(ApiError::forbidden("只有管理員可以存取日誌"));
    }

    let _ = sqlx::query("UPDATE api_tokens SET last_used_at = NOW() WHERE id = ?")
        .bind(token_id)
        .execute(&state.pool)
        .await;

    let limit = q.limit.unwrap_or(50).clamp(1, 1000);
    let offset = q.offset.unwrap_or(0).max(0);
    let kind = q.kind.unwrap_or_else(|| "conn".to_string());
    let scope = super::load_scope(&state.pool, user_id, is_admin).await;
    let logs: Vec<crate::routes::admin_audits::AuditLogOut> = if is_admin || scope.has_global {
        sqlx::query_as(
            "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    a.user_id, a.device_id, a.kind, a.action, a.detail, a.note,
                    COALESCE(NULLIF(u.display_name, ''), u.name) AS user_name,
                    NULLIF(d.name, '') AS device_name
             FROM audit_logs a
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE a.kind = ? ORDER BY a.id DESC LIMIT ? OFFSET ?",
        )
        .bind(&kind)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    a.user_id, a.device_id, a.kind, a.action, a.detail, a.note,
                    COALESCE(NULLIF(u.display_name, ''), u.name) AS user_name,
                    NULLIF(d.name, '') AS device_name
             FROM audit_logs a
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE a.kind = ?
               AND (a.user_id = ? OR a.device_id IN (SELECT id FROM devices WHERE owner_user_id = ?))
             ORDER BY a.id DESC LIMIT ? OFFSET ?",
        )
        .bind(&kind)
        .bind(user_id)
        .bind(user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?
    };
    Ok(Json(json!({ "logs": logs })))
}
