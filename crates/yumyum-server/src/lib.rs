//! YumYum.gg origin API.
//!
//! Analytics are served from an `ArcSwap` of pre-serialized snapshots. Player,
//! match, and live routes sit behind a weighted RAM cache, SQLite, and a
//! singleflight gate so a cold key costs one Riot fetch.

use std::net::SocketAddr;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use arc_swap::ArcSwap;
use serde_json::Value;
use tokio::sync::watch;
use yumyum_core::{ChampionCatalog, ChampionInfo};

mod cache;
mod config;
mod metrics;
mod middleware;
mod riot_upstream;
mod routes;
mod snapshots;
mod store;

pub use config::ServerConfig;
pub use routes::build_router;

use cache::GoldilocksCache;
use metrics::Metrics;
use middleware::IpLimiter;
use riot_upstream::RiotUpstream;
use snapshots::SnapshotStore;
use store::{ServerStore, SqliteStore};

pub struct Inner {
    pub config: ServerConfig,
    pub cache: Arc<GoldilocksCache>,
    pub snapshots: Arc<SnapshotStore>,
    pub store: Arc<dyn ServerStore>,
    pub riot: Arc<RiotUpstream>,
    pub metrics: Arc<Metrics>,
    pub champions: Arc<ArcSwap<ChampionCatalog>>,
    pub limiter: Arc<IpLimiter>,
    shutdown: watch::Sender<bool>,
}

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

impl Deref for AppState {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.inner
    }
}

impl AppState {
    pub async fn boot(config: ServerConfig, champions: ChampionCatalog) -> Result<Self> {
        let store = SqliteStore::open(&config.database_path)?;
        let metrics = Arc::new(Metrics::new());
        let champions = Arc::new(ArcSwap::from_pointee(champions));
        let cache = Arc::new(GoldilocksCache::new(&config));
        let snapshots = SnapshotStore::new(&config.snapshot_dir);
        if let Err(err) = snapshots.reload().await {
            tracing::warn!(error = %err, "snapshot load failed; serving empty analytics");
        }
        let riot = RiotUpstream::new(
            config.riot_api_key.clone(),
            config.platform_base_override.clone(),
            config.regional_base_override.clone(),
            Arc::clone(&champions),
            Arc::clone(&metrics),
        )?;
        let limiter = Arc::new(IpLimiter::new());
        let (shutdown, mut poll_shutdown) = watch::channel(false);
        let sweep_shutdown = shutdown.subscribe();
        let poll_snapshots = Arc::clone(&snapshots);
        let poll_secs = config.snapshot_poll_secs.max(1);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(poll_secs));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        if let Err(err) = poll_snapshots.reload().await {
                            tracing::warn!(error = %err, "snapshot poll failed");
                        }
                    }
                    result = poll_shutdown.changed() => {
                        if result.is_err() || *poll_shutdown.borrow() {
                            break;
                        }
                    }
                }
            }
        });
        let sweep_limiter = Arc::clone(&limiter);
        let sweep_cache = Arc::clone(&cache);
        tokio::spawn(async move {
            let mut shutdown = sweep_shutdown;
            let mut ticker = tokio::time::interval(Duration::from_secs(60));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        sweep_limiter.evict_idle(Duration::from_secs(600));
                        sweep_cache.evict_refresh_stamps(Duration::from_secs(3600));
                    }
                    result = shutdown.changed() => {
                        if result.is_err() || *shutdown.borrow() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                cache,
                snapshots,
                store,
                riot: Arc::new(riot),
                metrics,
                champions,
                limiter,
                shutdown,
            }),
        })
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown.send(true);
    }
}

pub async fn serve(state: AppState) -> Result<()> {
    let addr: SocketAddr = state
        .config
        .bind_addr
        .parse()
        .with_context(|| format!("parse BIND_ADDR {}", state.config.bind_addr))?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    tracing::info!(%addr, "yumyum-server listening");
    let app = build_router(state.clone());
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("http server")?;
    state.request_shutdown();
    Ok(())
}

pub async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "ctrl-c listener failed");
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => tracing::warn!(error = %err, "sigterm listener failed"),
        }
    };
    #[cfg(windows)]
    let terminate = async {
        match tokio::signal::windows::ctrl_close() {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => tracing::warn!(error = %err, "console close listener failed"),
        }
    };
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received");
}

pub async fn load_champion_catalog() -> ChampionCatalog {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("yumyum-server")
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            tracing::warn!(error = %err, "data dragon client unavailable");
            return ChampionCatalog::default();
        }
    };
    match fetch_champion_catalog(&client).await {
        Ok(catalog) => catalog,
        Err(err) => {
            tracing::warn!(error = %err, "data dragon champion catalog unavailable; continuing with an empty catalog");
            ChampionCatalog::default()
        }
    }
}

async fn fetch_champion_catalog(client: &reqwest::Client) -> Result<ChampionCatalog> {
    let versions: Vec<String> = client
        .get("https://ddragon.leagueoflegends.com/api/versions.json")
        .send()
        .await
        .context("data dragon versions")?
        .error_for_status()
        .context("data dragon versions status")?
        .json()
        .await
        .context("data dragon versions json")?;
    let version = versions
        .first()
        .cloned()
        .context("data dragon versions was empty")?;
    let body = client
        .get(format!(
            "https://ddragon.leagueoflegends.com/cdn/{version}/data/en_US/champion.json"
        ))
        .send()
        .await
        .context("data dragon champion.json")?
        .error_for_status()
        .context("data dragon champion.json status")?
        .text()
        .await
        .context("data dragon champion.json body")?;
    catalog_from_champion_json(&body)
}

pub fn catalog_from_champion_json(body: &str) -> Result<ChampionCatalog> {
    let root: Value = serde_json::from_str(body).context("champion.json")?;
    let data = root
        .get("data")
        .and_then(Value::as_object)
        .context("champion.json data")?;
    let mut entries = Vec::new();
    for value in data.values() {
        let id = value
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("0")
            .parse::<u32>()
            .unwrap_or(0);
        if id == 0 {
            continue;
        }
        let key = value
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&key)
            .to_string();
        let tags = value
            .get("tags")
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(|tag| tag.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let info = value.get("info");
        let attack = json_u8(info.and_then(|info| info.get("attack")));
        let defense = json_u8(info.and_then(|info| info.get("defense")));
        let magic = json_u8(info.and_then(|info| info.get("magic")));
        let difficulty = json_u8(info.and_then(|info| info.get("difficulty")));
        entries.push(
            ChampionInfo::new(id, key, name)
                .with_tags(tags)
                .with_info(attack, defense, magic, difficulty),
        );
    }
    Ok(ChampionCatalog::from_entries(entries))
}

fn json_u8(value: Option<&Value>) -> u8 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u8::MAX)) as u8
}

#[cfg(test)]
mod tests;
