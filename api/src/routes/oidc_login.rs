use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::{Form, Json};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use rand::Rng;
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{admin_oidc::OidcFull, client, AppState, ClientIp};
use crate::{error::ApiError, models::User};

const BROWSER_COOKIE: &str = "rd_oidc_state";
const MFA_COOKIE: &str = "rd_oidc_mfa";
const STATE_LIFETIME: i64 = 600;

pub async fn native_options(State(state): State<AppState>) -> Json<Vec<String>> {
    let cfg = OidcFull::load(&state.pool).await;
    Json(if cfg.is_configured() {
        vec![format!("oidc/{}", provider_name(&cfg))]
    } else {
        Vec::new()
    })
}

fn provider_name(cfg: &OidcFull) -> &str {
    if cfg.display_name.trim().is_empty() {
        "SSO"
    } else {
        cfg.display_name.trim()
    }
}

#[derive(Deserialize)]
pub struct NativeStart {
    op: String,
    id: String,
    uuid: String,
}

pub async fn native_start(
    State(state): State<AppState>,
    Json(body): Json<NativeStart>,
) -> Result<Response, ApiError> {
    let cfg = load_config(&state).await?;
    if body.op.strip_prefix("oidc/").unwrap_or(&body.op) != provider_name(&cfg)
        || !valid_device(&body.id, &body.uuid)
    {
        return Err(ApiError::bad_request("無效的 OIDC 登入請求"));
    }

    let poll_code = secret();
    let (_, url) = start(&state, &cfg, Some((&poll_code, &body.id, &body.uuid))).await?;
    Ok(private_response(Json(
        json!({ "code": poll_code, "url": url.as_str() }),
    )))
}

pub async fn browser_start(State(state): State<AppState>) -> Result<Response, ApiError> {
    let cfg = load_config(&state).await?;
    let (csrf, url) = start(&state, &cfg, None).await?;
    let mut response = private_response(Redirect::to(url.as_str()));
    response.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(
        &format!("{BROWSER_COOKIE}={csrf}; Path=/api/oauth/callback; Max-Age={STATE_LIFETIME}; HttpOnly; Secure; SameSite=Lax")
    ).map_err(|_| ApiError::internal("無法建立 OIDC 登入狀態"))?);
    Ok(response)
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
}

fn secure_url(value: &str) -> Result<Url, ApiError> {
    let url = Url::parse(value).map_err(|_| ApiError::bad_request("OIDC URL 無效"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(ApiError::bad_request("OIDC URL 必須使用 HTTPS"));
    }
    Ok(url)
}

fn redirect_uri(state: &AppState) -> Result<Url, ApiError> {
    let configured = std::env::var("OIDC_REDIRECT_URI").unwrap_or_default();
    if configured.starts_with("https://") {
        return secure_url(&configured);
    }
    let root = secure_url(&state.cfg.api_server)?;
    root.join("/api/oauth/callback")
        .map_err(|_| ApiError::bad_request("OIDC 回呼位址無效"))
}

fn http_client() -> Result<Client, ApiError> {
    Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| ApiError::internal("無法建立 OIDC HTTP 用戶端"))
}

async fn discover(client: &Client, cfg: &OidcFull) -> Result<Discovery, ApiError> {
    let issuer = secure_url(&cfg.issuer)?;
    let discovery: Discovery = client
        .get(format!(
            "{}/.well-known/openid-configuration",
            issuer.as_str().trim_end_matches('/')
        ))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ApiError::bad_request("無法取得 OIDC discovery"))?
        .json()
        .await
        .map_err(|_| ApiError::bad_request("OIDC discovery 格式無效"))?;
    if discovery.issuer.trim_end_matches('/') != issuer.as_str().trim_end_matches('/') {
        return Err(ApiError::bad_request("OIDC issuer 與 discovery 不一致"));
    }
    secure_url(&discovery.authorization_endpoint)?;
    secure_url(&discovery.token_endpoint)?;
    secure_url(&discovery.jwks_uri)?;
    Ok(discovery)
}

async fn load_config(state: &AppState) -> Result<OidcFull, ApiError> {
    let cfg = OidcFull::load(&state.pool).await;
    if !cfg.is_configured() {
        return Err(ApiError::bad_request("OIDC 尚未設定"));
    }
    Ok(cfg)
}

