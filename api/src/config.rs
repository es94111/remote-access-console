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
    /// 可逆加密金鑰（SECRET_ENCRYPTION_KEY，選填；見 secret.rs）。
    /// 未設定時由 JWT_SECRET 衍生，建議部署時設定與 JWT_SECRET 不同的隨機值。
    pub secret_encryption_key: Option<String>,
}

/// 已知的弱密鑰／弱密碼值（小寫比對）。部署者照文件抄寫的佔位值一律拒絕啟動。
fn is_known_weak_value(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    // review2-A N10：`.env.example` 的佔位值 `__GENERATE_WITH_openssl_rand__`
    // （30 字元、含底線）原本通過 ADMIN_PASS 檢查，照抄範例即以公開已知密碼
    // 部署。任何含該佔位片段的值一律視為弱值；同時擋住其他 `__GENERATE…__`
    // 形式的佔位值，避免換個字面仍照抄通過。
    if lower.contains("generate_with_openssl_rand") || lower.contains("__generate") {
        return true;
    }
    matches!(
        lower.as_str(),
        "" | "change-me"
            | "change-me-dev-secret"
            | "change-me-to-a-long-random-string"
            | "change-me-strong-password"
            | "change-me-strong-root-password"
            | "change-me-strong-admin-password"
            | "__generate_with_openssl_rand__"
            | "admin123"
            | "admin"
            | "password"
            | "secret"
            | "rustdesk"
            | "123456"
            | "12345678"
    )
}

impl Config {
    pub fn from_env() -> Result<Self> {
        // 安全關鍵：JWT_SECRET 與 ADMIN_PASS 必須由部署者明確設定。
        // 缺省時直接拒絕啟動（fail-closed），並拒絕已知的程式碼預設佔位值，
        // 避免以公開已知的密鑰簽發 JWT。
        let jwt_secret = env::var("JWT_SECRET").map_err(|_| {
            anyhow::anyhow!("JWT_SECRET 未設定，請設定一組隨機密鑰（建議 openssl rand -hex 32）")
        })?;
        // JWT_SECRET 是簽發管理員 JWT 的唯一根密鑰：長度不足或為已知弱值時，
        // 攻擊者可直接用公開值自行簽發任意管理員 token，故啟動即拒絕。
        if jwt_secret.trim().len() < 32 || is_known_weak_value(&jwt_secret) {
            anyhow::bail!("JWT_SECRET 至少 32 字元且不可使用已知弱值／佔位值，請設定一組隨機密鑰（建議 openssl rand -hex 32）");
        }
        let admin_pass = env::var("ADMIN_PASS")
            .map_err(|_| anyhow::anyhow!("ADMIN_PASS 未設定，請設定一組強密碼"))?;
        // 種子管理員密碼：至少 12 字元、不可為已知弱值，且需含數字或特殊字元，
        // 與登入策略的密碼強度要求一致（見 validate_password_policy）。
        if admin_pass.trim().len() < 12
            || is_known_weak_value(&admin_pass)
            || !(admin_pass.chars().any(|c| c.is_ascii_digit())
                || admin_pass.chars().any(|c| !c.is_alphanumeric()))
        {
            anyhow::bail!("ADMIN_PASS 至少 12 字元、不可使用已知弱值，且需包含數字或特殊字元");
        }
        // review2-A N5：SECRET_ENCRYPTION_KEY 若有設定，必須 ≥32 字元且不得與
        // JWT_SECRET 相同。舊版短金鑰靜默退回 JWT 衍生、相同值又因同一域分離
        // 字串算出完全相同的金鑰，部署者以為已用專用金鑰，實際沒有。
        // 驗證失敗即啟動報錯（fail-closed），不要靜默降級。
        // 空字串視為未設定：Compose/Zeabur 範本以 `${SECRET_ENCRYPTION_KEY:-}`
        // 傳入，未填時容器內是空字串而非不存在，不應因此拒絕啟動。
        let secret_encryption_key = env::var("SECRET_ENCRYPTION_KEY").ok().filter(|key| {
            if key.trim().is_empty() {
                // 範本以空字串傳入未設定的選填值；但若原本有專用金鑰
                // 被誤清空，靜默退回 JWT 衍生會使舊密文失效，必須留痕。
                eprintln!(
                    "警告：SECRET_ENCRYPTION_KEY 為空，改由 JWT_SECRET 衍生加密金鑰；\
                         若此部署原本使用專用金鑰，既有密文將無法解密"
                );
                false
            } else {
                true
            }
        });
        if let Some(key) = secret_encryption_key.as_deref() {
            if key.trim().len() < 32 {
                anyhow::bail!(
                    "SECRET_ENCRYPTION_KEY 已設定但不足 32 字元，請改用 openssl rand -hex 32 產生的隨機值（或移除該變數，改由 JWT_SECRET 衍生）"
                );
            }
            if is_known_weak_value(key) {
                anyhow::bail!(
                    "SECRET_ENCRYPTION_KEY 不可使用已知弱值／佔位值，請以 openssl rand -hex 32 產生隨機值"
                );
            }
            if key.trim() == jwt_secret.trim() {
                anyhow::bail!(
                    "SECRET_ENCRYPTION_KEY 不可與 JWT_SECRET 相同，請設定一組不同的隨機值"
                );
            }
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
            // CORS 預設不開放跨來源（前端走同源 /api，不需要 CORS）。
            // 需跨來源時由部署者明確設定 CORS_ORIGIN 為後台網域；"*" 僅限本機開發。
            cors_origin: env::var("CORS_ORIGIN").unwrap_or_default(),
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
            secret_encryption_key,
        })
    }
}
