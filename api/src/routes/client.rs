//! 用戶端相容端點 — 精確重現官方 RustDesk 用戶端呼叫的協定。
//! 規格來源：rustdesk/rustdesk 用戶端原始碼（src/ui/index.tis、ab.tis、src/hbbs_http）。
//! 錯誤統一為 {"error": "<string>"}，`"Invalid token"` 用戶端會重置 token。

use crate::datetime::DatabaseDateTime;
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

/// 用戶端 user 物件。欄位對應上游 Dart `UserPayload`（hbbs.dart）與
/// Rust `AuthBody`（hbbs_http/account.rs）：後者要求 `user.info` 必填，
/// 缺少會讓 OIDC native 登入整體解析失敗，故一律附上。
#[derive(Serialize)]
pub struct UserPayload {
    pub name: String,
    pub display_name: String,
    pub avatar: String,
    pub email: String,
    pub note: String,
    pub status: i8,
    pub is_admin: bool,
    pub info: Value,
}

/// 上游 `user.info` 的形狀（account.rs UserInfo）。本專案不實作
/// email 通知與登入裝置白名單，回空值但保持型別正確。
pub fn user_info() -> Value {
    json!({
        "email_verification": false,
        "email_alarm_notification": false,
        "login_device_whitelist": [],
        "other": {},
    })
}

pub fn user_payload(user: &User) -> UserPayload {
    UserPayload {
        name: user.name.clone(),
        display_name: user.display_name.clone(),
        avatar: user.avatar.clone(),
        email: user.email.clone(),
        note: user.note.clone().unwrap_or_default(),
        status: user.status,
        is_admin: user.is_admin,
        info: user_info(),
    }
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
    let email_code = smtp.is_configured() && !tfa_enforced(&state).await;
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

fn login_device_hash(body: &LoginRequest) -> String {
    super::oidc_login::hash(&json!([body.id, body.uuid]).to_string())
}

async fn issue_tfa_login_challenge(
    state: &AppState,
    user: &User,
    body: &LoginRequest,
    method: &str,
) -> Result<String, ApiError> {
    let secret = super::oidc_login::secret();
    sqlx::query(
        "DELETE FROM client_login_challenges WHERE expires_at <= UTC_TIMESTAMP() LIMIT 100",
    )
    .execute(&state.pool)
    .await?;
    sqlx::query(
        "INSERT INTO client_login_challenges (proof_hash, user_id, auth_version, device_hash, method, expires_at)
         VALUES (?, ?, ?, ?, ?, TIMESTAMPADD(MINUTE, 5, UTC_TIMESTAMP()))",
    )
    .bind(super::oidc_login::hash(&secret))
    .bind(user.id)
    .bind(user.token_version)
    .bind(login_device_hash(body))
    .bind(method)
    .execute(&state.pool)
    .await?;
    Ok(secret)
}

pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<LoginRequest>,
) -> Result<Json<Value>, ApiError> {
    if body.uuid.len() > 128 || body.uuid.chars().any(char::is_control) {
        return Err(ApiError::bad_request("設備 UUID 格式無效"));
    }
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
            if !body.secret.is_empty() || !body.tfaCode.is_empty() {
                return tfa_continuation_login(&state, &body, &ip).await;
            }
            return email_code_login(&state, &body, &ip).await;
        }
        _ => {}
    }

    // A-H1：鎖定檢查必須在密碼驗證之前。否則鎖定帳號仍可無限次猜密碼
    // （Argon2/LDAP bind 先跑），且正確密碼回 403、錯誤密碼回 400，
    // 鎖定狀態反而成為正確密碼的預言機。鎖定中一律先拒絕、不做密碼驗證。
    if check_login_locked(&state, &body.username).await {
        return Err(ApiError::forbidden(
            "Too many failed attempts, please try later",
        ));
    }

    let Some(user) =
        super::admin_ldap::authenticate(&state, &body.username, &body.password).await?
    else {
        detect_brute_force(&state, &body.username).await;
        return Err(ApiError::bad_request("使用者名稱或密碼錯誤"));
    };

    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }

    // TOTP 強制：若管理員已啟用強制，未啟用 2FA 的使用者登入被拒
    if tfa_enforced(&state).await && !user.tfa_enabled {
        return Err(ApiError::forbidden(
            "Two-factor authentication required, please enable 2FA first",
        ));
    }

    require_login_ip(&state, &user, &ip).await?;

    let challenge = if user.tfa_enabled && body.tfaCode.is_empty() {
        Some("tfa_check")
    } else if !user.tfa_enabled && user.email_2fa_enabled {
        if !user.email_verified || user.email.is_empty() {
            return Err(ApiError::forbidden("兩步驟驗證需要已驗證的 Email"));
        }
        send_login_code(&state, &user.email).await?;
        Some("email_check")
    } else {
        None
    };
    if let Some(tfa_type) = challenge {
        // Flutter and desktop clients send the returned secret with the second factor.
        return Ok(Json(json!({
            "type": "email_check",
            "tfa_type": tfa_type,
            "secret": issue_tfa_login_challenge(&state, &user, &body, tfa_type).await?,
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
        let otp_ok = crate::tfa::verify_otp(
            &crate::secret::totp_plaintext(&user.tfa_secret),
            &body.tfaCode,
        );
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

    login_response(&state, user, &body, None, &ip).await
}

async fn login_response(
    state: &AppState,
    user: User,
    body: &LoginRequest,
    sso_reauth_until: Option<i64>,
    reporter_ip: &str,
) -> Result<Json<Value>, ApiError> {
    if body.uuid.len() > 128 || body.uuid.chars().any(char::is_control) {
        return Err(ApiError::bad_request("設備 UUID 格式無效"));
    }
    // R3-A1：SSO 續接（SAML MFA 挑戰）完成時，呼叫端傳入 Some(now+300)，
    // 使 SAML-only 使用者也能以新鮮 IdP/TOTP 證明做 step-up（見 admin_me
    // reauthenticate 的 SSO-only 例外）。密碼登入一律傳 None。
    let token = crate::auth::sign_session(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        crate::auth::JWT_TTL_SECS,
        sso_reauth_until,
    )?;

    // 登記設備
    register_device(state, &user, body, reporter_ip).await;

    let resp = LoginResponse {
        access_token: token,
        r#type: "access_token".into(),
        user: user_payload(&user),
    };
    Ok(Json(json!(resp)))
}

// ---------- Email 登入驗證 ----------

pub(crate) async fn tfa_enforced(state: &AppState) -> bool {
    super::admin_settings::get_setting(&state.pool, "tfa_enforced")
        .await
        .as_deref()
        == Some("true")
}

/// 產生並寄送 Email 登入驗證碼到指定信箱。
/// 驗證碼存 `email_codes` 表，5 分鐘內有效，單次使用。
/// A-M9：Email 驗證碼寄送節流改存 DB（`email_logs` 計數），跨進程／多副本一致。
/// 同一收件者 60 秒內只寄一次；`login()`／`admin_login` 內的 `send_login_code`
/// 同樣經過此檢查，避免以密碼登入流程反覆寄信作廢受害者尚未使用的驗證碼。
pub(crate) async fn check_email_send_throttle(
    state: &AppState,
    email: &str,
) -> Result<(), ApiError> {
    let recent: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM email_logs
         WHERE recipient = ? AND status = 'sent' AND created_at > NOW() - INTERVAL 60 SECOND",
    )
    .bind(email)
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));
    if recent.0 > 0 {
        return Err(ApiError::bad_request("寄信過於頻繁，請稍後再試"));
    }
    Ok(())
}

pub(crate) async fn send_login_code(state: &AppState, email: &str) -> Result<(), ApiError> {
    let smtp = crate::smtp::SmtpConfig::load(&state.pool).await;
    if !smtp.is_configured() {
        return Err(ApiError::bad_request("SMTP 尚未設定，無法寄送驗證碼"));
    }
    check_email_send_throttle(state, email).await?;

    // 產生 6 位數字驗證碼並 hash 儲存
    let code: String = {
        use rand::RngExt;
        let mut rng = rand::rng();
        (0..6)
            .map(|_| rng.random_range(0..10).to_string())
            .collect()
    };
    let code_hash = crate::tfa::hash_code(&code).map_err(|e| ApiError::internal(e.to_string()))?;
    let expires_at = DatabaseDateTime::now_utc() + time::Duration::minutes(5);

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
    let Some(id) = find_login_code(state, email, code).await? else {
        return Ok(false);
    };
    consume_login_code(state, id).await
}

async fn find_login_code(
    state: &AppState,
    email: &str,
    code: &str,
) -> Result<Option<i64>, ApiError> {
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
            return Ok(Some(id));
        }
    }
    Ok(None)
}

async fn consume_login_code(state: &AppState, id: i64) -> Result<bool, ApiError> {
    let changed = sqlx::query(
        "UPDATE email_codes SET used = TRUE WHERE id = ? AND NOT used AND expires_at > NOW()",
    )
    .bind(id)
    .execute(&state.pool)
    .await?;
    Ok(changed.rows_affected() == 1)
}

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

    let can_use_email: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE email = ? AND status <> 0
            AND NOT tfa_enabled AND NOT email_2fa_enabled)",
    )
    .bind(&email)
    .fetch_one(&state.pool)
    .await?;
    if !can_use_email || tfa_enforced(&state).await {
        // Keep the same response for unknown accounts and accounts requiring MFA.
        return Ok(Json(json!({ "sent": true })));
    }

    // 寄信頻率限制：60 秒內同一 email 只允許寄一次（DB 計數，見 check_email_send_throttle）。
    check_email_send_throttle(&state, &email).await?;

    send_login_code(&state, &email).await?;
    Ok(Json(json!({ "sent": true })))
}

/// 用 Email 驗證碼登入。body.username 為 email，body.verificationCode 為驗證碼。
async fn email_code_login(
    state: &AppState,
    body: &LoginRequest,
    ip: &str,
) -> Result<Json<Value>, ApiError> {
    let email = body.username.trim();
    let code = body.verificationCode.trim();
    if email.is_empty() || code.is_empty() {
        return Err(ApiError::bad_request("email 和驗證碼不能為空"));
    }

    // A-H6：Email 驗證碼登入與密碼登入一致：先檢查鎖定，錯誤驗證碼計入失敗次數。
    if check_login_locked(state, email).await {
        return Err(ApiError::forbidden(
            "Too many failed attempts, please try later",
        ));
    }
    let invalid_code = || ApiError::bad_request("驗證碼錯誤或已過期");
    let code_id = match find_login_code(state, email, code).await? {
        Some(id) => id,
        None => {
            detect_brute_force(state, email).await;
            return Err(invalid_code());
        }
    };

    // 依 email 找使用者並登入
    let user: User = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::bad_request("使用者不存在"))?;
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }
    if user.tfa_enabled || user.email_2fa_enabled || tfa_enforced(state).await {
        return Err(ApiError::forbidden("請以密碼登入並完成兩步驟驗證"));
    }
    require_login_ip(state, &user, ip).await?;
    if !consume_login_code(state, code_id).await? {
        return Err(invalid_code());
    }

    login_response(state, user, body, None, ip).await
}

