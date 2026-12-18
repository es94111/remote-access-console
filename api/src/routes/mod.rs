pub mod admin_ab;
pub mod admin_alarm_rules;
pub mod admin_apitokens;
pub mod admin_audits;
pub mod admin_branding;
pub mod admin_client_config;
pub mod admin_control_roles;
pub mod admin_dashboard;
pub mod admin_devices;
pub mod admin_groups;
pub mod admin_invites;
pub mod admin_ldap;
pub mod admin_me;
pub mod admin_oidc;
pub mod admin_relay;
pub mod admin_roles;
pub mod admin_saml;
pub mod admin_settings;
pub mod admin_strategies;
pub mod admin_tfa;
pub mod admin_users;
pub mod client;
pub mod client_builds;
pub mod compliance;
#[cfg(test)]
mod contract_tests;
pub mod managed;
mod oidc_login;
pub mod ratelimit;
pub mod recordings;
mod strategy_catalog;

use axum::extract::{FromRef, FromRequestParts};
use axum::http::StatusCode;
use axum::http::{request::Parts, Extensions, HeaderMap};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::MySqlPool;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use crate::auth::{verify_token, Claims};
use crate::config::Config;
use crate::error::ApiError;

pub(super) const DEVICE_SIGHTING_RETENTION_DAYS: i64 = 30;

/// 管理員登入（給 Web 後台用）。路徑 /api/admin/login。
/// 2FA 續接：若使用者已啟用 TOTP，第一次登入回 type:"tfa_required"，
/// 前端帶 tfaCode 再 POST 一次完成登入。
/// 注意：官方 RustDesk 用戶端的 /api/login 續接回 email_check + tfa_type（見 client.rs login），
/// 此處 tfa_required 僅供 Web 主控台前端（Login.tsx）使用。
#[derive(Deserialize)]
#[allow(non_snake_case)]
pub struct AdminLoginReq {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub tfaCode: Option<String>,
    /// Email 登入驗證碼（email_2fa 續接）
    #[serde(default)]
    pub verificationCode: Option<String>,
}

pub async fn admin_login(
    axum::extract::State(state): axum::extract::State<AppState>,
    ClientIp(ip): ClientIp,
    axum::Json(body): axum::Json<AdminLoginReq>,
) -> Result<axum::Json<Value>, ApiError> {
    // A-H1：鎖定檢查必須在密碼驗證之前（與 /api/login 一致），否則鎖定形同虛設。
    if client::check_login_locked(&state, &body.username).await {
        return Err(ApiError::forbidden(
            "Too many failed attempts, please try later",
        ));
    }
    let Some(user) = admin_ldap::authenticate(&state, &body.username, &body.password).await? else {
        client::detect_brute_force(&state, &body.username).await;
        return Err(ApiError::bad_request("使用者名稱或密碼錯誤"));
    };
    if user.status == 0 {
        return Err(ApiError::forbidden("Account disabled"));
    }
    client::require_login_ip(&state, &user, &ip).await?;

    // TOTP 強制：若管理員已啟用強制，未啟用 2FA 的使用者登入被拒（與 /api/login 一致）
    if client::tfa_enforced(&state).await && !user.tfa_enabled {
        return Err(ApiError::forbidden(
            "Two-factor authentication required, please enable 2FA first",
        ));
    }

    // 2FA：若使用者已啟用 TOTP，且本次未帶 tfaCode，則要求 2FA。
    let tfa_code = body.tfaCode.as_deref().unwrap_or("");
    if user.tfa_enabled && tfa_code.is_empty() {
        return Ok(axum::Json(json!({
            "type": "tfa_required",
            "user": {
                "name": user.name,
                "display_name": user.display_name,
                "is_admin": user.is_admin,
                "timezone": user.timezone,
            }
        })));
    }

    // 若帶了 tfaCode，驗證 TOTP 或備用碼。
    // 安全：驗證失敗需計入失敗登入並檢查鎖定。否則擁有密碼的攻擊者可對 6 位
    // TOTP 無限制暴力破解（與 client::tfa_continuation_login 行為一致）。
    if user.tfa_enabled {
        let otp_ok =
            crate::tfa::verify_otp(&crate::secret::totp_plaintext(&user.tfa_secret), tfa_code);
        let backup_ok = client::verify_backup_code(&state, user.id, tfa_code).await;
        if !otp_ok && !backup_ok {
            client::detect_brute_force(&state, &user.name).await;
            if client::check_login_locked(&state, &user.name).await {
                return Err(ApiError::forbidden(
                    "Too many failed attempts, please try later",
                ));
            }
            return Err(ApiError::bad_request("驗證碼錯誤"));
        }
    }

    // Email 登入驗證（2FA）：TOTP 啟用後此設定不作用。
    // 啟用 email_2fa 的使用者，第一次登入回 type:"email_check" 並寄驗證碼；
    // 帶 verificationCode 再 POST 一次完成登入。
    let email_2fa = user.email_2fa_enabled
        && !user.email.is_empty()
        && user.email_verified
        && !user.tfa_enabled;
    if email_2fa {
        let code = body.verificationCode.as_deref().unwrap_or("");
        if code.is_empty() {
            client::send_login_code(&state, &user.email).await?;
            return Ok(axum::Json(json!({
                "type": "email_check",
                "user": {
                    "name": user.name,
                    "display_name": user.display_name,
                    "is_admin": user.is_admin,
                    "timezone": user.timezone,
                }
            })));
        }
        let ok = client::verify_login_code(&state, &user.email, code).await?;
        if !ok {
            // 安全：Email 驗證碼同為 6 位數字，失敗也需計入鎖定，避免暴力破解。
            client::detect_brute_force(&state, &user.name).await;
            if client::check_login_locked(&state, &user.name).await {
                return Err(ApiError::forbidden(
                    "Too many failed attempts, please try later",
                ));
            }
            return Err(ApiError::bad_request("驗證碼錯誤或已過期"));
        }
    }

    let token = crate::auth::sign_token(
        &state.cfg.jwt_secret,
        user.id,
        user.is_admin,
        user.token_version,
        crate::auth::JWT_TTL_SECS,
    )?;
    let perms = load_perms(&state.pool, user.id, user.is_admin).await;
    log_console(
        &state.pool,
        user.id,
        "user_login",
        &format!("{} 登入管理主控台", user.name),
    )
    .await;
    Ok(axum::Json(json!({
        "access_token": token,
        "type": "access_token",
        "user": {
            "name": user.name,
            "display_name": user.display_name,
            "is_admin": user.is_admin,
            "permissions": perms,
            "timezone": user.timezone,
        }
    })))
}

