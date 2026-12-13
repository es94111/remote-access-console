//! 寄信支援。
//! 支援兩種提供者：
//! - `smtp`：傳統 SMTP（lettre），設定優先讀 `settings` 表（後台可改），缺省時用環境變數 fallback。
//! - `zeabur`：Zeabur Email REST API（https://api.zeabur.com/api/v1/zsend），可查詢信件狀態。
//!
//! 設定優先讀 `settings` 表（後台可改），缺省時用環境變數 fallback。

use lettre::message::{header, Message};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::SmtpTransport;
use lettre::Transport;
use serde_json::{json, Value};

/// 寄信設定，從 `settings` 表或環境變數讀取。
#[derive(Debug, Clone, Default)]
pub struct SmtpConfig {
    /// 提供者：`smtp` 或 `zeabur`
    pub provider: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    pub from: String,
    /// Zeabur API Key（Bearer token）
    pub zeabur_api_key: String,
    /// Zeabur 寄件人（已驗證網域位址）
    pub zeabur_from: String,
    pub oauth_tenant: String,
    pub oauth_client: String,
    pub oauth_secret: String,
}

impl SmtpConfig {
    /// 是否已設定可用。
    pub fn is_configured(&self) -> bool {
        match self.provider.as_str() {
            "zeabur" => !self.zeabur_api_key.is_empty() && !self.zeabur_from.is_empty(),
            "microsoft365" => {
                !self.from.is_empty()
                    && !self.user.is_empty()
                    && uuid::Uuid::parse_str(&self.oauth_tenant).is_ok()
                    && uuid::Uuid::parse_str(&self.oauth_client).is_ok()
                    && !self.oauth_secret.is_empty()
            }
            _ => !self.host.is_empty() && !self.from.is_empty(),
        }
    }

    /// 從資料庫 `settings` 表讀取，缺 key 時回環境變數 fallback。
    pub async fn load(pool: &sqlx::MySqlPool) -> Self {
        let provider = {
            let p = get_setting_or_env(pool, "smtp_provider", "SMTP_PROVIDER").await;
            if p.is_empty() {
                "smtp".to_string()
            } else {
                p
            }
        };
        let host = get_setting_or_env(pool, "smtp_host", "SMTP_HOST").await;
        let port = get_setting_or_env(pool, "smtp_port", "SMTP_PORT")
            .await
            .parse::<u16>()
            .unwrap_or(587);
        let user = get_setting_or_env(pool, "smtp_user", "SMTP_USER").await;
        let pass = get_setting_or_env(pool, "smtp_pass", "SMTP_PASS").await;
        let from = get_setting_or_env(pool, "smtp_from", "SMTP_FROM").await;
        let zeabur_api_key = get_setting_or_env(pool, "zeabur_api_key", "ZEABUR_API_KEY").await;
        let zeabur_from = get_setting_or_env(pool, "zeabur_from", "ZEABUR_FROM").await;
        Self {
            provider,
            host,
            port,
            user,
            pass,
            from,
            zeabur_api_key,
            zeabur_from,
            oauth_tenant: get_setting_or_env(pool, "smtp_oauth_tenant", "SMTP_OAUTH_TENANT").await,
            oauth_client: get_setting_or_env(pool, "smtp_oauth_client", "SMTP_OAUTH_CLIENT").await,
            oauth_secret: get_setting_or_env(pool, "smtp_oauth_secret", "SMTP_OAUTH_SECRET").await,
        }
    }
}

/// 從 `settings` 表讀一個 key，缺省時回環境變數 fallback。
async fn get_setting_or_env(pool: &sqlx::MySqlPool, key: &str, env_key: &str) -> String {
    crate::routes::admin_settings::get_setting(pool, key)
        .await
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| std::env::var(env_key).unwrap_or_default())
}

/// 檢查字串是否含 CRLF 或控制字元（B-09：SMTP 標頭注入）。
/// to/subject/from 皆為郵件標頭值，含 \r/\n 可注入額外標頭
/// （如 Bcc 偷寄、改寫 From）。lettre 雖會對部分標頭做檢查，
/// 但在入口處統一拒絕才是最可靠的防線。
pub fn reject_header_injection(value: &str) -> anyhow::Result<()> {
    if value
        .chars()
        .any(|c| c == '\r' || c == '\n' || c.is_control())
    {
        anyhow::bail!("值含 CRLF 或控制字元，拒絕寄信");
    }
    Ok(())
}

/// 寄一封純文字郵件。回 Ok(Some(email_id))（Zeabur 提供者回傳 email_id，SMTP 回 None）。
pub async fn send_email(
    cfg: &SmtpConfig,
    to: &str,
    subject: &str,
    body: &str,
) -> anyhow::Result<Option<String>> {
    // B-09：標頭注入檢查（to/subject 與設定中的 from）。
    reject_header_injection(to)?;
    reject_header_injection(subject)?;
    reject_header_injection(&cfg.from)?;
    match cfg.provider.as_str() {
        "zeabur" => send_zeabur(cfg, to, subject, body).await.map(Some),
        _ => send_smtp(cfg, to, subject, body).await.map(|_| None),
    }
}

