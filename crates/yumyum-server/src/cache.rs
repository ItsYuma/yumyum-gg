//! Goldilocks cache: weighted RAM, singleflight, stale-while-revalidate.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use dashmap::DashMap;
use moka::future::Cache;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::config::ServerConfig;

pub const CACHE_CONTROL_MATCH: &str = "public, max-age=31536000, immutable";
pub const CACHE_CONTROL_ANALYTICS: &str =
    "public, max-age=900, s-maxage=3600, stale-while-revalidate=86400";
pub const CACHE_CONTROL_PROFILE: &str =
    "public, max-age=60, s-maxage=180, stale-while-revalidate=900, stale-if-error=86400";
pub const CACHE_CONTROL_LIVE: &str = "public, max-age=30, s-maxage=45";
pub const CACHE_CONTROL_SEARCH: &str = "public, max-age=120, s-maxage=300";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    Stale,
    Expired,
}

#[derive(Debug, Clone)]
pub struct FlightError {
    pub status: u16,
    pub message: String,
}

impl FlightError {
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: 503,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: 404,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for FlightError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl std::error::Error for FlightError {}

#[derive(Clone)]
enum FlightMsg {
    Pending,
    Ready(Result<Arc<CacheEntry>, FlightError>),
}

#[derive(Debug)]
pub struct CacheEntry {
    pub body: Bytes,
    pub etag: String,
    pub cache_control: &'static str,
    pub status: u16,
    pub stored_at: Instant,
    pub fresh: Duration,
    pub swr: Duration,
    pub negative: bool,
    pub game_id: Option<String>,
}

impl CacheEntry {
    pub fn new(
        body: impl Into<Bytes>,
        cache_control: &'static str,
        fresh: Duration,
        swr: Duration,
        status: u16,
    ) -> Arc<Self> {
        let body = body.into();
        Arc::new(Self {
            etag: etag_for(&body),
            body,
            cache_control,
            status,
            stored_at: Instant::now(),
            fresh,
            swr,
            negative: status != 200,
            game_id: None,
        })
    }

    pub fn with_game_id(entry: &Arc<Self>, game_id: impl Into<String>) -> Arc<Self> {
        let mut cloned = entry.as_ref().clone();
        cloned.game_id = Some(game_id.into());
        Arc::new(cloned)
    }

    pub fn freshness(&self) -> Freshness {
        let age = self.stored_at.elapsed();
        if age <= self.fresh {
            Freshness::Fresh
        } else if age <= self.fresh.saturating_add(self.swr) {
            Freshness::Stale
        } else {
            Freshness::Expired
        }
    }

    fn weight(&self) -> u32 {
        let raw = self
            .body
            .len()
            .saturating_add(self.etag.len())
            .saturating_add(64);
        u32::try_from(raw).unwrap_or(u32::MAX).max(1)
    }
}

impl Clone for CacheEntry {
    fn clone(&self) -> Self {
        Self {
            body: self.body.clone(),
            etag: self.etag.clone(),
            cache_control: self.cache_control,
            status: self.status,
            stored_at: self.stored_at,
            fresh: self.fresh,
            swr: self.swr,
            negative: self.negative,
            game_id: self.game_id.clone(),
        }
    }
}

pub struct GoldilocksCache {
    profiles: Cache<String, Arc<CacheEntry>>,
    matches: Cache<String, Arc<CacheEntry>>,
    live: Cache<String, Arc<CacheEntry>>,
    identity: Cache<String, Arc<CacheEntry>>,
    games: Cache<String, Arc<CacheEntry>>,
    puuid_game: Cache<String, String>,
    flights: DashMap<String, watch::Receiver<FlightMsg>>,
    refreshing: DashMap<String, ()>,
    manual_refresh: DashMap<String, Instant>,
}

impl GoldilocksCache {
    pub fn new(config: &ServerConfig) -> Self {
        let total = config.ram_cache_bytes();
        let profiles = weighted(
            (total / 5).max(1),
            Some(config.profile_fresh + config.profile_swr),
            None,
        );
        let matches = weighted((total * 2 / 5).max(1), None, Some(config.match_idle));
        let live_ttl = config.live_positive_ttl.max(config.live_negative_ttl);
        let live = weighted((total / 5).max(1), Some(live_ttl), None);
        let identity = weighted(
            (total / 5).max(1),
            Some(config.identity_fresh + config.identity_swr),
            None,
        );
        let games = weighted((total / 10).max(1), Some(live_ttl), None);
        let puuid_game = Cache::builder()
            .max_capacity(200_000)
            .time_to_live(live_ttl)
            .build();
        Self {
            profiles,
            matches,
            live,
            identity,
            games,
            puuid_game,
            flights: DashMap::new(),
            refreshing: DashMap::new(),
            manual_refresh: DashMap::new(),
        }
    }

