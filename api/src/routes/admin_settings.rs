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

/// TOTP 強制設定：enforced=true 表示所有未啟用 2FA 的使用者登入被拒。
#[derive(Serialize, Deserialize)]
pub struct TfaEnforcedOut {
    pub tfa_enforced: bool,
}

/// 讀取是否強制所有使用者啟用 2FA。
pub async fn get_tfa_enforced(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<TfaEnforcedOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let v = get_setting(&state.pool, "tfa_enforced")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    Ok(Json(TfaEnforcedOut { tfa_enforced: v }))
}

/// 設定是否強制所有使用者啟用 2FA。
pub async fn set_tfa_enforced(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<TfaEnforcedOut>,
) -> Result<Json<TfaEnforcedOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    set_setting(&state.pool, "tfa_enforced", &body.tfa_enforced.to_string()).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_tfa_enforced",
        &format!("設定 2FA 強制 = {}", body.tfa_enforced),
    )
    .await;
    Ok(Json(TfaEnforcedOut {
        tfa_enforced: body.tfa_enforced,
    }))
}

/// 登入策略設定。
#[derive(Serialize, Deserialize)]
pub struct LoginPolicyOut {
    pub password_min_length: i64,
    pub password_require_special: bool,
    pub login_max_attempts: i64,
}

/// 讀取登入策略。
pub async fn get_login_policy(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<LoginPolicyOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let password_min_length = get_setting(&state.pool, "password_min_length")
        .await
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(8);
    let login_max_attempts = get_setting(&state.pool, "login_max_attempts")
        .await
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(10);
    let password_require_special = get_setting(&state.pool, "password_require_special")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    Ok(Json(LoginPolicyOut {
        password_min_length,
        password_require_special,
        login_max_attempts,
    }))
}

/// 設定登入策略。
pub async fn set_login_policy(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<LoginPolicyOut>,
) -> Result<Json<LoginPolicyOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    let min_len = body.password_min_length.clamp(4, 64);
    let attempts = body.login_max_attempts.clamp(1, 100);
    set_setting(&state.pool, "password_min_length", &min_len.to_string()).await?;
    set_setting(
        &state.pool,
        "password_require_special",
        &body.password_require_special.to_string(),
    )
    .await?;
    set_setting(&state.pool, "login_max_attempts", &attempts.to_string()).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_login_policy",
        "更新登入策略",
    )
    .await;
    Ok(Json(LoginPolicyOut {
        password_min_length: min_len,
        password_require_special: body.password_require_special,
        login_max_attempts: attempts,
    }))
}

/// SMTP 設定（不回傳密碼明文，密碼僅供寫入）。
#[derive(Serialize, Deserialize)]
pub struct SmtpConfigOut {
    /// 提供者：`smtp` 或 `zeabur`
    pub provider: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_user: String,
    pub smtp_from: String,
    /// Zeabur 寄件人（已驗證網域位址）
    pub zeabur_from: String,
    /// 是否已設定 Zeabur API Key（不回傳明文）
    pub has_zeabur_key: bool,
    /// 是否已設定（代表寄信可用）
    pub configured: bool,
}

/// 讀取 SMTP 設定（不回傳 smtp_pass / zeabur_api_key）。
pub async fn get_smtp_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<SmtpConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let cfg = crate::smtp::SmtpConfig::load(&state.pool).await;
    let configured = cfg.is_configured();
    Ok(Json(SmtpConfigOut {
        provider: cfg.provider,
        smtp_host: cfg.host,
        smtp_port: cfg.port,
        smtp_user: cfg.user,
        smtp_from: cfg.from,
        zeabur_from: cfg.zeabur_from,
        has_zeabur_key: !cfg.zeabur_api_key.is_empty(),
        configured,
    }))
}

/// 寫入 SMTP 設定。pass / zeabur_api_key 可留空表示不變更。
#[derive(Deserialize)]
pub struct SmtpConfigSetReq {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub smtp_host: String,
    pub smtp_port: u16,
    #[serde(default)]
    pub smtp_user: String,
    #[serde(default)]
    pub smtp_pass: String,
    #[serde(default)]
    pub smtp_from: String,
    #[serde(default)]
    pub zeabur_api_key: String,
    #[serde(default)]
    pub zeabur_from: String,
}

