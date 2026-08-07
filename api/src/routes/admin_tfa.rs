//! 管理端點 — 2FA (TOTP) 設定。
//! 提供：查詢是否啟用、產生密鑰（含 QR URI）、啟用/停用、驗證碼驗證。

use axum::extract::{Path, State};
use axum::Json;
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::models::User;

/// 查詢使用者 2FA 狀態（是否已啟用）。
pub async fn status(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    let u: User = sqlx::query_as("SELECT * FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("用户不存在"))?;
    Ok(Json(
        json!({ "guid": guid, "enabled": u.tfa_enabled, "email": u.email }),
    ))
}

/// 產生新的 TOTP 密鑰與 QR URI（不立即啟用；需驗證碼後才啟用）。
pub async fn generate(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    let u: User = sqlx::query_as("SELECT * FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("用户不存在"))?;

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
    let u: User = sqlx::query_as("SELECT * FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("用户不存在"))?;

    if u.tfa_secret.is_empty() {
        return Err(ApiError::bad_request("尚未生成密鑰，请先调用生成接口"));
    }
    if !crate::tfa::verify_otp(&u.tfa_secret, &body.code) {
        return Err(ApiError::bad_request("验证码错误"));
    }

    sqlx::query("UPDATE users SET tfa_enabled = TRUE WHERE id = ?")
        .bind(u.id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({})))
}

/// 停用 2FA（管理員操作）。
pub async fn disable(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "users:manage_2fa").await?;
    sqlx::query("UPDATE users SET tfa_enabled = FALSE, tfa_secret = '' WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({})))
}