    pub async fn profile(&self, key: &str) -> Option<Arc<CacheEntry>> {
        usable(self.profiles.get(key).await)
    }

    pub async fn insert_profile(&self, key: String, entry: Arc<CacheEntry>) {
        self.profiles.insert(key, entry).await;
    }

    pub async fn identity(&self, key: &str) -> Option<Arc<CacheEntry>> {
        usable(self.identity.get(key).await)
    }

    pub async fn insert_identity(&self, key: String, entry: Arc<CacheEntry>) {
        self.identity.insert(key, entry).await;
    }

    pub async fn match_entry(&self, key: &str) -> Option<Arc<CacheEntry>> {
        usable(self.matches.get(key).await)
    }

    pub async fn insert_match(&self, key: String, entry: Arc<CacheEntry>) {
        self.matches.insert(key, entry).await;
    }

    pub async fn invalidate_matches(&self) {
        self.matches.invalidate_all();
        self.matches.run_pending_tasks().await;
    }

    pub async fn live_for_puuid(&self, puuid: &str) -> Option<Arc<CacheEntry>> {
        if let Some(entry) = usable(self.live.get(puuid).await) {
            return Some(entry);
        }
        if let Some(game_id) = self.puuid_game.get(puuid).await {
            return usable(self.games.get(&game_id).await);
        }
        None
    }

    pub async fn insert_live_game(&self, game_id: &str, puuids: &[String], entry: Arc<CacheEntry>) {
        self.games
            .insert(game_id.to_string(), Arc::clone(&entry))
            .await;
        for puuid in puuids {
            self.puuid_game
                .insert(puuid.clone(), game_id.to_string())
                .await;
            self.live.insert(puuid.clone(), Arc::clone(&entry)).await;
        }
    }

    pub async fn insert_live_negative(&self, puuid: &str, entry: Arc<CacheEntry>) {
        self.puuid_game.invalidate(puuid).await;
        self.live.insert(puuid.to_string(), entry).await;
    }

    pub fn manual_refresh_blocked(&self, key: &str, cooldown: Duration) -> bool {
        self.manual_refresh
            .get(key)
            .is_some_and(|stamp| stamp.elapsed() < cooldown)
    }

    pub fn mark_manual_refresh(&self, key: &str) {
        self.manual_refresh.insert(key.to_string(), Instant::now());
    }