/// 用戶端完成密碼驗證後，以同一設備的短效 challenge 續接第二因素。
async fn tfa_continuation_login(
    state: &AppState,
    body: &LoginRequest,
    ip: &str,
) -> Result<Json<Value>, ApiError> {
    let expired = || ApiError::bad_request("2FA challenge 已過期，請重新以密碼登入");
    if body.secret.len() != 43 {
        return Err(expired());
    }
    let proof = super::oidc_login::hash(&body.secret);
    let (user_id, auth_version, method): (i64, i32, String) = sqlx::query_as(
        "SELECT user_id, auth_version, method FROM client_login_challenges
         WHERE proof_hash = ? AND device_hash = ? AND expires_at > UTC_TIMESTAMP()",
    )
    .bind(&proof)
    .bind(login_device_hash(body))
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(expired)?;
    let user: User =
        sqlx::query_as("SELECT * FROM users WHERE id = ? AND name = ? AND token_version = ?")
            .bind(user_id)
            .bind(&body.username)
            .bind(auth_version)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(expired)?;
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }
    if check_login_locked(state, &user.name).await {
        return Err(ApiError::forbidden(
            "Too many failed attempts, please try later",
        ));
    }
    require_login_ip(state, &user, ip).await?;
    let valid = match method.as_str() {
        "tfa_check" if user.tfa_enabled => {
            crate::tfa::verify_otp(
                &crate::secret::totp_plaintext(&user.tfa_secret),
                &body.tfaCode,
            ) || verify_backup_code(state, user.id, &body.tfaCode).await
        }
        "email_check"
            if !user.tfa_enabled
                && user.email_verified
                && user.email_2fa_enabled
                && !tfa_enforced(state).await =>
        {
            verify_login_code(state, &user.email, body.verificationCode.trim()).await?
        }
        _ => return Err(expired()),
    };
    if !valid {
        detect_brute_force(state, &user.name).await;
        return Err(ApiError::bad_request("驗證碼錯誤"));
    }
    let used = sqlx::query(
        "DELETE FROM client_login_challenges WHERE proof_hash = ? AND expires_at > UTC_TIMESTAMP()",
    )
    .bind(proof)
    .execute(&state.pool)
    .await?;
    if used.rows_affected() != 1 {
        return Err(expired());
    }
    // R3-A1：SAML MFA 續接（挑戰由 issue_saml_mfa_challenge 以 device
    // id/uuid 皆為 "saml" 發出，當下剛驗過 TOTP）發放 5 分鐘 SSO step-up
    // 窗口，與 OIDC MFA 完成後發 now+300 的邏輯相同。密碼登入的續接
    // （device 為真實設備）不發放：該使用者的 step-up 須以密碼/TOTP 證明。
    // 僅比對 device_hash 不足以偽造——挑戰列本身須由 SAML ACS 先發出，
    // 且 5 分鐘內有效、綁定 token_version。
    let saml_device_hash =
        super::oidc_login::hash(&serde_json::json!(["saml", "saml"]).to_string());
    let sso_reauth_until = if login_device_hash(body) == saml_device_hash {
        Some(time::OffsetDateTime::now_utc().unix_timestamp() + 300)
    } else {
        None
    };
    login_response(state, user, body, sso_reauth_until, ip).await
}

// ---------- 登出 ----------

