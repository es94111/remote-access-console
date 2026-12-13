//! 管理端點 — 使用者邀請。
//! 管理員建立邀請連結（可指定名稱/email/角色/群組），受邀者用 token 自助註冊。
//! 邀請具過期時間，用過即失效，也可撤銷。

use crate::datetime::DatabaseDateTime;
use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::Duration;

use super::{AppState, Session};
use crate::error::ApiError;

#[derive(Serialize)]
pub struct InviteOut {
    /// 邀請的穩定識別碼（整數 id）：撤銷／寄送改以 id 定位，不再以 token
    /// 走 URL（review2-A N11、review2-C N-08：token 不進 access log）。
    pub id: i64,
    /// 邀請 token：列表一律只回前 8 字元（review2-A N11）。完整 token 只在
    /// 建立當下回傳一次，建立者須自行轉交受邀者；列表不再回傳明文。
    pub token: String,
    /// token 前 8 字元（顯示用）。
    pub token_prefix: String,
    /// 保留相容欄位：一律 false（列表不再回完整 token）。
    pub token_full: bool,
    pub name: String,
    pub email: String,
    pub is_admin: bool,
    pub expires_at: String,
    pub used: bool,
    pub mail_state: String,
}

#[derive(Deserialize)]
pub struct CreateInviteReq {
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub role_guid: String,
    #[serde(default)]
    pub group_guid: String,
    #[serde(default)]
    pub is_admin: bool,
    /// 有效天數（預設 1 天，C-07：邀請連結不應長期有效）
    #[serde(default)]
    pub days: Option<i64>,
}

/// 建立邀請。回 token 與邀請連結（不含主機前綴，前端自行組）。
pub async fn create_invite(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<CreateInviteReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "users:invite").await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }

    // 解析角色 / 群組 guid → id
    let role_id: Option<i64> = if body.role_guid.is_empty() {
        None
    } else {
        let r: Option<(i64,)> = sqlx::query_as("SELECT id FROM admin_roles WHERE guid = ?")
            .bind(&body.role_guid)
            .fetch_optional(&state.pool)
            .await?;
        r.map(|x| x.0)
    };
    let group_id: Option<i64> = if body.group_guid.is_empty() {
        None
    } else {
        let g: Option<(i64,)> = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
            .bind(&body.group_guid)
            .fetch_optional(&state.pool)
            .await?;
        g.map(|x| x.0)
    };

    let token = uuid::Uuid::new_v4().to_string();
    let days = body.days.unwrap_or(1).clamp(1, 90);
    let expires_at = DatabaseDateTime::now_utc() + Duration::days(days);

    // 安全：只有真正的管理員才能建立管理員邀請。否則具 users:invite 權限的
    // 委派使用者可建立 is_admin=true 的邀請，受邀者註冊後即成為管理員（提權）。
    let is_admin = session.is_admin && body.is_admin;
    sqlx::query(
        "INSERT INTO invites (token, name, email, role_id, group_id, is_admin, expires_at, used, created_by_user_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, FALSE, ?)",
    )
    .bind(&token)
    .bind(body.name.trim())
    .bind(&body.email)
    .bind(role_id)
    .bind(group_id)
    .bind(is_admin)
    .bind(expires_at)
    .bind(session.sub)
    .execute(&state.pool)
    .await?;

    super::log_console(
        &state.pool,
        session.sub,
        "invite_create",
        &format!("建立使用者邀請 {}", body.name.trim()),
    )
    .await;
    Ok(Json(json!({
        "token": token,
        "link": format!("/register?token={token}"),
        "name": body.name.trim(),
        "expires_at": expires_at.to_string(),
    })))
}

