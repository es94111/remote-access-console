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
/// IdP entityID（Assertion/Response 的 Issuer 必須等於此值，A-C1）。
/// 未設定時由 metadata URL 自動填入；兩者皆無時 ACS 只要求 Issuer 非空
/// （降級模式，會寫警告日誌；部署者應儘速補設）。
const K_IDP_ENTITY_ID: &str = "saml_idp_entity_id";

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
    /// IdP entityID（Assertion Issuer 驗證基準，A-C1）
    #[serde(default)]
    pub saml_idp_entity_id: String,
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
    /// IdP entityID；留空時若有 metadata URL 會嘗試自動填入。
    #[serde(default)]
    pub saml_idp_entity_id: String,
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
    pub idp_entity_id: String,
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
            idp_entity_id: get_setting(pool, K_IDP_ENTITY_ID).await.unwrap_or_default(),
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
        saml_idp_entity_id: cfg.idp_entity_id,
    }))
}

/// 寫入 SAML 設定。cert 留空則保留原值。
pub async fn set_saml_config(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SamlConfigSetReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:update").await?;
    // A-H10：SAML 設定僅限真正管理員（可換 IdP 簽發管理員登入，見 A-C2）。
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    set_setting(&state.pool, K_ENABLED, &body.saml_enabled.to_string()).await?;
    set_setting(&state.pool, K_ENTITY_ID, body.saml_entity_id.trim()).await?;
    // A-C1：IdP entityID 是 Issuer 驗證基準。管理員未填時，若有 metadata URL
    // 就自動抓取填入（best-effort；抓不到則維持空白，ACS 降級為僅要求 Issuer
    // 非空並寫警告日誌，部署者應手動補設）。
    if !body.saml_idp_entity_id.trim().is_empty() {
        set_setting(&state.pool, K_IDP_ENTITY_ID, body.saml_idp_entity_id.trim()).await?;
    } else if !body.saml_idp_metadata_url.trim().is_empty() {
        let current = get_setting(&state.pool, K_IDP_ENTITY_ID).await;
        if current.as_deref().unwrap_or("").is_empty() {
            if let Some(entity_id) =
                fetch_metadata_entity_id(body.saml_idp_metadata_url.trim()).await
            {
                set_setting(&state.pool, K_IDP_ENTITY_ID, &entity_id).await?;
            }
        }
    }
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

/// 從 IdP metadata URL 抓取 entityID（best-effort，失敗回 None）。
async fn fetch_metadata_entity_id(metadata_url: &str) -> Option<String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok()?;
    let text = client
        .get(metadata_url)
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    extract_attr(&text, "EntityDescriptor", "entityID").filter(|s| !s.is_empty())
}

/// SAML 綁定 identity：SHA-256(IdP entityID + "\n" + NameID)，與
/// `client::resolve_saml_user` 共用同一算法（見 review2-A N2）。
/// IdP entityID 不可為空：未設定時既有綁定會因 entityID 變動而失效，
/// 故綁定時必須先設定 IdP entityID（或以請求帶入）。
pub fn saml_identity_hash(idp_entity_id: &str, name_id: &str) -> String {
    use sha2::Digest;
    data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(
        format!("{}\n{}", idp_entity_id.trim(), name_id).as_bytes(),
    ))
}

#[derive(Deserialize)]
pub struct SamlBindingReq {
    /// 目標使用者 guid。
    pub user_guid: String,
    /// IdP 的 NameID（須與 IdP 斷言的 NameID 完全一致）。
    pub name_id: String,
    /// IdP entityID；留空時用已設定的 saml_idp_entity_id。R3-A2：登入時
    /// resolve_saml_user 永遠以已設定的 saml_idp_entity_id 算雜湊，故請求
    /// 帶入的值若與設定值不同、或設定值本身為空，綁定建完永遠比對不到；
    /// 此類請求一律 400，管理員須先在 SAML 設定頁正確設定 IdP entityID。
    #[serde(default)]
    pub idp_entity_id: String,
}

#[derive(Serialize)]
pub struct SamlBindingOut {
    pub user_guid: String,
    pub user_name: String,
    pub identity_hash: String,
    pub created_at: String,
}

/// 列出全部 SAML 預綁定（僅管理員）。identity_hash 僅為雜湊，不含 NameID 明文。
pub async fn list_saml_bindings(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<SamlBindingOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:update").await?;
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT u.guid, u.name, s.identity_hash, DATE_FORMAT(s.created_at, '%Y-%m-%dT%H:%i:%s')
         FROM saml_accounts s JOIN users u ON u.id = s.user_id ORDER BY s.created_at DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(user_guid, user_name, identity_hash, created_at)| SamlBindingOut {
                    user_guid,
                    user_name,
                    identity_hash,
                    created_at,
                },
            )
            .collect(),
    ))
}

