//! 管理端點 — 使用者管理。路徑掛在 /api/users 底下。

use crate::datetime::DatabaseDateTime;
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{AppState, Session};
use crate::error::ApiError;
use crate::models::UserOut;

#[derive(Deserialize)]
pub struct CreateUserReq {
    pub name: String,
    pub password: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub is_admin: bool,
}

#[derive(Default, Deserialize)]
pub struct UserListQuery {
    pub current: Option<usize>,
    #[serde(rename = "pageSize")]
    pub page_size: Option<usize>,
    // RustDesk 群組面板會以 `accessible=` 取得目前帳號可存取的使用者。
    pub accessible: Option<String>,
    pub status: Option<i8>,
}

type AccessibleUserRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i8,
    bool,
);

pub async fn list_users(
    State(state): State<AppState>,
    session: Session,
    Query(query): Query<UserListQuery>,
) -> Result<Json<Value>, ApiError> {
    if query.accessible.is_some() {
        // 用戶端群組面板以使用者 JWT 呼叫，不查角色權限鍵；
        // 但 API token 不得藉此繞過 scope，必須明示 users:list。
        if session.token_perms.is_some() {
            session
                .require_explicit_perm(&state.pool, "users:list")
                .await?;
        }
        let status = query.status.unwrap_or(1);
        let rows: Vec<AccessibleUserRow> = if session.is_admin {
            sqlx::query_as(
                "SELECT name, display_name, avatar, email, guid, note, status, is_admin
                     FROM users WHERE status = ? ORDER BY id",
            )
            .bind(status)
            .fetch_all(&state.pool)
            .await?
        } else {
            sqlx::query_as(
                "SELECT DISTINCT u.name, u.display_name, u.avatar, u.email, u.guid,
                            u.note, u.status, u.is_admin
                     FROM users u
                     JOIN users me ON me.id = ?
                     LEFT JOIN group_access ga
                       ON ga.from_group_id = me.group_id AND ga.to_group_id = u.group_id
                     WHERE u.status = ?
                       AND (u.id = me.id
                            OR (me.group_id IS NOT NULL AND u.group_id = me.group_id)
                            OR ga.id IS NOT NULL)
                     ORDER BY u.name",
            )
            .bind(session.sub)
            .bind(status)
            .fetch_all(&state.pool)
            .await?
        };

        let total = rows.len();
        let page_size = query.page_size.unwrap_or(100).clamp(1, 500);
        let current = query.current.unwrap_or(1).max(1);
        let start = (current - 1).saturating_mul(page_size).min(total);
        let data: Vec<Value> = rows
            .into_iter()
            .skip(start)
            .take(page_size)
            .map(
                |(name, display_name, avatar, email, guid, note, status, is_admin)| {
                    json!({
                        "name": name,
                        "display_name": display_name,
                        "avatar": avatar,
                        "email": email,
                        "guid": guid,
                        "note": note,
                        "status": status,
                        "is_admin": is_admin,
                    })
                },
            )
            .collect();
        return Ok(Json(json!({ "total": total, "data": data })));
    }

    let _ = session.require_perm(&state.pool, "users:list").await?;
    #[derive(sqlx::FromRow)]
    struct UserListRow {
        guid: String,
        name: String,
        display_name: String,
        avatar: String,
        email: String,
        note: Option<String>,
        is_admin: bool,
        status: i8,
        tfa_enabled: bool,
        tfa_enabled_at: Option<DatabaseDateTime>,
        email_verified: bool,
        group_id: Option<i64>,
        group_name: Option<String>,
        role_id: Option<i64>,
        token_version: i32,
        ip_whitelist: Option<String>,
        timezone: String,
        email_2fa_enabled: bool,
    }
    // 依 Admin Role 範圍過濾：global 全看；individual 只看自己；group_scoped 看所選使用者群組。
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    let mut sql = String::from(
        "SELECT u.guid, u.name, u.display_name, u.avatar, u.email, u.note,
                u.is_admin, u.status, u.tfa_enabled, u.tfa_enabled_at, u.email_verified, u.group_id,
                g.name AS group_name, u.role_id, u.token_version, u.ip_whitelist, u.timezone,
                u.email_2fa_enabled
         FROM users u
         LEFT JOIN user_groups g ON g.id = u.group_id",
    );
    if !scope.has_global {
        if scope.user_group_ids.is_empty() {
            // 只有 individual 範圍（或無範圍）→ 只看自己
            sql.push_str(" WHERE u.id = ?");
        } else if scope.has_individual {
            sql.push_str(" WHERE (u.id = ? OR u.group_id IN (");
            sql.push_str(&vec!["?"; scope.user_group_ids.len()].join(","));
            sql.push(')');
            sql.push(')');
        } else {
            sql.push_str(" WHERE u.group_id IN (");
            sql.push_str(&vec!["?"; scope.user_group_ids.len()].join(","));
            sql.push(')');
        }
    }
    sql.push_str(" ORDER BY u.id");
    let mut q = sqlx::query_as::<_, UserListRow>(sqlx::AssertSqlSafe(sql));
    if !scope.has_global {
        if scope.user_group_ids.is_empty() {
            q = q.bind(session.sub);
        } else if scope.has_individual {
            q = q.bind(session.sub);
            for g in &scope.user_group_ids {
                q = q.bind(*g);
            }
        } else {
            for g in &scope.user_group_ids {
                q = q.bind(*g);
            }
        }
    }
    let rows: Vec<UserListRow> = q.fetch_all(&state.pool).await?;
    let now = DatabaseDateTime::now_utc();
    let users: Vec<UserOut> = rows
        .into_iter()
        .map(
            |UserListRow {
                 guid,
                 name,
                 display_name,
                 avatar,
                 email,
                 note,
                 is_admin,
                 status,
                 tfa_enabled,
                 tfa_enabled_at,
                 email_verified,
                 group_id,
                 group_name,
                 role_id,
                 token_version,
                 ip_whitelist,
                 timezone,
                 email_2fa_enabled,
             }| UserOut {
                guid,
                name,
                display_name,
                avatar,
                email,
                note,
                is_admin,
                status,
                tfa_enabled,
                // 已啟用且啟用時間超過 180 天視為已過期
                tfa_expired: tfa_enabled
                    && tfa_enabled_at.is_some_and(|t| (now - t).whole_days() > 180),
                email_verified,
                group_id,
                group_name,
                role_id,
                token_version,
                ip_whitelist,
                timezone,
                email_2fa_enabled,
            },
        )
        .collect();
    Ok(Json(json!({ "users": users })))
}