/// 全域共享狀態。
#[derive(Clone)]
pub struct AppState {
    pub pool: MySqlPool,
    pub cfg: Config,
    pub geoip: crate::geoip::GeoIpResolver,
    pub geoip_refresher: std::sync::Arc<dyn crate::geoip::GeoIpRefresher>,
    pub windows_installer_provider:
        std::sync::Arc<dyn admin_client_config::WindowsInstallerProvider>,
    pub(crate) relay_health: admin_relay::RelayHealth,
    pub(crate) core_token: Option<String>,
    pub(crate) build_storage: Option<client_builds::BuildStorage>,
    /// 錄影並行上傳上限（防多支大檔同時 spool 塞爆磁碟）
    pub(crate) recording_uploads: std::sync::Arc<tokio::sync::Semaphore>,
    /// 錄影在途 spool 位元組（review2-B N-07）：預檢時計入，避免並行上傳
    /// 同時通過同一份用量快照；每支上傳以 max_file_bytes 預留。
    pub(crate) recording_inflight_bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// 用戶端安裝包並行上傳上限（防多路 spool 塞爆磁碟）
    pub(crate) build_uploads: std::sync::Arc<tokio::sync::Semaphore>,
    /// switch-grant 已用簽章（簽章 -> 過期時間），防時間窗內重放。
    pub(crate) switch_grant_seen:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, i64>>>,
    pub(crate) rate_limiter: ratelimit::RateLimiter,
}

impl AppState {
    pub fn new(pool: MySqlPool, cfg: Config) -> Self {
        Self::with_services(
            pool,
            cfg,
            std::sync::Arc::new(crate::geoip::NetworkGeoIpRefresher),
            std::sync::Arc::new(admin_client_config::NetworkWindowsInstallerProvider),
        )
    }

    /// 建立狀態並指定 GeoIP 更新服務；供離線測試替換外部下載實作。
    pub fn with_geoip_refresher(
        pool: MySqlPool,
        cfg: Config,
        geoip_refresher: std::sync::Arc<dyn crate::geoip::GeoIpRefresher>,
    ) -> Self {
        Self::with_services(
            pool,
            cfg,
            geoip_refresher,
            std::sync::Arc::new(admin_client_config::NetworkWindowsInstallerProvider),
        )
    }

    /// 建立狀態並指定外部下載服務；離線整合測試可提供固定回應。
    pub fn with_services(
        pool: MySqlPool,
        cfg: Config,
        geoip_refresher: std::sync::Arc<dyn crate::geoip::GeoIpRefresher>,
        windows_installer_provider: std::sync::Arc<
            dyn admin_client_config::WindowsInstallerProvider,
        >,
    ) -> Self {
        // 啟動時設定可逆加密金鑰（TOTP 密鑰、settings 密鑰用；見 secret.rs）。
        crate::secret::init_from_config(&cfg);
        let core_token = cfg
            .core_token
            .as_ref()
            .filter(|token| token.trim() == *token && token.len() >= 32)
            .cloned();
        let build_storage = client_builds::BuildStorage::from_config(&cfg);
        Self {
            pool,
            cfg,
            geoip: crate::geoip::GeoIpResolver::new(),
            geoip_refresher,
            windows_installer_provider,
            relay_health: admin_relay::RelayHealth::default(),
            core_token,
            build_storage,
            recording_uploads: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            recording_inflight_bytes: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            build_uploads: std::sync::Arc::new(tokio::sync::Semaphore::new(2)),
            switch_grant_seen: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            rate_limiter: ratelimit::RateLimiter::from_env(),
        }
    }
}

