//! 用戶端相容端點 — 精確重現官方 RustDesk 用戶端呼叫的協定。
//! 規格來源：rustdesk/rustdesk 用戶端原始碼（src/ui/index.tis、ab.tis、src/hbbs_http）。
//! 錯誤統一為 {"error": "<string>"}，`"Invalid token"` 用戶端會重置 token。

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Html;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{AppState, AuthUser, ClientIp};
use crate::error::ApiError;
use crate::models::User;

// ---------- 請求/回應型別（對應官方規格） ----------

// 欄位名稱對應官方 RustDesk 用戶端規格（camelCase），故在 struct 層級抑制
// `non_snake_case`。注意：必須放在 struct 上，放欄位層級不會抑制 clippy 的此 lint。
#[derive(Deserialize)]
#[allow(non_snake_case)]
pub struct LoginRequest {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub r#type: String,
    #[serde(default)]
    pub verificationCode: String,
    #[serde(default)]
    pub tfaCode: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub deviceInfo: Option<Value>,
}

#[derive(Serialize)]
pub struct UserPayload {
    pub name: String,
    pub display_name: String,
    pub avatar: String,
    pub status: i8,
}

#[derive(Serialize)]
pub struct LoginResponse {
    pub access_token: String,
    pub r#type: String,
    pub user: UserPayload,
}

#[derive(Deserialize)]
pub struct AbGetRequest {}

#[derive(Serialize)]
pub struct AbGetResponse {
    pub data: String, // 雙重編碼：內層是通訊錄 JSON 字串
    pub updated_at: i64,
}

#[derive(Deserialize)]
pub struct AbSetRequest {
    #[serde(default)]
    pub data: String,
}

#[derive(Deserialize)]
pub struct IdUuidRequest {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub uuid: String,
}

#[derive(Default, Deserialize)]
pub struct PageQuery {
    pub current: Option<usize>,
    #[serde(rename = "pageSize")]
    pub page_size: Option<usize>,
    pub status: Option<i8>,
}

/// 自訂用戶端設定下載的查詢參數。
/// `device`：依設備群組/GeoIP 挑中繼；`ip`：直接以該 IP 挑中繼；皆不帶則回通用設定。
#[derive(Default, Deserialize)]
pub struct ClientConfigQuery {
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub ip: String,
}

// ---------- 路由 ----------

// ---------- 登入 ----------

/// 登入能力探測（官方用戶端在呼叫其他 API 前先打此端點做 TLS 探測）。
/// 回傳支援的登入方式，供用戶端決定顯示哪種登入 UI。
/// email_code 是否可用取決於 SMTP 是否已設定；oauth 是否可用取決於 OIDC。
pub async fn login_options(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let smtp = crate::smtp::SmtpConfig::load(&state.pool).await;
    let email_code = smtp.is_configured();
    let oidc = crate::routes::admin_oidc::OidcFull::load(&state.pool).await;
    let oauth = oidc.is_configured();
    let saml = crate::routes::admin_saml::SamlFull::load(&state.pool).await;
    let saml_enabled = saml.is_configured();
    let mut login = vec!["account"];
    if email_code {
        login.push("email_code");
    }
    if oauth {
        login.push("oauth");
    }
    if saml_enabled {
        login.push("saml");
    }
    Ok(Json(json!({
        "login": login,
        "email_code": email_code,
        "oauth": oauth,
        "saml": saml_enabled,
        "tfa": false,
    })))
}

/// RustDesk 用戶端的 TOTP 續接不會重送密碼；用短效伺服器端 challenge
/// 證明同一帳號剛剛已通過第一因素，避免 username + TOTP 直接換 JWT。
fn tfa_login_challenges() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    static CHALLENGES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, i64>>,
    > = std::sync::OnceLock::new();
    CHALLENGES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

const TFA_LOGIN_CHALLENGE_TTL_SECS: i64 = 120;

fn tfa_challenge_key(body: &LoginRequest) -> String {
    body.username.trim().to_ascii_lowercase()
}

fn issue_tfa_login_challenge(body: &LoginRequest) {
    let now = chrono::Utc::now().timestamp();
    let mut challenges = tfa_login_challenges().lock().unwrap();
    challenges.retain(|_, created| now - *created <= TFA_LOGIN_CHALLENGE_TTL_SECS);
    challenges.insert(tfa_challenge_key(body), now);
}

fn has_tfa_login_challenge(body: &LoginRequest) -> bool {
    let now = chrono::Utc::now().timestamp();
    let mut challenges = tfa_login_challenges().lock().unwrap();
    challenges.retain(|_, created| now - *created <= TFA_LOGIN_CHALLENGE_TTL_SECS);
    challenges
        .get(&tfa_challenge_key(body))
        .is_some_and(|created| now - *created <= TFA_LOGIN_CHALLENGE_TTL_SECS)
}

fn consume_tfa_login_challenge(body: &LoginRequest) {
    tfa_login_challenges()
        .lock()
        .unwrap()
        .remove(&tfa_challenge_key(body));
}

pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<LoginRequest>,
) -> Result<Json<Value>, ApiError> {
    // 支援 type: account（帳密）、email_code（email 驗證碼）、oauth（OIDC，個人版回未支援）。
    // 2FA 續接：若使用者已啟用 TOTP，第一次登入回 type:"email_check" + tfa_type（官方用戶端
    // 以 on_2fa_check 顯示驗證碼輸入框），用戶端帶 tfaCode 再以 type:"email_code" POST 一次完成登入。
    match body.r#type.as_str() {
        "oauth" => {
            // 用戶端若要求 oauth 登入，應走 /api/oauth/redirect → IdP → /api/oauth/callback。
            // 此端點僅在 OIDC 未設定時被誤觸。
            let oidc = crate::routes::admin_oidc::OidcFull::load(&state.pool).await;
            if oidc.is_configured() {
                return Err(ApiError::bad_request(
                    "請透過瀏覽器 SSO 登入流程（/api/oauth/redirect）",
                ));
            }
            return Err(ApiError::bad_request("OAuth 登入未啟用"));
        }
        "email_code" => {
            // 官方用戶端 2FA 續接：對 TOTP，用戶端在收到 type:"email_check" + tfa_type 後，
            // 會以 type:"email_code" 再 POST 一次，並把驗證碼同時放在 tfaCode 與 verificationCode
            // （見 rustdesk/src/ui/index.tis on_2fa_check）。tfaCode 非空即為 2FA 續接。
            if !body.tfaCode.is_empty() {
                return tfa_continuation_login(&state, &body).await;
            }
            // Email 驗證碼登入：body.username 為 email，body.verificationCode 為驗證碼
            return email_code_login(&state, &body).await;
        }
        _ => {}
    }

    let user: Option<User> = sqlx::query_as("SELECT * FROM users WHERE name = ? OR email = ?")
        .bind(&body.username)
        .bind(&body.username)
        .fetch_optional(&state.pool)
        .await?;

    let mut user = match user {
        Some(u) => u,
        None => {
            // 本機找不到使用者：若啟用 LDAP，嘗試 LDAP bind 驗證；成功則自動建立使用者。
            let ldap = crate::routes::admin_ldap::LdapFull::load(&state.pool).await;
            if ldap.is_configured() {
                if let Some((display_name, email)) =
                    crate::routes::admin_ldap::bind_verify(&ldap, &body.username, &body.password)
                        .await
                {
                    let guid = uuid::Uuid::new_v4().to_string();
                    let hash = crate::auth::hash_password(&body.password)
                        .map_err(|e| ApiError::internal(e.to_string()))?;
                    let _ = sqlx::query(
                        "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status, email_verified)
                         VALUES (?, ?, ?, ?, ?, FALSE, 1, TRUE)",
                    )
                    .bind(&guid)
                    .bind(&body.username)
                    .bind(&hash)
                    .bind(&email)
                    .bind(if display_name.is_empty() {
                        body.username.clone()
                    } else {
                        display_name
                    })
                    .execute(&state.pool)
                    .await;
                    let u: User = sqlx::query_as("SELECT * FROM users WHERE name = ?")
                        .bind(&body.username)
                        .fetch_one(&state.pool)
                        .await?;
                    let token = crate::auth::sign_token(
                        &state.cfg.jwt_secret,
                        u.id,
                        u.is_admin,
                        u.token_version,
                        7 * 24 * 3600,
                    )?;
                    register_device(&state, &u, &body).await;
                    return Ok(Json(json!({
                        "access_token": token,
                        "type": "access_token",
                        "user": {
                            "name": u.name,
                            "display_name": u.display_name,
                            "avatar": u.avatar,
                            "status": u.status,
                        }
                    })));
                }
            }
            // 暴力破解偵測
            detect_brute_force(&state, &body.username).await;
            return Err(ApiError::bad_request("使用者名稱或密碼錯誤"));
        }
    };

    // 本機使用者密碼驗證失敗：再嘗試 LDAP（可能是 LDAP 建立後改了密碼）
    if !crate::auth::verify_password(&body.password, &user.password_hash) {
        let ldap = crate::routes::admin_ldap::LdapFull::load(&state.pool).await;
        if ldap.is_configured() {
            if let Some((display_name, email)) =
                crate::routes::admin_ldap::bind_verify(&ldap, &body.username, &body.password).await
            {
                // 更新本機使用者資料以同步 LDAP
                let _ = sqlx::query(
                    "UPDATE users SET email = IF(email = '', ?, email), display_name = IF(display_name = '', ?, display_name), email_verified = TRUE WHERE id = ?",
                )
                .bind(&email)
                .bind(&display_name)
                .bind(user.id)
                .execute(&state.pool)
                .await;
                // 重新載入
                user = sqlx::query_as("SELECT * FROM users WHERE id = ?")
                    .bind(user.id)
                    .fetch_one(&state.pool)
                    .await?;
                let token = crate::auth::sign_token(
                    &state.cfg.jwt_secret,
                    user.id,
                    user.is_admin,
                    user.token_version,
                    7 * 24 * 3600,
                )?;
                register_device(&state, &user, &body).await;
                return Ok(Json(json!({
                    "access_token": token,
                    "type": "access_token",
                    "user": {
                        "name": user.name,
                        "display_name": user.display_name,
                        "avatar": user.avatar,
                        "status": user.status,
                    }
                })));
            }
        }
        // 暴力破解偵測：記錄失敗登入，若短時間內過多則寫入 alarm 日誌
        detect_brute_force(&state, &body.username).await;
        return Err(ApiError::bad_request("使用者名稱或密碼錯誤"));
    }

    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }

    // 登入策略：失敗次數限制（每 5 分鐘內超過 N 次失敗則暫時鎖定）
    if check_login_locked(&state, &body.username).await {
        return Err(ApiError::forbidden(
            "Too many failed attempts, please try later",
        ));
    }

    // TOTP 強制：若管理員已啟用強制，未啟用 2FA 的使用者登入被拒
    let tfa_enforced = super::admin_settings::get_setting(&state.pool, "tfa_enforced")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if tfa_enforced && !user.tfa_enabled {
        return Err(ApiError::forbidden(
            "Two-factor authentication required, please enable 2FA first",
        ));
    }

    // IP 白名單檢查：若使用者設了白名單，來源 IP 必須在其中
    if let Some(wl) = user.ip_whitelist.as_deref() {
        if !wl.trim().is_empty() && !ip_allowed(&ip, wl) {
            // 寫 alarm 日誌
            let _ = sqlx::query(
                "INSERT INTO audit_logs (kind, action, detail) VALUES ('alarm', 'ip_whitelist', ?)",
            )
            .bind(format!(
                "Login from {} denied for user '{}' (not in whitelist)",
                ip, user.name
            ))
            .execute(&state.pool)
            .await;
            return Err(ApiError::forbidden("IP not in whitelist"));
        }
    }

    // 2FA：若使用者已啟用 TOTP，且本次未帶 tfaCode，則要求 2FA。
    if user.tfa_enabled && body.tfaCode.is_empty() {
        issue_tfa_login_challenge(&body);
        // 官方 RustDesk 用戶端只認得 type:"email_check" 的 2FA 續接（見 rustdesk/src/ui/index.tis
        // login()：只有 email_check 會進入 on_2fa_check，其他 type 一律視為登入成功）。
        // tfa_type 非 "email_check" 時，用戶端顯示「2FA code」輸入框，並在續接請求把驗證碼
        // 放在 tfaCode。請勿在此回傳 tfa_required——用戶端不認識它，會把 undefined 當 token
        // 存下，後續 API 全部 401 而登入失敗。
        return Ok(Json(json!({
            "type": "email_check",
            "tfa_type": "totp",
            "user": {
                "name": user.name,
                "display_name": user.display_name,
                "avatar": user.avatar,
                "status": user.status,
                "email": user.email,
            }
        })));
    }

    // 若帶了 tfaCode，驗證 TOTP 或備用碼。
    if user.tfa_enabled && !body.tfaCode.is_empty() {
        let otp_ok = crate::tfa::verify_otp(&user.tfa_secret, &body.tfaCode);
        let backup_ok = verify_backup_code(&state, user.id, &body.tfaCode).await;
        if !otp_ok && !backup_ok {
            detect_brute_force(&state, &body.username).await;
            if check_login_locked(&state, &body.username).await {
                return Err(ApiError::forbidden(
                    "Too many failed attempts, please try later",
                ));
            }
            return Err(ApiError::bad_request("驗證碼錯誤"));
        }
    }

    let token = crate::auth::sign_token(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        7 * 24 * 3600,
    )?;

    // 登記設備
    register_device(&state, &user, &body).await;

    let resp = LoginResponse {
        access_token: token,
        r#type: "access_token".into(),
        user: UserPayload {
            name: user.name.clone(),
            display_name: user.display_name,
            avatar: user.avatar,
            status: user.status,
        },
    };
    Ok(Json(json!(resp)))
}

// ---------- Email 登入驗證 ----------

