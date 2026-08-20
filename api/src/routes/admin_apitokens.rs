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
    pub permissions: String,
    pub expires_at: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateTokenReq {
    pub name: String,
    /// 授權的權限鍵清單（與 admin_roles 同詞彙）；空 = 僅可唯讀查詢稽核日誌。
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
    /// 到期時間（選填，ISO-8601）。缺省 = 永不過期。
    #[serde(default)]
    pub expires_at: Option<String>,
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
                    DATE_FORMAT(last_used_at, '%Y-%m-%dT%H:%i:%s') AS last_used_at,
                    permissions,
                    DATE_FORMAT(expires_at, '%Y-%m-%dT%H:%i:%s') AS expires_at
             FROM api_tokens ORDER BY id DESC",
        )
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT guid, name, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    DATE_FORMAT(last_used_at, '%Y-%m-%dT%H:%i:%s') AS last_used_at,
                    permissions,
                    DATE_FORMAT(expires_at, '%Y-%m-%dT%H:%i:%s') AS expires_at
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
    // 驗證權限鍵都在目錄內；非管理員只能授予自己擁有的權限子集。
    let allowed = super::admin_roles::perm_catalog()
        .into_iter()
        .flat_map(|g| g.perms.into_iter().map(|p| p.key.to_string()))
        .collect::<Vec<String>>();
    let perms = match &body.permissions {
        None => String::new(),
        Some(list) => {
            for p in list {
                if !allowed.contains(p) {
                    return Err(ApiError::bad_request(format!("無效的權限鍵：{p}")));
                }
            }
            if !user.0.is_admin {
                let own = super::load_perms(&state.pool, user.0.sub, false).await;
                if !list.iter().all(|p| own.contains(p)) {
                    return Err(ApiError::forbidden("只能授予自己擁有的權限"));
                }
            }
            list.join(",")
        }
    };
    // 解析過期時間（選填）
    let expires = match &body.expires_at {
        None => None,
        Some(s) => Some(parse_expiry(s)?),
    };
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
    sqlx::query(
        "INSERT INTO api_tokens (guid, name, token_hash, created_by, permissions, expires_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&guid)
    .bind(body.name.trim())
    .bind(&hash)
    .bind(user.0.sub)
    .bind(&perms)
    .bind(expires)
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
        json!({ "guid": guid, "name": body.name.trim(), "token": token, "permissions": perms }),
    ))
}

/// 解析 ISO-8601 到期字串為 chrono NaiveDateTime（無時區，與 DB DATETIME 一致）。
/// 接受 `YYYY-MM-DDTHH:MM:SS`、`YYYY-MM-DDTHH:MM`（datetime-local 輸出）或只給日期。無效回 400。
fn parse_expiry(s: &str) -> Result<chrono::NaiveDateTime, ApiError> {
    let s = s.trim();
    if s.is_empty() {
        return Err(ApiError::bad_request("expires_at 不能為空"));
    }
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        return Ok(dt);
    }
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M") {
        return Ok(dt);
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(d.and_hms_opt(23, 59, 59).unwrap());
    }
    if let Ok(secs) = s.parse::<i64>() {
        // Unix 時間戳（秒）
        if let Some(dt) = chrono::DateTime::from_timestamp(secs, 0) {
            return Ok(dt.naive_utc());
        }
    }
    Err(ApiError::bad_request(
        "expires_at 格式錯誤，請用 YYYY-MM-DDTHH:MM:SS 或 YYYY-MM-DD",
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

/// 解析成功的 API token 身分。`perms` 為逗號分隔的權限鍵（空 = 僅稽核查詢）。
#[derive(Clone)]
pub struct ApiTokenSession {
    pub token_id: i64,
    pub user_id: i64,
    pub is_admin: bool,
    pub permissions: Vec<String>,
}

/// 比對 API token 明文並回傳完整 session（含 creator 身分與權限）。
/// 檢查：hash 匹配、未過期（expires_at）、creator 未被停用。
/// 供 `/api/devices/cli`、`/api/devices/deploy`、Session extractor 共用。
pub async fn resolve_api_token(pool: &sqlx::MySqlPool, token: &str) -> Option<ApiTokenSession> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, token_hash FROM api_tokens ORDER BY id DESC LIMIT 100")
            .fetch_all(pool)
            .await
            .ok()?;
    let mut token_id = None;
    for (id, hash) in rows {
        if crate::tfa::verify_code(token, &hash) {
            token_id = Some(id);
            break;
        }
    }
    let token_id = token_id?;
    let row: Option<(i64, i8, Option<chrono::NaiveDateTime>, String, i64, bool)> = sqlx::query_as(
        "SELECT t.id, u.status, t.expires_at, t.permissions, u.id, u.is_admin
             FROM api_tokens t
             JOIN users u ON u.id = t.created_by
             WHERE t.id = ?",
    )
    .bind(token_id)
    .fetch_optional(pool)
    .await
    .ok()?;
    let (_, creator_status, expires_at, perms, user_id, is_admin) = row?;
    if creator_status == 0 {
        return None;
    }
    if let Some(exp) = expires_at {
        if chrono::Utc::now().naive_utc() > exp {
            return None; // 已過期
        }
    }
    let permissions = if perms.trim().is_empty() {
        Vec::new()
    } else {
        perms.split(',').map(|s| s.trim().to_string()).collect()
    };
    Some(ApiTokenSession {
        token_id,
        user_id,
        is_admin,
        permissions,
    })
}

/// 舊版簡易查詢（僅回傳 token id），保留給 `/api/audits/query` 等既有呼叫點；
/// 已含過期檢查。新程式請用 `resolve_api_token`。
pub async fn verify_api_token(pool: &sqlx::MySqlPool, token: &str) -> Option<i64> {
    resolve_api_token(pool, token).await.map(|s| s.token_id)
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
    let session = match resolve_api_token(&state.pool, &api_token).await {
        Some(s) => s,
        None => return Err(ApiError::unauthorized("Invalid token")),
    };
    let (user_id, is_admin) = (session.user_id, session.is_admin);
    // 權限：token 若指定了權限鍵，必須含 logs:view；未指定（舊 token）沿用建立者角色權限。
    if !session.permissions.is_empty() && !session.permissions.iter().any(|p| p == "logs:view") {
        return Err(ApiError::forbidden("Insufficient permission"));
    }
    if session.permissions.is_empty() {
        let _ = require_perm(&state.pool, user_id, is_admin, "logs:view").await?;
    }
    let only_admin = super::admin_settings::get_setting(&state.pool, "only_admin_can_view_logs")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if only_admin && !is_admin {
        return Err(ApiError::forbidden("只有管理員可以存取日誌"));
    }

    let _ = sqlx::query("UPDATE api_tokens SET last_used_at = NOW() WHERE id = ?")
        .bind(session.token_id)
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