pub async fn create_user(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<CreateUserReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "users:create").await?;
    if body.name.is_empty() || body.password.is_empty() {
        return Err(ApiError::bad_request("name 和 password 不能為空"));
    }
    // 密碼強度檢查（登入策略）
    super::admin_invites::validate_password_policy(&state, &body.password).await?;
    let guid = uuid::Uuid::new_v4().to_string();
    let hash = crate::auth::hash_password(&body.password)?;

    // 檢查重複
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(&body.name)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_some() {
        return Err(ApiError::bad_request("使用者名稱已存在"));
    }

    // 安全：只有真正的管理員才能建立管理員帳號。否則具 users:create 權限的
    // 委派使用者可建立 is_admin=true 的使用者，直接提權為管理員。
    let is_admin = session.is_admin && body.is_admin;
    sqlx::query(
        "INSERT INTO users (guid, name, password_hash, email, display_name, is_admin, status)
         VALUES (?, ?, ?, ?, ?, ?, 1)",
    )
    .bind(&guid)
    .bind(&body.name)
    .bind(&hash)
    .bind(&body.email)
    .bind(&body.display_name)
    .bind(is_admin)
    .execute(&state.pool)
    .await?;

    super::log_console(
        &state.pool,
        session.sub,
        "user_create",
        &format!("建立使用者 {}", body.name),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_user(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "users:delete").await?;
    session.require_user_in_scope(&state.pool, &guid).await?;
    let res = sqlx::query("DELETE FROM users WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "user_delete",
        &format!("刪除使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

async fn set_user_status(state: &AppState, guid: &str, status: i8) -> Result<(), ApiError> {
    // 停用帳號時同步遞增 token_version，使既有 JWT 立即失效。
    let res = sqlx::query(
        "UPDATE users
         SET status = ?, token_version = token_version + IF(? = 0, 1, 0)
         WHERE guid = ?",
    )
    .bind(status)
    .bind(status)
    .bind(guid)
    .execute(&state.pool)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    Ok(())
}

pub async fn disable_user(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:enable_disable")
        .await?;
    let user_id = session.require_user_in_scope(&state.pool, &guid).await?;
    set_user_status(&state, &guid, 0).await?;
    super::managed::stop_for_user(&state, user_id).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "user_disable",
        &format!("停用使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

pub async fn enable_user(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:enable_disable")
        .await?;
    session.require_user_in_scope(&state.pool, &guid).await?;
    set_user_status(&state, &guid, 1).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "user_enable",
        &format!("啟用使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct AssignGroupReq {
    /// 群組 guid；空字串表示移除群組
    #[serde(default)]
    pub group_guid: String,
}

/// 指派使用者到群組（group_guid 為空則移除）。
pub async fn assign_user_group(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<AssignGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:update_group")
        .await?;
    session.require_user_in_scope(&state.pool, &guid).await?;
    let group_id: Option<i64> = if body.group_guid.is_empty() {
        None
    } else {
        let g: (i64,) = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
            .bind(&body.group_guid)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("群組不存在"))?;
        Some(g.0)
    };
    let res = sqlx::query("UPDATE users SET group_id = ? WHERE guid = ?")
        .bind(group_id)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "user_update_group",
        &format!("變更使用者 {guid} 的群組"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 強制登出：遞增 token_version，使該使用者所有既有 JWT 失效。
pub async fn force_logout(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:force_logout")
        .await?;
    session.require_user_in_scope(&state.pool, &guid).await?;
    let res = sqlx::query("UPDATE users SET token_version = token_version + 1 WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    // A-M1：強制登出同時刪除該使用者全部 API token（舊版只失效 JWT，
    // API token 不受 token_version 影響，仍可繼續呼叫 API）。
    let _ = sqlx::query(
        "DELETE FROM api_tokens WHERE created_by = (SELECT id FROM users WHERE guid = ?)",
    )
    .bind(&guid)
    .execute(&state.pool)
    .await;
    super::log_console(
        &state.pool,
        session.sub,
        "user_force_logout",
        &format!("強制登出使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct AssignRoleReq {
    /// 角色 guid；空字串表示移除角色
    #[serde(default)]
    pub role_guid: String,
}

/// 指派管理角色給使用者（role_guid 為空則移除）。
/// 相容舊版單一角色：同時寫 users.role_id 與 user_admin_roles join 表。
pub async fn assign_user_role(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<AssignRoleReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:update_role")
        .await?;
    if !session.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    session.require_user_in_scope(&state.pool, &guid).await?;
    let uid: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    let role_id: Option<i64> = if body.role_guid.is_empty() {
        None
    } else {
        let r: (i64,) = sqlx::query_as("SELECT id FROM admin_roles WHERE guid = ?")
            .bind(&body.role_guid)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("角色不存在"))?;
        Some(r.0)
    };
    // 同步 join 表：清空後寫入單一角色（與舊版語意一致）
    sqlx::query("DELETE FROM user_admin_roles WHERE user_id = ?")
        .bind(uid.0)
        .execute(&state.pool)
        .await?;
    if let Some(rid) = role_id {
        sqlx::query("INSERT INTO user_admin_roles (user_id, admin_role_id) VALUES (?, ?)")
            .bind(uid.0)
            .bind(rid)
            .execute(&state.pool)
            .await?;
    }
    let res = sqlx::query("UPDATE users SET role_id = ? WHERE guid = ?")
        .bind(role_id)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "user_update_role",
        &format!("變更使用者 {guid} 的管理角色"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct SetUserRolesReq {
    /// 多角色 guid 清單（官方：一使用者可多角色，權限聯集）
    #[serde(default)]
    pub role_guids: Vec<String>,
}

/// 列出使用者已指派的管理角色 guid。
pub async fn list_user_roles(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:update_role")
        .await?;
    session.require_user_in_scope(&state.pool, &guid).await?;
    let uid: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT r.guid FROM admin_roles r
         JOIN user_admin_roles uar ON uar.admin_role_id = r.id
         WHERE uar.user_id = ? ORDER BY r.id",
    )
    .bind(uid.0)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({
        "role_guids": rows.into_iter().map(|(g,)| g).collect::<Vec<_>>(),
    })))
}

/// 設定使用者的多個管理角色（取代既有指派）。
pub async fn set_user_roles(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<SetUserRolesReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:update_role")
        .await?;
    if !session.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    session.require_user_in_scope(&state.pool, &guid).await?;
    let uid: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    // 驗證所有角色存在
    let mut role_ids: Vec<i64> = Vec::new();
    for rg in &body.role_guids {
        let r: (i64,) = sqlx::query_as("SELECT id FROM admin_roles WHERE guid = ?")
            .bind(rg)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found(format!("角色 {rg} 不存在")))?;
        role_ids.push(r.0);
    }
    sqlx::query("DELETE FROM user_admin_roles WHERE user_id = ?")
        .bind(uid.0)
        .execute(&state.pool)
        .await?;
    for rid in &role_ids {
        sqlx::query("INSERT INTO user_admin_roles (user_id, admin_role_id) VALUES (?, ?)")
            .bind(uid.0)
            .bind(rid)
            .execute(&state.pool)
            .await?;
    }
    // 同步 users.role_id（取第一個，相容舊版）
    let first = role_ids.first().copied();
    sqlx::query("UPDATE users SET role_id = ? WHERE id = ?")
        .bind(first)
        .bind(uid.0)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "user_update_role",
        &format!("設定使用者 {guid} 的管理角色（{} 個）", role_ids.len()),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct AssignDevicesReq {
    /// 要指派給該使用者的設備 guid 清單
    #[serde(default)]
    pub device_guids: Vec<String>,
}

/// 批次指派設備給使用者（官方 Users 頁「More → Assign Devices」）。
pub async fn assign_devices_to_user(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<AssignDevicesReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "devices:update_group")
        .await?;
    session.require_user_in_scope(&state.pool, &guid).await?;
    let uid: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    let mut assigned = 0usize;
    for dg in &body.device_guids {
        session.require_device_in_scope(&state.pool, dg).await?;
        let res = sqlx::query("UPDATE devices SET owner_user_id = ? WHERE guid = ?")
            .bind(uid.0)
            .bind(dg)
            .execute(&state.pool)
            .await?;
        assigned += res.rows_affected() as usize;
    }
    super::log_console(
        &state.pool,
        session.sub,
        "user_assign_devices",
        &format!("指派 {assigned} 台設備給使用者 {guid}"),
    )
    .await;
    Ok(Json(json!({ "assigned": assigned })))
}

#[derive(Deserialize)]
pub struct IpWhitelistReq {
    /// 逗號分隔的 IP / CIDR；空字串表示清除白名單
    #[serde(default)]
    pub whitelist: String,
}

/// 設定使用者的 IP 白名單（逗號分隔 IP/CIDR）。
pub async fn set_ip_whitelist(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<IpWhitelistReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "users:edit").await?;
    session.require_user_in_scope(&state.pool, &guid).await?;
    let whitelist = if body.whitelist.trim().is_empty() {
        None
    } else {
        Some(body.whitelist.trim().to_string())
    };
    let res = sqlx::query("UPDATE users SET ip_whitelist = ? WHERE guid = ?")
        .bind(&whitelist)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "user_update_ip_whitelist",
        &format!("變更使用者 {guid} 的 IP 白名單"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct Email2faReq {
    pub enabled: bool,
}

/// 啟用/停用使用者的主控台 Email 登入驗證（2FA）。
/// 需使用者已設定並驗證 Email；TOTP 啟用後此設定不作用。
pub async fn set_email_2fa(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<Email2faReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "users:manage_2fa")
        .await?;
    // review2-A N3：與 admin_tfa.rs 四個端點一致，改他人 Email 2FA 僅限真正
    // 管理員；委派的 users:manage_2fa 持有者不得停用他人的第二因素。
    if !session.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    session.require_user_in_scope(&state.pool, &guid).await?;
    let row: (String, bool) =
        sqlx::query_as("SELECT email, email_verified FROM users WHERE guid = ?")
            .bind(&guid)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("使用者不存在"))?;
    if body.enabled && (row.0.trim().is_empty() || !row.1) {
        return Err(ApiError::bad_request(
            "使用者需先設定並驗證 Email 才能啟用 Email 登入驗證",
        ));
    }
    let res = sqlx::query("UPDATE users SET email_2fa_enabled = ? WHERE guid = ?")
        .bind(body.enabled)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("使用者不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "user_update_email_2fa",
        &format!(
            "{} 使用者的主控台 Email 登入驗證",
            if body.enabled { "啟用" } else { "停用" }
        ),
    )
    .await;
    Ok(Json(json!({ "enabled": body.enabled })))
}
