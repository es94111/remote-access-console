pub mod admin_ab;
pub mod admin_audits;
pub mod admin_dashboard;
pub mod admin_devices;
pub mod admin_groups;
pub mod admin_roles;
pub mod admin_tfa;
pub mod admin_users;
pub mod client;

use axum::extract::{FromRef, FromRequestParts};
use axum::http::request::Parts;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::MySqlPool;

use crate::auth::{verify_token, Claims};
use crate::config::Config;
use crate::error::ApiError;
use crate::models::User;

/// 管理員登入（給 Web 後台用）。路徑 /api/admin/login。
#[derive(Deserialize)]
pub struct AdminLoginReq {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct AdminLoginResp {
    pub access_token: String,
    pub user: Value,
}

pub async fn admin_login(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::Json(body): axum::Json<AdminLoginReq>,
) -> Result<axum::Json<AdminLoginResp>, ApiError> {
    let user: User = sqlx::query_as("SELECT * FROM users WHERE name = ?")
        .bind(&body.username)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::bad_request("用户名或密码错误"))?;

    if !user.is_admin {
        return Err(ApiError::forbidden("非管理员账号"));
    }
    if !crate::auth::verify_password(&body.password, &user.password_hash) {
        return Err(ApiError::bad_request("用户名或密码错误"));
    }

    let token = crate::auth::sign_token(&state.cfg.jwt_secret, user.id, true, 7 * 24 * 3600)?;
    Ok(axum::Json(AdminLoginResp {
        access_token: token,
        user: json!({ "name": user.name, "display_name": user.display_name, "is_admin": user.is_admin }),
    }))
}

/// 全域共享狀態。
#[derive(Clone)]
pub struct AppState {
    pub pool: MySqlPool,
    pub cfg: Config,
}

impl AppState {
    pub fn new(pool: MySqlPool, cfg: Config) -> Self {
        Self { pool, cfg }
    }
}

/// 組裝完整路由（含管理員登入）。
/// 注意：全部路徑集中在單一 Router 註冊，避免 merge 多個含 wildcard 參數的 router 造成遮蔽。
pub fn build_router(state: AppState) -> axum::Router {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        // 管理員登入
        .route("/api/admin/login", post(admin_login))
        // 用戶端相容端點
        .route("/api/login-options", get(client::login_options))
        .route("/api/login", post(client::login))
        .route("/api/logout", post(client::logout))
        .route("/api/currentUser", post(client::current_user))
        .route("/api/ab/get", post(client::ab_get))
        .route("/api/ab", post(client::ab_set))
        .route("/api/heartbeat", post(client::heartbeat))
        .route("/api/sysinfo", post(client::sysinfo))
        .route("/api/sysinfo_ver", post(client::sysinfo_ver))
        .route("/api/switch-grant", post(client::switch_grant))
        .route("/api/record", post(client::record))
        .route("/api/plugin-sign", post(client::plugin_sign))
        .route("/api/devices/cli", post(client::devices_cli))
        .route("/api/devices/deploy", post(client::devices_deploy))
        .route("/api/audit/conn", post(client::audit_conn))
        .route("/api/audit/file", post(client::audit_file))
        // 管理端點
        .route(
            "/api/users",
            get(admin_users::list_users).post(admin_users::create_user),
        )
        .route("/api/users/:guid", delete(admin_users::delete_user))
        .route("/api/users/:guid/disable", post(admin_users::disable_user))
        .route("/api/users/:guid/enable", post(admin_users::enable_user))
        .route(
            "/api/users/:guid/group",
            post(admin_users::assign_user_group),
        )
        .route("/api/devices", get(admin_devices::list_devices))
        .route("/api/devices/:guid", delete(admin_devices::delete_device))
        .route(
            "/api/devices/:guid/disable",
            post(admin_devices::disable_device),
        )
        .route(
            "/api/devices/:guid/enable",
            post(admin_devices::enable_device),
        )
        .route(
            "/api/devices/:guid/group",
            post(admin_devices::assign_device_group),
        )
        .route("/api/audits/conn", get(admin_audits::list_conn))
        .route("/api/audits/file", get(admin_audits::list_file))
        .route("/api/audits/alarm", get(admin_audits::list_alarm))
        .route("/api/audits/console", get(admin_audits::list_console))
        .route("/api/ab/personal", get(admin_ab::personal))
        .route("/api/ab/shared/profiles", get(admin_ab::shared_profiles))
        .route("/api/ab/peers", get(admin_ab::peers))
        .route("/api/admin/ab/all", get(admin_ab::all_profiles))
        .route(
            "/api/admin/ab/:guid/permissions",
            get(admin_ab::list_permissions),
        )
        .route("/api/admin/ab/:guid/share", post(admin_ab::share))
        .route("/api/admin/ab/:guid/unshare", post(admin_ab::unshare))
        // 儀表板統計
        .route("/api/admin/dashboard/stats", get(admin_dashboard::stats))
        // 管理角色
        .route(
            "/api/admin/roles",
            get(admin_roles::list_roles).post(admin_roles::create_role),
        )
        .route("/api/admin/roles/:guid", delete(admin_roles::delete_role))
        .route("/api/admin/roles/:guid", post(admin_roles::update_role))
        // 群組與跨群組存取
        .route(
            "/api/admin/groups/users",
            get(admin_groups::list_user_groups).post(admin_groups::create_user_group),
        )
        .route(
            "/api/admin/groups/users/:guid",
            delete(admin_groups::delete_user_group),
        )
        .route(
            "/api/admin/groups/devices",
            get(admin_groups::list_device_groups).post(admin_groups::create_device_group),
        )
        .route(
            "/api/admin/groups/devices/:guid",
            delete(admin_groups::delete_device_group),
        )
        .route(
            "/api/admin/groups/access",
            get(admin_groups::list_access)
                .post(admin_groups::add_access)
                .delete(admin_groups::remove_access),
        )
        // 2FA 管理
        .route("/api/admin/users/:guid/tfa", get(admin_tfa::status))
        .route(
            "/api/admin/users/:guid/tfa/generate",
            post(admin_tfa::generate),
        )
        .route("/api/admin/users/:guid/tfa/enable", post(admin_tfa::enable))
        .route(
            "/api/admin/users/:guid/tfa/disable",
            post(admin_tfa::disable),
        )
        .with_state(state)
}

/// 從 Authorization: Bearer <token> 萃取 claims 的 axum extractor。
pub struct AuthUser(pub Claims);

#[async_trait::async_trait]
impl<S> FromRequestParts<S> for AuthUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let state = AppState::from_ref(state);
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?
            .to_str()
            .map_err(|_| ApiError::unauthorized("Invalid token"))?;

        let token = header
            .strip_prefix("Bearer ")
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?;

        let claims = verify_token(&state.cfg.jwt_secret, token).map_err(|_| ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "Invalid token".into(),
        })?;

        Ok(Self(claims))
    }
}

/// 要求管理員權限。
pub struct AdminUser(pub Claims);

#[async_trait::async_trait]
impl<S> FromRequestParts<S> for AdminUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);
        // 直接萃取消費者 token（與 AuthUser 相同邏輯）
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?
            .to_str()
            .map_err(|_| ApiError::unauthorized("Invalid token"))?;
        let token = header
            .strip_prefix("Bearer ")
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?;
        let claims = verify_token(&app_state.cfg.jwt_secret, token).map_err(|_| ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "Invalid token".into(),
        })?;
        if !claims.is_admin {
            return Err(ApiError::forbidden("Admin permission required"));
        }
        Ok(Self(claims))
    }
}
