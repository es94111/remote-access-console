use anyhow::Result;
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
    /// ID 伺服器主機（供用戶端設定下載與後台顯示）
    pub relay_host: String,
    /// GeoIP mmdb 檔路徑（容器內，預設 /data/geoip/GeoLite2-Country.mmdb）
    pub geoip_db_path: String,
    /// MaxMind license key（選填；未設則用 DB-IP 免費庫）
    pub maxmind_license_key: String,
    /// GeoIP 來源偏好：auto / maxmind / dbip
    pub geoip_source: String,
    /// SAML ACS 回呼 URI（環境變數 SAML_REDIRECT_URI fallback，缺省相對路徑）
    pub saml_redirect_uri: String,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            listen_addr: env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:21114".into()),
            database_url: env::var("DATABASE_URL")
                .map_err(|_| anyhow::anyhow!("DATABASE_URL 未設定"))?,
            jwt_secret: env::var("JWT_SECRET").unwrap_or_else(|_| "change-me-dev-secret".into()),
            admin_user: env::var("ADMIN_USER").unwrap_or_else(|_| "admin".into()),
            admin_pass: env::var("ADMIN_PASS").unwrap_or_else(|_| "admin123".into()),
            cors_origin: env::var("CORS_ORIGIN").unwrap_or_else(|_| "*".into()),
            relay_host: env::var("RELAY_HOST").unwrap_or_default(),
            geoip_db_path: env::var("GEOIP_DB_PATH")
                .unwrap_or_else(|_| "/data/geoip/GeoLite2-Country.mmdb".into()),
            maxmind_license_key: env::var("MAXMIND_LICENSE_KEY").unwrap_or_default(),
            geoip_source: env::var("GEOIP_SOURCE").unwrap_or_else(|_| "auto".into()),
            saml_redirect_uri: env::var("SAML_REDIRECT_URI")
                .unwrap_or_else(|_| "/api/saml/acs".into()),
        })
    }
}