/// 產生並寄送 Email 登入驗證碼到指定信箱。
/// 驗證碼存 `email_codes` 表，5 分鐘內有效，單次使用。
pub(crate) async fn send_login_code(state: &AppState, email: &str) -> Result<(), ApiError> {
    let smtp = crate::smtp::SmtpConfig::load(&state.pool).await;
    if !smtp.is_configured() {
        return Err(ApiError::bad_request("SMTP 尚未設定，無法寄送驗證碼"));
    }

    // 產生 6 位數字驗證碼並 hash 儲存
    let code: String = {
        use rand::RngExt;
        let mut rng = rand::rng();
        (0..6)
            .map(|_| rng.random_range(0..10).to_string())
            .collect()
    };
    let code_hash = crate::tfa::hash_code(&code).map_err(|e| ApiError::internal(e.to_string()))?;
    let expires_at = chrono::Utc::now().naive_utc() + chrono::Duration::minutes(5);

    // 先清除該 email 舊的未用驗證碼，再插入新的
    let _ = sqlx::query("DELETE FROM email_codes WHERE email = ? AND used = FALSE")
        .bind(email)
        .execute(&state.pool)
        .await;
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, purpose, expires_at, used) VALUES (?, ?, 'login', ?, FALSE)",
    )
    .bind(email)
    .bind(&code_hash)
    .bind(expires_at)
    .execute(&state.pool)
    .await?;

    // 寄信（標題帶品牌名）
    let brand = super::admin_branding::app_name(&state.pool).await;
    let subject = format!("{brand} 登入驗證碼");
    let body_text = format!("您的登入驗證碼是：{code}\n驗證碼 5 分鐘內有效。");
    let email_id = crate::smtp::send_email(&smtp, email, &subject, &body_text)
        .await
        .map_err(|e| ApiError::bad_request(format!("寄送失敗: {e}")))?;
    // 寫入寄信紀錄
    let _ = sqlx::query(
        "INSERT INTO email_logs (email_id, provider, recipient, subject, status)
         VALUES (?, ?, ?, ?, 'sent')",
    )
    .bind(email_id.unwrap_or_default())
    .bind(&smtp.provider)
    .bind(email)
    .bind(subject)
    .execute(&state.pool)
    .await;

    Ok(())
}

/// 驗證 Email 登入驗證碼（成功則標記已用）。
pub(crate) async fn verify_login_code(
    state: &AppState,
    email: &str,
    code: &str,
) -> Result<bool, ApiError> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, code_hash FROM email_codes
         WHERE email = ? AND purpose = 'login' AND used = FALSE
           AND expires_at > NOW()",
    )
    .bind(email)
    .fetch_all(&state.pool)
    .await?;
    for (id, hash) in rows {
        if crate::tfa::verify_code(code, &hash) {
            let _ = sqlx::query("UPDATE email_codes SET used = TRUE WHERE id = ?")
                .bind(id)
                .execute(&state.pool)
                .await;
            return Ok(true);
        }
    }
    Ok(false)
}

/// 每個 email 的寄信頻率限制（60 秒內只寄一次）。
/// 避免攻擊者反覆呼叫造成 email 轟炸，或持續作廢受害者尚未使用的驗證碼（登入 DoS）。
fn email_code_send_limits() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> =
        std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

const EMAIL_CODE_SEND_MIN_INTERVAL_SECS: i64 = 60;
const EMAIL_CODE_SEND_TRACK_SECS: i64 = 600;

/// 寄送 Email 驗證碼到指定信箱。body: {username: <email>}。
/// 驗證碼存 `email_codes` 表，5 分鐘內有效，單次使用。
pub async fn send_email_code(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let email = body["username"].as_str().unwrap_or("").trim().to_string();
    if email.is_empty() {
        return Err(ApiError::bad_request("email 不能為空"));
    }

    // 該 email 必須對應到一個使用者
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        // 安全：統一回應成功（不寄信），避免帳號枚舉——否則 `reason:"no_user"`
        // 會洩漏該 email 是否已註冊，攻擊者可掃描有效帳號。
        return Ok(Json(json!({ "sent": true })));
    }

    // 寄信頻率限制：60 秒內同一 email 只允許寄一次。
    {
        let now = chrono::Utc::now().timestamp();
        let mut map = email_code_send_limits().lock().unwrap();
        if let Some(&last) = map.get(&email) {
            if now - last < EMAIL_CODE_SEND_MIN_INTERVAL_SECS {
                return Err(ApiError::bad_request("寄信過於頻繁，請稍後再試"));
            }
        }
        map.insert(email.clone(), now);
        // 清理過期（避免無限增長）
        map.retain(|_, t| now - *t < EMAIL_CODE_SEND_TRACK_SECS);
    }

    send_login_code(&state, &email).await?;
    Ok(Json(json!({ "sent": true })))
}

/// 用 Email 驗證碼登入。body.username 為 email，body.verificationCode 為驗證碼。
async fn email_code_login(state: &AppState, body: &LoginRequest) -> Result<Json<Value>, ApiError> {
    let email = body.username.trim().to_string();
    let code = body.verificationCode.trim().to_string();
    if email.is_empty() || code.is_empty() {
        return Err(ApiError::bad_request("email 和驗證碼不能為空"));
    }

    // 找未用的驗證碼，檢查是否匹配且未過期
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, code_hash FROM email_codes
         WHERE email = ? AND purpose = 'login' AND used = FALSE
           AND expires_at > NOW()",
    )
    .bind(&email)
    .fetch_all(&state.pool)
    .await?;

    let mut matched = false;
    for (id, hash) in rows {
        if crate::tfa::verify_code(&code, &hash) {
            let _ = sqlx::query("UPDATE email_codes SET used = TRUE WHERE id = ?")
                .bind(id)
                .execute(&state.pool)
                .await;
            matched = true;
            break;
        }
    }
    if !matched {
        return Err(ApiError::bad_request("驗證碼錯誤或已過期"));
    }

    // 依 email 找使用者並登入
    let user: User = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::bad_request("使用者不存在"))?;
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }

    let token = crate::auth::sign_token(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        7 * 24 * 3600,
    )?;
    register_device(state, &user, body).await;

    Ok(Json(json!({
        "access_token": token,
        "type": "access_token",
        "user": {
            "name": user.name,
            "display_name": user.display_name,
            "avatar": user.avatar,
            "status": user.status,
        }
    })))
}

/// 官方用戶端 2FA 續接登入。
///
/// 官方 RustDesk 用戶端在收到 type:"email_check" + tfa_type（非 email_check）後，會以
/// type:"email_code" 再 POST 一次 /api/login，並把 TOTP/備用碼放在 `tfaCode`
/// （同時也放 `verificationCode`，此處以 tfaCode 為準）。此請求不含密碼，因此不重新驗證密碼，
/// 只驗證 2FA 碼後簽發 token——與 email_code_login 對續接請求的處理一致。
/// 安全性：TOTP 為 6 位數字、30 秒窗口（每次嘗試 1/10^6），備用碼為 10 字元隨機碼，
/// 遠端暴力破解不可行；且仍套用登入鎖定與暴力破解偵測。
async fn tfa_continuation_login(
    state: &AppState,
    body: &LoginRequest,
) -> Result<Json<Value>, ApiError> {
    let user: Option<User> = sqlx::query_as("SELECT * FROM users WHERE name = ? OR email = ?")
        .bind(&body.username)
        .bind(&body.username)
        .fetch_optional(&state.pool)
        .await?;
    let user = match user {
        Some(u) => u,
        None => {
            detect_brute_force(state, &body.username).await;
            return Err(ApiError::bad_request("使用者名稱或密碼錯誤"));
        }
    };
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }
    if check_login_locked(state, &body.username).await {
        return Err(ApiError::forbidden(
            "Too many failed attempts, please try later",
        ));
    }
    if !user.tfa_enabled {
        detect_brute_force(state, &body.username).await;
        return Err(ApiError::bad_request("此帳號未啟用兩步驟驗證"));
    }
    if !has_tfa_login_challenge(body) {
        detect_brute_force(state, &body.username).await;
        return Err(ApiError::bad_request(
            "2FA challenge 已過期，請重新以密碼登入",
        ));
    }
    let otp_ok = crate::tfa::verify_otp(&user.tfa_secret, &body.tfaCode);
    let backup_ok = verify_backup_code(state, user.id, &body.tfaCode).await;
    if !otp_ok && !backup_ok {
        detect_brute_force(state, &body.username).await;
        return Err(ApiError::bad_request("驗證碼錯誤"));
    }
    consume_tfa_login_challenge(body);
    let token = crate::auth::sign_token(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        7 * 24 * 3600,
    )?;
    register_device(state, &user, body).await;
    Ok(Json(json!({
        "access_token": token,
        "type": "access_token",
        "user": {
            "name": user.name,
            "display_name": user.display_name,
            "avatar": user.avatar,
            "status": user.status,
        }
    })))
}

// ---------- 登出 ----------

pub async fn logout(
    State(_state): State<AppState>,
    _auth: AuthUser,
    Json(_body): Json<IdUuidRequest>,
) -> Result<Json<Value>, ApiError> {
    // 無狀態 JWT：登出僅為告知，前端會刪除 token。
    Ok(Json(json!({})))
}

// ---------- 目前使用者 ----------

pub async fn current_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(_body): Json<IdUuidRequest>,
) -> Result<Json<Value>, ApiError> {
    let user: User = sqlx::query_as("SELECT * FROM users WHERE id = ?")
        .bind(auth.0.sub)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Invalid token"))?;

    let user_payload = json!({
        "name": user.name,
        "display_name": user.display_name,
        "avatar": user.avatar,
        "status": user.status,
    });

    // verifier：官方為 token 簽章；個人版回簡單字串即可（用戶端 verify_login 目前 stub 為 true）。
    let verifier = "self-signed-verifier";

    Ok(Json(json!({ "user": user_payload, "verifier": verifier })))
}

// ---------- 通訊錄 ----------

/// GET 通訊錄。回傳 {data: "<JSON string>", updated_at}。
pub async fn ab_get(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(_body): Json<AbGetRequest>,
) -> Result<Json<Value>, ApiError> {
    let (data, updated_at) = load_ab(&state, auth.0.sub).await?;
    Ok(Json(json!({ "data": data, "updated_at": updated_at })))
}

/// 儲存通訊錄。body {data: "<JSON string>"}。
pub async fn ab_set(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<AbSetRequest>,
) -> Result<Json<Value>, ApiError> {
    let ab = find_or_create_ab(&state, auth.0.sub).await?;

    // 覆寫此使用者的通訊錄內容（個人版單一資料列）
    sqlx::query(
        "INSERT INTO peers (ab_id, data) VALUES (?, ?)
         ON DUPLICATE KEY UPDATE data = VALUES(data)",
    )
    .bind(ab.id)
    .bind(&body.data)
    .execute(&state.pool)
    .await?;

    Ok(Json(json!({})))
}

// ---------- 心跳 / 系統資訊 ----------

/// 設備心跳。官方用戶端定期 POST（每 3 秒，空閒時 15 秒），內含設備 id/uuid/version。
/// 我們用它更新設備的 last_online，作為「線上設備」的判斷依據。
///
/// 注意：官方用戶端的心跳**不帶 Bearer token**（與審計上傳一樣由背景服務送出），
/// 因此此端點刻意不做 JWT 驗證，僅以 body 內的設備 id/uuid 對應設備。
/// 設備擁有者仍由登入流程的 register_device 設定，此處不會改寫既有的擁有者；
/// 心跳 body 不含 name，故名稱只在首次建立時以 guid 暫代，之後由登入流程補上。
/// 設備是否已被管理端停用（status=0）。停用設備不回寫 last_online，
/// 避免停用後又因心跳/登入復活為在線狀態。
async fn device_is_disabled(pool: &sqlx::MySqlPool, guid: &str) -> bool {
    let row: Option<(i8,)> = sqlx::query_as("SELECT status FROM devices WHERE guid = ?")
        .bind(guid)
        .fetch_optional(pool)
        .await
        .unwrap_or(None);
    matches!(row, Some((0,)))
}

pub async fn heartbeat(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let guid = body["id"].as_str().or_else(|| body["uuid"].as_str());
    if let Some(guid) = guid {
        // 停用設備：不更新 last_online / 不復活。協定上仍回成功避免用戶端重試。
        if device_is_disabled(&state.pool, guid).await {
            return Ok(Json(json!({})));
        }
        let os = body["os"].as_str().unwrap_or("").to_string();
        let platform = body["platform"].as_str().unwrap_or("").to_string();
        let name = body["name"].as_str().unwrap_or("").to_string();
        let insert_name = if name.is_empty() {
            guid.to_string()
        } else {
            name.clone()
        };
        let last_ip = if ip == "0.0.0.0" {
            String::new()
        } else {
            ip.clone()
        };
        let _ = sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id, os, platform, last_online, status, last_ip)
             VALUES (?, ?, NULL, ?, ?, NOW(), 1, ?)
             ON DUPLICATE KEY UPDATE
                name = IF(? = '', name, ?),
                os = IF(? = '', os, ?),
                platform = IF(? = '', platform, ?),
                last_online = NOW(),
                last_ip = IF(? = '', last_ip, ?)",
        )
        .bind(guid)
        .bind(&insert_name)
        .bind(&os)
        .bind(&platform)
        .bind(&last_ip)
        .bind(&name)
        .bind(&name)
        .bind(&os)
        .bind(&os)
        .bind(&platform)
        .bind(&platform)
        .bind(&last_ip)
        .bind(&last_ip)
        .execute(&state.pool)
        .await;
    }
    Ok(Json(json!({})))
}

/// 系統資訊上傳。官方用戶端在登入後上傳完整設備資訊，同樣不帶 token。
/// 回傳固定字串 "SYSINFO_UPDATED"（官方用戶端以此判斷上傳成功，避免重複上傳）。
pub async fn sysinfo(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<Value>,
) -> Result<String, ApiError> {
    let guid = body["id"].as_str().or_else(|| body["uuid"].as_str());
    if let Some(guid) = guid {
        // 停用設備：不更新 last_online、不復活。回傳成功字串維持協定。
        if device_is_disabled(&state.pool, guid).await {
            return Ok("SYSINFO_UPDATED".to_string());
        }
        let os = body["os"].as_str().unwrap_or("").to_string();
        let platform = body["platform"].as_str().unwrap_or("").to_string();
        let name = body["name"].as_str().unwrap_or("").to_string();
        let insert_name = if name.is_empty() {
            guid.to_string()
        } else {
            name.clone()
        };
        let last_ip = if ip == "0.0.0.0" {
            String::new()
        } else {
            ip.clone()
        };
        let _ = sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id, os, platform, last_online, status, last_ip)
             VALUES (?, ?, NULL, ?, ?, NOW(), 1, ?)
             ON DUPLICATE KEY UPDATE
                name = IF(? = '', name, ?),
                os = IF(? = '', os, ?),
                platform = IF(? = '', platform, ?),
                last_online = NOW(),
                last_ip = IF(? = '', last_ip, ?)",
        )
        .bind(guid)
        .bind(&insert_name)
        .bind(&os)
        .bind(&platform)
        .bind(&last_ip)
        .bind(&name)
        .bind(&name)
        .bind(&os)
        .bind(&os)
        .bind(&platform)
        .bind(&platform)
        .bind(&last_ip)
        .bind(&last_ip)
        .execute(&state.pool)
        .await;
    }
    Ok("SYSINFO_UPDATED".to_string())
}

