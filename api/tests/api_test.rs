//! 整合測試：起 axum app，連測試資料庫，用 tower::ServiceExt 打端點。
//! 需要環境變數 TEST_DATABASE_URL 指向一個空的 MySQL 測試庫。

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use rustdesk_api::config::Config;
use rustdesk_api::db;
use rustdesk_api::routes::{build_router, AppState};

/// 建立測試 app。每次呼叫前清空所有資料表，確保冪等（需串行執行，見測試檔案底部）。
async fn test_app() -> axum::Router {
    let url =
        std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL 未設定，請指向測試 MySQL 庫");
    let cfg = Config {
        listen_addr: "0.0.0.0:21114".into(),
        database_url: url.clone(),
        jwt_secret: "test-secret".into(),
        admin_user: "admin".into(),
        admin_pass: "adminpass".into(),
        cors_origin: "*".into(),
    };
    let pool = db::init_pool(&cfg).await.expect("初始化測試資料庫失敗");
    reset_tables(&pool).await;
    db::seed_admin(&pool, &cfg).await.expect("種子管理員失敗");
    let state = AppState::new(pool, cfg);
    build_router(state)
}

/// 清空資料表，避免測試間互相污染。
async fn reset_tables(pool: &sqlx::MySqlPool) {
    for t in ["audit_logs", "peers", "address_books", "devices", "users"] {
        let _ = sqlx::query(&format!("DELETE FROM {t}")).execute(pool).await;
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

#[tokio::test]
async fn client_login_and_ab_roundtrip() {
    let app = test_app().await;
    let token = get_admin_token(&app).await;
    create_user(&app, &token, "alice", "pw123").await;

    // 用戶端用 alice 登入
    let (status, login) = post_json(
        &app,
        "/api/login",
        None,
        json!({
            "username":"alice","password":"pw123","id":"abc123","uuid":"dXZ1aWQ=",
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
    let guid = create_user(&app, &token, "carol", "pw").await;

    // carol 可登入
    let (s1, _) = post_json(
        &app,
        "/api/login",
        None,
        json!({"username":"carol","password":"pw","id":"c","uuid":"u","type":"account"}),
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
        json!({"username":"carol","password":"pw","id":"c","uuid":"u","type":"account"}),
    )
    .await;
    assert_eq!(s3, StatusCode::FORBIDDEN, "{v3}");
}
