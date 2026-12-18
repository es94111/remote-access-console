//! 管理端點 — 管理角色（Admin Roles）權限委派。
//! 讓非管理員也能獲得部分主控台權限。權限鍵以逗號分隔存於 perms 欄位。
//! `perm_catalog()` 提供前端勾選 UI 用的可用權限清單。

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{AppState, Session};
use crate::error::ApiError;
use crate::models::AdminRole;

/// 可用權限鍵的常數目錄，供前端勾選 UI 渲染。
/// 新增頁面時在此加群組；後端 `require_perm` 仍以字串比對，不依賴此清單。
pub(crate) fn perm_catalog() -> Vec<PermGroup> {
    vec![
        PermGroup {
            key: "dashboard",
            label: "總覽",
            perms: vec![Perm {
                key: "dashboard:view",
                label: "檢視儀表板",
            }],
        },
        PermGroup {
            key: "users",
            label: "使用者",
            perms: vec![
                Perm {
                    key: "users:list",
                    label: "列表",
                },
                Perm {
                    key: "users:create",
                    label: "新增",
                },
                Perm {
                    key: "users:delete",
                    label: "刪除",
                },
                Perm {
                    key: "users:enable_disable",
                    label: "啟用/停用",
                },
                Perm {
                    key: "users:edit",
                    label: "編輯基本資料",
                },
                Perm {
                    key: "users:update_group",
                    label: "指派群組",
                },
                Perm {
                    key: "users:update_role",
                    label: "指派管理角色",
                },
                Perm {
                    key: "users:force_logout",
                    label: "強制登出",
                },
                Perm {
                    key: "users:manage_2fa",
                    label: "管理 2FA",
                },
                Perm {
                    key: "users:invite",
                    label: "邀請",
                },
                Perm {
                    key: "users:assign_control_role",
                    label: "指派控制角色",
                },
            ],
        },
        PermGroup {
            key: "devices",
            label: "設備",
            perms: vec![
                Perm {
                    key: "devices:list",
                    label: "列表",
                },
                Perm {
                    key: "devices:delete",
                    label: "刪除",
                },
                Perm {
                    key: "devices:enable_disable",
                    label: "啟用/停用",
                },
                Perm {
                    key: "devices:update_group",
                    label: "指派群組",
                },
                Perm {
                    key: "devices:update_strategy",
                    label: "指派策略",
                },
                Perm {
                    key: "devices:enroll",
                    label: "核准受控設備",
                },
            ],
        },
        PermGroup {
            key: "groups",
            label: "群組",
            perms: vec![
                Perm {
                    key: "groups:list",
                    label: "列表",
                },
                Perm {
                    key: "groups:create",
                    label: "新增",
                },
                Perm {
                    key: "groups:delete",
                    label: "刪除",
                },
                Perm {
                    key: "groups:update",
                    label: "編輯/跨群組存取",
                },
            ],
        },
        PermGroup {
            key: "roles",
            label: "管理角色",
            perms: vec![
                Perm {
                    key: "roles:list",
                    label: "列表",
                },
                Perm {
                    key: "roles:create",
                    label: "新增",
                },
                Perm {
                    key: "roles:update",
                    label: "編輯",
                },
                Perm {
                    key: "roles:delete",
                    label: "刪除",
                },
            ],
        },
        PermGroup {
            key: "strategies",
            label: "策略",
            perms: vec![
                Perm {
                    key: "strategies:list",
                    label: "列表",
                },
                Perm {
                    key: "strategies:create",
                    label: "新增",
                },
                Perm {
                    key: "strategies:update",
                    label: "編輯/指派",
                },
                Perm {
                    key: "strategies:delete",
                    label: "刪除",
                },
            ],
        },
        PermGroup {
            key: "control-roles",
            label: "控制角色",
            perms: vec![
                Perm {
                    key: "control-roles:list",
                    label: "列表",
                },
                Perm {
                    key: "control-roles:edit",
                    label: "新增/編輯/指派",
                },
            ],
        },
        PermGroup {
            key: "ab",
            label: "通訊錄",
            perms: vec![
                Perm {
                    key: "ab:list",
                    label: "列表",
                },
                Perm {
                    key: "ab:share",
                    label: "共享/權限",
                },
                Perm {
                    key: "ab:edit",
                    label: "建立通訊錄與編輯內容",
                },
            ],
        },
        PermGroup {
            key: "logs",
            label: "稽核日誌",
            perms: vec![
                Perm {
                    key: "logs:view",
                    label: "檢視",
                },
                Perm {
                    key: "sessions:disconnect",
                    label: "中斷遠端工作階段",
                },
                Perm {
                    key: "audits:export",
                    label: "匯出 CSV",
                },
            ],
        },
        PermGroup {
            key: "recordings",
            label: "工作階段錄影",
            perms: vec![
                Perm {
                    key: "recordings:view",
                    label: "查詢/播放/下載（角色範圍內）",
                },
                Perm {
                    key: "recordings:delete",
                    label: "刪除（角色範圍內）",
                },
                Perm {
                    key: "recordings:manage",
                    label: "啟用與保存/容量設定",
                },
            ],
        },
        PermGroup {
            key: "client-builds",
            label: "用戶端產生器",
            perms: vec![Perm {
                key: "client-builds:manage",
                label: "申請建置與下載簽署安裝檔",
            }],
        },
        PermGroup {
            key: "client-bundle",
            label: "用戶端部署封裝",
            perms: vec![Perm {
                key: "client-bundle:generate",
                label: "讀取配置與產生部署封裝／安裝檔",
            }],
        },
        PermGroup {
            key: "api-tokens",
            label: "API Token",
            perms: vec![Perm {
                key: "api-tokens:manage",
                label: "管理 API Token",
            }],
        },
        PermGroup {
            key: "oidc",
            label: "OIDC",
            perms: vec![
                Perm {
                    key: "oidc:view",
                    label: "檢視設定",
                },
                Perm {
                    key: "oidc:update",
                    label: "修改設定",
                },
            ],
        },
        PermGroup {
            key: "saml",
            label: "SAML",
            perms: vec![
                Perm {
                    key: "saml:view",
                    label: "檢視設定",
                },
                Perm {
                    key: "saml:update",
                    label: "修改設定",
                },
            ],
        },
        PermGroup {
            key: "alerts",
            label: "告警通知",
            perms: vec![Perm {
                key: "alerts:manage",
                label: "管理告警規則",
            }],
        },
        PermGroup {
            key: "ldap",
            label: "LDAP",
            perms: vec![
                Perm {
                    key: "ldap:view",
                    label: "檢視設定",
                },
                Perm {
                    key: "ldap:update",
                    label: "修改設定",
                },
            ],
        },
        PermGroup {
            key: "settings",
            label: "設定",
            perms: vec![
                Perm {
                    key: "settings:view",
                    label: "檢視",
                },
                Perm {
                    key: "settings:update",
                    label: "修改",
                },
                Perm {
                    key: "settings:relay_geo",
                    label: "地理位置中繼",
                },
            ],
        },
    ]
}