/// 組裝完整路由（含管理員登入）。
/// 注意：全部路徑集中在單一 Router 註冊，避免 merge 多個含 wildcard 參數的 router 造成遮蔽。
pub fn build_router(state: AppState) -> axum::Router {
    use axum::routing::{delete, get, post, put};
    axum::Router::new()
        // 管理員登入
        .route("/api/admin/login", post(admin_login))
        // 用戶端相容端點
        .route("/api/login-options", get(oidc_login::native_options))
        .route("/api/admin/login-options", get(client::login_options))
        .route("/api/login", post(client::login))
        .route("/api/login/email-code", post(client::send_email_code))
        // OIDC 登入流程
        .route("/api/oauth/redirect", get(oidc_login::browser_start))
        .route("/api/oauth/callback", get(oidc_login::callback))
        .route("/api/oauth/mfa", post(oidc_login::complete_mfa))
        .route("/api/oidc/auth", post(oidc_login::native_start))
        .route("/api/oidc/auth-query", get(oidc_login::native_query))
        .route("/api/logout", post(client::logout))
        .route("/api/currentUser", post(client::current_user))
        .route("/api/ab/get", post(client::ab_get))
        .route("/api/ab", get(client::ab_get_legacy).post(client::ab_set))
        .route("/api/heartbeat", post(client::heartbeat))
        .route("/api/sysinfo", post(client::sysinfo))
        .route("/api/sysinfo_ver", post(client::sysinfo_ver))
        .route("/api/peers", get(client::accessible_peers))
        .route(
            "/api/device-group/accessible",
            get(client::accessible_device_groups),
        )
        .route("/api/switch-grant", post(client::switch_grant))
        .route("/api/record", post(recordings::upload))
        .route("/api/admin/recordings", get(recordings::list))
        .route(
            "/api/admin/recordings/settings",
            get(recordings::get_settings).post(recordings::set_settings),
        )
        .route(
            "/api/admin/recordings/{id}/playback-token",
            post(recordings::playback_token),
        )
        .route(
            "/api/admin/recordings/{id}/content",
            get(recordings::content),
        )
        .route("/api/admin/recordings/{id}", delete(recordings::delete))
        .route("/api/plugin-sign", post(client::plugin_sign))
        .route("/api/client-config", get(client::client_config))
        .route(
            "/api/admin/client-builds",
            get(client_builds::list).post(client_builds::create),
        )
        .route(
            "/api/admin/client-builds/preview",
            get(client_builds::preview),
        )
        .route(
            "/api/admin/client-builds/{id}/download",
            get(client_builds::download),
        )
        .route(
            "/api/admin/client-builds/{id}/cancel",
            post(client_builds::cancel),
        )
        .route(
            "/api/admin/client-builds/{id}/retry",
            post(client_builds::retry),
        )
        .route(
            "/api/admin/client-builds/{id}",
            delete(client_builds::delete_build),
        )
        .route(
            "/api/internal/client-builds/claim",
            post(client_builds::claim),
        )
        .route(
            "/api/internal/client-builds/{id}/artifact",
            get(client_builds::receipt).put(client_builds::upload),
        )
        .route(
            "/api/internal/client-builds/{id}/failure",
            post(client_builds::failure),
        )
        .route(
            "/api/internal/client-builds/{id}/progress",
            post(client_builds::progress),
        )
        .route("/api/devices/cli", post(client::devices_cli))
        .route("/api/devices/deploy", post(client::devices_deploy))
        .route("/api/admin/device-enrollment", post(managed::issue_ticket))
        .route("/api/managed/heartbeat", post(managed::heartbeat))
        .route("/api/managed/event", post(managed::event))
        .route("/api/admin/sessions", get(managed::list_sessions))
        .route(
            "/api/admin/sessions/{id}/disconnect",
            post(managed::disconnect),
        )
        .route("/api/internal/core/register", post(managed::core_register))
        .route(
            "/api/internal/core/authorize",
            post(managed::core_authorize),
        )
        .route("/api/internal/core/relay", post(managed::relay_admission))
        .route("/api/internal/core/relay-link", post(managed::relay_link))
        .route("/api/audit/conn", post(client::audit_conn))
        .route("/api/audit/conn/active", get(client::audit_conn_active))
        .route("/api/audit", put(client::audit_update_note))
        .route("/api/audit/file", post(client::audit_file))
        .route("/api/audit/alarm", post(client::audit_alarm))
        .route("/api/audit/console", post(client::audit_console))
        // 管理端點
        .route(
            "/api/users",
            get(admin_users::list_users).post(admin_users::create_user),
        )
        .route("/api/users/{guid}", delete(admin_users::delete_user))
        .route("/api/users/{guid}/disable", post(admin_users::disable_user))
        .route("/api/users/{guid}/enable", post(admin_users::enable_user))
        .route(
            "/api/users/{guid}/group",
            post(admin_users::assign_user_group),
        )
        .route(
            "/api/users/{guid}/force-logout",
            post(admin_users::force_logout),
        )
        .route(
            "/api/users/{guid}/role",
            post(admin_users::assign_user_role),
        )
        .route(
            "/api/users/{guid}/admin-roles",
            get(admin_users::list_user_roles).post(admin_users::set_user_roles),
        )
        .route(
            "/api/users/{guid}/assign-devices",
            post(admin_users::assign_devices_to_user),
        )
        .route(
            "/api/users/{guid}/email-2fa",
            post(admin_users::set_email_2fa),
        )
        .route(
            "/api/users/{guid}/ip-whitelist",
            post(admin_users::set_ip_whitelist),
        )
        .route("/api/devices", get(admin_devices::list_devices))
        .route(
            "/api/admin/device-sightings",
            get(admin_devices::list_device_sightings),
        )
        .route(
            "/api/admin/device-sightings/{guid}/approve",
            post(admin_devices::approve_device_sighting),
        )
        .route("/api/devices/{guid}", delete(admin_devices::delete_device))
        .route(
            "/api/devices/{guid}/disable",
            post(admin_devices::disable_device),
        )
        .route(
            "/api/devices/{guid}/enable",
            post(admin_devices::enable_device),
        )
        .route(
            "/api/devices/{guid}/group",
            post(admin_devices::assign_device_group),
        )
        .route("/api/audits/conn", get(admin_audits::list_conn))
        .route("/api/audits/file", get(admin_audits::list_file))
        .route("/api/audits/alarm", get(admin_audits::list_alarm))
        .route("/api/audits/console", get(admin_audits::list_console))
        // 稽核 CSV 匯出
        .route("/api/audits/export/{kind}", get(admin_audits::export_csv))
        // 連線備註編輯
        .route("/api/audits/{id}/note", post(admin_audits::set_note))
        // API Token 管理
        .route(
            "/api/admin/api-tokens",
            get(admin_apitokens::list_tokens).post(admin_apitokens::create_token),
        )
        .route(
            "/api/admin/api-tokens/{guid}",
            delete(admin_apitokens::delete_token),
        )
        // 以 API token 程式化查詢稽核日誌（不需 Bearer）
        .route("/api/audits/query", get(admin_apitokens::query_by_token))
        .route("/api/ab/settings", post(admin_ab::settings))
        .route(
            "/api/ab/personal",
            get(admin_ab::personal).post(admin_ab::personal_guid),
        )
        .route(
            "/api/ab/shared/profiles",
            get(admin_ab::shared_profiles).post(admin_ab::shared_profiles_client),
        )
        .route(
            "/api/ab/peers",
            get(admin_ab::peers).post(admin_ab::client_peers),
        )
        .route("/api/admin/ab/all", get(admin_ab::all_profiles))
        .route("/api/admin/ab", post(admin_ab::create_shared))
        .route(
            "/api/admin/ab/{guid}",
            axum::routing::patch(admin_ab::update_shared).delete(admin_ab::delete_shared),
        )
        .route(
            "/api/admin/ab/{guid}/peers/import",
            post(admin_ab::import_devices),
        )
        .route(
            "/api/admin/ab/{guid}/permissions",
            get(admin_ab::list_permissions),
        )
        .route("/api/admin/ab/{guid}/share", post(admin_ab::share))
        .route("/api/admin/ab/{guid}/unshare", post(admin_ab::unshare))
        .route(
            "/api/admin/ab/{guid}/password",
            post(admin_ab::set_ab_password),
        )
        // 通訊錄內容（tags / peers）CRUD
        .route(
            "/api/ab/tags/{guid}",
            get(admin_ab::list_tags).post(admin_ab::list_tags_client),
        )
        .route("/api/ab/tag/add/{guid}", post(admin_ab::add_tag))
        .route(
            "/api/ab/tag/update/{guid}",
            post(admin_ab::update_tag).put(admin_ab::update_tag),
        )
        .route(
            "/api/ab/tag/rename/{guid}",
            axum::routing::put(admin_ab::rename_tag),
        )
        .route("/api/ab/tag/{guid}", delete(admin_ab::delete_tag))
        .route("/api/ab/peers/{guid}", get(admin_ab::list_peers))
        .route("/api/ab/peer/add/{guid}", post(admin_ab::add_peer))
        .route(
            "/api/ab/peer/update/{guid}",
            post(admin_ab::update_peer).put(admin_ab::update_peer),
        )
        .route("/api/ab/peer/{guid}", delete(admin_ab::delete_peer))
        .route("/api/ab/{guid}/trash", get(admin_ab::list_trash))
        .route("/api/ab/{guid}/restore", post(admin_ab::restore_peer))
        .route(
            "/api/ab/{guid}/trash/{peer_id}",
            delete(admin_ab::purge_peer),
        )
        // 儀表板統計
        .route("/api/admin/dashboard/stats", get(admin_dashboard::stats))
        // 使用者邀請
        .route(
            "/api/admin/invites",
            get(admin_invites::list_invites).post(admin_invites::create_invite),
        )
        .route(
            "/api/admin/invites/{id}",
            delete(admin_invites::revoke_invite),
        )
        .route(
            "/api/admin/invites/{id}/send",
            post(admin_invites::send_invite),
        )
        .route("/api/invite/register", post(admin_invites::register))
        // 管理角色
        .route(
            "/api/admin/roles",
            get(admin_roles::list_roles).post(admin_roles::create_role),
        )
        .route("/api/admin/roles/{guid}", delete(admin_roles::delete_role))
        .route("/api/admin/roles/{guid}", post(admin_roles::update_role))
        // 可用權限鍵目錄（供前端勾選 UI）
        .route(
            "/api/admin/permissions/catalog",
            get(admin_roles::permissions_catalog),
        )
        // 群組與跨群組存取
        .route(
            "/api/admin/groups/users",
            get(admin_groups::list_user_groups).post(admin_groups::create_user_group),
        )
        .route(
            "/api/admin/groups/users/{guid}",
            delete(admin_groups::delete_user_group),
        )
        .route(
            "/api/admin/groups/devices",
            get(admin_groups::list_device_groups).post(admin_groups::create_device_group),
        )
        .route(
            "/api/admin/groups/devices/{guid}",
            delete(admin_groups::delete_device_group).put(admin_groups::update_device_group),
        )
        .route(
            "/api/admin/groups/access",
            get(admin_groups::list_access)
                .post(admin_groups::add_access)
                .delete(admin_groups::remove_access),
        )
        // 設備群組存取權限（使用者/使用者群組可存取哪些設備群組）
        .route(
            "/api/admin/groups/device-access",
            get(admin_groups::list_device_group_access)
                .post(admin_groups::add_device_group_access)
                .delete(admin_groups::remove_device_group_access),
        )
        // 策略
        .route(
            "/api/admin/strategies",
            get(admin_strategies::list_strategies).post(admin_strategies::create_strategy),
        )
        .route(
            "/api/admin/strategies/catalog",
            get(admin_strategies::catalog),
        )
        .route(
            "/api/admin/strategies/{guid}",
            put(admin_strategies::update_strategy),
        )
        .route(
            "/api/admin/strategies/{guid}",
            delete(admin_strategies::delete_strategy),
        )
        .route(
            "/api/admin/strategies/{guid}/assign",
            post(admin_strategies::assign_strategy).delete(admin_strategies::unassign_strategy),
        )
        .route(
            "/api/admin/strategies/{guid}/assignments",
            get(admin_strategies::list_assignments),
        )
        .route(
            "/api/admin/strategies/{guid}/duplicate",
            post(admin_strategies::duplicate_strategy),
        )
        // 控制角色
        .route(
            "/api/admin/control-roles",
            get(admin_control_roles::list_control_roles)
                .post(admin_control_roles::create_control_role),
        )
        .route(
            "/api/admin/control-roles/catalog",
            get(admin_control_roles::catalog),
        )
        .route(
            "/api/admin/control-roles/{guid}",
            put(admin_control_roles::update_control_role)
                .delete(admin_control_roles::delete_control_role),
        )
        .route(
            "/api/admin/users/{guid}/control-role",
            get(admin_control_roles::get_user_control_role)
                .post(admin_control_roles::assign_user_control_role),
        )
        // 全域設定（審計輪替）
        .route(
            "/api/admin/settings/audit-retention",
            get(admin_settings::get_audit_retention).post(admin_settings::set_audit_retention),
        )
        // 其他開關
        .route(
            "/api/admin/settings/other",
            get(admin_settings::get_other_switches).post(admin_settings::set_other_switches),
        )
        .route(
            "/api/admin/settings/deployment-preset",
            get(admin_settings::get_deployment_preset).post(admin_settings::set_deployment_preset),
        )
        // 2FA 管理
        .route("/api/admin/users/{guid}/tfa", get(admin_tfa::status))
        .route(
            "/api/admin/users/{guid}/tfa/generate",
            post(admin_tfa::generate),
        )
        .route(
            "/api/admin/users/{guid}/tfa/enable",
            post(admin_tfa::enable),
        )
        .route(
            "/api/admin/users/{guid}/tfa/disable",
            post(admin_tfa::disable),
        )
        .route(
            "/api/admin/users/{guid}/tfa/backup-codes",
            post(admin_tfa::generate_backup_codes),
        )
        // TOTP 強制
        .route(
            "/api/admin/settings/tfa-enforced",
            get(admin_settings::get_tfa_enforced).post(admin_settings::set_tfa_enforced),
        )
        // 登入策略
        .route(
            "/api/admin/settings/login-policy",
            get(admin_settings::get_login_policy).post(admin_settings::set_login_policy),
        )
        // SMTP
        .route(
            "/api/admin/settings/smtp",
            get(admin_settings::get_smtp_config).post(admin_settings::set_smtp_config),
        )
        .route(
            "/api/admin/settings/smtp/test",
            post(admin_settings::test_smtp),
        )
        // 寄信紀錄與狀態查詢
        .route(
            "/api/admin/settings/emails",
            get(admin_settings::list_email_logs),
        )
        .route(
            "/api/admin/settings/emails/{id}/status",
            get(admin_settings::email_log_status),
        )
        // 中繼伺服器設定
        .route(
            "/api/admin/settings/relay",
            get(admin_relay::get_relay_config).post(admin_relay::set_relay_config),
        )
        // 用戶端配置字串與 hbbs 公開金鑰
        .route(
            "/api/admin/settings/client-config",
            get(admin_client_config::get_client_config),
        )
        .route(
            "/api/admin/settings/client-bundle",
            post(admin_client_config::generate_client_bundle),
        )
        .route(
            "/api/admin/settings/client-installer/windows",
            post(admin_client_config::generate_windows_installer_bundle),
        )
        .route(
            "/api/admin/settings/hbbs-key",
            post(admin_client_config::set_hbbs_key),
        )
        // GeoIP 庫狀態與手動更新（地理位置中繼自動選擇用）
        .route(
            "/api/admin/settings/relay/geoip-status",
            get(admin_relay::get_geoip_status),
        )
        .route(
            "/api/admin/settings/relay/refresh-geoip",
            post(admin_relay::refresh_geoip_config),
        )
        // OIDC 設定
        .route(
            "/api/admin/settings/oidc",
            get(admin_oidc::get_oidc_config).post(admin_oidc::set_oidc_config),
        )
        .route("/api/admin/settings/oidc/test", post(admin_oidc::test_oidc))
        // LDAP 設定
        .route(
            "/api/admin/settings/ldap",
            get(admin_ldap::get_ldap_config).post(admin_ldap::set_ldap_config),
        )
        .route("/api/admin/settings/ldap/test", post(admin_ldap::test_ldap))
        // 自訂品牌（白標）
        .route("/api/branding", get(admin_branding::public_branding))
        .route(
            "/api/admin/settings/branding",
            get(admin_branding::get_branding).post(admin_branding::set_branding),
        )
        // SAML SSO 登入流程
        .route("/api/saml/redirect", get(client::saml_redirect))
        .route("/api/saml/acs", post(client::saml_acs))
        // SAML 設定
        .route(
            "/api/admin/settings/saml",
            get(admin_saml::get_saml_config).post(admin_saml::set_saml_config),
        )
        .route("/api/admin/settings/saml/test", post(admin_saml::test_saml))
        // SAML 預綁定（review2-A N2：僅管理員；未綁定管理員無法經 SAML 登入）
        .route(
            "/api/admin/settings/saml/bindings",
            get(admin_saml::list_saml_bindings).post(admin_saml::create_saml_binding),
        )
        .route(
            "/api/admin/settings/saml/bindings/{identity_hash}",
            delete(admin_saml::delete_saml_binding),
        )
        // 告警通知規則
        .route(
            "/api/admin/alarm-rules",
            get(admin_alarm_rules::list).post(admin_alarm_rules::create),
        )
        .route(
            "/api/admin/alarm-rules/{guid}",
            put(admin_alarm_rules::update).delete(admin_alarm_rules::delete),
        )
        .route(
            "/api/admin/alarm-rules/{guid}/test",
            post(admin_alarm_rules::test_rule),
        )
        // 設備連線歷史
        .route(
            "/api/devices/{guid}/history",
            get(admin_devices::device_history),
        )
        // 設定備份/還原
        .route(
            "/api/admin/settings/export",
            get(admin_settings::export_settings),
        )
        .route(
            "/api/admin/settings/import",
            post(admin_settings::import_settings),
        )
        .route("/api/admin/mode", get(admin_settings::deployment_mode))
        // 目前登入者的個人偏好（時區）
        .route(
            "/api/admin/me/timezone",
            get(admin_me::get_my_timezone).post(admin_me::set_my_timezone),
        )
        .route(
            "/api/admin/me/tfa",
            get(admin_me::my_tfa).delete(admin_me::disable_my_tfa),
        )
        .route("/api/admin/me/tfa/prepare", post(admin_me::prepare_my_tfa))
        .route("/api/admin/me/tfa/confirm", post(admin_me::confirm_my_tfa))
        // Health check（公開，探活用）
        .route("/api/health", get(admin_settings::health_check))
        .route("/api/admin/security/rate-limit", get(ratelimit::stats))
        // 授權合規頁與 AGPL 對應原始碼（未登入可存取，AGPL-3.0 §13）
        .route("/api/compliance", get(compliance::compliance_page))
        .route("/api/compliance/source.zip", get(compliance::source_zip))
        .route("/api/compliance/AGPL-3.0.txt", get(compliance::agpl_text))
        // 未註冊路徑／方法不符也回統一錯誤信封（官方用戶端只解析 {"error": ...}）
        .fallback(|| async { ApiError::not_found("Not found") })
        .method_not_allowed_fallback(|| async {
            ApiError::from_status_message(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed")
        })
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            ratelimit::middleware,
        ))
        .layer(axum::middleware::from_fn(crate::error::error_envelope))
        .with_state(state)
}

