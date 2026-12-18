//! API 相容契約測試（差異第 7 項：API 相容性防護）。
//!
//! 以 upstream/api-contract.json 為權威清單，鎖住：
//! 1. manifest 鎖定版本與 upstream/sources.json 一致；
//! 2. 每個相容端點路由存在（非 404/405），需認證者未登入回
//!    401 `{"error":"Invalid token"}` 信封；
//! 3. 畸形輸入、未知路徑、方法不符都回統一錯誤信封且不洩漏內部細節。
//!
//! 不需資料庫：pool 為 lazy 連線（指向不可達位址、短 acquire timeout），
//! 公開端點的 DB 錯誤只驗證信封形狀；成功路徑契約由整合測試
//! （api/tests/api_test.rs，CI MySQL）覆蓋。

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::{build_router, AppState};
use crate::config::Config;

const MANIFEST: &str = include_str!("../../../upstream/api-contract.json");
const SOURCES: &str = include_str!("../../../upstream/sources.json");

fn manifest() -> Value {
    serde_json::from_str(MANIFEST).expect("api-contract.json 必須是合法 JSON")
}

fn manifest_endpoint<'a>(manifest: &'a Value, path: &str) -> &'a Value {
    manifest["endpoints"]
        .as_array()
        .expect("endpoints 陣列")
        .iter()
        .find(|endpoint| endpoint["method"] == "POST" && endpoint["path"] == path)
        .unwrap_or_else(|| panic!("manifest 缺少 POST {path}"))
}

fn assert_audit_notes(manifest: &Value, path: &str, status: &str, required: &[&str]) {
    let endpoint = manifest_endpoint(manifest, path);
    assert_eq!(endpoint["status"], status, "POST {path} status");
    let notes = endpoint["notes"]
        .as_str()
        .unwrap_or_else(|| panic!("POST {path} notes 必須是字串"));
    for fragment in required {
        assert!(
            notes.contains(fragment),
            "POST {path} notes 缺少 {fragment:?}：{notes}"
        );
    }
}

fn test_router() -> axum::Router {
    build_router(test_state(None))
}

fn test_state(core_token: Option<String>) -> AppState {
    let cfg = Config {
        listen_addr: "0.0.0.0:21114".into(),
        database_url: "mysql://contract:contract@127.0.0.1:1/contract".into(),
        jwt_secret: "contract-test-secret".into(),
        admin_user: "admin".into(),
        admin_pass: "adminpass".into(),
        cors_origin: "*".into(),
        trusted_proxy_cidrs: Vec::new(),
        relay_host: String::new(),
        id_server: String::new(),
        api_server: String::new(),
        hbbs_public_key: String::new(),
        geoip_db_path: "/tmp/test-geolite.mmdb".into(),
        maxmind_license_key: String::new(),
        geoip_source: "auto".into(),
        saml_redirect_uri: "/api/saml/acs".into(),
        core_token,
        build_token: None,
        artifact_dir: None,
        build_retention_days: 30,
        build_quota_bytes: 10 * 1024 * 1024 * 1024,
        recording_dir: "/tmp/test-recordings".into(),
        secret_encryption_key: None,
    };
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(300))
        .connect_lazy(&cfg.database_url)
        .expect("lazy pool");
    AppState::new(pool, cfg)
}