/// 版本檢查。官方用戶端在決定是否上傳 sysinfo 前呼叫，同樣不帶 token，
/// 且請求 body 為空字串（非 JSON），故不萃取 body。
/// 回傳純文字版本字串（官方協定）。
pub async fn sysinfo_ver(State(_state): State<AppState>) -> Result<String, ApiError> {
    Ok("1.0.0".to_string())
}

// ---------- 群組面板（新版 RustDesk 用戶端） ----------

/// 回傳目前帳號可存取的設備。一般使用者可看本人、同群組及跨群組規則允許的設備。
pub async fn accessible_peers(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    // 停用取得可存取裝置開關
    let disabled = super::admin_settings::get_setting(&state.pool, "disable_accessible_devices")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if disabled {
        return Ok(Json(json!({ "total": 0, "data": [] })));
    }
    type PeerRow = (
        String,
        String,
        String,
        String,
        i8,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );

    let status = query.status.unwrap_or(1);
    let rows: Vec<PeerRow> = if auth.0.is_admin {
        sqlx::query_as(
            "SELECT d.guid, d.name, d.os, d.platform, d.status, d.note,
                    u.guid AS user_guid, u.name AS user_name,
                    dg.name AS device_group_name
             FROM devices d
             LEFT JOIN users u ON u.id = d.owner_user_id
             LEFT JOIN device_groups dg ON dg.id = d.device_group_id
             WHERE d.status = ? ORDER BY d.id",
        )
        .bind(status)
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT DISTINCT d.guid, d.name, d.os, d.platform, d.status, d.note,
                    owner.guid AS user_guid, owner.name AS user_name,
                    dg.name AS device_group_name
             FROM devices d
             JOIN users owner ON owner.id = d.owner_user_id
             JOIN users me ON me.id = ?
             LEFT JOIN group_access ga
               ON ga.from_group_id = me.group_id AND ga.to_group_id = owner.group_id
             LEFT JOIN device_groups dg ON dg.id = d.device_group_id
             LEFT JOIN device_group_access dga
               ON dga.device_group_id = d.device_group_id
              AND (dga.target_type = 'user' AND dga.target_id = me.id
                   OR dga.target_type = 'group' AND dga.target_id = me.group_id)
             WHERE d.status = ?
               AND (owner.id = me.id
                    OR (me.group_id IS NOT NULL AND owner.group_id = me.group_id)
                    OR ga.id IS NOT NULL
                    OR dga.id IS NOT NULL)
             ORDER BY d.guid",
        )
        .bind(auth.0.sub)
        .bind(status)
        .fetch_all(&state.pool)
        .await?
    };

    let total = rows.len();
    let (start, page_size) = page_bounds(&query, total);
    let data: Vec<Value> = rows
        .into_iter()
        .skip(start)
        .take(page_size)
        .map(
            |(id, device_name, os, platform, status, note, user, user_name, device_group_name)| {
                let os = if os.is_empty() { platform } else { os };
                json!({
                    "id": id,
                    "info": {
                        "username": "",
                        "os": os,
                        "device_name": device_name,
                    },
                    "status": status,
                    "user": user.unwrap_or_default(),
                    "user_name": user_name.unwrap_or_default(),
                    "device_group_name": device_group_name,
                    "note": note.unwrap_or_default(),
                })
            },
        )
        .collect();
    Ok(Json(json!({ "total": total, "data": data })))
}

/// 回傳可存取設備所屬的設備群組；舊用戶端不呼叫此端點。
pub async fn accessible_device_groups(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    // 停用取得可存取裝置開關
    let disabled = super::admin_settings::get_setting(&state.pool, "disable_accessible_devices")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if disabled {
        return Ok(Json(json!({ "total": 0, "data": [] })));
    }
    let rows: Vec<(String,)> = if auth.0.is_admin {
        sqlx::query_as("SELECT name FROM device_groups ORDER BY name")
            .fetch_all(&state.pool)
            .await?
    } else {
        sqlx::query_as(
            "SELECT DISTINCT dg.name
             FROM device_groups dg
             JOIN devices d ON d.device_group_id = dg.id AND d.status = 1
             JOIN users owner ON owner.id = d.owner_user_id
             JOIN users me ON me.id = ?
             LEFT JOIN group_access ga
               ON ga.from_group_id = me.group_id AND ga.to_group_id = owner.group_id
             LEFT JOIN device_group_access dga
               ON dga.device_group_id = dg.id
              AND (dga.target_type = 'user' AND dga.target_id = me.id
                   OR dga.target_type = 'group' AND dga.target_id = me.group_id)
             WHERE owner.id = me.id
                OR (me.group_id IS NOT NULL AND owner.group_id = me.group_id)
                OR ga.id IS NOT NULL
                OR dga.id IS NOT NULL
             ORDER BY dg.name",
        )
        .bind(auth.0.sub)
        .fetch_all(&state.pool)
        .await?
    };

    let total = rows.len();
    let (start, page_size) = page_bounds(&query, total);
    let data: Vec<Value> = rows
        .into_iter()
        .skip(start)
        .take(page_size)
        .map(|(name,)| json!({ "name": name }))
        .collect();
    Ok(Json(json!({ "total": total, "data": data })))
}

fn page_bounds(query: &PageQuery, total: usize) -> (usize, usize) {
    let page_size = query.page_size.unwrap_or(100).clamp(1, 500);
    let current = query.current.unwrap_or(1).max(1);
    let start = (current - 1).saturating_mul(page_size).min(total);
    (start, page_size)
}

// ---------- 錄影 / 外掛簽章 / 設備授權開關（stub） ----------

/// 錄影上傳。個人版不儲存錄影，回成功即可。
pub async fn record(
    State(_state): State<AppState>,
    _auth: AuthUser,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({})))
}

/// 外掛簽章。個人版不發行外掛，回成功。
pub async fn plugin_sign(
    State(_state): State<AppState>,
    _auth: AuthUser,
    Json(_body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({})))
}

/// 設備授權開關（switch grant）。個人版直接允許。
pub async fn switch_grant(
    State(_state): State<AppState>,
    _auth: AuthUser,
    Json(_body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "granted": true })))
}

// ---------- 設備註冊（CLI / 部署 token） ----------

/// 解析 `Authorization: Bearer <token>`：先試使用者 JWT，再試 API token。
/// 回傳 `Session`。API token 以建立者（created_by）身分 + token 權限執行。
async fn resolve_bearer_identity(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<super::Session, ApiError> {
    let header = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    let token = header.strip_prefix("Bearer ").unwrap_or("").trim();
    if token.is_empty() {
        return Err(ApiError::unauthorized("Invalid token"));
    }
    // 先試使用者 JWT
    if let Ok(claims) = crate::auth::verify_token(&state.cfg.jwt_secret, token) {
        let ver: Option<(i32, i8)> =
            sqlx::query_as("SELECT token_version, status FROM users WHERE id = ?")
                .bind(claims.sub)
                .fetch_optional(&state.pool)
                .await
                .map_err(|_| ApiError::unauthorized("Invalid token"))?;
        match ver {
            Some((db_ver, status)) if db_ver == claims.ver && status != 0 => {
                return Ok(super::Session {
                    sub: claims.sub,
                    is_admin: claims.is_admin,
                    token_perms: None,
                });
            }
            _ => return Err(ApiError::unauthorized("Invalid token")),
        }
    }
    // 再試 API token（resolve_api_token 已檢查 hash、過期、建立者是否停用）
    if let Some(s) = super::admin_apitokens::resolve_api_token(&state.pool, token).await {
        let _ = sqlx::query("UPDATE api_tokens SET last_used_at = NOW() WHERE id = ?")
            .bind(s.token_id)
            .execute(&state.pool)
            .await;
        return Ok(super::Session {
            sub: s.user_id,
            is_admin: s.is_admin,
            token_perms: Some(s.permissions),
        });
    }
    Err(ApiError::unauthorized("Invalid token"))
}

/// 依 `--assign` 參數定位設備：先以 `body["id"]`（RustDesk ID，與
/// `register_device`/`heartbeat` 的 guid 慣例一致）查，找不到再試 `body["uuid"]`。
/// 都不存在則建立（guid = id，避免與登入註冊的設備重複）。
async fn find_or_create_cli_device(
    state: &AppState,
    body: &Value,
    owner_user_id: i64,
) -> Result<String, ApiError> {
    let id = body["id"].as_str().unwrap_or("").trim().to_string();
    let uuid = body["uuid"].as_str().unwrap_or("").trim().to_string();
    let guid = if !id.is_empty() { id } else { uuid };
    if guid.is_empty() {
        return Err(ApiError::bad_request("id 或 uuid 不能為空"));
    }
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM devices WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        let name = body["device_name"].as_str().unwrap_or(&guid).to_string();
        let _ = sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id, platform, last_online, status)
             VALUES (?, ?, ?, 'cli', NOW(), 1)",
        )
        .bind(&guid)
        .bind(&name)
        .bind(owner_user_id)
        .execute(&state.pool)
        .await;
    }
    Ok(guid)
}

/// CLI 設備指派（官方 `rustdesk.exe --assign`）。body 依用戶端 core_main.rs：
/// `id`/`uuid` + 選填 `user_name`/`strategy_name`/`address_book_name`(+tag/alias/password/note)/
/// `device_group_name`/`note`/`device_username`/`device_name`。
/// 認證：`Authorization: Bearer <API token>`（或使用者 JWT）。
pub async fn devices_cli(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let session = resolve_bearer_identity(&state, &headers).await?;
    session
        .require_perm(&state.pool, "devices:update_group")
        .await?;
    let guid = find_or_create_cli_device(&state, &body, session.sub).await?;
    session.require_device_in_scope(&state.pool, &guid).await?;

    // 指派使用者
    if let Some(name) = body["user_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let uid: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE name = ?")
            .bind(name)
            .fetch_optional(&state.pool)
            .await?;
        match uid {
            Some((uid,)) => {
                sqlx::query("UPDATE devices SET owner_user_id = ? WHERE guid = ?")
                    .bind(uid)
                    .bind(&guid)
                    .execute(&state.pool)
                    .await?;
            }
            None => return Err(ApiError::bad_request(format!("使用者 {name} 不存在"))),
        }
    }

    // 指派策略
    if let Some(name) = body["strategy_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let sid: Option<(i64,)> = sqlx::query_as("SELECT id FROM strategies WHERE name = ?")
            .bind(name)
            .fetch_optional(&state.pool)
            .await?;
        match sid {
            Some((sid,)) => {
                sqlx::query(
                    "INSERT INTO device_strategies (device_guid, strategy_id) VALUES (?, ?)
                     ON DUPLICATE KEY UPDATE strategy_id = VALUES(strategy_id)",
                )
                .bind(&guid)
                .bind(sid)
                .execute(&state.pool)
                .await?;
            }
            None => return Err(ApiError::bad_request(format!("策略 {name} 不存在"))),
        }
    }

    // 指派設備群組
    if let Some(name) = body["device_group_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let gid: Option<(i64,)> = sqlx::query_as("SELECT id FROM device_groups WHERE name = ?")
            .bind(name)
            .fetch_optional(&state.pool)
            .await?;
        match gid {
            Some((gid,)) => {
                sqlx::query("UPDATE devices SET device_group_id = ? WHERE guid = ?")
                    .bind(gid)
                    .bind(&guid)
                    .execute(&state.pool)
                    .await?;
            }
            None => return Err(ApiError::bad_request(format!("設備群組 {name} 不存在"))),
        }
    }

    // 更新設備欄位
    let mut sets: Vec<&str> = Vec::new();
    let mut binds: Vec<Value> = Vec::new();
    if let Some(note) = body["note"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sets.push("note = ?");
        binds.push(json!(note));
    }
    if let Some(du) = body["device_username"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sets.push("device_username = ?");
        binds.push(json!(du));
    }
    if let Some(dn) = body["device_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sets.push("name = ?");
        binds.push(json!(dn));
    }
    if !sets.is_empty() {
        let sql = format!("UPDATE devices SET {} WHERE guid = ?", sets.join(", "));
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for b in &binds {
            q = q.bind(b.as_str().unwrap_or(""));
        }
        q.bind(&guid).execute(&state.pool).await?;
    }

    // 指派通訊錄（address_book_name 存在時，把設備加入該共享通訊錄）
    if let Some(ab_name) = body["address_book_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let ab = find_or_create_ab(&state, session.sub).await?;
        let ab_id = ab.id;
        sqlx::query("UPDATE address_books SET name = ?, is_shared = TRUE WHERE id = ?")
            .bind(ab_name)
            .bind(ab_id)
            .execute(&state.pool)
            .await?;

        let existing: Option<(String,)> = sqlx::query_as(
            "SELECT data FROM peers WHERE ab_id = ? ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(ab_id)
        .fetch_optional(&state.pool)
        .await?;
        let mut data: Value = existing
            .as_ref()
            .and_then(|(data,)| serde_json::from_str(data).ok())
            .unwrap_or_else(|| json!({ "peers": [], "tags": [] }));
        if !data["peers"].is_array() {
            data["peers"] = json!([]);
        }
        if !data["tags"].is_array() {
            data["tags"] = json!([]);
        }
        let tag = body["address_book_tag"].as_str().unwrap_or("");
        if !tag.is_empty()
            && !data["tags"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|t| t.as_str() == Some(tag)))
        {
            data["tags"]
                .as_array_mut()
                .expect("normalized tags")
                .push(json!(tag));
        }
        let peers = data["peers"].as_array_mut().expect("normalized peers");
        let peer_id = body["id"].as_str().unwrap_or(&guid).to_string();
        if let Some(peer) = peers.iter_mut().find(|peer| peer["id"] == peer_id) {
            if let Some(alias) = body["address_book_alias"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                peer["alias"] = json!(alias);
            }
            if let Some(pw) = body["address_book_password"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                peer["password"] = json!(pw);
            }
            if let Some(note) = body["address_book_note"].as_str().filter(|s| !s.is_empty()) {
                peer["note"] = json!(note);
            }
            if !tag.is_empty() {
                peer["tags"] = json!([tag]);
            }
        } else {
            let mut peer = json!({
                "id": peer_id,
                "alias": body["address_book_alias"].as_str().unwrap_or(""),
                "username": "",
                "hostname": "",
                "platform": "cli",
                "tags": if tag.is_empty() { Vec::<String>::new() } else { vec![tag.to_string()] },
            });
            if let Some(pw) = body["address_book_password"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                peer["password"] = json!(pw);
            }
            if let Some(note) = body["address_book_note"].as_str().filter(|s| !s.is_empty()) {
                peer["note"] = json!(note);
            }
            peers.push(peer);
        }
        sqlx::query(
            "INSERT INTO peers (ab_id, data) VALUES (?, ?)
             ON DUPLICATE KEY UPDATE data = VALUES(data)",
        )
        .bind(ab_id)
        .bind(data.to_string())
        .execute(&state.pool)
        .await?;
    }

    Ok(Json(json!({})))
}

