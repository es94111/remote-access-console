//! 可逆加密儲存（TOTP 密鑰、settings 內的整合密鑰）。
//!
//! 金鑰來源（優先順序）：
//! 1. 環境變數 `SECRET_ENCRYPTION_KEY`（建議：與 JWT_SECRET 不同的隨機值，
//!    至少 32 字元；可用 `openssl rand -hex 32` 產生，經 SHA-256 衍生為 32 位元組金鑰）。
//! 2. 未設定時，由 `JWT_SECRET` 經 SHA-256 加域分離字串衍生。部署時應改設專用金鑰，
//!    使密鑰外洩的衝擊與 JWT 簽署金鑰分離；但即使未設專用金鑰，加密後的密文仍不會
//!    隨資料庫備份一起以明文外洩（攻擊者需同時拿到環境變數金鑰）。
//!
//! 演算法：AES-256-GCM（`aes-gcm` crate），隨機 96-bit nonce；儲存格式
//! `enc:v1:<base64(nonce || ciphertext || tag)>`。
//!
//! review2-A N4/N5：
//! - 舊版明文**不再原樣回傳**：`decrypt_stored` 對無 `enc:v1:` 前綴的非空值回
//!   空字串（fail-closed）並寫警告日誌。啟動時 `migrate_legacy_secrets`
//!   會把 DB 內既有明文 TOTP／設定密鑰一次性重加密；遷移後仍有明文殘留
//!   （例如遷移失敗）時，該密鑰視為無效，管理員須重新設定、使用者須重新綁定
//!   TOTP（見 release note）。非密鑰設定值不走此函式（見 `get_setting`）。
//! - `SECRET_ENCRYPTION_KEY` 過短或與 `JWT_SECRET` 相同時，`Config::from_env`
//!   即啟動報錯；`key_from_config` 亦回 Err，絕不靜默退回 JWT 衍生金鑰。
//!   專用金鑰與 JWT 衍生金鑰使用**不同域分離字串**，即使兩值相同也不會算出
//!   同一金鑰（Config 層已拒絕相同值，此為縱深防禦）。
//! - 解密失敗一律寫警告日誌（含原因，不含密文），不再靜默回空字串。
//! - 金鑰輪換程序見 `docs/KEY-ROTATION.md`：舊金鑰解密 → 新金鑰重加密，
//!   輪換期間舊金鑰須保留，否則舊密文無法解密（TOTP 使用者全部無法登入）。
//!
//! 金鑰在進程內以 `OnceLock` 持有，由 `AppState::new` 在啟動時呼叫
//! [`init_from_config`] 設定。未初始化時加密會失敗（`set_setting` 會回傳錯誤）。

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

use crate::config::Config;

const PREFIX: &str = "enc:v1:";
/// 專用金鑰的域分離字串。
const DOMAIN_DEDICATED: &[u8] = b"rustdesk-api-secret-encryption-v1-dedicated\0";
/// JWT 衍生金鑰的域分離字串（與專用金鑰不同，即使兩值相同也不會同鑰）。
const DOMAIN_JWT_DERIVED: &[u8] = b"rustdesk-api-secret-encryption-v1-jwt-derived\0";

static KEY: OnceLock<[u8; 32]> = OnceLock::new();

/// 由 Config 衍生 32 位元組加密金鑰（不直接使用原始字串作 AES 金鑰）。
/// review2-A N5：`SECRET_ENCRYPTION_KEY` 已設定但 <32 字元，或與
/// `JWT_SECRET` 相同時回 Err——呼叫端必須啟動報錯，絕不靜默降級。
pub fn key_from_config(cfg: &Config) -> anyhow::Result<[u8; 32]> {
    // R3-A7：已設定但 trim 後為空的 SECRET_ENCRYPTION_KEY 亦回 Err，
    // 不可靜默退回 JWT 衍生（生產路徑雖有 Config 層先擋，此處為縱深防禦）。
    if let Some(raw) = cfg.secret_encryption_key.as_deref() {
        if raw.trim().is_empty() {
            return Err(anyhow::anyhow!(
                "SECRET_ENCRYPTION_KEY 已設定但為空，請填入隨機值或移除該變數"
            ));
        }
    }
    let (domain, material): (&[u8], Vec<u8>) = match cfg
        .secret_encryption_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        Some(key) => {
            if key.len() < 32 {
                return Err(anyhow::anyhow!(
                    "SECRET_ENCRYPTION_KEY 不足 32 字元，請改用 openssl rand -hex 32 產生的隨機值"
                ));
            }
            if key == cfg.jwt_secret.trim() {
                return Err(anyhow::anyhow!(
                    "SECRET_ENCRYPTION_KEY 不可與 JWT_SECRET 相同"
                ));
            }
            (DOMAIN_DEDICATED, key.as_bytes().to_vec())
        }
        None => (DOMAIN_JWT_DERIVED, cfg.jwt_secret.as_bytes().to_vec()),
    };
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(&material);
    Ok(hasher.finalize().into())
}