#[tokio::test]
async fn deployment_mode_reports_only_the_api_configuration() {
    let (status, _) = call(&test_router(), "GET", "/api/admin/mode", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    for (core_token, expected) in [
        (None, "lite"),
        (Some("short".to_owned()), "unknown"),
        (Some("x".repeat(32)), "managed"),
    ] {
        let state = axum::extract::State(test_state(core_token));
        let user = super::ConsoleUser(crate::auth::Claims {
            sub: 1,
            is_admin: false,
            ver: 0,
            exp: 0,
            sso_reauth_until: None,
        });
        let body = super::admin_settings::deployment_mode(state, user).await.0;
        assert_eq!(body, json!({ "mode": expected }));
    }
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<(&str, &str)>, // (content-type, body)
) -> (StatusCode, String) {
    let mut req = Request::builder().method(method).uri(path);
    let payload = match body {
        Some((ct, text)) => {
            req = req.header("content-type", ct);
            Body::from(text.to_owned())
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(req.body(payload).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[test]
fn manifest_pinned_versions_match_sources() {
    let m = manifest();
    let s: Value = serde_json::from_str(SOURCES).unwrap();
    for kind in ["client", "server"] {
        assert_eq!(
            m["pinned"][kind]["version"], s[kind]["version"],
            "{kind} 版本與 sources.json 不一致"
        );
        assert_eq!(
            m["pinned"][kind]["revision"], s[kind]["revision"],
            "{kind} revision 與 sources.json 不一致"
        );
    }
}

#[test]
fn manifest_endpoints_are_unique_and_valid() {
    let m = manifest();
    let endpoints = m["endpoints"].as_array().expect("endpoints 陣列");
    assert!(endpoints.len() >= 40, "相容端點清單不應縮水");
    let mut seen = std::collections::BTreeSet::new();
    for e in endpoints {
        let method = e["method"].as_str().expect("method");
        let path = e["path"].as_str().expect("path");
        let status = e["status"].as_str().expect("status");
        assert!(
            ["GET", "POST", "PUT", "DELETE", "PATCH"].contains(&method),
            "未知 method {method}"
        );
        assert!(path.starts_with("/api/"), "path 必須以 /api/ 開頭：{path}");
        assert!(
            ["verified", "partial", "deviation", "extension"].contains(&status),
            "未知 status {status}"
        );
        assert!(
            seen.insert((method.to_owned(), path.to_owned())),
            "重複端點 {method} {path}"
        );
        if status != "extension" {
            assert!(
                e["upstream"].as_array().is_some_and(|a| !a.is_empty()),
                "{method} {path} 缺上游呼叫點記錄"
            );
        }
        if status == "partial" || status == "deviation" {
            assert!(
                e["notes"].as_str().is_some_and(|n| !n.is_empty()),
                "{method} {path} 為 {status} 必須在 notes 說明差異"
            );
        }
    }
}

#[test]
fn be_api_20_upstream_protocol_audit_notes_and_status_are_locked() {
    let api_manifest = manifest();
    let audit = "BE-API-20（2026-12-18；pin client 1.5.5 c8fcee54fa301850cbe22190e0c2dc38ba4f67bf；公開 master 1.5.5 e52d5a3c74c51fd0bd2862835576f529fb366940；scanner 兩版均 35 paths／manifest 35，無新增／消失）";

    assert_audit_notes(
        &api_manifest,
        "/api/plugin-sign",
        "extension",
        &[
            audit,
            "無 /api/plugin-sign 呼叫點",
            "沒有上游檔案行號或 request/response shape",
            "POST JSON 回 {}",
            "維持 extension/upstream=[]",
        ],
    );
    assert_eq!(
        manifest_endpoint(&api_manifest, "/api/plugin-sign")["upstream"],
        json!([])
    );

    assert_audit_notes(
        &api_manifest,
        "/api/sysinfo",
        "partial",
        &[
            audit,
            "src/hbbs_http/sync.rs:141-191,204-240",
            "POST body 為 get_sysinfo() 欄位加 version/id/uuid 與可選 preset-*",
            "SYSINFO_UPDATED",
            "ID_NOT_FOUND",
            "本端只取 id/uuid、os、platform、name，忽略 preset-*",
            "--assign／部署預設",
        ],
    );
    assert_audit_notes(
        &api_manifest,
        "/api/heartbeat",
        "partial",
        &[
            audit,
            "src/hbbs_http/sync.rs:60-66,247-294",
            "{id,uuid,ver,conns?,modified_at}",
            "disconnect:[i32]",
            "strategy:{config_options:{String:String},extra:{String:String}}",
            "modified_at:i64",
            "本端一般模式僅回 {}",
            "不下發 strategy/disconnect",
        ],
    );
    assert_audit_notes(
        &api_manifest,
        "/api/switch-grant",
        "partial",
        &[
            audit,
            "src/hbbs_http/sync.rs:417,431-445,452-477,483-504",
            "src/hbbs_http/sync.rs:417-420,434-448,455-481,486-507",
            "{id,switch_code_verifier,timestamp,signature}",
            "switch-grant\\0{id}\\0{verifier}\\0{timestamp}",
            "{accepted:boolean,server_time:i64}",
            "accepted=false 且有 server_time 時用戶端重試一次",
            "ui_interface::get_api_server 改為 common::get_api_server",
            "path/payload/reply 不變",
            "一般模式設備回 accepted=false",
        ],
    );
}

#[tokio::test]
async fn every_manifest_endpoint_route_exists_and_enforces_auth() {
    let app = test_router();
    let m = manifest();
    for e in m["endpoints"].as_array().unwrap() {
        let method = e["method"].as_str().unwrap();
        let path = e["path"]
            .as_str()
            .unwrap()
            .replace("{guid}", "00000000-0000-4000-8000-000000000000");
        let auth = e["auth"].as_str().unwrap();
        let body = match method {
            "POST" | "PUT" | "DELETE" | "PATCH" => Some(("application/json", "{}")),
            _ => None,
        };
        let (status, text) = call(&app, method, &path, body).await;
        assert_ne!(
            status,
            StatusCode::NOT_FOUND,
            "{method} {path} 路由不存在（manifest 與實作脫節）"
        );
        assert_ne!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path} 方法不符（manifest 與實作脫節）"
        );
        if auth == "bearer" || auth == "bearer-or-api-token" {
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{method} {path} 未登入必須 401，實際 {status}：{text}"
            );
            let v: Value = serde_json::from_str(&text)
                .unwrap_or_else(|_| panic!("{method} {path} 401 必須是 JSON 信封：{text}"));
            assert_eq!(v["error"], "Invalid token", "{method} {path}");
        }
        if status.is_client_error() || status.is_server_error() {
            // 所有 /api/ 錯誤都必須是 {"error": string} 信封
            let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| {
                panic!("{method} {path} 錯誤回應必須是 JSON 信封，實際 {status}：{text}")
            });
            assert!(
                v["error"].is_string(),
                "{method} {path} 錯誤信封缺 error 字串：{text}"
            );
            assert!(
                !text.contains("Failed to parse")
                    && !text.contains("Failed to deserialize")
                    && !text.contains("sqlx")
                    && !text.contains("mysql://"),
                "{method} {path} 錯誤回應洩漏內部細節：{text}"
            );
        }
    }
}

#[tokio::test]
async fn malformed_inputs_get_error_envelope_without_leaks() {
    let app = test_router();
    // 畸形 JSON
    let (status, text) = call(
        &app,
        "POST",
        "/api/login",
        Some(("application/json", "{not json")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(text, r#"{"error":"Bad request"}"#);
    // 錯誤 Content-Type
    let (status, text) = call(&app, "POST", "/api/login", Some(("text/plain", "{}"))).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v["error"].is_string());
    // 缺必填欄位（oidc/auth 的 op/id/uuid 必填）
    let (status, text) = call(
        &app,
        "POST",
        "/api/oidc/auth",
        Some(("application/json", "{}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(text, r#"{"error":"Invalid request body"}"#);
    // 未知路徑
    let (status, text) = call(&app, "GET", "/api/does-not-exist", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(text, r#"{"error":"Not found"}"#);
    // 方法不符
    let (status, text) = call(&app, "GET", "/api/login", None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(text, r#"{"error":"Method not allowed"}"#);
    // query 型別錯誤
    let (status, text) = call(&app, "GET", "/api/oidc/auth-query?code=x", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v["error"].is_string());
    // 超大 body（axum 預設 2 MiB 上限）→ 413 信封，不 panic
    let big = "x".repeat(2 * 1024 * 1024 + 1);
    let body = format!(r#"{{"data":"{big}"}}"#);
    let (status, text) = call(&app, "POST", "/api/ab", Some(("application/json", &body))).await;
    // 未登入先被 AuthUser 擋下（401）或 body 上限（413），兩者皆須為信封
    assert!(
        status == StatusCode::UNAUTHORIZED || status == StatusCode::PAYLOAD_TOO_LARGE,
        "超大 body 實際 {status}"
    );
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v["error"].is_string());
}

#[test]
fn user_payload_shape_matches_upstream() {
    let payload = json!({
        "name": "alice",
        "display_name": "Alice",
        "avatar": "",
        "email": "alice@example.com",
        "note": "",
        "status": 1,
        "is_admin": false,
        "info": super::client::user_info(),
    });
    // 上游 Rust AuthBody user.info 必填欄位與型別
    let info = &payload["info"];
    assert!(info["email_verification"].is_boolean());
    assert!(info["email_alarm_notification"].is_boolean());
    assert!(info["login_device_whitelist"].is_array());
    assert!(info["other"].is_object());
}
