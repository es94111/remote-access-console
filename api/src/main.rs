use axum::http::{header, Method};
use rustdesk_api::config::Config;
use rustdesk_api::db;
use rustdesk_api::geoip;
use rustdesk_api::routes::{build_router, AppState};
use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, Any, CorsLayer};
use tower_http::trace::TraceLayer;

const HEALTHCHECK_URL: &str = "http://127.0.0.1:21114/api/health";

fn main() -> anyhow::Result<ExitCode> {
    let mut args = std::env::args_os();
    let invoked_as_wget = args
        .next()
        .is_some_and(|program| Path::new(&program).file_name() == Some(OsStr::new("wget")));
    let probe = if invoked_as_wget {
        // 舊版 Compose 拉取新版映像後仍可執行原本的本機健康檢查。
        anyhow::ensure!(
            args.next().is_some_and(|arg| arg == "-qO-")
                && args.next().is_some_and(|arg| arg == HEALTHCHECK_URL)
                && args.next().is_none(),
            "相容的 wget 指令僅支援 API 的本機健康檢查"
        );
        true
    } else {
        args.next().is_some_and(|arg| arg == "healthcheck")
    };
    if probe {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(run_healthcheck());
        return match result {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(error) if invoked_as_wget => Ok(wget_failure_code(&error)),
            Err(error) => Err(error),
        };
    }
    run_server()?;
    Ok(ExitCode::SUCCESS)
}