pub async fn logout(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(_body): Json<IdUuidRequest>,
) -> Result<Json<Value>, ApiError> {
    // A-H7/C-06：登出必須使既有 JWT 失效，否則竊得的 token 在登出後仍可使用
    // 至到期（原 7 天）。做法與 force_logout 相同：遞增 token_version，
    // 該使用者全部既有 JWT 立即失效（API token 不受影響，見 force_logout）。
    // 注意：同一使用者在多裝置登入時，登出會使其他裝置的 token 同時失效；
    // 後續導入 refresh token 後可改為僅撤銷本次 token。
    let _ = sqlx::query("UPDATE users SET token_version = token_version + 1 WHERE id = ?")
        .bind(auth.0.sub)
        .execute(&state.pool)
        .await;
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

    // verifier：官方為 token 簽章；個人版回簡單字串即可（用戶端 verify_login 目前 stub 為 true）。
    let verifier = "self-signed-verifier";
    let mut payload = serde_json::to_value(user_payload(&user)).unwrap_or_else(|_| json!({}));
    payload["verifier"] = json!(verifier);
    // 相容既有呼叫端（舊版包裝格式與整合測試）：巢狀 user 同步提供。
    let nested = payload.clone();
    payload["user"] = nested;
    Ok(Json(payload))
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

/// Legacy GET 通訊錄（Flutter 在 personal 端點 404 時的 fallback，
/// ab_model.dart `loadLegacyAb`）。回應 `{licensed_devices, data}`，
/// `data` 為雙重編碼字串，內層 `tag_colors` 再多一層字串化。
pub async fn ab_get_legacy(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Value>, ApiError> {
    let (data, _) = load_ab(&state, auth.0.sub).await?;
    Ok(Json(json!({
        "licensed_devices": 0,
        "data": legacy_ab_data(&data),
    })))
}

/// 把個人通訊錄 blob 正規化為 legacy 內層格式字串：
/// `{tags: [名稱], peers: [...], tag_colors: "<字串化 {tag: color}>"}`。
/// blob 內的 tags 可能是字串或 {name, color} 物件，兩種都要吃。
fn legacy_ab_data(data: &str) -> String {
    let blob: Value = serde_json::from_str(data).unwrap_or_else(|_| json!({}));
    let mut colors = match &blob["tag_colors"] {
        Value::Object(map) => map.clone(),
        Value::String(encoded) => {
            serde_json::from_str::<serde_json::Map<String, Value>>(encoded).unwrap_or_default()
        }
        _ => serde_json::Map::new(),
    };
    let mut tags: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Some(raw) = blob["tags"].as_array() {
        for tag in raw {
            if let Some(name) = tag.as_str() {
                if seen.insert(name.to_owned()) {
                    tags.push(name.to_owned());
                }
            } else if let Some(name) = tag.get("name").and_then(Value::as_str) {
                if seen.insert(name.to_owned()) {
                    tags.push(name.to_owned());
                }
                if let Some(color) = tag.get("color") {
                    colors
                        .entry(name.to_owned())
                        .or_insert_with(|| color.clone());
                }
            }
        }
    }
    let peers = if blob["peers"].is_array() {
        blob["peers"].clone()
    } else {
        json!([])
    };
    json!({
        "tags": tags,
        "peers": peers,
        "tag_colors": Value::Object(colors).to_string(),
    })
    .to_string()
}

/// 儲存通訊錄。body {data: "<JSON string>"}。
pub async fn ab_set(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<AbSetRequest>,
) -> Result<Json<Value>, ApiError> {
    // 限制 blob 大小與形狀，避免超大/畸形通訊錄造成儲存與解析 DoS。
    if body.data.len() > 1024 * 1024 {
        return Err(ApiError::payload_too_large("通訊錄資料過大"));
    }
    if !body.data.is_empty() {
        let parsed: Value = serde_json::from_str(&body.data)
            .map_err(|_| ApiError::bad_request("通訊錄資料不是合法 JSON"))?;
        if !parsed.is_object() {
            return Err(ApiError::bad_request("通訊錄資料格式無效"));
        }
        let peers = parsed["peers"].as_array().map_or(0, Vec::len);
        let tags = parsed["tags"].as_array().map_or(0, Vec::len);
        if peers > 10_000 || tags > 10_000 {
            return Err(ApiError::payload_too_large("通訊錄筆數過多"));
        }
    }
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
/// 因此此端點刻意不做 JWT 驗證，只更新已登記設備的線上資訊；未知 ID 彙整為 sighting，
/// 待管理員核准或經登入／部署流程正式建立。
pub async fn heartbeat(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    if let Some(guid) = client_guid(&body) {
        record_client_sighting(&state, guid, &body, &ip).await?;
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
    if let Some(guid) = client_guid(&body) {
        record_client_sighting(&state, guid, &body, &ip).await?;
    }
    Ok("SYSINFO_UPDATED".to_string())
}

/// RustDesk may send an empty `id` while `uuid` remains populated; follow the
/// same id-first, non-empty fallback used by login registration.
fn client_guid(body: &Value) -> Option<&str> {
    body["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .or_else(|| body["uuid"].as_str().filter(|uuid| !uuid.is_empty()))
}

/// 版本檢查。官方用戶端在決定是否上傳 sysinfo 前呼叫，同樣不帶 token，
/// 且請求 body 為空字串（非 JSON），故不萃取 body。
/// 回傳純文字版本字串（官方協定）。
pub async fn sysinfo_ver(State(_state): State<AppState>) -> Result<String, ApiError> {
    Ok("1.0.0".to_string())
}

/// 未認證 client 上報只可更新已知設備的線上時間；新 ID 聚合到待核准區。
async fn record_client_sighting(
    state: &AppState,
    guid: &str,
    body: &Value,
    ip: &str,
) -> Result<(), ApiError> {
    if guid.is_empty()
        || guid.len() > 64
        || !guid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err(ApiError::bad_request("設備 ID 格式無效"));
    }
    let field = |key: &str, max: usize| -> Result<String, ApiError> {
        let value = body[key].as_str().unwrap_or("");
        if value.chars().any(char::is_control) {
            return Err(ApiError::bad_request("設備資訊含控制字元"));
        }
        Ok(value.chars().take(max).collect())
    };
    let name = field("name", 128)?;
    let os = field("os", 64)?;
    let platform = field("platform", 64)?;
    let uuid = body["uuid"].as_str().unwrap_or("");
    if uuid.len() > 128 || uuid.chars().any(char::is_control) {
        return Err(ApiError::bad_request("設備 UUID 格式無效"));
    }
    let last_ip = if ip == "0.0.0.0" { "" } else { ip };
    let current: Option<(i8, Option<String>)> =
        sqlx::query_as("SELECT status, device_uuid FROM devices WHERE guid = ?")
            .bind(guid)
            .fetch_optional(&state.pool)
            .await?;
    let Some((status, bound_uuid)) = current else {
        record_pending_sighting(state, guid, last_ip, &name, &os, &platform).await?;
        return Ok(());
    };
    if status == 0 {
        return Ok(());
    }
    let mismatch = bound_uuid
        .as_deref()
        .is_some_and(|bound| !uuid.is_empty() && bound != uuid);
    if mismatch {
        let _ = sqlx::query("INSERT INTO audit_logs (kind, action, detail, reporter_ip, trust_level) VALUES ('alarm', 'device_uuid_mismatch', ?, ?, 'quarantined')")
            .bind(format!("guid={guid}; uuid mismatch" )).bind(last_ip).execute(&state.pool).await;
        let enforce = super::admin_settings::get_setting(&state.pool, "uuid_binding_enforce")
            .await
            .and_then(|v| v.parse::<bool>().ok())
            .unwrap_or(true);
        if !enforce {
            // Log-only mode preserves the previous metadata update behavior, but
            // never rebinds the trusted UUID or replaces the observed TCP IP.
            update_device_metadata_and_presence(state, guid, &name, &os, &platform).await?;
        }
        return Ok(());
    }
    // 空 UUID 是舊客戶端相容路徑：只記錄在線時間，不綁定，也不覆寫資料欄。
    if bound_uuid
        .as_deref()
        .is_some_and(|bound| !uuid.is_empty() && bound == uuid)
    {
        update_device_metadata_and_presence(state, guid, &name, &os, &platform).await?;
    } else {
        sqlx::query("UPDATE devices SET last_online=NOW() WHERE guid=? AND status<>0")
            .bind(guid)
            .execute(&state.pool)
            .await?;
    }
    Ok(())
}

async fn update_device_metadata_and_presence(
    state: &AppState,
    guid: &str,
    name: &str,
    os: &str,
    platform: &str,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE devices SET name=IF(?='',name,?), os=IF(?='',os,?), platform=IF(?='',platform,?), last_online=NOW() WHERE guid=? AND status<>0")
        .bind(name)
        .bind(name)
        .bind(os)
        .bind(os)
        .bind(platform)
        .bind(platform)
        .bind(guid)
        .execute(&state.pool)
        .await?;
    Ok(())
}

/// Aggregate known reporter/GUID pairs without admission locking. New pairs
/// are serialized through the guard row so concurrent requests cannot exceed
/// either retention cap.
const DEVICE_SIGHTING_PER_REPORTER_LIMIT: i64 = 1_000;
const DEVICE_SIGHTING_TOTAL_LIMIT: i64 = 10_000;
const DEVICE_SIGHTING_CLEANUP_BATCH: i64 = 1_000;

async fn update_existing_sighting<'e, E>(
    executor: E,
    guid: &'e str,
    reporter_ip: &'e str,
    name: &'e str,
    os: &'e str,
    platform: &'e str,
) -> Result<bool, ApiError>
where
    E: sqlx::Executor<'e, Database = sqlx::MySql>,
{
    let updated = sqlx::query(
        "UPDATE device_sightings SET name=IF(?='',name,?), os=IF(?='',os,?),
         platform=IF(?='',platform,?), last_seen=NOW(), count=count+1
         WHERE guid=? AND reporter_ip=?
         AND last_seen >= DATE_SUB(NOW(), INTERVAL ? DAY)",
    )
    .bind(name)
    .bind(name)
    .bind(os)
    .bind(os)
    .bind(platform)
    .bind(platform)
    .bind(guid)
    .bind(reporter_ip)
    .bind(super::DEVICE_SIGHTING_RETENTION_DAYS)
    .execute(executor)
    .await?;
    Ok(updated.rows_affected() > 0)
}

async fn record_pending_sighting(
    state: &AppState,
    guid: &str,
    reporter_ip: &str,
    name: &str,
    os: &str,
    platform: &str,
) -> Result<(), ApiError> {
    if update_existing_sighting(&state.pool, guid, reporter_ip, name, os, platform).await? {
        return Ok(());
    }

    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT id FROM device_sighting_admission_guard WHERE id=1 FOR UPDATE")
        .fetch_one(&mut *tx)
        .await?;
    if update_existing_sighting(&mut *tx, guid, reporter_ip, name, os, platform).await? {
        tx.commit().await?;
        return Ok(());
    }
    // A stale row is not an active aggregate: remove it while holding the
    // admission lock so it must pass the same caps as a brand-new GUID.
    let stale_deleted = sqlx::query(
        "DELETE FROM device_sightings WHERE guid=? AND reporter_ip=?
         AND last_seen < DATE_SUB(NOW(), INTERVAL ? DAY)",
    )
    .bind(guid)
    .bind(reporter_ip)
    .bind(super::DEVICE_SIGHTING_RETENTION_DAYS)
    .execute(&mut *tx)
    .await?;
    let cleanup_limit = DEVICE_SIGHTING_CLEANUP_BATCH - stale_deleted.rows_affected() as i64;
    // Bounded cleanup keeps request cost predictable. Repeated new sightings
    // continue draining expired rows in batches of at most 1,000.
    sqlx::query(
        "DELETE FROM device_sightings WHERE last_seen < DATE_SUB(NOW(), INTERVAL ? DAY)
         ORDER BY last_seen LIMIT ?",
    )
    .bind(super::DEVICE_SIGHTING_RETENTION_DAYS)
    .bind(cleanup_limit)
    .execute(&mut *tx)
    .await?;
    let per_reporter: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM device_sightings WHERE reporter_ip=? AND last_seen >= DATE_SUB(NOW(), INTERVAL ? DAY)",
    )
    .bind(reporter_ip)
    .bind(super::DEVICE_SIGHTING_RETENTION_DAYS)
    .fetch_one(&mut *tx)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM device_sightings")
        .fetch_one(&mut *tx)
        .await?;
    if per_reporter < DEVICE_SIGHTING_PER_REPORTER_LIMIT && total < DEVICE_SIGHTING_TOTAL_LIMIT {
        sqlx::query(
            "INSERT INTO device_sightings (guid, reporter_ip, name, os, platform)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(guid)
        .bind(reporter_ip)
        .bind(name)
        .bind(os)
        .bind(platform)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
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

// ---------- 外掛簽章 / 設備授權開關（stub） ----------
// 錄影上傳見 routes::recordings（POST /api/record）。

/// 外掛簽章。個人版不發行外掛，回成功。
pub async fn plugin_sign(
    State(_state): State<AppState>,
    _auth: AuthUser,
    Json(_body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({})))
}

/// Switch grant（上游 hbbs_http/sync.rs `switch_grant`）：用戶端切換
/// 控制方向前，以裝置 Ed25519 金鑰簽章請求授權，不帶 Bearer token。
/// body `{id, switch_code_verifier, timestamp, signature}`，簽章訊息為
/// `"switch-grant\0{id}\0{verifier}\0{timestamp}"`；回應
/// `{accepted: bool, server_time?: i64}`，時間偏差過大時用戶端會以
/// server_time 重簽重試一次。僅受管設備（managed_devices 有公鑰）能通過
/// 驗證；未知設備、簽章錯誤一律 accepted=false（fail-closed）。
pub async fn switch_grant(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let server_time = time::OffsetDateTime::now_utc().unix_timestamp();
    let denied = Json(json!({ "accepted": false, "server_time": server_time }));
    let (Some(id), Some(verifier), Some(timestamp), Some(signature)) = (
        body["id"].as_str(),
        body["switch_code_verifier"].as_str(),
        body["timestamp"].as_str(),
        body["signature"].as_str(),
    ) else {
        return Ok(denied);
    };
    if id.is_empty()
        || id.chars().count() > 64
        || verifier.len() > 128
        || signature.len() > 128
        || id.contains('\0')
        || verifier.contains('\0')
    {
        return Ok(denied);
    }
    let Ok(ts) = timestamp.parse::<i64>() else {
        return Ok(denied);
    };
    if (server_time - ts).abs() > 300 {
        return Ok(denied);
    }
    let row: Option<(Vec<u8>,)> = sqlx::query_as(
        "SELECT md.public_key FROM managed_devices md
         JOIN devices d ON d.id = md.device_id
         LEFT JOIN users u ON u.id = d.owner_user_id
         WHERE BINARY d.guid = ? AND d.status != 0
           AND (d.owner_user_id IS NULL OR u.status != 0)",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None);
    let Some((public_key,)) = row else {
        return Ok(denied);
    };
    if !verify_switch_grant(&public_key, id, verifier, timestamp, signature) {
        return Ok(denied);
    }
    // 重放防護：同一簽章在時間窗內只接受一次（記憶體快取，過期清理）。
    {
        let mut seen = state
            .switch_grant_seen
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        seen.retain(|_, expiry| *expiry > server_time);
        if seen.insert(signature.to_owned(), ts + 300).is_some() {
            return Ok(denied);
        }
    }
    Ok(Json(
        json!({ "accepted": true, "server_time": server_time }),
    ))
}

fn verify_switch_grant(
    public_key: &[u8],
    id: &str,
    verifier: &str,
    timestamp: &str,
    signature_b64: &str,
) -> bool {
    use base64::Engine;
    let Ok(key_bytes) = <[u8; 32]>::try_from(public_key) else {
        return false;
    };
    let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&key_bytes) else {
        return false;
    };
    let Ok(sig_bytes) = base64::engine::general_purpose::STANDARD.decode(signature_b64) else {
        return false;
    };
    let Ok(sig) = ed25519_dalek::Signature::from_slice(&sig_bytes) else {
        return false;
    };
    let message = format!("switch-grant\0{id}\0{verifier}\0{timestamp}");
    key.verify_strict(message.as_bytes(), &sig).is_ok()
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
    if let Some(token) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| token.starts_with("rdm-"))
    {
        return super::managed::enroll(&state, token, &body).await;
    }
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
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO devices (guid, name, owner_user_id, platform, last_online, note, status)
         VALUES (?, ?, ?, 'deploy', NOW(), ?, 1)",
    )
    .bind(&guid)
    .bind(&name)
    .bind(session.sub)
    .bind(note)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM device_sightings WHERE guid = ?")
        .bind(&guid)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let _ = apply_deployment_preset(&state, session.sub, &guid, &preset).await;

    Ok(Json(json!({ "result": "OK" })))
}

// ---------- 審計上傳 ----------

pub async fn audit_conn(
    State(state): State<AppState>,
    ClientIp(reporter_ip): ClientIp,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "conn", &body, &reporter_ip).await?;
    Ok(StatusCode::OK)
}

pub async fn audit_file(
    State(state): State<AppState>,
    ClientIp(reporter_ip): ClientIp,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "file", &body, &reporter_ip).await?;
    Ok(StatusCode::OK)
}

pub async fn audit_alarm(
    State(state): State<AppState>,
    ClientIp(reporter_ip): ClientIp,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "alarm", &body, &reporter_ip).await?;
    Ok(StatusCode::OK)
}

pub async fn audit_console(
    State(state): State<AppState>,
    ClientIp(reporter_ip): ClientIp,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    insert_audit(&state, "console", &body, &reporter_ip).await?;
    Ok(StatusCode::OK)
}

#[derive(Default, Deserialize)]
pub struct AuditActiveQuery {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub conn_type: Option<i64>,
}

