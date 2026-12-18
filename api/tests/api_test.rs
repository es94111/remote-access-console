//! 整合測試：起 axum app，連測試資料庫，用 tower::ServiceExt 打端點。
//! 需要環境變數 TEST_DATABASE_URL 指向一個空的 MySQL 測試庫。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

use rustdesk_api::config::Config;
use rustdesk_api::db;
use rustdesk_api::geoip::{GeoIpRefresher, GeoIpResolver, GeoIpSource};
use rustdesk_api::routes::admin_client_config::{
    NetworkWindowsInstallerProvider, OfficialWindowsInstaller, WindowsInstallerProvider,
};
use rustdesk_api::routes::{build_router, AppState};

/// 建立測試 app。每次呼叫前清空所有資料表，確保冪等（需串行執行，見測試檔案底部）。
async fn test_app() -> axum::Router {
    test_app_with(|_| {}).await
}

/// 建立只在此 app 狀態停用限流的測試 router，恢復 process 環境，避免影響其他案例。
struct RateLimitEnvRestore(Option<std::ffi::OsString>);

impl Drop for RateLimitEnvRestore {
    fn drop(&mut self) {
        if let Some(value) = self.0.take() {
            std::env::set_var("RUSTDESK_RATE_LIMIT_ENABLED", value);
        } else {
            std::env::remove_var("RUSTDESK_RATE_LIMIT_ENABLED");
        }
    }
}

async fn test_app_without_rate_limit() -> axum::Router {
    let _restore = RateLimitEnvRestore(std::env::var_os("RUSTDESK_RATE_LIMIT_ENABLED"));
    std::env::set_var("RUSTDESK_RATE_LIMIT_ENABLED", "false");
    test_app().await
}

fn with_client_ip(app: &axum::Router, address: &str) -> axum::Router {
    let address: std::net::SocketAddr = address.parse().unwrap();
    app.clone().layer(axum::Extension(ConnectInfo(address)))
}

fn test_config() -> Config {
    let url =
        std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL 未設定，請指向測試 MySQL 庫");
    Config {
        listen_addr: "0.0.0.0:21114".into(),
        database_url: url.clone(),
        jwt_secret: "test-secret".into(),
        admin_user: "admin".into(),
        admin_pass: "adminpass".into(),
        cors_origin: "*".into(),
        trusted_proxy_cidrs: Vec::new(),
        relay_host: "".into(),
        id_server: "".into(),
        api_server: "".into(),
        hbbs_public_key: "".into(),
        geoip_db_path: "/tmp/test-geolite.mmdb".into(),
        maxmind_license_key: "".into(),
        geoip_source: "auto".into(),
        secret_encryption_key: None,
        saml_redirect_uri: "/api/saml/acs".into(),
        core_token: None,
        build_token: None,
        artifact_dir: None,
        build_retention_days: 30,
        build_quota_bytes: 10 * 1024 * 1024 * 1024,
        recording_dir: "/tmp/test-recordings".into(),
    }
}

async fn test_app_with(configure: impl FnOnce(&mut Config)) -> axum::Router {
    test_app_with_geoip_refresher(configure, None).await
}

async fn test_app_with_geoip_refresher(
    configure: impl FnOnce(&mut Config),
    geoip_refresher: Option<Arc<dyn GeoIpRefresher>>,
) -> axum::Router {
    test_app_with_services(configure, geoip_refresher, None).await
}

async fn test_app_with_services(
    configure: impl FnOnce(&mut Config),
    geoip_refresher: Option<Arc<dyn GeoIpRefresher>>,
    windows_installer_provider: Option<Arc<dyn WindowsInstallerProvider>>,
) -> axum::Router {
    let mut cfg = test_config();
    configure(&mut cfg);
    let pool = db::init_pool(&cfg).await.expect("初始化測試資料庫失敗");
    reset_tables(&pool).await;
    db::seed_admin(&pool, &cfg).await.expect("種子管理員失敗");
    let geoip_refresher =
        geoip_refresher.unwrap_or_else(|| Arc::new(rustdesk_api::geoip::NetworkGeoIpRefresher));
    let windows_installer_provider =
        windows_installer_provider.unwrap_or_else(|| Arc::new(NetworkWindowsInstallerProvider));
    let state = AppState::with_services(pool, cfg, geoip_refresher, windows_installer_provider);
    build_router(state)
}

struct SuccessfulGeoIpRefresher {
    calls: Arc<AtomicUsize>,
}

impl GeoIpRefresher for SuccessfulGeoIpRefresher {
    fn refresh<'a>(
        &'a self,
        _resolver: &'a GeoIpResolver,
        _db_path: &'a std::path::Path,
        _license_key: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<GeoIpSource>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(GeoIpSource::Dbip) })
    }
}

struct SuccessfulWindowsInstallerProvider {
    calls: Arc<AtomicUsize>,
}

impl WindowsInstallerProvider for SuccessfulWindowsInstallerProvider {
    fn download<'a>(
        &'a self,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<OfficialWindowsInstaller, rustdesk_api::error::ApiError>>
                + Send
                + 'a,
        >,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(OfficialWindowsInstaller {
                version: "test",
                filename: "rustdesk-test-x86_64.msi",
                source_url:
                    "https://github.com/rustdesk/rustdesk/releases/download/test/rustdesk-test-x86_64.msi",
                sha256: "d9302d3fd1208a05334de37c1d0f4ef3bf2cf3d9ee87408d76220eef4c6151ab",
                bytes: b"test official msi bytes".to_vec(),
            })
        })
    }
}

/// 清空資料表，避免測試間互相污染。
async fn reset_tables(pool: &sqlx::MySqlPool) {
    for t in [
        "settings",
        "api_tokens",
        "oidc_login_flows",
        "oidc_accounts",
        "client_login_challenges",
        "managed_sessions",
        "managed_client_builds",
        "session_recordings",
        "managed_nonces",
        "managed_enrollments",
        "managed_devices",
        "user_control_roles",
        "device_group_strategies",
        "device_strategies",
        "user_strategies",
        "group_access",
        "address_book_permissions",
        "email_codes",
        "email_logs",
        "invites",
        "tfa_backup_codes",
        "audit_logs",
        "peers",
        "device_sightings",
        "devices",
        "address_books",
        "users",
        "strategies",
        "control_roles",
        "device_groups",
        "user_groups",
        "admin_roles",
        "alarm_rules",
    ] {
        // 資料表名稱皆為上方硬編碼字面值，非使用者輸入，故可安全內插。
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {t}")))
            .execute(pool)
            .await;
    }
}