#[tokio::main]
async fn run_server() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cfg = Config::from_env()?;
    let pool = db::init_pool(&cfg).await?;
    let state = AppState::new(pool.clone(), cfg.clone());
    // review2-A N4：啟動時一次性把 DB 內既有明文 TOTP／設定密鑰重加密。
    // 須在 AppState::new（設定加密金鑰）之後、開始服務之前執行。
    // 遷移失敗的列保持原值（其明文讀取已改為 fail-closed 回空），
    // 管理員須依 release note 重新設定、使用者須重新綁定 TOTP。
    {
        let (migrated, failed) = rustdesk_api::secret::migrate_legacy_secrets(&pool).await;
        if migrated > 0 {
            tracing::info!("已將 {migrated} 筆舊版明文密鑰重加密儲存");
        }
        if failed > 0 {
            tracing::warn!(
                "{failed} 筆舊版明文密鑰重加密失敗：該密鑰將視為無效，請管理員重新設定、使用者重新綁定 TOTP"
            );
        }
    }
    tokio::spawn(rustdesk_api::routes::admin_relay::probe_loop(state.clone()));
    tokio::spawn(rustdesk_api::routes::recordings::maintenance_loop(
        state.clone(),
    ));
    tokio::spawn(rustdesk_api::routes::client_builds::maintenance_loop(
        state.clone(),
    ));
    if cfg
        .core_token
        .as_ref()
        .is_some_and(|token| !token.is_empty())
    {
        tokio::spawn(rustdesk_api::routes::managed::maintenance_loop(
            state.pool.clone(),
        ));
    }

    // 啟動時嘗試載入現有 GeoIP 庫；不存在則背景下載。
    {
        let db_path = std::path::PathBuf::from(&cfg.geoip_db_path);
        let resolver = state.geoip.clone();
        let license_key = cfg.maxmind_license_key.clone();
        let prefer_dbip = cfg.geoip_source.eq_ignore_ascii_case("dbip");
        tokio::spawn(async move {
            // 先試載入現有檔
            let age = geoip::db_age_days(&db_path);
            if db_path.exists() && age.is_some() {
                if let Err(e) = resolver.load(&db_path).await {
                    tracing::warn!("載入現有 GeoIP 庫失敗：{e}");
                } else {
                    let src = if prefer_dbip || license_key.trim().is_empty() {
                        geoip::GeoIpSource::Dbip
                    } else {
                        geoip::GeoIpSource::Maxmind
                    };
                    resolver.set_source(src).await;
                    tracing::info!(
                        "GeoIP 庫已載入（來源 {}，{} 天前）",
                        src.as_str(),
                        age.unwrap_or(0)
                    );
                }
            }
            // 不存在或過舊則立即下載一次；之後每 24 小時檢查。
            let key_for_download: Option<String> = if prefer_dbip || license_key.is_empty() {
                None
            } else {
                Some(license_key.clone())
            };
            refresh_loop(&resolver, &db_path, key_for_download.as_deref()).await;
        });
    }

    // 背景審計日誌輪替：定期刪除超過保留天數的日誌
    {
        let pool = pool.clone();
        tokio::spawn(async move {
            loop {
                // 讀取保留天數（預設 90）
                let days = rustdesk_api::routes::admin_settings::get_setting(
                    &pool,
                    "audit_retention_days",
                )
                .await
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(90);
                let _ =
                    sqlx::query("DELETE FROM audit_logs WHERE created_at < NOW() - INTERVAL ? DAY")
                        .bind(days)
                        .execute(&pool)
                        .await;
                let _ = sqlx::query("DELETE FROM managed_sessions WHERE last_seen < UTC_TIMESTAMP() - INTERVAL ? DAY")
                    .bind(days).execute(&pool).await;
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
    }

    // CORS：方法與標頭只放行最小白名單。CORS_ORIGIN 解析失敗時啟動失敗
    // （fail-closed），絕不靜默退回 "*"（舊寫法會把錯誤設定變成最寬鬆設定）。
    let cors = if cfg.cors_origin == "*" {
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(AllowMethods::list([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ]))
            .allow_headers(AllowHeaders::list([
                header::CONTENT_TYPE,
                header::AUTHORIZATION,
            ]))
    } else {
        let origin = cfg
            .cors_origin
            .parse::<axum::http::HeaderValue>()
            .map_err(|_| {
                anyhow::anyhow!(
                    "CORS_ORIGIN 解析失敗（值：{:?}）：請設為單一合法 origin 或 \"*\"",
                    cfg.cors_origin
                )
            })?;
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(vec![origin]))
            .allow_methods(AllowMethods::list([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ]))
            .allow_headers(AllowHeaders::list([
                header::CONTENT_TYPE,
                header::AUTHORIZATION,
            ]))
    };

    // 組裝路由：管理端點 + 用戶端端點
    let app = build_router(state)
        .layer(cors)
        .layer(TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind(&cfg.listen_addr).await?;
    tracing::info!("RustDesk API server listening on {}", cfg.listen_addr);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn run_healthcheck() -> anyhow::Result<()> {
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()?
        .get(HEALTHCHECK_URL)
        .send()
        .await?
        .error_for_status()?;
    anyhow::ensure!(
        response.status().is_success(),
        "API 健康檢查收到 HTTP {}",
        response.status()
    );
    std::io::stdout().write_all(&response.bytes().await?)?;
    Ok(())
}

// 舊 wget -qO- 探活在網路、檔案輸出和 HTTP 失敗時保持安靜及原退出碼。
fn wget_failure_code(error: &anyhow::Error) -> ExitCode {
    let code = match error.downcast_ref::<reqwest::Error>() {
        Some(request) if request.status().is_some() => 8,
        Some(_) => 4,
        None if error.is::<std::io::Error>() => 3,
        None => 8,
    };
    ExitCode::from(code)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(%error, "無法註冊 SIGTERM 處理器");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate => {}
    }
}

/// GeoIP 庫下載/更新迴圈：檔案不存在或超過 7 天則更新，之後每 24 小時檢查一次。
async fn refresh_loop(
    resolver: &rustdesk_api::geoip::GeoIpResolver,
    db_path: &std::path::Path,
    license_key: Option<&str>,
) {
    const MAX_AGE_DAYS: i64 = 7;
    const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
    loop {
        let age = rustdesk_api::geoip::db_age_days(db_path);
        let need = match age {
            None => true,
            Some(d) => d >= MAX_AGE_DAYS,
        };
        if need {
            if let Err(e) = rustdesk_api::geoip::refresh_geoip(resolver, db_path, license_key).await
            {
                tracing::warn!("GeoIP 庫更新失敗（將於下次檢查重試）：{e}");
            }
        }
        tokio::time::sleep(CHECK_INTERVAL).await;
    }
}
