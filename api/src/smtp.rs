//! SMTP 寄信支援。
//! 設定優先讀 `settings` 表（後台可改），缺省時用環境變數 fallback。
//! 支援 STARTTLS 與純明文（視 SMTP 埠與憑證而定）。

use lettre::message::{header, Message};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::SmtpTransport;
use lettre::Transport;

/// SMTP 設定，從 `settings` 表或環境變數讀取。
#[derive(Debug, Clone, Default)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    pub from: String,
}

impl SmtpConfig {
    /// 是否已設定可用（至少要有 host 與 from）。
    pub fn is_configured(&self) -> bool {
        !self.host.is_empty() && !self.from.is_empty()
    }

    /// 從資料庫 `settings` 表讀取，缺 key 時回環境變數 fallback。
    pub async fn load(pool: &sqlx::MySqlPool) -> Self {
        let host = get_setting_or_env(pool, "smtp_host", "SMTP_HOST").await;
        let port = get_setting_or_env(pool, "smtp_port", "SMTP_PORT")
            .await
            .parse::<u16>()
            .unwrap_or(587);
        let user = get_setting_or_env(pool, "smtp_user", "SMTP_USER").await;
        let pass = get_setting_or_env(pool, "smtp_pass", "SMTP_PASS").await;
        let from = get_setting_or_env(pool, "smtp_from", "SMTP_FROM").await;
        Self {
            host,
            port,
            user,
            pass,
            from,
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

/// 寄一封純文字郵件。回 Err(錯誤訊息) 供端點回報。
pub async fn send_email(
    cfg: &SmtpConfig,
    to: &str,
    subject: &str,
    body: &str,
) -> anyhow::Result<()> {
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

    let mut builder = SmtpTransport::relay(&cfg.host)
        .map_err(|e| anyhow::anyhow!("SMTP relay 設定失敗: {e}"))?
        .port(cfg.port);

    if !cfg.user.is_empty() {
        builder = builder.credentials(Credentials::new(cfg.user.clone(), cfg.pass.clone()));
    }
    let mailer = builder.build();

    // 用 spawn_blocking 避免阻塞 tokio worker（SMTP 是阻塞 socket I/O）
    tokio::task::spawn_blocking(move || mailer.send(&email))
        .await
        .map_err(|e| anyhow::anyhow!("SMTP task 失敗: {e}"))?
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!("SMTP 寄信失敗: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_check() {
        let mut c = SmtpConfig::default();
        assert!(!c.is_configured());
        c.host = "smtp.example.com".into();
        assert!(!c.is_configured());
        c.from = "a@b.com".into();
        assert!(c.is_configured());
    }
}
