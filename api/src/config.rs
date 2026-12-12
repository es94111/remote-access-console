use anyhow::{Context, Result};
use std::env;

/// 應用程式設定，全部從環境變數讀取。
#[derive(Debug, Clone)]
pub struct Config {
    /// 監聽位址 (e.g. "0.0.0.0:21114")
    pub listen_addr: String,
    /// MySQL 連線字串 (sqlx)
    pub database_url: String,
    /// JWT 簽署密鑰
    pub jwt_secret: String,
    /// 首次啟動建立的系統管理員帳號
    pub admin_user: String,
    pub admin_pass: String,
    /// CORS 允許的來源 (e.g. "*" 或特定網域)
    pub cors_origin: String,
    /// 允許提供 X-Forwarded-For 的反向代理 CIDR。
    pub trusted_proxy_cidrs: Vec<ipnet::IpNet>,
    /// Relay 伺服器主機（舊版 `RELAY_HOST` fallback，供用戶端設定下載使用）
    pub relay_host: String,
    /// ID / rendezvous 伺服器（hbbs）主機；未設定時沿用 relay_host 以相容單機部署。
    pub id_server: String,
    /// 用戶端 API 伺服器完整 URL；未設定時由 ID 伺服器推導 `http://<host>:21114`。
    pub api_server: String,
    /// hbbs 公開金鑰（`data/hbbs/id_ed25519.pub` 內容，選填；寫入 config.json 與配置字串）
    pub hbbs_public_key: String,
    /// GeoIP mmdb 檔路徑（容器內，預設 /data/geoip/GeoLite2-Country.mmdb）
    pub geoip_db_path: String,
    /// MaxMind license key（選填；未設則用 DB-IP 免費庫）
    pub maxmind_license_key: String,
    /// GeoIP 來源偏好：auto / maxmind / dbip
    pub geoip_source: String,
    /// SAML ACS 回呼 URI（環境變數 SAML_REDIRECT_URI fallback，缺省相對路徑）
    pub saml_redirect_uri: String,
    pub core_token: Option<String>,
    pub build_token: Option<String>,
    pub artifact_dir: Option<std::path::PathBuf>,
    /// 用戶端安裝檔保留天數（RUSTDESK_BUILD_RETENTION_DAYS，預設 30；0 = 不自動過期）
    pub build_retention_days: i64,
    /// 用戶端安裝檔總容量上限 bytes（RUSTDESK_BUILD_QUOTA_BYTES，預設 10 GiB；0 = 不限）
    pub build_quota_bytes: u64,
    /// 錄影儲存目錄（RUSTDESK_RECORDING_DIR，預設 /data/recordings；須為絕對路徑）
    pub recording_dir: std::path::PathBuf,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        // 安全關鍵：JWT_SECRET 與 ADMIN_PASS 必須由部署者明確設定。
        // 缺省時直接拒絕啟動（fail-closed），並拒絕已知的程式碼預設佔位值，
        // 避免以公開已知的密鑰簽發 JWT。
        let jwt_secret = env::var("JWT_SECRET").map_err(|_| {
            anyhow::anyhow!("JWT_SECRET 未設定，請設定一組隨機密鑰（建議 openssl rand -hex 32）")
        })?;
        if jwt_secret.trim().is_empty() || jwt_secret == "change-me-dev-secret" {
            anyhow::bail!("JWT_SECRET 不可為空或使用預設佔位值，請設定一組隨機密鑰（建議 openssl rand -hex 32）");
        }
        let admin_pass = env::var("ADMIN_PASS")
            .map_err(|_| anyhow::anyhow!("ADMIN_PASS 未設定，請設定一組強密碼"))?;
        if admin_pass.trim().is_empty() {
            anyhow::bail!("ADMIN_PASS 不可為空，請設定一組強密碼");
        }
        let relay_host = env::var("RELAY_HOST").unwrap_or_default();
        let id_server = env::var("ID_SERVER").unwrap_or_else(|_| relay_host.clone());
        let trusted_proxy_cidrs = env::var("RUSTDESK_TRUSTED_PROXY_CIDRS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|cidr| !cidr.is_empty())
            .map(|cidr| {
                cidr.parse::<ipnet::IpNet>()
                    .or_else(|_| cidr.parse::<std::net::IpAddr>().map(ipnet::IpNet::from))
                    .with_context(|| format!("RUSTDESK_TRUSTED_PROXY_CIDRS 格式無效：{cidr}"))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            listen_addr: env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:21114".into()),
            database_url: env::var("DATABASE_URL")
                .map_err(|_| anyhow::anyhow!("DATABASE_URL 未設定"))?,
            jwt_secret,
            admin_user: env::var("ADMIN_USER").unwrap_or_else(|_| "admin".into()),
            admin_pass,
            cors_origin: env::var("CORS_ORIGIN").unwrap_or_else(|_| "*".into()),
            trusted_proxy_cidrs,
            relay_host,
            id_server,
            api_server: env::var("API_SERVER").unwrap_or_default(),
            hbbs_public_key: env::var("HBBS_PUBLIC_KEY").unwrap_or_default(),
            geoip_db_path: env::var("GEOIP_DB_PATH")
                .unwrap_or_else(|_| "/data/geoip/GeoLite2-Country.mmdb".into()),
            maxmind_license_key: env::var("MAXMIND_LICENSE_KEY").unwrap_or_default(),
            geoip_source: env::var("GEOIP_SOURCE").unwrap_or_else(|_| "auto".into()),
            saml_redirect_uri: env::var("SAML_REDIRECT_URI")
                .unwrap_or_else(|_| "/api/saml/acs".into()),
            core_token: env::var("RUSTDESK_CORE_TOKEN").ok(),
            build_token: env::var("RUSTDESK_BUILD_TOKEN").ok(),
            artifact_dir: env::var_os("RUSTDESK_ARTIFACT_DIR").map(Into::into),
            build_retention_days: match env::var("RUSTDESK_BUILD_RETENTION_DAYS") {
                Ok(value) => value
                    .trim()
                    .parse::<i64>()
                    .map(|days| days.clamp(0, 3650))
                    .map_err(|_| {
                        anyhow::anyhow!("RUSTDESK_BUILD_RETENTION_DAYS 必須為 0–3650 的整數天數")
                    })?,
                Err(_) => 30,
            },
            build_quota_bytes: match env::var("RUSTDESK_BUILD_QUOTA_BYTES") {
                Ok(value) => value.trim().parse::<u64>().map_err(|_| {
                    anyhow::anyhow!("RUSTDESK_BUILD_QUOTA_BYTES 必須為非負整數 bytes")
                })?,
                Err(_) => 10 * 1024 * 1024 * 1024,
            },
            recording_dir: env::var_os("RUSTDESK_RECORDING_DIR")
                .map(Into::into)
                .unwrap_or_else(|| "/data/recordings".into()),
        })
    }
}
