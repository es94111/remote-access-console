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
    let state = AppState::new(pool, cfg.clone());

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
    axum::serve(listener, app).await?;
    Ok(())
}