async fn start(
    state: &AppState,
    cfg: &OidcFull,
    device: Option<(&str, &str, &str)>,
) -> Result<(String, Url), ApiError> {
    let redirect = redirect_uri(state)?;
    let discovery = discover(&http_client()?, cfg).await?;
    let csrf = secret();
    let verifier = secret();
    let nonce = secret();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut scopes: Vec<_> = cfg.scopes.split_whitespace().collect();
    if !scopes.contains(&"openid") {
        scopes.insert(0, "openid");
    }
    let mut url = secure_url(&discovery.authorization_endpoint)?;
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", cfg.client_id.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("scope", scopes.join(" ").as_str()),
        ("state", csrf.as_str()),
        ("nonce", nonce.as_str()),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ]);
    if device.is_none() {
        url.query_pairs_mut().append_pair("max_age", "0");
    }
    sqlx::query("DELETE FROM oidc_login_flows WHERE expires_at <= UTC_TIMESTAMP() LIMIT 100")
        .execute(&state.pool)
        .await?;
    sqlx::query("INSERT INTO oidc_login_flows (state_hash, poll_hash, device_id, device_uuid, verifier, nonce, expires_at)
                 VALUES (?, ?, ?, ?, ?, ?, TIMESTAMPADD(SECOND, ?, UTC_TIMESTAMP()))")
        .bind(hash(&csrf)).bind(device.map(|(code, _, _)| hash(code)))
        .bind(device.map(|(_, id, _)| id)).bind(device.map(|(_, _, uuid)| uuid))
        .bind(verifier).bind(nonce).bind(STATE_LIFETIME).execute(&state.pool).await?;
    Ok((csrf, url))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Flow {
    poll_hash: Option<String>,
    verifier: String,
    nonce: String,
}

pub async fn callback(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Result<Response, ApiError> {
    let code = query
        .code
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("缺少 OIDC code"))?;
    let csrf = query
        .state
        .filter(|value| value.len() == 43)
        .ok_or_else(|| ApiError::bad_request("OIDC 登入狀態無效"))?;
    let state_hash = hash(&csrf);
    let flow: Flow = sqlx::query_as(
        "SELECT poll_hash, verifier, nonce FROM oidc_login_flows
         WHERE state_hash = ? AND NOT started AND expires_at > UTC_TIMESTAMP()",
    )
    .bind(&state_hash)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| ApiError::bad_request("OIDC 登入連結已使用或過期"))?;
    if flow.poll_hash.is_none() && cookie(&headers, BROWSER_COOKIE) != Some(csrf.as_str()) {
        return Err(ApiError::bad_request("請在發起登入的瀏覽器完成 OIDC 驗證"));
    }
    let claimed = sqlx::query(
        "UPDATE oidc_login_flows SET started = TRUE
       WHERE state_hash = ? AND NOT started AND expires_at > UTC_TIMESTAMP()",
    )
    .bind(&state_hash)
    .execute(&state.pool)
    .await?;
    if claimed.rows_affected() != 1 {
        return Err(ApiError::bad_request("OIDC 登入連結已使用或過期"));
    }

    let cfg = load_config(&state).await?;
    let claims = exchange(&state, &cfg, &flow, &code).await?;
    let user = resolve_user(&state.pool, &claims).await?;
    if flow.poll_hash.is_none() {
        client::require_login_ip(&state, &user, &ip).await?;
    }
    if let Some(kind) = account_challenge(&state, &user, &claims).await? {
        let proof = secret();
        if kind == "email" {
            super::client::send_login_code(&state, &user.email).await?;
        }
        sqlx::query(
            "UPDATE oidc_login_flows SET user_id = ?, auth_version = ?, mfa_hash = ?, mfa_kind = ?
            WHERE state_hash = ? AND expires_at > UTC_TIMESTAMP()",
        )
        .bind(user.id)
        .bind(user.token_version)
        .bind(hash(&proof))
        .bind(kind)
        .bind(state_hash)
        .execute(&state.pool)
        .await?;
        let mut response = mfa_form(&proof, kind, false);
        response.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(
            &format!("{MFA_COOKIE}={proof}; Path=/api/oauth/mfa; Max-Age={STATE_LIFETIME}; HttpOnly; Secure; SameSite=Strict")
        ).map_err(|_| ApiError::internal("無法建立 OIDC 二階段驗證"))?);
        return Ok(response);
    }
    if flow.poll_hash.is_some() {
        sqlx::query(
            "UPDATE oidc_login_flows SET user_id = ?, auth_version = ? WHERE state_hash = ?",
        )
        .bind(user.id)
        .bind(user.token_version)
        .bind(state_hash)
        .execute(&state.pool)
        .await?;
        return Ok(native_complete());
    }
    // A-M4 / review2-A N6：瀏覽器流程要求 IdP 的 auth_time 存在且在最近
    // 5 分鐘內，缺失或過期時直接拒絕登入（請使用者重新驗證），不再只收緊
    // reauth_until 卻照常登入。原生（RustDesk 用戶端，poll_hash 有值）流程
    // 不在此限：用戶端無法在回呼當下重新導向 IdP，仍沿用舊行為（不給
    // reauth_until），其 step-up 須經管理主控台的密碼/TOTP 流程。
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let auth_time_fresh = claims
        .auth_time
        .is_some_and(|time| time <= now + 60 && time >= now - 300);
    if flow.poll_hash.is_none() && !auth_time_fresh {
        return Err(ApiError::unauthorized(
            "OIDC 驗證時間（auth_time）缺失或已超過 5 分鐘，請重新登入並在 IdP 重新驗證",
        ));
    }
    let reauth_until = claims
        .auth_time
        .filter(|time| *time <= now + 60 && *time >= now - 300)
        .map(|time| time + 300);
    browser_complete(&state, &user, reauth_until).await
}

