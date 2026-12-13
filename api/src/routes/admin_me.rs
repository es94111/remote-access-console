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

#[derive(Deserialize)]
pub struct Reauth {
    #[serde(default)]
    proof: String,
}

async fn load_account(
    state: &AppState,
    user: &ConsoleUser,
) -> Result<crate::models::User, ApiError> {
    sqlx::query_as("SELECT * FROM users WHERE id = ? AND status <> 0 AND token_version = ?")
        .bind(user.0.sub)
        .bind(user.0.ver)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::unauthorized("請重新登入"))
}

pub async fn my_tfa(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let account = load_account(&state, &user).await?;
    Ok(Json(json!({
        "enabled": account.tfa_enabled,
        "sso_reauthenticated": user.0.sso_reauth_until.is_some_and(|until| until >= time::OffsetDateTime::now_utc().unix_timestamp()),
    })))
}

async fn reauthenticate(
    state: &AppState,
    session: &ConsoleUser,
    account: &crate::models::User,
    proof: &str,
) -> Result<(), ApiError> {
    if super::client::check_login_locked(state, &account.name).await {
        return Err(ApiError::forbidden("驗證嘗試過多，請稍候再試"));
    }
    // A-M3：SSO reauth 分支不得僅憑 JWT 內的舊 claim 放行。SSO 登入後 5 分鐘內的
    // `sso_reauth_until` 只代表「最近剛經 IdP 驗證過」，本次 step-up 仍需證明：
    // 有 TOTP 者驗 OTP；否則驗密碼。舊 claim 本身不是本次請求的證明。
    // review2-A N7（SSO-only 例外）：從未設定本地密碼（password_hash 為空）
    // 且未啟用 TOTP 的 SSO-only 使用者，沒有任何本地證明可用。對這類使用者，
    // 若 `sso_reauth_until` 仍在效期內，該值本身就是本次登入時 IdP 以
    // max_age=0、新鮮 auth_time（OIDC，N6 已強制 ≤5 分鐘）發出的新鮮驗證
    // 證明，或 SAML 斷言本身的新鮮驗證（R3-A1：saml_acs 簽發時即帶
    // now+300；SAML 斷言的 NotOnOrAfter 已驗證），接受它等同於接受一次
    // 剛完成的 SSO 重新驗證。效期過後必須先登出、再經 SSO 重新登入（會拿
    // 到新的 5 分鐘窗口），或請管理員協助設定本地密碼。
    // 有本地密碼的使用者一律不走此例外（必須驗密碼/TOTP），避免 M3 回歸。
    if !account.tfa_enabled
        && account.password_hash.trim().is_empty()
        && session
            .0
            .sso_reauth_until
            .is_some_and(|until| until >= time::OffsetDateTime::now_utc().unix_timestamp())
    {
        return Ok(());
    }
    let valid = if account.tfa_enabled {
        crate::tfa::verify_otp(&crate::secret::totp_plaintext(&account.tfa_secret), proof)
    } else {
        // 有本地密碼者一律驗密碼（SSO-only 例外已在上方處理並返回）。
        super::admin_ldap::authenticate(state, &account.name, proof)
            .await?
            .is_some_and(|verified| verified.id == account.id)
    };
    if !valid {
        super::client::detect_brute_force(state, &account.name).await;
        return Err(ApiError::forbidden("目前的密碼、驗證碼或 SSO 驗證已失效"));
    }
    Ok(())
}

