//! 地理位置 relay 自動選擇的 GeoIP 支援。
//!
//! 讀取 MaxMind GeoLite2-Country 或 DB-IP lite 的 `.mmdb` 檔，把設備公網 IP 對到兩碼國碼。
//! mmdb 由啟動背景 task（main.rs）下載與更新；本模組負責「讀取」與「下載/更新」，
//! 庫不存在或讀失敗時一律回 `None`，呼叫端自行 fallback。

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use maxminddb::Reader;
use tokio::sync::{Mutex, RwLock};

/// GeoIP 資料庫來源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GeoIpSource {
    #[default]
    None,
    Maxmind,
    Dbip,
}

impl GeoIpSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Maxmind => "maxmind",
            Self::Dbip => "dbip",
            Self::None => "none",
        }
    }
}

/// 全域 GeoIP 解析器。啟動時以 `load` 載入；mmdb 未就緒時回 `None`。
#[derive(Clone, Default)]
pub struct GeoIpResolver {
    inner: Arc<RwLock<Option<Reader<Vec<u8>>>>>,
    /// 目前實際載入的來源（供狀態端點回報）。
    source: Arc<RwLock<GeoIpSource>>,
    /// 序列化背景與手動更新，避免兩個下載程序競爭同一個暫存檔。
    refresh_lock: Arc<Mutex<()>>,
}

impl GeoIpResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// 載入或重新載入 mmdb；路徑不存在或格式錯誤時回 Err。
    ///
    /// 檔案讀取在 blocking worker 執行，鎖則使用 async `write().await`。不可在
    /// Axum/Tokio runtime 內使用 `blocking_write()`，否則手動更新 GeoIP 時會 panic，
    /// 進而讓反向代理回報 502。
    pub async fn load(&self, path: &Path) -> anyhow::Result<()> {
        let path = path.to_path_buf();
        let display_path = path.display().to_string();
        let reader: Reader<Vec<u8>> = tokio::task::spawn_blocking(move || {
            Reader::open_readfile(&path)
                .map_err(|e| anyhow::anyhow!("讀取 mmdb 失敗 {}: {e}", path.display()))
        })
        .await
        .map_err(|e| anyhow::anyhow!("載入 GeoIP 資料庫工作失敗：{e}"))??;
        let mut guard = self.inner.write().await;
        *guard = Some(reader);
        tracing::debug!(path = %display_path, "GeoIP mmdb 已載入");
        Ok(())
    }

    /// 清空已載入的 reader（例如刪除舊庫時）。
    pub async fn clear(&self) {
        *self.inner.write().await = None;
        *self.source.write().await = GeoIpSource::None;
    }

    /// 標記目前載入的來源。
    pub async fn set_source(&self, src: GeoIpSource) {
        *self.source.write().await = src;
    }

    /// mmdb 是否已就緒。
    pub async fn available(&self) -> bool {
        self.inner.read().await.is_some()
    }

    /// 目前來源（maxmind/dbip/none）。
    pub async fn source(&self) -> GeoIpSource {
        *self.source.read().await
    }

    /// 查詢 IP 的兩碼國碼（大寫，如 "TW"）；查不到或庫未就緒回 `None`。
    pub async fn lookup_country(&self, ip: &str) -> Option<String> {
        let addr: IpAddr = ip.parse().ok()?;
        let guard = self.inner.read().await;
        let reader = guard.as_ref()?;
        let result = reader.lookup(addr).ok()?;
        if !result.has_data() {
            return None;
        }
        let country: maxminddb::geoip2::Country = result.decode().ok().flatten()?;
        // iso_code 借用 reader 的 buffer，在釋放 guard 前先拷成 owned String。
        country.country.iso_code.map(|s| s.to_uppercase())
    }

    pub async fn lookup_location(&self, ip: IpAddr) -> Option<(f64, f64)> {
        let guard = self.inner.read().await;
        let reader = guard.as_ref()?;
        let city: maxminddb::geoip2::City = reader.lookup(ip).ok()?.decode().ok().flatten()?;
        Some((city.location.latitude?, city.location.longitude?))
    }
}

/// 下載/更新 GeoIP 庫到 `db_path`，並以 `resolver` 載入。
///
/// - `license_key`：MaxMind 帳號的 license key；提供則用 MaxMind GeoLite2-Country。
/// - 無 key 或 `force_dbip=true` 則用 DB-IP lite（CC-BY，免註冊）。
/// - 失敗只回 Err，不影響既有載入狀態。
pub async fn refresh_geoip(
    resolver: &GeoIpResolver,
    db_path: &Path,
    license_key: Option<&str>,
) -> anyhow::Result<GeoIpSource> {
    // 管理後台透過反向代理呼叫這個函式。設定總時限，避免上游網路失效時請求
    // 長時間卡住而被 proxy 轉成 502/504；背景更新迴圈下次仍會自動重試。
    tokio::time::timeout(std::time::Duration::from_secs(45), async {
        let _guard = resolver.refresh_lock.lock().await;
        refresh_geoip_inner(resolver, db_path, license_key).await
    })
    .await
    .map_err(|_| anyhow::anyhow!("GeoIP 庫更新逾時，請檢查網路或 DNS 設定"))?
}

