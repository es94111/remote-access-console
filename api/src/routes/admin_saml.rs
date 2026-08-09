//! 管理端點 — SAML 2.0 SSO 身分整合設定。
//! 設定存 `settings` k/v 表。登入流程在 client.rs 的
//! `/api/saml/redirect`、`/api/saml/acs` 端點實作。
//! 先做 SP-initiated（Redirect 到 IdP → ACS 回呼）。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::{get_setting, set_setting};

const K_ENABLED: &str = "saml_enabled";
const K_ENTITY_ID: &str = "saml_entity_id";
const K_METADATA_URL: &str = "saml_idp_metadata_url";
const K_SSO_URL: &str = "saml_idp_sso_url";
const K_ACS_URL: &str = "saml_acs_url";
const K_CERT: &str = "saml_cert";
const K_DISPLAY_NAME: &str = "saml_display_name";

/// SAML 設定（讀取；不回 cert 明文）。
#[derive(Serialize, Deserialize)]
pub struct SamlConfigOut {
    pub saml_enabled: bool,
    pub saml_entity_id: String,
    pub saml_idp_metadata_url: String,
    pub saml_idp_sso_url: String,
    pub saml_acs_url: String,
    pub saml_display_name: String,
    /// 是否已設定 IdP 公鑰（不回傳明文）
    pub has_cert: bool,
}

/// SAML 設定（寫入；cert 留空則保留原值）。
#[derive(Deserialize)]
pub struct SamlConfigSetReq {
    #[serde(default)]
    pub saml_enabled: bool,
    #[serde(default)]
    pub saml_entity_id: String,
    #[serde(default)]
    pub saml_idp_metadata_url: String,
    #[serde(default)]
    pub saml_idp_sso_url: String,
    #[serde(default)]
    pub saml_acs_url: String,
    #[serde(default)]
    pub saml_cert: String,
    #[serde(default)]
    pub saml_display_name: String,
}

/// 內部完整設定（含 cert），供登入流程使用。
#[derive(Debug, Clone, Default)]
pub struct SamlFull {
    pub enabled: bool,
    pub entity_id: String,
    pub idp_metadata_url: String,
    pub idp_sso_url: String,
    pub acs_url: String,
    pub cert: String,
    pub display_name: String,
}

impl SamlFull {
    /// 從 settings 表讀取完整設定（含 cert）。
    pub async fn load(pool: &sqlx::MySqlPool) -> Self {
        Self {
            enabled: get_setting(pool, K_ENABLED)
                .await
                .and_then(|s| s.parse::<bool>().ok())
                .unwrap_or(false),
            entity_id: get_setting(pool, K_ENTITY_ID).await.unwrap_or_default(),
            idp_metadata_url: get_setting(pool, K_METADATA_URL).await.unwrap_or_default(),
            idp_sso_url: get_setting(pool, K_SSO_URL).await.unwrap_or_default(),
            acs_url: get_setting(pool, K_ACS_URL).await.unwrap_or_default(),
            cert: get_setting(pool, K_CERT).await.unwrap_or_default(),
            display_name: get_setting(pool, K_DISPLAY_NAME)
                .await
                .unwrap_or_else(|| "SAML SSO".into()),
        }
    }

    pub fn is_configured(&self) -> bool {
        self.enabled
            && !self.entity_id.is_empty()
            && !self.idp_sso_url.is_empty()
            && !self.cert.is_empty()
    }
}

/// 讀取 SAML 設定（不回 cert 明文）。
pub async fn get_saml_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<SamlConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:view").await?;
    let cfg = SamlFull::load(&state.pool).await;
    Ok(Json(SamlConfigOut {
        saml_enabled: cfg.enabled,
        saml_entity_id: cfg.entity_id,
        saml_idp_metadata_url: cfg.idp_metadata_url,
        saml_idp_sso_url: cfg.idp_sso_url,
        saml_acs_url: cfg.acs_url,
        saml_display_name: cfg.display_name,
        has_cert: !cfg.cert.is_empty(),
    }))
}