/// 部署 token 設備註冊（官方 `rustdesk.exe --deploy`）。body 含 `id`/`uuid`/`pk`。
/// 回覆碼：`{"result":"OK"|"NOT_ENABLED"|"INVALID_INPUT"|"ID_TAKEN"}`。
/// 認證：`Authorization: Bearer <API token>`（或使用者 JWT）。
pub async fn devices_deploy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let session = resolve_bearer_identity(&state, &headers).await?;

    // 「Require deployment for new devices」開關：關閉時回 NOT_ENABLED
    let require_deploy = super::admin_settings::get_setting(&state.pool, "require_deploy")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if !require_deploy {
        return Ok(Json(json!({ "result": "NOT_ENABLED" })));
    }

    let id = body["id"].as_str().unwrap_or("").trim().to_string();
    let uuid = body["uuid"].as_str().unwrap_or("").trim().to_string();
    let pk = body["pk"].as_str().unwrap_or("").trim().to_string();
    // guid 慣例與 register_device 一致：優先 id（RustDesk ID），缺省用 uuid。
    let guid = if !id.is_empty() {
        id.clone()
    } else {
        uuid.clone()
    };
    if guid.is_empty() || pk.is_empty() {
        return Ok(Json(json!({ "result": "INVALID_INPUT" })));
    }

    // 該 id 是否已被其他設備使用（guid 衝突且非同一台）
    let existing: Option<(i64,)> = sqlx::query_as("SELECT id FROM devices WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?;
    if existing.is_some() {
        return Ok(Json(json!({ "result": "ID_TAKEN" })));
    }

    let preset = load_deployment_preset(&state).await;
    let name = if preset.alias.is_empty() {
        guid.clone()
    } else {
        preset.alias.clone()
    };
    let note = (!preset.note.is_empty()).then_some(preset.note.as_str());
    let _ = sqlx::query(
        "INSERT INTO devices (guid, name, owner_user_id, platform, last_online, note, status)
         VALUES (?, ?, ?, 'deploy', NOW(), ?, 1)",
    )
    .bind(&guid)
    .bind(&name)
    .bind(session.sub)
    .bind(note)
    .execute(&state.pool)
    .await?;
    let _ = apply_deployment_preset(&state, session.sub, &guid, &preset).await;

    Ok(Json(json!({ "result": "OK" })))
}

// ---------- 審計上傳 ----------

pub async fn audit_conn(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "conn", &body).await?;
    Ok(StatusCode::OK)
}

pub async fn audit_file(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "file", &body).await?;
    Ok(StatusCode::OK)
}

pub async fn audit_alarm(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "alarm", &body).await?;
    Ok(StatusCode::OK)
}

pub async fn audit_console(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "console", &body).await?;
    Ok(StatusCode::OK)
}

/// 讀取 hbbs 公開金鑰：環境變數 `HBBS_PUBLIC_KEY` 優先，其次 settings 表 `hbbs_public_key`
/// （後台「設定」頁可寫入）。供 config.json 與配置字串使用。
pub(crate) async fn hbbs_public_key(state: &AppState) -> String {
    let env = state.cfg.hbbs_public_key.trim().to_string();
    if !env.is_empty() {
        return env;
    }
    super::admin_settings::get_setting(&state.pool, "hbbs_public_key")
        .await
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 共用：產生用戶端設定（config.json 內容）與挑選出的中繼 host。
///
/// 支援地理位置自動選擇（OSS 相容）：
/// - `device` 非空：依設備群組綁定的區域、或設備公網 IP 的 GeoIP 國碼挑中繼。
/// - `ip` 非空：直接以該 IP 做 GeoIP 選擇（不查設備）。
/// - 都不帶：沿用既有行為（第一台中繼或 RELAY_HOST 環境變數），供管理員下載通用設定。
///
/// 回傳 (config.json Value, relay_host)。config.json 使用官方用戶端讀取的鍵：
/// `custom-rendezvous-server`、`relay-server`、`api-server`、`key`、`no-pin`、`custom-app-name`
/// （來源：hbb_common/src/config.rs `OPTION_API_SERVER` 等）。
pub(crate) async fn build_client_config(
    state: &AppState,
    device: &str,
    ip: &str,
) -> Result<(Value, String), ApiError> {
    // 挑選中繼：依設備 → 依 IP → fallback 第一台 / RELAY_HOST
    let picked = if !device.trim().is_empty() {
        super::admin_relay::pick_relay_for_device(state, device.trim()).await
    } else if !ip.trim().is_empty() {
        super::admin_relay::pick_relay_for_ip(state, ip.trim()).await
    } else {
        super::admin_relay::load_relay_servers(&state.pool)
            .await
            .first()
            .cloned()
    };
    let relay_host = picked
        .as_ref()
        .map(super::admin_relay::relay_host_str)
        .unwrap_or_else(|| state.cfg.relay_host.clone());
    if relay_host.is_empty() {
        return Err(ApiError::bad_request(
            "尚未設定中繼伺服器，無法產生用戶端設定",
        ));
    }
    // ID（hbbs）、Relay（hbbr）、API 可以是不同的主機。舊版部署若未指定
    // ID_SERVER，維持使用 relay host，確保單一主機安裝不受影響。
    let id_server = if state.cfg.id_server.trim().is_empty() {
        relay_host.clone()
    } else {
        state.cfg.id_server.trim().to_string()
    };
    let api_server = if state.cfg.api_server.trim().is_empty() {
        default_api_server(&id_server)
    } else {
        state.cfg.api_server.trim().to_string()
    };
    // 自訂品牌名稱：非空時寫入 config，讓用戶端顯示自訂名稱。
    let branding_name = super::admin_branding::app_name(&state.pool).await;
    let key = hbbs_public_key(state).await;
    // RustDesk 用戶端設定格式（對應官方 custom client generator 的 config）
    let mut config = json!({
        "custom-rendezvous-server": id_server,
        "relay-server": relay_host,
        "api-server": api_server,
        "key": key,
        "no-pin": false,
    });
    if !branding_name.trim().is_empty() && branding_name != "RustDesk Server" {
        config["custom-app-name"] = json!(branding_name);
    }
    Ok((config, relay_host))
}

/// 由 ID server 推導預設 API URL。ID server 可帶 RustDesk 的非預設 TCP port；
/// API 仍使用其預設 21114，不能直接在既有 `host:port` 後再串接一個 port。
pub(crate) fn default_api_server(id_server: &str) -> String {
    let value = id_server.trim();
    let host = if value.starts_with('[') {
        // IPv6 `[2001:db8::1]:21116` → `[2001:db8::1]`
        value.find(']').map(|end| &value[..=end]).unwrap_or(value)
    } else if value.matches(':').count() == 1 {
        let (host, port) = value.rsplit_once(':').unwrap_or((value, ""));
        if port.parse::<u16>().is_ok() {
            host
        } else {
            value
        }
    } else {
        value
    };
    format!("http://{host}:21114")
}

#[cfg(test)]
mod client_config_tests {
    use super::default_api_server;

    #[test]
    fn default_api_server_replaces_an_id_server_port() {
        assert_eq!(
            default_api_server("hbbs.example.com:21116"),
            "http://hbbs.example.com:21114"
        );
        assert_eq!(
            default_api_server("[2001:db8::1]:21116"),
            "http://[2001:db8::1]:21114"
        );
    }
}

/// 產生用戶端設定（config.json 內容）。
/// 提供給後台「自訂用戶端」一鍵下載，替代手動填寫 ID 伺服器 / Relay / Key。
/// 管理員需要 settings:view 權限。
pub async fn client_config(
    State(state): State<AppState>,
    user: super::ConsoleUser,
    Query(query): Query<ClientConfigQuery>,
) -> Result<axum::response::Response, ApiError> {
    let _ = super::require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    let (config, _relay_host) = build_client_config(&state, &query.device, &query.ip).await?;
    let body = config.to_string();
    use axum::response::IntoResponse;
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/json".to_string(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"config.json\"".to_string(),
            ),
        ],
        body,
    )
        .into_response())
}

// ---------- 內部輔助 ----------

