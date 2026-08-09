//! 地理位置 relay 自動選擇的 GeoIP 支援。
//!
//! 讀取 MaxMind GeoLite2-Country 或 DB-IP lite 的 `.mmdb` 檔，把設備公網 IP 對到兩碼國碼。
//! mmdb 由啟動背景 task（main.rs）下載與更新；本模組負責「讀取」與「下載/更新」，
//! 庫不存在或讀失敗時一律回 `None`，呼叫端自行 fallback。

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Datelike;
use maxminddb::Reader;
use tokio::sync::RwLock;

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
}

impl GeoIpResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// 載入或重新載入 mmdb；路徑不存在或格式錯誤時清空並回 Err。
    pub fn load(&self, path: &Path) -> anyhow::Result<()> {
        let reader = Reader::open_readfile(path)
            .map_err(|e| anyhow::anyhow!("讀取 mmdb 失敗 {}: {e}", path.display()))?;
        let mut guard = self.inner.blocking_write();
        *guard = Some(reader);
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
    if let Some(key) = license_key.filter(|k| !k.trim().is_empty()) {
        match download_maxmind(db_path, key).await {
            Ok(()) => {
                resolver.load(db_path)?;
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
    resolver.load(db_path)?;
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
    let now = chrono::Utc::now();
    let mut candidates = Vec::new();
    for offset in 0..2u32 {
        let ym = now
            .checked_sub_months(chrono::Months::new(offset))
            .expect("年月計算應在範圍內");
        candidates.push(format!(
            "https://download.db-ip.com/free/dbip-country-lite-{:04}-{:02}.mmdb.gz",
            ym.year(),
            ym.month()
        ));
    }
    candidates.push("https://download.db-ip.com/free/dbip-country-lite.mmdb.gz".to_string());

    let mut last_err: Option<anyhow::Error> = None;
    for url in &candidates {
        match http_get_bytes(url, "DB-IP lite").await {
            Ok(bytes) => {
                let mut gz = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
                let mut mmdb_bytes = Vec::new();
                std::io::Read::read_to_end(&mut gz, &mut mmdb_bytes)?;
                write_atomic(db_path, &mmdb_bytes)?;
                tracing::info!("DB-IP lite 下載成功：{url}");
                return Ok(());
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
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("{label} 下載失敗: {e}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("{label} 下載 HTTP {}", resp.status());
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| anyhow::anyhow!("{label} 讀取回應失敗: {e}"))?;
    Ok(bytes.to_vec())
}

/// 先寫暫存檔再 rename，避免下載到一半留下半截檔。
fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("mmdb.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| anyhow::anyhow!("寫入 mmdb 暫存檔失敗: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| anyhow::anyhow!("搬移 mmdb 暫存檔失敗: {e}"))?;
    Ok(())
}