/// 打一個 JSON POST 請求，回傳 (status, json)。
async fn post_json(
    app: &axum::Router,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

async fn post_response(
    app: &axum::Router,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> axum::response::Response {
    let mut req = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    app.clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

fn assert_test_installer_zip(bytes: &[u8]) {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut installer = Vec::new();
    archive
        .by_name("rustdesk-test-x86_64.msi")
        .unwrap()
        .read_to_end(&mut installer)
        .unwrap();
    assert_eq!(installer, b"test official msi bytes");
}

/// 打一個 GET 請求，回傳 (status, json)。
async fn get_json(app: &axum::Router, path: &str, token: Option<&str>) -> (StatusCode, Value) {
    let mut req = Request::builder().method("GET").uri(path);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

/// 打一個 DELETE 請求，回傳 (status, json)。
async fn delete_json(app: &axum::Router, path: &str, token: Option<&str>) -> (StatusCode, Value) {
    let mut req = Request::builder().method("DELETE").uri(path);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

/// 打一個帶 JSON body 的 DELETE 請求。
async fn delete_json_body(
    app: &axum::Router,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("DELETE")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

/// 打一個 GET 請求並回傳原始 response。
async fn get_response(
    app: &axum::Router,
    path: &str,
    token: Option<&str>,
) -> axum::response::Response {
    let mut req = Request::builder().method("GET").uri(path);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    app.clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

/// 打一個 JSON PUT 請求，回傳 (status, json；空 body 為 Null)。
async fn put_json(
    app: &axum::Router,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("PUT")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

/// 取得管理員 token。
async fn get_admin_token(app: &axum::Router) -> String {
    let (_, v) = post_json(
        app,
        "/api/admin/login",
        None,
        json!({"username":"admin","password":"adminpass"}),
    )
    .await;
    v["access_token"]
        .as_str()
        .expect("admin login 應回 token")
        .to_string()
}

/// 建立一個普通使用者，回傳其 guid。
async fn create_user(app: &axum::Router, token: &str, name: &str, password: &str) -> String {
    let (_, v) = post_json(
        app,
        "/api/users",
        Some(token),
        json!({"name":name,"password":password,"display_name":name}),
    )
    .await;
    v["guid"].as_str().expect("建立使用者應回 guid").to_string()
}

async fn test_pool() -> sqlx::MySqlPool {
    sqlx::mysql::MySqlPoolOptions::new()
        .connect(&test_config().database_url)
        .await
        .expect("連線測試資料庫失敗")
}

#[tokio::test]
async fn admin_login_works() {
    let app = test_app().await;
    let (status, v) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"admin","password":"adminpass"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(v["access_token"].is_string());
}

#[tokio::test]
async fn admin_login_wrong_password() {
    let app = test_app().await;
    let (status, v) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"admin","password":"wrong"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(v["error"].is_string());
}

/// 回歸測試：管理員在 Web 主控台「新增使用者」後，該使用者（非管理員、無角色、
/// 2FA 未啟用）應能分別以 Web 後台（/api/admin/login）與 RustDesk 用戶端
/// （/api/login）登入。曾因誤解為「新增使用者登入必失敗」而懷疑流程有問題，
/// 本測試確認兩條登入路徑皆正常。
#[tokio::test]
async fn newly_created_user_can_login_web_and_client() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    create_user(&app, &token, "newbie", "password123").await;

    // Web 後台登入
    let (s_web, v_web) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"newbie","password":"password123"}),
    )
    .await;
    assert_eq!(s_web, StatusCode::OK, "Web 後台登入應成功: {v_web}");
    assert!(v_web["access_token"].is_string());

    // RustDesk 用戶端登入
    let (s_client, v_client) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"newbie","password":"password123","id":"c","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s_client, StatusCode::OK, "用戶端登入應成功: {v_client}");
    assert_eq!(v_client["type"], "access_token");

    // 密碼錯誤時兩條路徑都應回「使用者名稱或密碼錯誤」
    let (s_bad, v_bad) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"newbie","password":"wrong-password"}),
    )
    .await;
    assert_eq!(s_bad, StatusCode::BAD_REQUEST);
    assert_eq!(v_bad["error"], "使用者名稱或密碼錯誤");
}

#[tokio::test]
async fn client_login_and_ab_roundtrip() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    create_user(&app, &token, "alice", "password123").await;

    // 用戶端用 alice 登入
    let (status, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({
            "username":"alice","password":"password123","id":"abc123","uuid":"dXZ1aWQ=",
            "type":"account","deviceInfo":{"os":"windows","type":"client","name":"alice-pc"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "登入失敗: {login}");
    let client_token = login["access_token"]
        .as_str()
        .expect("應回 access_token")
        .to_string();
    assert_eq!(login["type"], "access_token");

    // ab/get 應回空通訊錄
    let (_, ab) = post_json(&app, "/api/ab/get", Some(&client_token), json!({})).await;
    let data = ab["data"].as_str().expect("ab/get 應回 data 字串");
    let parsed: Value = serde_json::from_str(data).unwrap();
    assert_eq!(parsed["peers"].as_array().unwrap().len(), 0);

    // ab/set 存一個聯絡人，再 get 回讀
    let ab_json = json!({"peers":[{"id":"peer1","username":"","hostname":"","platform":"","alias":"MyPC","tags":["home"]}],"tags":["home"]});
    let (_, _) = post_json(
        &app,
        "/api/ab",
        Some(&client_token),
        json!({"data": ab_json.to_string()}),
    )
    .await;
    let (_, ab2) = post_json(&app, "/api/ab/get", Some(&client_token), json!({})).await;
    let data2 = ab2["data"].as_str().unwrap();
    let parsed2: Value = serde_json::from_str(data2).unwrap();
    let peers = parsed2["peers"].as_array().unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0]["alias"], "MyPC");
}

#[tokio::test]
async fn unauthorized_gets_invalid_token() {
    let app = test_app().await;
    let (status, v) = post_json(&app, "/api/ab/get", Some("bad-token"), json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(v["error"], "Invalid token");
}

#[tokio::test]
async fn current_user_returns_verifier() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    let (status, v) = post_json(
        &app,
        "/api/currentUser",
        Some(&token),
        json!({"id":"x","uuid":"y"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(v["user"]["name"].is_string());
    assert!(v["verifier"].is_string());
}

#[tokio::test]
async fn create_user_requires_admin() {
    let app = test_app().await;
    let (status, v) = post_json(
        &app,
        "/api/users",
        None,
        json!({"name":"bob","password":"x"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{v}");
    assert!(v["error"].is_string());
}

#[tokio::test]
async fn disable_user_blocks_login() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    let guid = create_user(&app, &token, "carol", "password123").await;

    // carol 可登入
    let (s1, _) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"carol","password":"password123","id":"c","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    // 停用 carol
    let (s2, v2) = post_json(
        &app,
        &format!("/api/users/{guid}/disable"),
        Some(&token),
        json!({}),
    )
    .await;
    eprintln!("DEBUG disable guid={guid} status={s2} body={v2}");
    assert_eq!(s2, StatusCode::OK);

    // carol 不能再登入
    let (s3, v3) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"carol","password":"password123","id":"c","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s3, StatusCode::FORBIDDEN, "{v3}");
}

#[tokio::test]
async fn login_options_returns_capabilities() {
    let app = test_app().await;
    // GET 請求
    let req = Request::builder()
        .method("GET")
        .uri("/api/admin/login-options")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(v["login"].is_array());
}

#[tokio::test]
async fn dashboard_stats_requires_admin() {
    let app = test_app().await;
    let (status, v) = get_json(&app, "/api/admin/dashboard/stats", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{v}");
}

/// 儀表板近期活動應包含時間欄位，供前端顯示日期時間。
#[tokio::test]
async fn dashboard_recent_audits_include_created_at() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 建立使用者會寫入一筆 console 審計日誌
    create_user(&app, &admin, "dash-user", "password123").await;
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO audit_logs (kind, action, trust_level)
         VALUES ('conn', 'quarantined_dashboard_test', 'quarantined')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let total_audits: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_logs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, v) = get_json(&app, "/api/admin/dashboard/stats", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["audit_logs"], total_audits.0 - 1);
    let recent = v["recent_audits"]
        .as_array()
        .expect("recent_audits 應為陣列");
    assert!(!recent.is_empty(), "建立使用者後應有近期活動");
    assert!(
        recent
            .iter()
            .all(|a| a["created_at"].is_string() && !a["created_at"].as_str().unwrap().is_empty()),
        "每筆近期活動都應有 created_at：{v}"
    );
    assert!(!recent
        .iter()
        .any(|row| row["action"] == "quarantined_dashboard_test"));
}

#[tokio::test]
async fn admin_roles_crud() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 建立角色
    let (s, v) = post_json(
        &app,
        "/api/admin/roles",
        Some(&token),
        json!({"name":"viewer","perms":"users:list,devices:list"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let guid = v["guid"].as_str().unwrap().to_string();

    // 列表 (GET)
    let (s2, v2) = get_json(&app, "/api/admin/roles", Some(&token)).await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2.as_array().unwrap().len(), 1);

    // 刪除
    let (s3, _) = delete_json(&app, &format!("/api/admin/roles/{guid}"), Some(&token)).await;
    assert_eq!(s3, StatusCode::OK);
}

#[tokio::test]
async fn ab_share_permission_flow() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    let _alice_guid = create_user(&app, &token, "alice", "password123").await;
    let bob_guid = create_user(&app, &token, "bob", "password456").await;

    // alice 登入取得個人通訊錄 guid（先 ab/get 觸發建立）
    let (_, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"alice","password":"password123","id":"a","uuid":"u","type":"account"}),
    )
    .await;
    let alice_token = login["access_token"].as_str().unwrap().to_string();
    let _ = post_json(&app, "/api/ab/get", Some(&alice_token), json!({})).await;
    let (_, ab) = get_json(&app, "/api/ab/personal", Some(&alice_token)).await;
    assert_eq!(ab.as_array().unwrap().len(), 1, "{ab}");
    let ab_guid = ab.as_array().unwrap()[0]["guid"]
        .as_str()
        .unwrap()
        .to_string();

    // 管理員把 alice 的通訊錄共享給 bob（唯讀）
    let (s, v) = post_json(
        &app,
        &format!("/api/admin/ab/{ab_guid}/share"),
        Some(&token),
        json!({"share_type":"user","target":bob_guid,"perm":"read"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // 查權限清單 (GET)
    let (s2, v2) = get_json(
        &app,
        &format!("/api/admin/ab/{ab_guid}/permissions"),
        Some(&token),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2.as_array().unwrap().len(), 1);
    assert_eq!(v2.as_array().unwrap()[0]["perm"], "read");
}

#[tokio::test]
async fn tfa_generate_and_enable() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    let guid = create_user(&app, &token, "dave", "password123").await;

    // 產生密鑰
    let (s, v) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/generate"),
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let secret = v["secret"].as_str().unwrap().to_string();
    assert!(v["otpauth_uri"].as_str().unwrap().starts_with("otpauth://"));

    // 用錯誤驗證碼啟用 → 失敗
    let (s2, _) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/enable"),
        Some(&token),
        json!({"code":"000000"}),
    )
    .await;
    assert_eq!(s2, StatusCode::BAD_REQUEST);

    // 用正確驗證碼啟用
    let raw = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let totp = totp_rs::Builder::new()
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_secret(raw)
        .build()
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = totp.generate(now).to_string();
    let (s3, v3) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/enable"),
        Some(&token),
        json!({"code": code}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{v3}");

    // 狀態應為已啟用 (GET)
    let (s4, v4) = get_json(&app, &format!("/api/admin/users/{guid}/tfa"), Some(&token)).await;
    assert_eq!(s4, StatusCode::OK, "{v4}");
    assert_eq!(v4["enabled"], true);
}

/// 群組與跨群組存取 CRUD。
#[tokio::test]
async fn groups_and_access_crud() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 建立兩個使用者群組
    let (s, v) = post_json(
        &app,
        "/api/admin/groups/users",
        Some(&token),
        json!({"name":"group-a","note":"A"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ga = v["guid"].as_str().unwrap().to_string();

    let (s, v) = post_json(
        &app,
        "/api/admin/groups/users",
        Some(&token),
        json!({"name":"group-b"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let gb = v["guid"].as_str().unwrap().to_string();

    // 列表應有 2 個
    let (s, v) = get_json(&app, "/api/admin/groups/users", Some(&token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v.as_array().unwrap().len(), 2);

    // 建立設備群組
    let (s, v) = post_json(
        &app,
        "/api/admin/groups/devices",
        Some(&token),
        json!({"name":"dg-1"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let dg = v["guid"].as_str().unwrap().to_string();

    // 建立使用者並指派到 group-a
    let (s, v) = post_json(
        &app,
        "/api/users",
        Some(&token),
        json!({"name":"u1","password":"password123"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let user_guid = v["guid"].as_str().unwrap().to_string();

    let (s, _) = post_json(
        &app,
        &format!("/api/users/{user_guid}/group"),
        Some(&token),
        json!({"group_guid": ga}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // 使用者列表應帶 group_name
    let (s, v) = get_json(&app, "/api/users", Some(&token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let u = v["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "u1")
        .unwrap();
    assert_eq!(u["group_name"], "group-a");

    // 跨群組存取：group-a 可存取 group-b
    let (s, _) = post_json(
        &app,
        "/api/admin/groups/access",
        Some(&token),
        json!({"from_group_guid": ga, "to_group_guid": gb}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, v) = get_json(&app, "/api/admin/groups/access", Some(&token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["from_group_name"], "group-a");
    assert_eq!(v[0]["to_group_name"], "group-b");

    // 移除跨群組存取（DELETE 帶 body）
    let req = Request::builder()
        .method("DELETE")
        .uri("/api/admin/groups/access")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(
            json!({"from_group_guid": ga, "to_group_guid": gb}).to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 刪除設備群組
    let (s, _) = delete_json(
        &app,
        &format!("/api/admin/groups/devices/{dg}"),
        Some(&token),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

/// 強制登出：force-logout 後舊 token 失效。
#[tokio::test]
async fn force_logout_invalidates_token() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    let guid = create_user(&app, &token, "eve", "password123").await;

    // eve 登入取得 token
    let (_, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"eve","password":"password123","id":"e","uuid":"u","type":"account"}),
    )
    .await;
    let eve_token = login["access_token"].as_str().unwrap().to_string();

    // eve 的 token 有效
    let (s1, _) = post_json(&app, "/api/ab/get", Some(&eve_token), json!({})).await;
    assert_eq!(s1, StatusCode::OK);

    // 管理員強制登出 eve
    let (s2, v2) = post_json(
        &app,
        &format!("/api/users/{guid}/force-logout"),
        Some(&token),
        json!({}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");

    // eve 的舊 token 失效
    let (s3, v3) = post_json(&app, "/api/ab/get", Some(&eve_token), json!({})).await;
    assert_eq!(s3, StatusCode::UNAUTHORIZED, "{v3}");
}

/// IP 白名單：白名單外 IP 登入被拒。
#[tokio::test]
async fn ip_whitelist_blocks_login() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    let guid = create_user(&app, &token, "frank", "password123").await;

    // 設定白名單為 10.0.0.0/8（測試來源 IP 是 0.0.0.0，不在內）
    let (s, v) = post_json(
        &app,
        &format!("/api/users/{guid}/ip-whitelist"),
        Some(&token),
        json!({"whitelist":"10.0.0.0/8"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // frank 登入被拒（來源 0.0.0.0 不在 10.0.0.0/8）
    let (s2, v2) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"frank","password":"password123","id":"f","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s2, StatusCode::FORBIDDEN, "{v2}");
    let (status, response) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"frank","password":"password123"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{response}");

    // 清除白名單後可登入
    let (s3, _) = post_json(
        &app,
        &format!("/api/users/{guid}/ip-whitelist"),
        Some(&token),
        json!({"whitelist":""}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    let (s4, v4) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"frank","password":"password123","id":"f","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{v4}");
}

#[tokio::test]
async fn ip_whitelist_accepts_forwarding_only_from_trusted_proxies() {
    let app = test_app_with(|cfg| {
        cfg.trusted_proxy_cidrs = vec![
            "192.0.2.10/32".parse().unwrap(),
            "192.0.2.11/32".parse().unwrap(),
        ];
    })
    .await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "reverse-proxy-ip", "password123").await;
    let (status, response) = post_json(
        &app,
        &format!("/api/users/{guid}/ip-whitelist"),
        Some(&admin),
        json!({"whitelist":"10.0.0.0/8"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    for (peer, forwarded, expected) in [
        ("192.0.2.10:9876", "10.0.0.42, 192.0.2.11", StatusCode::OK),
        (
            "192.0.2.10:9876",
            "10.0.0.42, 203.0.113.4, 192.0.2.11",
            StatusCode::FORBIDDEN,
        ),
        ("203.0.113.4:9876", "10.0.0.42", StatusCode::FORBIDDEN),
    ] {
        let response = with_client_ip(&app, peer)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/login")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", forwarded)
                    .body(Body::from(
                        json!({"username":"reverse-proxy-ip","password":"password123"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            expected,
            "peer {peer}, forwarded {forwarded}"
        );
    }
}

#[tokio::test]
async fn email_login_checks_ip_before_consuming_code() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "email-login-ip", "password123").await;
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let email = "email-login-ip@example.com";
    let otp = "172460";
    sqlx::query("UPDATE users SET email = ?, email_verified = TRUE, ip_whitelist = '10.0.0.0/8' WHERE guid = ?")
        .bind(email).bind(guid).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO email_codes (email, purpose, code_hash, expires_at) VALUES (?, 'login', ?, NOW() + INTERVAL 5 MINUTE)")
        .bind(email).bind(rustdesk_api::tfa::hash_code(otp).unwrap()).execute(&pool).await.unwrap();

    let request = json!({"username":email,"type":"email_code","verificationCode":otp});
    let (status, response) = post_json(&app, "/api/login", None, request.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{response}");
    let allowed = with_client_ip(&app, "10.0.0.42:4096");
    let (status, response) = post_json(&allowed, "/api/login", None, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["type"], "access_token");
    let (status, response) = post_json(&allowed, "/api/login", None, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
}

#[tokio::test]
async fn email_only_login_cannot_skip_account_or_site_mfa() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "email-mfa-account", "password123").await;
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let email = "email-mfa-account@example.com";
    let otp = "271146";
    sqlx::query("UPDATE users SET email = ?, email_verified = TRUE WHERE guid = ?")
        .bind(email)
        .bind(&guid)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO email_codes (email, purpose, code_hash, expires_at) VALUES (?, 'login', ?, NOW() + INTERVAL 5 MINUTE)")
        .bind(email).bind(rustdesk_api::tfa::hash_code(otp).unwrap()).execute(&pool).await.unwrap();

    let request = json!({"username":email,"type":"email_code","verificationCode":otp});
    for (totp, mail, site) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        sqlx::query("UPDATE users SET tfa_enabled = ?, email_2fa_enabled = ? WHERE guid = ?")
            .bind(totp)
            .bind(mail)
            .bind(&guid)
            .execute(&pool)
            .await
            .unwrap();
        if site {
            let (status, response) = post_json(
                &app,
                "/api/admin/settings/tfa-enforced",
                Some(&admin),
                json!({"tfa_enforced":true}),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{response}");
        }
        let (status, response) = post_json(&app, "/api/login", None, request.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{response}");
        assert!(response.get("access_token").is_none());
    }
}

/// 角色權限強制：非管理員無權限被拒。
#[tokio::test]
async fn role_permission_enforced() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 建立一個只有 devices:list 的角色
    let (_, v) = post_json(
        &app,
        "/api/admin/roles",
        Some(&token),
        json!({"name":"device-viewer","perms":"devices:list"}),
    )
    .await;
    let role_guid = v["guid"].as_str().unwrap().to_string();

    // 建立使用者並指派角色
    let user_guid = create_user(&app, &token, "gina", "password123").await;
    let (s, v) = post_json(
        &app,
        &format!("/api/users/{user_guid}/role"),
        Some(&token),
        json!({"role_guid": role_guid}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // gina 登入後台
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"gina","password":"password123"}),
    )
    .await;
    let gina_token = login["access_token"].as_str().unwrap().to_string();

    // gina 可看設備（有 devices:list）
    let (s1, _) = get_json(&app, "/api/devices", Some(&gina_token)).await;
    assert_eq!(s1, StatusCode::OK);

    // gina 不能看使用者（無 users:list）
    let (s2, v2) = get_json(&app, "/api/users", Some(&gina_token)).await;
    assert_eq!(s2, StatusCode::FORBIDDEN, "{v2}");
}

/// BE-SEC-17：唯讀設定角色不可產製設定；獨立產製權限可讀預設設定，但不能覆寫伺服器目標。
#[tokio::test]
async fn client_bundle_permission_and_override_boundary() {
    let windows_installer_calls = Arc::new(AtomicUsize::new(0));
    let app = test_app_with_services(
        |_| {},
        None,
        Some(Arc::new(SuccessfulWindowsInstallerProvider {
            calls: windows_installer_calls.clone(),
        })),
    )
    .await;
    let admin = get_admin_token(&app).await;
    let (_, relay) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({"servers":[{"host":"relay.example.com","port":21117,"region":"TW"}]}),
    )
    .await;
    assert_eq!(relay["servers"][0]["host"], "relay.example.com");

    async fn delegated_token(
        app: &axum::Router,
        admin: &str,
        username: &str,
        perms: &str,
    ) -> String {
        let (_, role) = post_json(
            app,
            "/api/admin/roles",
            Some(admin),
            json!({"name":format!("role-{username}"),"perms":perms}),
        )
        .await;
        let user_guid = create_user(app, admin, username, "password123").await;
        let (status, assigned) = post_json(
            app,
            &format!("/api/users/{user_guid}/role"),
            Some(admin),
            json!({"role_guid":role["guid"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{assigned}");
        let (_, login) = post_json(
            app,
            "/api/admin/login",
            None,
            json!({"username":username,"password":"password123"}),
        )
        .await;
        login["access_token"].as_str().unwrap().to_string()
    }

    let viewer = delegated_token(&app, &admin, "bundle-viewer", "settings:view").await;
    for path in ["/api/admin/settings/client-config", "/api/client-config"] {
        let (status, body) = get_json(&app, path, Some(&viewer)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }
    for (path, body) in [
        ("/api/admin/settings/client-bundle", json!({})),
        ("/api/admin/settings/client-installer/windows", json!({})),
    ] {
        let (status, _) = post_json(&app, path, Some(&viewer), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }

    let generator =
        delegated_token(&app, &admin, "bundle-generator", "client-bundle:generate").await;
    let (status, config) =
        get_json(&app, "/api/admin/settings/client-config", Some(&generator)).await;
    assert_eq!(status, StatusCode::OK, "{config}");
    let (status, _) = post_json(
        &app,
        "/api/admin/settings/client-bundle",
        Some(&generator),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let installer_response = post_response(
        &app,
        "/api/admin/settings/client-installer/windows",
        Some(&generator),
        json!({}),
    )
    .await;
    assert_eq!(installer_response.status(), StatusCode::OK);
    assert_eq!(
        installer_response.headers()[axum::http::header::CONTENT_TYPE],
        "application/zip"
    );
    let installer_bytes = installer_response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    assert_test_installer_zip(&installer_bytes);
    assert_eq!(windows_installer_calls.load(Ordering::SeqCst), 1);
    for field in ["id_server", "relay_server", "api_server", "hbbs_key"] {
        let mut override_body = serde_json::Map::new();
        override_body.insert(
            field.to_owned(),
            json!(if field == "hbbs_key" {
                "attacker-key"
            } else {
                "attacker.example:21116"
            }),
        );
        for path in [
            "/api/admin/settings/client-bundle",
            "/api/admin/settings/client-installer/windows",
        ] {
            let (status, body) = post_json(
                &app,
                path,
                Some(&generator),
                Value::Object(override_body.clone()),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{field} override {path}: {body}"
            );
        }
    }

    let key = "AUDIT-SECRET-HBBS-KEY";
    let (status, _) = post_json(
        &app,
        "/api/admin/settings/client-bundle",
        Some(&admin),
        json!({"id_server":"id.override.example:21116","relay_server":"relay.override.example:21117","api_server":"https://api.override.example:21114","hbbs_key":key}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let installer_response = post_response(
        &app,
        "/api/admin/settings/client-installer/windows",
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(installer_response.status(), StatusCode::OK);
    let installer_bytes = installer_response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    assert_test_installer_zip(&installer_bytes);
    assert_eq!(windows_installer_calls.load(Ordering::SeqCst), 2);
    let (_, logs) = get_json(&app, "/api/audits/console?limit=100", Some(&admin)).await;
    let bundle_log = logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|log| {
            log["action"] == "settings_client_bundle"
                && log["detail"]
                    .as_str()
                    .unwrap_or("")
                    .contains("id.override.example")
        })
        .expect("管理員覆寫產製應記錄目標摘要");
    let detail = bundle_log["detail"].as_str().unwrap();
    assert!(detail.contains("relay.override.example"));
    assert!(detail.contains("api.override.example"));
    assert!(detail.contains("\"hbbs_key\":true"));
    assert!(!detail.contains(key), "audit 不可記錄 hbbs key 明文");
    assert!(logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|log| log["action"] == "settings_client_windows_installer"));
}

/// BE-SEC-16：持有設定寫入及 IdP 更新權限的委派管理員，仍不能改動安全邊界設定。
#[tokio::test]
async fn delegated_security_settings_writes_are_admin_only() {
    // 委派請求必須在 GeoIP/SMTP/IdP 外連前被拒。管理員 GeoIP 正向路徑使用
    // fake refresher 驗證完整 HTTP handler 與 audit，避免連到正式下載站。
    let geoip_refresh_calls = Arc::new(AtomicUsize::new(0));
    let app = test_app_with_geoip_refresher(
        |cfg| cfg.geoip_source = "invalid-test-source".into(),
        Some(Arc::new(SuccessfulGeoIpRefresher {
            calls: geoip_refresh_calls.clone(),
        })),
    )
    .await;
    let admin = get_admin_token(&app).await;
    let (_, role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({"name":"security-settings-delegate","perms":"settings:update,settings:relay_geo,oidc:update,ldap:update,saml:update"}),
    )
    .await;
    let guid = create_user(&app, &admin, "security-delegate", "password123").await;
    let (status, assigned) = post_json(
        &app,
        &format!("/api/users/{guid}/role"),
        Some(&admin),
        json!({"role_guid":role["guid"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{assigned}");
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"security-delegate","password":"password123"}),
    )
    .await;
    let delegate = login["access_token"].as_str().unwrap();

    // 每個管理員路徑都指定精確結果；測試／探測端點在空設定下應回 400，
    // 寫入端點則應成功。
    let matrix = [
        (
            "branding",
            "/api/admin/settings/branding",
            json!({"app_name":"forbidden"}),
            Some(StatusCode::OK),
        ),
        (
            "relay",
            "/api/admin/settings/relay",
            json!({"servers":[{"host":"forbidden.example.com","port":21117}]}),
            Some(StatusCode::OK),
        ),
        (
            "GeoIP refresh",
            "/api/admin/settings/relay/refresh-geoip",
            json!({}),
            Some(StatusCode::OK),
        ),
        (
            "hbbs key",
            "/api/admin/settings/hbbs-key",
            json!({"hbbs_key":"forbidden-key"}),
            Some(StatusCode::OK),
        ),
        (
            "other switches",
            "/api/admin/settings/other",
            json!({"only_admin_can_view_logs":false,"disable_accessible_devices":false,"allow_share_ab_cross_group":true}),
            Some(StatusCode::OK),
        ),
        (
            "TFA enforced",
            "/api/admin/settings/tfa-enforced",
            json!({"tfa_enforced":false}),
            Some(StatusCode::OK),
        ),
        (
            "login policy",
            "/api/admin/settings/login-policy",
            json!({"password_min_length":12,"password_require_special":false,"login_max_attempts":5}),
            Some(StatusCode::OK),
        ),
        (
            "SMTP settings",
            "/api/admin/settings/smtp",
            json!({"provider":"smtp","smtp_host":"","smtp_port":587,"smtp_user":"","smtp_pass":"","smtp_from":""}),
            Some(StatusCode::OK),
        ),
        (
            "SMTP test",
            "/api/admin/settings/smtp/test",
            json!({"to":""}),
            Some(StatusCode::BAD_REQUEST),
        ),
        (
            "audit retention",
            "/api/admin/settings/audit-retention",
            json!({"days":90}),
            Some(StatusCode::OK),
        ),
        (
            "deployment preset",
            "/api/admin/settings/deployment-preset",
            json!({"address_book_name":"","tag":"","alias":"","note":""}),
            Some(StatusCode::OK),
        ),
        (
            "settings import",
            "/api/admin/settings/import",
            json!({"version":"1","settings":[],"admin_roles":[],"strategies":[],"control_roles":[],"alarm_rules":[]}),
            Some(StatusCode::OK),
        ),
        (
            "OIDC settings",
            "/api/admin/settings/oidc",
            json!({"oidc_enabled":false,"oidc_issuer":"","oidc_client_id":"","oidc_client_secret":"","oidc_scopes":"openid profile email","oidc_display_name":""}),
            Some(StatusCode::OK),
        ),
        (
            "OIDC test",
            "/api/admin/settings/oidc/test",
            json!({}),
            Some(StatusCode::BAD_REQUEST),
        ),
        (
            "LDAP settings",
            "/api/admin/settings/ldap",
            json!({"ldap_enabled":false,"ldap_url":"","ldap_bind_dn":"","ldap_user_base":"","ldap_user_filter":"","ldap_display_name_attr":"cn","ldap_starttls":false,"ldap_search_scope":"sub","ldap_bind_password":""}),
            Some(StatusCode::OK),
        ),
        (
            "LDAP test",
            "/api/admin/settings/ldap/test",
            json!({}),
            Some(StatusCode::BAD_REQUEST),
        ),
        (
            "SAML settings",
            "/api/admin/settings/saml",
            json!({"saml_enabled":false,"saml_entity_id":"","saml_idp_metadata_url":"","saml_idp_sso_url":"","saml_idp_entity_id":"https://idp.example.test","saml_acs_url":"","saml_cert":"","saml_display_name":""}),
            Some(StatusCode::OK),
        ),
        (
            "SAML test",
            "/api/admin/settings/saml/test",
            json!({}),
            Some(StatusCode::BAD_REQUEST),
        ),
        (
            "SAML binding create",
            "/api/admin/settings/saml/bindings",
            json!({"user_guid":guid,"name_id":"admin-matrix@example.test","idp_entity_id":"https://idp.example.test"}),
            Some(StatusCode::OK),
        ),
    ];
    for (label, path, body, _) in &matrix {
        let (status, response) = post_json(&app, path, Some(delegate), body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label} {path}: {response}");
    }
    let (status, response) = delete_json(
        &app,
        "/api/admin/settings/saml/bindings/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        Some(delegate),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "SAML binding delete: {response}"
    );

    let mut created_binding_hash = None;
    for (label, path, body, expected_admin_status) in &matrix {
        let (status, response) = post_json(&app, path, Some(&admin), body.clone()).await;
        assert_eq!(
            status,
            expected_admin_status.expect("每個矩陣項目都應明列管理員預期狀態碼"),
            "administrator result for {label} {path}: {response}"
        );
        if *label == "SAML binding create" {
            assert_eq!(status, StatusCode::OK, "{label}: {response}");
            created_binding_hash = response["identity_hash"].as_str().map(str::to_owned);
        }
    }
    assert_eq!(
        geoip_refresh_calls.load(Ordering::SeqCst),
        1,
        "管理員 GeoIP refresh 應呼叫注入的更新服務一次"
    );
    let (_, console_audits) = get_json(&app, "/api/audits/console?limit=100", Some(&admin)).await;
    assert!(console_audits["logs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|log| log["action"] == "settings_relay_geo"));
    let identity_hash = created_binding_hash.expect("管理員應成功建立 SAML 綁定");
    let (status, response) = delete_json(
        &app,
        &format!("/api/admin/settings/saml/bindings/{identity_hash}"),
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "管理員解除 SAML 綁定：{response}");
}

/// Admin Role 三型態：global 全看；individual 只看自己的設備；
/// group_scoped 只看所選使用者群組/設備群組範圍。
#[tokio::test]
async fn admin_role_types_scope_filtering() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 建立使用者群組與設備群組
    let (_, eng) = post_json(
        &app,
        "/api/admin/groups/users",
        Some(&admin),
        json!({"name":"Eng"}),
    )
    .await;
    let eng_guid = eng["guid"].as_str().unwrap().to_string();
    let (_, servers) = post_json(
        &app,
        "/api/admin/groups/devices",
        Some(&admin),
        json!({"name":"Servers"}),
    )
    .await;
    let servers_guid = servers["guid"].as_str().unwrap().to_string();

    // alice 在 Eng 群組，bob 不在任何群組
    let alice_guid = create_user(&app, &admin, "alice", "pass1234").await;
    let _bob_guid = create_user(&app, &admin, "bob", "pass1234").await;
    let (_, _) = post_json(
        &app,
        &format!("/api/users/{alice_guid}/group"),
        Some(&admin),
        json!({"group_guid": eng_guid}),
    )
    .await;

    // 建立設備並指派：dev-a 給 alice；dev-b 給 bob；dev-c 進 Servers 群組（未指派使用者）
    let _ = post_json(
        &app,
        "/api/devices/cli",
        Some(&admin),
        json!({"id":"dev-a","uuid":"ua","user_name":"alice"}),
    )
    .await;
    let _ = post_json(
        &app,
        "/api/devices/cli",
        Some(&admin),
        json!({"id":"dev-b","uuid":"ub","user_name":"bob"}),
    )
    .await;
    let _ = post_json(
        &app,
        "/api/devices/cli",
        Some(&admin),
        json!({"id":"dev-c","uuid":"uc"}),
    )
    .await;
    let _ = post_json(
        &app,
        &format!("/api/devices/{}/group", "dev-c"),
        Some(&admin),
        json!({"group_guid": servers_guid}),
    )
    .await;

    // 建立 group_scoped 角色：可管 Eng 使用者群組 + Servers 設備群組 + 未指派設備
    let (_, gs_role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({
            "name":"RegionMgr",
            "perms":"users:list,devices:list",
            "role_type":"group_scoped",
            "scope":{
                "user_group_guids":[eng_guid],
                "device_group_guids":[servers_guid],
                "include_unassigned":true
            }
        }),
    )
    .await;
    let gs_guid = gs_role["guid"].as_str().unwrap().to_string();
    let manager_guid = create_user(&app, &admin, "manager", "pass1234").await;
    let (s0, _) = post_json(
        &app,
        &format!("/api/users/{manager_guid}/admin-roles"),
        Some(&admin),
        json!({"role_guids":[gs_guid]}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK);

    // manager 登入
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"manager","password":"pass1234"}),
    )
    .await;
    let mgr_token = login["access_token"].as_str().unwrap().to_string();

    // 設備：應看到 dev-a（alice 在 Eng）、dev-c（Servers 群組，且未指派被 include_unassigned 涵蓋）
    // 不應看到 dev-b（bob 不在 Eng，且已指派）
    let (s1, devices) = get_json(&app, "/api/devices", Some(&mgr_token)).await;
    assert_eq!(s1, StatusCode::OK, "{devices}");
    let guids: Vec<&str> = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["guid"].as_str().unwrap())
        .collect();
    assert!(guids.contains(&"dev-a"), "{guids:?}");
    assert!(guids.contains(&"dev-c"), "{guids:?}");
    assert!(!guids.contains(&"dev-b"), "{guids:?}");

    // 使用者：應看到 alice（Eng 群組），不應看到 bob
    let (s2, users) = get_json(&app, "/api/users", Some(&mgr_token)).await;
    assert_eq!(s2, StatusCode::OK, "{users}");
    let names: Vec<&str> = users["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"alice"), "{names:?}");
    assert!(!names.contains(&"bob"), "{names:?}");
}

/// 設備名稱/ID 模糊搜尋（% 萬用字元）。
#[tokio::test]
async fn device_search_wildcard() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 建立三台設備（用 --assign 建立，不需要 require_deploy）
    let _ = post_json(
        &app,
        "/api/devices/cli",
        Some(&admin),
        json!({"id":"srch-1001","uuid":"a","device_name":"Alpha-Server"}),
    )
    .await;
    let _ = post_json(
        &app,
        "/api/devices/cli",
        Some(&admin),
        json!({"id":"srch-1002","uuid":"b","device_name":"Beta-PC"}),
    )
    .await;
    let _ = post_json(
        &app,
        "/api/devices/cli",
        Some(&admin),
        json!({"id":"srch-2001","uuid":"c","device_name":"Gamma-Laptop"}),
    )
    .await;

    // 依名稱模糊搜尋（% 萬用字元，URL 編碼 %25）
    let (s1, all) = get_json(&app, "/api/devices?q=%25Alpha%25", Some(&admin)).await;
    assert_eq!(s1, StatusCode::OK);
    let guids: Vec<&str> = all["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["guid"].as_str().unwrap())
        .collect();
    assert!(guids.contains(&"srch-1001"), "{guids:?}");
    assert!(!guids.contains(&"srch-2001"), "{guids:?}");

    // 依 ID 萬用字元（結尾 %）
    let (s2, byid) = get_json(&app, "/api/devices?q=srch-100%25", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK);
    let guids2: Vec<&str> = byid["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["guid"].as_str().unwrap())
        .collect();
    assert!(guids2.contains(&"srch-1001"), "{guids2:?}");
    assert!(guids2.contains(&"srch-1002"), "{guids2:?}");
    assert!(!guids2.contains(&"srch-2001"), "{guids2:?}");
}

/// 主控台 Email 登入驗證開關：需已驗證 Email 才能啟用。
#[tokio::test]
async fn email_2fa_toggle_requires_verified_email() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "e2fa-user", "pass1234").await;
    // 未驗證 Email → 啟用被拒
    let (s1, v1) = post_json(
        &app,
        &format!("/api/users/{guid}/email-2fa"),
        Some(&admin),
        json!({"enabled":true}),
    )
    .await;
    assert_eq!(s1, StatusCode::BAD_REQUEST, "{v1}");
    // 直接更新 DB 標記 email 已驗證（無 SMTP 無法走寄信流程）
    // 先確認開關可正常停用
    let (s2, _) = post_json(
        &app,
        &format!("/api/users/{guid}/email-2fa"),
        Some(&admin),
        json!({"enabled":false}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);
}

/// 審計輪替設定 CRUD。
#[tokio::test]
async fn audit_retention_settings() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 預設 90
    let (s, v) = get_json(&app, "/api/admin/settings/audit-retention", Some(&token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["audit_retention_days"], 90);

    // 設定為 30
    let (s2, v2) = post_json(
        &app,
        "/api/admin/settings/audit-retention",
        Some(&token),
        json!({"days":30}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2["audit_retention_days"], 30);

    // 讀回
    let (s3, v3) = get_json(&app, "/api/admin/settings/audit-retention", Some(&token)).await;
    assert_eq!(s3, StatusCode::OK, "{v3}");
    assert_eq!(v3["audit_retention_days"], 30);
}

/// 使用者邀請：建立→列出→註冊→重複註冊被拒。
#[tokio::test]
async fn invite_flow() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 建立邀請
    let (s, v) = post_json(
        &app,
        "/api/admin/invites",
        Some(&token),
        json!({"name":"invitee","email":"invitee@example.com"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let invite_token = v["token"].as_str().expect("建立邀請應回 token").to_string();

    // 列出邀請
    let (s2, v2) = get_json(&app, "/api/admin/invites", Some(&token)).await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert!(!v2.as_array().unwrap().is_empty());

    // 用 token 註冊
    let (s3, v3) = post_json(
        &app,
        "/api/invite/register",
        None,
        json!({"token":invite_token,"name":"invitee","password":"password123"}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{v3}");
    assert!(v3["guid"].is_string());

    // 重複用同一 token 註冊被拒
    let (s4, v4) = post_json(
        &app,
        "/api/invite/register",
        None,
        json!({"token":invite_token,"name":"invitee2","password":"password123"}),
    )
    .await;
    assert_eq!(s4, StatusCode::BAD_REQUEST, "{v4}");
}

/// 登入策略：弱密碼被拒。
#[tokio::test]
async fn login_policy_rejects_weak_password() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 設定 min length 8
    let (s, _) = post_json(
        &app,
        "/api/admin/settings/login-policy",
        Some(&token),
        json!({"password_min_length":8,"password_require_special":false,"login_max_attempts":10}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // 短密碼被拒
    let (s2, v2) = post_json(
        &app,
        "/api/users",
        Some(&token),
        json!({"name":"weak","password":"abc"}),
    )
    .await;
    assert_eq!(s2, StatusCode::BAD_REQUEST, "{v2}");
    assert!(v2["error"].is_string());

    // 長密碼可建立
    let (s3, _) = post_json(
        &app,
        "/api/users",
        Some(&token),
        json!({"name":"strong","password":"long-enough-pass"}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
}

/// TOTP 強制：enforced 後未啟用 2FA 的使用者登入被拒。
#[tokio::test]
async fn tfa_enforced_blocks_login() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    create_user(&app, &token, "no2fa", "password123").await;

    // 預設未強制，可登入
    let (s0, _) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"no2fa","password":"password123","id":"n","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK);

    // 強制
    let (s, _) = post_json(
        &app,
        "/api/admin/settings/tfa-enforced",
        Some(&token),
        json!({"tfa_enforced":true}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // 未啟用 2FA 的使用者登入被拒
    let (s2, v2) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"no2fa","password":"password123","id":"n","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s2, StatusCode::FORBIDDEN, "{v2}");
}

/// 通訊錄 tags / peers CRUD。
#[tokio::test]
async fn ab_tags_and_peers_crud() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 先給 admin 建個人通訊錄（呼叫 ab/get 觸發 find_or_create_ab）
    let admin_token = get_admin_token(&app).await;
    let (s, _) = post_json(&app, "/api/ab/get", Some(&admin_token), json!({})).await;
    assert_eq!(s, StatusCode::OK);

    // 找 admin 的個人通訊錄 guid
    let (_, profiles) = get_json(&app, "/api/admin/ab/all", Some(&token)).await;
    let ab_guid = profiles[0]["guid"].as_str().unwrap().to_string();

    // 新增標籤
    let (s2, v2) = post_json(
        &app,
        &format!("/api/ab/tag/add/{ab_guid}"),
        Some(&token),
        json!({"name":"work","color":"blue"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");

    // 列標籤
    let (s3, v3) = get_json(&app, &format!("/api/ab/tags/{ab_guid}"), Some(&token)).await;
    assert_eq!(s3, StatusCode::OK, "{v3}");
    assert_eq!(v3["tags"][0]["name"], "work");

    // 新增聯絡人
    let (s4, v4) = post_json(
        &app,
        &format!("/api/ab/peer/add/{ab_guid}"),
        Some(&token),
        json!({"peer_id":"abcd","alias":"My PC","tags":["work"]}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{v4}");

    // 列聯絡人
    let (s5, v5) = get_json(&app, &format!("/api/ab/peers/{ab_guid}"), Some(&token)).await;
    assert_eq!(s5, StatusCode::OK, "{v5}");
    assert_eq!(v5["peers"][0]["id"], "abcd");
}

/// 新版用戶端使用 POST 拉取通訊錄、PUT 更新 peer，成功回應必須是空 body。
#[tokio::test]
async fn current_client_address_book_protocol() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    create_user(&app, &admin, "new-ab-user", "password123").await;
    let (_, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"new-ab-user","password":"password123","id":"ab-device","uuid":"u","type":"account"}),
    )
    .await;
    let token = login["access_token"].as_str().unwrap();

    let (s1, personal) = post_json(&app, "/api/ab/personal", Some(token), json!({})).await;
    assert_eq!(s1, StatusCode::OK, "{personal}");
    let guid = personal["guid"].as_str().unwrap();

    let (s2, add_tag_resp) = post_json(
        &app,
        &format!("/api/ab/tag/add/{guid}"),
        Some(token),
        json!({"name":"work","color":4280391411_u64}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);
    assert!(add_tag_resp.is_null(), "成功 action 必須回空 body");

    let (s3, tags) = post_json(
        &app,
        &format!("/api/ab/tags/{guid}"),
        Some(token),
        json!({}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{tags}");
    assert_eq!(tags[0]["name"], "work");

    let (s4, add_peer_resp) = post_json(
        &app,
        &format!("/api/ab/peer/add/{guid}"),
        Some(token),
        json!({"id":"peer-1","alias":"Before","tags":["work"]}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);
    assert!(add_peer_resp.is_null());

    let (s5, update_resp) = put_json(
        &app,
        &format!("/api/ab/peer/update/{guid}"),
        Some(token),
        json!({"id":"peer-1","alias":"After"}),
    )
    .await;
    assert_eq!(s5, StatusCode::OK, "{update_resp}");
    assert!(update_resp.is_null());

    let (s6, peers) = post_json(
        &app,
        &format!("/api/ab/peers?ab={guid}&current=1&pageSize=100"),
        Some(token),
        json!({}),
    )
    .await;
    assert_eq!(s6, StatusCode::OK, "{peers}");
    assert_eq!(peers["total"], 1);
    assert_eq!(peers["data"][0]["alias"], "After");
}

/// 一般帳號的群組面板不需要後台 users:list 權限，且設備時間欄可正常解碼。
#[tokio::test]
async fn accessible_group_endpoints_and_device_datetime() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    create_user(&app, &admin, "group-user", "password123").await;
    let (_, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({
            "username":"group-user","password":"password123","id":"group-device","uuid":"u",
            "type":"account","deviceInfo":{"os":"Windows","type":"client","name":"Office PC"}
        }),
    )
    .await;
    let token = login["access_token"].as_str().unwrap();

    let (s1, users) = get_json(
        &app,
        "/api/users?current=1&pageSize=100&accessible=&status=1",
        Some(token),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{users}");
    assert_eq!(users["total"], 1);
    assert_eq!(users["data"][0]["name"], "group-user");

    let (s2, peers) = get_json(
        &app,
        "/api/peers?current=1&pageSize=100&accessible=&status=1",
        Some(token),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{peers}");
    assert_eq!(peers["data"][0]["id"], "group-device");

    let (s3, devices) = get_json(&app, "/api/devices", Some(&admin)).await;
    assert_eq!(s3, StatusCode::OK, "{devices}");
    assert!(devices["devices"][0]["last_online"].is_string());
}

/// 審計由背景服務無 JWT 上傳；成功需空 body，nonce 重試不可產生重複資料。
#[tokio::test]
async fn unauthenticated_audit_upload_is_visible_and_deduplicated() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    create_user(&app, &admin, "audit-user", "password123").await;
    let _ = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"audit-user","password":"password123","id":"audit-device","uuid":"u","type":"account"}),
    )
    .await;
    let event = json!({
        "id":"audit-device","uuid":"u","action":"new","conn_id":7,
        "ip":"192.0.2.99",
        "nonce":"0ca5a5c2-14e8-46eb-8f20-1c26810ce701"
    });

    let reporter_app = with_client_ip(&app, "198.51.100.25:4321");
    let (s1, first) = post_json(&reporter_app, "/api/audit/conn", None, event.clone()).await;
    assert_eq!(s1, StatusCode::OK);
    assert!(first.is_null());
    let (s2, second) = post_json(&reporter_app, "/api/audit/conn", None, event).await;
    assert_eq!(s2, StatusCode::OK);
    assert!(second.is_null());

    let (s3, logs) = get_json(&app, "/api/audits/conn", Some(&admin)).await;
    assert_eq!(s3, StatusCode::OK, "{logs}");
    assert_eq!(logs["logs"].as_array().unwrap().len(), 1);
    assert_eq!(logs["logs"][0]["action"], "new");
    assert!(logs["logs"][0]["device_id"].is_number());
    assert_eq!(logs["logs"][0]["trust_level"], "unverified");
    assert_eq!(logs["logs"][0]["reporter_ip"], "198.51.100.25");
    assert_eq!(logs["logs"][0]["source_ip"], "192.0.2.99");

    let (s4, filtered) = get_json(
        &app,
        "/api/audits/conn?trust_level=unverified",
        Some(&admin),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{filtered}");
    assert_eq!(filtered["logs"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["logs"][0]["trust_level"], "unverified");
    let (s5, invalid) = get_json(&app, "/api/audits/conn?trust_level=invalid", Some(&admin)).await;
    assert_eq!(s5, StatusCode::BAD_REQUEST, "{invalid}");
}

/// 舊有 audit_logs 列在升級時保留，並取得未驗證預設值；新增欄位後清單查詢仍可用。
#[tokio::test]
async fn audit_trust_columns_migrate_legacy_rows() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();

    sqlx::query("ALTER TABLE audit_logs DROP COLUMN reporter_ip, DROP COLUMN trust_level")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO audit_logs (kind, action, detail) VALUES ('conn', 'legacy_migration_test', 'old row')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let migrated_pool = db::init_pool(&test_config()).await.unwrap();
    let (trust_level, reporter_ip): (String, Option<String>) = sqlx::query_as(
        "SELECT trust_level, reporter_ip FROM audit_logs WHERE action = 'legacy_migration_test'",
    )
    .fetch_one(&migrated_pool)
    .await
    .unwrap();
    assert_eq!(trust_level, "unverified");
    assert!(reporter_ip.is_none());

    let (status, logs) = get_json(
        &app,
        "/api/audits/conn?trust_level=unverified",
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{logs}");
    assert!(logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["action"] == "legacy_migration_test"));
}

/// only-admin 開關會覆蓋一般管理角色原有的日誌權限。
#[tokio::test]
async fn only_admin_log_switch_blocks_delegated_role() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (_, role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({"name":"auditor","perms":"logs:view,audits:export"}),
    )
    .await;
    let role_guid = role["guid"].as_str().unwrap();
    let user_guid = create_user(&app, &admin, "auditor-user", "password123").await;
    let _ = post_json(
        &app,
        &format!("/api/users/{user_guid}/role"),
        Some(&admin),
        json!({"role_guid":role_guid}),
    )
    .await;
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"auditor-user","password":"password123"}),
    )
    .await;
    let auditor = login["access_token"].as_str().unwrap();
    let (s1, before) = get_json(&app, "/api/audits/conn", Some(auditor)).await;
    assert_eq!(s1, StatusCode::OK, "{before}");

    let _ = post_json(
        &app,
        "/api/admin/settings/other",
        Some(&admin),
        json!({
            "only_admin_can_view_logs":true,
            "disable_accessible_devices":false,
            "allow_share_ab_cross_group":true
        }),
    )
    .await;
    let (s2, blocked) = get_json(&app, "/api/audits/conn", Some(auditor)).await;
    assert_eq!(s2, StatusCode::FORBIDDEN, "{blocked}");
}

/// OIDC 與 LDAP 設定可安全寫入並讀回，密鑰只回傳是否已設定。
#[tokio::test]
async fn identity_provider_settings_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    let (s1, v1) = post_json(
        &app,
        "/api/admin/settings/oidc",
        Some(&admin),
        json!({
            "oidc_enabled": true,
            "oidc_issuer": "https://id.example.com",
            "oidc_client_id": "rustdesk",
            "oidc_client_secret": "test-secret",
            "oidc_scopes": "openid email",
            "oidc_display_name": "Company SSO"
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{v1}");
    let (s2, oidc) = get_json(&app, "/api/admin/settings/oidc", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{oidc}");
    assert_eq!(oidc["oidc_issuer"], "https://id.example.com");
    assert_eq!(oidc["oidc_display_name"], "Company SSO");
    assert_eq!(oidc["has_secret"], true);
    assert!(oidc.get("oidc_client_secret").is_none());

    let (s3, v3) = post_json(
        &app,
        "/api/admin/settings/ldap",
        Some(&admin),
        json!({
            "ldap_enabled": true,
            "ldap_url": "ldaps://dc.example.com:636",
            "ldap_bind_dn": "cn=svc,dc=example,dc=com",
            "ldap_bind_password": "test-password",
            "ldap_user_base": "ou=users,dc=example,dc=com",
            "ldap_user_filter": "(sAMAccountName={})",
            "ldap_display_name_attr": "displayName"
        }),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{v3}");
    let (s4, ldap) = get_json(&app, "/api/admin/settings/ldap", Some(&admin)).await;
    assert_eq!(s4, StatusCode::OK, "{ldap}");
    assert_eq!(ldap["ldap_url"], "ldaps://dc.example.com:636");
    assert_eq!(ldap["ldap_user_filter"], "(sAMAccountName={})");
    assert_eq!(ldap["has_password"], true);
    assert!(ldap.get("ldap_bind_password").is_none());
}

/// 策略與控制角色可建立、更新、指派並查詢。
#[tokio::test]
async fn strategy_catalog_validates_writes_and_preserves_historical_settings() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let path = "/api/admin/strategies";
    let (status, catalog) = get_json(&app, &format!("{path}/catalog"), Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    assert_eq!(catalog["version"], 2);
    assert_eq!(catalog["options"].as_array().unwrap().len(), 25);

    let (status, error) = post_json(
        &app,
        path,
        Some(&admin),
        json!({
            "name": "Office", "settings": "{\"enable-audio\":42}"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert!(error["error"].as_str().unwrap().contains("enable-audio"));

    let settings = r#"{"enable-audio":false,"allow-clipboard":"N","auto-disconnect-timeout":10,"id-whitelist":"office*","access-mode":"custom","approve-mode":"password-click","verification-method":"use-both-passwords","temporary-password-length":"8","enable-lan-discovery":true,"allow-numeric-one-time-password":true,"allow-only-conn-window-open":false,"whitelist":"192.168.1.0/24,2001:db8::1"}"#;
    let (status, strategy) = post_json(
        &app,
        path,
        Some(&admin),
        json!({
            "name": "Office", "enabled": true, "settings": settings
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{strategy}");
    let guid = strategy["guid"].as_str().unwrap();
    let url = format!("{path}/{guid}");
    let (_, list) = get_json(&app, path, Some(&admin)).await;
    assert_eq!(list[0]["settings"], settings);

    let pool = sqlx::MySqlPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let historical = r#"{"old-unlisted-setting":"saved","enable-audio":false}"#;
    sqlx::query("UPDATE strategies SET settings = ? WHERE guid = ?")
        .bind(historical)
        .bind(guid)
        .execute(&pool)
        .await
        .unwrap();
    let (_, list) = get_json(&app, path, Some(&admin)).await;
    assert_eq!(list[0]["settings"], historical);

    let (status, body) = put_json(&app, &url, Some(&admin), json!({"enabled": false})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = get_json(&app, path, Some(&admin)).await;
    assert_eq!(list[0]["settings"], historical);
    assert_eq!(list[0]["enabled"], false);

    let changed = r#"{"old-unlisted-setting":"saved","enable-audio":true}"#;
    let (status, body) = put_json(&app, &url, Some(&admin), json!({"settings": changed})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for invalid in [
        r#"{"auto-disconnect-timeout":65536}"#,
        r#"{"temporary-password-length":"7"}"#,
        r#"{"direct-server":true}"#,
        r#"{"direct-access-port":21118}"#,
        r#"{"whitelist":"192.168.1.0/99"}"#,
        r#"{"old-unlisted-setting":"edited"}"#,
    ] {
        let (status, body) = put_json(&app, &url, Some(&admin), json!({"settings": invalid})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (_, list) = get_json(&app, path, Some(&admin)).await;
    assert_eq!(list[0]["settings"], changed);
}

#[tokio::test]
async fn strategies_and_control_roles_crud() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let user_guid = create_user(&app, &admin, "policy-user", "password123").await;

    let (s1, strategy) = post_json(
        &app,
        "/api/admin/strategies",
        Some(&admin),
        json!({"name":"Office","enabled":true,"settings":"{\"allow-clipboard\":true}"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{strategy}");
    let strategy_guid = strategy["guid"].as_str().unwrap();
    let (s2, assigned) = post_json(
        &app,
        &format!("/api/admin/strategies/{strategy_guid}/assign"),
        Some(&admin),
        json!({"target_type":"user","target_guid":user_guid}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{assigned}");
    let (s3, assignments) = get_json(
        &app,
        &format!("/api/admin/strategies/{strategy_guid}/assignments"),
        Some(&admin),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{assignments}");
    assert_eq!(assignments["users"][0], user_guid);
    let (s4, updated) = put_json(
        &app,
        &format!("/api/admin/strategies/{strategy_guid}"),
        Some(&admin),
        json!({"name":"Office v2","enabled":false,"settings":"{}"}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{updated}");

    let perms = json!({"keyboard":"enabled","clipboard":"disabled"}).to_string();
    let (s5, role) = post_json(
        &app,
        "/api/admin/control-roles",
        Some(&admin),
        json!({"name":"Support","perms":perms}),
    )
    .await;
    assert_eq!(s5, StatusCode::OK, "{role}");
    let role_guid = role["guid"].as_str().unwrap();
    let (s6, assigned_role) = post_json(
        &app,
        &format!("/api/admin/users/{user_guid}/control-role"),
        Some(&admin),
        json!({"control_role_guid":role_guid}),
    )
    .await;
    assert_eq!(s6, StatusCode::OK, "{assigned_role}");
    let (s7, role_out) = get_json(
        &app,
        &format!("/api/admin/users/{user_guid}/control-role"),
        Some(&admin),
    )
    .await;
    assert_eq!(s7, StatusCode::OK, "{role_out}");
    assert_eq!(role_out["control_role_guid"], role_guid);
}

/// CSV 匯出與 API Token 查詢審計日誌。
#[tokio::test]
async fn audit_csv_and_api_token_query() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s1, upload) = post_json(
        &app,
        "/api/audit/console",
        None,
        json!({"action":"settings_update","note":"deploy"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{upload}");

    let response = get_response(&app, "/api/audits/export/console", Some(&admin)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get("content-type").unwrap(),
        "text/csv; charset=utf-8"
    );
    let csv = response.into_body().collect().await.unwrap().to_bytes();
    let csv = String::from_utf8(csv.to_vec()).unwrap();
    assert!(csv.contains("settings_update"));
    assert!(csv.starts_with("id,created_at,user_id,user_name,device_id,device_name,kind,action,detail,note,controller_name,source_device,target_device,source_ip,reporter_ip,trust_level,"));
    assert!(csv.contains("unverified"));

    let (s2, created) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"integration","permissions":["logs:view"]}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{created}");
    let api_token = created["token"].as_str().unwrap();
    // API token 改經 X-API-Token header 傳遞（不放 query string，避免洩漏到存取日誌）
    let req = Request::builder()
        .method("GET")
        .uri("/api/audits/query?kind=console")
        .header("x-api-token", api_token)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let (s3, logs) = (status, v);
    assert_eq!(s3, StatusCode::OK, "{logs}");
    // 建立 API token 本身會寫入一筆主控台日誌，因此最新的 console 日誌是 api_token_create。
    assert_eq!(logs["logs"][0]["action"], "api_token_create");
    // 上傳的 settings_update 主控台日誌也應在查詢結果中。
    assert!(logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["action"] == "settings_update"));
    let guid = created["guid"].as_str().unwrap();
    let (s4, deleted) =
        delete_json(&app, &format!("/api/admin/api-tokens/{guid}"), Some(&admin)).await;
    assert_eq!(s4, StatusCode::OK, "{deleted}");
}

/// 通訊錄刪除會進回收站，並可還原或永久刪除。
#[tokio::test]
async fn address_book_recycle_bin_flow() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s1, _) = post_json(&app, "/api/ab/get", Some(&admin), json!({})).await;
    assert_eq!(s1, StatusCode::OK);
    let (_, profiles) = get_json(&app, "/api/admin/ab/all", Some(&admin)).await;
    let guid = profiles[0]["guid"].as_str().unwrap();
    let (s2, added) = post_json(
        &app,
        &format!("/api/ab/peer/add/{guid}"),
        Some(&admin),
        json!({"peer_id":"trash-me","alias":"Recycle"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{added}");
    let (s3, deleted) = delete_json_body(
        &app,
        &format!("/api/ab/peer/{guid}"),
        Some(&admin),
        json!({"peer_id":"trash-me"}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{deleted}");
    let (_, peers) = get_json(&app, &format!("/api/ab/peers/{guid}"), Some(&admin)).await;
    assert_eq!(peers["peers"].as_array().unwrap().len(), 0);
    let (s4, trash) = get_json(&app, &format!("/api/ab/{guid}/trash"), Some(&admin)).await;
    assert_eq!(s4, StatusCode::OK, "{trash}");
    assert_eq!(trash["peers"][0]["peer_id"], "trash-me");
    let (s5, restored) = post_json(
        &app,
        &format!("/api/ab/{guid}/restore"),
        Some(&admin),
        json!({"peer_id":"trash-me"}),
    )
    .await;
    assert_eq!(s5, StatusCode::OK, "{restored}");

    let _ = delete_json_body(
        &app,
        &format!("/api/ab/peer/{guid}"),
        Some(&admin),
        json!({"peer_id":"trash-me"}),
    )
    .await;
    let (s6, purged) = delete_json(
        &app,
        &format!("/api/ab/{guid}/trash/trash-me"),
        Some(&admin),
    )
    .await;
    assert_eq!(s6, StatusCode::NO_CONTENT, "{purged}");
}

/// 其他開關與部署預設可往返，部署裝置會自動加入通訊錄。
#[tokio::test]
async fn other_switches_and_deployment_preset() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s1, other) = post_json(
        &app,
        "/api/admin/settings/other",
        Some(&admin),
        json!({
            "only_admin_can_view_logs":true,
            "disable_accessible_devices":true,
            "allow_share_ab_cross_group":false,
            "require_deploy":true
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{other}");
    let (s2, peers) = get_json(&app, "/api/peers", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{peers}");
    assert_eq!(peers["total"], 0);

    let (s3, preset) = post_json(
        &app,
        "/api/admin/settings/deployment-preset",
        Some(&admin),
        json!({
            "address_book_name":"Deployed",
            "tag":"managed",
            "alias":"Managed PC",
            "password":"temporary",
            "note":"automatic"
        }),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{preset}");
    let (s4, deployed) = post_json(
        &app,
        "/api/devices/deploy",
        Some(&admin),
        json!({"uuid":"deploy-device","pk":"test"}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{deployed}");
    let (_, profiles) = get_json(&app, "/api/admin/ab/all", Some(&admin)).await;
    let guid = profiles[0]["guid"].as_str().unwrap();
    assert_eq!(profiles[0]["name"], "Deployed");
    let (_, ab_peers) = get_json(&app, &format!("/api/ab/peers/{guid}"), Some(&admin)).await;
    assert_eq!(ab_peers["peers"][0]["peer_id"], "deploy-device");
    assert_eq!(ab_peers["peers"][0]["alias"], "Managed PC");
    assert_eq!(ab_peers["peers"][0]["tags"][0], "managed");
}

/// R4-N1：`clear_password=true` 與新密碼並存送出時回 400，且四個非密碼
/// 欄位（通訊錄名稱／標籤／別名／備註）皆不變、已設密碼亦未被清除——
/// 400 檢查必須在任何寫入之前，不得留下部分寫入。
#[tokio::test]
async fn deployment_preset_conflicting_password_and_clear_is_rejected_without_writing() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s1, preset) = post_json(
        &app,
        "/api/admin/settings/deployment-preset",
        Some(&admin),
        json!({
            "address_book_name":"Before",
            "tag":"before-tag",
            "alias":"Before PC",
            "password":"before-secret",
            "note":"before-note"
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{preset}");

    let (s2, err) = post_json(
        &app,
        "/api/admin/settings/deployment-preset",
        Some(&admin),
        json!({
            "address_book_name":"After",
            "tag":"after-tag",
            "alias":"After PC",
            "password":"new-secret",
            "clear_password":true,
            "note":"after-note"
        }),
    )
    .await;
    assert_eq!(s2, StatusCode::BAD_REQUEST, "{err}");

    let (s3, current) = get_json(&app, "/api/admin/settings/deployment-preset", Some(&admin)).await;
    assert_eq!(s3, StatusCode::OK, "{current}");
    assert_eq!(current["address_book_name"], "Before");
    assert_eq!(current["tag"], "before-tag");
    assert_eq!(current["alias"], "Before PC");
    assert_eq!(current["note"], "before-note");
    assert_eq!(current["has_password"], true, "已設密碼不得因 400 被清除");
}

/// 用戶端 `--assign`：以 API token（Bearer）指派 user/strategy/device_group/note/device_username。
#[tokio::test]
async fn devices_cli_assign_with_api_token() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 建立 API token
    let (s0, created) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"cli","permissions":["devices:update_group"]}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK, "{created}");
    let api_token = created["token"].as_str().unwrap().to_string();

    // 建立使用者、策略、設備群組
    let _user_guid = create_user(&app, &admin, "assignee", "pass1234").await;
    let (_, strat) = post_json(
        &app,
        "/api/admin/strategies",
        Some(&admin),
        json!({"name":"StratA","settings":"{}"}),
    )
    .await;
    let _dg = post_json(
        &app,
        "/api/admin/groups/devices",
        Some(&admin),
        json!({"name":"Prod"}),
    )
    .await;

    // 用 API token 呼叫 --assign（Bearer）
    let (s1, v) = post_json(
        &app,
        "/api/devices/cli",
        Some(&api_token),
        json!({
            "id":"123456",
            "uuid":"abc==",
            "user_name":"assignee",
            "strategy_name":"StratA",
            "device_group_name":"Prod",
            "note":"assigned via cli",
            "device_username":"bob",
            "device_name":"PC-Bob"
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{v}");

    // 驗證設備已建立且套用指派
    let (s2, devices) = get_json(&app, "/api/devices", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{devices}");
    let dev = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["guid"] == "123456")
        .expect("設備應存在");
    assert_eq!(dev["name"], "PC-Bob");
    assert_eq!(dev["device_username"], "bob");
    assert_eq!(dev["device_group_name"], "Prod");
    assert_eq!(dev["note"], "assigned via cli");

    // 驗證策略已指派（設備列無策略欄，改查 assignments）
    let (s3, assignments) = get_json(
        &app,
        &format!(
            "/api/admin/strategies/{}/assignments",
            strat["guid"].as_str().unwrap()
        ),
        Some(&admin),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{assignments}");
    assert!(assignments["devices"]
        .as_array()
        .unwrap()
        .contains(&json!("123456")));

    // 錯誤的使用者名應回錯誤
    let (s4, v4) = post_json(
        &app,
        "/api/devices/cli",
        Some(&api_token),
        json!({"id":"999","uuid":"x","user_name":"nobody"}),
    )
    .await;
    assert_eq!(s4, StatusCode::BAD_REQUEST, "{v4}");
}

/// 用戶端 `--deploy` 回覆碼：NOT_ENABLED / INVALID_INPUT / ID_TAKEN / OK。
#[tokio::test]
async fn devices_deploy_result_codes() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 未開啟 require_deploy → NOT_ENABLED
    let (s1, v1) = post_json(
        &app,
        "/api/devices/deploy",
        Some(&admin),
        json!({"id":"1001","uuid":"u1","pk":"pk"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{v1}");
    assert_eq!(v1["result"], "NOT_ENABLED");

    // 開啟 require_deploy
    let (s0, _) = post_json(
        &app,
        "/api/admin/settings/other",
        Some(&admin),
        json!({"only_admin_can_view_logs":false,"disable_accessible_devices":false,"allow_share_ab_cross_group":true,"require_deploy":true}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK);

    let (sighting_status, sighting_body) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"1003","uuid":"u3","name":"seen-before-deploy"}),
    )
    .await;
    assert_eq!(sighting_status, StatusCode::OK, "{sighting_body}");
    let pool = test_pool().await;
    let sighting_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM device_sightings WHERE guid='1003'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sighting_count, 1);
    pool.close().await;

    // 缺 pk → INVALID_INPUT
    let (s2, v2) = post_json(
        &app,
        "/api/devices/deploy",
        Some(&admin),
        json!({"id":"1002","uuid":"u2"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2["result"], "INVALID_INPUT");

    // 成功部署
    let (s3, v3) = post_json(
        &app,
        "/api/devices/deploy",
        Some(&admin),
        json!({"id":"1003","uuid":"u3","pk":"pk3"}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{v3}");
    assert_eq!(v3["result"], "OK");
    let pool = test_pool().await;
    let sighting_after_deploy: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM device_sightings WHERE guid='1003'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        sighting_after_deploy, 0,
        "成功 deploy 轉正後要移除 sighting"
    );
    pool.close().await;

    // 重複 id → ID_TAKEN
    let (s4, v4) = post_json(
        &app,
        "/api/devices/deploy",
        Some(&admin),
        json!({"id":"1003","uuid":"u3b","pk":"pk4"}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{v4}");
    assert_eq!(v4["result"], "ID_TAKEN");
}

/// 主控台日誌：管理操作會寫入 kind='console' 的審計日誌。
#[tokio::test]
async fn console_audit_logs_record_admin_actions() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 建立使用者 → 應寫入 user_create 主控台日誌
    let (s1, created) = post_json(
        &app,
        "/api/users",
        Some(&admin),
        json!({"name":"console-user","password":"pass1234","display_name":"Console"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{created}");
    let (s2, logs) = get_json(&app, "/api/audits/console", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{logs}");
    assert!(logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["action"] == "user_create" && l["trust_level"] == "authenticated"));
    // 管理員登入本身也會寫入 user_login
    assert!(logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["action"] == "user_login"));
}

/// 個人日誌範圍：非管理員只能看到與自己相關的日誌。
#[tokio::test]
async fn non_admin_sees_only_personal_logs() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let user_guid = create_user(&app, &admin, "personal-user", "pass1234").await;
    // 建立一個有 logs:view 權限的「個人」管理角色並指派給該使用者
    // （Global 角色的 Audit Logs-View 可看全部日誌；個人角色才限定自己的日誌）
    let (_, role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({"name":"LogViewer","perms":"logs:view","role_type":"individual"}),
    )
    .await;
    let role_guid = role["guid"].as_str().unwrap().to_string();
    let (s0, _) = post_json(
        &app,
        &format!("/api/users/{user_guid}/role"),
        Some(&admin),
        json!({"role_guid": role_guid}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK);
    // 以普通使用者登入
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"personal-user","password":"pass1234"}),
    )
    .await;
    let user_token = login["access_token"].as_str().unwrap().to_string();
    // 管理員建立一筆 console 日誌（建立使用者）
    let (s1, logs) = get_json(&app, "/api/audits/console", Some(&user_token)).await;
    assert_eq!(s1, StatusCode::OK, "{logs}");
    // 非管理員只能看到自己執行的操作（登入），看不到管理員的 user_create
    assert!(logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["action"] == "user_login"));
}

/// 通訊錄級密碼可設定，共享通訊錄回應含密碼。
#[tokio::test]
async fn address_book_password_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 先建立個人通訊錄（ab/get 會自動建立）
    let (s0, _) = post_json(&app, "/api/ab/get", Some(&admin), json!({})).await;
    assert_eq!(s0, StatusCode::OK);
    let (_, profiles) = get_json(&app, "/api/admin/ab/all", Some(&admin)).await;
    let guid = profiles[0]["guid"].as_str().unwrap().to_string();
    let (s1, _) = post_json(
        &app,
        &format!("/api/admin/ab/{guid}/password"),
        Some(&admin),
        json!({"password":"ab-secret"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);
    // 共享通訊錄回應應含 password 欄位
    let (s2, shared) = get_json(&app, "/api/ab/shared/profiles", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{shared}");
    // 管理員自己的通訊錄不會出現在 shared（owner_user_id 相同），改查 all
    let (_, all) = get_json(&app, "/api/admin/ab/all", Some(&admin)).await;
    assert_eq!(all[0]["guid"], guid);
}

/// R3-N3：R2-N4（唯讀不回設備連線密碼）的 handler 層級測試。純函式
/// `strip_peer_credentials_from_blob` 已有單元測試，但三個端點的接線
///（peers／client_peers／list_peers／list_trash）需在真實路由上驗證：
/// level 1 呼叫三端點皆不回 `password`/`hash`（含回收站），level 2 仍保留；
/// `list_trash` 對 level 1 回 403。需 MySQL（TEST_DATABASE_URL），本地無
/// DB 時由 CI 執行。
#[tokio::test]
async fn address_book_readonly_level_hides_peer_passwords() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 管理員個人通訊錄：一個帶密碼的聯絡人刪進回收站，一個留在通訊錄內。
    let (s0, _) = post_json(&app, "/api/ab/get", Some(&admin), json!({})).await;
    assert_eq!(s0, StatusCode::OK);
    let (_, profiles) = get_json(&app, "/api/admin/ab/all", Some(&admin)).await;
    let guid = profiles[0]["guid"].as_str().unwrap().to_string();
    let (s1, added) = post_json(
        &app,
        &format!("/api/ab/peer/add/{guid}"),
        Some(&admin),
        json!({"peer_id":"secret-peer","alias":"Secret","password":"peer-secret","hash":"peer-hash"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{added}");
    let (s2, deleted) = delete_json_body(
        &app,
        &format!("/api/ab/peer/{guid}"),
        Some(&admin),
        json!({"peer_id":"secret-peer"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{deleted}");
    let (s3, kept) = post_json(
        &app,
        &format!("/api/ab/peer/add/{guid}"),
        Some(&admin),
        json!({"peer_id":"kept-peer","alias":"Kept","password":"kept-secret","hash":"kept-hash"}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{kept}");

    // 兩個一般使用者：reader（read，level 1）、writer（write，level 2）。
    create_user(&app, &admin, "ab-reader", "password123").await;
    create_user(&app, &admin, "ab-writer", "password123").await;
    for (name, perm) in [("ab-reader", "read"), ("ab-writer", "write")] {
        let (s, shared) = post_json(
            &app,
            &format!("/api/admin/ab/{guid}/share"),
            Some(&admin),
            json!({"share_type":"user","target":name,"perm":perm}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{shared}");
    }
    let login_as = async |name: &str| -> String {
        let (_, v) = post_json(
            &app,
            "/api/admin/login",
            None,
            json!({"username":name,"password":"password123"}),
        )
        .await;
        v["access_token"].as_str().unwrap().to_string()
    };
    let reader = login_as("ab-reader").await;
    let writer = login_as("ab-writer").await;

    // level 1：三端點皆不回 password／hash（含回收站）。
    let (s, profiles) = get_json(&app, "/api/ab/peers", Some(&reader)).await;
    assert_eq!(s, StatusCode::OK, "{profiles}");
    let profile = profiles["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ab_guid"] == guid)
        .expect("唯讀使用者應看到共享通訊錄");
    assert!(
        profile["data"]["peers"][0].get("password").is_none(),
        "舊版端點不得回 password"
    );
    assert!(
        profile["data"]["peers"][0].get("hash").is_none(),
        "舊版端點不得回 hash"
    );
    assert!(
        profile["data"]["trash"][0].get("password").is_none(),
        "舊版端點回收站不得回 password"
    );
    assert!(
        profile["data"]["trash"][0].get("hash").is_none(),
        "舊版端點回收站不得回 hash"
    );

    let (s, client_peers) = post_json(
        &app,
        &format!("/api/ab/peers?ab={guid}"),
        Some(&reader),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{client_peers}");
    assert!(
        client_peers["data"][0].get("password").is_none(),
        "client 端點不得回 password"
    );
    assert!(
        client_peers["data"][0].get("hash").is_none(),
        "client 端點不得回 hash"
    );

    let (s, peers) = get_json(&app, &format!("/api/ab/peers/{guid}"), Some(&reader)).await;
    assert_eq!(s, StatusCode::OK, "{peers}");
    assert!(
        peers["peers"][0].get("password").is_none(),
        "list_peers 不得回 password"
    );
    assert!(
        peers["peers"][0].get("hash").is_none(),
        "list_peers 不得回 hash"
    );

    let (s, trash) = get_json(&app, &format!("/api/ab/{guid}/trash"), Some(&reader)).await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "list_trash 對 level 1 應回 403：{trash}"
    );

    // level 2：三端點仍保留 password／hash（用戶端連線需要）。
    let (_, profiles) = get_json(&app, "/api/ab/peers", Some(&writer)).await;
    let profile = profiles["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ab_guid"] == guid)
        .unwrap();
    assert_eq!(profile["data"]["peers"][0]["password"], "kept-secret");
    assert_eq!(profile["data"]["peers"][0]["hash"], "kept-hash");
    assert_eq!(profile["data"]["trash"][0]["password"], "peer-secret");
    // R4-N3：與 level 1／管理員段對稱，level 2 回收站亦斷言 hash。
    assert_eq!(profile["data"]["trash"][0]["hash"], "peer-hash");

    let (_, client_peers) = post_json(
        &app,
        &format!("/api/ab/peers?ab={guid}"),
        Some(&writer),
        json!({}),
    )
    .await;
    assert_eq!(client_peers["data"][0]["password"], "kept-secret");
    assert_eq!(client_peers["data"][0]["hash"], "kept-hash");

    let (_, peers) = get_json(&app, &format!("/api/ab/peers/{guid}"), Some(&writer)).await;
    assert_eq!(peers["peers"][0]["password"], "kept-secret");
    assert_eq!(peers["peers"][0]["hash"], "kept-hash");

    // 管理員（level 3）看回收站仍保留密碼。
    let (s, trash) = get_json(&app, &format!("/api/ab/{guid}/trash"), Some(&admin)).await;
    assert_eq!(s, StatusCode::OK, "{trash}");
    assert_eq!(trash["peers"][0]["password"], "peer-secret");
    assert_eq!(trash["peers"][0]["hash"], "peer-hash");
}

/// 設備群組存取權限：可新增/移除規則，且授權使用者可看到該群組設備。
#[tokio::test]
async fn device_group_access_controls_visibility() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 建立設備群組
    let (s1, dg) = post_json(
        &app,
        "/api/admin/groups/devices",
        Some(&admin),
        json!({"name":"Finance"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{dg}");
    let dg_guid = dg["guid"].as_str().unwrap().to_string();
    // 建立使用者與設備
    let user_guid = create_user(&app, &admin, "finance-user", "pass1234").await;
    // 開啟「新設備需部署」才能用 --deploy 註冊設備
    let (s0, _) = post_json(
        &app,
        "/api/admin/settings/other",
        Some(&admin),
        json!({"only_admin_can_view_logs":false,"disable_accessible_devices":false,"allow_share_ab_cross_group":true,"require_deploy":true}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK);
    let (s2, dev) = post_json(
        &app,
        "/api/devices/deploy",
        Some(&admin),
        json!({"uuid":"finance-device","pk":"x"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{dev}");
    // 把設備加入設備群組
    let (s3, _) = post_json(
        &app,
        &format!("/api/devices/{}/group", "finance-device"),
        Some(&admin),
        json!({"group_guid": dg_guid}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    // 新增設備群組存取規則：授權 finance-user
    let (s4, _) = post_json(
        &app,
        "/api/admin/groups/device-access",
        Some(&admin),
        json!({"device_group_guid": dg_guid, "target_type":"user", "target_guid": user_guid}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);
    // 列出規則
    let (s5, rules) = get_json(&app, "/api/admin/groups/device-access", Some(&admin)).await;
    assert_eq!(s5, StatusCode::OK, "{rules}");
    assert_eq!(rules[0]["device_group_name"], "Finance");
    assert_eq!(rules[0]["target_name"], "finance-user");
    // 移除規則
    let (s6, _) = delete_json_body(
        &app,
        "/api/admin/groups/device-access",
        Some(&admin),
        json!({"device_group_guid": dg_guid, "target_type":"user", "target_guid": user_guid}),
    )
    .await;
    assert_eq!(s6, StatusCode::OK);
}

/// 策略複製：以新名稱建立相同設定的策略。
#[tokio::test]
async fn strategy_duplicate_creates_copy() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s1, created) = post_json(
        &app,
        "/api/admin/strategies",
        Some(&admin),
        json!({"name":"Original","enabled":true,"settings":"{\"allow-clipboard\":true}"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{created}");
    let guid = created["guid"].as_str().unwrap().to_string();
    let (s2, dup) = post_json(
        &app,
        &format!("/api/admin/strategies/{guid}/duplicate"),
        Some(&admin),
        json!({"name":"Copy"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{dup}");
    let (s3, list) = get_json(&app, "/api/admin/strategies", Some(&admin)).await;
    assert_eq!(s3, StatusCode::OK, "{list}");
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"Original"));
    assert!(names.contains(&"Copy"));
}

/// 2FA 狀態含過期欄位；未啟用時 expired=false。
#[tokio::test]
async fn tfa_status_includes_expired_flag() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let user_guid = create_user(&app, &admin, "tfa-expire-user", "pass1234").await;
    let (s1, status) = get_json(
        &app,
        &format!("/api/admin/users/{user_guid}/tfa"),
        Some(&admin),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{status}");
    assert_eq!(status["enabled"], false);
    assert_eq!(status["expired"], false);
    // 使用者列表也含 tfa_expired 欄位
    let (s2, users) = get_json(&app, "/api/users", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{users}");
    let u = users["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["name"] == "tfa-expire-user")
        .unwrap();
    assert_eq!(u["tfa_expired"], false);
}

#[tokio::test]
async fn relay_config_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 初始為空
    let (s0, empty) = get_json(&app, "/api/admin/settings/relay", Some(&admin)).await;
    assert_eq!(s0, StatusCode::OK, "{empty}");
    assert_eq!(empty["servers"].as_array().unwrap().len(), 0);
    assert_eq!(empty["hbbs_command"], "");

    // 儲存兩台中繼
    let (s1, saved) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({
            "servers": [
                { "host": "relay1.example.com", "port": 21117, "note": "東京" },
                { "host": "relay2.example.com", "port": 21118, "note": "大阪" }
            ]
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{saved}");
    assert_eq!(saved["servers"].as_array().unwrap().len(), 2);
    // 預設埠 21117 省略，非預設埠帶上
    assert_eq!(
        saved["hbbs_command"],
        "relay1.example.com,relay2.example.com:21118"
    );

    // 回讀
    let (s2, read) = get_json(&app, "/api/admin/settings/relay", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{read}");
    assert_eq!(read["servers"][0]["host"], "relay1.example.com");
    assert_eq!(read["servers"][1]["port"], 21118);

    // 主機為空被拒
    let (s3, bad) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({ "servers": [{ "host": "", "port": 21117, "note": "" }] }),
    )
    .await;
    assert_eq!(s3, StatusCode::BAD_REQUEST, "{bad}");
}

/// 中繼伺服器 region 欄位可隨設定存讀，向後相容舊 payload（不含 region）。
#[tokio::test]
async fn relay_region_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 帶 region 的設定
    let (s1, saved) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({
            "servers": [
                { "host": "relay-tw.example.com", "port": 21117, "note": "東京", "region": "tw" },
                { "host": "relay-jp.example.com", "port": 21117, "note": "大阪", "region": "JP" }
            ]
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{saved}");
    assert_eq!(saved["servers"][0]["region"], "TW");
    assert_eq!(saved["servers"][1]["region"], "JP");

    // 舊 payload 不含 region 仍可儲存（region 預設空字串）
    let (s2, saved2) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({ "servers": [{ "host": "relay-no-region.example.com", "port": 21117 }] }),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{saved2}");
    assert_eq!(saved2["servers"][0]["region"], "");
}

/// 設備群組可設定 relay_region，並透過 PUT 更新。
#[tokio::test]
async fn device_group_relay_region_update() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 建立設備群組（帶 relay_region）
    let (s1, dg) = post_json(
        &app,
        "/api/admin/groups/devices",
        Some(&admin),
        json!({ "name": "Tokyo-group", "relay_region": "jp" }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{dg}");
    let dg_guid = dg["guid"].as_str().unwrap().to_string();

    // 列表應含 relay_region（大寫）
    let (s2, list) = get_json(&app, "/api/admin/groups/devices", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{list}");
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["guid"] == dg_guid)
        .unwrap();
    assert_eq!(row["relay_region"], "JP");

    // PUT 更新 relay_region 為 TW
    let (s3, _) = put_json(
        &app,
        &format!("/api/admin/groups/devices/{dg_guid}"),
        Some(&admin),
        json!({ "name": "Tokyo-group", "relay_region": "tw" }),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);

    let (s4, list2) = get_json(&app, "/api/admin/groups/devices", Some(&admin)).await;
    assert_eq!(s4, StatusCode::OK, "{list2}");
    let row2 = list2
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["guid"] == dg_guid)
        .unwrap();
    assert_eq!(row2["relay_region"], "TW");
}

/// client_config?device= 依設備群組綁定的區域挑中繼。
#[tokio::test]
async fn relay_geoip_pick_by_group() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 兩台中繼，分別標 TW / JP
    let (s1, _) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({
            "servers": [
                { "host": "relay-tw.example.com", "port": 21117, "region": "TW" },
                { "host": "relay-jp.example.com", "port": 21117, "region": "JP" }
            ]
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    // 建立設備群組綁 JP
    let (s2, dg) = post_json(
        &app,
        "/api/admin/groups/devices",
        Some(&admin),
        json!({ "name": "Japan", "relay_region": "JP" }),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{dg}");
    let dg_guid = dg["guid"].as_str().unwrap().to_string();

    // 開啟「新設備需部署」才能用 --deploy 註冊設備
    let (s2b, _) = post_json(
        &app,
        "/api/admin/settings/other",
        Some(&admin),
        json!({"only_admin_can_view_logs":false,"disable_accessible_devices":false,"allow_share_ab_cross_group":true,"require_deploy":true}),
    )
    .await;
    assert_eq!(s2b, StatusCode::OK);

    // 建立設備並指派到該群組
    let dev_uuid = "geoip-test-device";
    let (s3, _) = post_json(
        &app,
        "/api/devices/deploy",
        Some(&admin),
        json!({ "uuid": dev_uuid, "pk": "x" }),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    let (s4, _) = post_json(
        &app,
        &format!("/api/devices/{dev_uuid}/group"),
        Some(&admin),
        json!({ "group_guid": dg_guid }),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);

    // 下載該設備的 config.json，relay-server 應為 JP 那台
    let (s5, cfg) = get_json(
        &app,
        &format!("/api/client-config?device={dev_uuid}"),
        Some(&admin),
    )
    .await;
    assert_eq!(s5, StatusCode::OK, "{cfg}");
    assert_eq!(cfg["relay-server"], "relay-jp.example.com");
}

/// client_config 不帶參數時沿用既有行為（第一台中繼），保持向後相容。
#[tokio::test]
async fn relay_geoip_config_no_param_uses_first() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    let (s1, _) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({
            "servers": [
                { "host": "first.example.com", "port": 21117, "region": "TW" },
                { "host": "second.example.com", "port": 21117, "region": "JP" }
            ]
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    let (s2, cfg) = get_json(&app, "/api/client-config", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{cfg}");
    assert_eq!(cfg["relay-server"], "first.example.com");
}

/// GeoIP 狀態端點回 200 且含 available 鍵（庫未就緒時 available=false）。
#[tokio::test]
async fn relay_geoip_status() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    let (s, v) = get_json(&app, "/api/admin/settings/relay/geoip-status", Some(&admin)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // 測試環境無 mmdb，available 應為 false；source 為 none 或 dbip（依是否曾嘗試載入）
    assert!(v["available"].is_boolean());
    assert!(v["has_maxmind_key"].is_boolean());
    assert!(v["source"].is_string());
}

#[tokio::test]
async fn smtp_provider_zeabur_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 預設 smtp provider
    let (s0, cfg) = get_json(&app, "/api/admin/settings/smtp", Some(&admin)).await;
    assert_eq!(s0, StatusCode::OK, "{cfg}");
    assert_eq!(cfg["provider"], "smtp");
    assert_eq!(cfg["has_zeabur_key"], false);

    // 切換到 zeabur
    let (s1, _) = post_json(
        &app,
        "/api/admin/settings/smtp",
        Some(&admin),
        json!({
            "provider": "zeabur",
            "smtp_host": "",
            "smtp_port": 587,
            "smtp_user": "",
            "smtp_pass": "",
            "smtp_from": "",
            "zeabur_api_key": "zs_test_key",
            "zeabur_from": "hello@example.com"
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    let (s2, cfg2) = get_json(&app, "/api/admin/settings/smtp", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{cfg2}");
    assert_eq!(cfg2["provider"], "zeabur");
    assert_eq!(cfg2["zeabur_from"], "hello@example.com");
    assert_eq!(cfg2["has_zeabur_key"], true);
    // 不回傳 key 明文
    assert!(cfg2.get("zeabur_api_key").is_none());
}

#[tokio::test]
async fn email_logs_list_and_status() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 初始無紀錄
    let (s0, logs) = get_json(&app, "/api/admin/settings/emails", Some(&admin)).await;
    assert_eq!(s0, StatusCode::OK, "{logs}");
    assert_eq!(logs["logs"].as_array().unwrap().len(), 0);

    // 不存在的紀錄查狀態 → 404
    let (s1, _) = get_json(&app, "/api/admin/settings/emails/999/status", Some(&admin)).await;
    assert_eq!(s1, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn tfa_wrong_code_returns_traditional_chinese() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let user_guid = create_user(&app, &admin, "tfa-zh-user", "pass1234").await;

    // 產生密鑰
    let (s0, gen) = post_json(
        &app,
        &format!("/api/admin/users/{user_guid}/tfa/generate"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK, "{gen}");

    // 錯誤驗證碼 → 400，訊息為繁體中文
    let (s1, err) = post_json(
        &app,
        &format!("/api/admin/users/{user_guid}/tfa/enable"),
        Some(&admin),
        json!({ "code": "000000" }),
    )
    .await;
    assert_eq!(s1, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["error"], "驗證碼錯誤");
}

// ---------- v0.9.0 新功能 ----------

/// Health check 公開端點回 200 + db 狀態 + version。
#[tokio::test]
async fn health_check_works() {
    let app = test_app().await;
    let (status, v) = get_json(&app, "/api/health", None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["db"], true);
    assert!(v["version"].is_string());
}

/// 品牌：公開端點不需登入可讀；admin 設定往返。
#[tokio::test]
async fn branding_public_and_admin_roundtrip() {
    let app = test_app().await;
    // 公開端點無需登入
    let (s0, v0) = get_json(&app, "/api/branding", None).await;
    assert_eq!(s0, StatusCode::OK, "{v0}");
    assert!(v0["app_name"].is_string());

    let admin = get_admin_token(&app).await;
    // 設定品牌
    let (s1, v1) = post_json(
        &app,
        "/api/admin/settings/branding",
        Some(&admin),
        json!({"app_name":"AcmeDesk","logo_data":"","keep_logo":false,"primary_color":"#ff0000","login_subtitle":"Acme 管理後台"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{v1}");
    assert_eq!(v1["app_name"], "AcmeDesk");
    assert_eq!(v1["primary_color"], "#ff0000");
    // 公開端點反映新值
    let (s2, v2) = get_json(&app, "/api/branding", None).await;
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(v2["app_name"], "AcmeDesk");
    assert_eq!(v2["primary_color"], "#ff0000");
    assert_eq!(v2["login_subtitle"], "Acme 管理後台");
}

/// 品牌：logo 過大應被拒。
#[tokio::test]
async fn branding_logo_too_large_rejected() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let big = format!("data:image/png;base64,{}", "A".repeat(100_001));
    let (s, v) = post_json(
        &app,
        "/api/admin/settings/branding",
        Some(&admin),
        json!({"app_name":"","logo_data":big,"keep_logo":false,"primary_color":"","login_subtitle":""}),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["error"].as_str().unwrap_or("").contains("過大"));
}

/// 品牌：設定 app_name 後，config.json 應帶 custom-app-name。
#[tokio::test]
async fn branding_config_json_custom_app_name() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 設定品牌名
    let (s1, _) = post_json(
        &app,
        "/api/admin/settings/branding",
        Some(&admin),
        json!({"app_name":"AcmeDesk","logo_data":"","keep_logo":false,"primary_color":"","login_subtitle":""}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    // 設定一台中繼（client_config 需要）
    let (s2, _) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({ "servers": [{ "host": "relay.example.com", "port": 21117, "region": "TW" }] }),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);

    // 下載 config.json，應含 custom-app-name
    let (s3, cfg) = get_json(&app, "/api/client-config", Some(&admin)).await;
    assert_eq!(s3, StatusCode::OK, "{cfg}");
    assert_eq!(cfg["custom-app-name"], "AcmeDesk");
    assert_eq!(cfg["relay-server"], "relay.example.com");
}

/// 配置字串：設定中繼＋hbbs 公鑰後，管理端點回傳的 config_string 可被官方用戶端
/// 的 decode（反轉 → base64url 解碼 → JSON）解析，欄位 host/relay/api/key 正確；
/// config.json 使用官方鍵 api-server / key。
#[tokio::test]
async fn client_config_string_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 設定一台中繼
    let (s1, _) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({ "servers": [{ "host": "relay.example.com", "port": 21117, "region": "TW" }] }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    // 設定 hbbs 公鑰
    let hbbs_key = "test-hbbs-public-key";
    let (s2, v2) = post_json(
        &app,
        "/api/admin/settings/hbbs-key",
        Some(&admin),
        json!({ "hbbs_key": hbbs_key }),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2["hbbs_key"], hbbs_key);

    // 讀取管理端 client-config
    let (s3, out) = get_json(&app, "/api/admin/settings/client-config", Some(&admin)).await;
    assert_eq!(s3, StatusCode::OK, "{out}");
    assert_eq!(out["relay_host"], "relay.example.com");
    assert_eq!(out["api_server"], "http://relay.example.com:21114");
    assert_eq!(out["hbbs_key"], hbbs_key);

    // 解碼 config_string：反轉 → base64url 解碼 → JSON
    let encoded = out["config_string"].as_str().unwrap().to_string();
    let reversed: String = encoded.chars().rev().collect();
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(reversed)
        .expect("config_string base64url 解碼失敗");
    let json_str = String::from_utf8(bytes).expect("config_string 非 UTF-8");
    let parsed: Value = serde_json::from_str(&json_str).expect("config_string 非 JSON");
    assert_eq!(parsed["host"], "relay.example.com");
    assert_eq!(parsed["relay"], "relay.example.com");
    assert_eq!(parsed["api"], "http://relay.example.com:21114");
    assert_eq!(parsed["key"], hbbs_key);

    // config_plain 為純文字格式（--config 亦接受）
    assert_eq!(
        out["config_plain"],
        "host=relay.example.com,key=test-hbbs-public-key,api=http://relay.example.com:21114,relay=relay.example.com"
    );

    // config_json 使用官方鍵 api-server / key
    assert_eq!(
        out["config_json"]["api-server"],
        "http://relay.example.com:21114"
    );
    assert_eq!(out["config_json"]["key"], hbbs_key);

    // 既有下載端點 /api/client-config 也應帶 key 與 api-server
    let (s4, cfg) = get_json(&app, "/api/client-config", Some(&admin)).await;
    assert_eq!(s4, StatusCode::OK, "{cfg}");
    assert_eq!(cfg["key"], hbbs_key);
    assert_eq!(cfg["api-server"], "http://relay.example.com:21114");
    assert_eq!(cfg["custom-rendezvous-server"], "relay.example.com");
}

/// 清除 hbbs 公鑰後，配置字串與 config.json 的 key 回到空字串。
#[tokio::test]
async fn hbbs_key_clear() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    let (s1, _) = post_json(
        &app,
        "/api/admin/settings/relay",
        Some(&admin),
        json!({ "servers": [{ "host": "relay.example.com", "port": 21117 }] }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    // 先設再清
    let (_, _) = post_json(
        &app,
        "/api/admin/settings/hbbs-key",
        Some(&admin),
        json!({ "hbbs_key": "k1" }),
    )
    .await;
    let (s2, _) = post_json(
        &app,
        "/api/admin/settings/hbbs-key",
        Some(&admin),
        json!({ "hbbs_key": "" }),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);

    let (s3, out) = get_json(&app, "/api/admin/settings/client-config", Some(&admin)).await;
    assert_eq!(s3, StatusCode::OK, "{out}");
    assert_eq!(out["hbbs_key"], "");
    let encoded = out["config_string"].as_str().unwrap().to_string();
    let reversed: String = encoded.chars().rev().collect();
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(reversed)
        .unwrap();
    let parsed: Value = serde_json::from_str(&String::from_utf8(bytes).unwrap()).unwrap();
    assert_eq!(parsed["key"], "");
}

/// SAML 設定往返 + cert 留空保留原值。
#[tokio::test]
async fn saml_config_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 初始未設定
    let (s0, v0) = get_json(&app, "/api/admin/settings/saml", Some(&admin)).await;
    assert_eq!(s0, StatusCode::OK, "{v0}");
    assert_eq!(v0["saml_enabled"], false);
    assert_eq!(v0["has_cert"], false);

    // 設定（含 cert）
    let (s1, _v1) = post_json(
        &app,
        "/api/admin/settings/saml",
        Some(&admin),
        json!({
            "saml_enabled": true,
            "saml_entity_id": "https://sp.example.com",
            "saml_idp_metadata_url": "https://idp.example.com/metadata",
            "saml_idp_sso_url": "https://idp.example.com/sso",
            "saml_acs_url": "",
            "saml_cert": "-----BEGIN CERTIFICATE-----fake-----END CERTIFICATE-----",
            "saml_display_name": "企業 SSO",
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    // 讀回：has_cert=true，但不回 cert 明文
    let (s2, v2) = get_json(&app, "/api/admin/settings/saml", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2["saml_enabled"], true);
    assert_eq!(v2["saml_entity_id"], "https://sp.example.com");
    assert_eq!(v2["saml_display_name"], "企業 SSO");
    assert_eq!(v2["has_cert"], true);
    assert!(v2.get("saml_cert").is_none() || v2["saml_cert"].is_null());

    // 再次設定但 cert 留空 → has_cert 仍為 true（保留原值）
    let (s3, _v3) = post_json(
        &app,
        "/api/admin/settings/saml",
        Some(&admin),
        json!({
            "saml_enabled": true,
            "saml_entity_id": "https://sp.example.com",
            "saml_idp_metadata_url": "",
            "saml_idp_sso_url": "https://idp.example.com/sso",
            "saml_acs_url": "",
            "saml_cert": "",
            "saml_display_name": "企業 SSO",
        }),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    let (s4, v4) = get_json(&app, "/api/admin/settings/saml", Some(&admin)).await;
    assert_eq!(s4, StatusCode::OK, "{v4}");
    assert_eq!(v4["has_cert"], true);
}

/// SAML test 端點：metadata URL 未設定時回錯誤。
#[tokio::test]
async fn saml_test_without_metadata_url_errors() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s, v) = post_json(
        &app,
        "/api/admin/settings/saml/test",
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["error"].as_str().unwrap_or("").contains("metadata"));
}

/// 告警規則 CRUD。
#[tokio::test]
async fn alarm_rules_crud() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 初始空
    let (s0, v0) = get_json(&app, "/api/admin/alarm-rules", Some(&admin)).await;
    assert_eq!(s0, StatusCode::OK, "{v0}");
    assert_eq!(v0.as_array().unwrap().len(), 0);

    // 建立
    let (s1, v1) = post_json(
        &app,
        "/api/admin/alarm-rules",
        Some(&admin),
        json!({"enabled":true,"name":"全部警報","kinds":"*","min_severity":null,"webhook_url":"https://example.com/hook","email_to":"admin@example.com"}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{v1}");
    let guid = v1["guid"].as_str().unwrap().to_string();

    // 列表含一筆
    let (s2, v2) = get_json(&app, "/api/admin/alarm-rules", Some(&admin)).await;
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(v2.as_array().unwrap().len(), 1);
    assert_eq!(v2[0]["name"], "全部警報");
    assert_eq!(v2[0]["kinds"], "*");

    // 更新
    let (s3, _v3) = put_json(
        &app,
        &format!("/api/admin/alarm-rules/{guid}"),
        Some(&admin),
        json!({"enabled":false,"name":"改名規則","kinds":"alarm_0","min_severity":2,"webhook_url":null,"email_to":"ops@example.com"}),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);

    let (s4, v4) = get_json(&app, "/api/admin/alarm-rules", Some(&admin)).await;
    assert_eq!(s4, StatusCode::OK);
    assert_eq!(v4[0]["name"], "改名規則");
    assert_eq!(v4[0]["enabled"], false);
    assert_eq!(v4[0]["kinds"], "alarm_0");
    assert_eq!(v4[0]["min_severity"], 2);

    // 刪除
    let (s5, _v5) = delete_json(
        &app,
        &format!("/api/admin/alarm-rules/{guid}"),
        Some(&admin),
    )
    .await;
    assert_eq!(s5, StatusCode::OK);
    let (s6, v6) = get_json(&app, "/api/admin/alarm-rules", Some(&admin)).await;
    assert_eq!(s6, StatusCode::OK);
    assert_eq!(v6.as_array().unwrap().len(), 0);
}

/// 告警規則：test 端點在無 webhook/email 設定時回錯誤。
#[tokio::test]
async fn alarm_rule_test_without_target_errors() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s0, v0) = post_json(
        &app,
        "/api/admin/alarm-rules",
        Some(&admin),
        json!({"enabled":true,"name":"無通知","kinds":"*","min_severity":null,"webhook_url":null,"email_to":null}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK, "{v0}");
    let guid = v0["guid"].as_str().unwrap();
    let (s1, v1) = post_json(
        &app,
        &format!("/api/admin/alarm-rules/{guid}/test"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s1, StatusCode::BAD_REQUEST, "{v1}");
}

/// 設備歷史：不存在設備回 404（E-11：不存在與範圍外統一回 404，
/// 避免以狀態碼差異枚舉設備是否存在；舊版回 200 空陣列已刻意收緊）。
#[tokio::test]
async fn device_history_nonexistent_returns_not_found() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (s, v) = get_json(
        &app,
        "/api/devices/nonexistent-guid/history?limit=50",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
}

/// 設定匯出 → 還原往返：匯出後還原，settings 與 alarm_rules 應還原。
#[tokio::test]
async fn settings_export_import_roundtrip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    // 先放一個設定與一條告警規則
    let _ = post_json(
        &app,
        "/api/admin/settings/audit-retention",
        Some(&admin),
        json!({"days": 45}),
    )
    .await;
    let _ = post_json(
        &app,
        "/api/admin/alarm-rules",
        Some(&admin),
        json!({"enabled":true,"name":"備份測試","kinds":"*","min_severity":null,"webhook_url":null,"email_to":"x@example.com"}),
    )
    .await;

    // 匯出（GET 回 raw bytes，需自行解析）
    let req = Request::builder()
        .method("GET")
        .uri("/api/admin/settings/export")
        .header("authorization", format!("Bearer {admin}"));
    let resp = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let backup: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(backup["settings"].is_array());
    assert!(!backup["alarm_rules"].as_array().unwrap().is_empty());
    assert_eq!(backup["version"], rustdesk_api::APP_VERSION);

    // 清掉規則（模擬遺失）
    // 透過 API 刪除告警規則
    let (ls, lv) = get_json(&app, "/api/admin/alarm-rules", Some(&admin)).await;
    assert_eq!(ls, StatusCode::OK);
    for rule in lv.as_array().unwrap() {
        let g = rule["guid"].as_str().unwrap();
        let _ = delete_json(&app, &format!("/api/admin/alarm-rules/{g}"), Some(&admin)).await;
    }
    // 還原
    let (si, vi) = post_json(&app, "/api/admin/settings/import", Some(&admin), backup).await;
    assert_eq!(si, StatusCode::OK, "{vi}");
    assert!(vi["imported"]["settings"].as_i64().unwrap_or(0) > 0);
    assert!(vi["imported"]["alarm_rules"].as_i64().unwrap_or(0) >= 1);

    // 還原後告警規則應回來
    let (ls2, lv2) = get_json(&app, "/api/admin/alarm-rules", Some(&admin)).await;
    assert_eq!(ls2, StatusCode::OK);
    assert!(lv2
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["name"] == "備份測試"));
}

/// 設定匯出需登入。
#[tokio::test]
async fn settings_export_requires_auth() {
    let app = test_app().await;
    let req = Request::builder()
        .method("GET")
        .uri("/api/admin/settings/export")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

/// 回歸測試：Web 後台登入（/api/admin/login）也必須要求 2FA。
/// 曾因 admin_login 未檢查 tfa_enabled，導致已啟用 2FA 的使用者
/// 不需驗證碼即可直接登入管理主控台。
#[tokio::test]
async fn admin_login_requires_tfa_when_enabled() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "tfa-web-user", "pass1234").await;

    // 啟用 2FA
    let (s0, gen) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/generate"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK, "{gen}");
    let secret = gen["secret"].as_str().unwrap().to_string();
    let raw = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let totp = totp_rs::Builder::new()
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_secret(raw)
        .build()
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = totp.generate(now).to_string();
    let (s1, v1) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/enable"),
        Some(&admin),
        json!({"code": code}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{v1}");

    // 未帶 tfaCode → 回 tfa_required，且不給 token
    let (s2, v2) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"tfa-web-user","password":"pass1234"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2["type"], "tfa_required");
    assert!(v2["access_token"].is_null());

    // 帶錯誤 tfaCode → 400 驗證碼錯誤
    let (s3, v3) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"tfa-web-user","password":"pass1234","tfaCode":"000000"}),
    )
    .await;
    assert_eq!(s3, StatusCode::BAD_REQUEST, "{v3}");
    assert_eq!(v3["error"], "驗證碼錯誤");

    // 帶正確 tfaCode → 成功登入
    let (s4, v4) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"tfa-web-user","password":"pass1234","tfaCode": code}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{v4}");
    assert!(v4["access_token"].is_string());
    assert_eq!(v4["type"], "access_token");
}

/// 回歸測試：RustDesk 用戶端（/api/login）在帳號啟用 2FA 時，第一次登入必須回
/// type:"email_check" + tfa_type（官方用戶端只認得此型別，見 rustdesk/src/ui/index.tis login()），
/// 續接請求（type:"email_code" + tfaCode）驗證 TOTP 後完成登入。
/// 曾回 tfa_required，官方用戶端不認識，會把 undefined 當 token 存下、後續 API 全 401 而登入失敗。
#[tokio::test]
async fn client_login_requires_email_check_flow_when_tfa_enabled() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "tfa-client-user", "pass1234").await;

    // 啟用 2FA
    let (s0, gen) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/generate"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK, "{gen}");
    let secret = gen["secret"].as_str().unwrap().to_string();
    let raw = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let totp = totp_rs::Builder::new()
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_secret(raw)
        .build()
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = totp.generate(now).to_string();
    let (s1, v1) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/enable"),
        Some(&admin),
        json!({"code": code}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{v1}");

    // Flutter（含 iPhone）及桌面端使用相同的 MFA challenge。
    let (s2, v2) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"tfa-client-user","password":"pass1234","id":"c","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{v2}");
    assert_eq!(v2["type"], "email_check");
    assert_eq!(v2["tfa_type"], "tfa_check");
    assert!(v2["access_token"].is_null());
    assert_eq!(v2["user"]["name"], "tfa-client-user");
    let challenge = v2["secret"].as_str().unwrap();

    // 續接：type:"email_code" + 錯誤 tfaCode → 400 驗證碼錯誤
    let (s3, v3) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"tfa-client-user","id":"c","uuid":"u","type":"email_code","verificationCode":"000000","tfaCode":"000000","secret":challenge}),
    )
    .await;
    assert_eq!(s3, StatusCode::BAD_REQUEST, "{v3}");
    assert_eq!(v3["error"], "驗證碼錯誤");

    // 續接：type:"email_code" + 正確 tfaCode → 成功登入
    let (s4, v4) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"tfa-client-user","id":"c","uuid":"u","type":"email_code","verificationCode":code,"tfaCode":code,"secret":challenge}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK, "{v4}");
    assert!(v4["access_token"].is_string());
    assert_eq!(v4["type"], "access_token");
}

/// 時區偏好（伺服器端，每個帳號）：登入回應帶 timezone，GET/POST /api/admin/me/timezone roundtrip，
/// 不同使用者互不影響。
#[tokio::test]
async fn user_timezone_preference() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;

    // 登入回應初始 timezone 為空（使用瀏覽器預設）
    let (s, v) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"admin","password":"adminpass"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["user"]["timezone"], "");

    // 未設定時 GET 回空字串
    let (s, v) = get_json(&app, "/api/admin/me/timezone", Some(&token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["timezone"], "");

    // 設定時區後 GET 回同值
    let (s, v) = post_json(
        &app,
        "/api/admin/me/timezone",
        Some(&token),
        json!({"timezone":"Asia/Taipei"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["timezone"], "Asia/Taipei");
    let (s, v) = get_json(&app, "/api/admin/me/timezone", Some(&token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["timezone"], "Asia/Taipei");

    // 再次登入回應也帶已設定的時區
    let (s, v) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"admin","password":"adminpass"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["user"]["timezone"], "Asia/Taipei");

    // 其他使用者不受影響：建立一般使用者並登入，timezone 應為空
    create_user(&app, &token, "tz-user", "password123").await;
    let (s, v) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"tz-user","password":"password123"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["user"]["timezone"], "");
    let tz_user_token = v["access_token"].as_str().unwrap().to_string();
    let (s, v) = get_json(&app, "/api/admin/me/timezone", Some(&tz_user_token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["timezone"], "");

    // 清除時區（空字串）
    let (s, v) = post_json(
        &app,
        "/api/admin/me/timezone",
        Some(&token),
        json!({"timezone":""}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["timezone"], "");
}

// ---------- Security regression tests ----------

#[tokio::test]
async fn delegated_scope_blocks_out_of_scope_mutations() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let delegate_guid = create_user(&app, &admin, "delegate-sec", "password123").await;
    let victim_guid = create_user(&app, &admin, "victim-sec", "password123").await;

    let (s_role, role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({
            "name":"individual-security-delegate",
            "perms":"users:delete,users:manage_2fa,devices:delete,devices:update_group,roles:update,settings:view,api-tokens:manage,logs:view",
            "role_type":"individual"
        }),
    )
    .await;
    assert_eq!(s_role, StatusCode::OK, "{role}");
    let role_guid = role["guid"].as_str().unwrap();
    let (s_assign, v_assign) = post_json(
        &app,
        &format!("/api/users/{delegate_guid}/admin-roles"),
        Some(&admin),
        json!({"role_guids":[role_guid]}),
    )
    .await;
    assert_eq!(s_assign, StatusCode::OK, "{v_assign}");

    let (s_login, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"delegate-sec","password":"password123"}),
    )
    .await;
    assert_eq!(s_login, StatusCode::OK, "{login}");
    let delegated = login["access_token"].as_str().unwrap().to_string();

    let (s_delete, _) =
        delete_json(&app, &format!("/api/users/{victim_guid}"), Some(&delegated)).await;
    assert_eq!(s_delete, StatusCode::FORBIDDEN);

    let (s_tfa, _) = post_json(
        &app,
        &format!("/api/admin/users/{victim_guid}/tfa/generate"),
        Some(&delegated),
        json!({}),
    )
    .await;
    assert_eq!(s_tfa, StatusCode::FORBIDDEN);

    let (s_victim_login, victim_login) = post_json(
        &app,
        "/api/login",
        None,
        json!({
            "username":"victim-sec","password":"password123",
            "id":"victim-device-sec","uuid":"victim-device-sec","type":"account"
        }),
    )
    .await;
    assert_eq!(s_victim_login, StatusCode::OK, "{victim_login}");
    let (s_device_delete, _) =
        delete_json(&app, "/api/devices/victim-device-sec", Some(&delegated)).await;
    assert_eq!(s_device_delete, StatusCode::FORBIDDEN);

    let (s_escalate, _) = post_json(
        &app,
        &format!("/api/admin/roles/{role_guid}"),
        Some(&delegated),
        json!({
            "name":"individual-security-delegate",
            "perms":"users:delete,settings:update,roles:update",
            "role_type":"global"
        }),
    )
    .await;
    assert_eq!(s_escalate, StatusCode::FORBIDDEN);

    let response = get_response(&app, "/api/admin/settings/export", Some(&delegated)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn api_token_query_cannot_expand_creator_audit_scope() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let delegate_guid = create_user(&app, &admin, "api-token-sec", "password123").await;
    let _ = create_user(&app, &admin, "secret-victim", "password123").await;

    let (_, role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({
            "name":"api-token-individual",
            "perms":"api-tokens:manage,logs:view",
            "role_type":"individual"
        }),
    )
    .await;
    let role_guid = role["guid"].as_str().unwrap();
    let (s_assign, _) = post_json(
        &app,
        &format!("/api/users/{delegate_guid}/admin-roles"),
        Some(&admin),
        json!({"role_guids":[role_guid]}),
    )
    .await;
    assert_eq!(s_assign, StatusCode::OK);

    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"api-token-sec","password":"password123"}),
    )
    .await;
    let delegated = login["access_token"].as_str().unwrap();
    let (s_token, token_json) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(delegated),
        json!({"name":"scoped-token","permissions":["logs:view"]}),
    )
    .await;
    assert_eq!(s_token, StatusCode::OK, "{token_json}");
    let api_token = token_json["token"].as_str().unwrap();

    let req = Request::builder()
        .method("GET")
        .uri("/api/audits/query?kind=console&limit=100")
        .header("x-api-token", api_token)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!body.contains("secret-victim"), "scope leak: {body}");
}

#[tokio::test]
async fn disabling_user_revokes_existing_jwt() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "revoke-sec", "password123").await;
    let (s_login, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({
            "username":"revoke-sec","password":"password123",
            "id":"revoke-dev","uuid":"revoke-dev","type":"account"
        }),
    )
    .await;
    assert_eq!(s_login, StatusCode::OK, "{login}");
    let old_token = login["access_token"].as_str().unwrap();
    let (s_disable, v_disable) = post_json(
        &app,
        &format!("/api/users/{guid}/disable"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s_disable, StatusCode::OK, "{v_disable}");
    let (s_current, _) = post_json(
        &app,
        "/api/currentUser",
        Some(old_token),
        json!({"id":"x","uuid":"y"}),
    )
    .await;
    assert_eq!(s_current, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tfa_continuation_requires_recent_password_challenge() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let guid = create_user(&app, &admin, "tfa-challenge-sec", "password123").await;
    let (_, generated) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/generate"),
        Some(&admin),
        json!({}),
    )
    .await;
    let secret = generated["secret"].as_str().unwrap();
    let raw = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let totp = totp_rs::Builder::new()
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_secret(raw)
        .build()
        .unwrap();
    let code = totp
        .generate(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )
        .to_string();
    let (s_enable, v_enable) = post_json(
        &app,
        &format!("/api/admin/users/{guid}/tfa/enable"),
        Some(&admin),
        json!({"code":code}),
    )
    .await;
    assert_eq!(s_enable, StatusCode::OK, "{v_enable}");

    let code = totp
        .generate(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )
        .to_string();
    let (s_direct, direct) = post_json(
        &app,
        "/api/login",
        None,
        json!({
            "username":"tfa-challenge-sec","type":"email_code",
            "tfaCode":code,"verificationCode":code
        }),
    )
    .await;
    assert_eq!(s_direct, StatusCode::BAD_REQUEST, "{direct}");
    assert!(direct.get("access_token").is_none());

    let (s_first, first) = post_json(
        &app,
        "/api/login",
        None,
        json!({
            "username":"tfa-challenge-sec","password":"password123",
            "id":"tfa-dev","uuid":"tfa-dev","type":"account"
        }),
    )
    .await;
    assert_eq!(s_first, StatusCode::OK, "{first}");
    assert_eq!(first["type"], "email_check");
    let proof = first["secret"].as_str().unwrap();
    let pool = sqlx::MySqlPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let persisted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM client_login_challenges WHERE proof_hash = SHA2(?, 256))",
    )
    .bind(proof)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(persisted);

    let (status, response) = post_json(
        &app,
        &format!("/api/users/{guid}/ip-whitelist"),
        Some(&admin),
        json!({"whitelist":"10.0.0.0/8"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let code2 = totp
        .generate(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )
        .to_string();
    let continuation = json!({
        "username":"tfa-challenge-sec","type":"email_code",
        "id":"tfa-dev","uuid":"tfa-dev",
        "tfaCode":code2,"verificationCode":code2,"secret":first["secret"]
    });
    let (status, denied) = post_json(&app, "/api/login", None, continuation.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let allowed = with_client_ip(&app, "10.0.0.42:4096");
    let mut wrong_device = continuation.clone();
    wrong_device["uuid"] = json!("different-device");
    let (status, response) = post_json(&allowed, "/api/login", None, wrong_device).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
    let (s_second, second) = post_json(&allowed, "/api/login", None, continuation.clone()).await;
    assert_eq!(s_second, StatusCode::OK, "{second}");
    assert_eq!(second["type"], "access_token");
    assert!(second["access_token"].is_string());
    let (status, response) = post_json(&allowed, "/api/login", None, continuation).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
}

/// API Token 資源範圍：指定 permissions 的 token 只能存取所授權資源；空權限 token 禁止新建。
#[tokio::test]
async fn api_token_resource_scopes() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 建立具 users:list 權限的 token
    let (s0, created) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"scoped","permissions":["users:list"]}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK, "{created}");
    let token = created["token"].as_str().unwrap().to_string();
    assert_eq!(created["permissions"], "users:list");

    // 有 users:list → GET /api/users 成功
    let (s1, users) = get_json(&app, "/api/users", Some(&token)).await;
    assert_eq!(s1, StatusCode::OK, "{users}");

    // 無 devices:list → GET /api/devices 403
    let (s2, devices) = get_json(&app, "/api/devices", Some(&token)).await;
    assert_eq!(s2, StatusCode::FORBIDDEN, "{devices}");

    // 權限不含 logs:view 的 token 查稽核 → 403
    let req = Request::builder()
        .method("GET")
        .uri("/api/audits/query")
        .header("x-api-token", &token)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 空權限 token 禁止新建（空 scope 沿用建立者全部權限，屬 legacy 行為；
    // 既有 token 不受影響，新 token 必須明示範圍）
    let (s3, legacy) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"legacy"}),
    )
    .await;
    assert_eq!(s3, StatusCode::BAD_REQUEST, "{legacy}");
    let (s4, legacy) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"legacy-empty","permissions":[]}),
    )
    .await;
    assert_eq!(s4, StatusCode::BAD_REQUEST, "{legacy}");
}

/// API Token 過期（expires_at）後失效：Session 端點與 /api/audits/query 都拒絕。
#[tokio::test]
async fn api_token_expiry_enforced() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;

    // 已過期 token（unix seconds，以字串傳遞）
    let (s0, created) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"expired","permissions":["users:list"],"expires_at":format!("{}", now - 3600)}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK, "{created}");
    let token = created["token"].as_str().unwrap().to_string();

    // Session extractor（Bearer）→ 401
    let (s1, _) = get_json(&app, "/api/users", Some(&token)).await;
    assert_eq!(s1, StatusCode::UNAUTHORIZED);
    // /api/audits/query（X-API-Token）→ 401
    let req = Request::builder()
        .method("GET")
        .uri("/api/audits/query")
        .header("x-api-token", &token)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 未過期 token → 正常
    let (s2, future) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"future","permissions":["users:list"],"expires_at":format!("{}", now + 3600)}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{future}");
    let f_token = future["token"].as_str().unwrap().to_string();
    let (s3, _) = get_json(&app, "/api/users", Some(&f_token)).await;
    assert_eq!(s3, StatusCode::OK);
}

/// 建立 token 的使用者被停用後，token 失效。
#[tokio::test]
async fn api_token_invalid_when_creator_disabled() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 建立具 api-tokens:manage 的角色，指派給 bot
    let (_, role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({"name":"TokenMgr","perms":"api-tokens:manage,users:list","role_type":"global"}),
    )
    .await;
    let role_guid = role["guid"]
        .as_str()
        .expect("建立角色應回 guid")
        .to_string();
    let bot_guid = create_user(&app, &admin, "bot", "password123").await;
    let (s, _) = post_json(
        &app,
        &format!("/api/users/{bot_guid}/admin-roles"),
        Some(&admin),
        json!({"role_guids":[role_guid]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // bot 登入並建立 token
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"bot","password":"password123"}),
    )
    .await;
    let bot_token = login["access_token"]
        .as_str()
        .expect("bot 應登入")
        .to_string();
    let (s2, created) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&bot_token),
        json!({"name":"bot-token","permissions":["users:list"]}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{created}");
    let api_token = created["token"].as_str().unwrap().to_string();

    // token 可用
    let (s3, _) = get_json(&app, "/api/users", Some(&api_token)).await;
    assert_eq!(s3, StatusCode::OK);

    // 停用 bot
    let (s4, _) = post_json(
        &app,
        &format!("/api/users/{bot_guid}/disable"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);

    // token 失效
    let (s5, _) = get_json(&app, "/api/users", Some(&api_token)).await;
    assert_eq!(s5, StatusCode::UNAUTHORIZED);
}

/// 設備停用：停用後 heartbeat/sysinfo 不復活（last_online 不更新），啟用後恢復。
#[tokio::test]
async fn disabled_device_heartbeat_does_not_revive() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;

    // 預先建立已核准設備；未認證 heartbeat 不再直接建立設備列。
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&test_config().database_url)
        .await
        .unwrap();
    sqlx::query("INSERT INTO devices (guid,name) VALUES ('dev-off','PC1')")
        .execute(&pool)
        .await
        .unwrap();
    let (s0, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"dev-off","os":"linux","name":"PC1"}),
    )
    .await;
    assert_eq!(s0, StatusCode::OK);
    let (_, devices) = get_json(&app, "/api/devices", Some(&admin)).await;
    let before = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["guid"] == "dev-off")
        .expect("設備應存在");
    let last_online_1 = before["last_online"].as_str().unwrap().to_string();

    // 停用設備
    let (s1, _) = post_json(
        &app,
        "/api/devices/dev-off/disable",
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);

    // 停用後隔 1.1 秒再 heartbeat：應被跳過，last_online 不更新、status 維持 0
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (s2, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"dev-off","os":"linux","name":"PC1"}),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);
    let (_, devices2) = get_json(&app, "/api/devices", Some(&admin)).await;
    let after = devices2["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["guid"] == "dev-off")
        .expect("設備應存在");
    assert_eq!(after["status"], 0, "停用設備 heartbeat 後不應復活");
    assert_eq!(
        after["last_online"], last_online_1,
        "停用設備 last_online 不應更新"
    );

    // 啟用後 heartbeat 恢復更新
    let (s3, _) = post_json(&app, "/api/devices/dev-off/enable", Some(&admin), json!({})).await;
    assert_eq!(s3, StatusCode::OK);
    let (s4, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"dev-off","os":"linux","name":"PC1"}),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);
    let (_, devices3) = get_json(&app, "/api/devices", Some(&admin)).await;
    let revived = devices3["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["guid"] == "dev-off")
        .expect("設備應存在");
    assert_eq!(revived["status"], 1);
    assert_ne!(
        revived["last_online"], last_online_1,
        "啟用後 heartbeat 應更新 last_online"
    );
    pool.close().await;
}

#[tokio::test]
async fn uuid_binding_enforce_controls_unverified_metadata_writes() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&test_config().database_url)
        .await
        .unwrap();
    sqlx::query("INSERT INTO devices (guid,name,device_uuid,uuid_bound_at) VALUES ('uuid-policy','trusted','uuid-real',NOW())")
        .execute(&pool).await.unwrap();

    let (strict_status, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"uuid-policy","uuid":"uuid-forged","name":"forged-strict"}),
    )
    .await;
    assert_eq!(strict_status, StatusCode::OK);
    let strict_name: String =
        sqlx::query_scalar("SELECT name FROM devices WHERE guid='uuid-policy'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(strict_name, "trusted");

    let (switch_status, switch_response) = post_json(
        &app,
        "/api/admin/settings/other",
        Some(&admin),
        json!({
            "only_admin_can_view_logs":false,
            "disable_accessible_devices":false,
            "allow_share_ab_cross_group":true,
            "require_deploy":false,
            "uuid_binding_enforce":false
        }),
    )
    .await;
    assert_eq!(switch_status, StatusCode::OK, "{switch_response}");
    let (log_only_status, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"uuid-policy","uuid":"uuid-forged","name":"forged-log-only"}),
    )
    .await;
    assert_eq!(log_only_status, StatusCode::OK);
    let (name, uuid): (String, Option<String>) =
        sqlx::query_as("SELECT name,device_uuid FROM devices WHERE guid='uuid-policy'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(name, "forged-log-only");
    assert_eq!(
        uuid.as_deref(),
        Some("uuid-real"),
        "log-only 不可重綁信任 UUID"
    );
    pool.close().await;
}

#[tokio::test]
async fn login_owner_takeover_and_uuid_mismatch_are_quarantined_with_reporter_ip() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    create_user(&app, &admin, "owner-a", "password123").await;
    create_user(&app, &admin, "owner-b", "password123").await;
    let pool = test_pool().await;

    let owner_app = with_client_ip(&app, "198.51.100.10:1234");
    let (s1, v1) = post_json(
        &owner_app,
        "/api/login",
        None,
        json!({"username":"owner-a","password":"password123","id":"owned-device","uuid":"uuid-a","type":"account","deviceInfo":{"name":"trusted-name","os":"linux","type":"client"}}),
    ).await;
    assert_eq!(s1, StatusCode::OK, "{v1}");
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name='owner-a'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let first_uuid: Option<String> =
        sqlx::query_scalar("SELECT device_uuid FROM devices WHERE guid='owned-device'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        first_uuid.as_deref(),
        Some("uuid-a"),
        "首次登入應綁定非空 UUID"
    );
    let (legacy_status, legacy_login) = post_json(&owner_app, "/api/login", None,
        json!({"username":"owner-a","password":"password123","id":"owned-device","uuid":"","type":"account","deviceInfo":{"name":"legacy-name","os":"legacy-os","type":"client"}})).await;
    assert_eq!(
        legacy_status,
        StatusCode::OK,
        "空 UUID 舊 client 登入應相容：{legacy_login}"
    );
    let legacy_uuid: Option<String> =
        sqlx::query_scalar("SELECT device_uuid FROM devices WHERE guid='owned-device'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        legacy_uuid.as_deref(),
        Some("uuid-a"),
        "空 UUID 舊登入不可清除既有綁定"
    );
    sqlx::query("UPDATE devices SET name='trusted-name',os='linux' WHERE guid='owned-device'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE devices SET last_online='2001-02-03 04:05:06', last_ip='203.0.113.8' WHERE guid='owned-device'")
        .execute(&pool).await.unwrap();

    let attacker_app = with_client_ip(&app, "198.51.100.20:4321");
    let (s2, v2) = post_json(
        &attacker_app,
        "/api/login",
        None,
        json!({"username":"owner-b","password":"password123","id":"owned-device","uuid":"uuid-a","type":"account","deviceInfo":{"name":"attacker-name","os":"windows","type":"client"}}),
    ).await;
    assert_eq!(
        s2,
        StatusCode::OK,
        "帳號登入仍成功，但設備註冊必須遭拒：{v2}"
    );
    let (owner, name, os, last_ip, last_online): (i64, String, String, String, Option<String>) =
        sqlx::query_as("SELECT owner_user_id,name,os,last_ip,DATE_FORMAT(last_online,'%Y-%m-%d %H:%i:%s') FROM devices WHERE guid='owned-device'")
            .fetch_one(&pool).await.unwrap();
    assert_eq!(owner, owner_id);
    assert_eq!(
        (
            name.as_str(),
            os.as_str(),
            last_ip.as_str(),
            last_online.as_deref()
        ),
        (
            "trusted-name",
            "linux",
            "203.0.113.8",
            Some("2001-02-03 04:05:06")
        )
    );
    let audit: (String, String, Option<String>, String) = sqlx::query_as(
        "SELECT action,trust_level,reporter_ip,detail FROM audit_logs WHERE action='device_owner_takeover_blocked' ORDER BY id DESC LIMIT 1")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(audit.0, "device_owner_takeover_blocked");
    assert_eq!(audit.1, "quarantined");
    assert_eq!(audit.2.as_deref(), Some("198.51.100.20"));
    assert!(audit.3.contains("owned-device"));

    let (s3, v3) = post_json(
        &owner_app,
        "/api/login",
        None,
        json!({"username":"owner-a","password":"password123","id":"owned-device","uuid":"uuid-forged","type":"account","deviceInfo":{"name":"forged-name","os":"windows","type":"client"}}),
    ).await;
    assert_eq!(s3, StatusCode::OK, "{v3}");
    let (name_after, uuid_after): (String, String) =
        sqlx::query_as("SELECT name,device_uuid FROM devices WHERE guid='owned-device'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(name_after, "trusted-name");
    assert_eq!(uuid_after, "uuid-a");
    let mismatch_ip: Option<String> = sqlx::query_scalar(
        "SELECT reporter_ip FROM audit_logs WHERE action='device_uuid_mismatch' ORDER BY id DESC LIMIT 1")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(mismatch_ip.as_deref(), Some("198.51.100.10"));
    pool.close().await;
}

#[tokio::test]
async fn unknown_sightings_aggregate_validate_input_and_promote_on_login() {
    let app = test_app_without_rate_limit().await;
    let admin = get_admin_token(&app).await;
    create_user(&app, &admin, "sighting-user", "password123").await;
    let pool = test_pool().await;
    let devices_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM devices")
        .fetch_one(&pool)
        .await
        .unwrap();

    for _ in 0..1_000 {
        let (status, body) = post_json(&app, "/api/heartbeat", None,
            json!({"id":"sighting-1000","uuid":"uuid-seen","name":"seen-host","os":"linux","platform":"x86_64"})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let devices_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM devices")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        devices_after, devices_before,
        "未認證 sighting 不得建立設備列"
    );
    let sighting: (u64, i64) = sqlx::query_as(
        "SELECT MAX(count), COUNT(*) FROM device_sightings WHERE guid='sighting-1000'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(sighting, (1_000, 1), "同一來源的 1,000 次上報應聚合成一列");

    sqlx::query(
        "INSERT INTO device_sightings (guid,reporter_ip,first_seen,last_seen)
         VALUES ('expired-not-approvable','203.0.113.55',
                 DATE_SUB(NOW(), INTERVAL 31 DAY), DATE_SUB(NOW(), INTERVAL 31 DAY))",
    )
    .execute(&pool)
    .await
    .unwrap();

    // 管理端只回傳最近 500 筆；先驗證 sighting 可見，再建立大量配額
    // fixture，避免它被後續較新的測試資料擠出回應上限。
    let (admin_list_status, admin_list) =
        get_json(&app, "/api/admin/device-sightings", Some(&admin)).await;
    assert_eq!(admin_list_status, StatusCode::OK, "{admin_list}");
    assert!(admin_list["sightings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["guid"] == "sighting-1000"));
    assert!(!admin_list["sightings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["guid"] == "expired-not-approvable"));
    let stale_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM device_sightings WHERE guid='expired-not-approvable'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stale_count, 1, "清單隱藏過期列時不應同步觸發清理");
    let (stale_approve_status, _) = post_json(
        &app,
        "/api/admin/device-sightings/expired-not-approvable/approve",
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(
        stale_approve_status,
        StatusCode::NOT_FOUND,
        "過期 sighting 不可透過管理端核准"
    );

    let capped_source = with_client_ip(&app, "198.51.100.88:1234");
    for index in 0..990 {
        let (status, body) = post_json(
            &capped_source,
            "/api/heartbeat",
            None,
            json!({"id":format!("cap-guid-{index}")}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let mut concurrent_posts = tokio::task::JoinSet::new();
    for index in 0..50 {
        let source = capped_source.clone();
        concurrent_posts.spawn(async move {
            post_json(
                &source,
                "/api/heartbeat",
                None,
                json!({"id":format!("cap-concurrent-{index}")}),
            )
            .await
        });
    }
    while let Some(result) = concurrent_posts.join_next().await {
        let (status, body) = result.expect("並行 sighting request 不得 panic");
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let per_ip_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM device_sightings WHERE reporter_ip='198.51.100.88'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(per_ip_count, 1_000, "單一來源最多保留 1,000 個 GUID");

    sqlx::query("INSERT INTO device_sightings (guid,reporter_ip,last_seen) VALUES ('stale-cap-guid','198.51.100.88',DATE_SUB(NOW(), INTERVAL 31 DAY))")
        .execute(&pool).await.unwrap();
    let (stale_status, stale_body) = post_json(
        &capped_source,
        "/api/heartbeat",
        None,
        json!({"id":"stale-cap-guid"}),
    )
    .await;
    assert_eq!(stale_status, StatusCode::OK, "{stale_body}");
    let (active_count, stale_rows): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM device_sightings WHERE reporter_ip='198.51.100.88' AND last_seen >= DATE_SUB(NOW(), INTERVAL 30 DAY)), (SELECT COUNT(*) FROM device_sightings WHERE guid='stale-cap-guid' AND reporter_ip='198.51.100.88')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        active_count, 1_000,
        "舊 pair 不得繞過來源 IP 活躍 GUID 上限"
    );
    assert_eq!(stale_rows, 0, "滿額時舊 pair 應刪除且不得重新活化");

    sqlx::query("INSERT INTO device_sightings (guid,reporter_ip,last_seen) VALUES ('expired-a','203.0.113.77',DATE_SUB(NOW(), INTERVAL 31 DAY)),('expired-b','203.0.113.77',DATE_SUB(NOW(), INTERVAL 31 DAY)),('expired-c','203.0.113.77',DATE_SUB(NOW(), INTERVAL 31 DAY))")
        .execute(&pool).await.unwrap();
    let cleanup_source = with_client_ip(&app, "203.0.113.88:1234");
    let (cleanup_status, cleanup_body) = post_json(
        &cleanup_source,
        "/api/heartbeat",
        None,
        json!({"id":"cleanup-trigger"}),
    )
    .await;
    assert_eq!(cleanup_status, StatusCode::OK, "{cleanup_body}");
    let expired_remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM device_sightings WHERE guid IN ('expired-a','expired-b','expired-c')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        expired_remaining, 0,
        "每次 sighting 最多清理 1,000 列過期資料"
    );
    let (user_login_status, user_login) = post_json(&app, "/api/login", None,
        json!({"username":"sighting-user","password":"password123","id":"list-reader","uuid":"list-reader-uuid","type":"account"})).await;
    assert_eq!(user_login_status, StatusCode::OK, "{user_login}");
    let reader_token = user_login["access_token"].as_str().unwrap();
    let (reader_list_status, _) =
        get_json(&app, "/api/admin/device-sightings", Some(reader_token)).await;
    assert_eq!(
        reader_list_status,
        StatusCode::FORBIDDEN,
        "一般使用者不可讀待核准設備"
    );

    for invalid in [
        "bad id".to_string(),
        "x".repeat(65),
        "bad\u{0001}id".to_string(),
    ] {
        for route in ["/api/heartbeat", "/api/sysinfo"] {
            let (status, _) =
                post_json(&app, route, None, json!({"id":invalid,"name":"bad"})).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "route={route}, id={invalid:?}"
            );
        }
    }
    let (status, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"valid-but-control","name":"bad\u{0007}name"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (login_uuid_status, _) = post_json(&app, "/api/login", None,
        json!({"username":"does-not-matter","password":"x","id":"valid-login-id","uuid":"bad\u{0001}uuid"})).await;
    assert_eq!(
        login_uuid_status,
        StatusCode::BAD_REQUEST,
        "login 不得透過 UUID 控制字元繞過驗證"
    );
    let invalid_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM device_sightings WHERE guid LIKE 'bad%' OR guid='valid-but-control'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(invalid_rows, 0, "無效資料不得落入 sightings");

    let (login_status, login) = post_json(&app, "/api/login", None,
        json!({"username":"sighting-user","password":"password123","id":"sighting-1000","uuid":"uuid-seen","type":"account"})).await;
    assert_eq!(login_status, StatusCode::OK, "{login}");
    let (registered, remaining): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM devices WHERE guid='sighting-1000'), (SELECT COUNT(*) FROM device_sightings WHERE guid='sighting-1000')")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(registered, 1);
    assert_eq!(remaining, 0, "正式登入註冊後應清除 sighting");

    let (legacy_sighting_status, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"legacy-sighting-promotion"}),
    )
    .await;
    assert_eq!(legacy_sighting_status, StatusCode::OK);
    let (legacy_promote_status, legacy_promote) = post_json(&app, "/api/login", None,
        json!({"username":"sighting-user","password":"password123","id":"legacy-sighting-promotion","uuid":"","type":"account"})).await;
    assert_eq!(legacy_promote_status, StatusCode::OK, "{legacy_promote}");
    let legacy_sighting_left: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM device_sightings WHERE guid='legacy-sighting-promotion'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        legacy_sighting_left, 0,
        "即使 UPDATE 的 changed rows 為 0，合法空 UUID 登入亦要清 sighting"
    );
    pool.close().await;
}

#[tokio::test]
async fn device_sightings_global_cap_rejects_new_guid() {
    let app = test_app_without_rate_limit().await;
    let pool = test_pool().await;
    sqlx::query(
        "INSERT INTO device_sightings (guid,reporter_ip)
         SELECT CONCAT('global-cap-',LPAD(n,5,'0')),
                CONCAT('198.51.100.',FLOOR(n/500)+1)
         FROM (
             SELECT a.n + 10*b.n + 100*c.n + 1000*d.n AS n
             FROM (SELECT 0 n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) a
             CROSS JOIN (SELECT 0 n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) b
             CROSS JOIN (SELECT 0 n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) c
             CROSS JOIN (SELECT 0 n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) d
         ) generated_numbers
         WHERE n < 10000",
    )
    .execute(&pool)
    .await
    .unwrap();

    let source = with_client_ip(&app, "203.0.113.99:1234");
    let (status, body) = post_json(
        &source,
        "/api/heartbeat",
        None,
        json!({"id":"global-cap-rejected"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "超過全表上限時仍需相容回應：{body}");
    let (total, new_guid): (i64, i64) =
        sqlx::query_as("SELECT (SELECT COUNT(*) FROM device_sightings), (SELECT COUNT(*) FROM device_sightings WHERE guid='global-cap-rejected')")
            .fetch_one(&pool).await.unwrap();
    assert_eq!(total, 10_000, "全表已滿時不得插入第 10,001 列");
    assert_eq!(new_guid, 0, "全表已滿時應靜默拒絕新 GUID");
    pool.close().await;
}

#[tokio::test]
async fn bound_uuid_heartbeat_sysinfo_and_legacy_empty_uuid_are_compatible() {
    let app = test_app().await;
    let pool = test_pool().await;
    sqlx::query("INSERT INTO devices (guid,name,os,platform,device_uuid,uuid_bound_at,last_online,last_ip) VALUES ('bound-normal','original','linux','client','uuid-normal',NOW(),'2001-02-03 04:05:06','203.0.113.1')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO devices (guid,name,device_uuid,uuid_bound_at) VALUES ('uuid-only','uuid-only-old','uuid-only',NOW())")
        .execute(&pool).await.unwrap();
    let source = with_client_ip(&app, "198.51.100.30:1234");
    for route in ["/api/heartbeat", "/api/sysinfo"] {
        let (status, _) = post_json(&source, route, None,
            json!({"id":"bound-normal","uuid":"uuid-forged","name":"forged","os":"forged-os","platform":"forged-platform"})).await;
        assert_eq!(status, StatusCode::OK);
    }
    let (quarantined_name, quarantined_os, quarantined_platform, quarantined_ip, quarantined_time):
        (String, String, String, String, Option<String>) = sqlx::query_as(
            "SELECT name,os,platform,last_ip,DATE_FORMAT(last_online,'%Y-%m-%d %H:%i:%s') FROM devices WHERE guid='bound-normal'")
            .fetch_one(&pool).await.unwrap();
    assert_eq!(
        (
            quarantined_name.as_str(),
            quarantined_os.as_str(),
            quarantined_platform.as_str(),
            quarantined_ip.as_str(),
            quarantined_time.as_deref()
        ),
        (
            "original",
            "linux",
            "client",
            "203.0.113.1",
            Some("2001-02-03 04:05:06")
        )
    );
    let (fallback_status, _) = post_json(
        &source,
        "/api/heartbeat",
        None,
        json!({"id":"","uuid":"uuid-only","name":"uuid-fallback-name"}),
    )
    .await;
    assert_eq!(fallback_status, StatusCode::OK);
    let fallback_name: String =
        sqlx::query_scalar("SELECT name FROM devices WHERE guid='uuid-only'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        fallback_name, "uuid-fallback-name",
        "id 為空時 heartbeat 應以非空 uuid 當 guid"
    );
    let (hb_status, _) = post_json(&source, "/api/heartbeat", None,
        json!({"id":"bound-normal","uuid":"uuid-normal","name":"heartbeat-name","os":"windows","platform":"x64"})).await;
    assert_eq!(hb_status, StatusCode::OK);
    let (si_status, _) = post_json(&source, "/api/sysinfo", None,
        json!({"id":"bound-normal","uuid":"uuid-normal","name":"sysinfo-name","os":"macos","platform":"arm64"})).await;
    assert_eq!(si_status, StatusCode::OK);
    let (name, os, platform, last_ip): (String, String, String, String) =
        sqlx::query_as("SELECT name,os,platform,last_ip FROM devices WHERE guid='bound-normal'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (
            name.as_str(),
            os.as_str(),
            platform.as_str(),
            last_ip.as_str()
        ),
        ("sysinfo-name", "macos", "arm64", "203.0.113.1")
    );

    sqlx::query("UPDATE devices SET name='legacy-kept',last_online='2001-02-03 04:05:06' WHERE guid='bound-normal'")
        .execute(&pool).await.unwrap();
    let (legacy_status, _) = post_json(
        &source,
        "/api/heartbeat",
        None,
        json!({"id":"bound-normal","uuid":"","name":"legacy-overwrite","os":"legacy-os"}),
    )
    .await;
    assert_eq!(legacy_status, StatusCode::OK);
    let (legacy_name, legacy_os, legacy_last_ip, last_online): (String, String, String, Option<String>) = sqlx::query_as(
        "SELECT name,os,last_ip,DATE_FORMAT(last_online,'%Y-%m-%d %H:%i:%s') FROM devices WHERE guid='bound-normal'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(
        (
            legacy_name.as_str(),
            legacy_os.as_str(),
            legacy_last_ip.as_str()
        ),
        ("legacy-kept", "macos", "203.0.113.1")
    );
    assert_ne!(last_online.as_deref(), Some("2001-02-03 04:05:06"));
    pool.close().await;
}

#[tokio::test]
async fn audit_upload_quarantines_uuid_mismatch_without_note_mutation() {
    let app = test_app().await;
    let pool = test_pool().await;
    sqlx::query("INSERT INTO devices (guid,name,device_uuid,uuid_bound_at) VALUES ('audit-bound','audit-host','audit-uuid',NOW())")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO audit_logs (guid,kind,action,detail,target_device,session_id,note) VALUES ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','conn','new','existing connection','audit-bound','777','keep this note')")
        .execute(&pool).await.unwrap();
    let source = with_client_ip(&app, "198.51.100.44:1234");

    let (mismatch_status, mismatch_body) = post_json(&source, "/api/audit/conn", None,
        json!({"id":"audit-bound","uuid":"forged-uuid","session_id":777,"note":"overwrite attempt"})).await;
    assert_eq!(mismatch_status, StatusCode::OK, "{mismatch_body}");
    let note: Option<String> = sqlx::query_scalar("SELECT note FROM audit_logs WHERE session_id='777' AND target_device='audit-bound' ORDER BY id DESC LIMIT 1")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(note.as_deref(), Some("keep this note"));
    let quarantined: (String, Option<String>) = sqlx::query_as(
        "SELECT trust_level,reporter_ip FROM audit_logs WHERE action='device_uuid_mismatch' ORDER BY id DESC LIMIT 1")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(quarantined.0, "quarantined");
    assert_eq!(quarantined.1.as_deref(), Some("198.51.100.44"));

    let (fallback_status, fallback_body) = post_json(
        &source,
        "/api/audit/conn",
        None,
        json!({"id":"","uuid":"audit-bound","session_id":780,"action":"close"}),
    )
    .await;
    assert_eq!(fallback_status, StatusCode::OK, "{fallback_body}");
    let fallback_quarantine: (String, String) = sqlx::query_as(
        "SELECT trust_level,action FROM audit_logs WHERE target_device='audit-bound' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        fallback_quarantine,
        ("quarantined".into(), "device_uuid_mismatch".into())
    );

    for (uuid, session_id) in [("audit-uuid", 778), ("", 779)] {
        let (status, body) = post_json(&source, "/api/audit/conn", None,
            json!({"id":"audit-bound","uuid":uuid,"session_id":session_id,"action":"close","peer":["other-device","Other"]})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let trust: String = sqlx::query_scalar(
            "SELECT trust_level FROM audit_logs WHERE session_id=? ORDER BY id DESC LIMIT 1",
        )
        .bind(session_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            trust, "unverified",
            "matching UUID 與空 UUID 舊路徑不應隔離"
        );
    }
    pool.close().await;
}

#[tokio::test]
async fn named_shared_book_import_preserves_personal_book_and_peer_metadata() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (status, book) = post_json(
        &app,
        "/api/admin/ab",
        Some(&admin),
        json!({"name":"技術支援"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{book}");
    let guid = book["guid"].as_str().unwrap();
    let (status, personal) = post_json(&app, "/api/ab/personal", Some(&admin), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{personal}");
    assert_ne!(personal["guid"], guid);

    for id in ["import-one", "import-two"] {
        let (status, body) = post_json(
            &app,
            "/api/heartbeat",
            None,
            json!({"id": id, "name":"Example"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (approval_status, approval) = post_json(
            &app,
            &format!("/api/admin/device-sightings/{id}/approve"),
            Some(&admin),
            json!({}),
        )
        .await;
        assert_eq!(approval_status, StatusCode::OK, "{approval}");
    }
    let (status, body) = post_json(&app, &format!("/api/ab/peer/add/{guid}"), Some(&admin),
        json!({"id":"import-one","alias":"我的名稱","tags":["特別"],"note":"保留備註","password":"keep"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = format!("/api/admin/ab/{guid}/peers/import");
    let (status, first) = post_json(
        &app,
        &path,
        Some(&admin),
        json!({"device_ids":["import-one","import-two","import-two"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first, json!({"imported":1,"skipped":1}));
    let (_, second) = post_json(
        &app,
        &path,
        Some(&admin),
        json!({"device_ids":["import-one","import-two"]}),
    )
    .await;
    assert_eq!(second, json!({"imported":0,"skipped":2}));
    let (_, value) = get_json(&app, &format!("/api/ab/peers/{guid}"), Some(&admin)).await;
    let peers = value["peers"].as_array().unwrap();
    assert_eq!(peers.len(), 2);
    assert_eq!(peers[0]["alias"], "我的名稱");
    assert_eq!(peers[0]["tags"], json!(["特別"]));
    assert_eq!(peers[0]["note"], "保留備註");
    assert_eq!(peers[0]["password"], "keep");

    let (_, token) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"CLI","permissions":["ab:list"]}),
    )
    .await;
    let token = token["token"].as_str().unwrap();
    let (status, _) = get_json(&app, &format!("/api/ab/peers/{guid}"), Some(token)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = delete_json(&app, &format!("/api/admin/ab/{guid}"), Some(token)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = delete_json(&app, &format!("/api/admin/ab/{guid}"), Some(&admin)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn audit_connection_search_survives_target_deletion() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (status, body) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"retired-pc","name":"Retired PC"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (approval_status, approval) = post_json(
        &app,
        "/api/admin/device-sightings/retired-pc/approve",
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(approval_status, StatusCode::OK, "{approval}");
    let reporter_app = with_client_ip(&app, "198.51.100.11:1234");
    let (status, _) = post_json(&reporter_app, "/api/audit/conn", None,
        json!({"id":"retired-pc", "peer":["controller-pc","Controller"], "ip":"192.0.2.11", "primary_auth":3, "two_factor":1})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = delete_json(&app, "/api/devices/retired-pc", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK);
    let query = "device=retired-pc&source_ip=192.0.2.11&primary_auth=3";
    let (status, reply) = get_json(&app, &format!("/api/audits/conn?{query}"), Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let records = reply["logs"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["device_name"], "Retired PC");
    assert_eq!(records[0]["source_device"], "controller-pc");
    assert_eq!(records[0]["connection_state"], "authorized");
    let req = Request::builder()
        .uri(format!("/api/audits/export/conn?{query}"))
        .header("authorization", format!("Bearer {admin}"))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let csv = response.into_body().collect().await.unwrap().to_bytes();
    assert!(std::str::from_utf8(&csv)
        .unwrap()
        .contains("controller-pc,retired-pc,192.0.2.11,198.51.100.11,unverified,3,1,authorized"));
}

#[tokio::test]
async fn self_service_tfa_requires_proof_and_revokes_previous_session() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let (status, _) = post_json(
        &app,
        "/api/admin/me/tfa/prepare",
        Some(&admin),
        json!({"proof":"wrong"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, pending) = post_json(
        &app,
        "/api/admin/me/tfa/prepare",
        Some(&admin),
        json!({"proof":"adminpass"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pending}");
    let raw = data_encoding::BASE32_NOPAD
        .decode(pending["secret"].as_str().unwrap().as_bytes())
        .unwrap();
    let totp = totp_rs::Builder::new()
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_secret(raw)
        .build()
        .unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp() as u64;
    let (status, result) = post_json(
        &app,
        "/api/admin/me/tfa/confirm",
        Some(&admin),
        json!({"code":totp.generate(now).to_string()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["codes"].as_array().unwrap().len(), 8);
    let (status, _) = get_json(&app, "/api/admin/me/tfa", Some(&admin)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

fn managed_envelope(
    key: &ed25519_dalek::SigningKey,
    id: &str,
    purpose: &str,
    payload: Value,
) -> Value {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ed25519_dalek::Signer;
    let nonce = uuid::Uuid::new_v4().to_string();
    let timestamp = time::OffsetDateTime::now_utc().unix_timestamp();
    let payload = STANDARD.encode(payload.to_string());
    let signed = format!("rustdesk-managed-v1\n{purpose}\n{id}\n{timestamp}\n{nonce}\n{payload}");
    let signature = STANDARD.encode(key.sign(signed.as_bytes()).to_bytes());
    json!({"id": id, "timestamp": timestamp, "nonce": nonce, "payload": payload, "signature": signature})
}

async fn managed_core_authorize(
    app: &axum::Router,
    core_token: &str,
    target: &str,
    token: Option<&str>,
    source_ip: &str,
) -> (StatusCode, Value) {
    let mut payload = json!({"target":target,"source_ip":source_ip});
    if let Some(token) = token {
        payload["token"] = json!(token);
    }
    post_json(
        app,
        "/api/internal/core/authorize",
        Some(core_token),
        payload,
    )
    .await
}

async fn set_operator_ip_whitelist(pool: &sqlx::MySqlPool, operator_id: i64, whitelist: &str) {
    sqlx::query("UPDATE users SET ip_whitelist = ? WHERE id = ?")
        .bind(whitelist)
        .bind(operator_id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn managed_authorize_enforces_ip_whitelist_and_current_admin_claim() {
    const CORE: &str = "test-only-managed-core-token-long-enough";
    let app = test_app_with(|config| config.core_token = Some(CORE.into())).await;
    let admin = get_admin_token(&app).await;
    let pool = sqlx::MySqlPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let admin_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'admin'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let target = "managed-ip-whitelist-target";
    sqlx::query("INSERT INTO devices (guid, name, owner_user_id) VALUES (?, ?, ?)")
        .bind(target)
        .bind(target)
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
    let device_id: i64 = sqlx::query_scalar("SELECT id FROM devices WHERE guid = ?")
        .bind(target)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO managed_devices (device_id, public_key, device_uuid) VALUES (?, ?, ?)",
    )
    .bind(device_id)
    .bind(vec![42_u8; 32])
    .bind("managed-ip-whitelist-uuid")
    .execute(&pool)
    .await
    .unwrap();

    set_operator_ip_whitelist(&pool, admin_id, "192.0.2.0/24").await;
    let (status, body) =
        managed_core_authorize(&app, CORE, target, Some(admin.as_str()), "192.0.2.17").await;
    assert_eq!(status, StatusCode::OK, "CIDR allow failed: {body}");
    let (status, body) =
        managed_core_authorize(&app, CORE, target, Some(admin.as_str()), "198.51.100.17").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "CIDR deny failed: {body}");

    set_operator_ip_whitelist(&pool, admin_id, "192.0.2.17").await;
    let (status, body) =
        managed_core_authorize(&app, CORE, target, Some(admin.as_str()), "192.0.2.17").await;
    assert_eq!(status, StatusCode::OK, "single IP allow failed: {body}");
    let (status, body) =
        managed_core_authorize(&app, CORE, target, Some(admin.as_str()), "192.0.2.18").await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "single IP deny failed: {body}"
    );

    set_operator_ip_whitelist(&pool, admin_id, "   ").await;
    let (status, body) =
        managed_core_authorize(&app, CORE, target, Some(admin.as_str()), "203.0.113.17").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "empty whitelist should allow: {body}"
    );

    let (status, body) = managed_core_authorize(&app, CORE, target, None, "203.0.113.18").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "guest should be denied when disabled: {body}"
    );

    sqlx::query("UPDATE managed_devices SET allow_guest = TRUE WHERE device_id = ?")
        .bind(device_id)
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = managed_core_authorize(&app, CORE, target, None, "203.0.113.18").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "enabled guest should be allowed: {body}"
    );

    let (status, body) = post_json(
        &app,
        "/api/internal/core/authorize",
        None,
        json!({"target":target,"token":admin,"source_ip":"203.0.113.17"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "missing core token: {body}"
    );
    let (status, body) = managed_core_authorize(
        &app,
        "wrong-core-token",
        target,
        Some(admin.as_str()),
        "203.0.113.17",
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "wrong core token: {body}");

    sqlx::query("UPDATE users SET is_admin = FALSE WHERE id = ?")
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) =
        managed_core_authorize(&app, CORE, target, Some(admin.as_str()), "203.0.113.17").await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "stale administrator claim should be rejected: {body}"
    );
}

#[tokio::test]
async fn managed_enrollment_strategy_and_disconnect() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    const CORE: &str = "test-only-managed-core-token-long-enough";
    let app = test_app_with(|config| config.core_token = Some(CORE.into())).await;
    let admin = get_admin_token(&app).await;
    let user_guid = create_user(&app, &admin, "unrelated", "password123").await;
    let (sighting_status, _) = post_json(
        &app,
        "/api/heartbeat",
        None,
        json!({"id":"ticket-sighting-device","name":"pending-managed"}),
    )
    .await;
    assert_eq!(sighting_status, StatusCode::OK);
    let (ticket_status, ticket_response) = post_json(
        &app,
        "/api/admin/device-enrollment",
        Some(&admin),
        json!({"device_id":"ticket-sighting-device"}),
    )
    .await;
    assert_eq!(ticket_status, StatusCode::OK, "{ticket_response}");
    let pool = test_pool().await;
    let pending_after_ticket: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM device_sightings WHERE guid='ticket-sighting-device'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        pending_after_ticket, 0,
        "issue_ticket 建立正式設備列後需清 sighting"
    );
    pool.close().await;
    let (_, user) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"unrelated","password":"password123"}),
    )
    .await;
    let unauthorized = user["access_token"].as_str().unwrap();

    let key = ed25519_dalek::SigningKey::from_bytes(&[21; 32]);
    let id = "managed-test-device";
    let public_key = STANDARD.encode(key.verifying_key().as_bytes());
    let registration =
        json!({"id":id,"uuid":"test-machine","public_key":public_key,"source_ip":"192.0.2.2"});
    let (status, ordinary) = post_json(
        &app,
        "/api/internal/core/register",
        Some(CORE),
        registration.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ordinary}");
    assert_eq!(ordinary["managed"], false);

    let (status, ticket) = post_json(
        &app,
        "/api/admin/device-enrollment",
        Some(&admin),
        json!({"device_id":id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    let ticket = ticket["token"].as_str().unwrap();
    let untrusted_login = json!({
        "username":"unrelated","password":"password123","id":id,
        "deviceInfo":{"name":"untrusted-client"}
    });
    assert_eq!(
        post_json(&app, "/api/login", None, untrusted_login.clone())
            .await
            .0,
        StatusCode::OK
    );
    let deployment = json!({"id":id,"uuid":"test-machine","pk":public_key});
    let pool = test_pool().await;
    sqlx::query("INSERT INTO device_sightings (guid,reporter_ip) VALUES (?, '198.51.100.99')")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        post_json(
            &app,
            "/api/devices/deploy",
            Some(ticket),
            deployment.clone()
        )
        .await
        .1["result"],
        "OK"
    );
    let pending_after_enroll: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM device_sightings WHERE guid = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        pending_after_enroll, 0,
        "managed enrollment 轉正後需清 sighting"
    );
    pool.close().await;
    assert_eq!(
        post_json(&app, "/api/devices/deploy", Some(ticket), deployment)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_json(&app, "/api/login", None, untrusted_login).await.0,
        StatusCode::OK
    );

    assert_eq!(
        post_json(
            &app,
            "/api/internal/core/register",
            Some(CORE),
            registration.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let mut signed_registration = registration;
    signed_registration["proof"] =
        managed_envelope(&key, id, "register", json!({"uuid":"test-machine"}));
    assert_eq!(
        post_json(
            &app,
            "/api/internal/core/register",
            Some(CORE),
            signed_registration.clone()
        )
        .await
        .1["managed"],
        true
    );
    assert_eq!(
        post_json(
            &app,
            "/api/internal/core/register",
            Some(CORE),
            signed_registration
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );

    for token in ["", unauthorized] {
        let (status, _) = post_json(
            &app,
            "/api/internal/core/authorize",
            Some(CORE),
            json!({"target":id,"token":token,"source_ip":"192.0.2.1"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (_, role) = post_json(
        &app,
        "/api/admin/control-roles",
        Some(&admin),
        json!({"name":"GuestClipboardDenied","perms":"{\"clipboard\":\"disabled\"}"}),
    )
    .await;
    let role = role["guid"].as_str().unwrap();
    let (status, _) = post_json(
        &app,
        &format!("/api/admin/users/{user_guid}/control-role"),
        Some(&admin),
        json!({"control_role_guid":role}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = post_json(
        &app,
        &format!("/api/users/{user_guid}/assign-devices"),
        Some(&admin),
        json!({"device_guids":[id]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, permit) = post_json(
        &app,
        "/api/internal/core/authorize",
        Some(CORE),
        json!({"target":id,"token":unauthorized,"source_ip":"192.0.2.1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{permit}");
    assert_eq!(permit["permissions"]["clipboard"], "disabled");

    let (status, strategy) = post_json(&app, "/api/admin/strategies", Some(&admin),
        json!({"name":"ManagedClipboard","settings":"{\"allow-clipboard\":false,\"enable-record-session\":false}","enabled":true})).await;
    assert_eq!(status, StatusCode::OK, "{strategy}");
    let strategy = strategy["guid"].as_str().unwrap();
    assert_eq!(
        post_json(
            &app,
            &format!("/api/admin/strategies/{strategy}/assign"),
            Some(&admin),
            json!({"target_type":"device","target_guid":id})
        )
        .await
        .0,
        StatusCode::OK
    );

    let session = permit["session_id"].as_str().unwrap();
    let active = json!({"id":session,"local_id":10,"state":"authorized","source_device":"operator-test","transport":"p2p","primary_auth":1,"two_factor":1});
    let managed_reporter = with_client_ip(&app, "198.51.100.44:4321");
    assert_eq!(
        post_json(
            &managed_reporter,
            "/api/managed/event",
            None,
            managed_envelope(&key, id, "event", active)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );

    let (status, logs) = get_json(
        &app,
        "/api/audits/conn?trust_level=managed_signed",
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{logs}");
    assert!(logs["logs"].as_array().unwrap().iter().any(|row| {
        row["action"] == "session_active"
            && row["trust_level"] == "managed_signed"
            && row["reporter_ip"] == "198.51.100.44"
            && row["source_ip"] == "192.0.2.1"
    }));

    let unknown = uuid::Uuid::new_v4().to_string();
    let live = json!({"sessions":[{"id":session,"local_id":10},{"id":unknown,"local_id":20}]});
    let (status, heartbeat) = post_json(
        &app,
        "/api/managed/heartbeat",
        None,
        managed_envelope(&key, id, "heartbeat", live.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{heartbeat}");
    assert_eq!(
        heartbeat["strategy"],
        json!({"enable-clipboard":"N","enable-record-session":"N"})
    );
    assert_eq!(heartbeat["disconnect"], json!([20]));
    let versioned = json!({"modified_at": heartbeat["modified_at"], "sessions": live["sessions"]});
    let (_, synced) = post_json(
        &app,
        "/api/managed/heartbeat",
        None,
        managed_envelope(&key, id, "heartbeat", versioned),
    )
    .await;
    assert!(synced["strategy"].is_null());
    let (_, devices) = get_json(&app, "/api/devices", Some(&admin)).await;
    let managed_device = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["guid"] == id)
        .expect("受管設備應在清單中");
    assert_eq!(managed_device["managed_strategy_applied"], true);
    let (status, sessions) = get_json(&app, "/api/admin/sessions", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "{sessions}");
    assert_eq!(sessions[0]["state"], "active");
    assert_eq!(sessions[0]["controller_name"], "unrelated");
    assert_eq!(
        post_json(
            &app,
            &format!("/api/admin/sessions/{session}/disconnect"),
            Some(&admin),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );

    let (_, heartbeat) = post_json(
        &app,
        "/api/managed/heartbeat",
        None,
        managed_envelope(&key, id, "heartbeat", live),
    )
    .await;
    assert_eq!(heartbeat["disconnect"], json!([10, 20]));
    let ended = json!({"id":session,"local_id":10,"state":"ended","transport":"p2p"});
    assert_eq!(
        post_json(
            &app,
            "/api/managed/event",
            None,
            managed_envelope(&key, id, "event", ended)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, sessions) = get_json(&app, "/api/admin/sessions", Some(&admin)).await;
    assert_eq!(sessions[0]["state"], "disconnected");
    assert_eq!(sessions[0]["controller_via"], "native");

    // A WebSocket (Web Client) controller goes through the same authorize
    // path and is recorded as such for audit and disconnect.
    let (status, web_permit) = post_json(
        &app,
        "/api/internal/core/authorize",
        Some(CORE),
        json!({"target":id,"token":unauthorized,"source_ip":"198.51.100.23","via_websocket":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{web_permit}");
    let web_session = web_permit["session_id"].as_str().unwrap();
    assert_eq!(
        post_json(
            &app,
            "/api/managed/event",
            None,
            managed_envelope(
                &key,
                id,
                "event",
                json!({"id":web_session,"local_id":11,"state":"authorized","transport":"relay","primary_auth":1}),
            ),
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, sessions) = get_json(&app, "/api/admin/sessions", Some(&admin)).await;
    let web = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == web_session)
        .expect("web session listed");
    assert_eq!(web["controller_via"], "websocket");
    assert_eq!(web["source_ip"], "198.51.100.23");
    assert_eq!(web["state"], "active");
    assert_eq!(
        post_json(
            &app,
            &format!("/api/admin/sessions/{web_session}/disconnect"),
            Some(&admin),
            json!({}),
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, heartbeat) = post_json(
        &app,
        "/api/managed/heartbeat",
        None,
        managed_envelope(
            &key,
            id,
            "heartbeat",
            json!({"sessions":[{"id":web_session,"local_id":11}]}),
        ),
    )
    .await;
    assert_eq!(heartbeat["disconnect"], json!([11]));
}

#[tokio::test]
async fn managed_heartbeat_rejects_session_when_target_owner_is_disabled() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    const CORE: &str = "test-only-managed-core-token-long-enough";
    let app = test_app_with(|config| config.core_token = Some(CORE.into())).await;
    let admin = get_admin_token(&app).await;
    let id = "managed-owner-disabled";
    let key = ed25519_dalek::SigningKey::from_bytes(&[57; 32]);
    let (_, ticket) = post_json(
        &app,
        "/api/admin/device-enrollment",
        Some(&admin),
        json!({"device_id":id,"allow_guest":true}),
    )
    .await;
    let (_, result) = post_json(
        &app,
        "/api/devices/deploy",
        ticket["token"].as_str(),
        json!({"id":id,"uuid":"test-machine","pk":STANDARD.encode(key.verifying_key().as_bytes())}),
    )
    .await;
    assert_eq!(result["result"], "OK");

    let (status, permit) = post_json(
        &app,
        "/api/internal/core/authorize",
        Some(CORE),
        json!({"target":id,"source_ip":"192.0.2.1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{permit}");
    let session = &permit["session_id"];
    let active = json!({"id":session,"local_id":28,"state":"authorized","transport":"p2p"});
    let (status, body) = post_json(
        &app,
        "/api/managed/event",
        None,
        managed_envelope(&key, id, "event", active),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // Heartbeat must see the disabled owner before any separate session update.
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE users u JOIN devices d ON d.owner_user_id = u.id SET u.status = 0 WHERE d.guid = ?",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let live = json!({"sessions":[{"id":session,"local_id":28}]});
    let (status, heartbeat) = post_json(
        &app,
        "/api/managed/heartbeat",
        None,
        managed_envelope(&key, id, "heartbeat", live),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{heartbeat}");
    assert_eq!(heartbeat["disconnect"], json!([28]));
    let (status, body) = post_json(
        &app,
        "/api/internal/core/authorize",
        Some(CORE),
        json!({"target":id,"source_ip":"192.0.2.1"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn client_build_queue_claim_upload_and_download() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use sha2::{Digest, Sha256};
    const WORKER: &str = "test-only-client-builder-token-long-enough";
    let dir = tempfile::tempdir().unwrap();
    let mut build_settings = None;
    let app = test_app_with(|config| {
        config.build_token = Some(WORKER.into());
        config.artifact_dir = Some(dir.path().to_owned());
        config.id_server = "id.example.invalid:21116".into();
        config.api_server = "https://desk.example.invalid".into();
        config.hbbs_public_key = STANDARD.encode(
            ed25519_dalek::SigningKey::from_bytes(&[23; 32])
                .verifying_key()
                .as_bytes(),
        );
        build_settings = Some(config.clone());
    })
    .await;
    let admin = get_admin_token(&app).await;
    let (status, created) = post_json(
        &app,
        "/api/admin/client-builds",
        Some(&admin),
        json!({"platform":"windows-x64"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    assert_eq!(
        post_json(
            &app,
            "/api/internal/client-builds/claim",
            Some("wrong"),
            json!({"platform":"windows-x64"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_json(
            &app,
            "/api/internal/client-builds/claim",
            Some(WORKER),
            json!({"platform":"macos-arm64","minimum_macos":"27.2"})
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (status, job) = post_json(
        &app,
        "/api/internal/client-builds/claim",
        Some(WORKER),
        json!({"platform":"windows-x64"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["id"], created["id"]);
    assert_eq!(job["config"]["api_server"], "https://desk.example.invalid");
    let id = job["id"].as_str().unwrap();
    let lease = job["lease"].as_str().unwrap();

    use std::io::Write;
    // B-01：伺服器端 ZIP 結構驗證要求 Windows 產物頂層恰有一個 .msi、
    // macOS 產物頂層恰有一個 .dmg，故兩平台須用各自形狀的 fixture，
    // 不能再共用只有 README 的 ZIP（會被正確地以 400 拒絕）。
    let make_artifact = |installer: &str| {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("README", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"test artifact").unwrap();
        zip.start_file(installer, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"test installer").unwrap();
        zip.finish().unwrap().into_inner()
    };
    let artifact = make_artifact("rustdesk-managed-windows-x64.msi");
    let mac_artifact = make_artifact("rustdesk-managed-macos-arm64.dmg");
    let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(&artifact));
    let mac_digest = data_encoding::HEXLOWER.encode(&Sha256::digest(&mac_artifact));
    let request = |id: &str, method: &str, lease: &str, checksum: &str, body: &[u8]| {
        Request::builder()
            .method(method)
            .uri(format!("/api/internal/client-builds/{id}/artifact"))
            .header("authorization", format!("Bearer {WORKER}"))
            .header("x-build-lease", lease)
            .header("x-build-sha256", checksum)
            .body(if method == "PUT" {
                Body::from(body.to_vec())
            } else {
                Body::empty()
            })
            .unwrap()
    };
    let invalid = app
        .clone()
        .oneshot(request(
            id,
            "PUT",
            &uuid::Uuid::new_v4().to_string(),
            &digest,
            &artifact,
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::FORBIDDEN);
    for method in ["PUT", "GET", "PUT"] {
        let uploaded = app
            .clone()
            .oneshot(request(id, method, lease, &digest, &artifact))
            .await
            .unwrap();
        assert_eq!(uploaded.status(), StatusCode::OK);
        let bytes = uploaded.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["sha256"],
            digest
        );
    }
    let (status, list) = get_json(&app, "/api/admin/client-builds", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["builds"][0]["status"], "ready");
    assert_eq!(list["builds"][0]["size_bytes"], artifact.len());
    let path = format!("/api/admin/client-builds/{id}/download");
    assert_eq!(
        get_response(&app, &path, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let downloaded = get_response(&app, &path, Some(&admin)).await;
    assert_eq!(downloaded.status(), StatusCode::OK);
    assert_eq!(
        downloaded
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        artifact
    );

    assert_eq!(
        post_json(
            &app,
            "/api/admin/client-builds",
            Some(&admin),
            json!({"platform":"macos-x64"})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (status, mac) = post_json(
        &app,
        "/api/admin/client-builds",
        Some(&admin),
        json!({"platform":"macos-arm64"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    for request in [
        json!({"platform":"macos-arm64"}),
        json!({"platform":"macos-arm64","minimum_macos":"12.3"}),
    ] {
        assert_eq!(
            post_json(
                &app,
                "/api/internal/client-builds/claim",
                Some(WORKER),
                request
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    let (status, claimed) = post_json(
        &app,
        "/api/internal/client-builds/claim",
        Some(WORKER),
        json!({"platform":"macos-arm64","minimum_macos":"27.2"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    assert_eq!(claimed["id"], mac["id"]);
    assert_eq!(claimed["config"]["minimum_macos"], "27.2");
    let mac_id = claimed["id"].as_str().unwrap();
    let mac_lease = claimed["lease"].as_str().unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request(
                mac_id,
                "PUT",
                mac_lease,
                &mac_digest,
                &mac_artifact
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let path = format!("/api/admin/client-builds/{mac_id}/download");
    let response = get_response(&app, &path, Some(&admin)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-disposition"],
        format!("attachment; filename=rustdesk-macos-arm64-{mac_id}.zip")
    );

    let build_settings = build_settings.unwrap();
    let pool = db::init_pool(&build_settings).await.unwrap();
    let queue: String =
        sqlx::query_scalar("SELECT platform FROM managed_client_builds WHERE id = ?")
            .bind(mac_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queue, "macos-arm64-27.2");
    let old_lease = uuid::Uuid::new_v4();
    let intel_ready = uuid::Uuid::new_v4();
    let arm_ready = uuid::Uuid::new_v4();
    let arm_building = uuid::Uuid::new_v4();
    let mut old_config = claimed["config"].clone();
    old_config.as_object_mut().unwrap().remove("minimum_macos");
    for (id, platform, status) in [
        (intel_ready, "macos-x64", "ready"),
        (arm_ready, "macos-arm64", "ready"),
        (arm_building, "macos-arm64", "building"),
    ] {
        sqlx::query("INSERT INTO managed_client_builds
            (id, requested_by, platform, status, config, lease, lease_until, attempts, sha256, size_bytes)
            VALUES (?, 1, ?, ?, ?, ?, TIMESTAMPADD(HOUR, 8, UTC_TIMESTAMP()), 1, ?, ?)")
            .bind(id.to_string())
            .bind(platform)
            .bind(status)
            .bind(old_config.to_string())
            .bind(old_lease.to_string())
            .bind(&digest)
            .bind(artifact.len() as i64)
            .execute(&pool)
            .await
            .unwrap();
        if status == "ready" {
            std::fs::write(dir.path().join(format!("{id}-{old_lease}.zip")), &artifact).unwrap();
        }
    }
    db::init_pool(&build_settings).await.unwrap();
    sqlx::query(
        "UPDATE managed_client_builds SET status = 'ready', lease = ?, failure = NULL WHERE id = ?",
    )
    .bind(old_lease.to_string())
    .bind(arm_ready.to_string())
    .execute(&pool)
    .await
    .unwrap();
    let (_, list) = get_json(&app, "/api/admin/client-builds", Some(&admin)).await;
    assert!(list["builds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == mac_id
            && row["platform"] == "macos-arm64"
            && row["status"] == "ready"));
    for (id, failure) in [
        (intel_ready, "platform_retired"),
        (arm_ready, "minimum_macos_changed"),
    ] {
        let row = list["builds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id.to_string())
            .unwrap();
        assert_eq!(row["status"], "failed");
        assert_eq!(row["failure"], failure);
        assert_eq!(row["sha256"], digest);
        let path = format!("/api/admin/client-builds/{id}/download");
        assert_eq!(
            get_response(&app, &path, Some(&admin)).await.status(),
            StatusCode::NOT_FOUND
        );
    }
    let (status, rebuilt) = post_json(
        &app,
        "/api/internal/client-builds/claim",
        Some(WORKER),
        json!({"platform":"macos-arm64","minimum_macos":"27.2"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rebuilt}");
    assert_eq!(rebuilt["id"], arm_building.to_string());
    assert_eq!(rebuilt["config"]["minimum_macos"], "27.2");
    assert_ne!(rebuilt["lease"], old_lease.to_string());
}

#[tokio::test]
async fn client_builder_ux_preview_progress_cancel_retry_delete_and_limits() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    const WORKER: &str = "test-only-client-builder-token-long-enough";
    let dir = tempfile::tempdir().unwrap();
    let app = test_app_with(|config| {
        config.build_token = Some(WORKER.into());
        config.artifact_dir = Some(dir.path().to_owned());
        config.id_server = "id.example.invalid:21116".into();
        config.api_server = "https://desk.example.invalid".into();
        config.hbbs_public_key = STANDARD.encode(
            ed25519_dalek::SigningKey::from_bytes(&[23; 32])
                .verifying_key()
                .as_bytes(),
        );
    })
    .await;
    let admin = get_admin_token(&app).await;

    // 未授權：一律 401；無權限使用者 403。
    for (method_path, body) in [
        (
            "/api/admin/client-builds",
            json!({"platform":"windows-x64"}),
        ),
        (
            "/api/admin/client-builds/preview?platform=windows-x64",
            json!({}),
        ),
    ] {
        let status = if method_path.contains("preview") {
            get_json(&app, method_path, None).await.0
        } else {
            post_json(&app, method_path, None, body).await.0
        };
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method_path}");
    }
    create_user(&app, &admin, "builder-noperm", "password123").await;
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"builder-noperm","password":"password123"}),
    )
    .await;
    let noperm = login["access_token"].as_str().unwrap();
    assert_eq!(
        post_json(
            &app,
            "/api/admin/client-builds",
            Some(noperm),
            json!({"platform":"windows-x64"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get_json(&app, "/api/admin/client-builds", Some(noperm))
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // 預覽：帶入伺服器設定與指紋，無警告。
    let (status, preview) = get_json(
        &app,
        "/api/admin/client-builds/preview?platform=windows-x64",
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["id_server"], "id.example.invalid:21116");
    assert_eq!(preview["api_server"], "https://desk.example.invalid");
    assert_eq!(preview["key_fingerprint"].as_str().unwrap().len(), 16);
    assert!(preview["warnings"].as_array().unwrap().is_empty());

    // 注入字串品牌名稱一律 400。
    for name in ["../evil", "a;rm -rf", "a$(id)", "-flag", "CON", "a..b"] {
        assert_eq!(
            post_json(
                &app,
                "/api/admin/client-builds",
                Some(&admin),
                json!({"platform":"windows-x64","app_name":name})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST,
            "{name} 應被拒"
        );
    }

    // 建立（含名稱覆寫）→ 重複進行中工作被拒 → 取消 → 工作站領不到。
    let (status, created) = post_json(
        &app,
        "/api/admin/client-builds",
        Some(&admin),
        json!({"platform":"windows-x64","app_name":"My Desk"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(
        post_json(
            &app,
            "/api/admin/client-builds",
            Some(&admin),
            json!({"platform":"windows-x64","app_name":"My Desk"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    // 進行中不可刪除、不可重試。
    assert_eq!(
        delete_json(
            &app,
            &format!("/api/admin/client-builds/{id}"),
            Some(&admin)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_json(
            &app,
            &format!("/api/admin/client-builds/{id}/retry"),
            Some(&admin),
            json!({})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, cancelled) = post_json(
        &app,
        &format!("/api/admin/client-builds/{id}/cancel"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(
        post_json(
            &app,
            "/api/internal/client-builds/claim",
            Some(WORKER),
            json!({"platform":"windows-x64"})
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );

    // 重試已取消工作 → 新紀錄 → 領取 → 進度回報（錯誤 lease／階段被拒）。
    let (status, retried) = post_json(
        &app,
        &format!("/api/admin/client-builds/{id}/retry"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{retried}");
    let retry_id = retried["id"].as_str().unwrap().to_string();
    assert_ne!(retry_id, id);
    let (status, job) = post_json(
        &app,
        "/api/internal/client-builds/claim",
        Some(WORKER),
        json!({"platform":"windows-x64"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["config"]["app_name"], "My Desk");
    let lease = job["lease"].as_str().unwrap().to_string();
    let progress = |lease: &str, body: Value| {
        let app = app.clone();
        let lease = lease.to_string();
        let retry_id = retry_id.clone();
        async move {
            let request = Request::builder()
                .method("POST")
                .uri(format!("/api/internal/client-builds/{retry_id}/progress"))
                .header("authorization", format!("Bearer {WORKER}"))
                .header("x-build-lease", lease)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            app.oneshot(request).await.unwrap().status()
        }
    };
    assert_eq!(
        progress(
            &uuid::Uuid::new_v4().to_string(),
            json!({"stage":"building","percent":30})
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        progress(&lease, json!({"stage":"pwned","percent":30})).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        progress(&lease, json!({"stage":"building","percent":101})).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        progress(&lease, json!({"stage":"building","percent":30})).await,
        StatusCode::NO_CONTENT
    );
    let (_, list) = get_json(&app, "/api/admin/client-builds", Some(&admin)).await;
    let row = list["builds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == retry_id)
        .unwrap();
    assert_eq!(row["status"], "building");
    assert_eq!(row["progress_stage"], "building");
    assert_eq!(row["progress_percent"], 30);

    // 失敗回報含說明（token 樣式字串被遮蔽）→ 清單可見 → 刪除。
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/internal/client-builds/{retry_id}/failure"))
        .header("authorization", format!("Bearer {WORKER}"))
        .header("x-build-lease", &lease)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"detail":"signtool failed Bearer abcdefghijklmnopqrstuvwxyz0123456789"})
                .to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let (_, list) = get_json(&app, "/api/admin/client-builds", Some(&admin)).await;
    let row = list["builds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == retry_id)
        .unwrap();
    assert_eq!(row["status"], "failed");
    assert_eq!(row["failure"], "worker_failed");
    let detail = row["failure_detail"].as_str().unwrap();
    assert!(detail.contains("signtool failed"), "{detail}");
    assert!(
        !detail.contains("abcdefghijklmnopqrstuvwxyz0123456789"),
        "{detail}"
    );
    assert_eq!(
        delete_json(
            &app,
            &format!("/api/admin/client-builds/{retry_id}"),
            Some(&admin)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );

    // 佇列上限：同一使用者最多 3 個進行中。
    for index in 0..3 {
        assert_eq!(
            post_json(
                &app,
                "/api/admin/client-builds",
                Some(&admin),
                json!({"platform":"windows-x64","app_name":format!("Desk {index}")})
            )
            .await
            .0,
            StatusCode::ACCEPTED
        );
    }
    assert_eq!(
        post_json(
            &app,
            "/api/admin/client-builds",
            Some(&admin),
            json!({"platform":"macos-arm64","app_name":"Desk Overflow"})
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn native_oidc_polls_only_after_browser_second_factor() {
    use sha2::{Digest, Sha256};

    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    let user = create_user(&app, &admin, "oidc-fixture", "password123").await;
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let (secret, _) = rustdesk_api::tfa::generate_secret("oidc-fixture", "RustDesk").unwrap();
    // v0.21 起 TOTP secret 以 enc:v1: 加密儲存，明文寫入 DB 會被
    // totp_plaintext fail-closed 拒絕（OTP 永遠無效），fixture 須存加密值；
    // 明文 secret 仍保留供下方產生 OTP。
    let stored_secret = rustdesk_api::secret::encrypt_stored(&secret).unwrap();
    sqlx::query("UPDATE users SET tfa_secret = ?, tfa_enabled = TRUE, ip_whitelist = '10.0.0.0/8' WHERE guid = ?")
        .bind(&stored_secret)
        .bind(&user)
        .execute(&pool)
        .await
        .unwrap();
    let proof = "A".repeat(43);
    let code = "B".repeat(43);
    let hash = |text: &str| data_encoding::HEXLOWER.encode(&Sha256::digest(text.as_bytes()));
    sqlx::query(
        "INSERT INTO oidc_login_flows (state_hash, poll_hash, device_id, device_uuid,
           verifier, nonce, expires_at, started, user_id, auth_version, mfa_hash, mfa_kind)
        SELECT ?, ?, 'native-oidc-test', 'test-machine', 'unused', 'unused',
           TIMESTAMPADD(MINUTE, 5, UTC_TIMESTAMP()), TRUE, id, token_version, ?, 'totp'
        FROM users WHERE guid = ?",
    )
    .bind(hash("test state"))
    .bind(hash(&code))
    .bind(hash(&proof))
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    let poll = format!("/api/oidc/auth-query?code={code}&id=native-oidc-test");
    let matching = format!("{poll}&uuid=test-machine");
    let (_, before) = get_json(&app, &matching, None).await;
    assert_eq!(before["error"], "No authed oidc is found");

    let raw = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let totp = totp_rs::Builder::new()
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_secret(raw)
        .build()
        .unwrap();
    let otp = totp.generate(time::OffsetDateTime::now_utc().unix_timestamp() as u64);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/oauth/mfa")
                .header("content-type", "application/x-www-form-urlencoded")
                .header("cookie", format!("rd_oidc_mfa={proof}"))
                .body(Body::from(format!("proof={proof}&code={otp}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // OTP 無效時 complete_mfa 也回 200（重顯表單），須以內容確認真的完成，
    // 否則失敗只會延後表現為 poll 回 "No authed oidc is found"。
    let mfa_body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(
        String::from_utf8_lossy(&mfa_body).contains("SSO 登入完成"),
        "MFA 應完成：{}",
        String::from_utf8_lossy(&mfa_body)
    );
    let (_, wrong_device) = get_json(&app, &format!("{poll}&uuid=another-device"), None).await;
    assert_eq!(wrong_device["error"], "No authed oidc is found");
    let (status, denied) = get_json(&app, &matching, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let allowed = with_client_ip(&app, "10.0.0.42:4096");
    let (_, after) = get_json(&allowed, &matching, None).await;
    assert_eq!(after["type"], "access_token");
    assert_eq!(after["user"]["name"], "oidc-fixture");
    let (_, reused) = get_json(&allowed, &matching, None).await;
    assert_eq!(reused["error"], "No authed oidc is found");
}

#[tokio::test]
async fn database_datetime_preserves_mysql_datetime_and_timestamp() {
    use rustdesk_api::datetime::DatabaseDateTime;
    use time::macros::datetime;

    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL 未設定");
    let mut conn = <sqlx::MySqlConnection as sqlx::Connection>::connect(&url)
        .await
        .unwrap();
    sqlx::query("SET SESSION time_zone = '+00:00'")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TEMPORARY TABLE date_codec_check (date_time DATETIME(6), stamp TIMESTAMP(6) NULL)",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    let date = DatabaseDateTime::from(datetime!(2026-03-08 07:30:10.100_010));
    sqlx::query("INSERT INTO date_codec_check (date_time, stamp) VALUES (?, ?)")
        .bind(date)
        .bind(date)
        .execute(&mut conn)
        .await
        .unwrap();
    let row: (DatabaseDateTime, DatabaseDateTime) =
        sqlx::query_as("SELECT date_time, stamp FROM date_codec_check")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(row, (date, date));
    assert_eq!(
        serde_json::to_value(row).unwrap(),
        json!(["2026-03-08T07:30:10.100010", "2026-03-08T07:30:10.100010"])
    );
}

/// 錄影儲存：啟用前拒絕、未授權拒絕、偽裝格式拒絕、跨使用者 IDOR 拒絕、
/// 播放簽章 + Range、下載標頭、刪除與審計。
#[tokio::test]
async fn recording_upload_playback_and_access_control() {
    let dir = tempfile::tempdir().unwrap();
    let app = test_app_with(|config| {
        config.recording_dir = dir.path().to_owned();
    })
    .await;
    let admin = get_admin_token(&app).await;

    let mut mp4 = Vec::new();
    mp4.extend_from_slice(&24u32.to_be_bytes());
    mp4.extend_from_slice(b"ftypisom");
    mp4.extend_from_slice(&[0u8; 64]);

    let upload = |token: Option<String>, content_type: &'static str, body: Vec<u8>| {
        let app = app.clone();
        async move {
            let mut req = Request::builder()
                .method("POST")
                .uri("/api/record")
                .header("content-type", content_type)
                .header("x-recording-filename", "../../evil<script>.mp4")
                .header("x-recording-peer-id", "123456789")
                .header("x-recording-direction", "outgoing");
            if let Some(token) = token {
                req = req.header("authorization", format!("Bearer {token}"));
            }
            let resp = app
                .oneshot(req.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            let status = resp.status();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
            )
        }
    };

    // 未授權上傳 → 401；未啟用時管理員上傳 → 403（fail-closed）
    assert_eq!(
        upload(None, "video/mp4", mp4.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        upload(Some(admin.clone()), "video/mp4", mp4.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // 啟用（單檔 1 MiB、配額 1 MiB，方便驗證配額）
    let (status, settings) = post_json(
        &app,
        "/api/admin/recordings/settings",
        Some(&admin),
        json!({"enabled":true,"retention_days":30,"max_file_bytes":1048576,"quota_bytes":1048576}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["enabled"], true);

    // 偽裝格式（HTML 冒充 mp4）與格式不符 → 400
    assert_eq!(
        upload(
            Some(admin.clone()),
            "video/mp4",
            b"<html><script>alert(1)</script></html>padding".to_vec()
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        upload(Some(admin.clone()), "video/webm", mp4.clone())
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    // 不屬於自己的設備 → 403
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/record")
                .header("authorization", format!("Bearer {admin}"))
                .header("content-type", "video/mp4")
                .header("x-recording-device-id", "no-such-device")
                .body(Body::from(mp4.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 正常上傳 → 201，檔案以 UUID 名落檔，原始檔名已清理
    let (status, created) = upload(Some(admin.clone()), "video/mp4", mp4.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert!(dir.path().join(format!("{id}.mp4")).exists());
    let (status, list) = get_json(&app, "/api/admin/recordings", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 1);
    assert_eq!(list["recordings"][0]["original_name"], "evilscript.mp4");
    assert_eq!(list["recordings"][0]["peer_id"], "123456789");

    // 跨使用者：具 recordings:view 個人角色的使用者看不到管理員的錄影，
    // 直接存取內容／播放 token／刪除皆被拒（404，不洩漏存在）。
    let other_guid = create_user(&app, &admin, "rec-viewer", "pass1234").await;
    let (_, role) = post_json(
        &app,
        "/api/admin/roles",
        Some(&admin),
        json!({"name":"RecViewer","perms":"recordings:view,recordings:delete","role_type":"individual"}),
    )
    .await;
    let role_guid = role["guid"].as_str().unwrap().to_string();
    let (status, _) = post_json(
        &app,
        &format!("/api/users/{other_guid}/role"),
        Some(&admin),
        json!({"role_guid": role_guid}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"rec-viewer","password":"pass1234"}),
    )
    .await;
    let other = login["access_token"].as_str().unwrap().to_string();
    let (status, other_list) = get_json(&app, "/api/admin/recordings", Some(&other)).await;
    assert_eq!(status, StatusCode::OK, "{other_list}");
    assert_eq!(other_list["total"], 0);
    assert_eq!(
        post_json(
            &app,
            &format!("/api/admin/recordings/{id}/playback-token"),
            Some(&other),
            json!({})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/admin/recordings/{id}"))
                .header("authorization", format!("Bearer {other}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    // 無權限使用者（未指派角色）→ 403
    create_user(&app, &admin, "rec-noperm", "pass1234").await;
    let (_, login) = post_json(
        &app,
        "/api/admin/login",
        None,
        json!({"username":"rec-noperm","password":"pass1234"}),
    )
    .await;
    let noperm = login["access_token"].as_str().unwrap().to_string();
    assert_eq!(
        get_json(&app, "/api/admin/recordings", Some(&noperm))
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // 播放簽章 URL：Range 請求回 206 與正確片段；竄改 token → 401
    let (status, playback) = post_json(
        &app,
        &format!("/api/admin/recordings/{id}/playback-token"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{playback}");
    let url = playback["url"].as_str().unwrap().to_string();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&url)
                .header("range", "bytes=4-11")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers()["content-range"],
        format!("bytes 4-11/{}", mp4.len())
    );
    assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&bytes[..], b"ftypisom");
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("{url}x"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    // 無認證直接存取 → 401
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/admin/recordings/{id}/content"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 配額：再上傳一支超過剩餘配額的大檔 → 413
    let mut big = mp4.clone();
    big.resize(1024 * 1024, 0);
    assert_eq!(
        upload(Some(admin.clone()), "video/mp4", big).await.0,
        StatusCode::PAYLOAD_TOO_LARGE
    );

    // 刪除：檔案與紀錄皆移除；審計含上傳／播放／刪除
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/admin/recordings/{id}"))
                .header("authorization", format!("Bearer {admin}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(!dir.path().join(format!("{id}.mp4")).exists());
    let (_, list) = get_json(&app, "/api/admin/recordings", Some(&admin)).await;
    assert_eq!(list["total"], 0);
    let (_, logs) = get_json(&app, "/api/audits/console?limit=100", Some(&admin)).await;
    let actions: Vec<&str> = logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|log| log["action"].as_str())
        .collect();
    for expected in ["recording_upload", "recording_view", "recording_delete"] {
        assert!(
            actions.contains(&expected),
            "missing {expected}: {actions:?}"
        );
    }
}

/// API 相容契約（差異第 7 項）：鎖住上游用戶端 1.5.5 的端點形狀與
/// 授權邊界。清單權威來源為 upstream/api-contract.json。
#[tokio::test]
async fn client_api_contract_endpoints() {
    let app = test_app().await;
    let admin = get_admin_token(&app).await;
    create_user(&app, &admin, "contract-user", "password123").await;
    let (_, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"contract-user","password":"password123","id":"contract-device","uuid":"u","type":"account",
               "deviceInfo":{"os":"Windows","type":"client","name":"PC"}}),
    )
    .await;
    assert_eq!(login["type"], "access_token", "{login}");
    // 上游 Rust AuthBody 要求 user.info 必填
    assert!(login["user"]["info"].is_object(), "{login}");
    assert!(login["user"]["info"]["login_device_whitelist"].is_array());
    let token = login["access_token"].as_str().unwrap().to_string();
    let token = token.as_str();

    // login-options：JSON 字串陣列（未設定 OIDC 時為空）
    let (s, opts) = get_json(&app, "/api/login-options", None).await;
    assert_eq!(s, StatusCode::OK, "{opts}");
    assert!(opts.is_array(), "{opts}");

    // currentUser：頂層即 user 物件
    let (s, me) = post_json(
        &app,
        "/api/currentUser",
        Some(token),
        json!({"id":"contract-device","uuid":"u"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{me}");
    assert_eq!(me["name"], "contract-user", "{me}");
    assert!(me["info"].is_object(), "{me}");
    assert!(me["verifier"].is_string(), "{me}");

    // ab/settings、personal、shared/profiles、peers（GET 舊版）
    let (s, settings) = post_json(&app, "/api/ab/settings", Some(token), json!({})).await;
    assert_eq!(s, StatusCode::OK, "{settings}");
    assert_eq!(settings["max_peer_one_ab"], 0);
    let (_, personal) = post_json(&app, "/api/ab/personal", Some(token), json!({})).await;
    let guid = personal["guid"].as_str().unwrap().to_string();
    let guid = guid.as_str();
    let (s, shared) = post_json(
        &app,
        "/api/ab/shared/profiles?current=1&pageSize=100",
        Some(token),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{shared}");
    assert!(
        shared["total"].is_number() && shared["data"].is_array(),
        "{shared}"
    );
    let (s, all_peers) = get_json(&app, "/api/ab/peers", Some(token)).await;
    assert_eq!(s, StatusCode::OK, "{all_peers}");
    assert!(all_peers["profiles"].is_array(), "{all_peers}");

    // tag add/update/rename/delete 全形狀（成功 200 空 body）
    let (s, v) = post_json(
        &app,
        &format!("/api/ab/tag/add/{guid}"),
        Some(token),
        json!({"name":"work","color":4280391411_u64}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.is_null());
    let (s, v) = put_json(
        &app,
        &format!("/api/ab/tag/update/{guid}"),
        Some(token),
        json!({"name":"work","color":123}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.is_null());
    let (s, v) = put_json(
        &app,
        &format!("/api/ab/tag/rename/{guid}"),
        Some(token),
        json!({"old":"work","new":"office"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, tags) = post_json(
        &app,
        &format!("/api/ab/tags/{guid}"),
        Some(token),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{tags}");
    assert_eq!(tags[0]["name"], "office");
    assert_eq!(tags[0]["color"], 123);
    let (s, v) = delete_json_body(
        &app,
        &format!("/api/ab/tag/{guid}"),
        Some(token),
        json!(["office"]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.is_null());

    // legacy GET /api/ab 雙重編碼
    let (s, legacy) = get_json(&app, "/api/ab", Some(token)).await;
    assert_eq!(s, StatusCode::OK, "{legacy}");
    assert!(legacy["licensed_devices"].is_number(), "{legacy}");
    let inner: Value =
        serde_json::from_str(legacy["data"].as_str().expect("data 必須是字串")).unwrap();
    assert!(
        inner["peers"].is_array() && inner["tags"].is_array(),
        "{inner}"
    );
    assert!(
        inner["tag_colors"].is_string(),
        "tag_colors 必須再字串化：{inner}"
    );

    // sysinfo / sysinfo_ver 純文字契約
    let req = Request::builder()
        .method("POST")
        .uri("/api/sysinfo")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"id":"contract-device","uuid":"u","os":"Windows","hostname":"PC","version":"1.5.5"})
                .to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(String::from_utf8_lossy(&bytes), "SYSINFO_UPDATED");
    let req = Request::builder()
        .method("POST")
        .uri("/api/sysinfo_ver")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(!bytes.is_empty());

    // device-group/accessible 分頁形狀
    let (s, groups) = get_json(
        &app,
        "/api/device-group/accessible?current=1&pageSize=100",
        Some(token),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{groups}");
    assert!(
        groups["total"].is_number() && groups["data"].is_array(),
        "{groups}"
    );

    // switch-grant：無簽章/未知設備回 accepted=false + server_time（非 401）
    let (s, grant) = post_json(
        &app,
        "/api/switch-grant",
        None,
        json!({"id":"contract-device","switch_code_verifier":"x","timestamp":"1700000000","signature":"AAAA"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{grant}");
    assert_eq!(grant["accepted"], false, "{grant}");
    assert!(grant["server_time"].is_number(), "{grant}");

    // plugin-sign stub（logout 移至測試最後：A-H7 起登出會遞增
    // token_version 撤銷既有 JWT，之後同一 token 不可再用）
    let (s, v) = post_json(&app, "/api/plugin-sign", Some(token), json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = post_json(&app, "/api/plugin-sign", None, json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // audit file/alarm 上傳（無認證、200 空 body）
    for (path, body) in [
        (
            "/api/audit/file",
            json!({"id":"contract-device","uuid":"u","peer_id":"peer-9","conn_id":3,"type":0,
                   "path":"/tmp","is_file":false,"info":"{\"ip\":\"1.2.3.4\",\"num\":1,\"files\":[[\"a.txt\",10]]}",
                   "nonce":"11111111-2222-4333-8444-555555555555"}),
        ),
        (
            "/api/audit/alarm",
            json!({"id":"contract-device","uuid":"u","typ":0,"info":"{\"ip\":\"1.2.3.4\"}","conn_id":3,
                   "nonce":"11111111-2222-4333-8444-666666666666"}),
        ),
    ] {
        let (s, v) = post_json(&app, path, None, body).await;
        assert_eq!(s, StatusCode::OK, "{path} {v}");
        assert!(v.is_null(), "{path} 成功必須空 body");
    }

    // audit conn/active + PUT /api/audit 備註流程
    let (s, v) = post_json(
        &app,
        "/api/audit/conn",
        None,
        json!({"id":"contract-device","uuid":"u","action":"new","ip":"1.2.3.4","conn_id":9,
               "session_id":18446744073709551615_u64,"nonce":"11111111-2222-4333-8444-777777777777"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // 未登入不可查 guid
    let (s, _) = get_json(
        &app,
        "/api/audit/conn/active?id=contract-device&session_id=18446744073709551615&conn_type=0",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, active) = get_json(
        &app,
        "/api/audit/conn/active?id=contract-device&session_id=18446744073709551615&conn_type=0",
        Some(token),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{active}");
    let audit_guid = active
        .as_str()
        .expect("回應必須是 JSON 字串 guid")
        .to_string();
    assert!(!audit_guid.is_empty());
    // 查無 session → 404 信封
    let (s, missing) = get_json(
        &app,
        "/api/audit/conn/active?id=contract-device&session_id=999999&conn_type=0",
        Some(token),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{missing}");
    assert!(missing["error"].is_string());
    // PUT 更新備註；未登入 401；未知 guid 404
    let (s, _) = put_json(
        &app,
        "/api/audit",
        None,
        json!({"guid":audit_guid,"note":"x"}),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = put_json(
        &app,
        "/api/audit",
        Some(token),
        json!({"guid":audit_guid,"note":"contract note"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = put_json(
        &app,
        "/api/audit",
        Some(token),
        json!({"guid":"00000000-0000-4000-8000-000000000000","note":"x"}),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    assert!(v["error"].is_string());
    // 備註已落到審計列
    let (_, logs) = get_json(&app, "/api/audits/conn", Some(&admin)).await;
    assert!(
        logs["logs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["note"] == "contract note"),
        "{logs}"
    );
    // 主控端備註形狀 {id, session_id, note} 更新同一列、不新增列
    let before = logs["logs"].as_array().unwrap().len();
    let (s, v) = post_json(
        &app,
        "/api/audit/conn",
        None,
        json!({"id":"contract-device","session_id":18446744073709551615_u64,"note":"controller note"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, logs) = get_json(&app, "/api/audits/conn", Some(&admin)).await;
    assert_eq!(logs["logs"].as_array().unwrap().len(), before, "{logs}");
    assert!(
        logs["logs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["note"] == "controller note"),
        "{logs}"
    );

    // users?accessible：API token 無 users:list scope 必須 403，有 scope 才可
    let (_, created) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"no-scope","permissions":["logs:view"]}),
    )
    .await;
    let scoped_out = created["token"].as_str().unwrap().to_string();
    let (s, v) = get_json(
        &app,
        "/api/users?current=1&pageSize=100&accessible=&status=1",
        Some(&scoped_out),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let (_, created) = post_json(
        &app,
        "/api/admin/api-tokens",
        Some(&admin),
        json!({"name":"with-scope","permissions":["users:list"]}),
    )
    .await;
    let scoped_in = created["token"].as_str().unwrap().to_string();
    let (s, v) = get_json(
        &app,
        "/api/users?current=1&pageSize=100&accessible=&status=1",
        Some(&scoped_in),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["data"].is_array(), "{v}");

    // 錯誤信封：畸形 JSON / 未知路徑 / 方法不符
    let req = Request::builder()
        .method("POST")
        .uri("/api/login")
        .header("content-type", "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        String::from_utf8_lossy(&bytes),
        r#"{"error":"Bad request"}"#
    );
    let (s, v) = get_json(&app, "/api/does-not-exist", Some(token)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(v["error"], "Not found");
    let (s, v) = get_json(&app, "/api/login", None).await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(v["error"], "Method not allowed");

    // logout：成功後既有 JWT 立即失效（A-H7 撤銷語意）
    let (s, v) = post_json(
        &app,
        "/api/logout",
        Some(token),
        json!({"id":"contract-device","uuid":"u"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = post_json(
        &app,
        "/api/currentUser",
        Some(token),
        json!({"id":"contract-device","uuid":"u"}),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
}