/// 載入使用者通訊錄，回傳 (data JSON 字串, updated_at epoch secs)。
async fn load_ab(state: &AppState, user_id: i64) -> Result<(String, i64), ApiError> {
    let ab = find_or_create_ab(state, user_id).await?;

    let row = sqlx::query_as::<_, (String, chrono::NaiveDateTime)>(
        "SELECT data, updated_at FROM peers WHERE ab_id = ? ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(ab.id)
    .fetch_optional(&state.pool)
    .await?;

    let now = chrono::Utc::now().timestamp();
    Ok(match row {
        Some((data, updated_at)) => (data, updated_at.and_utc().timestamp()),
        None => (empty_ab(), now),
    })
}

/// 建立空通訊錄 JSON。
fn empty_ab() -> String {
    json!({ "peers": [], "tags": [] }).to_string()
}

/// 找使用者的個人通訊錄，沒有就建立。
async fn find_or_create_ab(
    state: &AppState,
    user_id: i64,
) -> Result<crate::models::AddressBook, ApiError> {
    if let Some(ab) = sqlx::query_as::<_, crate::models::AddressBook>(
        "SELECT * FROM address_books WHERE owner_user_id = ? ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await?
    {
        return Ok(ab);
    }

    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO address_books (guid, name, owner_user_id) VALUES (?, 'personal', ?)")
        .bind(&guid)
        .bind(user_id)
        .execute(&state.pool)
        .await?;

    sqlx::query_as::<_, crate::models::AddressBook>(
        "SELECT * FROM address_books WHERE owner_user_id = ? ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::from)
}

/// 登入時登記設備（upsert）。
async fn register_device(state: &AppState, user: &User, body: &LoginRequest) {
    let guid = if body.id.is_empty() {
        body.uuid.clone()
    } else {
        body.id.clone()
    };
    if guid.is_empty() {
        return;
    }
    // 停用設備：不更新 last_online、不重新指派擁有者，維持停用狀態。
    if device_is_disabled(&state.pool, &guid).await {
        return;
    }
    let device_info = body.deviceInfo.clone().unwrap_or(json!({}));
    let os = device_info["os"].as_str().unwrap_or("").to_string();
    let platform = device_info["type"].as_str().unwrap_or("client").to_string();
    let name = device_info["name"].as_str().unwrap_or(&guid).to_string();

    let _ = sqlx::query(
        "INSERT INTO devices (guid, name, owner_user_id, os, platform, last_online, status)
         VALUES (?, ?, ?, ?, ?, NOW(), 1)
         ON DUPLICATE KEY UPDATE name = VALUES(name), owner_user_id = VALUES(owner_user_id),
            os = VALUES(os), platform = VALUES(platform), last_online = NOW()",
    )
    .bind(&guid)
    .bind(&name)
    .bind(user.id)
    .bind(&os)
    .bind(&platform)
    .execute(&state.pool)
    .await;
}

#[derive(Default)]
struct DeploymentPreset {
    address_book_name: String,
    tag: String,
    alias: String,
    password: String,
    note: String,
}

async fn load_deployment_preset(state: &AppState) -> DeploymentPreset {
    DeploymentPreset {
        address_book_name: super::admin_settings::get_setting(
            &state.pool,
            "preset_address_book_name",
        )
        .await
        .unwrap_or_default(),
        tag: super::admin_settings::get_setting(&state.pool, "preset_tag")
            .await
            .unwrap_or_default(),
        alias: super::admin_settings::get_setting(&state.pool, "preset_alias")
            .await
            .unwrap_or_default(),
        password: super::admin_settings::get_setting(&state.pool, "preset_password")
            .await
            .unwrap_or_default(),
        note: super::admin_settings::get_setting(&state.pool, "preset_note")
            .await
            .unwrap_or_default(),
    }
}

async fn apply_deployment_preset(
    state: &AppState,
    user_id: i64,
    guid: &str,
    preset: &DeploymentPreset,
) -> Result<(), ApiError> {
    if preset.address_book_name.is_empty() {
        return Ok(());
    }
    let ab = find_or_create_ab(state, user_id).await?;
    let ab_id = ab.id;
    sqlx::query("UPDATE address_books SET name = ? WHERE id = ?")
        .bind(&preset.address_book_name)
        .bind(ab_id)
        .execute(&state.pool)
        .await?;

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT data FROM peers WHERE ab_id = ? ORDER BY updated_at DESC LIMIT 1")
            .bind(ab_id)
            .fetch_optional(&state.pool)
            .await?;
    let mut data: Value = existing
        .as_ref()
        .and_then(|(data,)| serde_json::from_str(data).ok())
        .unwrap_or_else(|| json!({ "peers": [], "tags": [] }));
    if !data["peers"].is_array() {
        data["peers"] = json!([]);
    }
    if !data["tags"].is_array() {
        data["tags"] = json!([]);
    }
    if !preset.tag.is_empty()
        && !data["tags"]
            .as_array()
            .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(&preset.tag)))
    {
        data["tags"]
            .as_array_mut()
            .expect("normalized tags")
            .push(json!(preset.tag));
    }
    let peers = data["peers"].as_array_mut().expect("normalized peers");
    if let Some(peer) = peers.iter_mut().find(|peer| peer["id"] == guid) {
        if !preset.alias.is_empty() {
            peer["alias"] = json!(preset.alias);
        }
        if !preset.password.is_empty() {
            peer["password"] = json!(preset.password);
        }
        if !preset.note.is_empty() {
            peer["note"] = json!(preset.note);
        }
        if !preset.tag.is_empty() {
            peer["tags"] = json!([preset.tag]);
        }
    } else {
        peers.push(json!({
            "id": guid,
            "alias": preset.alias,
            "username": "",
            "hostname": "",
            "platform": "deploy",
            "tags": if preset.tag.is_empty() { Vec::<String>::new() } else { vec![preset.tag.clone()] },
            "password": preset.password,
            "note": preset.note,
        }));
    }
    sqlx::query(
        "INSERT INTO peers (ab_id, data) VALUES (?, ?)
         ON DUPLICATE KEY UPDATE data = VALUES(data)",
    )
    .bind(ab_id)
    .bind(data.to_string())
    .execute(&state.pool)
    .await?;
    Ok(())
}

/// 寫入審計日誌。
async fn insert_audit(state: &AppState, kind: &str, body: &Value) -> Result<(), ApiError> {
    // RustDesk 在被控端背景服務上傳審計事件，這類請求不帶帳號 JWT。
    // 以事件內的本機 RustDesk ID 對應已登記設備與擁有者。
    let device = if let Some(guid) = body.get("id").and_then(Value::as_str) {
        sqlx::query_as::<_, (i64, Option<i64>)>(
            "SELECT id, owner_user_id FROM devices WHERE guid = ?",
        )
        .bind(guid)
        .fetch_optional(&state.pool)
        .await?
    } else {
        None
    };
    let (device_id, user_id) = device
        .map(|(device_id, user_id)| (Some(device_id), user_id))
        .unwrap_or((None, None));

    let action = body
        .get("action")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| match kind {
            "file" => match body.get("type").and_then(Value::as_i64) {
                Some(0) => "remote_send".to_owned(),
                Some(1) => "remote_receive".to_owned(),
                _ => "client_upload".to_owned(),
            },
            "alarm" => body
                .get("typ")
                .and_then(Value::as_i64)
                .map(|typ| format!("alarm_{typ}"))
                .unwrap_or_else(|| "client_upload".to_owned()),
            _ => "client_upload".to_owned(),
        });
    let action: String = action.chars().take(64).collect();
    // 安全：detail/note 為未認證上傳的可控內容，限制長度避免攻擊者
    // 以超大事件灌爆資料庫（disk DoS）。非ce 去重僅在提供 nonce 時生效。
    const DETAIL_MAX: usize = 4000;
    let detail: String = body.to_string().chars().take(DETAIL_MAX).collect();
    let note = body
        .get("note")
        .and_then(Value::as_str)
        .map(|s| s.chars().take(500).collect::<String>());
    let nonce = body
        .get("nonce")
        .and_then(Value::as_str)
        .filter(|nonce| !nonce.is_empty());
    sqlx::query(
        "INSERT INTO audit_logs (user_id, device_id, kind, action, detail, nonce, note)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE nonce = VALUES(nonce), note = VALUES(note)",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(kind)
    .bind(&action)
    .bind(&detail)
    .bind(nonce)
    .bind(note)
    .execute(&state.pool)
    .await?;
    // alarm 事件觸發告警通知（fire-and-forget，不阻擋審計上傳）
    if kind == "alarm" {
        let severity = body.get("typ").and_then(Value::as_i64);
        super::admin_alarm_rules::fire(
            state.pool.clone(),
            device_id,
            action.clone(),
            severity,
            detail.clone(),
        );
    }
    Ok(())
}

/// 檢查 IP 是否在白名單內。白名單為逗號分隔的 IP 或 CIDR。
fn ip_allowed(ip: &str, whitelist: &str) -> bool {
    let Ok(parsed) = ip.parse::<std::net::IpAddr>() else {
        return false;
    };
    whitelist.split(',').any(|entry| {
        let entry = entry.trim();
        if entry.is_empty() {
            return false;
        }
        // 支援 CIDR（如 192.168.1.0/24）
        if entry.contains('/') {
            if let Ok(net) = entry.parse::<ipnet::IpNet>() {
                return net.contains(&parsed);
            }
            return false;
        }
        // 純 IP
        entry
            .parse::<std::net::IpAddr>()
            .map(|e| e == parsed)
            .unwrap_or(false)
    })
}

/// 驗證 2FA 備用碼。成功則標記該碼為已用（單次有效）。
/// pub(crate)：Web 後台登入（admin_login）也使用此驗證。
pub(crate) async fn verify_backup_code(state: &AppState, user_id: i64, code: &str) -> bool {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, code_hash FROM tfa_backup_codes WHERE user_id = ? AND used = FALSE",
    )
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    for (id, hash) in rows {
        if crate::tfa::verify_code(code, &hash) {
            let _ = sqlx::query("UPDATE tfa_backup_codes SET used = TRUE WHERE id = ?")
                .bind(id)
                .execute(&state.pool)
                .await;
            return true;
        }
    }
    false
}

// ---------- OIDC 登入流程（瀏覽器 SSO） ----------

/// OIDC state（防 CSRF）的簡易記憶體表。
/// 個人版單程序，state 存記憶體即可（重啟會清空，可接受）。
fn oauth_states() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    static STATES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> =
        std::sync::OnceLock::new();
    STATES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 產生隨機 state（base64url）。
fn random_state() -> String {
    let mut bytes = [0u8; 24];
    use rand::Rng;
    rand::rng().fill_bytes(&mut bytes);
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// 重導向到 IdP 的 authorize 端點。
/// ?redirect=<url> 為登入成功後要回到的前端位址（可選，存 state 對照）。
pub async fn oauth_redirect(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<OAuthRedirectQuery>,
) -> Result<axum::response::Redirect, ApiError> {
    let oidc = crate::routes::admin_oidc::OidcFull::load(&state.pool).await;
    if !oidc.is_configured() {
        return Err(ApiError::bad_request("OIDC 尚未設定"));
    }
    // 向 issuer 的 discovery 端點取 authorization_endpoint
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| ApiError::internal(format!("HTTP client 失敗: {e}")))?;
    let disc_url = format!(
        "{}/.well-known/openid-configuration",
        oidc.issuer.trim().trim_end_matches('/')
    );
    let disc: Value = client
        .get(&disc_url)
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("無法取得 OIDC discovery: {e}")))?
        .json()
        .await
        .map_err(|e| ApiError::bad_request(format!("解析 discovery 失敗: {e}")))?;
    let auth_ep = disc
        .get("authorization_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("discovery 缺 authorization_endpoint"))?;

    oauth_states()
        .lock()
        .unwrap()
        .retain(|_, created| chrono::Utc::now().timestamp() - *created <= 600);
    let state_val = random_state();
    oauth_states()
        .lock()
        .unwrap()
        .insert(state_val.clone(), chrono::Utc::now().timestamp());
    // redirect_uri 期望為同主機的 /api/oauth/callback；由前端反向代理/host 決定，
    // 個人版以環境變數 OIDC_REDIRECT_URI 覆寫，缺省用相對路徑（多數 IdP 需絕對位址）。
    let redirect_uri =
        std::env::var("OIDC_REDIRECT_URI").unwrap_or_else(|_| "/api/oauth/callback".into());
    let auth_url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}",
        auth_ep,
        url_encode(&oidc.client_id),
        url_encode(&redirect_uri),
        url_encode(&oidc.scopes),
        state_val,
    );
    let _ = query.redirect; // 個人版：登入後回到前端由前端自行處理，此處略
    Ok(axum::response::Redirect::temporary(&auth_url))
}

/// OAuth 回呼：用 code 換 token、取 userinfo、找/建使用者、簽 JWT，
/// 再將登入資訊交給管理後台完成本機 session 儲存。
pub async fn oauth_callback(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<OAuthCallbackQuery>,
) -> Result<Html<String>, ApiError> {
    let oidc = crate::routes::admin_oidc::OidcFull::load(&state.pool).await;
    if !oidc.is_configured() {
        return Err(ApiError::bad_request("OIDC 尚未設定"));
    }
    let code = query.code.as_deref().unwrap_or("");
    let state_val = query.state.as_deref().unwrap_or("");
    if code.is_empty() || state_val.is_empty() {
        return Err(ApiError::bad_request("缺少 code 或 state"));
    }
    // 驗證 state
    {
        let mut states = oauth_states().lock().unwrap();
        if !states.contains_key(state_val) {
            return Err(ApiError::bad_request("state 不符（可能為 CSRF）"));
        }
        states.remove(state_val);
    }

    // 用 code 換 token
    let token_url = format!("{}/token", oidc.issuer.trim().trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| ApiError::internal(format!("HTTP client 失敗: {e}")))?;
    let redirect_uri =
        std::env::var("OIDC_REDIRECT_URI").unwrap_or_else(|_| "/api/oauth/callback".into());
    let token_resp = client
        .post(&token_url)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &oidc.client_id),
            ("client_secret", &oidc.client_secret),
            ("redirect_uri", &redirect_uri),
        ])
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("換 token 失敗: {e}")))?;
    let token_json: Value = token_resp
        .json()
        .await
        .map_err(|e| ApiError::bad_request(format!("解析 token 回應失敗: {e}")))?;
    let access_token = token_json
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("IdP 未回傳 access_token"))?;

    // 取 userinfo
    let userinfo_url = format!("{}/userinfo", oidc.issuer.trim().trim_end_matches('/'));
    let userinfo: Value = client
        .get(&userinfo_url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("取 userinfo 失敗: {e}")))?
        .json()
        .await
        .map_err(|e| ApiError::bad_request(format!("解析 userinfo 失敗: {e}")))?;
    let email = userinfo.get("email").and_then(Value::as_str).unwrap_or("");
    let name = userinfo
        .get("preferred_username")
        .or_else(|| userinfo.get("name"))
        .and_then(Value::as_str)
        .unwrap_or(email);
    if email.is_empty() {
        return Err(ApiError::bad_request("IdP 未回傳 email"));
    }

    // 依 email 找/建使用者
    let user: User = match sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(&state.pool)
        .await?
    {
        Some(u) => u,
        None => {
            let guid = uuid::Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status, email_verified)
                 VALUES (?, ?, '', ?, ?, FALSE, 1, TRUE)",
            )
            .bind(&guid)
            .bind(name)
            .bind(email)
            .bind(name)
            .execute(&state.pool)
            .await?;
            sqlx::query_as("SELECT * FROM users WHERE email = ?")
                .bind(email)
                .fetch_one(&state.pool)
                .await?
        }
    };
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }
    let token = crate::auth::sign_token(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        7 * 24 * 3600,
    )?;
    let permissions = crate::routes::load_perms(&state.pool, user.id, user.is_admin).await;
    let payload = json!({
        "access_token": token,
        "user": {
            "name": user.name,
            "display_name": user.display_name,
            "is_admin": user.is_admin,
            "permissions": permissions,
            "timezone": user.timezone,
        }
    })
    .to_string()
    .replace('<', "\\u003c");
    Ok(Html(format!(
        "<!doctype html><html lang=\"zh-Hant\"><head><meta charset=\"utf-8\"><title>SSO 登入完成</title></head><body><p>SSO 登入完成，正在返回管理主控台…</p><script>sessionStorage.setItem('rustdesk_sso_result', JSON.stringify({payload}));location.replace('/login?sso=1');</script></body></html>"
    )))
}

#[derive(serde::Deserialize)]
pub struct OAuthRedirectQuery {
    #[serde(default)]
    pub redirect: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct OAuthCallbackQuery {
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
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

/// 登入策略：檢查該帳號是否因短時間內失敗過多而被暫時鎖定。
/// 每 5 分鐘內失敗超過 login_max_attempts 次（預設 10）則鎖定。
/// pub(crate)：Web 後台登入（admin_login）也使用此鎖定。
pub(crate) async fn check_login_locked(state: &AppState, username: &str) -> bool {
    let max = super::admin_settings::get_setting(&state.pool, "login_max_attempts")
        .await
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(10);
    let failed: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'conn' AND action = 'login_failed'
           AND detail = ? AND created_at > NOW() - INTERVAL 5 MINUTE",
    )
    .bind(format!("username={}", username))
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));
    failed.0 >= max
}