async fn refresh_geoip_inner(
    resolver: &GeoIpResolver,
    db_path: &Path,
    license_key: Option<&str>,
) -> anyhow::Result<GeoIpSource> {
    if let Some(key) = license_key.filter(|k| !k.trim().is_empty()) {
        match download_maxmind(db_path, key).await {
            Ok(()) => {
                resolver.load(db_path).await?;
                resolver.set_source(GeoIpSource::Maxmind).await;
                tracing::info!("GeoIP 庫已更新（MaxMind GeoLite2）");
                return Ok(GeoIpSource::Maxmind);
            }
            Err(e) => {
                tracing::warn!("MaxMind 下載失敗，改用 DB-IP fallback：{e}");
            }
        }
    }
    download_dbip(db_path).await?;
    resolver.load(db_path).await?;
    resolver.set_source(GeoIpSource::Dbip).await;
    tracing::info!("GeoIP 庫已更新（DB-IP lite）");
    Ok(GeoIpSource::Dbip)
}

/// mmdb 檔的修改時間距今的天數；檔案不存在回 `None`。
pub fn db_age_days(path: &Path) -> Option<i64> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?;
    let age = std::time::SystemTime::now()
        .duration_since(mtime)
        .ok()?
        .as_secs();
    Some(age as i64 / 86400)
}

/// 確保 mmdb 父目錄存在。
fn ensure_parent(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| anyhow::anyhow!("建立 GeoIP 目錄失敗: {e}"))?;
    }
    Ok(())
}

async fn download_maxmind(db_path: &Path, license_key: &str) -> anyhow::Result<()> {
    ensure_parent(db_path)?;
    let url = format!(
        "https://download.maxmind.com/geoip/databases/GeoLite2-Country/download?license_key={license_key}&suffix=tar.gz"
    );
    let bytes = http_get_bytes(&url, "MaxMind GeoLite2").await?;
    // 解 tar.gz 找到 *.mmdb
    let tar = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
    let mut archive = tar::Archive::new(tar);
    let mut found: Option<(PathBuf, Vec<u8>)> = None;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if path.extension().and_then(|e| e.to_str()) == Some("mmdb") {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("GeoLite2-Country.mmdb")
                .to_string();
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut buf)?;
            found = Some((PathBuf::from(name), buf));
            break;
        }
    }
    let (_, mmdb_bytes) = found.ok_or_else(|| anyhow::anyhow!("MaxMind 壓縮檔內未找到 .mmdb"))?;
    write_atomic(db_path, &mmdb_bytes)?;
    Ok(())
}

