use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::Argon2;
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

/// JWT 有效期（秒）。原為 7 天：外洩 token 的有效窗口過長，且登出無法撤銷
/// （見 client.rs logout），故縮短為 1 小時。後續計畫：導入可撤銷的 refresh
/// token（rotation + reuse detection）後再評估是否放寬；目前用戶端需於到期
/// 後重新登入。
pub const JWT_TTL_SECS: usize = 3600;

/// JWT claims，內含使用者 id、是否管理員、token 版本。
#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: i64, // user id
    pub is_admin: bool,
    pub ver: i32,   // token_version，強制登出時遞增使舊 token 失效
    pub exp: usize, // 過期時間 (epoch secs)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sso_reauth_until: Option<i64>,
}

/// 密碼 hash（argon2id）。salt 由 argon2 自動產生。
pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let hash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow::anyhow!("hash error: {e}"))?;
    Ok(hash.to_string())
}

/// 驗證密碼。
pub fn verify_password(password: &str, hash: &str) -> bool {
    Argon2::default()
        .verify_password(password.as_bytes(), hash)
        .is_ok()
}

/// 簽發 JWT。exp 為秒數（預設見 JWT_TTL_SECS，1 小時）。ver 為 token_version。
pub fn sign_token(
    secret: &str,
    user_id: i64,
    is_admin: bool,
    ver: i32,
    ttl_secs: usize,
) -> anyhow::Result<String> {
    sign_session(secret, user_id, is_admin, ver, ttl_secs, None)
}

pub(crate) fn sign_session(
    secret: &str,
    user_id: i64,
    is_admin: bool,
    ver: i32,
    ttl_secs: usize,
    sso_reauth_until: Option<i64>,
) -> anyhow::Result<String> {
    let exp = time::OffsetDateTime::now_utc().unix_timestamp() as usize + ttl_secs;
    let claims = Claims {
        sub: user_id,
        is_admin,
        ver,
        exp,
        sso_reauth_until,
    };
    let key = EncodingKey::from_secret(secret.as_bytes())
        .map_err(|e| anyhow::anyhow!("jwt encode: {e}"))?;
    encode(&Header::default(), &claims, &key).map_err(|e| anyhow::anyhow!("jwt encode: {e}"))
}

/// 驗證 JWT，回傳 claims。
pub fn verify_token(secret: &str, token: &str) -> anyhow::Result<Claims> {
    let key = DecodingKey::from_secret(secret.as_bytes())
        .map_err(|e| anyhow::anyhow!("jwt decode: {e}"))?;
    let data = decode::<Claims>(token, &key, &Validation::default())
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
