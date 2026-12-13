//! 管理端點 — LDAP / Active Directory 身分整合設定。
//! 設定存 `settings` k/v 表。登入時在 client.rs 的帳密分支 fallback 呼叫 `bind_verify`。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::models::User;
use crate::routes::admin_settings::{get_setting, set_setting};

const K_ENABLED: &str = "ldap_enabled";
const K_URL: &str = "ldap_url";
const K_BIND_DN: &str = "ldap_bind_dn";
const K_BIND_PASSWORD: &str = "ldap_bind_password";
const K_USER_BASE: &str = "ldap_user_base";
const K_USER_FILTER: &str = "ldap_user_filter";
const K_DISPLAY_NAME_ATTR: &str = "ldap_display_name_attr";
const K_STARTTLS: &str = "ldap_starttls";
const K_SCOPE: &str = "ldap_search_scope";

/// LDAP 設定（讀取；不回密碼明文）。
#[derive(Serialize, Deserialize)]
pub struct LdapConfigOut {
    pub ldap_enabled: bool,
    pub ldap_url: String,
    pub ldap_bind_dn: String,
    pub ldap_user_base: String,
    pub ldap_user_filter: String,
    pub ldap_display_name_attr: String,
    pub ldap_starttls: bool,
    pub ldap_search_scope: String,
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
    pub ldap_starttls: Option<bool>,
    pub ldap_search_scope: Option<String>,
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
    pub starttls: bool,
    pub single_level: bool,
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
            starttls: get_setting(pool, K_STARTTLS)
                .await
                .unwrap_or_else(|| env("LDAP_STARTTLS"))
                .eq_ignore_ascii_case("true"),
            single_level: get_setting(pool, K_SCOPE)
                .await
                .unwrap_or_else(|| env("LDAP_SEARCH_SCOPE"))
                == "one",
        }
    }

    pub fn is_configured(&self) -> bool {
        self.enabled && !self.url.is_empty() && !self.user_base.is_empty()
    }

    async fn connect(&self) -> ldap3::result::Result<(ldap3::LdapConnAsync, ldap3::Ldap)> {
        let options = ldap3::LdapConnSettings::new()
            .set_conn_timeout(std::time::Duration::from_secs(5))
            .set_starttls(self.starttls);
        ldap3::LdapConnAsync::with_settings(options, self.url.trim()).await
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
        ldap_starttls: cfg.starttls,
        ldap_search_scope: if cfg.single_level { "one" } else { "sub" }.to_owned(),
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
    // A-H10：LDAP 設定僅限真正管理員（可換 IdP 指到攻擊者伺服器接管帳號）。
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    let current = LdapFull::load(&state.pool).await;
    let starttls = body.ldap_starttls.unwrap_or(current.starttls);
    if starttls && !body.ldap_url.trim().starts_with("ldap://") {
        return Err(ApiError::bad_request("LDAP StartTLS 需使用 ldap:// 位址"));
    }
    // A-M6：拒絕明文 LDAP——僅接受 ldaps://，或 ldap:// + 強制 StartTLS。
    // 否則 service bind 密碼與使用者密碼皆以明文傳輸。
    let url = body.ldap_url.trim();
    if !url.is_empty() && !url.starts_with("ldaps://") && !(url.starts_with("ldap://") && starttls)
    {
        return Err(ApiError::bad_request(
            "LDAP 須使用 ldaps:// 或 ldap:// + StartTLS，不接受明文連線",
        ));
    }
    if let Some(scope) = body.ldap_search_scope.as_deref() {
        if !matches!(scope, "one" | "sub") {
            return Err(ApiError::bad_request("LDAP 搜尋範圍須為 one 或 sub"));
        }
        set_setting(&state.pool, K_SCOPE, scope).await?;
    }
    if body.ldap_starttls.is_some() {
        set_setting(&state.pool, K_STARTTLS, &starttls.to_string()).await?;
    }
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
    if !user.0.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    let cfg = LdapFull::load(&state.pool).await;
    if cfg.url.trim().is_empty() {
        return Err(ApiError::bad_request("LDAP URL 尚未設定"));
    }
    let (conn, mut ldap) = cfg
        .connect()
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

pub(crate) async fn authenticate(
    state: &AppState,
    name: &str,
    password: &str,
) -> Result<Option<User>, ApiError> {
    if name.trim().is_empty() || name.chars().count() > 128 || password.is_empty() {
        return Ok(None);
    }
    let existing: Option<User> = sqlx::query_as(
        "SELECT * FROM users WHERE name = ? OR email = ? ORDER BY (name = ?) DESC, id LIMIT 1",
    )
    .bind(name)
    .bind(name)
    .bind(name)
    .fetch_optional(&state.pool)
    .await?;
    if let Some(user) = &existing {
        if user.ldap_user_name.is_empty() {
            return Ok(
                crate::auth::verify_password(password, &user.password_hash).then_some(user.clone())
            );
        }
    }

    let ldap = LdapFull::load(&state.pool).await;
    if !ldap.is_configured() {
        return Ok(None);
    }
    let directory_name = existing
        .as_ref()
        .map_or(name, |user| user.ldap_user_name.as_str());
    let Some((display, email)) = bind_verify(&ldap, directory_name, password).await else {
        return Ok(None);
    };
    if existing.is_some() {
        return Ok(existing);
    }
    // A-M5：JIT 預設關閉——LDAP 驗證成功也不自動建帳號，需管理員先建帳號
    // （或開啟 sso_jit_enabled）。回 None 使登入以「使用者名稱或密碼錯誤」拒絕。
    if !crate::routes::client::sso_jit_enabled(&state.pool).await {
        return Ok(None);
    }
    let display: String = if display.is_empty() {
        name.to_owned()
    } else {
        display.chars().take(128).collect()
    };
    let email: String = email.chars().take(255).collect();
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO users (guid, name, password_hash, email, display_name, ldap_user_name)
                 VALUES (?, ?, '', ?, ?, ?) ON DUPLICATE KEY UPDATE id = id",
    )
    .bind(guid)
    .bind(name)
    .bind(email)
    .bind(display)
    .bind(directory_name)
    .execute(&state.pool)
    .await?;
    Ok(
        sqlx::query_as("SELECT * FROM users WHERE name = ? AND ldap_user_name = ?")
            .bind(name)
            .bind(directory_name)
            .fetch_optional(&state.pool)
            .await?,
    )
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
    let (conn, mut ldap) = cfg.connect().await.ok()?;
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
            if cfg.single_level {
                ldap3::Scope::OneLevel
            } else {
                ldap3::Scope::Subtree
            },
            &filter,
            vec![&cfg.display_name_attr, "mail"],
        )
        .await
        .ok()?;
    let (entries, _res) = search.success().ok()?;
    if entries.len() != 1 {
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
