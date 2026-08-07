use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

/// JWT claims，內含使用者 id、是否管理員、token 版本。
#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: i64, // user id
    pub is_admin: bool,
    pub ver: i32,   // token_version，強制登出時遞增使舊 token 失效
    pub exp: usize, // 過期時間 (epoch secs)
}

/// 密碼 hash（argon2id）。
pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("hash error: {e}"))?;
    Ok(hash.to_string())
}

/// 驗證密碼。
pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// 簽發 JWT。exp 為秒數（預設 7 天）。ver 為 token_version。
pub fn sign_token(
    secret: &str,
    user_id: i64,
    is_admin: bool,
    ver: i32,
    ttl_secs: usize,
) -> anyhow::Result<String> {
    let exp = chrono::Utc::now().timestamp() as usize + ttl_secs;
    let claims = Claims {
        sub: user_id,
        is_admin,
        ver,
        exp,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| anyhow::anyhow!("jwt encode: {e}"))
}

/// 驗證 JWT，回傳 claims。
pub fn verify_token(secret: &str, token: &str) -> anyhow::Result<Claims> {
    let data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &Validation::default(),
    )
    .map_err(|e| anyhow::anyhow!("jwt decode: {e}"))?;
    Ok(data.claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_roundtrip() {
        let hash = hash_password("secret123").unwrap();
        assert!(verify_password("secret123", &hash));
        assert!(!verify_password("wrong", &hash));
    }

    #[test]
    fn jwt_roundtrip() {
        let secret = "test-secret";
        let token = sign_token(secret, 42, true, 0, 3600).unwrap();
        let claims = verify_token(secret, &token).unwrap();
        assert_eq!(claims.sub, 42);
        assert!(claims.is_admin);
        assert_eq!(claims.ver, 0);
    }

    #[test]
    fn jwt_rejects_bad_secret() {
        let token = sign_token("secret-a", 1, false, 0, 3600).unwrap();
        assert!(verify_token("secret-b", &token).is_err());
    }
}