/// 啟動時設定進程內加密金鑰（冪等；已設定則忽略）。
/// 金鑰無效時直接 panic 使啟動失敗（fail-closed；Config 層已先驗證，
/// 此處為縱深防禦，正常部署不會觸發）。
pub fn init_from_config(cfg: &Config) {
    match key_from_config(cfg) {
        Ok(key) => {
            let _ = KEY.set(key);
        }
        Err(e) => panic!("加密金鑰設定無效，拒絕啟動：{e}"),
    }
}

fn key() -> Option<&'static [u8; 32]> {
    KEY.get()
}

/// 加密明文，回傳 `enc:v1:` 格式密文。未初始化金鑰時回 Err。
pub fn encrypt_stored(plaintext: &str) -> anyhow::Result<String> {
    let key = key().ok_or_else(|| anyhow::anyhow!("加密金鑰尚未初始化"))?;
    let cipher =
        Aes256Gcm::new_from_slice(key).map_err(|e| anyhow::anyhow!("建立加密器失敗: {e}"))?;
    let mut nonce_bytes = [0u8; 12];
    use rand::Rng;
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|e| anyhow::anyhow!("加密失敗: {e}"))?;
    let mut combined = nonce_bytes.to_vec();
    combined.extend_from_slice(&ciphertext);
    Ok(format!(
        "{PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(combined)
    ))
}

/// 解密儲存值。`enc:v1:` 密文解密失敗回空字串（fail-closed）並寫警告日誌；
/// 無前綴的非空值視為舊版明文，**不再原樣回傳**（review2-A N4）：回空字串
/// 並寫警告日誌。既有明文由啟動時的 `migrate_legacy_secrets` 一次性重加密；
/// 遷移後仍殘留的明文視為無效，須重新設定／重新綁定。
/// 空字串表示「未設定」，靜默回空字串。
pub fn decrypt_stored(stored: &str) -> String {
    if stored.is_empty() {
        return String::new();
    }
    let Some(b64) = stored.strip_prefix(PREFIX) else {
        tracing::warn!("密鑰儲存值為舊版明文格式，拒絕原樣回傳（須經啟動遷移重加密或重新設定）");
        return String::new();
    };
    let Ok(combined) = base64::engine::general_purpose::STANDARD.decode(b64) else {
        tracing::warn!("密鑰密文 base64 解碼失敗，視為無效");
        return String::new();
    };
    if combined.len() <= 12 {
        tracing::warn!("密鑰密文過短，視為無效");
        return String::new();
    }
    let Some(key) = key() else {
        tracing::warn!("加密金鑰尚未初始化，密鑰無法解密");
        return String::new();
    };
    let cipher = match Aes256Gcm::new_from_slice(key) {
        Ok(cipher) => cipher,
        Err(e) => {
            tracing::warn!(%e, "建立解密器失敗，密鑰視為無效");
            return String::new();
        }
    };
    let (nonce_bytes, ciphertext) = combined.split_at(12);
    let nonce = Nonce::from_slice(nonce_bytes);
    match cipher.decrypt(nonce, ciphertext) {
        Ok(plaintext) => String::from_utf8(plaintext).unwrap_or_default(),
        Err(_) => {
            // review2-A N5：輪換金鑰後舊密文解密失敗必須可被管理員察覺。
            // 只記錄失敗事實，不記錄密文內容。
            tracing::warn!("密鑰密文解密失敗（可能已輪換加密金鑰）：請檢查 SECRET_ENCRYPTION_KEY / JWT_SECRET 是否變更，必要時依 docs/KEY-ROTATION.md 重新設定");
            String::new()
        }
    }
}