async fn download_dbip(db_path: &Path) -> anyhow::Result<()> {
    ensure_parent(db_path)?;
    // DB-IP lite 國家級 mmdb，每月更新、CC-BY 4.0 授權、免註冊。
    //
    // 注意：DB-IP 改版免費庫下載網址，改為含年月檔名
    // （dbip-country-lite-YYYY-MM.mmdb.gz），舊的無日期網址已回 404。
    // 這裡依序嘗試：當月 → 上月 → 舊無日期網址，任一成功即用。
    // 不自動改從第三方 mirror 下載，避免把未驗證、可變動的供應鏈資料帶入正式環境；
    // 若 DB-IP 網域被 DNS/廣告攔截，請 allowlist 該網域，或設定 MaxMind license key。
    let now = time::OffsetDateTime::now_utc();
    let previous_month = now.month().previous();
    let previous_year = now.year() - i32::from(now.month() == time::Month::January);
    let mut candidates: Vec<String> = [(now.year(), now.month()), (previous_year, previous_month)]
        .into_iter()
        .map(|(year, month)| {
            format!(
                "https://download.db-ip.com/free/dbip-country-lite-{year:04}-{:02}.mmdb.gz",
                u8::from(month)
            )
        })
        .collect();
    candidates.push("https://download.db-ip.com/free/dbip-country-lite.mmdb.gz".to_string());

    let mut last_err: Option<anyhow::Error> = None;
    for url in &candidates {
        match http_get_bytes(url, "DB-IP lite").await {
            Ok(bytes) => {
                let mut gz = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
                let mut mmdb_bytes = Vec::new();
                let mmdb_bytes = match std::io::Read::read_to_end(&mut gz, &mut mmdb_bytes) {
                    Ok(_) => mmdb_bytes,
                    Err(e) => {
                        let err = anyhow::anyhow!("DB-IP lite 解壓失敗：{e}");
                        tracing::warn!("DB-IP lite 下載內容無法解壓（{url}）：{err}");
                        last_err = Some(err);
                        continue;
                    }
                };
                match write_atomic(db_path, &mmdb_bytes) {
                    Ok(()) => {
                        tracing::info!("DB-IP lite 下載成功：{url}");
                        return Ok(());
                    }
                    Err(e) => {
                        tracing::warn!("DB-IP lite 資料庫驗證或寫入失敗（{url}）：{e}");
                        last_err = Some(e);
                    }
                }
            }
            Err(e) => {
                tracing::warn!("DB-IP lite 下載失敗（{url}）：{e}");
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("DB-IP lite 所有候選網址皆下載失敗")))
}

async fn http_get_bytes(url: &str, label: &str) -> anyhow::Result<Vec<u8>> {
    reject_dns_sinkhole(url, label).await?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .connect_timeout(std::time::Duration::from_secs(20))
        .user_agent(concat!("rustdesk-server-oss/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()?;
    const MAX_ATTEMPTS: u32 = 3;
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        match client.get(url).send().await {
            Ok(resp) if resp.status().is_success() => {
                return resp
                    .bytes()
                    .await
                    .map(|bytes| bytes.to_vec())
                    .map_err(|_| anyhow::anyhow!("{label} 讀取回應失敗"));
            }
            Ok(resp) => {
                let status = resp.status();
                let err = anyhow::anyhow!("{label} 下載 HTTP {status}");
                // 4xx 通常是網址、授權或配額問題，重試不會改善。
                if !status.is_server_error() {
                    return Err(err);
                }
                last_err = Some(err);
            }
            Err(e) => {
                // reqwest 的錯誤字串可能帶完整 URL；MaxMind URL 含 license key，
                // 因此只回報可行動的分類，不把原始錯誤回傳給 Web 或寫入日誌。
                let reason = if e.is_timeout() {
                    "連線逾時"
                } else if e.is_connect() {
                    "無法連線"
                } else {
                    "網路錯誤"
                };
                last_err = Some(anyhow::anyhow!("{label} 下載失敗：{reason}"));
            }
        }
        if attempt < MAX_ATTEMPTS {
            tokio::time::sleep(std::time::Duration::from_millis(250 * u64::from(attempt))).await;
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("{label} 下載失敗")))
}

/// 企業 DNS／廣告攔截器常以 `0.0.0.0` 或 `::` 回應被封鎖的下載網域。
/// 先辨識這個情況，讓管理後台得到可處理的錯誤，而非等到連線失敗或 proxy 逾時。
async fn reject_dns_sinkhole(url: &str, label: &str) -> anyhow::Result<()> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| anyhow::anyhow!("{label} 下載網址格式無效"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("{label} 下載網址缺少主機名稱"))?
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|_| anyhow::anyhow!("{label} DNS 解析失敗（{host}）"))?
        .collect();
    if dns_resolves_only_to_unspecified(&addresses) {
        anyhow::bail!(
            "{label} DNS 將 {host} 解析為 0.0.0.0／::；請在 DNS 或廣告攔截器 allowlist 此網域，或改用備援來源"
        );
    }
    Ok(())
}

fn dns_resolves_only_to_unspecified(addresses: &[SocketAddr]) -> bool {
    !addresses.is_empty()
        && addresses
            .iter()
            .all(|address| address.ip().is_unspecified())
}

/// 先寫暫存檔、驗證為可讀 mmdb，再 rename，避免下載到一半或壞檔覆蓋既有資料庫。
fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("mmdb.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| anyhow::anyhow!("寫入 mmdb 暫存檔失敗: {e}"))?;
    if let Err(e) = Reader::open_readfile(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow::anyhow!("下載的 GeoIP mmdb 格式無效: {e}"));
    }
    std::fs::rename(&tmp, path).map_err(|e| anyhow::anyhow!("搬移 mmdb 暫存檔失敗: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::dns_resolves_only_to_unspecified;
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    #[test]
    fn detects_dns_sinkhole_only_when_all_answers_are_unspecified() {
        assert!(dns_resolves_only_to_unspecified(&[
            SocketAddr::from((Ipv4Addr::UNSPECIFIED, 443)),
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, 443)),
        ]));
        assert!(!dns_resolves_only_to_unspecified(&[SocketAddr::from((
            Ipv4Addr::new(203, 0, 113, 10),
            443,
        ))]));
        assert!(!dns_resolves_only_to_unspecified(&[]));
    }
}
