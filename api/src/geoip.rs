//! 地理位置 relay 自動選擇的 GeoIP 支援。
//!
//! 讀取 MaxMind GeoLite2-Country 或 DB-IP lite 的 `.mmdb` 檔，把設備公網 IP 對到兩碼國碼。
//! mmdb 由啟動背景 task（main.rs）下載與更新；本模組負責「讀取」與「下載/更新」，
//! 庫不存在或讀失敗時一律回 `None`，呼叫端自行 fallback。

use std::future::Future;
use std::io::Read as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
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

/// 可替換 GeoIP 更新服務，讓路由測試能驗證授權與成功回應，而不連到正式下載站。
pub trait GeoIpRefresher: Send + Sync {
    fn refresh<'a>(
        &'a self,
        resolver: &'a GeoIpResolver,
        db_path: &'a Path,
        license_key: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<GeoIpSource>> + Send + 'a>>;
}

/// 正式環境使用的 GeoIP 下載與載入實作。
#[derive(Default)]
pub struct NetworkGeoIpRefresher;

impl GeoIpRefresher for NetworkGeoIpRefresher {
    fn refresh<'a>(
        &'a self,
        resolver: &'a GeoIpResolver,
        db_path: &'a Path,
        license_key: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<GeoIpSource>> + Send + 'a>> {
        Box::pin(async move { refresh_geoip(resolver, db_path, license_key).await })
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
    // B-05：license key 以 query_pairs 編碼，避免 key 含 &、= 等字元時
    // 拼出畸形 URL（或被截斷／注入額外參數）。
    let mut url = reqwest::Url::parse(
        "https://download.maxmind.com/geoip/databases/GeoLite2-Country/download",
    )?;
    url.query_pairs_mut()
        .append_pair("license_key", license_key)
        .append_pair("suffix", "tar.gz");
    let bytes = http_get_bytes(url.as_str(), "MaxMind GeoLite2").await?;
    // 解 tar.gz 找到 *.mmdb
    let tar = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
    let mut archive = tar::Archive::new(tar);
    let mut found: Option<(PathBuf, Vec<u8>)> = None;
    for entry in archive.entries()? {
        let entry = entry?;
        let path = entry.path()?;
        if path.extension().and_then(|e| e.to_str()) == Some("mmdb") {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("GeoLite2-Country.mmdb")
                .to_string();
            let mut buf = Vec::new();
            // B-02：解壓後的 .mmdb 也設 64 MiB 上限（防 zip 炸彈式膨脹）。
            std::io::Read::read_to_end(&mut entry.take(MAX_DOWNLOAD_BYTES), &mut buf)?;
            if buf.len() as u64 >= MAX_DOWNLOAD_BYTES {
                anyhow::bail!("MaxMind .mmdb 解壓後超過 64 MiB 上限");
            }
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
                let gz = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
                let mut mmdb_bytes = Vec::new();
                let mmdb_bytes = match std::io::Read::read_to_end(
                    &mut gz.take(MAX_DOWNLOAD_BYTES),
                    &mut mmdb_bytes,
                ) {
                    Ok(_) if mmdb_bytes.len() as u64 >= MAX_DOWNLOAD_BYTES => {
                        let err = anyhow::anyhow!("DB-IP lite 解壓後超過 64 MiB 上限");
                        tracing::warn!("DB-IP lite 下載內容過大（{url}）：{err}");
                        last_err = Some(err);
                        continue;
                    }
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

/// GeoIP 資料庫下載／解壓的單檔上限（64 MiB；實際 mmdb 約數 MB）。
/// B-02：舊版無上限，惡意伺服器回超大回應可把伺服器記憶體／磁碟吃光。
const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;

/// 允許的 GeoIP 下載來源（B-02：重定向白名單——只允許在這兩個官方網域間跳轉，
/// 防止 DNS／中間人把下載導向任意主機；其他重定向一律停止並視為失敗）。
const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &["download.maxmind.com", "download.db-ip.com"];

async fn http_get_bytes(url: &str, label: &str) -> anyhow::Result<Vec<u8>> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| anyhow::anyhow!("{label} 下載網址格式無效"))?;
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&parsed.host_str().unwrap_or_default()) {
        anyhow::bail!("{label} 下載網址主機不在允許清單內");
    }
    reject_dns_sinkhole(url, label).await?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .connect_timeout(std::time::Duration::from_secs(20))
        .user_agent(concat!("rustdesk-server-oss/", env!("CARGO_PKG_VERSION")))
        // R3-05：不使用 reqwest 自訂重定向政策——其 closure 是同步的，
        // 在裡面做阻塞式 DNS 解析會佔住 Tokio worker thread。改為
        // Policy::none，由 http_get_bytes 手動跟隨重定向，每一跳以非同步
        // lookup_host（5 秒逾時）重做白名單 + DNS 檢查（N-03/N-04/N-05
        // 的語意不變：至多 5 跳、只跟隨 https、逐跳驗證）。
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    const MAX_ATTEMPTS: u32 = 3;
    const MAX_REDIRECTS: u32 = 5;
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        // 手動跟隨重定向：每一跳先以非同步 DNS 驗證目標，再發下一請求。
        let mut current_url =
            reqwest::Url::parse(url).map_err(|_| anyhow::anyhow!("{label} 下載網址格式無效"))?;
        let mut hops = 0u32;
        let send_result: Result<reqwest::Response, reqwest::Error> = loop {
            match client.get(current_url.clone()).send().await {
                Ok(resp) if resp.status().is_redirection() => {
                    if hops >= MAX_REDIRECTS {
                        return Err(anyhow::anyhow!(
                            "{label} 重定向過多（GeoIP 下載，上限 {MAX_REDIRECTS} 跳）"
                        ));
                    }
                    let Some(location) = resp
                        .headers()
                        .get(reqwest::header::LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string)
                    else {
                        break Ok(resp);
                    };
                    let next = current_url
                        .join(&location)
                        .map_err(|_| anyhow::anyhow!("{label} 重定向目標網址無效"))?;
                    // N-05：只跟隨 https，拒絕 https→http 降級。
                    if next.scheme() != "https" {
                        return Err(anyhow::anyhow!("{label} 重定向到非 https 網址，拒絕下載"));
                    }
                    // N-03/N-04：每一跳重做主機白名單 + 非同步 DNS 檢查。
                    if !redirect_target_is_safe(&next).await {
                        return Err(anyhow::anyhow!(
                            "{label} 重定向目標不在允許清單內或 DNS 解析到非公開位址"
                        ));
                    }
                    hops += 1;
                    current_url = next;
                }
                other => break other,
            }
        };
        match send_result {
            Ok(resp) if resp.status().is_success() => {
                // 逐塊讀取並累計，超過上限即放棄（防無限大回應吃光記憶體）。
                let mut buf = Vec::new();
                let mut total: u64 = 0;
                let mut resp = resp;
                loop {
                    match resp.chunk().await {
                        Ok(Some(chunk)) => {
                            total += chunk.len() as u64;
                            if total > MAX_DOWNLOAD_BYTES {
                                return Err(anyhow::anyhow!("{label} 下載超過 64 MiB 上限"));
                            }
                            buf.extend_from_slice(&chunk);
                        }
                        Ok(None) => break,
                        Err(_) => {
                            return Err(anyhow::anyhow!("{label} 讀取回應失敗"));
                        }
                    }
                }
                return Ok(buf);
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

/// 下載前檢查 DNS 解析結果：任一解析到的位址若為非公開位址
/// （0.0.0.0／::、loopback、private、link-local，含 IPv4-mapped IPv6），
/// 即拒絕下載。舊版只擋「全部皆為 unspecified」的情況，DNS 混雜回應
/// （一個公開 IP + 一個內網 IP）仍可能連到內網（SSRF）。
/// 企業 DNS／廣告攔截器常以 0.0.0.0 或 :: 回應被封鎖的下載網域，
/// 此檢查也會擋下該情況並給出可處理的錯誤。
async fn reject_dns_sinkhole(url: &str, label: &str) -> anyhow::Result<()> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| anyhow::anyhow!("{label} 下載網址格式無效"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("{label} 下載網址缺少主機名稱"))?
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(443);
    // R4-02：與重定向跳的 DNS 檢查一致加 5 秒逾時；逾時視為解析失敗，
    // 避免背景 GeoIP 更新任務被作業系統 resolver 拖住數十秒。
    let lookup = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((host.as_str(), port)),
    )
    .await;
    let Ok(addresses_iter) = lookup else {
        anyhow::bail!("{label} DNS 解析逾時（{host}）");
    };
    let addresses: Vec<SocketAddr> = addresses_iter
        .map_err(|_| anyhow::anyhow!("{label} DNS 解析失敗（{host}）"))?
        .collect();
    if addresses.is_empty() {
        anyhow::bail!("{label} DNS 無解析結果（{host}）");
    }
    if let Some(bad) = addresses.iter().find(|a| ip_is_non_public(a.ip())) {
        anyhow::bail!(
            "{label} DNS 將 {host} 解析到非公開位址 {}；請在 DNS 或廣告攔截器 allowlist 此網域，或改用備援來源",
            bad.ip()
        );
    }
    Ok(())
}

/// 重定向目標是否安全（R3-05：非同步 DNS 檢查，供手動重定向跟隨使用）。
/// 條件：主機在白名單內、DNS 解析有結果且任一結果皆為公開 IP；DNS 查詢
/// 以 tokio lookup_host 執行並加 5 秒逾時，不阻塞 Tokio worker。
/// 限制：DNS 解析與 reqwest 實際連線是兩次獨立查詢，期間 DNS 變更仍有
/// TOCTOU；徹底消除需在傳輸層攔截，列為後續。
/// review2-B R-02 實測（2026-12-13）：DB-IP 當月檔回 200、0 跳轉、同 host；
/// MaxMind 無有效 key 時回 401、未見跳轉（有效 key 的跳轉鏈未驗證，
/// 若上游改跳 CDN host，下載會 fail-closed 失敗並寫日誌，見 CONSOLIDATED）。
async fn redirect_target_is_safe(url: &reqwest::Url) -> bool {
    if !redirect_target_url_allowed(url) {
        return false;
    }
    let host = match url.host_str() {
        Some(host) => host.to_string(),
        None => return false,
    };
    let port = url.port_or_known_default().unwrap_or(443);
    let lookup = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((host.as_str(), port)),
    )
    .await;
    let Ok(Ok(addrs)) = lookup else {
        return false;
    };
    let mut any = false;
    for addr in addrs {
        any = true;
        if ip_is_non_public(addr.ip()) {
            return false;
        }
    }
    any
}

/// 重定向目標 URL 的純檢查（不做 DNS）：https 且主機在白名單內。
/// 可單元測試；DNS 部分由 redirect_target_is_safe 另行驗證。
fn redirect_target_url_allowed(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    match url.host_str() {
        Some(host) => ALLOWED_DOWNLOAD_HOSTS.contains(&host),
        None => false,
    }
}

/// 是否為非公開 IP（含 IPv4-mapped IPv6 轉回 IPv4 後的判斷）。
fn ip_is_non_public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                // R3-06：0.0.0.0/8「本網」位址（0.1.2.3 等）亦為非公開；
                // 舊版 is_unspecified() 只擋 0.0.0.0 本身。
                || v4.octets()[0] == 0
                // review2-B N-06：CGNAT 100.64.0.0/10（實務上常是內網閘道）；
                // Ipv4Addr::is_shared / is_benchmarking 在 stable Rust 仍不穩定，
                // 故以位元組手動判斷（與舊版 198.18 手動檢查同款）。
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
                // 198.18.0.0/15 benchmarking
                || (v4.octets()[0] == 198 && (v4.octets()[1] & 0xfe) == 0x12)
                // 文件用 TEST-NET（192.0.2/24、198.51.100/24、203.0.113/24）
                // 與 192.0.0.0/24：非公開可路由位址，一律視為非公開。
                || (v4.octets()[0] == 192 && v4.octets()[1] == 0)
                || (v4.octets()[0] == 198 && v4.octets()[1] == 51 && v4.octets()[2] == 100)
                || (v4.octets()[0] == 203 && v4.octets()[1] == 0 && v4.octets()[2] == 113)
                // 240.0.0.0/4 reserved
                || v4.octets()[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_non_public(IpAddr::V4(v4));
            }
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.is_multicast()
        }
    }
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
    use super::ip_is_non_public;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    #[test]
    fn non_public_ip_detection() {
        // 公開 IP 通過（review2-B N-06：舊版把文件用段 203.0.113.10 當公開
        // 案例，語義誤導；改用真實公開 IP 8.8.8.8）
        assert!(!ip_is_non_public(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
        // 文件用 TEST-NET、CGNAT、benchmarking 皆擋下
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10))));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1))));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1))));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))));
        // unspecified / loopback / private / link-local 擋下
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(169, 254, 1, 1))));
        assert!(ip_is_non_public(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
        assert!(ip_is_non_public(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        // IPv4-mapped IPv6（::ffff:10.0.0.1）也要擋
        assert!(ip_is_non_public(IpAddr::V6(Ipv6Addr::from([
            0, 0, 0, 0, 0, 0xffff, 0x0a00, 0x0001
        ]))));
        // R3-06：0.0.0.0/8「本網」位址（不只 0.0.0.0 本身）皆為非公開
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(0, 1, 2, 3))));
        assert!(ip_is_non_public(IpAddr::V4(Ipv4Addr::new(
            0, 255, 255, 255
        ))));
    }

    /// N-12（部分）：GeoIP 重定向政策的純 URL 檢查——https 白名單主機
    /// 通過，http 降級與白名單外主機拒絕。DNS 部分（redirect_target_is_safe
    /// 的解析分支）需真實 DNS，不在單元測試覆蓋。
    #[test]
    fn redirect_policy_url_check() {
        use super::redirect_target_url_allowed;
        let ok = reqwest::Url::parse(
            "https://download.maxmind.com/geoip/databases/GeoLite2-Country/download?suffix=tar.gz",
        )
        .unwrap();
        assert!(redirect_target_url_allowed(&ok));
        let ok_dbip = reqwest::Url::parse(
            "https://download.db-ip.com/free/dbip-country-lite-2026-01.mmdb.gz",
        )
        .unwrap();
        assert!(redirect_target_url_allowed(&ok_dbip));
        // http 降級拒絕
        let http = reqwest::Url::parse("http://download.maxmind.com/geoip/databases/x").unwrap();
        assert!(!redirect_target_url_allowed(&http));
        // 白名單外主機拒絕（含子網域仿冒）
        let evil = reqwest::Url::parse("https://download.maxmind.com.evil.com/x").unwrap();
        assert!(!redirect_target_url_allowed(&evil));
        let other = reqwest::Url::parse("https://example.com/x").unwrap();
        assert!(!redirect_target_url_allowed(&other));
    }
}