/// 列出所有邀請。
pub async fn list_invites(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<InviteOut>>, ApiError> {
    let _ = session.require_perm(&state.pool, "users:invite").await?;
    // A-H5 / review2-A N11：非管理員只能看到自己建立的邀請；列表一律只回
    // token 前綴（完整 token 僅建立回應回一次）。
    let rows = sqlx::query_as::<
        _,
        (
            i64,
            String,
            String,
            String,
            bool,
            DatabaseDateTime,
            bool,
            String,
            i64,
        ),
    >(
        "SELECT id, token, name, email, is_admin, expires_at, used, mail_state, created_by_user_id
         FROM invites WHERE (? OR created_by_user_id = ?) ORDER BY id DESC",
    )
    .bind(session.is_admin)
    .bind(session.sub)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(id, token, name, email, is_admin, expires_at, used, mail_state, _created_by)| {
                    let token_prefix: String = token.chars().take(8).collect();
                    InviteOut {
                        id,
                        token: token_prefix.clone(),
                        token_prefix,
                        token_full: false,
                        name,
                        email,
                        is_admin,
                        expires_at: expires_at.to_string(),
                        used,
                        mail_state,
                    }
                },
            )
            .collect(),
    ))
}

pub async fn send_invite(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "users:invite")
        .await?;
    // review2-A N11 / review2-C N-08：以邀請 id 定位，完整 token 由伺服器
    // 從 DB 取出組連結，不再把 token 放 URL 路徑（不進 access log）。
    let (name, recipient, token): (String, String, String) = sqlx::query_as(
        "SELECT name, email, token FROM invites WHERE id = ? AND NOT used AND expires_at > UTC_TIMESTAMP()
         AND (? OR created_by_user_id = ?)",
    ).bind(id).bind(session.is_admin).bind(session.sub).fetch_optional(&state.pool).await?
        .ok_or_else(|| ApiError::not_found("找不到可寄送的邀請"))?;
    recipient
        .parse::<lettre::Address>()
        .map_err(|_| ApiError::bad_request("邀請缺少有效的 Email 位址"))?;
    let root = std::env::var("INVITE_BASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| state.cfg.api_server.clone());
    let mut url = reqwest::Url::parse(&root)
        .and_then(|root| root.join("/register"))
        .map_err(|_| ApiError::bad_request("請設定邀請用的主控台 HTTPS 網址"))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(ApiError::bad_request("請設定邀請用的主控台 HTTPS 網址"));
    }
    url.query_pairs_mut().append_pair("token", &token);
    let cfg = crate::smtp::SmtpConfig::load(&state.pool).await;
    if !cfg.is_configured() {
        return Err(ApiError::bad_request("尚未設定寄信服務"));
    }
    let now = DatabaseDateTime::now_utc().truncate_seconds();
    let reserved = sqlx::query("UPDATE invites SET mail_state = 'sending', mail_updated_at = ?
         WHERE token = ? AND NOT used AND expires_at > UTC_TIMESTAMP() AND (? OR created_by_user_id = ?)
         AND (mail_state = 'unsent' OR mail_updated_at < TIMESTAMPADD(SECOND, -60, UTC_TIMESTAMP()))")
        .bind(now).bind(&token).bind(session.is_admin).bind(session.sub).execute(&state.pool).await?;
    if reserved.rows_affected() != 1 {
        return Err(ApiError::bad_request("請在上次寄送嘗試 60 秒後再試"));
    }

    let subject = "RustDesk 帳號邀請";
    let message = format!("{name}，你好。\n\n請使用以下連結建立 RustDesk 帳號。\n{url}");
    let result = crate::smtp::send_email(&cfg, &recipient, subject, &message).await;
    let status = if result.is_ok() { "sent" } else { "failed" };
    sqlx::query("UPDATE invites SET mail_state = ? WHERE token = ? AND mail_updated_at = ?")
        .bind(status)
        .bind(&token)
        .bind(now)
        .execute(&state.pool)
        .await?;
    super::log_console(&state.pool, session.sub, "invite_send", status).await;
    if let Err(error) = result {
        tracing::warn!(%error, "使用者邀請寄送失敗");
        return Err(ApiError::bad_request(
            "寄送失敗，請檢查寄信設定後使用同一份邀請重試",
        ));
    }
    Ok(Json(json!({ "mail_state": status })))
}