/// 暴力破解偵測：記錄失敗登入，若同一帳號在 1 分鐘內失敗超過 5 次則寫入 alarm 日誌。
/// 個人版不封鎖 IP，僅記錄警示供管理後台檢視。
/// pub(crate)：Web 後台登入（admin_login）也使用此偵測。
pub(crate) async fn detect_brute_force(state: &AppState, username: &str) {
    let detail = format!("Failed login attempts exceeded for user '{}'", username);
    // 統計該帳號最近 1 分鐘內 kind='alarm' 且 action='brute_force' 的次數
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'alarm' AND action = 'brute_force'
           AND detail = ? AND created_at > NOW() - INTERVAL 1 MINUTE",
    )
    .bind(&detail)
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));

    // 每次失敗登入先寫一筆 kind='conn' 的失敗記錄，作為偵測依據
    let _ = sqlx::query(
        "INSERT INTO audit_logs (kind, action, detail) VALUES ('conn', 'login_failed', ?)",
    )
    .bind(format!("username={}", username))
    .execute(&state.pool)
    .await;

    // 最近 1 分鐘失敗登入次數
    let failed: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'conn' AND action = 'login_failed'
           AND detail = ? AND created_at > NOW() - INTERVAL 1 MINUTE",
    )
    .bind(format!("username={}", username))
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));

    // 超過閾值且尚未警示（count==0）才寫 alarm，避免重複刷日誌
    if failed.0 >= 5 && count.0 == 0 {
        let _ = sqlx::query(
            "INSERT INTO audit_logs (kind, action, detail) VALUES ('alarm', 'brute_force', ?)",
        )
        .bind(&detail)
        .execute(&state.pool)
        .await;
    }

    // 警報擴充：
    // 1) 連續 30 次以上嘗試登入（同帳號，不限時間窗，累計最近 24 小時）
    // 2) 1 小時內多次嘗試登入（≥ 10 次）
    let detail_30 = format!("連續 30 次以上嘗試登入: {}", username);
    let count_30: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'alarm' AND action = 'brute_force_30'
           AND detail = ? AND created_at > NOW() - INTERVAL 1 DAY",
    )
    .bind(&detail_30)
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));
    if failed_24h(state, username).await >= 30 && count_30.0 == 0 {
        let _ = sqlx::query(
            "INSERT INTO audit_logs (kind, action, detail) VALUES ('alarm', 'brute_force_30', ?)",
        )
        .bind(&detail_30)
        .execute(&state.pool)
        .await;
    }

    let detail_1h = format!("1 小時內多次嘗試登入: {}", username);
    let count_1h: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'alarm' AND action = 'brute_force_1h'
           AND detail = ? AND created_at > NOW() - INTERVAL 1 DAY",
    )
    .bind(&detail_1h)
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));
    if failed_1h(state, username).await >= 10 && count_1h.0 == 0 {
        let _ = sqlx::query(
            "INSERT INTO audit_logs (kind, action, detail) VALUES ('alarm', 'brute_force_1h', ?)",
        )
        .bind(&detail_1h)
        .execute(&state.pool)
        .await;
    }
}

/// 統計該帳號最近 24 小時失敗登入次數。
async fn failed_24h(state: &AppState, username: &str) -> i64 {
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'conn' AND action = 'login_failed'
           AND detail = ? AND created_at > NOW() - INTERVAL 24 HOUR",
    )
    .bind(format!("username={}", username))
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));
    count.0
}

/// 統計該帳號最近 1 小時失敗登入次數。
async fn failed_1h(state: &AppState, username: &str) -> i64 {
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'conn' AND action = 'login_failed'
           AND detail = ? AND created_at > NOW() - INTERVAL 1 HOUR",
    )
    .bind(format!("username={}", username))
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));
    count.0
}
// ---------- SAML 2.0 登入流程（瀏覽器 SSO，SP-initiated） ----------

/// SAML state（RelayState，防 CSRF）的簡易記憶體表。
fn saml_states() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    static S: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> =
        std::sync::OnceLock::new();
    S.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 產生 SAML AuthnRequest XML（base64 編碼）。
/// 最小可運作的 AuthnRequest；多數 IdP 接受此格式。
fn build_authn_request(entity_id: &str, acs_url: &str) -> String {
    let id = format!("id-{}", random_state());
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<samlp:AuthnRequest xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol"
  ID="{id}" Version="2.0" IssueInstant="{now}" ProtocolBinding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST"
  AssertionConsumerServiceURL="{acs_url}">
  <saml:Issuer xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion">{entity_id}</saml:Issuer>
</samlp:AuthnRequest>"#
    );
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(xml.as_bytes())
}

/// `/api/saml/redirect` — 產生 AuthnRequest，302 到 IdP SSO URL。
pub async fn saml_redirect(
    State(state): State<AppState>,
) -> Result<axum::response::Redirect, ApiError> {
    let saml = crate::routes::admin_saml::SamlFull::load(&state.pool).await;
    if !saml.is_configured() {
        return Err(ApiError::bad_request("SAML 尚未設定"));
    }
    let acs_url = if saml.acs_url.is_empty() {
        std::env::var("SAML_REDIRECT_URI").unwrap_or_else(|_| state.cfg.saml_redirect_uri.clone())
    } else {
        saml.acs_url.clone()
    };
    let request = build_authn_request(&saml.entity_id, &acs_url);
    // 清理過期 state
    saml_states()
        .lock()
        .unwrap()
        .retain(|_, created| chrono::Utc::now().timestamp() - *created <= 600);
    let relay = random_state();
    saml_states()
        .lock()
        .unwrap()
        .insert(relay.clone(), chrono::Utc::now().timestamp());
    let sso_url = saml.idp_sso_url.trim_end_matches('?');
    let url = format!(
        "{sso_url}?SAMLRequest={}&RelayState={}",
        url_encode(&request),
        url_encode(&relay),
    );
    Ok(axum::response::Redirect::temporary(&url))
}

/// `/api/saml/acs` — Assertion Consumer Service。
/// 接收 IdP POST 回的 `SAMLResponse` + `RelayState`，解析 Assertion、
/// 用 IdP 公鑰驗簽，取 NameID/email 找/建使用者、簽 JWT、回 Html+sessionStorage。
pub async fn saml_acs(
    State(state): State<AppState>,
    axum::Form(form): axum::Form<SamlAcsForm>,
) -> Result<Html<String>, ApiError> {
    let saml = crate::routes::admin_saml::SamlFull::load(&state.pool).await;
    if !saml.is_configured() {
        return Err(ApiError::bad_request("SAML 尚未設定"));
    }
    let relay = form.relay_state.clone();
    {
        let mut states = saml_states().lock().unwrap();
        if relay.is_empty() || !states.contains_key(&relay) {
            return Err(ApiError::bad_request("RelayState 不符（可能為 CSRF）"));
        }
        states.remove(&relay);
    }
    if form.saml_response.is_empty() {
        return Err(ApiError::bad_request("缺少 SAMLResponse"));
    }
    // base64 解碼 SAMLResponse
    use base64::Engine;
    let xml_bytes = base64::engine::general_purpose::STANDARD
        .decode(&form.saml_response)
        .map_err(|e| ApiError::bad_request(format!("SAMLResponse 解碼失敗: {e}")))?;
    let xml = String::from_utf8(xml_bytes)
        .map_err(|e| ApiError::bad_request(format!("SAMLResponse 非 UTF-8: {e}")))?;

    // 驗簽：用 IdP cert 驗證 Response/Assertion 的 XMLDSig 簽章。
    // 安全關鍵：未驗簽的 SAML Response 可偽造登入任一帳號。
    // 回傳被 digest 驗證的 Assertion 元素 ID，供後續解析只信任該元素。
    let verified_id = match verify_saml_signature(&xml, &saml.cert) {
        Ok(id) => id,
        Err(e) => {
            return Err(ApiError::bad_request(format!(
                "SAML 簽章驗證失敗，拒絕登入: {e}"
            )))
        }
    };

    // 解析 NameID 與 email attribute。
    // 安全關鍵：只從「被 digest 驗證的 Assertion」取值，避免 signature wrapping
    // 攻擊——攻擊者可在合法已簽章 Assertion 前後插入未簽章的偽造 Assertion，
    // 若解析整份文件會取到偽造內容而冒用他人身分。
    let (nameid, email) = parse_saml_assertion(&xml, &verified_id);
    let email = email.trim().to_string();
    let nameid = nameid.trim().to_string();
    if email.is_empty() && nameid.is_empty() {
        return Err(ApiError::bad_request(
            "SAML Assertion 未含 NameID 或 email，無法登入",
        ));
    }

    // 依 email 找/建使用者（email 為主；若無 email 用 nameid 作為 name）
    let user: User = if !email.is_empty() {
        match sqlx::query_as("SELECT * FROM users WHERE email = ?")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await?
        {
            Some(u) => u,
            None => create_saml_user(&state, &nameid, &email).await?,
        }
    } else {
        // 無 email：以 nameid 當 name 找/建（避免 email 唯一約束衝突）
        match sqlx::query_as("SELECT * FROM users WHERE name = ?")
            .bind(&nameid)
            .fetch_optional(&state.pool)
            .await?
        {
            Some(u) => u,
            None => create_saml_user(&state, &nameid, "").await?,
        }
    };
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }
    let token = crate::auth::sign_token(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        7 * 24 * 3600,
    )?;
    let permissions = crate::routes::load_perms(&state.pool, user.id, user.is_admin).await;
    let payload = json!({
        "access_token": token,
        "user": {
            "name": user.name,
            "display_name": user.display_name,
            "is_admin": user.is_admin,
            "permissions": permissions,
            "timezone": user.timezone,
        }
    })
    .to_string()
    .replace('<', "\\u003c");
    Ok(Html(format!(
        "<!doctype html><html lang=\"zh-Hant\"><head><meta charset=\"utf-8\"><title>SAML 登入完成</title></head><body><p>SAML 登入完成，正在返回管理主控台…</p><script>sessionStorage.setItem('rustdesk_sso_result', JSON.stringify({payload}));location.replace('/login?saml=1');</script></body></html>"
    )))
}

#[derive(serde::Deserialize)]
pub struct SamlAcsForm {
    #[serde(default)]
    pub saml_response: String,
    #[serde(default)]
    pub relay_state: String,
}

/// 建立 SAML 登入的使用者（無密碼，email_verified 視有無 email）。
async fn create_saml_user(state: &AppState, name: &str, email: &str) -> Result<User, ApiError> {
    let guid = uuid::Uuid::new_v4().to_string();
    let display = if name.is_empty() && !email.is_empty() {
        email.to_string()
    } else {
        name.to_string()
    };
    sqlx::query(
        "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status, email_verified)
         VALUES (?, ?, '', ?, ?, FALSE, 1, ?)",
    )
    .bind(&guid)
    .bind(if name.is_empty() { email } else { name })
    .bind(email)
    .bind(&display)
    .bind(!email.is_empty())
    .execute(&state.pool)
    .await?;
    if !email.is_empty() {
        Ok(sqlx::query_as("SELECT * FROM users WHERE email = ?")
            .bind(email)
            .fetch_one(&state.pool)
            .await?)
    } else {
        Ok(sqlx::query_as("SELECT * FROM users WHERE guid = ?")
            .bind(&guid)
            .fetch_one(&state.pool)
            .await?)
    }
}