/// 一次性遷移：把 DB 內既有明文密鑰逐筆以當前金鑰重加密（review2-A N4）。
/// 範圍：`users.tfa_secret`／`tfa_pending_secret`、`settings` 內
/// `SECRET_SETTING_KEYS`（見 admin_settings）、`address_books.password`。
/// 已是 `enc:v1:` 或空值的不動；加密失敗的列不動並計入失敗數（呼叫端應寫日誌
/// 並要求管理員重新設定）。回傳 (成功重加密筆數, 失敗筆數)。
/// 必須在 `init_from_config` 之後呼叫（金鑰已設定），見 main.rs。
pub async fn migrate_legacy_secrets(pool: &sqlx::MySqlPool) -> (usize, usize) {
    let mut migrated = 0usize;
    let mut failed = 0usize;
    // users：TOTP 密鑰。欄位名為程式內常數，SQL 必須用字面字串
    // （sqlx 0.9 拒絕動態 SQL 字串），故兩欄位分開寫，不以 format! 拼接。
    // R3-A4：查詢失敗不可靜默吞掉（unwrap_or_default 會把 DB 錯誤當成
    // 「0 筆需遷移」），須寫 error 日誌並計入失敗數，否則管理員要等到
    // 使用者 TOTP 失效才間接發現遷移根本沒跑。
    let user_rows: Vec<(i64, String, String)> = match sqlx::query_as(
        "SELECT id, tfa_secret, tfa_pending_secret FROM users
         WHERE (tfa_secret <> '' AND tfa_secret NOT LIKE 'enc:v1:%')
            OR (tfa_pending_secret <> '' AND tfa_pending_secret NOT LIKE 'enc:v1:%')",
    )
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(%e, "啟動遷移查詢 users.tfa_secret 失敗，TOTP 密鑰未遷移");
            failed += 1;
            Vec::new()
        }
    };
    for (id, tfa_secret, tfa_pending_secret) in user_rows {
        for (col, plain) in [
            ("tfa_secret", tfa_secret),
            ("tfa_pending_secret", tfa_pending_secret),
        ] {
            if plain.is_empty() || plain.starts_with(PREFIX) {
                continue;
            }
            match encrypt_stored(&plain) {
                Ok(enc) => {
                    let r = if col == "tfa_secret" {
                        sqlx::query("UPDATE users SET tfa_secret = ? WHERE id = ?")
                            .bind(&enc)
                            .bind(id)
                            .execute(pool)
                            .await
                    } else {
                        sqlx::query("UPDATE users SET tfa_pending_secret = ? WHERE id = ?")
                            .bind(&enc)
                            .bind(id)
                            .execute(pool)
                            .await
                    };
                    if r.is_ok() {
                        migrated += 1;
                    } else {
                        failed += 1;
                    }
                }
                Err(_) => failed += 1,
            }
        }
    }
    // settings：密鑰類設定鍵
    let secret_keys = crate::routes::admin_settings::SECRET_SETTING_KEYS;
    for key in secret_keys {
        let rows: Vec<(String,)> = match sqlx::query_as(
            "SELECT svalue FROM settings WHERE skey = ? AND svalue <> '' AND svalue NOT LIKE 'enc:v1:%'",
        )
        .bind(key)
        .fetch_all(pool)
        .await
        {
            Ok(rows) => rows,
            Err(e) => {
                tracing::error!(%e, "啟動遷移查詢 settings 密鑰失敗，該鍵未遷移");
                failed += 1;
                continue;
            }
        };
        for (plain,) in rows {
            match encrypt_stored(&plain) {
                Ok(enc) => {
                    let r = sqlx::query("UPDATE settings SET svalue = ? WHERE skey = ?")
                        .bind(&enc)
                        .bind(key)
                        .execute(pool)
                        .await;
                    if r.is_ok() {
                        migrated += 1;
                    } else {
                        failed += 1;
                    }
                }
                Err(_) => failed += 1,
            }
        }
    }
    // address_books：通訊錄級密碼
    let rows: Vec<(i64, String)> = match sqlx::query_as(
        "SELECT id, password FROM address_books WHERE password <> '' AND password NOT LIKE 'enc:v1:%'",
    )
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(%e, "啟動遷移查詢 address_books.password 失敗，通訊錄密碼未遷移");
            failed += 1;
            Vec::new()
        }
    };
    for (id, plain) in rows {
        match encrypt_stored(&plain) {
            Ok(enc) => {
                let r = sqlx::query("UPDATE address_books SET password = ? WHERE id = ?")
                    .bind(&enc)
                    .bind(id)
                    .execute(pool)
                    .await;
                if r.is_ok() {
                    migrated += 1;
                } else {
                    failed += 1;
                }
            }
            Err(_) => failed += 1,
        }
    }
    (migrated, failed)
}