/// 寫入 SAML 設定。cert 留空則保留原值。
pub async fn set_saml_config(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SamlConfigSetReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:update").await?;
    set_setting(&state.pool, K_ENABLED, &body.saml_enabled.to_string()).await?;
    set_setting(&state.pool, K_ENTITY_ID, body.saml_entity_id.trim()).await?;
    set_setting(
        &state.pool,
        K_METADATA_URL,
        body.saml_idp_metadata_url.trim(),
    )
    .await?;
    set_setting(&state.pool, K_SSO_URL, body.saml_idp_sso_url.trim()).await?;
    set_setting(&state.pool, K_ACS_URL, body.saml_acs_url.trim()).await?;
    if !body.saml_cert.is_empty() {
        set_setting(&state.pool, K_CERT, body.saml_cert.trim()).await?;
    }
    set_setting(
        &state.pool,
        K_DISPLAY_NAME,
        if body.saml_display_name.trim().is_empty() {
            "SAML SSO"
        } else {
            body.saml_display_name.trim()
        },
    )
    .await?;
    super::log_console(&state.pool, user.0.sub, "settings_saml", "更新 SAML 設定").await;
    Ok(Json(json!({})))
}

/// 測試 SAML：抓 IdP metadata URL，解析 entityID / SSO URL / 是否含簽章憑證。
pub async fn test_saml(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:update").await?;
    let cfg = SamlFull::load(&state.pool).await;
    if cfg.idp_metadata_url.trim().is_empty() {
        return Err(ApiError::bad_request("SAML IdP metadata URL 尚未設定"));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| ApiError::internal(format!("HTTP client 建立失敗: {e}")))?;
    let resp = client
        .get(cfg.idp_metadata_url.trim())
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("無法取得 IdP metadata: {e}")))?;
    if !resp.status().is_success() {
        return Err(ApiError::bad_request(format!(
            "IdP metadata 回應非 2xx（{}）",
            resp.status()
        )));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| ApiError::bad_request(format!("讀取 metadata 失敗: {e}")))?;
    // 簡易解析：找 entityID 屬性、SingleSignOnService Location、是否含 X509Certificate
    let entity_id = extract_attr(&text, "EntityDescriptor", "entityID").unwrap_or_default();
    let sso_url = extract_binding_location(&text, "SingleSignOnService", "Redirect")
        .or_else(|| extract_binding_location(&text, "SingleSignOnService", "POST"))
        .unwrap_or_default();
    let has_cert = text.contains("X509Certificate");
    Ok(Json(json!({
        "ok": true,
        "entity_id": entity_id,
        "sso_url": sso_url,
        "has_cert": has_cert,
    })))
}

/// 從 XML 中找某標籤的某屬性值（簡易掃描，不做完整 XML 解析）。
fn extract_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let tag_pos = xml.find(&format!("<{tag}"))?;
    let after = &xml[tag_pos..];
    let end = after.find('>')?;
    let segment = &after[..end];
    let key = format!("{attr}=\"");
    let s = segment.find(&key)?;
    let val_start = s + key.len();
    let val_end = segment[val_start..].find('"')?;
    Some(segment[val_start..val_start + val_end].to_string())
}

/// 從 XML 中找某服務標籤的 Location（依 binding 類型篩選）。
fn extract_binding_location(xml: &str, tag: &str, binding_suffix: &str) -> Option<String> {
    let mut rest = xml;
    while let Some(pos) = rest.find(&format!("<{tag}")) {
        let after = &rest[pos..];
        let end = after.find('>')?;
        let segment = &after[..end];
        if segment.contains(binding_suffix) {
            let key = "Location=\"";
            if let Some(s) = segment.find(key) {
                let val_start = s + key.len();
                let val_end = segment[val_start..].find('"')?;
                return Some(segment[val_start..val_start + val_end].to_string());
            }
        }
        rest = &after[end..];
    }
    None
}