/// 預綁定 SAML 帳號（僅管理員，review2-A N2）。
/// 未綁定的管理員原本永遠無法經 SAML 登入（後台無任何綁定入口），
/// 且一般帳號的自動連結亦須管理員事先綁定才能用於 email 為空的情況
/// （見 N9）。綁定時驗證目標使用者存在；同一 identity 已綁給其他使用者
/// 時拒絕（防覆寫，見 C2 的 TOCTOU 備註），覆寫同一使用者亦須先解除綁定。
pub async fn create_saml_binding(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SamlBindingReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:update").await?;
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    let name_id = body.name_id.trim();
    if name_id.is_empty() {
        return Err(ApiError::bad_request("name_id 不能為空"));
    }
    let cfg = SamlFull::load(&state.pool).await;
    let configured = cfg.idp_entity_id.trim().to_string();
    // R3-A2：請求自帶的 idp_entity_id 與設定值不同即 400；設定值為空時
    // 亦 400（即使請求帶了值，登入仍以設定值算雜湊，綁定永遠比對不到）。
    if !body.idp_entity_id.trim().is_empty()
        && !configured.is_empty()
        && body.idp_entity_id.trim() != configured
    {
        return Err(ApiError::bad_request(
            "idp_entity_id 與 SAML 設定頁的 IdP entityID 不同，請先確認設定值再綁定",
        ));
    }
    if configured.is_empty() {
        return Err(ApiError::bad_request(
            "請先設定 IdP entityID（SAML 設定頁），否則綁定在登入時永遠比對不到",
        ));
    }
    let idp_entity_id = configured;
    let target: (i64, String) =
        sqlx::query_as::<_, (i64, String)>("SELECT id, name FROM users WHERE guid = ?")
            .bind(body.user_guid.trim())
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    let (target_id, target_name) = target;
    let identity = saml_identity_hash(&idp_entity_id, name_id);
    let existing: Option<(i64,)> =
        sqlx::query_as("SELECT user_id FROM saml_accounts WHERE identity_hash = ?")
            .bind(&identity)
            .fetch_optional(&state.pool)
            .await?;
    if let Some((owner,)) = existing {
        if owner != target_id {
            return Err(ApiError::forbidden(
                "此 SAML 身分已綁定給其他使用者，請先解除該綁定",
            ));
        }
        return Ok(Json(
            json!({ "user_guid": body.user_guid, "identity_hash": identity, "already_bound": true }),
        ));
    }
    sqlx::query("INSERT INTO saml_accounts (identity_hash, user_id) VALUES (?, ?)")
        .bind(&identity)
        .bind(target_id)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "saml_binding_create",
        &format!("綁定 SAML 帳號：{target_name}（NameID 已雜湊儲存）"),
    )
    .await;
    Ok(Json(
        json!({ "user_guid": body.user_guid, "identity_hash": identity }),
    ))
}

/// 解除 SAML 綁定（僅管理員）。R3-A3：以 identity_hash 逐條解除（list /
/// create 皆以 identity 為單位）；舊版以 user_id 刪除會一次刪掉該使用者
/// 全部綁定。路徑參數為 identity_hash（hex）。
pub async fn delete_saml_binding(
    State(state): State<AppState>,
    user: ConsoleUser,
    axum::extract::Path(identity_hash): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:update").await?;
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    let identity_hash = identity_hash.trim().to_string();
    if identity_hash.is_empty() {
        return Err(ApiError::bad_request("identity_hash 不能為空"));
    }
    let target: Option<(String,)> = sqlx::query_as(
        "SELECT u.name FROM saml_accounts s JOIN users u ON u.id = s.user_id WHERE s.identity_hash = ?",
    )
    .bind(&identity_hash)
    .fetch_optional(&state.pool)
    .await?;
    let Some((target_name,)) = target else {
        return Err(ApiError::not_found("該 SAML 綁定不存在"));
    };
    let res = sqlx::query("DELETE FROM saml_accounts WHERE identity_hash = ?")
        .bind(&identity_hash)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("該 SAML 綁定不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "saml_binding_delete",
        &format!("解除 SAML 綁定：{target_name}"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 測試 SAML：抓 IdP metadata URL，解析 entityID / SSO URL / 是否含簽章憑證。
pub async fn test_saml(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "saml:update").await?;
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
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
