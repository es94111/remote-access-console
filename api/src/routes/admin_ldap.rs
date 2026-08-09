//! 管理端點 — LDAP / Active Directory 身分整合設定。
//! 設定存 `settings` k/v 表。登入時在 client.rs 的帳密分支 fallback 呼叫 `bind_verify`。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::{get_setting, set_setting};

const K_ENABLED: &str = "ldap_enabled";
const K_URL: &str = "ldap_url";
const K_BIND_DN: &str = "ldap_bind_dn";
const K_BIND_PASSWORD: &str = "ldap_bind_password";
const K_USER_BASE: &str = "ldap_user_base";
const K_USER_FILTER: &str = "ldap_user_filter";
const K_DISPLAY_NAME_ATTR: &str = "ldap_display_name_attr";

/// LDAP 設定（讀取；不回密碼明文）。
#[derive(Serialize, Deserialize)]
pub struct LdapConfigOut {
    pub ldap_enabled: bool,
    pub ldap_url: String,
    pub ldap_bind_dn: String,
    pub ldap_user_base: String,
    pub ldap_user_filter: String,
    pub ldap_display_name_attr: String,
    pub has_password: bool,
}

/// LDAP 設定（寫入；password 留空則保留原值）。
#[derive(Deserialize)]
pub struct LdapConfigSetReq {
    #[serde(default)]
    pub ldap_enabled: bool,
    #[serde(default)]
    pub ldap_url: String,
    #[serde(default)]
    pub ldap_bind_dn: String,
    #[serde(default)]
    pub ldap_bind_password: String,
    #[serde(default)]
    pub ldap_user_base: String,
    #[serde(default)]
    pub ldap_user_filter: String,
    #[serde(default)]
    pub ldap_display_name_attr: String,
}

/// 內部完整設定（含密碼），供登入流程使用。
#[derive(Debug, Clone, Default)]
pub struct LdapFull {
    pub enabled: bool,
    pub url: String,
    pub bind_dn: String,
    pub bind_password: String,
    pub user_base: String,
    pub user_filter: String,
    pub display_name_attr: String,
}

impl LdapFull {
    /// 從 settings 表讀取完整設定（含密碼），未設定時使用環境變數 fallback。
    pub async fn load(pool: &sqlx::MySqlPool) -> Self {
        fn env(name: &str) -> String {
            std::env::var(name).unwrap_or_default()
        }
        Self {
            enabled: get_setting(pool, K_ENABLED)
                .await
                .and_then(|s| s.parse::<bool>().ok())
                .unwrap_or_else(|| !env("LDAP_URL").is_empty()),
            url: get_setting(pool, K_URL)
                .await
                .unwrap_or_else(|| env("LDAP_URL")),
            bind_dn: get_setting(pool, K_BIND_DN)
                .await
                .unwrap_or_else(|| env("LDAP_BIND_DN")),
            bind_password: get_setting(pool, K_BIND_PASSWORD)
                .await
                .unwrap_or_else(|| env("LDAP_BIND_PASSWORD")),
            user_base: get_setting(pool, K_USER_BASE)
                .await
                .unwrap_or_else(|| env("LDAP_USER_BASE")),
            user_filter: get_setting(pool, K_USER_FILTER).await.unwrap_or_else(|| {
                let value = env("LDAP_USER_FILTER");
                if value.is_empty() {
                    "(uid={})".into()
                } else {
                    value
                }
            }),
            display_name_attr: get_setting(pool, K_DISPLAY_NAME_ATTR)
                .await
                .unwrap_or_else(|| {
                    let value = env("LDAP_DISPLAY_NAME_ATTR");
                    if value.is_empty() {
                        "cn".into()
                    } else {
                        value
                    }
                }),
        }
    }

    pub fn is_configured(&self) -> bool {
        self.enabled && !self.url.is_empty() && !self.user_base.is_empty()
    }
}

/// 讀取 LDAP 設定（不回密碼明文）。
pub async fn get_ldap_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<LdapConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "ldap:view").await?;
    let cfg = LdapFull::load(&state.pool).await;
    Ok(Json(LdapConfigOut {
        ldap_enabled: cfg.enabled,
        ldap_url: cfg.url,
        ldap_bind_dn: cfg.bind_dn,
        ldap_user_base: cfg.user_base,
        ldap_user_filter: cfg.user_filter,
        ldap_display_name_attr: cfg.display_name_attr,
        has_password: !cfg.bind_password.is_empty(),
    }))
}