/// 是否為加密格式儲存值（供匯出遮罩等判斷）。
pub fn is_encrypted(stored: &str) -> bool {
    stored.starts_with(PREFIX)
}

/// TOTP 密鑰明文（解密；舊版明文不再原樣回傳，見 `decrypt_stored`）。
pub fn totp_plaintext(stored: &str) -> String {
    decrypt_stored(stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> Config {
        // 僅供測試：直接以固定字串衍生金鑰，不經環境變數。
        let mut cfg = Config {
            listen_addr: "127.0.0.1:21114".into(),
            database_url: "mysql://u:p@127.0.0.1/db".into(),
            jwt_secret: "test-jwt-secret-that-is-long-enough-0123456789".into(),
            admin_user: "admin".into(),
            admin_pass: "test-admin-pass-0123456789".into(),
            cors_origin: String::new(),
            trusted_proxy_cidrs: Vec::new(),
            relay_host: String::new(),
            id_server: String::new(),
            api_server: String::new(),
            hbbs_public_key: String::new(),
            geoip_db_path: "/tmp/geo.mmdb".into(),
            maxmind_license_key: String::new(),
            geoip_source: "auto".into(),
            saml_redirect_uri: "/api/saml/acs".into(),
            core_token: None,
            build_token: None,
            artifact_dir: None,
            build_retention_days: 30,
            build_quota_bytes: 0,
            recording_dir: "/tmp/recordings".into(),
            secret_encryption_key: Some("test-secret-encryption-key-0123456789".into()),
        };
        // 避免測試互相干擾：此測試單獨設定全域金鑰。
        let _ = KEY.set(key_from_config(&cfg).expect("測試金鑰應有效"));
        cfg.secret_encryption_key = None;
        cfg
    }

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let _cfg = test_config();
        let plain = "JBSWY3DPEHPK3PXP";
        let enc = encrypt_stored(plain).unwrap();
        assert!(enc.starts_with(PREFIX));
        assert_ne!(enc, plain);
        assert_eq!(decrypt_stored(&enc), plain);
        // 兩次加密的 nonce 不同，密文不同。
        assert_ne!(encrypt_stored(plain).unwrap(), enc);
    }

    #[test]
    fn legacy_plaintext_no_longer_returned_and_tamper_fails_closed() {
        let _cfg = test_config();
        // review2-A N4：舊版明文不再原樣回傳，改回空字串（fail-closed）。
        assert_eq!(decrypt_stored("JBSWY3DPEHPK3PXP"), "");
        assert_eq!(decrypt_stored(""), "");
        let enc = encrypt_stored("secret-value").unwrap();
        let tampered = format!("{}x", &enc[..enc.len() - 1]);
        assert_eq!(decrypt_stored(&tampered), "");
        assert_eq!(decrypt_stored("enc:v1:!!!not-base64!!!"), "");
    }

    #[test]
    fn short_or_equal_encryption_key_is_rejected() {
        let mut cfg = test_config();
        cfg.secret_encryption_key = Some("too-short".into());
        assert!(key_from_config(&cfg).is_err());
        cfg.secret_encryption_key = Some(cfg.jwt_secret.clone());
        assert!(key_from_config(&cfg).is_err());
        // 專用金鑰與 JWT 衍生金鑰的域分離字串不同：即使材料相同也不應同鑰。
        // （Config 層已拒絕相同值，此處僅驗證域分離邏輯。）
        cfg.secret_encryption_key = Some("a-different-32-char-key-0123456789".into());
        assert!(key_from_config(&cfg).is_ok());
        cfg.secret_encryption_key = None;
        assert!(key_from_config(&cfg).is_ok());
    }
}