/// 驗證 JWT 持有者的 DB 狀態：token_version、status，以及 DB 的 is_admin
/// 必須與 JWT claim 一致（A-L1：否則降權後舊 JWT 在有效期內仍具管理員權限，
/// 且降權操作不會遞增 token_version）。四個 extractor 共用此檢查。
async fn verify_jwt_account(pool: &MySqlPool, claims: &Claims) -> bool {
    let row: Option<(i32, i8, bool)> =
        sqlx::query_as("SELECT token_version, status, is_admin FROM users WHERE id = ?")
            .bind(claims.sub)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    matches!(row, Some((db_ver, status, db_admin))
        if db_ver == claims.ver && status != 0 && db_admin == claims.is_admin)
}

/// 從 Authorization: Bearer <token> 萃取 claims 的 axum extractor。
pub struct AuthUser(pub Claims);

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
            retry_after_seconds: None,
        })?;

        // 強制登出／停用／降權檢查：比對 DB 的 token_version、status 與 is_admin。
        if !verify_jwt_account(&state.pool, &claims).await {
            return Err(ApiError {
                status: StatusCode::UNAUTHORIZED,
                message: "Invalid token".into(),
                retry_after_seconds: None,
            });
        }

        Ok(Self(claims))
    }
}

/// 要求管理員權限。
pub struct AdminUser(pub Claims);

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
            retry_after_seconds: None,
        })?;
        if !claims.is_admin {
            return Err(ApiError::forbidden("Admin permission required"));
        }

        // 強制登出／停用／降權檢查（見 verify_jwt_account）。
        if !verify_jwt_account(&app_state.pool, &claims).await {
            return Err(ApiError::unauthorized("Invalid token"));
        }

        Ok(Self(claims))
    }
}