/// 以 SMTP 寄信（lettre）。
async fn send_smtp(cfg: &SmtpConfig, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
    let email = Message::builder()
        .from(
            cfg.from
                .parse::<lettre::message::Mailbox>()
                .map_err(|_| anyhow::anyhow!("SMTP from 位址無效: {}", cfg.from))?,
        )
        .to(to
            .parse::<lettre::message::Mailbox>()
            .map_err(|_| anyhow::anyhow!("收件人位址無效: {to}"))?)
        .subject(subject)
        .header(header::ContentType::TEXT_PLAIN)
        .body(body.to_string())?;

    let timeout = std::time::Duration::from_secs(15);
    let builder = if cfg.provider == "microsoft365" {
        let token = microsoft_access_token(cfg).await?;
        SmtpTransport::starttls_relay("smtp.office365.com")?
            .port(587)
            .authentication(vec![Mechanism::Xoauth2])
            .credentials(Credentials::new(cfg.user.clone(), token))
    } else {
        let mut builder = SmtpTransport::relay(&cfg.host)?.port(cfg.port);
        if !cfg.user.is_empty() {
            builder = builder.credentials(Credentials::new(cfg.user.clone(), cfg.pass.clone()));
        }
        builder
    };
    let mailer = builder.timeout(Some(timeout)).build();

    // 用 spawn_blocking 避免阻塞 tokio worker（SMTP 是阻塞 socket I/O）
    tokio::task::spawn_blocking(move || mailer.send(&email))
        .await
        .map_err(|e| anyhow::anyhow!("SMTP task 失敗: {e}"))?
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!("SMTP 寄信失敗: {e}"))
}

async fn microsoft_access_token(cfg: &SmtpConfig) -> anyhow::Result<String> {
    let tenant = uuid::Uuid::parse_str(&cfg.oauth_tenant)?;
    let client_id = uuid::Uuid::parse_str(&cfg.oauth_client)?.to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let response = client
        .post(format!(
            "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"
        ))
        .form(&[
            ("client_id", client_id.as_str()),
            ("client_secret", cfg.oauth_secret.as_str()),
            ("grant_type", "client_credentials"),
            ("scope", "https://outlook.office365.com/.default"),
        ])
        .send()
        .await?
        .error_for_status()?;
    let json: Value = response.json().await?;
    json["access_token"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("Microsoft 365 未回傳 access token"))
}

/// 以 Zeabur Email REST API 寄信。回傳 Zeabur 的 email_id。
async fn send_zeabur(
    cfg: &SmtpConfig,
    to: &str,
    subject: &str,
    body: &str,
) -> anyhow::Result<String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| anyhow::anyhow!("HTTP client 建立失敗: {e}"))?;
    let resp = client
        .post("https://api.zeabur.com/api/v1/zsend/emails")
        .header("Authorization", format!("Bearer {}", cfg.zeabur_api_key))
        .json(&json!({
            "from": cfg.zeabur_from,
            "to": [to],
            "subject": subject,
            "text": body,
        }))
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("Zeabur API 連線失敗: {e}"))?;
    let status = resp.status();
    let data: Value = resp
        .json()
        .await
        .map_err(|e| anyhow::anyhow!("解析 Zeabur 回應失敗: {e}"))?;
    if !status.is_success() {
        let msg = data
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知錯誤");
        return Err(anyhow::anyhow!("Zeabur 寄信失敗（HTTP {status}）: {msg}"));
    }
    let email_id = data
        .get("id")
        .or_else(|| data.get("email_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok(email_id)
}

/// 查詢 Zeabur 信件狀態。回傳 Zeabur API 的 email detail。
pub async fn zeabur_email_status(cfg: &SmtpConfig, email_id: &str) -> anyhow::Result<Value> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| anyhow::anyhow!("HTTP client 建立失敗: {e}"))?;
    let url = format!(
        "https://api.zeabur.com/api/v1/zsend/emails/{}",
        url_encode(email_id)
    );
    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", cfg.zeabur_api_key))
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("Zeabur API 連線失敗: {e}"))?;
    let status = resp.status();
    let data: Value = resp
        .json()
        .await
        .map_err(|e| anyhow::anyhow!("解析 Zeabur 回應失敗: {e}"))?;
    if !status.is_success() {
        let msg = data
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知錯誤");
        return Err(anyhow::anyhow!(
            "查詢 Zeabur 信件狀態失敗（HTTP {status}）: {msg}"
        ));
    }
    Ok(data)
}

/// 簡易 URL 編碼（不引入 url crate）。
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_check() {
        let empty = SmtpConfig::default();
        assert!(!empty.is_configured());
        // SMTP provider
        let smtp = SmtpConfig {
            provider: "smtp".into(),
            host: "smtp.example.com".into(),
            ..Default::default()
        };
        assert!(!smtp.is_configured());
        let smtp_ok = SmtpConfig {
            provider: "smtp".into(),
            host: "smtp.example.com".into(),
            from: "a@b.com".into(),
            ..Default::default()
        };
        assert!(smtp_ok.is_configured());
        // Zeabur provider
        let zeabur = SmtpConfig {
            provider: "zeabur".into(),
            zeabur_api_key: "zs_xxx".into(),
            ..Default::default()
        };
        assert!(!zeabur.is_configured());
        let zeabur_ok = SmtpConfig {
            provider: "zeabur".into(),
            zeabur_api_key: "zs_xxx".into(),
            zeabur_from: "hello@example.com".into(),
            ..Default::default()
        };
        assert!(zeabur_ok.is_configured());
    }
}
