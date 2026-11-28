use rustdesk_api::config::Config;
use rustdesk_api::db;
use rustdesk_api::geoip;
use rustdesk_api::routes::{build_router, AppState};
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cfg = Config::from_env()?;
    let pool = db::init_pool(&cfg).await?;
    let state = AppState::new(pool.clone(), cfg.clone());
    tokio::spawn(rustdesk_api::routes::admin_relay::probe_loop(state.clone()));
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

    let cors = if cfg.cors_origin == "*" {
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any)
    } else {
        let origin = tower_http::cors::AllowOrigin::list(vec![cfg
            .cors_origin
            .parse::<axum::http::HeaderValue>()
            .unwrap_or(axum::http::HeaderValue::from_static("*"))]);
        CorsLayer::new()
            .allow_origin(origin)
            .allow_methods(Any)
            .allow_headers(Any)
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