fn native_complete() -> Response {
    private_response(Html(
        r#"<!doctype html><html lang="zh-Hant"><meta charset="utf-8"><title>SSO 登入完成</title><p>登入完成，可以返回 RustDesk。</p></html>"#,
    ))
}

async fn browser_complete(
    state: &AppState,
    user: &User,
    reauth_until: Option<i64>,
) -> Result<Response, ApiError> {
    let payload = login_payload(state, user, reauth_until)
        .await?
        .to_string()
        .replace('<', "\\u003c");
    Ok(private_response(Html(format!(
        "<!doctype html><html lang=\"zh-Hant\"><meta charset=\"utf-8\"><title>SSO 登入完成</title><p>正在返回管理主控台…</p><script>sessionStorage.setItem('rustdesk_sso_result', JSON.stringify({payload}));location.replace('/login?sso=1');</script></html>"
    ))))
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: String,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Value,
    azp: Option<String>,
    nonce: String,
    email: Option<String>,
    #[serde(default)]
    email_verified: Value,
    preferred_username: Option<String>,
    name: Option<String>,
    auth_time: Option<i64>,
    #[serde(default)]
    amr: Vec<String>,
}

async fn exchange(
    state: &AppState,
    cfg: &OidcFull,
    flow: &Flow,
    code: &str,
) -> Result<Claims, ApiError> {
    let client = http_client()?;
    let provider = discover(&client, cfg).await?;
    let redirect = redirect_uri(state)?;
    let token: TokenResponse = client
        .post(&provider.token_endpoint)
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", &cfg.client_id),
            ("client_secret", &cfg.client_secret),
            ("code", code),
            ("redirect_uri", redirect.as_str()),
            ("code_verifier", &flow.verifier),
        ])
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ApiError::bad_request("OIDC 授權碼交換失敗"))?
        .json()
        .await
        .map_err(|_| ApiError::bad_request("IdP 未提供 ID token"))?;
    let header = decode_header(&token.id_token)
        .map_err(|_| ApiError::bad_request("OIDC ID token 格式無效"))?;
    if matches!(
        header.alg,
        Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512
    ) {
        return Err(ApiError::bad_request("OIDC 驗證需使用 IdP 公開簽章金鑰"));
    }
    let jwks: JwkSet = client
        .get(&provider.jwks_uri)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ApiError::bad_request("無法讀取 OIDC 公開金鑰"))?
        .json()
        .await
        .map_err(|_| ApiError::bad_request("OIDC 公開金鑰格式無效"))?;
    let key = match header.kid {
        Some(kid) => jwks.find(&kid),
        None if jwks.keys.len() == 1 => jwks.keys.first(),
        None => None,
    }
    .ok_or_else(|| ApiError::bad_request("找不到對應 OIDC 簽章金鑰"))?;
    let decoding_key =
        DecodingKey::from_jwk(key).map_err(|_| ApiError::bad_request("OIDC 簽章金鑰不受支援"))?;
    let mut validation = Validation::new(header.alg);
    validation.set_issuer(&[&provider.issuer]);
    validation.set_audience(&[&cfg.client_id]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    let claims = decode::<Claims>(&token.id_token, &decoding_key, &validation)
        .map_err(|_| ApiError::bad_request("OIDC ID token 驗證失敗"))?
        .claims;
    if claims.nonce != flow.nonce
        || claims.sub.is_empty()
        || claims
            .azp
            .as_deref()
            .is_some_and(|value| value != cfg.client_id)
        || (claims.aud.as_array().is_some_and(|values| values.len() > 1) && claims.azp.is_none())
    {
        return Err(ApiError::bad_request("OIDC 請求與登入結果不一致"));
    }
    Ok(claims)
}