/// 設定 SMTP。
pub async fn set_smtp_config(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SmtpConfigSetReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    let provider = if body.provider == "zeabur" {
        "zeabur"
    } else {
        "smtp"
    };
    set_setting(&state.pool, "smtp_provider", provider).await?;
    set_setting(&state.pool, "smtp_host", &body.smtp_host).await?;
    set_setting(&state.pool, "smtp_port", &body.smtp_port.to_string()).await?;
    set_setting(&state.pool, "smtp_user", &body.smtp_user).await?;
    set_setting(&state.pool, "smtp_from", &body.smtp_from).await?;
    set_setting(&state.pool, "zeabur_from", &body.zeabur_from).await?;
    // pass 留空則保留原值
    if !body.smtp_pass.is_empty() {
        set_setting(&state.pool, "smtp_pass", &body.smtp_pass).await?;
    }
    // zeabur_api_key 留空則保留原值
    if !body.zeabur_api_key.is_empty() {
        set_setting(&state.pool, "zeabur_api_key", &body.zeabur_api_key).await?;
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_smtp",
        &format!("更新寄信設定（提供者：{provider}）"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct SmtpTestReq {
    #[serde(default)]
    pub to: String,
}

/// 測試寄信。回寄到指定信箱（或自己）的測試郵件；Zeabur 提供者回傳 email_id。
pub async fn test_smtp(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SmtpTestReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    let cfg = crate::smtp::SmtpConfig::load(&state.pool).await;
    if !cfg.is_configured() {
        return Err(ApiError::bad_request("寄信設定尚未完成"));
    }
    let to = if body.to.trim().is_empty() {
        if cfg.provider == "zeabur" {
            cfg.zeabur_from.clone()
        } else {
            cfg.from.clone()
        }
    } else {
        body.to.trim().to_string()
    };
    let email_id = crate::smtp::send_email(
        &cfg,
        &to,
        "RustDesk 寄信測試",
        "這是一封測試郵件，若你收到代表寄信設定正確。",
    )
    .await
    .map_err(|e| ApiError::bad_request(e.to_string()))?;
    // 寫入寄信紀錄
    let _ = sqlx::query(
        "INSERT INTO email_logs (email_id, provider, recipient, subject, status)
         VALUES (?, ?, ?, 'RustDesk 寄信測試', 'sent')",
    )
    .bind(email_id.clone().unwrap_or_default())
    .bind(&cfg.provider)
    .bind(&to)
    .execute(&state.pool)
    .await;
    Ok(Json(json!({
        "sent": true,
        "to": to,
        "email_id": email_id.unwrap_or_default(),
    })))
}

/// 寄信紀錄（含 Zeabur 即時狀態）。
#[derive(Serialize)]
pub struct EmailLogOut {
    pub id: i64,
    pub email_id: String,
    pub provider: String,
    pub recipient: String,
    pub subject: String,
    pub status: String,
    pub created_at: String,
}

/// 列出最近寄信紀錄（最多 100 筆）。
pub async fn list_email_logs(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let rows: Vec<(
        i64,
        String,
        String,
        String,
        String,
        String,
        chrono::NaiveDateTime,
    )> = sqlx::query_as(
        "SELECT id, email_id, provider, recipient, subject, status, created_at
             FROM email_logs ORDER BY id DESC LIMIT 100",
    )
    .fetch_all(&state.pool)
    .await?;
    let logs: Vec<EmailLogOut> = rows
        .into_iter()
        .map(
            |(id, email_id, provider, recipient, subject, status, created_at)| EmailLogOut {
                id,
                email_id,
                provider,
                recipient,
                subject,
                status,
                created_at: created_at.to_string(),
            },
        )
        .collect();
    Ok(Json(json!({ "logs": logs })))
}

/// 查詢單筆寄信紀錄的 Zeabur 即時狀態。
pub async fn email_log_status(
    State(state): State<AppState>,
    user: ConsoleUser,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT email_id, provider FROM email_logs WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let Some((email_id, provider)) = row else {
        return Err(ApiError::not_found("寄信紀錄不存在"));
    };
    if provider != "zeabur" || email_id.is_empty() {
        return Ok(Json(
            json!({ "id": id, "provider": provider, "status": "sent" }),
        ));
    }
    let cfg = crate::smtp::SmtpConfig::load(&state.pool).await;
    let detail = crate::smtp::zeabur_email_status(&cfg, &email_id)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(
        json!({ "id": id, "provider": provider, "email_id": email_id, "detail": detail }),
    ))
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
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_audit_retention",
        &format!("設定審計日誌保留天數 = {days}"),
    )
    .await;
    Ok(Json(json!({ "audit_retention_days": days })))
}

/// 「其他」開關設定：只有管理員可存取日誌 / 停用取得可存取裝置 / 允許非管理員共享通訊錄到其他群組。
#[derive(Serialize, Deserialize)]
pub struct OtherSwitches {
    pub only_admin_can_view_logs: bool,
    pub disable_accessible_devices: bool,
    /// 預設 true（與官方一致）
    pub allow_share_ab_cross_group: bool,
}

pub async fn get_other_switches(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<OtherSwitches>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    Ok(Json(OtherSwitches {
        only_admin_can_view_logs: get_setting(&state.pool, "only_admin_can_view_logs")
            .await
            .and_then(|s| s.parse::<bool>().ok())
            .unwrap_or(false),
        disable_accessible_devices: get_setting(&state.pool, "disable_accessible_devices")
            .await
            .and_then(|s| s.parse::<bool>().ok())
            .unwrap_or(false),
        allow_share_ab_cross_group: get_setting(&state.pool, "allow_share_ab_cross_group")
            .await
            .and_then(|s| s.parse::<bool>().ok())
            .unwrap_or(true),
    }))
}

pub async fn set_other_switches(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<OtherSwitches>,
) -> Result<Json<OtherSwitches>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    set_setting(
        &state.pool,
        "only_admin_can_view_logs",
        &body.only_admin_can_view_logs.to_string(),
    )
    .await?;
    set_setting(
        &state.pool,
        "disable_accessible_devices",
        &body.disable_accessible_devices.to_string(),
    )
    .await?;
    set_setting(
        &state.pool,
        "allow_share_ab_cross_group",
        &body.allow_share_ab_cross_group.to_string(),
    )
    .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_other",
        "更新其他設定開關",
    )
    .await;
    Ok(Json(body))
}