pub async fn prepare_my_tfa(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<Reauth>,
) -> Result<Json<Value>, ApiError> {
    let account = load_account(&state, &user).await?;
    reauthenticate(&state, &user, &account, &body.proof).await?;
    let (secret, uri) = crate::tfa::generate_secret(&account.name, "RustDesk")?;
    // 待啟用密鑰同樣加密儲存（見 secret.rs）；confirm 時以解密後的值驗證 OTP。
    let stored =
        crate::secret::encrypt_stored(&secret).map_err(|e| ApiError::internal(e.to_string()))?;
    let res = sqlx::query("UPDATE users SET tfa_pending_secret = ?, tfa_pending_until = TIMESTAMPADD(MINUTE, 5, UTC_TIMESTAMP())
         WHERE id = ? AND status <> 0 AND token_version = ?")
        .bind(&stored).bind(account.id).bind(user.0.ver).execute(&state.pool).await?;
    if res.rows_affected() != 1 {
        return Err(ApiError::unauthorized("請重新登入"));
    }
    Ok(Json(json!({ "secret": secret, "otpauth_uri": uri })))
}

#[derive(Deserialize)]
pub struct Confirm {
    code: String,
}

pub async fn confirm_my_tfa(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<Confirm>,
) -> Result<Json<Value>, ApiError> {
    let account = load_account(&state, &user).await?;
    if super::client::check_login_locked(&state, &account.name).await {
        return Err(ApiError::forbidden("驗證嘗試過多，請稍候再試"));
    }
    let secret: Option<String> = sqlx::query_scalar(
        "SELECT tfa_pending_secret FROM users WHERE id = ? AND tfa_pending_until > UTC_TIMESTAMP()",
    )
    .bind(account.id)
    .fetch_optional(&state.pool)
    .await?
    .flatten();
    let secret = secret.ok_or_else(|| ApiError::bad_request("設定已過期，請重新產生密鑰"))?;
    if !crate::tfa::verify_otp(&crate::secret::totp_plaintext(&secret), &body.code) {
        super::client::detect_brute_force(&state, &account.name).await;
        return Err(ApiError::bad_request("新驗證碼錯誤"));
    }
    let codes = crate::tfa::generate_backup_codes(8);
    let hashes = codes
        .iter()
        .map(|code| crate::tfa::hash_code(code))
        .collect::<Result<Vec<_>, _>>()?;
    let mut tx = state.pool.begin().await?;
    let updated = sqlx::query("UPDATE users SET tfa_enabled = TRUE, tfa_secret = tfa_pending_secret,
        tfa_enabled_at = UTC_TIMESTAMP(), tfa_pending_secret = NULL, tfa_pending_until = NULL, token_version = token_version + 1
        WHERE id = ? AND status <> 0 AND token_version = ? AND BINARY tfa_pending_secret = BINARY ? AND tfa_pending_until > UTC_TIMESTAMP()")
        .bind(account.id).bind(user.0.ver).bind(secret).execute(&mut *tx).await?;
    if updated.rows_affected() != 1 {
        return Err(ApiError::bad_request("設定已過期，請重新產生密鑰"));
    }
    sqlx::query("DELETE FROM tfa_backup_codes WHERE user_id = ?")
        .bind(account.id)
        .execute(&mut *tx)
        .await?;
    for hash in hashes {
        sqlx::query("INSERT INTO tfa_backup_codes (user_id, code_hash) VALUES (?, ?)")
            .bind(account.id)
            .bind(hash)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    super::log_console(&state.pool, account.id, "tfa_self_enable", "更新自己的 2FA").await;
    Ok(Json(json!({ "codes": codes })))
}

pub async fn disable_my_tfa(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<Reauth>,
) -> Result<Json<Value>, ApiError> {
    let account = load_account(&state, &user).await?;
    if super::admin_settings::get_setting(&state.pool, "tfa_enforced")
        .await
        .as_deref()
        == Some("true")
    {
        return Err(ApiError::forbidden("伺服器要求保留 2FA"));
    }
    reauthenticate(&state, &user, &account, &body.proof).await?;
    let mut tx = state.pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE users SET tfa_enabled = FALSE, tfa_secret = '', tfa_enabled_at = NULL,
         tfa_pending_secret = NULL, tfa_pending_until = NULL, token_version = token_version + 1
         WHERE id = ? AND status <> 0 AND token_version = ?",
    )
    .bind(account.id)
    .bind(user.0.ver)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(ApiError::unauthorized("請重新登入"));
    }
    sqlx::query("DELETE FROM tfa_backup_codes WHERE user_id = ?")
        .bind(account.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    super::log_console(
        &state.pool,
        account.id,
        "tfa_self_disable",
        "停用自己的 2FA",
    )
    .await;
    Ok(Json(json!({})))
}