/// 寫入 LDAP 設定。password 留空則保留原值。
pub async fn set_ldap_config(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<LdapConfigSetReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "ldap:update").await?;
    set_setting(&state.pool, K_ENABLED, &body.ldap_enabled.to_string()).await?;
    set_setting(&state.pool, K_URL, body.ldap_url.trim()).await?;
    set_setting(&state.pool, K_BIND_DN, body.ldap_bind_dn.trim()).await?;
    if !body.ldap_bind_password.is_empty() {
        set_setting(&state.pool, K_BIND_PASSWORD, body.ldap_bind_password.trim()).await?;
    }
    set_setting(&state.pool, K_USER_BASE, body.ldap_user_base.trim()).await?;
    set_setting(
        &state.pool,
        K_USER_FILTER,
        if body.ldap_user_filter.trim().is_empty() {
            "(uid={})"
        } else {
            body.ldap_user_filter.trim()
        },
    )
    .await?;
    set_setting(
        &state.pool,
        K_DISPLAY_NAME_ATTR,
        if body.ldap_display_name_attr.trim().is_empty() {
            "cn"
        } else {
            body.ldap_display_name_attr.trim()
        },
    )
    .await?;
    super::log_console(&state.pool, user.0.sub, "settings_ldap", "更新 LDAP 設定").await;
    Ok(Json(json!({})))
}

/// 測試 LDAP 連線：用 bind_dn/password bind，回成功/失敗。
pub async fn test_ldap(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "ldap:update").await?;
    let cfg = LdapFull::load(&state.pool).await;
    if cfg.url.trim().is_empty() {
        return Err(ApiError::bad_request("LDAP URL 尚未設定"));
    }
    let (conn, mut ldap) = ldap3::LdapConnAsync::new(cfg.url.trim())
        .await
        .map_err(|e| ApiError::bad_request(format!("LDAP 連線失敗: {e}")))?;
    ldap3::drive!(conn);
    // 若有 bind_dn 則嘗試 bind，否則匿名 bind
    let res = if cfg.bind_dn.is_empty() {
        ldap.simple_bind("", "").await
    } else {
        ldap.simple_bind(&cfg.bind_dn, &cfg.bind_password).await
    };
    match res {
        Ok(r) => {
            let _ = ldap.unbind().await;
            if r.success().is_ok() {
                Ok(Json(json!({ "ok": true })))
            } else {
                Err(ApiError::bad_request("LDAP bind 失敗（帳號或密碼錯誤）"))
            }
        }
        Err(e) => Err(ApiError::bad_request(format!("LDAP bind 失敗: {e}"))),
    }
}

/// 登入用：以使用者帳號 + 密碼嘗試 LDAP bind 驗證。
/// 成功回 (display_name, email)（可能為空字串）；失敗回 None。
/// 流程：用 service bind_dn 搜尋使用者 DN → 再用該 DN + 使用者密碼 bind。
pub async fn bind_verify(
    cfg: &LdapFull,
    username: &str,
    password: &str,
) -> Option<(String, String)> {
    if !cfg.is_configured() || password.is_empty() {
        return None;
    }
    let (conn, mut ldap) = ldap3::LdapConnAsync::new(cfg.url.trim()).await.ok()?;
    ldap3::drive!(conn);
    // 1. service bind（若設了 bind_dn）
    if !cfg.bind_dn.is_empty() {
        ldap.simple_bind(&cfg.bind_dn, &cfg.bind_password)
            .await
            .ok()?
            .success()
            .ok()?;
    }
    // 2. 搜尋使用者 DN
    // 安全：使用者名稱先跳脫 LDAP filter 特殊字元（RFC 4515），
    // 避免 `*`、`(`、`)`、`\` 等注入 filter 改變搜尋範圍。
    let filter = cfg
        .user_filter
        .replace("{}", &escape_ldap_filter_value(username));
    let search = ldap
        .search(
            &cfg.user_base,
            ldap3::Scope::Subtree,
            &filter,
            vec![&cfg.display_name_attr, "mail"],
        )
        .await
        .ok()?;
    let (entries, _res) = search.success().ok()?;
    if entries.is_empty() {
        let _ = ldap.unbind().await;
        return None;
    }
    let entry = ldap3::SearchEntry::construct(entries.into_iter().next()?);
    let dn = entry.dn.clone();
    let display_name = entry
        .attrs
        .get(&cfg.display_name_attr)
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or_default();
    let email = entry
        .attrs
        .get("mail")
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or_default();
    // 3. 用使用者密碼 bind 驗證
    let bind_ok = ldap
        .simple_bind(&dn, password)
        .await
        .ok()
        .and_then(|r| r.success().ok())
        .is_some();
    let _ = ldap.unbind().await;
    if bind_ok {
        Some((display_name, email))
    } else {
        None
    }
}

/// 跳脫 LDAP filter 特殊字元（RFC 4515），避免使用者名稱注入 filter。
/// 特殊字元：`*`、`(`、`)`、`\`、NUL，以 `\XX` 十六進位表示。
fn escape_ldap_filter_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '*' => out.push_str("\\2a"),
            '(' => out.push_str("\\28"),
            ')' => out.push_str("\\29"),
            '\\' => out.push_str("\\5c"),
            '\0' => out.push_str("\\00"),
            _ => out.push(c),
        }
    }
    out
}