/// GET /api/audit/conn/active（上游 model.dart `_queryAuditGuid`）：
/// 主控端連線後以對端 id + session_id 查該連線審計列的 guid，
/// 回應為 JSON 字串字面值（如 `"\"uuid\""`），查無回 404
/// （用戶端非 200 立即停止重試）。需登入（Bearer）。
pub async fn audit_conn_active(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(query): Query<AuditActiveQuery>,
) -> Result<Json<Value>, ApiError> {
    // 上游 session_id 為完整 u64 隨機值（client.rs rand::random），
    // 超出 i64 範圍者以字串比對 detail 內的 JSON 數字。
    let session_id: u64 = query
        .session_id
        .parse()
        .map_err(|_| ApiError::bad_request("session_id 無效"))?;
    let session_id = session_id.to_string();
    if query.id.is_empty() || query.id.chars().count() > 64 {
        return Err(ApiError::bad_request("id 無效"));
    }
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT guid FROM audit_logs
         WHERE kind = 'conn' AND target_device = ? AND session_id = ?
           AND guid IS NOT NULL
           AND created_at > UTC_TIMESTAMP() - INTERVAL 7 DAY
         ORDER BY id DESC LIMIT 1",
    )
    .bind(&query.id)
    .bind(session_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some((guid,)) => Ok(Json(json!(guid))),
        None => Err(ApiError::not_found("audit not found")),
    }
}

#[derive(Deserialize)]
pub struct AuditNoteRequest {
    #[serde(default)]
    pub guid: String,
    #[serde(default)]
    pub note: String,
}

/// PUT /api/audit（上游 dialog.dart `updateAuditNoteByGuid`）：
/// 連線結束後主控端以 guid 更新備註。需登入；guid 為不可猜測的
/// UUID 且只能經 conn/active（需登入 + session_id）取得，視為能力憑證，
/// 故不另限目標設備擁有者（主控端通常不是被控端擁有者）。
pub async fn audit_update_note(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<AuditNoteRequest>,
) -> Result<StatusCode, ApiError> {
    if body.guid.is_empty() || body.guid.chars().count() > 36 {
        return Err(ApiError::bad_request("guid 無效"));
    }
    let note: String = body.note.chars().take(500).collect();
    // 僅允許更新近期連線的備註，縮小 guid 洩漏後的竄改窗。
    let result = sqlx::query(
        "UPDATE audit_logs SET note = ? WHERE guid = ? AND kind = 'conn'
         AND created_at > UTC_TIMESTAMP() - INTERVAL 7 DAY",
    )
    .bind(&note)
    .bind(&body.guid)
    .execute(&state.pool)
    .await?;
    if result.rows_affected() == 0 {
        // MySQL 預設 rows_affected 只算實際變更列；備註相同時為 0，
        // 需再確認列是否存在，避免誤回 404。
        let exists: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM audit_logs WHERE guid = ? AND kind = 'conn'
             AND created_at > UTC_TIMESTAMP() - INTERVAL 7 DAY",
        )
        .bind(&body.guid)
        .fetch_optional(&state.pool)
        .await?;
        if exists.is_none() {
            return Err(ApiError::not_found("audit not found"));
        }
    }
    super::log_console(
        &state.pool,
        auth.0.sub,
        "audit_note_update",
        &format!("更新連線審計備註 {}", body.guid),
    )
    .await;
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
/// 需要 client-bundle:generate 權限；輸出的主機摘要寫入審計，不記錄公開金鑰。
pub async fn client_config(
    State(state): State<AppState>,
    user: super::ConsoleUser,
    Query(query): Query<ClientConfigQuery>,
) -> Result<axum::response::Response, ApiError> {
    let _ = super::require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "client-bundle:generate",
    )
    .await?;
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

    let row = sqlx::query_as::<_, (String, DatabaseDateTime)>(
        "SELECT data, updated_at FROM peers WHERE ab_id = ? ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(ab.id)
    .fetch_optional(&state.pool)
    .await?;

    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    Ok(match row {
        Some((data, updated_at)) => (data, updated_at.unix_timestamp()),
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
        "SELECT * FROM address_books WHERE owner_user_id = ? AND NOT is_named_shared ORDER BY id LIMIT 1",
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
        "SELECT * FROM address_books WHERE owner_user_id = ? AND NOT is_named_shared ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::from)
}

/// 登入時登記設備（upsert）。
async fn register_device(state: &AppState, user: &User, body: &LoginRequest, reporter_ip: &str) {
    let guid = if body.id.is_empty() {
        body.uuid.clone()
    } else {
        body.id.clone()
    };
    if guid.is_empty() {
        return;
    }
    if guid.len() > 64
        || !guid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        || body.uuid.len() > 128
        || body.uuid.chars().any(char::is_control)
    {
        return;
    }
    let Ok(mut tx) = state.pool.begin().await else {
        return;
    };
    let device_info = body.deviceInfo.clone().unwrap_or(json!({}));
    let os = device_info["os"].as_str().unwrap_or("").to_string();
    let platform = device_info["type"].as_str().unwrap_or("client").to_string();
    let name = device_info["name"].as_str().unwrap_or(&guid).to_string();

    // 鎖定設備列，讓登入登記與部署票證／受管簽章註冊依序寫入。
    if sqlx::query(
        "INSERT INTO devices (guid, name, owner_user_id, os, platform, last_online, status)
         VALUES (?, ?, ?, ?, ?, NOW(), 1)
         ON DUPLICATE KEY UPDATE guid = guid",
    )
    .bind(&guid)
    .bind(&name)
    .bind(user.id)
    .bind(&os)
    .bind(&platform)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return;
    }
    let Ok(existing_uuid): Result<Option<Option<String>>, _> =
        sqlx::query_scalar("SELECT device_uuid FROM devices WHERE guid=?")
            .bind(&guid)
            .fetch_optional(&mut *tx)
            .await
    else {
        return;
    };
    let uuid_matches = existing_uuid
        .as_ref()
        .and_then(|v| v.as_deref())
        .is_none_or(|bound| body.uuid.is_empty() || bound == body.uuid);
    let Ok(owner): Result<Option<Option<i64>>, _> =
        sqlx::query_scalar("SELECT owner_user_id FROM devices WHERE guid=?")
            .bind(&guid)
            .fetch_optional(&mut *tx)
            .await
    else {
        return;
    };
    let owner_ok = owner.flatten().is_none_or(|owner| owner == user.id);
    if !uuid_matches || !owner_ok {
        let reporter_ip = if reporter_ip == "0.0.0.0" {
            ""
        } else {
            reporter_ip
        };
        let _ = sqlx::query("INSERT INTO audit_logs (kind, action, detail, reporter_ip, trust_level) VALUES ('alarm', ?, ?, ?, 'quarantined')")
            .bind(if owner_ok { "device_uuid_mismatch" } else { "device_owner_takeover_blocked" })
            .bind(format!("guid={guid}; login ownership/binding conflict" ))
            .bind(reporter_ip).execute(&mut *tx).await;
        if !owner_ok {
            let _ = sqlx::query("INSERT INTO audit_logs (user_id, kind, action, detail, reporter_ip, trust_level) VALUES (?, 'console', 'device_owner_takeover_blocked', ?, ?, 'quarantined')")
                .bind(user.id)
                .bind(format!("登入設備 {guid} 的 owner 不符，已拒絕變更"))
                .bind(reporter_ip)
                .execute(&mut *tx)
                .await;
        }
        let _ = tx.commit().await;
        return;
    }
    let update = sqlx::query(
        "UPDATE devices d
         LEFT JOIN managed_devices md ON md.device_id = d.id
         LEFT JOIN managed_enrollments me ON me.device_id = d.id AND me.expires_at > UTC_TIMESTAMP()
         SET d.name = ?, d.owner_user_id = IF(d.owner_user_id IS NULL, ?, d.owner_user_id), d.os = ?, d.platform = ?, d.last_online = NOW(),
             d.device_uuid = IF(d.device_uuid IS NULL AND ? <> '', ?, d.device_uuid),
             d.uuid_bound_at = IF(d.uuid_bound_at IS NULL AND ? <> '', NOW(), d.uuid_bound_at)
         WHERE d.guid = ? AND d.status <> 0
           AND (d.owner_user_id IS NULL OR d.owner_user_id = ?)
           AND ((md.device_id IS NULL AND me.device_id IS NULL) OR d.owner_user_id = ?)",
    )
    .bind(&name)
    .bind(user.id)
    .bind(&os)
    .bind(&platform)
    .bind(&body.uuid)
    .bind(&body.uuid)
    .bind(&body.uuid)
    .bind(&guid)
    .bind(user.id)
    .bind(user.id)
    .execute(&mut *tx)
    .await;
    if update.is_ok() {
        // MySQL may report zero changed rows even when UPDATE matched an
        // eligible device (e.g. same metadata within the same second). Decide
        // promotion from the trust/ownership predicates, not rows_affected.
        let registered: Result<bool, _> = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM devices d
                LEFT JOIN managed_devices md ON md.device_id = d.id
                LEFT JOIN managed_enrollments me ON me.device_id = d.id AND me.expires_at > UTC_TIMESTAMP()
                WHERE d.guid = ? AND d.status <> 0
                  AND (d.owner_user_id IS NULL OR d.owner_user_id = ?)
                  AND ((md.device_id IS NULL AND me.device_id IS NULL) OR d.owner_user_id = ?)
            )",
        )
        .bind(&guid)
        .bind(user.id)
        .bind(user.id)
        .fetch_one(&mut *tx)
        .await;
        if registered.unwrap_or(false) {
            let _ = sqlx::query("DELETE FROM device_sightings WHERE guid = ?")
                .bind(&guid)
                .execute(&mut *tx)
                .await;
        }
        let _ = tx.commit().await;
    }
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
async fn insert_audit(
    state: &AppState,
    kind: &str,
    body: &Value,
    reporter_ip: &str,
) -> Result<(), ApiError> {
    let reported_uuid = body.get("uuid").and_then(Value::as_str).unwrap_or("");
    if reported_uuid.len() > 128 || reported_uuid.chars().any(char::is_control) {
        return Err(ApiError::bad_request("設備 UUID 格式無效"));
    }
    let target = audit_id(client_guid(body));
    if !reported_uuid.is_empty() {
        if let Some(guid) = target.as_deref() {
            let bound: Option<Option<String>> =
                sqlx::query_scalar("SELECT device_uuid FROM devices WHERE guid = ?")
                    .bind(guid)
                    .fetch_optional(&state.pool)
                    .await?;
            if bound.flatten().is_some_and(|bound| bound != reported_uuid) {
                let device: Option<(i64, Option<i64>, String)> =
                    sqlx::query_as("SELECT id, owner_user_id, name FROM devices WHERE guid = ?")
                        .bind(guid)
                        .fetch_optional(&state.pool)
                        .await?;
                let (device_id, owner_id, device_name) = device
                    .map(|(id, owner, name)| (Some(id), owner, Some(name)))
                    .unwrap_or((None, None, None));
                let action = body
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("client_upload");
                let detail: String = body.to_string().chars().take(4000).collect();
                let reporter_ip = if reporter_ip == "0.0.0.0" {
                    ""
                } else {
                    reporter_ip
                };
                sqlx::query(
                    "INSERT INTO audit_logs (guid,user_id,device_id,kind,action,detail,target_device,device_name_snapshot,target_owner_id,reporter_ip,trust_level)
                     VALUES (?,?,?,?,?,?,?,?,?,?, 'quarantined')",
                )
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(owner_id)
                .bind(device_id)
                .bind("alarm")
                .bind("device_uuid_mismatch")
                .bind(format!("event_action={}; {detail}", action.chars().take(64).collect::<String>()))
                .bind(guid)
                .bind(device_name)
                .bind(owner_id)
                .bind(reporter_ip)
                .execute(&state.pool)
                .await?;
                return Ok(());
            }
        }
    }
    // 主控端備註形狀（ui_session_interface.rs）：POST /api/audit/conn
    // body {id: 對端 id, session_id, note}，無 nonce/action/peer。
    // 這不是新事件，而是把備註寫到該連線既有的審計列。
    if kind == "conn"
        && body.get("nonce").is_none()
        && body.get("action").is_none()
        && body.get("peer").is_none()
    {
        if let (Some(id), Some(session_id), Some(note)) = (
            body.get("id").and_then(Value::as_str),
            body.get("session_id").and_then(Value::as_u64),
            body.get("note").and_then(Value::as_str),
        ) {
            let note: String = note.chars().take(500).collect();
            let _ = sqlx::query(
                "UPDATE audit_logs SET note = ?
                 WHERE kind = 'conn' AND target_device = ? AND session_id = ?
                   AND created_at > UTC_TIMESTAMP() - INTERVAL 7 DAY
                 ORDER BY id DESC LIMIT 1",
            )
            .bind(&note)
            .bind(id)
            .bind(session_id.to_string())
            .execute(&state.pool)
            .await;
            return Ok(());
        }
    }
    // RustDesk 在被控端背景服務上傳審計事件，這類請求不帶帳號 JWT。
    // 以事件內的本機 RustDesk ID 對應已登記設備與擁有者。
    let device = if let Some(guid) = target.as_deref() {
        sqlx::query_as::<_, (i64, Option<i64>, String)>(
            "SELECT id, owner_user_id, name FROM devices WHERE guid = ?",
        )
        .bind(guid)
        .fetch_optional(&state.pool)
        .await?
    } else {
        None
    };
    let (device_id, user_id, target_name) = device
        .map(|(device_id, user_id, name)| (Some(device_id), user_id, Some(name)))
        .unwrap_or((None, None, None));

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
    let source_device = audit_id(
        body.get("peer_id")
            .and_then(Value::as_str)
            .or_else(|| body.pointer("/peer/0").and_then(Value::as_str)),
    );
    // `ip` is a client-reported source address and is not authoritative. Keep
    // the transport-derived reporter address in its own server-controlled field.
    let source_ip = body
        .get("ip")
        .and_then(Value::as_str)
        .and_then(|value| value.parse::<std::net::IpAddr>().ok())
        .map(|ip| ip.to_string());
    let primary_auth = body
        .get("primary_auth")
        .and_then(Value::as_i64)
        .filter(|value| (1..=4).contains(value))
        .map(|value| value as i16);
    let two_factor = body
        .get("two_factor")
        .and_then(Value::as_i64)
        .filter(|value| (1..=2).contains(value))
        .map(|value| value as i16);
    let connection_state = if kind == "conn" {
        match action.as_str() {
            "new" => Some("pending"),
            "close" => Some("ended"),
            _ if source_device.is_some() => Some("authorized"),
            _ => None,
        }
    } else {
        None
    };
    let session_id = body
        .get("session_id")
        .and_then(Value::as_u64)
        .map(|v| v.to_string());
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO audit_logs (guid, session_id, user_id, device_id, kind, action, detail, nonce, note,
                                 source_device, target_device, device_name_snapshot, target_owner_id,
                                 source_ip, reporter_ip, trust_level, primary_auth, two_factor, connection_state)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'unverified', ?, ?, ?)
         ON DUPLICATE KEY UPDATE nonce = VALUES(nonce), note = COALESCE(VALUES(note), note)",
    )
    .bind(&guid)
    .bind(&session_id)
    .bind(user_id).bind(device_id).bind(kind).bind(&action).bind(&detail).bind(nonce).bind(note)
    .bind(source_device).bind(target).bind(target_name).bind(user_id).bind(source_ip)
    .bind(reporter_ip)
    .bind(primary_auth).bind(two_factor).bind(connection_state)
    .execute(&state.pool).await?;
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