/// 從 SAML Response XML 解析 NameID 與 email attribute（簡易事件掃描）。
/// `only_element_id`：只解析該 ID 元素內的 NameID/email（即被 digest 驗證的
/// Assertion），忽略文件其他位置的內容，防 signature wrapping 冒用。
fn parse_saml_assertion(xml: &str, only_element_id: &str) -> (String, String) {
    use quick_xml::events::Event;
    use quick_xml::Reader;
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut nameid = String::new();
    let mut email = String::new();
    let mut in_nameid = false;
    let mut in_attr_email = false;
    // 目標元素深度追蹤：進入 only_element_id 元素後才開始收集，離開即停止。
    let mut depth: usize = 0;
    let mut in_target = false;
    let mut target_depth: usize = 0;
    loop {
        match reader.read_event_into(&mut buf) {
            Err(_) => break,
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let name = e.name();
                let name_str = name.as_ref();
                if !in_target && element_has_id(&e, only_element_id) {
                    in_target = true;
                    target_depth = depth;
                }
                depth += 1;
                if !in_target {
                    continue;
                }
                if name_str.ends_with("NameID") {
                    in_nameid = true;
                } else if name_str.ends_with("Attribute") {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref().ends_with("Name") {
                            let val = attr.value.as_ref().to_string();
                            let l = val.to_lowercase();
                            if l.contains("email") || l.contains("mail") {
                                in_attr_email = true;
                            }
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name();
                let name_str = name.as_ref();
                if in_target && depth == target_depth {
                    in_target = false;
                }
                depth = depth.saturating_sub(1);
                if !in_target {
                    continue;
                }
                if name_str.ends_with("NameID") {
                    in_nameid = false;
                } else if name_str.ends_with("Attribute") {
                    in_attr_email = false;
                }
            }
            // quick-xml 0.41 起文字與實體參照會拆成不同事件：
            // - Event::Text 為未含實體的純文字（0.42 起為 &str，直接取用不需 unescape）
            // - Event::GeneralRef 為 &amp; / &#xNN; 等實體參照，需自行解析
            // 兩者都要累加，才能還原含實體的值（如 AT&amp;T → AT&T）。
            Ok(Event::Text(t)) => {
                let text = t.as_ref().to_string();
                if in_target && in_nameid {
                    nameid.push_str(&text);
                }
                if in_target && in_attr_email {
                    email.push_str(&text);
                }
            }
            Ok(Event::GeneralRef(r)) => {
                let resolved = resolve_general_ref(&r);
                if in_target && in_nameid {
                    nameid.push_str(&resolved);
                }
                if in_target && in_attr_email {
                    email.push_str(&resolved);
                }
            }
            _ => {}
        }
        buf.clear();
    }
    (nameid, email)
}

/// 檢查元素是否帶有指定的 ID 屬性（ID/Id/id 任一）。
fn element_has_id(e: &quick_xml::events::BytesStart, id: &str) -> bool {
    e.attributes().flatten().any(|attr| {
        let key = attr.key.as_ref();
        (key.ends_with("ID") || key.ends_with("Id") || key.ends_with("id"))
            && attr.value.as_ref() == id
    })
}

/// 解析 quick-xml 0.41 的實體參照事件：字元參照（&#xNN; / &#NN;）或預定義實體（amp/lt/gt/quot/apos）。
fn resolve_general_ref(r: &quick_xml::events::BytesRef) -> String {
    if r.is_char_ref() {
        r.resolve_char_ref()
            .ok()
            .flatten()
            .map(|c| c.to_string())
            .unwrap_or_default()
    } else {
        quick_xml::escape::resolve_predefined_entity(r.as_ref())
            .unwrap_or("")
            .to_string()
    }
}

/// 用 IdP 公鑰（PEM）驗證 SAML Response 的 XMLDSig 簽章（RSA-SHA256）。
/// 取 `<ds:SignatureValue>` 與 `<ds:SignedInfo>` 內容，做最小正規化後驗簽。
/// 注意：完整 XMLDSig 需精確 C14N；此實作為務簡版，多數 IdP 的簽章可通過，
/// 但部署時務必以真實 IdP 實測。若驗簽失敗一律拒絕登入（fail-closed）。
/// 成功時回傳被 digest 驗證的 Assertion 元素 ID（Reference URI 去掉 `#`），
/// 供呼叫端只從該元素解析 NameID/email，防 signature wrapping。
fn verify_saml_signature(xml: &str, cert_pem: &str) -> anyhow::Result<String> {
    if cert_pem.trim().is_empty() {
        anyhow::bail!("未設定 IdP 公鑰");
    }
    let sig_value = extract_tag_text(xml, "SignatureValue")
        .ok_or_else(|| anyhow::anyhow!("找不到 SignatureValue"))?;
    let signed_info =
        extract_tag_block(xml, "SignedInfo").ok_or_else(|| anyhow::anyhow!("找不到 SignedInfo"))?;
    let canonical = canonicalize_signedinfo(&signed_info);
    // base64 解碼簽章
    use base64::Engine;
    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(sig_value.trim())
        .map_err(|e| anyhow::anyhow!("簽章 base64 解碼失敗: {e}"))?;
    // 從 cert PEM 取 RSA 公鑰並驗證（PKCS1 v1.5 + SHA-256）
    let rsa_pub = rsa_pubkey_from_pem(cert_pem)?;
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(canonical.as_bytes());
    let hash = hasher.finalize().to_vec();
    rsa_pub
        .verify(
            // SHA-256 型別取自 rsa 重新匯出的 sha2（rsa 0.10 起即 digest 0.11 / sha2 0.11，
            // 與上方 hasher 用的 sha2 為同一 crate）。
            rsa::pkcs1v15::Pkcs1v15Sign::new::<rsa::sha2::Sha256>(),
            &hash,
            &sig_bytes,
        )
        .map_err(|_| anyhow::anyhow!("簽章驗證不符，可能被竄改"))?;

    // 安全關鍵：驗證 SignedInfo 中 Reference 的 digest，確保被參照的 Assertion
    // 內容未被竄改。若只驗簽章而不驗 digest，攻擊者可用自己帳號的有效 Response
    // 修改 NameID/email 偽裝成其他使用者登入（SAML 內容竄改 / signature wrapping）。
    let verified_id = verify_saml_digest(xml, &signed_info)?;
    Ok(verified_id)
}

/// 驗證 SignedInfo 中 `<ds:Reference>` 的 digest：取出被參照元素，依 Signature 的
/// CanonicalizationMethod（含 Exclusive C14N 的 InclusiveNamespaces PrefixList）
/// 正規化後計算 SHA-256，與 `<ds:DigestValue>` 比對。不符即拒絕（fail-closed）。
/// 成功時回傳被參照元素的 ID（Reference URI 去掉 `#`）。
fn verify_saml_digest(xml: &str, signed_info: &str) -> anyhow::Result<String> {
    use base64::Engine;
    // 1. 從 SignedInfo 取出 Reference URI 與 DigestValue
    let ref_uri = extract_attr_from_tag(signed_info, "Reference", "URI")
        .ok_or_else(|| anyhow::anyhow!("SignedInfo 缺 Reference URI"))?;
    let digest_value = extract_tag_text(signed_info, "DigestValue")
        .ok_or_else(|| anyhow::anyhow!("SignedInfo 缺 DigestValue"))?;
    // 2. 取出 Signature 的 CanonicalizationMethod（文件內第一個）
    let c14n_uri = extract_attr_from_tag(xml, "CanonicalizationMethod", "Algorithm")
        .ok_or_else(|| anyhow::anyhow!("缺 CanonicalizationMethod"))?;
    // 3. 解析文件並依 ID 找到被參照元素
    let doc = oxixml_dom::build::parse_str(xml)
        .map_err(|e| anyhow::anyhow!("解析 SAML Response 失敗: {e}"))?;
    let id = ref_uri.trim_start_matches('#');
    let el = find_element_by_id(&doc, id)
        .ok_or_else(|| anyhow::anyhow!("找不到 Reference 指向的元素 {id}"))?;
    // 4. 正規化被參照元素（Exclusive C14N 時帶上 InclusiveNamespaces PrefixList）
    let subset = oxixml_c14n::NodeSet::subtree(&doc, el);
    let algorithm = oxixml_c14n::CanonicalizationAlgorithm::from_uri(&c14n_uri)
        .map_err(|e| anyhow::anyhow!("不支援的 CanonicalizationMethod: {e}"))?;
    let prefix_list =
        extract_attr_from_tag(xml, "InclusiveNamespaces", "PrefixList").unwrap_or_default();
    let inclusive: oxixml_c14n::InclusiveNamespaces = prefix_list
        .parse()
        .unwrap_or_else(|_| oxixml_c14n::InclusiveNamespaces::none());
    let canonical = algorithm
        .apply_with(&doc, &subset, &inclusive)
        .map_err(|e| anyhow::anyhow!("正規化失敗: {e}"))?;
    // 5. 計算 SHA-256 並與 DigestValue 比對
    use sha2::Digest;
    let digest = sha2::Sha256::digest(&canonical);
    let expected = base64::engine::general_purpose::STANDARD
        .decode(digest_value.trim())
        .map_err(|e| anyhow::anyhow!("DigestValue base64 解碼失敗: {e}"))?;
    if digest[..] != expected[..] {
        anyhow::bail!("SAML Assertion digest 驗證失敗，內容可能被竄改");
    }
    Ok(id.to_string())
}

/// 依 ID 屬性（ID/Id/id）在文件中找元素。
fn find_element_by_id(doc: &oxixml_dom::Document, id: &str) -> Option<oxixml_dom::NodeId> {
    for node in doc.nodes_in_document_order() {
        if doc.kind(node) == Some(oxixml_dom::NodeKind::Element) {
            let attr = doc
                .get_attribute(node, "ID")
                .or_else(|| doc.get_attribute(node, "Id"))
                .or_else(|| doc.get_attribute(node, "id"));
            if attr == Some(id) {
                return Some(node);
            }
        }
    }
    None
}

/// 從 XML 中找某標籤的某屬性值（首次出現，含 ds:/ec: 前綴）。
fn extract_attr_from_tag(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let open_candidates = [
        format!("<{tag}"),
        format!("<ds:{tag}"),
        format!("<ec:{tag}"),
        format!("<{tag} xmlns"),
    ];
    let mut found = None;
    for oc in &open_candidates {
        if let Some(p) = xml.find(oc.as_str()) {
            found = Some(p);
            break;
        }
    }
    let p = found?;
    let after = &xml[p..];
    let end = after.find('>')?;
    let segment = &after[..end];
    let key = format!("{attr}=\"");
    let s = segment.find(&key)?;
    let val_start = s + key.len();
    let val_end = segment[val_start..].find('"')?;
    Some(segment[val_start..val_start + val_end].to_string())
}

/// 從 X.509 cert PEM 取 RSA 公鑰（純 Rust，無系統 openssl 依賴）。
fn rsa_pubkey_from_pem(cert_pem: &str) -> anyhow::Result<rsa::PublicKey> {
    use rsa::pkcs1::DecodeRsaPublicKey;
    use x509_parser::pem::Pem;
    let mut iter = Pem::iter_from_buffer(cert_pem.as_bytes());
    let pem = iter
        .next()
        .ok_or_else(|| anyhow::anyhow!("IdP cert PEM 無有效區塊"))?
        .map_err(|e| anyhow::anyhow!("IdP cert PEM 解析失敗: {e}"))?;
    let x509 = pem
        .parse_x509()
        .map_err(|e| anyhow::anyhow!("IdP X.509 解析失敗: {e}"))?;
    let spki = &x509.tbs_certificate.subject_pki;
    // x509-parser 的 subject_public_key 為 RSAPublicKey 的 DER 位元組
    let key_bytes = spki.subject_public_key.data.as_ref();
    rsa::PublicKey::from_pkcs1_der(key_bytes)
        .map_err(|e| anyhow::anyhow!("從 cert 取 RSA 公鑰失敗: {e}"))
}

/// 取 XML 中某標籤的文字內容（首次出現，含 ds: 前綴）。
fn extract_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open_candidates = [
        format!("<{tag}"),
        format!("<ds:{tag}"),
        format!("<{tag} xmlns"),
    ];
    let mut found = None;
    for oc in &open_candidates {
        if let Some(p) = xml.find(oc.as_str()) {
            found = Some(p);
            break;
        }
    }
    let p = found?;
    let after = &xml[p..];
    let gt = after.find('>')?;
    // 自閉合標籤無文字
    if after[..gt].ends_with('/') {
        return Some(String::new());
    }
    let after_gt = &after[gt + 1..];
    let close_candidates = [format!("</{tag}>"), format!("</ds:{tag}>")];
    let mut close = None;
    for cc in &close_candidates {
        if let Some(c) = after_gt.find(cc.as_str()) {
            close = Some(c);
            break;
        }
    }
    let c = close?;
    Some(after_gt[..c].trim().to_string())
}

/// 取 XML 中某標籤的區塊（含外層標籤本身，首次出現）。
fn extract_tag_block(xml: &str, tag: &str) -> Option<String> {
    let open_candidates = [
        format!("<{tag}"),
        format!("<ds:{tag}"),
        format!("<{tag} xmlns"),
    ];
    let mut found = None;
    for oc in &open_candidates {
        if let Some(p) = xml.find(oc.as_str()) {
            found = Some(p);
            break;
        }
    }
    let start = found?;
    let after = &xml[start..];
    let gt = after.find('>')?;
    let after_gt = &after[gt + 1..];
    let close_candidates = [format!("</{tag}>"), format!("</ds:{tag}>")];
    let mut close = None;
    for cc in &close_candidates {
        if let Some(c) = after_gt.find(cc.as_str()) {
            close = Some(c);
            break;
        }
    }
    let c = close?;
    let close_tag_len = close_candidates
        .iter()
        .find_map(|cc| {
            if after_gt[c..].starts_with(cc.as_str()) {
                Some(cc.len())
            } else {
                None
            }
        })
        .unwrap_or(format!("</{tag}>").len());
    Some(format!(
        "{}{}{}",
        &after[..gt + 1],
        &after_gt[..c],
        &after_gt[c..c + close_tag_len]
    ))
}

/// 對 SignedInfo 區塊做最小正規化：移除前後空白與 XML 宣告、壓縮連續空白。
/// 注意：此非完整 C14N；多數 IdP 的 SignedInfo 內部已無註解，此處理可通過。
fn canonicalize_signedinfo(signed_info: &str) -> String {
    let s = signed_info.trim();
    let s = s
        .strip_prefix("<?xml")
        .and_then(|rest| rest.find("?>").map(|i| rest[i + 2..].trim()))
        .unwrap_or(s);
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out
}

#[cfg(test)]
mod saml_tests {
    use super::*;
    use base64::Engine;

    /// 建立一份含合法 digest 的 SAML Response（用與驗證端相同的 C14N 計算 digest）。
    /// SignatureValue 為佔位（digest 測試不驗簽章）。
    fn response_with_digest(email: &str) -> String {
        let assertion = format!(
            r##"<saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="a1b2c3" IssueInstant="2026-01-01T00:00:00Z" Version="2.0">
  <saml:Issuer>https://idp.example.com</saml:Issuer>
  <saml:Subject><saml:NameID>user</saml:NameID></saml:Subject>
  <saml:AttributeStatement>
    <saml:Attribute Name="email"><saml:AttributeValue>{email}</saml:AttributeValue></saml:Attribute>
  </saml:AttributeStatement>
</saml:Assertion>"##
        );
        let mut xml = format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" ID="r1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z">
{assertion}
<ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
<ds:SignedInfo>
<ds:CanonicalizationMethod Algorithm="http://www.w3.org/TR/2001/REC-xml-c14n-20010315"/>
<ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>
<ds:Reference URI="#a1b2c3">
<ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/>
<ds:DigestValue>__DIGEST__</ds:DigestValue>
</ds:Reference>
</ds:SignedInfo>
<ds:SignatureValue>__SIG__</ds:SignatureValue>
</ds:Signature>
</samlp:Response>"##
        );
        // 以文件中的 Assertion 元素計算 inclusive C14N digest（與驗證端一致）
        let doc = oxixml_dom::build::parse_str(&xml).expect("解析測試 SAML 失敗");
        let root = doc.document_element().expect("document element");
        let el = doc
            .get_elements_by_tag_name_ns(
                root,
                Some("urn:oasis:names:tc:SAML:2.0:assertion"),
                "Assertion",
            )
            .next()
            .expect("Assertion 元素");
        let subset = oxixml_c14n::NodeSet::subtree(&doc, el);
        let canonical = oxixml_c14n::c14n_1_0(&doc, &subset, false).expect("C14N 正規化失敗");
        use sha2::Digest;
        let digest = sha2::Sha256::digest(&canonical);
        let digest_b64 = base64::engine::general_purpose::STANDARD.encode(digest);
        xml = xml.replace("__DIGEST__", &digest_b64);
        xml
    }

    /// 以 openssl 一次性產生的自簽測試憑證／私鑰（fixture）：非機密、僅供驗簽 round-trip 測試。
    /// A 組為簽章方（私鑰 + 對應憑證）；B 組憑證供「用錯 IdP 憑證」情境使用。
    const TEST_KEY_A: &str = r#"-----BEGIN RSA PRIVATE KEY-----