#[derive(Serialize)]
pub(crate) struct Perm {
    pub(crate) key: &'static str,
    pub(crate) label: &'static str,
}

#[derive(Serialize)]
pub(crate) struct PermGroup {
    pub(crate) key: &'static str,
    pub(crate) label: &'static str,
    pub(crate) perms: Vec<Perm>,
}

/// 回傳可用權限鍵的目錄，供前端勾選 UI 渲染。
pub async fn permissions_catalog(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "roles:list")
        .await?;
    Ok(Json(json!({ "groups": perm_catalog() })))
}

/// 角色範圍（僅 group_scoped 用）：限定可管理的使用者群組 / 設備群組，以及是否含未指派設備。
/// 群組以 guid 儲存（前端可直接使用）；`load_scope` 解析成 id 供 SQL 過濾。
#[derive(Default, Deserialize, Serialize, Clone)]
#[serde(default)]
pub struct RoleScope {
    pub user_group_guids: Vec<String>,
    pub device_group_guids: Vec<String>,
    pub include_unassigned: bool,
}

impl RoleScope {
    fn to_json_string(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

#[derive(Deserialize)]
pub struct CreateRoleReq {
    pub name: String,
    #[serde(default)]
    pub perms: String, // 逗號分隔權限鍵
    /// global / individual / group_scoped
    #[serde(default = "default_role_type")]
    pub role_type: String,
    #[serde(default)]
    pub scope: Option<RoleScope>,
}

fn default_role_type() -> String {
    "global".into()
}

#[derive(Serialize)]
pub struct RoleOut {
    pub guid: String,
    pub name: String,
    pub perms: String,
    pub role_type: String,
    pub scope: Option<RoleScope>,
}

impl From<AdminRole> for RoleOut {
    fn from(r: AdminRole) -> Self {
        Self {
            guid: r.guid,
            name: r.name,
            perms: r.perms,
            role_type: r.role_type,
            scope: r
                .scope
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok()),
        }
    }
}

pub async fn list_roles(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<RoleOut>>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "roles:list")
        .await?;
    let roles: Vec<AdminRole> = sqlx::query_as("SELECT * FROM admin_roles ORDER BY id")
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(roles.into_iter().map(RoleOut::from).collect()))
}

pub async fn create_role(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<CreateRoleReq>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "roles:create")
        .await?;
    if !session.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    if body.name.is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    if !matches!(
        body.role_type.as_str(),
        "global" | "individual" | "group_scoped"
    ) {
        return Err(ApiError::bad_request(
            "role_type 須為 global/individual/group_scoped",
        ));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    let scope = body.scope.as_ref().map(RoleScope::to_json_string);
    sqlx::query(
        "INSERT INTO admin_roles (guid, name, perms, role_type, scope) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&guid)
    .bind(&body.name)
    .bind(&body.perms)
    .bind(&body.role_type)
    .bind(scope)
    .execute(&state.pool)
    .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "role_create",
        &format!("建立管理角色 {}", body.name),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn delete_role(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "roles:delete")
        .await?;
    if !session.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    let res = sqlx::query("DELETE FROM admin_roles WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("角色不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "role_delete",
        &format!("刪除管理角色 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

pub async fn update_role(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<CreateRoleReq>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "roles:update")
        .await?;
    if !session.is_admin {
        return Err(ApiError::forbidden("Admin permission required"));
    }
    if !matches!(
        body.role_type.as_str(),
        "global" | "individual" | "group_scoped"
    ) {
        return Err(ApiError::bad_request(
            "role_type 須為 global/individual/group_scoped",
        ));
    }
    let scope = body.scope.as_ref().map(RoleScope::to_json_string);
    let res = sqlx::query(
        "UPDATE admin_roles SET name = ?, perms = ?, role_type = ?, scope = ? WHERE guid = ?",
    )
    .bind(&body.name)
    .bind(&body.perms)
    .bind(&body.role_type)
    .bind(scope)
    .bind(&guid)
    .execute(&state.pool)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("角色不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "role_update",
        &format!("更新管理角色 {}", body.name),
    )
    .await;
    Ok(Json(json!({})))
}