/// 由 TCP 來源和受信任的反向代理推導用戶端 IP。
pub struct ClientIp(pub String);

impl<S> FromRequestParts<S> for ClientIp
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);
        resolve_client_ip(&parts.headers, &parts.extensions, &app_state.cfg).map(Self)
    }
}

/// 共用 ClientIp extractor 與限流 middleware 的來源推導，維持相同的 XFF 驗證規則。
pub(crate) fn resolve_client_ip(
    headers: &HeaderMap,
    extensions: &Extensions,
    cfg: &Config,
) -> Result<String, ApiError> {
    let mut ip = extensions
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_canonical())
        .unwrap_or(Ipv4Addr::UNSPECIFIED.into());
    let trusted = |address| {
        cfg.trusted_proxy_cidrs
            .iter()
            .any(|net| net.contains(&address))
    };
    if trusted(ip) {
        let forwarded: Vec<_> = headers.get_all("x-forwarded-for").iter().collect();
        let invalid = || ApiError::bad_request("代理提供的來源 IP 格式無效");
        // Inspect hops nearest to the API first; a client may control the prefix.
        for header in forwarded.into_iter().rev() {
            if !trusted(ip) {
                break;
            }
            for hop in header.to_str().map_err(|_| invalid())?.rsplit(',') {
                if !trusted(ip) {
                    break;
                }
                ip = hop
                    .trim()
                    .parse::<IpAddr>()
                    .map_err(|_| invalid())?
                    .to_canonical();
            }
        }
    }
    Ok(ip.to_string())
}