/// 部署時自動加入通訊錄的預設值。
#[derive(Serialize, Deserialize)]
pub struct DeploymentPreset {
    pub address_book_name: String,
    pub tag: String,
    pub alias: String,
    pub password: String,
    pub note: String,
}

pub async fn get_deployment_preset(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<DeploymentPreset>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    Ok(Json(DeploymentPreset {
        address_book_name: get_setting(&state.pool, "preset_address_book_name")
            .await
            .unwrap_or_default(),
        tag: get_setting(&state.pool, "preset_tag")
            .await
            .unwrap_or_default(),
        alias: get_setting(&state.pool, "preset_alias")
            .await
            .unwrap_or_default(),
        password: get_setting(&state.pool, "preset_password")
            .await
            .unwrap_or_default(),
        note: get_setting(&state.pool, "preset_note")
            .await
            .unwrap_or_default(),
    }))
}

pub async fn set_deployment_preset(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<DeploymentPreset>,
) -> Result<Json<DeploymentPreset>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    set_setting(
        &state.pool,
        "preset_address_book_name",
        body.address_book_name.trim(),
    )
    .await?;
    set_setting(&state.pool, "preset_tag", body.tag.trim()).await?;
    set_setting(&state.pool, "preset_alias", body.alias.trim()).await?;
    set_setting(&state.pool, "preset_password", &body.password).await?;
    set_setting(&state.pool, "preset_note", body.note.trim()).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_deployment_preset",
        "更新部署預設",
    )
    .await;
    Ok(Json(body))
}