fn audit_id(value: Option<&str>) -> Option<String> {
    value
        .filter(|value| !value.is_empty() && value.chars().count() <= 64)
        .map(str::to_owned)
}

/// 檢查 IP 是否在白名單內。白名單為逗號分隔的 IP 或 CIDR。
pub(crate) fn ip_allowed(ip: &str, whitelist: &str) -> bool {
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

pub(crate) fn login_ip_allowed(ip: &str, whitelist: Option<&str>) -> bool {
    whitelist.is_none_or(|list| list.trim().is_empty() || ip_allowed(ip, list))
}

pub(crate) async fn require_login_ip(
    state: &AppState,
    user: &User,
    ip: &str,
) -> Result<(), ApiError> {
    if login_ip_allowed(ip, user.ip_whitelist.as_deref()) {
        return Ok(());
    }
    Err(deny_login_ip(state, user, ip).await)
}

pub(crate) async fn deny_login_ip(state: &AppState, user: &User, ip: &str) -> ApiError {
    let _ = sqlx::query(
        "INSERT INTO audit_logs (kind, action, detail) VALUES ('alarm', 'ip_whitelist', ?)",
    )
    .bind(format!(
        "Login from {} denied for user '{}' (not in whitelist)",
        ip, user.name
    ))
    .execute(&state.pool)
    .await;
    ApiError::forbidden("IP not in whitelist")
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
            return sqlx::query(
                "UPDATE tfa_backup_codes SET used = TRUE WHERE id = ? AND NOT used",
            )
            .bind(id)
            .execute(&state.pool)
            .await
            .is_ok_and(|result| result.rows_affected() == 1);
        }
    }
    false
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

    // A-L4：失敗登入審計灌水節流——同一帳號 1 分鐘內已有 20 筆失敗紀錄
    // 時不再寫入（鎖定閾值預設 10 次／5 分鐘，20 筆已足夠觸發鎖定與警示；
    // 超過部分只計數不寫列，避免未登入者灌爆 audit_logs）。
    // 殘留風險：攻擊者輪換不同使用者名稱仍可寫入（每個名稱各 20 筆／分鐘），
    // 完整緩解需全域速率限制或獨立計數表，見 CONSOLIDATED-FIXES.md。
    let failed_before: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs
         WHERE kind = 'conn' AND action = 'login_failed'
           AND detail = ? AND created_at > NOW() - INTERVAL 1 MINUTE",
    )
    .bind(format!("username={}", username))
    .fetch_one(&state.pool)
    .await
    .unwrap_or((0,));
    if failed_before.0 < 20 {
        let _ = sqlx::query(
            "INSERT INTO audit_logs (kind, action, detail) VALUES ('conn', 'login_failed', ?)",
        )
        .bind(format!("username={}", username))
        .execute(&state.pool)
        .await;
    }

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

/// SAML state（RelayState → 發出的 AuthnRequest ID，防 CSRF 與重放）。
/// A-C1：InResponseTo 檢查需要知道當初發出的 AuthnRequest ID，故 state 須同時
/// 存 request ID，而非只有時間戳。
struct SamlState {
    created: i64,
    request_id: String,
}

fn saml_states() -> &'static std::sync::Mutex<std::collections::HashMap<String, SamlState>> {
    static S: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, SamlState>>> =
        std::sync::OnceLock::new();
    S.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 產生 SAML AuthnRequest XML，回傳 (AuthnRequest ID, base64 編碼 XML)。
/// 最小可運作的 AuthnRequest；多數 IdP 接受此格式。
fn build_authn_request(entity_id: &str, acs_url: &str) -> (String, String) {
    let id = format!("id-{}", super::oidc_login::secret());
    let now = crate::datetime::utc_seconds();
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<samlp:AuthnRequest xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol"
  ID="{id}" Version="2.0" IssueInstant="{now}" ProtocolBinding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST"
  AssertionConsumerServiceURL="{acs_url}">
  <saml:Issuer xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion">{entity_id}</saml:Issuer>
</samlp:AuthnRequest>"#
    );
    use base64::Engine;
    (
        id,
        base64::engine::general_purpose::STANDARD.encode(xml.as_bytes()),
    )
}