async fn resolve_user(pool: &sqlx::MySqlPool, claims: &Claims) -> Result<User, ApiError> {
    let identity = hash(&format!("{}\n{}", claims.iss, claims.sub));
    let lookup = "SELECT u.* FROM users u JOIN oidc_accounts o ON o.user_id = u.id WHERE o.identity_hash = ?";
    if let Some(user) = sqlx::query_as(lookup)
        .bind(&identity)
        .fetch_optional(pool)
        .await?
    {
        return Ok(user);
    }
    let email = claims
        .email
        .as_deref()
        .filter(|email| email.len() <= 254)
        .unwrap_or_default();
    let verified = !email.is_empty()
        && (claims.email_verified == true || claims.email_verified.as_str() == Some("true"));
    let candidate: Option<i64> = if verified {
        sqlx::query_scalar(
            "SELECT id FROM users WHERE email = ? AND email_verified AND NOT is_admin
                        AND NOT EXISTS (SELECT 1 FROM oidc_accounts WHERE user_id = users.id)
                        AND (SELECT COUNT(*) FROM users WHERE email = ?) = 1",
        )
        .bind(email)
        .bind(email)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };
    // A-M5：JIT 預設關閉——無既有綁定且無法以 email 連結既有帳號時，
    // 不自動建立新帳號（需管理員先建帳號），避免 IdP 斷言無限制開帳號。
    if candidate.is_none() && !crate::routes::client::sso_jit_enabled(pool).await {
        return Err(ApiError::forbidden(
            "帳號不存在且未開啟 OIDC 自動建帳號（JIT），請管理員先建立帳號",
        ));
    }
    let mut tx = pool.begin().await?;
    let existing = if let Some(id) = candidate {
        // Serialize competing links to the same local user and recheck its current binding.
        let user: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM users WHERE id = ? AND email = ? AND email_verified AND NOT is_admin FOR UPDATE",
        )
        .bind(id)
        .bind(email)
        .fetch_optional(&mut *tx)
        .await?;
        let available: bool = sqlx::query_scalar(
            "SELECT (SELECT COUNT(*) FROM users WHERE email = ?) = 1
                AND NOT EXISTS (SELECT 1 FROM oidc_accounts WHERE user_id = ?)",
        )
        .bind(email)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        user.filter(|_| available)
    } else {
        None
    };
    let user_id = if let Some(id) = existing {
        id
    } else {
        let display: String = claims
            .name
            .as_deref()
            .or(claims.preferred_username.as_deref())
            .or(claims.email.as_deref())
            .unwrap_or("SSO")
            .chars()
            .take(128)
            .collect();
        let guid = uuid::Uuid::new_v4().to_string();
        let name = format!("oidc-{guid}");
        sqlx::query(
            "INSERT INTO users (guid, name, password_hash, email, display_name, email_verified)
                     VALUES (?, ?, '', ?, ?, ?)",
        )
        .bind(guid)
        .bind(name)
        .bind(if verified { email } else { "" })
        .bind(display)
        .bind(verified)
        .execute(&mut *tx)
        .await?
        .last_insert_id() as i64
    };
    let result = sqlx::query("INSERT INTO oidc_accounts (identity_hash, user_id) VALUES (?, ?)")
        .bind(&identity)
        .bind(user_id)
        .execute(&mut *tx)
        .await;
    match result {
        Ok(_) => tx.commit().await?,
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
            // A concurrent login linked this identity. Roll back any newly created user.
            tx.rollback().await?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(sqlx::query_as(lookup)
        .bind(identity)
        .fetch_one(pool)
        .await?)
}

