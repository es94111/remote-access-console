//! 2FA (TOTP) 支援。
//! 提供 base32 密鑰產生、OTP 驗證。
//! 用 totp-rs 產生標準 TOTP，可被 Google Authenticator / Aegis 等 App 掃描。

use anyhow::Result;
use data_encoding::BASE32_NOPAD;
use totp_rs::{Algorithm, Secret, TOTP};

/// 產生新的 TOTP 密鑰（base32）與對應的 otpauth:// URI（供 QR code 掃描）。
pub fn generate_secret(account: &str, issuer: &str) -> Result<(String, String)> {
    // generate_secret() 回傳 Secret::Encoded(base32)，to_bytes() 取回原始位元組
    let secret = Secret::generate_secret();
    let raw = secret.to_bytes()?;
    let secret_b32 = BASE32_NOPAD.encode(&raw).to_uppercase();

    let totp = TOTP::new(
        Algorithm::SHA1,
        6,
        0,  // skew（允許偏移窗口數，我們自己用 generate 驗證，設 0）
        30, // step 秒
        raw,
        Some(issuer.to_string()),
        account.to_string(),
    )?;
    let uri = totp.get_url();
    Ok((secret_b32, uri))
}

/// 驗證使用者輸入的 6 位 OTP 是否正確。容忍 ±1 個 30 秒窗口（時鐘偏移）。
pub fn verify_otp(secret_b32: &str, code: &str) -> bool {
    let Ok(raw) = BASE32_NOPAD.decode(secret_b32.trim().as_bytes()) else {
        return false;
    };
    let Ok(totp) = TOTP::new(Algorithm::SHA1, 6, 0, 30, raw, None, String::new()) else {
        return false;
    };
    let code = code.trim();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        / 30;
    for offset in [-1i64, 0, 1] {
        let slot = now as i64 + offset;
        if slot < 0 {
            continue;
        }
        if totp.generate(slot as u64) == code {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_and_verify_roundtrip() {
        let (secret, uri) = generate_secret("alice@example.com", "RustDesk").unwrap();
        assert!(secret.len() >= 16);
        assert!(uri.starts_with("otpauth://"));

        let raw = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
        let totp = TOTP::new(Algorithm::SHA1, 6, 0, 30, raw, None, String::new()).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let code = totp.generate(now / 30);
        assert!(verify_otp(&secret, &code));
        assert!(!verify_otp(&secret, "000000"));
    }
}
