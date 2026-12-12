use anyhow::Result;
use yumyum_server::{AppState, ServerConfig, load_champion_catalog, serve};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let config = ServerConfig::from_env()?;
    let champions = load_champion_catalog().await;
    let state = AppState::boot(config, champions).await?;
    serve(state).await
}
