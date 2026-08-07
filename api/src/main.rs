use rustdesk_api::config::Config;
use rustdesk_api::db;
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
    .await?;
    Ok(())
}