async fn account_challenge(
    state: &AppState,
    user: &User,
    claims: &Claims,
) -> Result<Option<&'static str>, ApiError> {
    if user.status == 0 {
        return Err(ApiError::forbidden("帳號已停用"));
    }
    let enforce = client::tfa_enforced(state).await;
    if claims.amr.iter().any(|method| method == "mfa") {
        return Ok(None);
    }
    if user.tfa_enabled {
        return Ok(Some("totp"));
    }
    if !enforce && user.email_2fa_enabled && user.email_verified && !user.email.is_empty() {
        return Ok(Some("email"));
    }
    if enforce || user.email_2fa_enabled {
        return Err(ApiError::forbidden(
            "帳號需要 IdP 提供多因素驗證證明或先設定 TOTP",
        ));
    }
    Ok(None)
}

fn mfa_form(proof: &str, method: &str, invalid: bool) -> Response {
    let prompt = if method == "totp" {
        "請輸入驗證器上的驗證碼或一次性備用碼。"
    } else {
        "請輸入寄到您信箱的驗證碼。"
    };
    let error = if invalid {
        r#"<p role="alert">驗證碼無效或已使用。</p>"#
    } else {
        ""
    };
    private_response(Html(format!(
        r#"<!doctype html><html lang="zh-Hant"><meta charset="utf-8"><title>兩步驟驗證</title>
        <h1>兩步驟驗證</h1><p>{prompt}</p>{error}
        <form method="post" action="/api/oauth/mfa">
          <input type="hidden" name="proof" value="{proof}">
          <label>驗證碼 <input name="code" maxlength="32" required autocomplete="one-time-code"></label>
          <button type="submit">完成登入</button>
        </form></html>"#
    )))
}

#[derive(Deserialize)]
pub struct MfaForm {
    proof: String,
    code: String,
}

pub async fn complete_mfa(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Form(body): Form<MfaForm>,
) -> Result<Response, ApiError> {
    if body.proof.len() != 43
        || body.code.len() > 32
        || cookie(&headers, MFA_COOKIE) != Some(body.proof.as_str())
        || !body
            .proof
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(ApiError::bad_request("OIDC 驗證狀態無效"));
    }
    let proof = hash(&body.proof);
    let (user_id, native, kind): (i64, bool, String) = sqlx::query_as(
        "SELECT f.user_id, f.poll_hash IS NOT NULL, f.mfa_kind FROM oidc_login_flows f JOIN users u ON u.id = f.user_id
         WHERE f.mfa_hash = ? AND NOT f.consumed AND f.expires_at > UTC_TIMESTAMP()
           AND u.status <> 0 AND u.token_version = f.auth_version",
    ).bind(&proof).fetch_optional(&state.pool).await?
       .ok_or_else(|| ApiError::bad_request("OIDC 登入驗證已經使用或過期"))?;
    let user: User = sqlx::query_as("SELECT * FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_one(&state.pool)
        .await?;
    if !native {
        client::require_login_ip(&state, &user, &ip).await?;
    }
    if super::client::check_login_locked(&state, &user.name).await {
        return Err(ApiError::forbidden("驗證嘗試過多，請稍候再試"));
    }
    let code = body.code.trim();
    let valid = match kind.as_str() {
        "totp" if user.tfa_enabled => {
            crate::tfa::verify_otp(&crate::secret::totp_plaintext(&user.tfa_secret), code)
                || super::client::verify_backup_code(&state, user.id, code).await
        }
        "email" if !user.tfa_enabled && user.email_verified && user.email_2fa_enabled => {
            super::client::verify_login_code(&state, &user.email, code).await?
        }
        _ => false,
    };
    if !valid {
        super::client::detect_brute_force(&state, &user.name).await;
        return Ok(mfa_form(&body.proof, &kind, true));
    }
    let completed = sqlx::query(
        "UPDATE oidc_login_flows f JOIN users u ON u.id = f.user_id
        SET f.mfa_hash = NULL, f.mfa_kind = NULL, f.consumed = ?
        WHERE f.mfa_hash = ? AND NOT f.consumed AND f.expires_at > UTC_TIMESTAMP()
          AND u.status <> 0 AND u.token_version = f.auth_version AND u.token_version = ?",
    )
    .bind(!native)
    .bind(proof)
    .bind(user.token_version)
    .execute(&state.pool)
    .await?;
    if completed.rows_affected() != 1 {
        return Err(ApiError::bad_request("OIDC 登入驗證已經使用或過期"));
    }
    if native {
        return Ok(native_complete());
    }
    browser_complete(
        &state,
        &user,
        Some(time::OffsetDateTime::now_utc().unix_timestamp() + 300),
    )
    .await
}

