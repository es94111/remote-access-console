//! 用戶端相容端點 — 精確重現官方 RustDesk 用戶端呼叫的協定。
//! 規格來源：rustdesk/rustdesk 用戶端原始碼（src/ui/index.tis、ab.tis、src/hbbs_http）。
//! 錯誤統一為 {"error": "<string>"}，`"Invalid token"` 用戶端會重置 token。

use axum::extract::State;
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

// ---------- 路由 ----------

// ---------- 登入 ----------

/// 登入能力探測（官方用戶端在呼叫其他 API 前先打此端點做 TLS 探測）。
/// 回傳支援的登入方式，供用戶端決定顯示哪種登入 UI。
pub async fn login_options(State(_state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "login": ["account"],
        "email_code": false,
        "oauth": false,
        "tfa": false,
    })))
}

pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<LoginRequest>,
) -> Result<Json<Value>, ApiError> {
    // 支援 type: account（帳密）、email_code（email 驗證碼）、oauth（OIDC，個人版回未支援）。
    // 2FA 續接：若使用者已啟用 TOTP，第一次登入回 type:"tfa_required" + 暫存 token，
    // 用戶端帶 tfaCode 再 POST 一次完成登入。
    match body.r#type.as_str() {
        "oauth" => {
            return Err(ApiError::bad_request("OAuth 登录未启用"));
        }
        "email_code" => {
            return Err(ApiError::bad_request("Email 验证码登录未启用"));
        }
        _ => {}
    }

    let user: User = sqlx::query_as("SELECT * FROM users WHERE name = ? OR email = ?")
        .bind(&body.username)
        .bind(&body.username)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::bad_request("用户名或密码错误"))?;

    if !crate::auth::verify_password(&body.password, &user.password_hash) {
        // 暴力破解偵測：記錄失敗登入，若短時間內過多則寫入 alarm 日誌
        detect_brute_force(&state, &body.username).await;
        return Err(ApiError::bad_request("用户名或密码错误"));
    }

    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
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
        // 先驗證帳密，回 type:"tfa_required"，用戶端會帶 tfaCode 再來。
        return Ok(Json(json!({
            "type": "tfa_required",
            "user": {
                "name": user.name,
                "display_name": user.display_name,
                "avatar": user.avatar,
                "status": user.status,
            }
        })));
    }

    // 若帶了 tfaCode，驗證 TOTP。
    if user.tfa_enabled
        && !body.tfaCode.is_empty()
        && !crate::tfa::verify_otp(&user.tfa_secret, &body.tfaCode)
    {
        return Err(ApiError::bad_request("验证码错误"));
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

/// 設備心跳。官方用戶端定期 POST，內含設備 id/uuid/version 與系統資訊。
/// 我們用它更新設備的 last_online 與系統資訊。
pub async fn heartbeat(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let guid = body["id"].as_str().or_else(|| body["uuid"].as_str());
    if let Some(guid) = guid {
        let os = body["os"].as_str().unwrap_or("").to_string();
        let platform = body["platform"].as_str().unwrap_or("").to_string();
        let name = body["name"].as_str().unwrap_or(guid).to_string();
        let _ = sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id, os, platform, last_online, status)
             VALUES (?, ?, ?, ?, ?, NOW(), 1)
             ON DUPLICATE KEY UPDATE name = VALUES(name), owner_user_id = VALUES(owner_user_id),
                os = VALUES(os), platform = VALUES(platform), last_online = NOW()",
        )
        .bind(guid)
        .bind(&name)
        .bind(auth.0.sub)
        .bind(&os)
        .bind(&platform)
        .execute(&state.pool)
        .await;
    }
    Ok(Json(json!({})))
}

/// 系統資訊上傳。官方用戶端在登入後上傳完整設備資訊。
pub async fn sysinfo(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let guid = body["id"].as_str().or_else(|| body["uuid"].as_str());
    if let Some(guid) = guid {
        let os = body["os"].as_str().unwrap_or("").to_string();
        let platform = body["platform"].as_str().unwrap_or("").to_string();
        let name = body["name"].as_str().unwrap_or(guid).to_string();
        let _ = sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id, os, platform, last_online, status)
             VALUES (?, ?, ?, ?, ?, NOW(), 1)
             ON DUPLICATE KEY UPDATE name = VALUES(name), owner_user_id = VALUES(owner_user_id),
                os = VALUES(os), platform = VALUES(platform), last_online = NOW()",
        )
        .bind(guid)
        .bind(&name)
        .bind(auth.0.sub)
        .bind(&os)
        .bind(&platform)
        .execute(&state.pool)
        .await;
    }
    Ok(Json(json!({})))
}

/// 版本檢查。官方用戶端在決定是否上傳 sysinfo 前呼叫。
pub async fn sysinfo_ver(
    State(_state): State<AppState>,
    _auth: AuthUser,
    Json(_body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "version": "1.0.0" })))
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

/// CLI 設備註冊。body 含 device_username / device_name。
pub async fn devices_cli(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let guid = body["uuid"].as_str().unwrap_or("");
    let name = body["device_name"].as_str().unwrap_or(guid);
    if !guid.is_empty() {
        let _ = sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id, platform, last_online, status)
             VALUES (?, ?, ?, 'cli', NOW(), 1)
             ON DUPLICATE KEY UPDATE name = VALUES(name), owner_user_id = VALUES(owner_user_id), last_online = NOW()",
        )
        .bind(guid)
        .bind(name)
        .bind(auth.0.sub)
        .execute(&state.pool)
        .await;
    }
    Ok(Json(json!({})))
}

/// 部署 token 設備註冊。body 含 uuid / pk。
pub async fn devices_deploy(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let guid = body["uuid"].as_str().unwrap_or("");
    if !guid.is_empty() {
        let _ = sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id, platform, last_online, status)
             VALUES (?, ?, ?, 'deploy', NOW(), 1)
             ON DUPLICATE KEY UPDATE owner_user_id = VALUES(owner_user_id), last_online = NOW()",
        )
        .bind(guid)
        .bind(guid)
        .bind(auth.0.sub)
        .execute(&state.pool)
        .await;
    }
    Ok(Json(json!({})))
}

// ---------- 審計上傳 ----------

pub async fn audit_conn(
    State(state): State<AppState>,
    _auth: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    insert_audit(&state, "conn", &body).await?;
    Ok(Json(json!({})))
}

pub async fn audit_file(
    State(state): State<AppState>,
    _auth: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    insert_audit(&state, "file", &body).await?;
    Ok(Json(json!({})))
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

/// 寫入審計日誌。
async fn insert_audit(state: &AppState, kind: &str, body: &Value) -> Result<(), ApiError> {
    let detail = body.to_string();
    sqlx::query("INSERT INTO audit_logs (kind, action, detail) VALUES (?, ?, ?)")
        .bind(kind)
        .bind("client_upload")
        .bind(&detail)
        .execute(&state.pool)
        .await?;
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

/// 暴力破解偵測：記錄失敗登入，若同一帳號在 1 分鐘內失敗超過 5 次則寫入 alarm 日誌。
/// 個人版不封鎖 IP，僅記錄警示供管理後台檢視。
async fn detect_brute_force(state: &AppState, username: &str) {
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
}
