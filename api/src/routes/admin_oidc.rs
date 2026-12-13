//! 管理端點 — OIDC（OpenID Connect）身分整合設定。
//! 設定存 `settings` k/v 表。登入流程在 client.rs 的 oauth 分支與
//! `/api/oauth/redirect`、`/api/oauth/callback` 端點實作。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::{get_setting, set_setting};

const K_ENABLED: &str = "oidc_enabled";
const K_ISSUER: &str = "oidc_issuer";
const K_CLIENT_ID: &str = "oidc_client_id";
const K_CLIENT_SECRET: &str = "oidc_client_secret";
const K_SCOPES: &str = "oidc_scopes";
const K_DISPLAY_NAME: &str = "oidc_display_name";

/// OIDC 設定（讀取；不回 client_secret 明文）。
#[derive(Serialize, Deserialize)]
pub struct OidcConfigOut {
    pub oidc_enabled: bool,
    pub oidc_issuer: String,
    pub oidc_client_id: String,
    pub oidc_scopes: String,
    pub oidc_display_name: String,
    /// 是否已設定 client_secret（不回傳明文）
    pub has_secret: bool,
}

/// OIDC 設定（寫入；secret 留空則保留原值）。
#[derive(Deserialize)]
pub struct OidcConfigSetReq {
    #[serde(default)]
    pub oidc_enabled: bool,
    #[serde(default)]
    pub oidc_issuer: String,
    #[serde(default)]
    pub oidc_client_id: String,
    #[serde(default)]
    pub oidc_client_secret: String,
    #[serde(default)]
    pub oidc_scopes: String,
    #[serde(default)]
    pub oidc_display_name: String,
}

/// 內部完整設定（含 secret），供登入流程使用。
#[derive(Debug, Clone, Default)]
pub struct OidcFull {
    pub enabled: bool,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
    pub display_name: String,
}

impl OidcFull {
    /// 從 settings 表讀取完整設定（含 secret）。
    pub async fn load(pool: &sqlx::MySqlPool) -> Self {
        Self {
            enabled: get_setting(pool, K_ENABLED)
                .await
                .and_then(|s| s.parse::<bool>().ok())
                .unwrap_or(false),
            issuer: get_setting(pool, K_ISSUER).await.unwrap_or_default(),
            client_id: get_setting(pool, K_CLIENT_ID).await.unwrap_or_default(),
            client_secret: get_setting(pool, K_CLIENT_SECRET).await.unwrap_or_default(),
            scopes: get_setting(pool, K_SCOPES)
                .await
                .unwrap_or_else(|| "openid profile email".into()),
            display_name: get_setting(pool, K_DISPLAY_NAME)
                .await
                .unwrap_or_else(|| "SSO".into()),
        }
    }

    pub fn is_configured(&self) -> bool {
        self.enabled
            && !self.issuer.is_empty()
            && !self.client_id.is_empty()
            && !self.client_secret.is_empty()
    }
}

/// 讀取 OIDC 設定（不回 secret 明文）。
pub async fn get_oidc_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<OidcConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "oidc:view").await?;
    let cfg = OidcFull::load(&state.pool).await;
    Ok(Json(OidcConfigOut {
        oidc_enabled: cfg.enabled,
        oidc_issuer: cfg.issuer,
        oidc_client_id: cfg.client_id,
        oidc_scopes: cfg.scopes,
        oidc_display_name: cfg.display_name,
        has_secret: !cfg.client_secret.is_empty(),
    }))
}

/// 寫入 OIDC 設定。secret 留空則保留原值。
pub async fn set_oidc_config(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<OidcConfigSetReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "oidc:update").await?;
    // A-H10：OIDC 設定僅限真正管理員（可換 IdP 接管非管理員帳號）。
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    set_setting(&state.pool, K_ENABLED, &body.oidc_enabled.to_string()).await?;
    set_setting(&state.pool, K_ISSUER, body.oidc_issuer.trim()).await?;
    set_setting(&state.pool, K_CLIENT_ID, body.oidc_client_id.trim()).await?;
    if !body.oidc_client_secret.is_empty() {
        set_setting(&state.pool, K_CLIENT_SECRET, body.oidc_client_secret.trim()).await?;
    }
    set_setting(
        &state.pool,
        K_SCOPES,
        if body.oidc_scopes.trim().is_empty() {
            "openid profile email"
        } else {
            body.oidc_scopes.trim()
        },
    )
    .await?;
    set_setting(&state.pool, K_DISPLAY_NAME, body.oidc_display_name.trim()).await?;
    super::log_console(&state.pool, user.0.sub, "settings_oidc", "更新 OIDC 設定").await;
    Ok(Json(json!({})))
}

/// 測試 OIDC：向 issuer 的 `.well-known/openid-configuration` 探測。
pub async fn test_oidc(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "oidc:update").await?;
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    let cfg = OidcFull::load(&state.pool).await;
    if cfg.issuer.trim().is_empty() {
        return Err(ApiError::bad_request("OIDC issuer 尚未設定"));
    }
    let url = format!(
        "{}/.well-known/openid-configuration",
        cfg.issuer.trim().trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| ApiError::internal(format!("HTTP client 建立失敗: {e}")))?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("無法連線 issuer: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::bad_request(format!(
            "issuer 回應非 2xx（{status}）"
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::bad_request(format!("解析 discovery 文件失敗: {e}")))?;
    let auth = body
        .get("authorization_endpoint")
        .and_then(Value::as_str)
        .unwrap_or("");
    let token = body
        .get("token_endpoint")
        .and_then(Value::as_str)
        .unwrap_or("");
    let userinfo = body
        .get("userinfo_endpoint")
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(Json(json!({
        "ok": true,
        "issuer": body.get("issuer").and_then(Value::as_str).unwrap_or(""),
        "authorization_endpoint": auth,
        "token_endpoint": token,
        "userinfo_endpoint": userinfo,
    })))
}
