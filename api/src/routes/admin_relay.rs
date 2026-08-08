//! 管理端點 — 中繼伺服器（Relay Servers）設定。
//! 對應官方 RustDesk Server Pro 的「Relay Servers」設定：管理員可設定一台或多台
//! 中繼伺服器（hbbr），供用戶端設定下載與後台顯示使用。
//! 設定存 `settings` 表（key `relay_servers`，JSON 陣列），環境變數 `RELAY_SERVERS` 為 fallback。
//!
//! 注意：OSS hbbs 不會自動向用戶端推送多台中繼清單；此設定主要用於
//! 「自訂用戶端設定」下載與後台管理。多台中繼的地理位置自動選擇需 Pro 版 hbbs。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::{get_setting, set_setting};

const K_RELAY_SERVERS: &str = "relay_servers";
const DEFAULT_RELAY_PORT: u16 = 21117;

/// 單台中繼伺服器。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayServer {
    /// 主機（IP 或 DNS 名稱）
    pub host: String,
    /// 中繼埠（預設 21117）
    #[serde(default = "default_relay_port")]
    pub port: u16,
    /// 備註（選填）
    #[serde(default)]
    pub note: String,
}

fn default_relay_port() -> u16 {
    DEFAULT_RELAY_PORT
}

/// 中繼伺服器設定（讀取）。
#[derive(Serialize)]
pub struct RelayConfigOut {
    pub servers: Vec<RelayServer>,
    /// 給 hbbs 的 `-r` 啟動參數（逗號分隔 host:port）
    pub hbbs_command: String,
}

/// 中繼伺服器設定（寫入）。
#[derive(Deserialize)]
pub struct RelayConfigSetReq {
    #[serde(default)]
    pub servers: Vec<RelayServer>,
}

/// 從 settings 表讀取中繼伺服器清單；缺省時用環境變數 `RELAY_SERVERS`（JSON）fallback。
pub async fn load_relay_servers(pool: &sqlx::MySqlPool) -> Vec<RelayServer> {
    let raw = get_setting(pool, K_RELAY_SERVERS)
        .await
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| std::env::var("RELAY_SERVERS").unwrap_or_default());
    if raw.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<RelayServer>>(&raw).unwrap_or_default()
}

/// 產生 hbbs 的 `-r` 啟動參數（逗號分隔 host:port）。
fn hbbs_command(servers: &[RelayServer]) -> String {
    servers
        .iter()
        .map(|s| {
            if s.port == DEFAULT_RELAY_PORT {
                s.host.clone()
            } else {
                format!("{}:{}", s.host, s.port)
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// 讀取中繼伺服器設定。
pub async fn get_relay_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<RelayConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let servers = load_relay_servers(&state.pool).await;
    Ok(Json(RelayConfigOut {
        hbbs_command: hbbs_command(&servers),
        servers,
    }))
}

/// 儲存中繼伺服器設定。
pub async fn set_relay_config(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<RelayConfigSetReq>,
) -> Result<Json<RelayConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    // 驗證：host 非空、port 在合法範圍
    let mut servers = Vec::with_capacity(body.servers.len());
    for s in body.servers {
        let host = s.host.trim().to_string();
        if host.is_empty() {
            return Err(ApiError::bad_request("中繼伺服器主機不能為空"));
        }
        if s.port == 0 {
            return Err(ApiError::bad_request("中繼伺服器埠需在 1–65535 之間"));
        }
        servers.push(RelayServer {
            host,
            port: s.port,
            note: s.note.trim().to_string(),
        });
    }
    let raw = serde_json::to_string(&servers)
        .map_err(|e| ApiError::internal(format!("序列化中繼設定失敗: {e}")))?;
    set_setting(&state.pool, K_RELAY_SERVERS, &raw).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_relay",
        &format!("更新中繼伺服器設定（{} 台）", servers.len()),
    )
    .await;
    Ok(Json(RelayConfigOut {
        hbbs_command: hbbs_command(&servers),
        servers,
    }))
}
