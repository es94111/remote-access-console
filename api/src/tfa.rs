//! 2FA (TOTP) 支援。
//! 提供 base32 密鑰產生、OTP 驗證。
//! 用 totp-rs 產生標準 TOTP，可被 Google Authenticator / Aegis 等 App 掃描。

use anyhow::Result;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::Argon2;
use data_encoding::BASE32_NOPAD;
use rand::RngExt;
use totp_rs::{Algorithm, Builder, Secret};

/// 產生新的 TOTP 密鑰（base32）與對應的 otpauth:// URI（供 QR code 掃描）。
pub fn generate_secret(account: &str, issuer: &str) -> Result<(String, String)> {
    let secret = Secret::generate();
    let raw = secret.as_bytes().to_vec();
    let secret_b32 = BASE32_NOPAD.encode(&raw).to_uppercase();

    let totp = Builder::new()
        .with_algorithm(Algorithm::SHA1)
        .with_digits(6)
        .with_skew(0)
        .with_step_duration(30)
        .with_secret(raw)
        .with_issuer(Some(issuer))
        .with_account_name(account)
        .build()?;
    let uri = totp.to_url()?;
    Ok((secret_b32, uri))
}

/// 驗證使用者輸入的 6 位 OTP 是否正確。容忍 ±1 個 30 秒窗口（時鐘偏移）。
pub fn verify_otp(secret_b32: &str, code: &str) -> bool {
    let Ok(raw) = BASE32_NOPAD.decode(secret_b32.trim().as_bytes()) else {
        return false;
    };
    let Ok(totp) = Builder::new()
        .with_algorithm(Algorithm::SHA1)
        .with_digits(6)
        .with_skew(1) // 容忍 ±1 個 30 秒窗口（時鐘偏移）
        .with_step_duration(30)
        .with_secret(raw)
        .build()
    else {
        return false;
    };
    let code = code.trim();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // check() 會除以 step(30)，這裡傳入秒數，並套用上面的 skew。
    totp.check(code, now).is_some()
}

/// 產生 N 個隨機備用碼（每個 10 字元 A-Z0-9）。回明文清單供一次性顯示。
pub fn generate_backup_codes(count: usize) -> Vec<String> {
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; // 排除易混淆的 0/O/1/I
    let mut rng = rand::rng();
    (0..count)
        .map(|_| {
            (0..10)
                .map(|_| {
                    let idx = rng.random_range(0..CHARS.len());
                    CHARS[idx] as char
                })
                .collect::<String>()
        })
        .collect()
}

/// Hash 備用碼（argon2id，與密碼同法）。salt 由 argon2 自動產生。
pub fn hash_code(code: &str) -> Result<String> {
    Ok(Argon2::default()
        .hash_password(code.as_bytes())
        .map_err(|e| anyhow::anyhow!("hash error: {e}"))?
        .to_string())
}

/// 驗證明文碼是否符合某個 hash。
pub fn verify_code(code: &str, hash: &str) -> bool {
    Argon2::default()
        .verify_password(code.trim().as_bytes(), hash)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_code_roundtrip() {
        let codes = generate_backup_codes(8);
        assert_eq!(codes.len(), 8);
        for c in &codes {
            assert_eq!(c.len(), 10);
            let h = hash_code(c).unwrap();
            assert!(verify_code(c, &h));
            assert!(!verify_code("WRONG0000", &h));
        }
    }

    #[test]
    fn generate_and_verify_roundtrip() {
        let (secret, uri) = generate_secret("alice@example.com", "RustDesk").unwrap();
        assert!(secret.len() >= 16);
        assert!(uri.starts_with("otpauth://"));

        let raw = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
        let totp = Builder::new()
            .with_algorithm(Algorithm::SHA1)
            .with_digits(6)
            .with_skew(0)
            .with_step_duration(30)
            .with_secret(raw)
            .build()
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let code = totp.generate(now).to_string();
        assert!(verify_otp(&secret, &code));
        assert!(!verify_otp(&secret, "000000"));
    }
}
