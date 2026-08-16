//! 管理端點 — 2FA (TOTP) 設定。
//! 提供：查詢是否啟用、產生密鑰（含 QR URI）、啟用/停用、驗證碼驗證。

use axum::extract::{Path, State};
use axum::Json;
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::models::User;

/// 2FA 過期天數（官方預設 180 天未更新密鑰視為已過期）。
const TFA_EXPIRE_DAYS: i64 = 180;

/// 查詢使用者 2FA 狀態（是否已啟用、是否已過期）。
/// 官方 2FA 有 3 種狀態：未啟用、已啟用、已過期（180 天未更新密鑰）。
pub async fn status(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    super::require_user_in_scope(&state.pool, user.0.sub, user.0.is_admin, &guid).await?;
    let u: User = sqlx::query_as("SELECT * FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    // 過期狀態：已啟用但 tfa_enabled_at 距今超過 180 天。
    let expired = if u.tfa_enabled {
        let row: Option<(Option<chrono::NaiveDateTime>,)> =
            sqlx::query_as("SELECT tfa_enabled_at FROM users WHERE id = ?")
                .bind(u.id)
                .fetch_optional(&state.pool)
                .await?;
        match row.and_then(|(d,)| d) {
            Some(enabled_at) => {
                let now = chrono::Utc::now().naive_utc();
                (now - enabled_at).num_days() > TFA_EXPIRE_DAYS
            }
            // 舊資料沒有 tfa_enabled_at：以 tfa_secret 建立時間推估，無法得知則視為未過期。
            None => false,
        }
    } else {
        false
    };
    Ok(Json(json!({
        "guid": guid,
        "enabled": u.tfa_enabled,
        "expired": expired,
        "email": u.email,
    })))
}

/// 產生新的 TOTP 密鑰與 QR URI（不立即啟用；需驗證碼後才啟用）。
pub async fn generate(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    super::require_user_in_scope(&state.pool, user.0.sub, user.0.is_admin, &guid).await?;
    let u: User = sqlx::query_as("SELECT * FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;

    let account = if u.email.is_empty() { u.name } else { u.email };
    let (secret, uri) = crate::tfa::generate_secret(&account, "RustDesk")?;

    // 先存密鑰（未啟用）；啟用需驗證碼。
    sqlx::query("UPDATE users SET tfa_secret = ? WHERE id = ?")
        .bind(&secret)
        .bind(u.id)
        .execute(&state.pool)
        .await?;

    Ok(Json(json!({ "secret": secret, "otpauth_uri": uri })))
}

#[derive(serde::Deserialize)]
pub struct EnableReq {
    pub code: String,
}

/// 用驗證碼確認後啟用 2FA。
pub async fn enable(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
    Json(body): Json<EnableReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    super::require_user_in_scope(&state.pool, user.0.sub, user.0.is_admin, &guid).await?;
    let u: User = sqlx::query_as("SELECT * FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;

    if u.tfa_secret.is_empty() {
        return Err(ApiError::bad_request("尚未產生密鑰，請先呼叫產生介面"));
    }
    if !crate::tfa::verify_otp(&u.tfa_secret, &body.code) {
        return Err(ApiError::bad_request("驗證碼錯誤"));
    }

    sqlx::query(
        "UPDATE users
         SET tfa_enabled = TRUE, tfa_enabled_at = NOW(), token_version = token_version + 1
         WHERE id = ?",
    )
    .bind(u.id)
    .execute(&state.pool)
    .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "tfa_enable",
        &format!("啟用使用者 {guid} 的 2FA"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 停用 2FA（管理員操作）。
pub async fn disable(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    super::require_user_in_scope(&state.pool, user.0.sub, user.0.is_admin, &guid).await?;
    sqlx::query(
        "UPDATE users
         SET tfa_enabled = FALSE, tfa_secret = '', tfa_enabled_at = NULL,
             token_version = token_version + 1
         WHERE guid = ?",
    )
    .bind(&guid)
    .execute(&state.pool)
    .await?;
    // 一併清除該使用者的備用碼
    let uid: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?;
    if let Some((uid,)) = uid {
        let _ = sqlx::query("DELETE FROM tfa_backup_codes WHERE user_id = ?")
            .bind(uid)
            .execute(&state.pool)
            .await;
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "tfa_disable",
        &format!("停用使用者 {guid} 的 2FA"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 產生新的 2FA 備用碼（一次性顯示明文）。會先清掉舊的備用碼。
pub async fn generate_backup_codes(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    super::require_user_in_scope(&state.pool, user.0.sub, user.0.is_admin, &guid).await?;
    let uid: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;

    // 清掉舊備用碼，產生新的
    let _ = sqlx::query("DELETE FROM tfa_backup_codes WHERE user_id = ?")
        .bind(uid.0)
        .execute(&state.pool)
        .await;
    let codes = crate::tfa::generate_backup_codes(8);
    for c in &codes {
        let hash = crate::tfa::hash_code(c)?;
        sqlx::query("INSERT INTO tfa_backup_codes (user_id, code_hash) VALUES (?, ?)")
            .bind(uid.0)
            .bind(&hash)
            .execute(&state.pool)
            .await?;
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "tfa_backup_codes",
        &format!("為使用者 {guid} 產生新的 2FA 備用碼"),
    )
    .await;
    Ok(Json(json!({ "codes": codes })))
}
