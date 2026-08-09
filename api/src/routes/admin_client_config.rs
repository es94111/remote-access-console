//! 管理端點 — 用戶端配置字串（config string）與 hbbs 公開金鑰。
//!
//! 對應官方 RustDesk Server Pro Web 控制台提供的「配置字串」：用戶端可透過
//! 「設定 → 網路 → 匯入伺服器配置」（剪貼簿）或命令列 `rustdesk.exe --config <配置字串>`
//! 套用伺服器連線設定，不必手動填寫 ID 伺服器 / Relay / API / Key。
//!
//! 配置字串格式與官方用戶端 `ServerConfig.encode()`（flutter/lib/common.dart）一致：
//! `reverse(URL_SAFE_NO_PAD(base64url(JSON{host,relay,api,key})))`。
//! 用戶端 `decode()` 與 `--config`（src/custom_server.rs `get_custom_server_from_string`）
//! 皆可解析此格式（未簽章 JSON 直接可用）。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::set_setting;
use crate::routes::client::{build_client_config, hbbs_public_key};

/// 配置字串編碼：反轉的 URL_SAFE_NO_PAD base64url(JSON{host,relay,api,key})。
/// 與官方用戶端 `ServerConfig.encode()` 一致；欄位序 host,relay,api,key。
pub fn encode_config_string(host: &str, relay: &str, api: &str, key: &str) -> String {
    let config = json!({
        "host": host,
        "relay": relay,
        "api": api,
        "key": key,
    });
    use base64::Engine;
    let encoded =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(config.to_string().as_bytes());
    encoded.chars().rev().collect()
}

/// 管理端回傳的用戶端配置資訊。
#[derive(Serialize)]
pub struct ClientConfigOut {
    /// 挑選出的中繼 host（第一台中繼或 RELAY_HOST）
    pub relay_host: String,
    /// API 伺服器位址（`http://<relay_host>:21114`）
    pub api_server: String,
    /// hbbs 公開金鑰（未設定為空字串）
    pub hbbs_key: String,
    /// 配置字串（剪貼簿匯入 / `--config` 用）
    pub config_string: String,
    /// 純文字格式（`host=...,key=...,api=...,relay=...`，`--config` 亦接受）
    pub config_plain: String,
    /// config.json 內容（放置於用戶端設定目錄用）
    pub config_json: Value,
}

/// GET /api/admin/settings/client-config — 讀取用戶端配置資訊。
pub async fn get_client_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<ClientConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let (config, relay_host) = build_client_config(&state, "", "").await?;
    let key = hbbs_public_key(&state).await;
    let api_server = config["api-server"].as_str().unwrap_or("").to_string();
    let config_string = encode_config_string(&relay_host, &relay_host, &api_server, &key);
    let config_plain = format!("host={relay_host},key={key},api={api_server},relay={relay_host}");
    Ok(Json(ClientConfigOut {
        relay_host,
        api_server,
        hbbs_key: key,
        config_string,
        config_plain,
        config_json: config,
    }))
}

/// POST /api/admin/settings/hbbs-key — 儲存 hbbs 公開金鑰。
#[derive(Deserialize)]
pub struct SetHbbsKeyReq {
    #[serde(default)]
    pub hbbs_key: String,
}

pub async fn set_hbbs_key(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SetHbbsKeyReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    let key = body.hbbs_key.trim().to_string();
    set_setting(&state.pool, "hbbs_public_key", &key).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_hbbs_key",
        if key.is_empty() {
            "清除 hbbs 公開金鑰"
        } else {
            "更新 hbbs 公開金鑰"
        },
    )
    .await;
    Ok(Json(json!({ "hbbs_key": key })))
}