MIIEpAIBAAKCAQEAq3A2mzuXMq9fiOWVPsYLOCuTLcdSqn5mgqsTsjfnQlOQO+S2
R5m3fVwsnRjvDWjs9ge6WWdb5X2Ym402+WKHuAlHZoFWC2yF/FDEcEYaYXjKbLMt
0o1W5+7cOLReEtSgB4sWu63F7B05C99IsBdyRz2WGrJFFnThjJZSjTWNxymZcOyu
x2FNRp5VcVFnkRyWJBzujeOT9zVXFA0T/Pjwalnf0uhKAJPSYNRi34PqleP3vU0I
x1slPZ4RqaZAH17cQyxhZMFDRkjAonNOshqOEhpSYHXpNMsZ1vI6jwGKmmajrBif
dMytuWxecS3aoxaAfea2bcWcLizPwdVHXOafLwIDAQABAoIBAAk2PuDpe07gaIhB
GdtlJd4vTTnE/5aksxprWeQWJ+mC9vmY6QiA5ICqbsVEPTghvrXbpXI/YQs8S/Jz
zJPq7PMBIKKL6ZU0kCCGMH/97FX3eR0NJbWuHZDZ32B2pKVrYmv1V9Pe2wc8bL/M
ECpSIDRexU2K7bZusl3tB+OJkKQ2a/B++AALrVmurVI4eS8/LZvTVZMUnf4VLsKx
XJ1V6DovFdyIuRIxxKflU9nWJXQdavZmYW+4YvuQuDgOgC/wmldSQJbbOjN/xlX7
dvLHYrSrql9PeCwUQTZRfWoUMdThQwL/vfNnAOOpPQPwYV8A0EdFXcAYEgbgXM5c
oINSVcECgYEA4pUKEhLco7xpB/oRCNkFW8vOKsHeRYot27dz7ziE9bTe1K6V/wBn
zLifYu4XPjj3r1xHwt9fOz53hHnXYuEH0tc1i26DJ+yQobX4zZBKTdLYPM/SBob7
LWtVNjyz9qTXq0QpvkXwyZncP0X8hOemhmZyim5EQagZvmSB8Tqwze8CgYEAwbJY
j+jYvjtwlg9+D0hLN104BKXzRbliSnuFh5VqvgmH+uwDFSzRtTTpc0zXHa1xh4dq
Z8/J/khOAUM9BIpJWXdC/d0/l8pBPO26l1wE2Qz2L6orB3WyK2gJWpIWC2TQOR+C
WQMr+zFBV61c7hyxDlTV1nlI3BvWPn4dzgN4gsECgYEAkKk7HsLwH5HBNRiRG6cD
ZtI+NMpGEPvhv2/nEwpwyTbLNdqpZX9qxifxiwYbzNwuNsWiA2b9tCNzxx7LRxQJ
HLHOO9E455p/1N8LlKLU7c75xAmjPAud/ieS5efntkcUcwI37IVW8D/NgJA8YtZL
WW+7HWq9JXYfyZD97XfdPf0CgYEAm0fZvczibWcDdBmJasD/I6xEq11KsJvU03dA
7hf30c+cRqmMMx6SI93+RSPV1IHmYMtLn1uySHs4pcR8lzYxZVq5xwDm6U4IjMrc
alknvcWpWz7lbf6JzkiCLyysJYg1cYX0Hl3vlVnAU4S02mMAAkg6gc0LfwGF+OVs
CWs44kECgYBpOBchdKdiDTdko0tbox7bPT7VriPstRI0/ZCwDvnRNhFXuOnUWJDy
I5QlLHARHTnQKk+/VeoxfMrO+BLOUpmUu73R2/dqBddc3xpreGDHPCiRiAkjqLn3
md9vdnci7r5TC9MTI4ShzO9muONzsaVXzwXbT6bIl7DSVdm8IKQAxA==
-----END RSA PRIVATE KEY-----"#;
    const TEST_CERT_A: &str = r#"-----BEGIN CERTIFICATE-----
MIIC7jCCAdagAwIBAgIUTf/uEQ6DAHlcuDoCuIb+vTDe5LgwDQYJKoZIhvcNAQEL
BQAwFjEUMBIGA1UEAwwLc2FtbC10ZXN0LWEwIBcNMjYxMTI0MDkwNjE4WhgPMjEy
NjEwMzEwOTA2MThaMBYxFDASBgNVBAMMC3NhbWwtdGVzdC1hMIIBIjANBgkqhkiG
9w0BAQEFAAOCAQ8AMIIBCgKCAQEAq3A2mzuXMq9fiOWVPsYLOCuTLcdSqn5mgqsT
sjfnQlOQO+S2R5m3fVwsnRjvDWjs9ge6WWdb5X2Ym402+WKHuAlHZoFWC2yF/FDE
cEYaYXjKbLMt0o1W5+7cOLReEtSgB4sWu63F7B05C99IsBdyRz2WGrJFFnThjJZS
jTWNxymZcOyux2FNRp5VcVFnkRyWJBzujeOT9zVXFA0T/Pjwalnf0uhKAJPSYNRi
34PqleP3vU0Ix1slPZ4RqaZAH17cQyxhZMFDRkjAonNOshqOEhpSYHXpNMsZ1vI6
jwGKmmajrBifdMytuWxecS3aoxaAfea2bcWcLizPwdVHXOafLwIDAQABozIwMDAd
BgNVHQ4EFgQU15OXioFOn/wJDhmn4KxU0iZLskQwDwYDVR0TAQH/BAUwAwEB/zAN
BgkqhkiG9w0BAQsFAAOCAQEAF2S4iigPjjymxspyFBPYdlkvRA3OHFDY7RAeI//U
3JH9Qt7K8rTzyzmUotsG0SLOzFvkCAldKDHvRKGRi3v9hwuT06xZpBc9AFvmqEL1
0YflwldPKga9WfRaueCLZlupYErlN4/c7mgTMwVXHRlee6Sg6YT9wQW1nJNt1Kpb
6J6A6KV0MIIr05tfbUCHmmSVd/6AHP7f1kcAaj7FMBeDzx88UCVW2297iKmJ68vN
/RjwZ5wlqm+p5AplyHg2KWcvHxXzADztXMuKFL63hqhHEv2L82sPpVq7pkwwooNM
AmHyWVU4MDXmeCaxKXUVrx720xB/SR6ZYDOO7mfSGtoYMA==
-----END CERTIFICATE-----"#;
    const TEST_CERT_B: &str = r#"-----BEGIN CERTIFICATE-----
MIIC7jCCAdagAwIBAgIUC88tFos547niilwsmidE+jaXt/cwDQYJKoZIhvcNAQEL
BQAwFjEUMBIGA1UEAwwLc2FtbC10ZXN0LWIwIBcNMjYxMTI0MDkwNjE4WhgPMjEy
NjEwMzEwOTA2MThaMBYxFDASBgNVBAMMC3NhbWwtdGVzdC1iMIIBIjANBgkqhkiG
9w0BAQEFAAOCAQ8AMIIBCgKCAQEA7xvVoWMdBvt1FxdeJ4xGpUmPo2GSc4WMek4P
ssgfJyCEymWB1LVk6W932sq6L6XuCx9xy2zlKBSTmyWGWrtVdf4ge3ayScHg+CYO
219ivFlGPjACEqhAeNCKae0lQKSZHfq4mr3WyBn2ALo7MeN+AKK3kOvHTjSto6Md
Q/ynYHQh6bSr1xawrGmHhs/8tx37DSNEPTGA7AlzdwrJhK2ITnkoKyQxI4fihtPO
SffiHkELbolVXnB5hpKJv3gPWvxEp8hfPx9yWIK5HzLKBK/fvSHonI1zwAJZS/QN
2H5W2kCHq9yoDH9POaMSVjUwG4Nlon8ZP14MYkgNvtNONA3axQIDAQABozIwMDAd
BgNVHQ4EFgQUuFEfW59iKOKmSdbMLRMc4EHHX2YwDwYDVR0TAQH/BAUwAwEB/zAN
BgkqhkiG9w0BAQsFAAOCAQEAY12qSUisnFBuVXE8Gq24G749eAvlo7HJPLfp25+E
iAg3M71Q+S+NI3P9S7/pV59ww8vRcz0Ns1+tvYzRqLj4fyXJJXp+nrwvrnmWzB3z
NRqxqVRFJWHnsa9Ki2Zlkw733StjkLgwWxZv+ovzmDLu5IawD5fwyKfIbx3RaXL0
A9BW1n/L+1YwkIzmLS4UTZJX9Tx08zmYqoXoF3k4bEkVZov4d34e/BP2XbtNpR9H
Yf9q3vDbIR0p6cOSrqEkX4BmZWlntdlNmlz7EnIH1SmDvPLuv32LUa1tFPzRYsgF
l+NfNPn+/QtqG8zH7EMYmpZXIs73VuJNMfiEetmybpfnAQ==
-----END CERTIFICATE-----"#;

    /// 以測試金鑰對 SignedInfo 簽章（RSA-SHA256、PKCS#1 v1.5），
    /// 回傳已填入合法 SignatureValue 的 Response（與驗證端用同一套正規化計算簽章輸入）。
    fn signed_response(email: &str, key_pem: &str) -> String {
        let xml = response_with_digest(email);
        let signed_info = extract_tag_block(&xml, "SignedInfo").expect("SignedInfo");
        let canonical = canonicalize_signedinfo(&signed_info);
        use rsa::pkcs1::DecodeRsaPrivateKey;
        use sha2::Digest;
        let hash = sha2::Sha256::digest(canonical.as_bytes());
        let key = rsa::PrivateKey::from_pkcs1_pem(key_pem).expect("解析測試私鑰失敗");
        let sig = key
            .sign(
                rsa::pkcs1v15::Pkcs1v15Sign::new::<rsa::sha2::Sha256>(),
                hash.as_ref(),
            )
            .expect("測試簽章失敗");
        xml.replace(
            "__SIG__",
            &base64::engine::general_purpose::STANDARD.encode(sig),
        )
    }

    #[test]
    fn saml_digest_accepts_unmodified() {
        let xml = response_with_digest("alice@example.com");
        let signed_info = extract_tag_block(&xml, "SignedInfo").expect("SignedInfo");
        verify_saml_digest(&xml, &signed_info).expect("未竄改的 digest 應通過");
    }

    #[test]
    fn saml_digest_rejects_modified_email() {
        let xml = response_with_digest("alice@example.com");
        let signed_info = extract_tag_block(&xml, "SignedInfo").expect("SignedInfo");

        // 竄改 Assertion 內的 email（Signature 外，SignedInfo 不變）
        let tampered = xml.replace("alice@example.com", "admin@example.com");
        let signed_info_t = extract_tag_block(&tampered, "SignedInfo").expect("SignedInfo");
        assert_eq!(
            signed_info, signed_info_t,
            "SignedInfo 不應受 Assertion 竄改影響"
        );
        assert!(
            verify_saml_digest(&tampered, &signed_info_t).is_err(),
            "竄改 email 後 digest 必須驗證失敗"
        );
    }

    #[test]
    fn saml_digest_rejects_wrong_reference_id() {
        let mut xml = response_with_digest("alice@example.com");
        // Reference URI 指向不存在的 ID → fail-closed
        xml = xml.replace("URI=\"#a1b2c3\"", "URI=\"#does-not-exist\"");
        let signed_info = extract_tag_block(&xml, "SignedInfo").expect("SignedInfo");
        assert!(verify_saml_digest(&xml, &signed_info).is_err());
    }

    #[test]
    fn saml_parse_only_reads_verified_assertion() {
        // 合法 Response（digest 指向 #a1b2c3，email=alice@example.com）
        let xml = response_with_digest("alice@example.com");
        let signed_info = extract_tag_block(&xml, "SignedInfo").expect("SignedInfo");
        let verified_id = verify_saml_digest(&xml, &signed_info).expect("digest 應通過");
        assert_eq!(verified_id, "a1b2c3");

        // 正常情況：只解析被驗證的 Assertion
        let (nameid, email) = parse_saml_assertion(&xml, &verified_id);
        assert_eq!(nameid, "user");
        assert_eq!(email, "alice@example.com");

        // 攻擊情境：在合法 Assertion 前插入未簽章的偽造 Assertion（含 victim email）
        let fake = r##"<saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="FAKE" IssueInstant="2026-01-01T00:00:00Z" Version="2.0">
  <saml:Subject><saml:NameID>victim</saml:NameID></saml:Subject>
  <saml:AttributeStatement>
    <saml:Attribute Name="email"><saml:AttributeValue>victim@example.com</saml:AttributeValue></saml:Attribute>
  </saml:AttributeStatement>
</saml:Assertion>
"##;
        // 在 <samlp:Response ...> 開頭標籤後插入偽造 Assertion
        let resp_tag = xml.find("<samlp:Response").expect("Response 開頭標籤");
        let resp_open_end = xml[resp_tag..].find('>').expect("Response 開頭標籤結束") + resp_tag;
        let mut wrapped = xml.clone();
        wrapped.insert_str(resp_open_end + 1, fake);
        // 驗證：digest 仍指向合法 Assertion（#a1b2c3），簽章驗證不受偽造元素影響
        let signed_info_w = extract_tag_block(&wrapped, "SignedInfo").expect("SignedInfo");
        let verified_id_w = verify_saml_digest(&wrapped, &signed_info_w).expect("digest 應通過");
        assert_eq!(verified_id_w, "a1b2c3");
        // 關鍵：解析只取被驗證的 Assertion，偽造的 victim email 必須被忽略
        let (nameid_w, email_w) = parse_saml_assertion(&wrapped, &verified_id_w);
        assert_eq!(nameid_w, "user", "不得取到偽造 Assertion 的 NameID");
        assert_eq!(
            email_w, "alice@example.com",
            "不得取到偽造 Assertion 的 email"
        );
    }

    #[test]
    fn saml_signature_accepts_valid() {
        let xml = signed_response("alice@example.com", TEST_KEY_A);
        let verified_id = verify_saml_signature(&xml, TEST_CERT_A).expect("有效簽章應通過驗簽");
        assert_eq!(verified_id, "a1b2c3");
    }

    #[test]
    fn saml_signature_rejects_tampered_signature() {
        let xml = signed_response("alice@example.com", TEST_KEY_A);
        let sig_b64 = extract_tag_text(&xml, "SignatureValue").expect("SignatureValue");
        let mut sig = base64::engine::general_purpose::STANDARD
            .decode(sig_b64.trim())
            .expect("簽章 base64 解碼");
        sig[0] ^= 0xff;
        let tampered = xml.replace(
            sig_b64.trim(),
            &base64::engine::general_purpose::STANDARD.encode(sig),
        );
        let err =
            verify_saml_signature(&tampered, TEST_CERT_A).expect_err("被竄改的簽章必須驗證失敗");
        assert!(
            err.to_string().contains("簽章驗證不符"),
            "應由簽章驗證階段拒絕（而非 digest 階段）：{err}"
        );
    }

    #[test]
    fn saml_signature_rejects_wrong_cert() {
        let xml = signed_response("alice@example.com", TEST_KEY_A);
        let err = verify_saml_signature(&xml, TEST_CERT_B).expect_err("用錯 IdP 憑證必須驗簽失敗");
        assert!(
            err.to_string().contains("簽章驗證不符"),
            "應由簽章驗證階段拒絕（而非憑證解析階段）：{err}"
        );
    }
}