#[derive(Deserialize)]
pub struct NativeQuery {
    code: String,
    id: String,
    uuid: String,
}

pub async fn native_query(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Query(query): Query<NativeQuery>,
) -> Result<Response, ApiError> {
    if query.code.len() != 43 || !valid_device(&query.id, &query.uuid) {
        return Err(ApiError::bad_request("無效的 OIDC 登入請求"));
    }
    let mut tx = state.pool.begin().await?;
    let code = hash(&query.code);
    let user: Option<User> = sqlx::query_as(
        "SELECT u.* FROM oidc_login_flows f JOIN users u ON u.id = f.user_id
       WHERE f.poll_hash = ? AND BINARY f.device_id = BINARY ? AND BINARY f.device_uuid = BINARY ?
          AND NOT f.consumed AND f.mfa_hash IS NULL AND f.expires_at > UTC_TIMESTAMP()
          AND u.status <> 0 AND u.token_version = f.auth_version
       FOR UPDATE",
    )
    .bind(&code)
    .bind(query.id)
    .bind(query.uuid)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(user) = user else {
        return Ok(private_response((
            StatusCode::OK,
            Json(json!({ "error": "No authed oidc is found" })),
        )));
    };
    if !client::login_ip_allowed(&ip, user.ip_whitelist.as_deref()) {
        tx.rollback().await?;
        return Err(client::deny_login_ip(&state, &user, &ip).await);
    }
    sqlx::query("UPDATE oidc_login_flows SET consumed = TRUE WHERE poll_hash = ?")
        .bind(code)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(private_response(Json(
        login_payload(&state, &user, None).await?,
    )))
}

async fn login_payload(
    state: &AppState,
    user: &User,
    reauth_until: Option<i64>,
) -> Result<Value, ApiError> {
    let token = crate::auth::sign_session(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        crate::auth::JWT_TTL_SECS,
        reauth_until,
    )?;
    let permissions = super::load_perms(&state.pool, user.id, user.is_admin).await;
    Ok(json!({
        "type": "access_token", "access_token": token,
        "user": {
            "name": user.name, "display_name": user.display_name, "avatar": user.avatar, "status": user.status,
            "email": user.email, "note": user.note.clone().unwrap_or_default(),
            "is_admin": user.is_admin, "permissions": permissions, "timezone": user.timezone,
            // 上游 Rust AuthBody 要求 user.info 必填（hbbs_http/account.rs）
            "info": client::user_info()
        }
    }))
}

fn valid_device(id: &str, uuid: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !uuid.is_empty() && uuid.len() <= 128
}

pub(crate) fn secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(super) fn hash(value: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(value.as_bytes()))
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|item| item.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn private_response(body: impl IntoResponse) -> Response {
    let mut response = body.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an isolated MySQL database in TEST_DATABASE_URL"]
    async fn new_oidc_subject_creates_one_account_even_with_a_similar_local_name() {
        let pool = sqlx::MySqlPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        crate::db::run_migrations(&pool, 30).await.unwrap();
        // A-M5：JIT 預設關閉；本測試驗證的是開啟 JIT 時的自動建帳號競態。
        crate::routes::admin_settings::set_setting(&pool, "sso_jit_enabled", "true")
            .await
            .unwrap();
        let subject = uuid::Uuid::new_v4().to_string();
        let claims: Claims = serde_json::from_value(json!({
            "iss": "https://idp.example.test",
            "sub": subject,
            "aud": "test-client",
            "nonce": "test",
            "name": subject,
        }))
        .unwrap();
        let identity = hash(&format!("{}\n{}", claims.iss, claims.sub));
        let previous_name = format!("oidc-{}", &identity[..32]);
        sqlx::query(
            "INSERT INTO users (guid, name, password_hash, is_admin) VALUES (?, ?, '', TRUE)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&previous_name)
        .execute(&pool)
        .await
        .unwrap();

        let (first, second) =
            tokio::join!(resolve_user(&pool, &claims), resolve_user(&pool, &claims));
        let first = first.map_err(|error| error.message).unwrap();
        assert_eq!(first.id, second.map_err(|error| error.message).unwrap().id);
        assert_ne!(first.name, previous_name);
        assert!(!first.is_admin);
        let created: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE display_name = ?")
            .bind(subject)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(created, 1);
        sqlx::query("DELETE FROM settings WHERE skey = 'sso_jit_enabled'")
            .execute(&pool)
            .await
            .unwrap();
    }
}