/// 主控台使用者：任何已登入使用者（管理員或具角色的非管理員）。
/// 與 AdminUser 不同，此 extractor 不要求 is_admin，供角色權限委派使用。
pub struct ConsoleUser(pub Claims);

impl<S> FromRequestParts<S> for ConsoleUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);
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
            retry_after_seconds: None,
        })?;

        // 強制登出／停用／降權檢查（見 verify_jwt_account）。
        if !verify_jwt_account(&app_state.pool, &claims).await {
            return Err(ApiError::unauthorized("Invalid token"));
        }

        Ok(Self(claims))
    }
}

/// 主控台工作階段：JWT 使用者或 API token。
/// - `sub`/`is_admin`：JWT = 使用者本身；API token = 建立者身分。
/// - `token_perms`：`Some` 表示以 API token 認證，權限以此為準（不能靠 is_admin 跳過）。
pub struct Session {
    pub sub: i64,
    pub is_admin: bool,
    pub token_perms: Option<Vec<String>>,
}

impl Session {
    /// 檢查權限。
    /// - token 有指定權限（非空）：權限以此為準，不含該鍵即 403（不因 is_admin 跳過）。
    /// - token 未指定權限（空，相容舊 token）：沿用建立者的角色權限（`require_perm`）。
    /// - JWT 使用者：沿用角色權限（管理員全權）。
    pub async fn require_perm(
        &self,
        pool: &MySqlPool,
        perm: &str,
    ) -> Result<Vec<String>, ApiError> {
        if let Some(tp) = &self.token_perms {
            if !tp.is_empty() {
                if !tp.iter().any(|p| p == perm) {
                    return Err(ApiError::forbidden("Insufficient permission"));
                }
                require_perm(pool, self.sub, self.is_admin, perm).await?;
                return Ok(tp.clone());
            }
            // 空權限 token：沿用建立者權限（向後相容）。
        }
        require_perm(pool, self.sub, self.is_admin, perm).await
    }

    /// 已有 JWT 依原有權限，API token 必須針對新增的操作明示授權。
    pub async fn require_explicit_perm(
        &self,
        pool: &MySqlPool,
        perm: &str,
    ) -> Result<Vec<String>, ApiError> {
        if self.token_perms.as_ref().is_some_and(Vec::is_empty) {
            return Err(ApiError::forbidden("API Token 需具備此操作的明示權限"));
        }
        self.require_perm(pool, perm).await
    }