    pub fn try_begin_refresh(&self, key: &str) -> bool {
        use dashmap::mapref::entry::Entry;
        match self.refreshing.entry(key.to_string()) {
            Entry::Vacant(slot) => {
                slot.insert(());
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    pub fn end_refresh(&self, key: &str) {
        self.refreshing.remove(key);
    }

    pub fn evict_refresh_stamps(&self, max_age: Duration) {
        self.manual_refresh
            .retain(|_, stamp| stamp.elapsed() < max_age);
    }

    pub async fn singleflight<F, Fut>(
        &self,
        key: &str,
        leader: F,
    ) -> Result<(Arc<CacheEntry>, &'static str), FlightError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Arc<CacheEntry>, FlightError>>,
    {
        enum Join {
            Leader(watch::Sender<FlightMsg>),
            Follower(watch::Receiver<FlightMsg>),
        }
        let join = {
            use dashmap::mapref::entry::Entry;
            match self.flights.entry(key.to_string()) {
                Entry::Occupied(entry) => Join::Follower(entry.get().clone()),
                Entry::Vacant(entry) => {
                    let (tx, rx) = watch::channel(FlightMsg::Pending);
                    entry.insert(rx);
                    Join::Leader(tx)
                }
            }
        };
        match join {
            Join::Follower(mut rx) => loop {
                if let FlightMsg::Ready(result) = rx.borrow().clone() {
                    return match result {
                        Ok(entry) => Ok((entry, "COALESCED")),
                        Err(err) => Err(err),
                    };
                }
                if rx.changed().await.is_err() {
                    return Err(FlightError::unavailable("singleflight leader dropped"));
                }
            },
            Join::Leader(tx) => {
                let mut guard = FlightGuard {
                    flights: &self.flights,
                    key: key.to_string(),
                    tx: Some(tx),
                };
                let result = leader().await;
                if let Some(tx) = guard.tx.take() {
                    let _ = tx.send(FlightMsg::Ready(result.clone()));
                }
                drop(guard);
                match result {
                    Ok(entry) => Ok((entry, "MISS")),
                    Err(err) => Err(err),
                }
            }
        }
    }
}

struct FlightGuard<'a> {
    flights: &'a DashMap<String, watch::Receiver<FlightMsg>>,
    key: String,
    tx: Option<watch::Sender<FlightMsg>>,
}

impl Drop for FlightGuard<'_> {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(FlightMsg::Ready(Err(FlightError::unavailable(
                "singleflight cancelled",
            ))));
        }
        self.flights.remove(&self.key);
    }
}

fn usable(entry: Option<Arc<CacheEntry>>) -> Option<Arc<CacheEntry>> {
    entry.filter(|entry| entry.freshness() != Freshness::Expired)
}

fn weighted(
    capacity: u64,
    ttl: Option<Duration>,
    tti: Option<Duration>,
) -> Cache<String, Arc<CacheEntry>> {
    let mut builder = Cache::builder()
        .max_capacity(capacity)
        .weigher(|_key: &String, value: &Arc<CacheEntry>| value.weight());
    if let Some(ttl) = ttl {
        builder = builder.time_to_live(ttl);
    }
    if let Some(tti) = tti {
        builder = builder.time_to_idle(tti);
    }
    builder.build()
}

pub fn etag_for(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("\"{}\"", hex::encode(digest))
}

pub fn etag_matches(presented: &str, current: &str) -> bool {
    if presented.trim() == "*" {
        return true;
    }
    presented.split(',').any(|part| {
        let part = part.trim().trim_start_matches("W/");
        let current = current.trim().trim_start_matches("W/");
        part.trim_matches('"') == current.trim_matches('"')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etag_is_quoted_sha256_and_matches_weak_validators() {
        let tag = etag_for(b"alpha");
        assert!(tag.starts_with('"') && tag.ends_with('"'));
        assert!(etag_matches(&tag, &tag));
        assert!(etag_matches(&format!("W/{tag}"), &tag));
        assert!(!etag_matches("\"nope\"", &tag));
    }

    #[tokio::test]
    async fn singleflight_runs_the_leader_once() {
        let cache = Arc::new(GoldilocksCache::new(&ServerConfig::default()));
        let calls = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut tasks = Vec::new();
        for _ in 0..12 {
            let cache = Arc::clone(&cache);
            let calls = Arc::clone(&calls);
            tasks.push(tokio::spawn(async move {
                cache
                    .singleflight("player", || {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(40)).await;
                            Ok(CacheEntry::new(
                                b"{}".to_vec(),
                                CACHE_CONTROL_PROFILE,
                                Duration::from_secs(30),
                                Duration::ZERO,
                                200,
                            ))
                        }
                    })
                    .await
                    .unwrap()
            }));
        }
        let mut results = Vec::new();
        for task in tasks {
            results.push(task.await.unwrap());
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(results.iter().any(|(_, label)| *label == "COALESCED"));
        assert!(results.iter().any(|(_, label)| *label == "MISS"));
    }
}
