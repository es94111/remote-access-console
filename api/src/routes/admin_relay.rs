//! 管理端點 — 中繼伺服器（Relay Servers）設定。
//! 對應官方 RustDesk Server Pro 的「Relay Servers」設定：管理員可設定一台或多台
//! 中繼伺服器（hbbr），供用戶端設定下載與後台顯示使用。
//! 設定存 `settings` 表（key `relay_servers`，JSON 陣列），環境變數 `RELAY_SERVERS` 為 fallback。
//!
//! 地理位置 relay 自動選擇（OSS 相容）：OSS hbbs 對多台中繼只做輪詢、且只推單一 relay-server，
//! 沒有依客戶端位置選擇的邏輯。本系統繞過 hbbs 的選擇，在「自訂用戶端設定」下載
//! （client.rs::client_config）時，依設備群組綁定的區域標籤、或設備公網 IP 的 GeoIP 國碼，
//! 從中繼清單挑出最近的一台寫入 config.json。完全相容 OSS 用戶端、不需 Pro 版 hbbs。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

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
    /// 區域標籤（選填，ISO 兩碼國碼如 TW/JP/US 或自訂標籤）；供 GeoIP 自動選擇比對。
    /// 空 字串 = 未標註，自動選擇時不會優先比對。
    #[serde(default)]
    pub region: String,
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

/// 將一台中繼轉成 `host` 或 `host:port` 字串（預設埠省略）。
pub fn relay_host_str(s: &RelayServer) -> String {
    if s.port == DEFAULT_RELAY_PORT {
        s.host.clone()
    } else {
        format!("{}:{}", s.host, s.port)
    }
}

/// 產生 hbbs 的 `-r` 啟動參數（逗號分隔 host:port）。
fn hbbs_command(servers: &[RelayServer]) -> String {
    servers
        .iter()
        .map(relay_host_str)
        .collect::<Vec<_>>()
        .join(",")
}

/// 依「區域標籤」從中繼清單挑出第一台同區域的中繼；找不到回 `None`。
fn find_by_region(servers: &[RelayServer], region: &str) -> Option<RelayServer> {
    if region.is_empty() {
        return None;
    }
    let r = region.trim().to_uppercase();
    servers
        .iter()
        .find(|s| s.region.trim().eq_ignore_ascii_case(&r))
        .cloned()
}

/// 為指定設備挑選最合適的中繼伺服器。
///
/// 選擇優先序：
/// 1. 設備所屬群組綁定的 `relay_region` → 回該區域第一台中繼（無同區域則 fallback 第一台）。
/// 2. 設備 `last_ip` 經 GeoIP 得國碼 → 比對中繼 `region`，回同國第一台。
/// 3. 以上都無命中 → 回第一台（維持向後相容）。
/// 4. 無任何中繼 → `None`。
pub async fn pick_relay_for_device(state: &AppState, device_guid: &str) -> Option<RelayServer> {
    let servers = load_relay_servers(&state.pool).await;
    if servers.is_empty() {
        return None;
    }
    // 1. 群組綁定區域：設備有所屬群組且群組設了 relay_region 才命中。
    //    relay_region 為 NOT NULL，用 inner JOIN；無群組則無列 → region 為 None。
    let group_region: Option<String> = sqlx::query_scalar::<_, String>(
        "SELECT dg.relay_region FROM devices d
         JOIN device_groups dg ON dg.id = d.device_group_id
         WHERE d.guid = ?",
    )
    .bind(device_guid)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()
    .filter(|r| !r.is_empty());
    if let Some(region) = group_region {
        if let Some(hit) = find_by_region(&servers, &region) {
            return Some(hit);
        }
        // 群組指派但找不到同區域中繼 → fallback 第一台
        return servers.first().cloned();
    }
    // 2. 依設備 IP 的 GeoIP 國碼
    let last_ip: Option<String> =
        sqlx::query_scalar::<_, String>("SELECT last_ip FROM devices WHERE guid = ?")
            .bind(device_guid)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
            .filter(|ip| !ip.is_empty() && ip != "0.0.0.0");
    if let Some(ip) = last_ip {
        if let Some(country) = state.geoip.lookup_country(&ip).await {
            if let Some(hit) = find_by_region(&servers, &country) {
                return Some(hit);
            }
        }
    }
    // 3. fallback 第一台
    servers.first().cloned()
}

/// 依明確 IP 挑選中繼（供 `client_config?ip=` 使用，不查設備）。
pub async fn pick_relay_for_ip(state: &AppState, ip: &str) -> Option<RelayServer> {
    let servers = load_relay_servers(&state.pool).await;
    if servers.is_empty() {
        return None;
    }
    if let Some(country) = state.geoip.lookup_country(ip).await {
        if let Some(hit) = find_by_region(&servers, &country) {
            return Some(hit);
        }
    }
    servers.first().cloned()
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
            region: s.region.trim().to_uppercase(),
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

/// GeoIP 庫狀態。
#[derive(Serialize)]
pub struct GeoipStatusOut {
    /// mmdb 是否已載入可用
    pub available: bool,
    /// 來源：maxmind / dbip / none
    pub source: String,
    /// 資料庫天齡（天）；不存在為 null
    pub db_age_days: Option<i64>,
    /// mmdb 路徑
    pub db_path: String,
    /// 是否已設定 MaxMind license key
    pub has_maxmind_key: bool,
}

/// 讀取 GeoIP 庫狀態。
pub async fn get_geoip_status(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<GeoipStatusOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let path = std::path::Path::new(&state.cfg.geoip_db_path);
    Ok(Json(GeoipStatusOut {
        available: state.geoip.available().await,
        source: state.geoip.source().await.as_str().into(),
        db_age_days: crate::geoip::db_age_days(path),
        db_path: state.cfg.geoip_db_path.clone(),
        has_maxmind_key: !state.cfg.maxmind_license_key.trim().is_empty(),
    }))
}

/// 手動觸發 GeoIP 庫更新。
pub async fn refresh_geoip_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "settings:relay_geo",
    )
    .await?;
    let db_path = std::path::Path::new(&state.cfg.geoip_db_path);
    let key = if state.cfg.geoip_source.eq_ignore_ascii_case("dbip")
        || state.cfg.maxmind_license_key.trim().is_empty()
    {
        None
    } else {
        Some(state.cfg.maxmind_license_key.as_str())
    };
    match crate::geoip::refresh_geoip(&state.geoip, db_path, key).await {
        Ok(src) => {
            super::log_console(
                &state.pool,
                user.0.sub,
                "settings_relay_geo",
                &format!("更新 GeoIP 庫（來源 {}）", src.as_str()),
            )
            .await;
            Ok(Json(json!({ "ok": true, "source": src.as_str() })))
        }
        Err(e) => Err(ApiError::internal(format!("GeoIP 庫更新失敗: {e}"))),
    }
}