    /// 依角色範圍檢查資源（與 `require_user_in_scope` / `require_device_in_scope` 同語意，
    /// 但接受 Session）。token 以建立者身分套用範圍。
    pub async fn require_user_in_scope(
        &self,
        pool: &MySqlPool,
        target_guid: &str,
    ) -> Result<i64, ApiError> {
        require_user_in_scope(pool, self.sub, self.is_admin, target_guid).await
    }

    pub async fn require_device_in_scope(
        &self,
        pool: &MySqlPool,
        target_guid: &str,
    ) -> Result<i64, ApiError> {
        require_device_in_scope(pool, self.sub, self.is_admin, target_guid).await
    }

    /// 設備群組須在管理範圍內（E-02/E-03/E-09）：管理員或 global 角色直接通過；
    /// group_scoped 角色須含該群組 id。回傳群組 id，不存在回 404。
    pub async fn require_device_group_in_scope(
        &self,
        pool: &MySqlPool,
        group_guid: &str,
    ) -> Result<i64, ApiError> {
        let row: Option<(i64,)> = sqlx::query_as("SELECT id FROM device_groups WHERE guid = ?")
            .bind(group_guid)
            .fetch_optional(pool)
            .await?;
        let Some((id,)) = row else {
            return Err(ApiError::not_found("設備群組不存在"));
        };
        if self.is_admin {
            return Ok(id);
        }
        let scope = load_scope(pool, self.sub, false).await;
        if scope.has_global || scope.device_group_ids.contains(&id) {
            Ok(id)
        } else {
            Err(ApiError::forbidden("不在管理範圍內"))
        }
    }

    /// 使用者群組須在管理範圍內（E-02）：管理員或 global 角色直接通過；
    /// group_scoped 角色須含該群組 id。回傳群組 id，不存在回 404。
    pub async fn require_user_group_in_scope(
        &self,
        pool: &MySqlPool,
        group_guid: &str,
    ) -> Result<i64, ApiError> {
        let row: Option<(i64,)> = sqlx::query_as("SELECT id FROM user_groups WHERE guid = ?")
            .bind(group_guid)
            .fetch_optional(pool)
            .await?;
        let Some((id,)) = row else {
            return Err(ApiError::not_found("使用者群組不存在"));
        };
        if self.is_admin {
            return Ok(id);
        }
        let scope = load_scope(pool, self.sub, false).await;
        if scope.has_global || scope.user_group_ids.contains(&id) {
            Ok(id)
        } else {
            Err(ApiError::forbidden("不在管理範圍內"))
        }
    }
}

impl<S> FromRequestParts<S> for Session
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?
            .to_str()
            .map_err(|_| ApiError::unauthorized("Invalid token"))?;
        let token = header
            .strip_prefix("Bearer ")
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?;

        // 先試使用者 JWT
        if let Ok(claims) = verify_token(&app_state.cfg.jwt_secret, token) {
            if verify_jwt_account(&app_state.pool, &claims).await {
                return Ok(Self {
                    sub: claims.sub,
                    is_admin: claims.is_admin,
                    token_perms: None,
                });
            }
            return Err(ApiError::unauthorized("Invalid token"));
        }

        // 再試 API token
        if let Some(session) = admin_apitokens::resolve_api_token(&app_state.pool, token).await {
            let _ = sqlx::query("UPDATE api_tokens SET last_used_at = NOW() WHERE id = ?")
                .bind(session.token_id)
                .execute(&app_state.pool)
                .await;
            return Ok(Session {
                sub: session.user_id,
                is_admin: session.is_admin,
                token_perms: Some(session.permissions),
            });
        }

        Err(ApiError::unauthorized("Invalid token"))
    }
}

/// 依角色權限鍵檢查。管理員一律通過；非管理員檢查其 role 的 perms 是否含 perm。
/// 回傳 (bool, Vec<String>)，bool 是否為管理員，Vec 為該使用者全部權限鍵。
/// 此函式供管理端點在「AdminUser 已通過」後，進一步限制非管理員可做的範圍。
pub async fn load_perms(pool: &MySqlPool, user_id: i64, is_admin: bool) -> Vec<String> {
    if is_admin {
        return vec![];
    }
    // 取該使用者的角色權限（多角色取聯集），經 user_admin_roles join 表。
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT r.perms FROM admin_roles r
         JOIN user_admin_roles uar ON uar.admin_role_id = r.id
         WHERE uar.user_id = ?",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut set: Vec<String> = Vec::new();
    for (perms,) in rows {
        for p in perms.split(',') {
            let p = p.trim();
            if !p.is_empty() && !set.contains(&p.to_string()) {
                set.push(p.to_string());
            }
        }
    }
    set
}

/// 使用者的角色範圍資訊，供 list_users / list_devices / list_audits 依範圍過濾。
/// - has_global：任一 global 角色 → 可管理該權限的所有資源。
/// - individual：individual 角色 → 只看自己的設備與日誌。
/// - group_scoped：user_group_ids / device_group_ids / include_unassigned 聯集。
pub struct ScopeInfo {
    pub has_global: bool,
    pub has_individual: bool,
    pub user_group_ids: Vec<i64>,
    pub device_group_ids: Vec<i64>,
    pub include_unassigned: bool,
}

