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
    health: Vec<Probe>,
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
    let host = s.host.trim_matches(['[', ']']);
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        return format!("[{host}]:{}", s.port);
    }
    if s.port == DEFAULT_RELAY_PORT {
        s.host.clone()
    } else {
        format!("{}:{}", s.host, s.port)
    }
}

pub(crate) async fn is_live(state: &AppState, address: &str) -> bool {
    if !live_relay_servers(state)
        .await
        .iter()
        .any(|server| relay_host_str(server) == address)
    {
        return false;
    }
    state
        .relay_health
        .status
        .read()
        .await
        .get(address)
        .is_some_and(|probe| probe.online)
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
        health: state
            .relay_health
            .status
            .read()
            .await
            .values()
            .cloned()
            .collect(),
    }))
}

/// 儲存中繼伺服器設定。
pub async fn set_relay_config(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<RelayConfigSetReq>,
) -> Result<Json<RelayConfigOut>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    super::admin_settings::require_admin(&user)?;
    let previous_servers = load_relay_servers(&state.pool).await;
    // 驗證：host 非空、port 在合法範圍
    let mut servers = Vec::with_capacity(body.servers.len());
    for s in body.servers {
        let host = s.host.trim().to_string();
        if !valid_host(&host) {
            return Err(ApiError::bad_request("請輸入有效的中繼主機名稱或 IP"));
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
    let detail = json!({
        "before": relay_audit_summary(&previous_servers),
        "after": relay_audit_summary(&servers),
    })
    .to_string();
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_relay",
        &format!("更新中繼伺服器設定摘要：{detail}"),
    )
    .await;
    Ok(Json(RelayConfigOut {
        hbbs_command: hbbs_command(&servers),
        servers,
        health: state
            .relay_health
            .status
            .read()
            .await
            .values()
            .cloned()
            .collect(),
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
    super::admin_settings::require_admin(&user)?;
    let db_path = std::path::Path::new(&state.cfg.geoip_db_path);
    let key = if state.cfg.geoip_source.eq_ignore_ascii_case("dbip")
        || state.cfg.maxmind_license_key.trim().is_empty()
    {
        None
    } else {
        Some(state.cfg.maxmind_license_key.as_str())
    };
    match state
        .geoip_refresher
        .refresh(&state.geoip, db_path, key)
        .await
    {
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

/// 審計中記錄會影響流量路由的主機、埠與區域；不記錄自由格式備註。
fn relay_audit_summary(servers: &[RelayServer]) -> Value {
    json!({
        "servers": servers.iter().map(|server| json!({
            "host": server.host,
            "port": server.port,
            "region": server.region,
        })).collect::<Vec<_>>(),
    })
}

#[derive(Clone, Default)]
pub(crate) struct RelayHealth {
    status: std::sync::Arc<tokio::sync::RwLock<std::collections::HashMap<String, Probe>>>,
    city: crate::geoip::GeoIpResolver,
}

#[derive(Clone, Serialize)]
struct Probe {
    address: String,
    online: bool,
    latency_ms: Option<u64>,
    #[serde(skip)]
    ip: Option<std::net::IpAddr>,
}

async fn live_relay_servers(state: &AppState) -> Vec<RelayServer> {
    let mut configured = load_relay_servers(&state.pool).await;
    if configured.is_empty() && !state.cfg.relay_host.is_empty() {
        if let Ok(url) = reqwest::Url::parse(&format!("tcp://{}", state.cfg.relay_host)) {
            if let Some(host) = url.host_str() {
                configured.push(RelayServer {
                    host: host.to_owned(),
                    port: url.port().unwrap_or(21117),
                    note: String::new(),
                    region: String::new(),
                });
            }
        }
    }
    configured
}

pub async fn probe_loop(state: AppState) {
    if state.core_token.is_none() {
        return;
    }
    if let Some(city_db) =
        std::env::var_os("RUSTDESK_GEOIP_CITY_DB").filter(|path| !path.is_empty())
    {
        if let Err(error) = state
            .relay_health
            .city
            .load(std::path::Path::new(&city_db))
            .await
        {
            tracing::warn!(%error, "載入中繼城市 GeoIP 失敗");
        }
    }
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(5));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let mut jobs = tokio::task::JoinSet::new();
        for server in live_relay_servers(&state).await {
            jobs.spawn(probe(server));
        }
        let mut status = std::collections::HashMap::new();
        while let Some(result) = jobs.join_next().await {
            if let Ok(probe) = result {
                status.insert(probe.address.clone(), probe);
            }
        }
        *state.relay_health.status.write().await = status;
    }
}

fn valid_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.parse::<std::net::IpAddr>().is_ok()
        || (!host.is_empty()
            && host.len() < 254
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
}

async fn probe(server: RelayServer) -> Probe {
    let address = relay_host_str(&server);
    let host = server.host.trim_matches(['[', ']']);
    let started = std::time::Instant::now();
    let ip = if valid_host(host) {
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            tokio::net::TcpStream::connect((host, server.port)),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|stream| stream.peer_addr().ok())
        .map(|addr| addr.ip())
    } else {
        None
    };
    Probe {
        address,
        online: ip.is_some(),
        latency_ms: ip.map(|_| started.elapsed().as_millis() as u64),
        ip,
    }
}

pub(crate) async fn pick_live(
    state: &AppState,
    device: &str,
    source_ip: std::net::IpAddr,
) -> Option<String> {
    let (group_region, target_ip): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT dg.relay_region, md.last_ip FROM devices d
         LEFT JOIN device_groups dg ON dg.id = d.device_group_id
         LEFT JOIN managed_devices md ON md.device_id = d.id WHERE d.guid = ?",
    )
    .bind(device)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    let target = target_ip.and_then(|ip| ip.parse().ok());
    let source_point = state.relay_health.city.lookup_location(source_ip).await;
    let target_point = match target {
        Some(ip) => state.relay_health.city.lookup_location(ip).await,
        None => None,
    };
    let (source_country, target_country) = tokio::join!(
        async { state.geoip.lookup_country(&source_ip.to_string()).await },
        async {
            if let Some(ip) = target {
                state.geoip.lookup_country(&ip.to_string()).await
            } else {
                None
            }
        }
    );
    let mut ranked = Vec::new();
    let status = state.relay_health.status.read().await.clone();
    for (index, configured) in live_relay_servers(state).await.into_iter().enumerate() {
        let address = relay_host_str(&configured);
        let Some(probe) = status.get(&address).filter(|probe| probe.online) else {
            continue;
        };
        let in_group = group_region.as_deref().is_some_and(|region| {
            !region.is_empty() && region.eq_ignore_ascii_case(&configured.region)
        });
        let point = match probe.ip {
            Some(ip) => state.relay_health.city.lookup_location(ip).await,
            None => None,
        };
        let distance = match (source_point, target_point, point) {
            (Some(source), Some(target), Some(relay)) => {
                distance_score(source, relay) + distance_score(target, relay)
            }
            (Some(endpoint), None, Some(relay)) | (None, Some(endpoint), Some(relay)) => {
                distance_score(endpoint, relay)
            }
            _ => f64::INFINITY,
        };
        let country_matches = [source_country.as_deref(), target_country.as_deref()]
            .into_iter()
            .flatten()
            .filter(|country| country.eq_ignore_ascii_case(&configured.region))
            .count();
        ranked.push((!in_group, distance, country_matches, index, address));
    }
    ranked
        .into_iter()
        .min_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(b.2.cmp(&a.2))
                .then(a.3.cmp(&b.3))
        })
        .map(|item| item.4)
}

fn distance_score(a: (f64, f64), b: (f64, f64)) -> f64 {
    let lat_a = a.0.to_radians();
    let lat_b = b.0.to_radians();
    let d_lat = (lat_a - lat_b) / 2.0;
    let d_lon = (a.1 - b.1).to_radians() / 2.0;
    let h = d_lat.sin().powi(2) + lat_a.cos() * lat_b.cos() * d_lon.sin().powi(2);
    2.0 * h.clamp(0.0, 1.0).sqrt().asin()
}