/// 撤銷邀請（刪除）。以邀請 id 定位（review2-A N11）：不再接受 token
/// 前綴 LIKE 比對（前綴僅 8 個十六進位字元，碰撞時一次 DELETE 可刪多枚邀請）。
pub async fn revoke_invite(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "users:invite").await?;
    // A-H5：非管理員只能撤銷自己建立的邀請（比照 send_invite 的擁有者檢查）。
    let res = sqlx::query(
        "DELETE FROM invites WHERE id = ? AND used = FALSE
         AND (? OR created_by_user_id = ?)",
    )
    .bind(id)
    .bind(session.is_admin)
    .bind(session.sub)
    .execute(&state.pool)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("邀請不存在或已使用"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "invite_revoke",
        &format!("撤銷使用者邀請 id={id}"),
    )
    .await;
    Ok(Json(json!({})))
}

// ---------- 受邀者自助註冊（不需登入） ----------

#[derive(Deserialize)]
pub struct RegisterReq {
    pub token: String,
    pub name: String,
    pub password: String,
    #[serde(default)]
    pub display_name: String,
}

/// 受邀者用 token 註冊。驗證邀請有效 → 建立使用者 → 標記邀請已用。
/// 會套用登入策略的密碼強度檢查（若已設定）。
pub async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterReq>,
) -> Result<Json<Value>, ApiError> {
    if body.token.trim().is_empty() || body.name.trim().is_empty() || body.password.is_empty() {
        return Err(ApiError::bad_request("token/name/password 不能為空"));
    }

    // 檢查密碼強度（登入策略）
    validate_password_policy(&state, &body.password).await?;

    let invite: crate::models::Invite = sqlx::query_as("SELECT * FROM invites WHERE token = ?")
        .bind(&body.token)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::bad_request("邀請連結無效"))?;

    if invite.used {
        return Err(ApiError::bad_request("邀請連結已使用"));
    }
    if invite.expires_at < DatabaseDateTime::now_utc() {
        return Err(ApiError::bad_request("邀請連結已過期"));
    }

    // 檢查名稱是否重複
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(&body.name)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_some() {
        return Err(ApiError::bad_request("使用者名稱已存在"));
    }

    let guid = uuid::Uuid::new_v4().to_string();
    let hash = crate::auth::hash_password(&body.password)?;
    sqlx::query(
        "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status, role_id, group_id)
         VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&guid)
    .bind(body.name.trim())
    .bind(&hash)
    .bind(&invite.email)
    .bind(if body.display_name.trim().is_empty() {
        body.name.trim()
    } else {
        body.display_name.trim()
    })
    .bind(invite.is_admin)
    .bind(invite.role_id)
    .bind(invite.group_id)
    .execute(&state.pool)
    .await?;

    // 標記邀請已用
    sqlx::query("UPDATE invites SET used = TRUE WHERE id = ?")
        .bind(invite.id)
        .execute(&state.pool)
        .await?;

    Ok(Json(json!({ "guid": guid, "name": body.name.trim() })))
}

/// 依登入策略檢查密碼強度（密碼長度、是否需特殊字元）。
pub async fn validate_password_policy(state: &AppState, password: &str) -> Result<(), ApiError> {
    let min_len = super::admin_settings::get_setting(&state.pool, "password_min_length")
        .await
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(8);
    let require_special =
        super::admin_settings::get_setting(&state.pool, "password_require_special")
            .await
            .and_then(|s| s.parse::<bool>().ok())
            .unwrap_or(false);

    if password.len() < min_len {
        return Err(ApiError::bad_request(format!("密碼長度至少 {min_len} 位")));
    }
    if require_special && !password.chars().any(|c| !c.is_alphanumeric()) {
        return Err(ApiError::bad_request("密碼需包含特殊字元"));
    }
    Ok(())
}
