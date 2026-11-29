//! Server entry point: load config, connect to PostgreSQL, serve the API.

use defi::config::{load_env, AppConfig};
use defi::server::{router, AppState};
use defi::store::Db;
use tokio::net::TcpListener;
use tracing_subscriber::fmt;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    fmt().with_max_level(tracing::Level::INFO).init();
    load_env();

    let config = AppConfig::from_env()?;
    let db = Db::connect(&config.database_url).await?;
    db.migrate().await?;

    let port = config.port;
    let listener = TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, mode = config.mode.as_str(), "listening");

    axum::serve(
        listener,
        router(AppState::new(db, config.api_token, config.mode)),
    )
    .await?;
    Ok(())
}