/// SSO JIT 允許清單設定（A-M5）：預設 false，即預設需預先建立帳號／綁定，
/// IdP 斷言不得自動建立新帳號。管理員明確開啟 `sso_jit_enabled` 才允許
/// OIDC/SAML/LDAP 首次登入自動建帳號。
pub async fn sso_jit_enabled(pool: &sqlx::MySqlPool) -> bool {
    crate::routes::admin_settings::get_setting(pool, "sso_jit_enabled")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false)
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
    let (request_id, request) = build_authn_request(&saml.entity_id, &acs_url);
    // 清理過期 state
    saml_states()
        .lock()
        .unwrap()
        .retain(|_, state| time::OffsetDateTime::now_utc().unix_timestamp() - state.created <= 600);
    let relay = super::oidc_login::secret();
    saml_states().lock().unwrap().insert(
        relay.clone(),
        SamlState {
            created: time::OffsetDateTime::now_utc().unix_timestamp(),
            request_id,
        },
    );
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
    ClientIp(ip): ClientIp,
    axum::Form(form): axum::Form<SamlAcsForm>,
) -> Result<Html<String>, ApiError> {
    let saml = crate::routes::admin_saml::SamlFull::load(&state.pool).await;
    if !saml.is_configured() {
        return Err(ApiError::bad_request("SAML 尚未設定"));
    }
    let relay = form.relay_state.clone();
    let request_id = {
        let mut states = saml_states().lock().unwrap();
        if relay.is_empty() {
            return Err(ApiError::bad_request("RelayState 不符（可能為 CSRF）"));
        }
        match states.remove(&relay) {
            Some(state) => state.request_id,
            None => return Err(ApiError::bad_request("RelayState 不符（可能為 CSRF）")),
        }
    };
    if form.saml_response.is_empty() {
        return Err(ApiError::bad_request("缺少 SAMLResponse"));
    }
    // base64 解碼 SAMLResponse
    use base64::Engine;
    let xml_bytes = base64::engine::general_purpose::STANDARD
        .decode(&form.saml_response)
        .map_err(|_| ApiError::bad_request("SAMLResponse 解碼失敗"))?;
    let xml =
        String::from_utf8(xml_bytes).map_err(|_| ApiError::bad_request("SAMLResponse 非 UTF-8"))?;

    // 驗簽：用 IdP cert 驗證 Response/Assertion 的 XMLDSig 簽章。
    // 安全關鍵：未驗簽的 SAML Response 可偽造登入任一帳號。
    // 回傳被 digest 驗證的 Assertion 元素 ID，供後續解析只信任該元素。
    let verified_id = match verify_saml_signature(&xml, &saml.cert) {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!("SAML 簽章驗證失敗: {e}");
            return Err(ApiError::bad_request("SAML 簽章驗證失敗，拒絕登入"));
        }
    };

    // 解析 NameID、email attribute 與驗證用中繼資料。
    // 安全關鍵：只從「被 digest 驗證的 Assertion」取值，避免 signature wrapping
    // 攻擊——攻擊者可在合法已簽章 Assertion 前後插入未簽章的偽造 Assertion，
    // 若解析整份文件會取到偽造內容而冒用他人身分。
    let parsed = parse_saml_assertion(&xml, &verified_id);
    let email = parsed.email.trim().to_string();
    let nameid = parsed.nameid.trim().to_string();
    if email.is_empty() && nameid.is_empty() {
        return Err(ApiError::bad_request(
            "SAML Assertion 未含 NameID 或 email，無法登入",
        ));
    }

    // A-C1：驗證 Conditions/NotOnOrAfter/Audience/Issuer/Destination/
    // InResponseTo，並以 saml_used_assertions 做 Assertion ID 一次性去重
    // （防重放）。任一項不符即拒絕登入。
    let acs_url = if saml.acs_url.is_empty() {
        std::env::var("SAML_REDIRECT_URI").unwrap_or_else(|_| state.cfg.saml_redirect_uri.clone())
    } else {
        saml.acs_url.clone()
    };
    validate_saml_meta(&parsed.meta, &saml, &request_id, &acs_url)?;
    check_saml_assertion_replay(
        &state.pool,
        &verified_id,
        parsed.meta.subject_not_on_or_after,
    )
    .await?;

    // A-C2：依 SAML 綁定（saml_accounts）認人，不再僅憑 email 認管理員。
    // 未綁定的管理員帳號一律拒絕；未綁定的一般帳號以 email 連結（需
    // email_verified 且 email 全表唯一）；無既有帳號時依 JIT 設定決定
    // 是否自動建立（預設需管理員先建帳號）。
    let user: User = resolve_saml_user(&state, &saml, &nameid, &email).await?;
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }
    require_login_ip(&state, &user, &ip).await?;
    // A-C2：SAML 登入也要走 2FA。已啟用 TOTP 者先發 5 分鐘續接挑戰，
    // 前端以 /api/login 續接（type=email_code + secret + tfaCode）完成登入；
    // 強制 2FA 但尚未啟用者直接拒絕（與密碼登入一致）。
    if tfa_enforced(&state).await && !user.tfa_enabled {
        return Err(ApiError::forbidden(
            "Two-factor authentication required, please enable 2FA first",
        ));
    }
    if user.tfa_enabled {
        return issue_saml_mfa_challenge(&state, &user).await;
    }
    // R3-A1（N7 的 SAML 缺口）：SAML 斷言本身就是數秒前在 IdP 完成的新鮮
    // 驗證（Conditions NotOnOrAfter 已驗證），直接登入時發放 5 分鐘
    // sso_reauth_until，使 SAML-only（無本地密碼、未啟用 TOTP）使用者能
    // 以此窗口做 step-up（啟用/停用 TOTP），與 OIDC 登入發 now+300 相同。
    // 否則 admin_me 的 SSO-only 例外對 SAML 使用者永遠不成立。
    let token = crate::auth::sign_session(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        crate::auth::JWT_TTL_SECS,
        Some(time::OffsetDateTime::now_utc().unix_timestamp() + 300),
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

/// IdP 以標準欄位名 `SAMLResponse`／`RelayState` POST 回呼；
/// 舊版誤用 snake_case 導致標準 IdP 回呼一律被拒。保留舊名為 alias，
/// 相容任何已依舊名設定的自訂整合。
#[derive(serde::Deserialize)]
pub struct SamlAcsForm {
    #[serde(default, rename = "SAMLResponse", alias = "saml_response")]
    pub saml_response: String,
    #[serde(default, rename = "RelayState", alias = "relay_state")]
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
    // A-C2：SAML 斷言的 email 未經本系統驗證，不得逕行標為已驗證
    // （舊版以 !email.is_empty() 直接設 true，攻擊者可藉自架 IdP
    // 冒用他人 email 取得已驗證身分）。
    sqlx::query(
        "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status, email_verified)
         VALUES (?, ?, '', ?, ?, FALSE, 1, FALSE)",
    )
    .bind(&guid)
    .bind(if name.is_empty() { email } else { name })
    .bind(email)
    .bind(&display)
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
/// SAML Assertion 驗證用中繼資料（A-C1）。
#[derive(Default)]
struct SamlMeta {
    /// Response 根元素的 InResponseTo（須等於發出的 AuthnRequest ID）
    response_in_response_to: Option<String>,
    /// Response 根元素的 Destination（須等於 ACS URL）
    destination: Option<String>,
    /// Response 層 Issuer（若有，須等於 IdP entityID）
    response_issuer: String,
    /// 被驗證 Assertion 的 Issuer（須等於 IdP entityID）
    assertion_issuer: String,
    /// Conditions NotBefore（可選）
    not_before: Option<i64>,
    /// Conditions NotOnOrAfter（必填）
    not_on_or_after: Option<i64>,
    /// Audience 列表（須含 SP entity_id）
    audiences: Vec<String>,
    /// SubjectConfirmationData NotOnOrAfter（必填）
    subject_not_on_or_after: Option<i64>,
    /// SubjectConfirmationData InResponseTo（若有，須等於 AuthnRequest ID）
    subject_in_response_to: Option<String>,
    /// SubjectConfirmationData Recipient（若有，須等於 ACS URL）
    recipient: Option<String>,
}

struct SamlParsed {
    nameid: String,
    email: String,
    meta: SamlMeta,
}

/// 解析 SAML 時間戳（RFC 3339，如 2026-12-13T03:00:00Z，含小數秒亦可）。
fn parse_saml_time(value: &str) -> Option<i64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(|dt| dt.unix_timestamp())
        .or_else(|| {
            // 寬容：無時區後綴者視為 UTC。
            time::PrimitiveDateTime::parse(
                value,
                &time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
            )
            .ok()
            .map(|dt| dt.assume_utc().unix_timestamp())
        })
}

fn parse_saml_assertion(xml: &str, only_element_id: &str) -> SamlParsed {
    use quick_xml::events::Event;
    use quick_xml::Reader;
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut nameid = String::new();
    let mut email = String::new();
    let mut meta = SamlMeta::default();
    let mut in_nameid = false;
    let mut in_attr_email = false;
    let mut in_issuer = false;
    // review2-A N12：Issuer 文字歸屬必須在 Start 事件當下按 in_target 判定
    // 並鎖定，不可在 Text 事件時再讀當下的 in_target（in_target 可能在
    // Assertion 關閉後仍殘留，導致未驗證 Assertion 內的 Issuer 文字被拼進
    // response_issuer，或反之）。
    let mut issuer_in_target = false;
    let mut in_audience = false;
    let mut audience_buf = String::new();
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
                if depth == 0 && name_str.ends_with("Response") {
                    // Response 根元素屬性：Destination / InResponseTo
                    for attr in e.attributes().flatten() {
                        let key = attr.key.as_ref();
                        let val = attr.value.as_ref().to_string();
                        if key.ends_with("Destination") {
                            meta.destination = Some(val);
                        } else if key.ends_with("InResponseTo") {
                            meta.response_in_response_to = Some(val);
                        }
                    }
                }
                if !in_target && element_has_id(&e, only_element_id) {
                    in_target = true;
                    target_depth = depth;
                }
                if in_target {
                    // Assertion 內：Conditions / SubjectConfirmationData 屬性
                    if name_str.ends_with("Conditions") {
                        for attr in e.attributes().flatten() {
                            let key = attr.key.as_ref();
                            let val = attr.value.as_ref().to_string();
                            if key.ends_with("NotBefore") {
                                meta.not_before = parse_saml_time(&val);
                            } else if key.ends_with("NotOnOrAfter") {
                                meta.not_on_or_after = parse_saml_time(&val);
                            }
                        }
                    } else if name_str.ends_with("SubjectConfirmationData") {
                        for attr in e.attributes().flatten() {
                            let key = attr.key.as_ref();
                            let val = attr.value.as_ref().to_string();
                            if key.ends_with("NotOnOrAfter") {
                                meta.subject_not_on_or_after = parse_saml_time(&val);
                            } else if key.ends_with("InResponseTo") {
                                meta.subject_in_response_to = Some(val);
                            } else if key.ends_with("Recipient") {
                                meta.recipient = Some(val);
                            }
                        }
                    }
                }
                depth += 1;
                if name_str.ends_with("NameID") && in_target {
                    in_nameid = true;
                } else if name_str.ends_with("Issuer") {
                    // Assertion 內的 Issuer 歸 assertion_issuer；Response 層的歸 response_issuer。
                    // 歸屬在 Start 當下鎖定（見 issuer_in_target）。
                    in_issuer = true;
                    issuer_in_target = in_target;
                } else if name_str.ends_with("Audience") && in_target {
                    in_audience = true;
                } else if name_str.ends_with("Attribute") && in_target {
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
            Ok(Event::Empty(e)) => {
                // 自閉合元素（如 <AudienceRestriction/> 無文字內容）：屬性仍需處理。
                // Conditions/SubjectConfirmationData 常為 Start 事件；此處僅處理
                // 自閉合的同類元素以防遺漏。
                let name = e.name();
                let name_str = name.as_ref();
                if in_target {
                    if name_str.ends_with("Conditions") {
                        for attr in e.attributes().flatten() {
                            let key = attr.key.as_ref();
                            let val = attr.value.as_ref().to_string();
                            if key.ends_with("NotBefore") {
                                meta.not_before = parse_saml_time(&val);
                            } else if key.ends_with("NotOnOrAfter") {
                                meta.not_on_or_after = parse_saml_time(&val);
                            }
                        }
                    } else if name_str.ends_with("SubjectConfirmationData") {
                        for attr in e.attributes().flatten() {
                            let key = attr.key.as_ref();
                            let val = attr.value.as_ref().to_string();
                            if key.ends_with("NotOnOrAfter") {
                                meta.subject_not_on_or_after = parse_saml_time(&val);
                            } else if key.ends_with("InResponseTo") {
                                meta.subject_in_response_to = Some(val);
                            } else if key.ends_with("Recipient") {
                                meta.recipient = Some(val);
                            }
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name();
                let name_str = name.as_ref();
                // review2-A N12：End 事件到達時 depth 仍含即將關閉的元素
                // （Start 時已 +1），故目標元素關閉的條件是 depth ==
                // target_depth + 1；舊版 `depth == target_depth` 永遠不成立，
                // in_target 在 Assertion 關閉後仍殘留，後續 Issuer 文字會被
                // 誤歸為 Assertion 層。
                if in_target && depth == target_depth + 1 {
                    in_target = false;
                }
                depth = depth.saturating_sub(1);
                if name_str.ends_with("NameID") {
                    in_nameid = false;
                } else if name_str.ends_with("Issuer") {
                    in_issuer = false;
                } else if name_str.ends_with("Audience") {
                    in_audience = false;
                    if !audience_buf.is_empty() {
                        meta.audiences.push(std::mem::take(&mut audience_buf));
                    }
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
                if in_issuer {
                    if issuer_in_target {
                        meta.assertion_issuer.push_str(&text);
                    } else {
                        meta.response_issuer.push_str(&text);
                    }
                }
                if in_target && in_audience {
                    audience_buf.push_str(&text);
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
                if in_issuer {
                    if issuer_in_target {
                        meta.assertion_issuer.push_str(&resolved);
                    } else {
                        meta.response_issuer.push_str(&resolved);
                    }
                }
                if in_target && in_audience {
                    audience_buf.push_str(&resolved);
                }
            }
            _ => {}
        }
        buf.clear();
    }
    SamlParsed {
        nameid,
        email,
        meta,
    }
}

/// A-C1：驗證 SAML Response/Assertion 的中繼資料。時鐘容差 300 秒。
/// 檢查順序：InResponseTo → Issuer → Destination → Conditions 時間窗 →
/// Audience → SubjectConfirmation 時間窗/Recipient。
fn validate_saml_meta(
    meta: &SamlMeta,
    saml: &crate::routes::admin_saml::SamlFull,
    request_id: &str,
    acs_url: &str,
) -> Result<(), ApiError> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    const SKEW: i64 = 300;
    let reject = |msg: &str| ApiError::bad_request(format!("SAML 驗證失敗：{msg}"));
    // InResponseTo：必須等於本次發出的 AuthnRequest ID（防 IdP-initiated /
    // 偷來的 Response 重放）。Response 層缺失即拒絕。
    match meta.response_in_response_to.as_deref() {
        Some(v) if v == request_id => {}
        _ => return Err(reject("InResponseTo 與本次登入請求不符")),
    }
    if let Some(v) = meta.subject_in_response_to.as_deref() {
        if v != request_id {
            return Err(reject("SubjectConfirmation InResponseTo 不符"));
        }
    }
    // Issuer：須等於設定的 IdP entityID。未設定時降級為僅要求非空
    // （管理員應補設 saml_idp_entity_id；見 admin_saml::set_saml_config
    // 的 metadata 自動填入）。
    let expected_issuer = saml.idp_entity_id.trim();
    if expected_issuer.is_empty() {
        tracing::warn!("SAML IdP entityID 未設定，Issuer 僅做非空檢查（降級模式）");
        if meta.assertion_issuer.trim().is_empty() {
            return Err(reject("Assertion Issuer 缺失"));
        }
    } else {
        if meta.assertion_issuer.trim() != expected_issuer {
            return Err(reject("Assertion Issuer 與設定的 IdP 不符"));
        }
        if !meta.response_issuer.trim().is_empty() && meta.response_issuer.trim() != expected_issuer
        {
            return Err(reject("Response Issuer 與設定的 IdP 不符"));
        }
    }
    // Destination：必填且須等於本 ACS URL（review2-A N12：缺失時不再放行；
    // IdP 必須提供，否則無法確認此 Response 是發給本 ACS 的）。
    match meta.destination.as_deref() {
        Some(dest) if dest == acs_url => {}
        _ => return Err(reject("Destination 缺失或與 ACS URL 不符")),
    }
    // Conditions 時間窗：NotOnOrAfter 必填且未過期；NotBefore 若有則未到生效前。
    // 最長有效期上限 1 小時（review2-A C1 殘留）：IdP 簽發一年有效的斷言
    // 照單全收會讓重放表擋到該時間為止，風險過大；一般 IdP 的有效期僅數分鐘。
    const MAX_VALIDITY_SECS: i64 = 3600;
    let not_on_or_after = meta
        .not_on_or_after
        .ok_or_else(|| reject("Conditions 缺少 NotOnOrAfter"))?;
    if now >= not_on_or_after + SKEW {
        return Err(reject("Assertion 已過期"));
    }
    if not_on_or_after > now + MAX_VALIDITY_SECS + SKEW {
        return Err(reject("Assertion 有效期過長（超過 1 小時），拒絕"));
    }
    if let Some(not_before) = meta.not_before {
        if now < not_before - SKEW {
            return Err(reject("Assertion 尚未生效"));
        }
    }
    // Audience：須含 SP entity_id（防 IdP 把給別的 SP 的斷言拿來冒用）。
    if !meta.audiences.iter().any(|a| a.trim() == saml.entity_id) {
        return Err(reject("Audience 不含本服務 entityID"));
    }
    // SubjectConfirmation：NotOnOrAfter 必填且未過期；Recipient 必填且須等於
    // ACS URL（review2-A N12：缺失時不再放行）。同樣套用 1 小時最長有效期。
    let scd_expiry = meta
        .subject_not_on_or_after
        .ok_or_else(|| reject("SubjectConfirmation 缺少 NotOnOrAfter"))?;
    if now >= scd_expiry + SKEW {
        return Err(reject("SubjectConfirmation 已過期"));
    }
    if scd_expiry > now + MAX_VALIDITY_SECS + SKEW {
        return Err(reject(
            "SubjectConfirmation 有效期過長（超過 1 小時），拒絕",
        ));
    }
    match meta.recipient.as_deref() {
        Some(recipient) if recipient == acs_url => {}
        _ => {
            return Err(reject(
                "SubjectConfirmation Recipient 缺失或與 ACS URL 不符",
            ))
        }
    }
    Ok(())
}

/// A-C1：Assertion ID 一次性去重（防重放）。先清過期列，再以
/// INSERT 搶佔該 Assertion ID；搶佔失敗（已存在）即為重放，拒絕登入。
/// 依賴 saml_used_assertions 表（見 db.rs）。
async fn check_saml_assertion_replay(
    pool: &sqlx::MySqlPool,
    assertion_id: &str,
    subject_not_on_or_after: Option<i64>,
) -> Result<(), ApiError> {
    let _ = sqlx::query("DELETE FROM saml_used_assertions WHERE expires_at < UTC_TIMESTAMP()")
        .execute(pool)
        .await;
    let expiry = subject_not_on_or_after
        .unwrap_or_else(|| time::OffsetDateTime::now_utc().unix_timestamp() + 600);
    let expiry_dt = time::OffsetDateTime::from_unix_timestamp(expiry)
        .unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let claimed = sqlx::query(
        "INSERT INTO saml_used_assertions (assertion_id, expires_at)
         VALUES (?, ?) ON DUPLICATE KEY UPDATE assertion_id = assertion_id",
    )
    .bind(assertion_id)
    .bind(crate::datetime::DatabaseDateTime::from(expiry_dt))
    .execute(pool)
    .await?;
    if claimed.rows_affected() == 0 {
        return Err(ApiError::bad_request(
            "SAML Assertion 已使用過（疑似重放攻擊），拒絕登入",
        ));
    }
    Ok(())
}

/// A-C2：依 SAML 綁定解析使用者。
/// 1. 查 saml_accounts（identity = SHA-256(Issuer + "\n" + NameID)）→ 直接認人。
/// 2. 無綁定：以 email 找既有帳號——管理員一律拒絕（須管理員先綁定）；
///    一般帳號需 email_verified 且 email 全表唯一才自動連結並寫入綁定。
///    review2-A N9：email 為空時**不**以 NameID 自動連結本地帳號（該分支
///    跳過了 email 的驗證／唯一性檢查，IdP 自選 NameID 即可冒用同名帳號），
///    一律要求管理員事先預綁定（見 admin_saml 預綁定端點）。
/// 3. 無既有帳號：JIT 開啟才自動建帳號（email_verified=false），否則拒絕，
///    請管理員先建帳號再綁定。
async fn resolve_saml_user(
    state: &AppState,
    saml: &crate::routes::admin_saml::SamlFull,
    nameid: &str,
    email: &str,
) -> Result<User, ApiError> {
    let identity = crate::routes::admin_saml::saml_identity_hash(&saml.idp_entity_id, nameid);
    if let Some(user) = sqlx::query_as::<_, User>(
        "SELECT u.* FROM users u JOIN saml_accounts s ON s.user_id = u.id
         WHERE s.identity_hash = ?",
    )
    .bind(&identity)
    .fetch_optional(&state.pool)
    .await?
    {
        return Ok(user);
    }
    if email.is_empty() {
        return Err(ApiError::forbidden(
            "SAML 斷言未含 email 且未預綁定，請管理員先在後台綁定此 SAML 身分",
        ));
    }
    let existing: Option<User> = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(&state.pool)
        .await?;
    if let Some(user) = existing {
        if user.is_admin {
            return Err(ApiError::forbidden(
                "SAML 未綁定管理員帳號，請管理員先在後台綁定後再登入",
            ));
        }
        // 一般帳號自動連結：email 須已驗證且全表唯一（防冒用他人 email 綁定）。
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users WHERE email = ?")
            .bind(email)
            .fetch_one(&state.pool)
            .await?;
        if !user.email_verified || count.0 != 1 {
            return Err(ApiError::forbidden(
                "SAML email 未驗證或不唯一，無法自動連結，請管理員先綁定",
            ));
        }
        // 防覆寫：identity 已綁給他人時拒絕；同一使用者重複連結時不覆寫。
        bind_saml_identity(&state.pool, &identity, user.id).await?;
        return Ok(user);
    }
    if !sso_jit_enabled(&state.pool).await {
        return Err(ApiError::forbidden(
            "帳號不存在且未開啟 SAML 自動建帳號（JIT），請管理員先建立帳號",
        ));
    }
    let user = create_saml_user(state, nameid, email).await?;
    bind_saml_identity(&state.pool, &identity, user.id).await?;
    Ok(user)
}

/// 寫入 SAML 綁定：identity 已綁給其他使用者時拒絕（防 TOCTOU 覆寫）；
/// 已綁給同一使用者時為冪等成功。
async fn bind_saml_identity(
    pool: &sqlx::MySqlPool,
    identity: &str,
    user_id: i64,
) -> Result<(), ApiError> {
    let existing: Option<(i64,)> =
        sqlx::query_as("SELECT user_id FROM saml_accounts WHERE identity_hash = ?")
            .bind(identity)
            .fetch_optional(pool)
            .await?;
    if let Some((owner,)) = existing {
        if owner != user_id {
            return Err(ApiError::forbidden(
                "此 SAML 身分已綁定給其他使用者，請管理員先解除綁定",
            ));
        }
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO saml_accounts (identity_hash, user_id) VALUES (?, ?)
         ON DUPLICATE KEY UPDATE user_id = user_id",
    )
    .bind(identity)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// A-C2：SAML 登入的 2FA 續接。沿用 client_login_challenges（與密碼登入
/// 的 tfa_continuation_login 同機制）：前端以 /api/login 續接，
/// body 為 {type:"email_code", secret, tfaCode, username, id:"saml", uuid:"saml"}。
/// 挑戰 5 分鐘有效，且綁定 token_version（期間強制登出即失效）。
async fn issue_saml_mfa_challenge(state: &AppState, user: &User) -> Result<Html<String>, ApiError> {
    let secret = super::oidc_login::secret();
    let device_hash = super::oidc_login::hash(&serde_json::json!(["saml", "saml"]).to_string());
    let _ = sqlx::query(
        "DELETE FROM client_login_challenges WHERE expires_at <= UTC_TIMESTAMP() LIMIT 100",
    )
    .execute(&state.pool)
    .await;
    sqlx::query(
        "INSERT INTO client_login_challenges (proof_hash, user_id, auth_version, device_hash, method, expires_at)
         VALUES (?, ?, ?, ?, 'tfa_check', TIMESTAMPADD(MINUTE, 5, UTC_TIMESTAMP()))",
    )
    .bind(super::oidc_login::hash(&secret))
    .bind(user.id)
    .bind(user.token_version)
    .bind(&device_hash)
    .execute(&state.pool)
    .await?;
    let payload = serde_json::json!({
        "secret": secret,
        "username": user.name,
    })
    .to_string()
    .replace('<', "\\u003c");
    Ok(Html(format!(
        "<!doctype html><html lang=\"zh-Hant\"><head><meta charset=\"utf-8\"><title>SAML 兩步驟驗證</title></head><body><p>需要兩步驟驗證，正在返回管理主控台…</p><script>sessionStorage.setItem('rustdesk_sso_mfa', JSON.stringify({payload}));location.replace('/login?saml_mfa=1');</script></body></html>"
    )))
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
        let parsed = parse_saml_assertion(&xml, &verified_id);
        assert_eq!(parsed.nameid, "user");
        assert_eq!(parsed.email, "alice@example.com");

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
        let parsed_w = parse_saml_assertion(&wrapped, &verified_id_w);
        assert_eq!(parsed_w.nameid, "user", "不得取到偽造 Assertion 的 NameID");
        assert_eq!(
            parsed_w.email, "alice@example.com",
            "不得取到偽造 Assertion 的 email"
        );
    }

    fn saml_meta_xml(
        in_response_to: &str,
        issuer: &str,
        audience: &str,
        not_on_or_after_secs_from_now: i64,
    ) -> String {
        let fmt = |dt: time::OffsetDateTime| {
            dt.format(&time::format_description::well_known::Rfc3339)
                .expect("format time")
        };
        let now = time::OffsetDateTime::now_utc();
        let expiry = fmt(now + time::Duration::seconds(not_on_or_after_secs_from_now));
        format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" ID="r1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z" Destination="https://sp.example.com/api/saml/acs" InResponseTo="{in_response_to}">
  <saml:Issuer xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion">{issuer}</saml:Issuer>
  <saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="a1b2c3" IssueInstant="2026-01-01T00:00:00Z" Version="2.0">
    <saml:Issuer>{issuer}</saml:Issuer>
    <saml:Subject><saml:NameID>user</saml:NameID>
      <saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer">
        <saml:SubjectConfirmationData NotOnOrAfter="{expiry}" Recipient="https://sp.example.com/api/saml/acs" InResponseTo="{in_response_to}"/>
      </saml:SubjectConfirmation>
    </saml:Subject>
    <saml:Conditions NotOnOrAfter="{expiry}">
      <saml:AudienceRestriction><saml:Audience>{audience}</saml:Audience></saml:AudienceRestriction>
    </saml:Conditions>
    <saml:AttributeStatement>
      <saml:Attribute Name="email"><saml:AttributeValue>alice@example.com</saml:AttributeValue></saml:Attribute>
    </saml:AttributeStatement>
  </saml:Assertion>
</samlp:Response>"##
        )
    }

    fn test_saml_full() -> crate::routes::admin_saml::SamlFull {
        crate::routes::admin_saml::SamlFull {
            entity_id: "https://sp.example.com".to_string(),
            idp_entity_id: "https://idp.example.com".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn saml_meta_validation_accepts_valid_and_rejects_tampered() {
        let saml = test_saml_full();
        let acs = "https://sp.example.com/api/saml/acs";
        // 有效斷言通過
        let xml = saml_meta_xml(
            "id-req-1",
            "https://idp.example.com",
            "https://sp.example.com",
            600,
        );
        let parsed = parse_saml_assertion(&xml, "a1b2c3");
        assert_eq!(parsed.meta.assertion_issuer, "https://idp.example.com");
        assert_eq!(
            parsed.meta.response_in_response_to.as_deref(),
            Some("id-req-1")
        );
        assert!(validate_saml_meta(&parsed.meta, &saml, "id-req-1", acs).is_ok());
        // InResponseTo 不符 → 拒絕
        let xml = saml_meta_xml(
            "id-other",
            "https://idp.example.com",
            "https://sp.example.com",
            600,
        );
        let parsed = parse_saml_assertion(&xml, "a1b2c3");
        assert!(validate_saml_meta(&parsed.meta, &saml, "id-req-1", acs).is_err());
        // Issuer 不符 → 拒絕
        let xml = saml_meta_xml(
            "id-req-1",
            "https://evil.example.com",
            "https://sp.example.com",
            600,
        );
        let parsed = parse_saml_assertion(&xml, "a1b2c3");
        assert!(validate_saml_meta(&parsed.meta, &saml, "id-req-1", acs).is_err());
        // Audience 不含 SP → 拒絕
        let xml = saml_meta_xml(
            "id-req-1",
            "https://idp.example.com",
            "https://other.example.com",
            600,
        );
        let parsed = parse_saml_assertion(&xml, "a1b2c3");
        assert!(validate_saml_meta(&parsed.meta, &saml, "id-req-1", acs).is_err());
        // 已過期 → 拒絕
        let xml = saml_meta_xml(
            "id-req-1",
            "https://idp.example.com",
            "https://sp.example.com",
            -3600,
        );
        let parsed = parse_saml_assertion(&xml, "a1b2c3");
        assert!(validate_saml_meta(&parsed.meta, &saml, "id-req-1", acs).is_err());
        // Destination 不符 → 拒絕
        let xml = saml_meta_xml(
            "id-req-1",
            "https://idp.example.com",
            "https://sp.example.com",
            600,
        );
        let parsed = parse_saml_assertion(&xml, "a1b2c3");
        assert!(validate_saml_meta(
            &parsed.meta,
            &saml,
            "id-req-1",
            "https://sp.example.com/other"
        )
        .is_err());
    }

    #[test]
    fn saml_meta_rejects_missing_destination_recipient_and_long_validity() {
        let saml = test_saml_full();
        let acs = "https://sp.example.com/api/saml/acs";
        let base = |not_on_or_after: i64| SamlMeta {
            response_in_response_to: Some("id-req-1".into()),
            destination: Some(acs.into()),
            response_issuer: "https://idp.example.com".into(),
            assertion_issuer: "https://idp.example.com".into(),
            not_before: None,
            not_on_or_after: Some(not_on_or_after),
            audiences: vec!["https://sp.example.com".into()],
            subject_not_on_or_after: Some(not_on_or_after),
            subject_in_response_to: Some("id-req-1".into()),
            recipient: Some(acs.into()),
        };
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        assert!(validate_saml_meta(&base(now + 600), &saml, "id-req-1", acs).is_ok());
        // Destination 缺失 → 拒絕（review2-A N12）
        let mut m = base(now + 600);
        m.destination = None;
        assert!(validate_saml_meta(&m, &saml, "id-req-1", acs).is_err());
        // Recipient 缺失 → 拒絕（review2-A N12）
        let mut m = base(now + 600);
        m.recipient = None;
        assert!(validate_saml_meta(&m, &saml, "id-req-1", acs).is_err());
        // 有效期 1 年 → 拒絕（最長 1 小時）
        assert!(validate_saml_meta(&base(now + 365 * 24 * 3600), &saml, "id-req-1", acs).is_err());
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

    #[test]
    fn legacy_ab_data_double_encodes_tag_colors() {
        let blob = json!({
            "peers": [{"id": "123", "alias": "a"}],
            "tags": [{"name": "work", "color": 4278190335u64}, "home"],
            "tag_colors": {"home": 123},
        })
        .to_string();
        let inner: Value = serde_json::from_str(&legacy_ab_data(&blob)).unwrap();
        assert_eq!(inner["tags"], json!(["work", "home"]));
        assert_eq!(inner["peers"][0]["id"], "123");
        // tag_colors 必須是字串化 JSON（上游二次 decode）
        let colors: Value = serde_json::from_str(inner["tag_colors"].as_str().unwrap()).unwrap();
        assert_eq!(colors["home"], 123);
        assert_eq!(colors["work"], 4278190335u64);
        // 空/壞 blob 不 panic
        let inner: Value = serde_json::from_str(&legacy_ab_data("")).unwrap();
        assert_eq!(inner["peers"], json!([]));
        assert_eq!(inner["tags"], json!([]));
    }

    #[test]
    fn switch_grant_signature_verification() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let public = signing.verifying_key().to_bytes();
        let message = format!(
            "switch-grant\0{}\0{}\0{}",
            "device-1", "verifier-x", "1700000000"
        );
        let sig = signing.sign(message.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());
        assert!(verify_switch_grant(
            &public,
            "device-1",
            "verifier-x",
            "1700000000",
            &sig_b64
        ));
        // 竄改 id / verifier / timestamp / 簽章皆拒絕
        assert!(!verify_switch_grant(
            &public,
            "device-2",
            "verifier-x",
            "1700000000",
            &sig_b64
        ));
        assert!(!verify_switch_grant(
            &public,
            "device-1",
            "verifier-y",
            "1700000000",
            &sig_b64
        ));
        assert!(!verify_switch_grant(
            &public,
            "device-1",
            "verifier-x",
            "1700000001",
            &sig_b64
        ));
        assert!(!verify_switch_grant(
            &public,
            "device-1",
            "verifier-x",
            "1700000000",
            "AAAA"
        ));
        assert!(!verify_switch_grant(
            &[0u8; 16],
            "device-1",
            "verifier-x",
            "1700000000",
            &sig_b64
        ));
    }

    #[test]
    fn saml_acs_form_accepts_standard_field_names() {
        // rename 對任何 serde 格式生效；axum Form 走同一組欄位名
        let form: SamlAcsForm =
            serde_json::from_str(r#"{"SAMLResponse":"abc","RelayState":"xyz"}"#).unwrap();
        assert_eq!(form.saml_response, "abc");
        assert_eq!(form.relay_state, "xyz");
        // 舊 snake_case alias 相容
        let form: SamlAcsForm =
            serde_json::from_str(r#"{"saml_response":"abc","relay_state":"xyz"}"#).unwrap();
        assert_eq!(form.saml_response, "abc");
        assert_eq!(form.relay_state, "xyz");
    }
}