/// 讀取使用者的角色範圍（非管理員）。管理員視為 has_global。
pub async fn load_scope(pool: &MySqlPool, user_id: i64, is_admin: bool) -> ScopeInfo {
    if is_admin {
        return ScopeInfo {
            has_global: true,
            has_individual: false,
            user_group_ids: vec![],
            device_group_ids: vec![],
            include_unassigned: false,
        };
    }
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT r.role_type, r.scope FROM admin_roles r
         JOIN user_admin_roles uar ON uar.admin_role_id = r.id
         WHERE uar.user_id = ?",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut info = ScopeInfo {
        has_global: false,
        has_individual: false,
        user_group_ids: vec![],
        device_group_ids: vec![],
        include_unassigned: false,
    };
    for (role_type, scope) in rows {
        match role_type.as_str() {
            "individual" => info.has_individual = true,
            "global" => info.has_global = true,
            "group_scoped" => {
                if let Some(s) = scope.as_deref().and_then(|s| {
                    serde_json::from_str::<crate::routes::admin_roles::RoleScope>(s).ok()
                }) {
                    // 解析群組 guid → id
                    for g in &s.user_group_guids {
                        if let Some((id,)) =
                            sqlx::query_as::<_, (i64,)>("SELECT id FROM user_groups WHERE guid = ?")
                                .bind(g)
                                .fetch_optional(pool)
                                .await
                                .unwrap_or(None)
                        {
                            if !info.user_group_ids.contains(&id) {
                                info.user_group_ids.push(id);
                            }
                        }
                    }
                    for g in &s.device_group_guids {
                        if let Some((id,)) = sqlx::query_as::<_, (i64,)>(
                            "SELECT id FROM device_groups WHERE guid = ?",
                        )
                        .bind(g)
                        .fetch_optional(pool)
                        .await
                        .unwrap_or(None)
                        {
                            if !info.device_group_ids.contains(&id) {
                                info.device_group_ids.push(id);
                            }
                        }
                    }
                    info.include_unassigned |= s.include_unassigned;
                }
            }
            _ => {}
        }
    }
    info
}

/// 確認目標使用者位於目前委派角色可管理的 scope。
/// 非管理員永遠不可管理真正的系統管理員帳號。
pub async fn require_user_in_scope(
    pool: &MySqlPool,
    actor_id: i64,
    is_admin: bool,
    target_guid: &str,
) -> Result<i64, ApiError> {
    let target: Option<(i64, Option<i64>, bool)> =
        sqlx::query_as("SELECT id, group_id, is_admin FROM users WHERE guid = ?")
            .bind(target_guid)
            .fetch_optional(pool)
            .await?;
    let Some((target_id, target_group_id, target_is_admin)) = target else {
        return Err(ApiError::not_found("使用者不存在"));
    };
    if is_admin {
        return Ok(target_id);
    }
    if target_is_admin {
        return Err(ApiError::forbidden("Insufficient permission"));
    }
    let scope = load_scope(pool, actor_id, false).await;
    if scope.has_global {
        return Ok(target_id);
    }
    let self_allowed =
        target_id == actor_id && (scope.has_individual || scope.user_group_ids.is_empty());
    let group_allowed =
        target_group_id.is_some_and(|group_id| scope.user_group_ids.contains(&group_id));
    if self_allowed || group_allowed {
        Ok(target_id)
    } else {
        Err(ApiError::forbidden("Insufficient permission"))
    }
}

#[derive(sqlx::FromRow)]
struct DeviceScopeTarget {
    id: i64,
    owner_user_id: Option<i64>,
    device_group_id: Option<i64>,
    owner_group_id: Option<i64>,
}

impl DeviceScopeTarget {
    const SELECT: &str =
        "SELECT d.id, d.owner_user_id, d.device_group_id, u.group_id AS owner_group_id
         FROM devices d LEFT JOIN users u ON u.id = d.owner_user_id WHERE d.guid = ?";

    fn require_scope(&self, scope: &ScopeInfo, actor_id: i64) -> Result<i64, ApiError> {
        let has_explicit_scope = scope.has_individual
            || !scope.device_group_ids.is_empty()
            || !scope.user_group_ids.is_empty()
            || scope.include_unassigned;
        let own_allowed =
            self.owner_user_id == Some(actor_id) && (scope.has_individual || !has_explicit_scope);
        let device_group_allowed = self
            .device_group_id
            .is_some_and(|id| scope.device_group_ids.contains(&id));
        let owner_group_allowed = self
            .owner_group_id
            .is_some_and(|id| scope.user_group_ids.contains(&id));
        let unassigned_allowed = self.owner_user_id.is_none() && scope.include_unassigned;
        if scope.has_global
            || own_allowed
            || device_group_allowed
            || owner_group_allowed
            || unassigned_allowed
        {
            Ok(self.id)
        } else {
            Err(ApiError::forbidden("Insufficient permission"))
        }
    }
}

/// 確認目標設備位於目前委派角色可管理的 scope。
pub async fn require_device_in_scope(
    pool: &MySqlPool,
    actor_id: i64,
    is_admin: bool,
    target_guid: &str,
) -> Result<i64, ApiError> {
    let target: DeviceScopeTarget = sqlx::query_as(sqlx::AssertSqlSafe(DeviceScopeTarget::SELECT))
        .bind(target_guid)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| ApiError::not_found("設備不存在"))?;
    let scope = load_scope(pool, actor_id, is_admin).await;
    target.require_scope(&scope, actor_id)
}

/// 檢查非管理員是否有指定權限；管理員一律通過。無權限回 Err(forbidden)。
pub async fn require_perm(
    pool: &MySqlPool,
    user_id: i64,
    is_admin: bool,
    perm: &str,
) -> Result<Vec<String>, ApiError> {
    if is_admin {
        return Ok(vec![]);
    }
    let perms = load_perms(pool, user_id, is_admin).await;
    if !perms.iter().any(|p| p == perm) {
        return Err(ApiError::forbidden("Insufficient permission"));
    }
    Ok(perms)
}

/// 寫入主控台審計日誌（kind='console'）。
/// 記錄管理員/具權限使用者在 Web 主控台執行的操作。
/// `action` 為操作鍵（如 user_create），`detail` 為人類可讀描述。
pub async fn log_console(pool: &MySqlPool, user_id: i64, action: &str, detail: &str) {
    let action: String = action.chars().take(64).collect();
    let _ = sqlx::query(
        "INSERT INTO audit_logs (user_id, kind, action, detail, trust_level)
         VALUES (?, 'console', ?, ?, 'authenticated')",
    )
    .bind(user_id)
    .bind(&action)
    .bind(detail)
    .execute(pool)
    .await;
}
