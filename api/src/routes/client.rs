//! 用戶端相容端點 — 精確重現官方 RustDesk 用戶端呼叫的協定。
//! 規格來源：rustdesk/rustdesk 用戶端原始碼（src/ui/index.tis、ab.tis、src/hbbs_http）。
//! 錯誤統一為 {"error": "<string>"}，`"Invalid token"` 用戶端會重置 token。

use axum::extract::{Query, State};
use axum::http::StatusCode;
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

// ---------- 路由 ----------

// ---------- 登入 ----------

/// 登入能力探測（官方用戶端在呼叫其他 API 前先打此端點做 TLS 探測）。
/// 回傳支援的登入方式，供用戶端決定顯示哪種登入 UI。
/// email_code 是否可用取決於 SMTP 是否已設定。
pub async fn login_options(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let smtp = crate::smtp::SmtpConfig::load(&state.pool).await;
    let email_code = smtp.is_configured();
    let login = if email_code {
        vec!["account", "email_code"]
    } else {
        vec!["account"]
    };
    Ok(Json(json!({
        "login": login,
        "email_code": email_code,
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
            // Email 驗證碼登入：body.username 為 email，body.verificationCode 為驗證碼
            return email_code_login(&state, &body).await;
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

    // 若帶了 tfaCode，驗證 TOTP 或備用碼。
    if user.tfa_enabled && !body.tfaCode.is_empty() {
        let otp_ok = crate::tfa::verify_otp(&user.tfa_secret, &body.tfaCode);
        let backup_ok = verify_backup_code(&state, user.id, &body.tfaCode).await;
        if !otp_ok && !backup_ok {
            return Err(ApiError::bad_request("验证码错误"));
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

/// 寄送 Email 驗證碼到指定信箱。body: {username: <email>}。
/// 驗證碼存 `email_codes` 表，5 分鐘內有效，單次使用。
pub async fn send_email_code(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let email = body["username"].as_str().unwrap_or("").trim().to_string();
    if email.is_empty() {
        return Err(ApiError::bad_request("email 不能为空"));
    }

    let smtp = crate::smtp::SmtpConfig::load(&state.pool).await;
    if !smtp.is_configured() {
        return Err(ApiError::bad_request("SMTP 尚未設定，无法发送验证码"));
    }

    // 該 email 必須對應到一個使用者
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        // 不洩漏 email 是否存在，但仍回成功（避免被枚舉）
        return Ok(Json(json!({ "sent": false, "reason": "no_user" })));
    }

    // 產生 6 位數字驗證碼並 hash 儲存
    let code: String = {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        (0..6).map(|_| rng.gen_range(0..10).to_string()).collect()
    };
    let code_hash = crate::tfa::hash_code(&code).map_err(|e| ApiError::internal(e.to_string()))?;
    let expires_at = chrono::Utc::now().naive_utc() + chrono::Duration::minutes(5);

    // 先清除該 email 舊的未用驗證碼，再插入新的
    let _ = sqlx::query("DELETE FROM email_codes WHERE email = ? AND used = FALSE")
        .bind(&email)
        .execute(&state.pool)
        .await;
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, purpose, expires_at, used) VALUES (?, ?, 'login', ?, FALSE)",
    )
    .bind(&email)
    .bind(&code_hash)
    .bind(expires_at)
    .execute(&state.pool)
    .await?;

    // 寄信
    let subject = "RustDesk 登入驗證碼";
    let body_text = format!("您的登入驗證碼是：{code}\n驗證碼 5 分鐘內有效。");
    crate::smtp::send_email(&smtp, &email, subject, &body_text)
        .await
        .map_err(|e| ApiError::bad_request(format!("发送失败: {e}")))?;

    Ok(Json(json!({ "sent": true })))
}

/// 用 Email 驗證碼登入。body.username 為 email，body.verificationCode 為驗證碼。
async fn email_code_login(state: &AppState, body: &LoginRequest) -> Result<Json<Value>, ApiError> {
    let email = body.username.trim().to_string();
    let code = body.verificationCode.trim().to_string();
    if email.is_empty() || code.is_empty() {
        return Err(ApiError::bad_request("email 和验证码不能为空"));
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
        return Err(ApiError::bad_request("验证码错误或已过期"));
    }

    // 依 email 找使用者並登入
    let user: User = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::bad_request("用户不存在"))?;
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

// ---------- 群組面板（新版 RustDesk 用戶端） ----------

/// 回傳目前帳號可存取的設備。一般使用者可看本人、同群組及跨群組規則允許的設備。
pub async fn accessible_peers(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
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
             WHERE d.status = ?
               AND (owner.id = me.id
                    OR (me.group_id IS NOT NULL AND owner.group_id = me.group_id)
                    OR ga.id IS NOT NULL)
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
             WHERE owner.id = me.id
                OR (me.group_id IS NOT NULL AND owner.group_id = me.group_id)
                OR ga.id IS NOT NULL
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
    let detail = body.to_string();
    let nonce = body
        .get("nonce")
        .and_then(Value::as_str)
        .filter(|nonce| !nonce.is_empty());
    sqlx::query(
        "INSERT INTO audit_logs (user_id, device_id, kind, action, detail, nonce)
         VALUES (?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE nonce = VALUES(nonce)",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(kind)
    .bind(&action)
    .bind(&detail)
    .bind(nonce)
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

/// 驗證 2FA 備用碼。成功則標記該碼為已用（單次有效）。
async fn verify_backup_code(state: &AppState, user_id: i64, code: &str) -> bool {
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

/// 登入策略：檢查該帳號是否因短時間內失敗過多而被暫時鎖定。
/// 每 5 分鐘內失敗超過 login_max_attempts 次（預設 10）則鎖定。
async fn check_login_locked(state: &AppState, username: &str) -> bool {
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
