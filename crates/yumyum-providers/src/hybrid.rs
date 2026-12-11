//! Hybrid router with RAM and SQLite caches.
//!
//! Profiles prefer the official Riot API when a key is configured and fall back to OP.GG.
//! Builds come from OP.GG MCP, because Riot does not publish precomputed builds.
//! Live scouting uses Riot spectator-v5 when a key is set. OP.GG has no live endpoint.

use crate::opgg_mcp::{OpggMcpProvider, effective_patch};
use crate::riot_api::RiotApiProvider;
use crate::util::{build_http_client, now_ms};
use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::watch;
use yumyum_core::{
    BuildProvider, ChampionBuild, ChampionCatalog, ChampionMatchupIntel, DataSourceMode,
    DraftMetaTable, GameId, LiveGameScouting, MatchDetail, PlayerProfile, ProfileProvider,
    QueueType, Region, RiotId, Role,
};
use yumyum_storage::Storage;

/// Hard cap so a long session cannot grow the profile cache without bound.
pub const MAX_CACHED_PROFILES: usize = 64;
/// Hard cap so a long session cannot grow the build cache without bound.
pub const MAX_CACHED_BUILDS: usize = 128;
/// Hard cap for in-progress live games.
pub const MAX_CACHED_LIVE: usize = 16;
/// In-memory profile lifetime. Matches the SQLite profile TTL.
pub const PROFILE_RAM_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
/// SQLite profile lifetime. Manual refresh bypasses it.
pub const PROFILE_DISK_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
/// In-memory build lifetime.
pub const BUILD_RAM_CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);
/// SQLite build lifetime. A new Data Dragon patch also invalidates a row.
pub const BUILD_DISK_CACHE_TTL: Duration = Duration::from_secs(86_400);
/// Live spectator snapshots change quickly, so the RAM entry is short.
pub const LIVE_CACHE_TTL: Duration = Duration::from_secs(60);
/// OP.GG lane meta stays in RAM for six hours. Opening Draft should not refetch it.
pub const DRAFT_META_RAM_TTL: Duration = Duration::from_secs(6 * 60 * 60);
/// SQLite keeps the lane table for a day and still serves it when OP.GG is down.
pub const DRAFT_META_DISK_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Hard cap for champion counter and synergy payloads.
pub const MAX_CACHED_MATCHUPS: usize = 64;

const MISSING_RIOT_KEY: &str = "Riot API key is not set. Add your Riot Games developer key in Settings, or switch the data source to Hybrid or OP.GG.";

/// Where a profile or search request is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileRoute {
    Opgg,
    Riot,
    RiotThenOpgg,
    MissingRiotKey,
}

/// Where a live-game scouting request is sent.
///
/// OP.GG MCP has no spectator method, so Hybrid with a Riot key goes straight to
/// spectator-v5. Calling OP.GG first would return "not in game" and hide Riot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveRoute {
    Opgg,
    Riot,
    MissingRiotKey,
}

/// Builds are precomputed. Every data-source mode reads them from OP.GG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildRoute {
    Opgg,
}

pub fn route_profile(mode: DataSourceMode, riot_key_set: bool) -> ProfileRoute {
    match mode {
        DataSourceMode::OpggMcpOnly => ProfileRoute::Opgg,
        DataSourceMode::RiotOfficialOnly => {
            if riot_key_set {
                ProfileRoute::Riot
            } else {
                ProfileRoute::MissingRiotKey
            }
        }
        DataSourceMode::Hybrid => {
            if riot_key_set {
                ProfileRoute::RiotThenOpgg
            } else {
                ProfileRoute::Opgg
            }
        }
    }
}

pub fn route_live(mode: DataSourceMode, riot_key_set: bool) -> LiveRoute {
    match mode {
        DataSourceMode::OpggMcpOnly => LiveRoute::Opgg,
        DataSourceMode::RiotOfficialOnly => {
            if riot_key_set {
                LiveRoute::Riot
            } else {
                LiveRoute::MissingRiotKey
            }
        }
        DataSourceMode::Hybrid => {
            if riot_key_set {
                LiveRoute::Riot
            } else {
                LiveRoute::Opgg
            }
        }
    }
}

pub fn route_builds(_mode: DataSourceMode) -> BuildRoute {
    BuildRoute::Opgg
}

#[derive(Debug)]
struct BoundedTtlCache<T> {
    cap: usize,
    ttl_ms: u64,
    map: FxHashMap<String, (T, u64)>,
    order: VecDeque<String>,
}

impl<T> BoundedTtlCache<T> {
    fn new(cap: usize, ttl_ms: u64) -> Self {
        Self {
            cap: cap.max(1),
            ttl_ms,
            map: FxHashMap::default(),
            order: VecDeque::new(),
        }
    }

    #[cfg(test)]
    fn capacity(&self) -> usize {
        self.cap
    }

    #[cfg(test)]
    fn ttl_ms(&self) -> u64 {
        self.ttl_ms
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    fn purge_expired(&mut self, now: u64) {
        let ttl = self.ttl_ms;
        let map = &mut self.map;
        self.order.retain(|key| {
            let fresh = map
                .get(key)
                .is_some_and(|(_, stored)| now.saturating_sub(*stored) < ttl);
            if !fresh {
                map.remove(key);
            }
            fresh
        });
    }

    fn get(&mut self, key: &str, now: u64) -> Option<T>
    where
        T: Clone,
    {
        let expired = self
            .map
            .get(key)
            .is_some_and(|(_, stored)| now.saturating_sub(*stored) >= self.ttl_ms);
        if expired {
            self.map.remove(key);
            self.order.retain(|existing| existing != key);
            return None;
        }
        self.map.get(key).map(|(value, _)| value.clone())
    }

    fn insert(&mut self, key: String, value: T, now: u64) {
        self.purge_expired(now);
        if self.map.contains_key(&key) {
            self.order.retain(|existing| existing != &key);
            self.order.push_back(key.clone());
            self.map.insert(key, (value, now));
            return;
        }
        while self.map.len() >= self.cap {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.map.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.map.insert(key, (value, now));
    }

    fn remove(&mut self, key: &str) -> bool {
        let removed = self.map.remove(key).is_some();
        if removed {
            self.order.retain(|existing| existing != key);
        }
        removed
    }
}

type FlightMap<T> = Mutex<FxHashMap<String, watch::Sender<Option<std::result::Result<T, String>>>>>;

enum FlightRole<T> {
    Leader(watch::Sender<Option<std::result::Result<T, String>>>),
    Follower(watch::Receiver<Option<std::result::Result<T, String>>>),
}

struct FlightGuard<T> {
    flights: Arc<FlightMap<T>>,
    key: String,
}

impl<T> Drop for FlightGuard<T> {
    fn drop(&mut self) {
        self.flights
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&self.key);
    }
}

fn join_flight<T>(flights: &FlightMap<T>, key: &str) -> FlightRole<T> {
    let mut map = flights.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(sender) = map.get(key) {
        FlightRole::Follower(sender.subscribe())
    } else {
        let (sender, _receiver) = watch::channel(None);
        map.insert(key.to_string(), sender.clone());
        FlightRole::Leader(sender)
    }
}

async fn wait_flight<T: Clone>(
    mut rx: watch::Receiver<Option<std::result::Result<T, String>>>,
) -> Result<T> {
    loop {
        let current = rx.borrow().as_ref().cloned();
        if let Some(result) = current {
            return result.map_err(anyhow::Error::msg);
        }
        rx.changed()
            .await
            .context("shared OP.GG request ended before a result was ready")?;
    }
}

fn share_result<T: Clone>(result: &Result<T>) -> std::result::Result<T, String> {
    match result {
        Ok(value) => Ok(value.clone()),
        Err(err) => Err(err.to_string()),
    }
}

/// Routes profile, build, and live-game reads through RAM, SQLite, and one upstream call.
pub struct HybridProvider {
    opgg: OpggMcpProvider,
    riot: RwLock<Option<RiotApiProvider>>,
    mode: RwLock<DataSourceMode>,
    champions: Arc<RwLock<ChampionCatalog>>,
    client: reqwest::Client,
    storage: Option<Storage>,
    ddragon_patch: RwLock<String>,
    build_disk_ttl: i64,
    profile_disk_ttl: i64,
    profile_cache: Mutex<BoundedTtlCache<PlayerProfile>>,
    build_cache: Mutex<BoundedTtlCache<Vec<ChampionBuild>>>,
    live_cache: Mutex<BoundedTtlCache<Option<LiveGameScouting>>>,
    profile_bypass: Mutex<FxHashSet<String>>,
    profile_generation: AtomicU64,
    build_flights: Arc<FlightMap<Vec<ChampionBuild>>>,
    profile_flights: Arc<FlightMap<PlayerProfile>>,
    meta_cache: Mutex<BoundedTtlCache<DraftMetaTable>>,
    matchup_cache: Mutex<BoundedTtlCache<ChampionMatchupIntel>>,
    meta_flights: Arc<FlightMap<DraftMetaTable>>,
    matchup_flights: Arc<FlightMap<ChampionMatchupIntel>>,
    match_detail_cache: Mutex<BoundedTtlCache<MatchDetail>>,
    draft_disk_ttl: i64,
}

impl HybridProvider {
    pub fn new(champions: Arc<RwLock<ChampionCatalog>>) -> Self {
        Self::assemble(champions, None, None)
    }

    pub fn with_storage(champions: Arc<RwLock<ChampionCatalog>>, storage: Storage) -> Self {
        Self::assemble(champions, Some(storage), None)
    }

    fn assemble(
        champions: Arc<RwLock<ChampionCatalog>>,
        storage: Option<Storage>,
        opgg: Option<OpggMcpProvider>,
    ) -> Self {
        let client = build_http_client();
        let opgg = opgg.unwrap_or_else(|| {
            OpggMcpProvider::with_client(client.clone(), Arc::clone(&champions))
        });
        Self {
            opgg,
            riot: RwLock::new(None),
            mode: RwLock::new(DataSourceMode::Hybrid),
            champions,
            client,
            storage,
            ddragon_patch: RwLock::new(String::new()),
            build_disk_ttl: BUILD_DISK_CACHE_TTL.as_secs() as i64,
            profile_disk_ttl: PROFILE_DISK_CACHE_TTL.as_secs() as i64,
            profile_cache: Mutex::new(BoundedTtlCache::new(
                MAX_CACHED_PROFILES,
                PROFILE_RAM_CACHE_TTL.as_millis() as u64,
            )),
            build_cache: Mutex::new(BoundedTtlCache::new(
                MAX_CACHED_BUILDS,
                BUILD_RAM_CACHE_TTL.as_millis() as u64,
            )),
            live_cache: Mutex::new(BoundedTtlCache::new(
                MAX_CACHED_LIVE,
                LIVE_CACHE_TTL.as_millis() as u64,
            )),
            profile_bypass: Mutex::new(FxHashSet::default()),
            profile_generation: AtomicU64::new(0),
            build_flights: Arc::new(Mutex::new(FxHashMap::default())),
            profile_flights: Arc::new(Mutex::new(FxHashMap::default())),
            meta_cache: Mutex::new(BoundedTtlCache::new(
                4,
                DRAFT_META_RAM_TTL.as_millis() as u64,
            )),
            matchup_cache: Mutex::new(BoundedTtlCache::new(
                MAX_CACHED_MATCHUPS,
                DRAFT_META_RAM_TTL.as_millis() as u64,
            )),
            meta_flights: Arc::new(Mutex::new(FxHashMap::default())),
            matchup_flights: Arc::new(Mutex::new(FxHashMap::default())),
            match_detail_cache: Mutex::new(BoundedTtlCache::new(
                MAX_CACHED_PROFILES,
                PROFILE_RAM_CACHE_TTL.as_millis() as u64,
            )),
            draft_disk_ttl: DRAFT_META_DISK_TTL.as_secs() as i64,
        }
    }

    /// Five-lane OP.GG meta. RAM for 6 hours, SQLite for 24 hours, one in-flight call.
    pub async fn fetch_draft_meta(&self) -> Result<DraftMetaTable> {
        let patch = self.current_patch();
        if let Some(hit) = cache_lock(&self.meta_cache).get(&patch, now_ms()) {
            return Ok(hit);
        }
        if let Some(storage) = &self.storage
            && let Ok(Some(table)) = storage.get_draft_meta(&patch, self.draft_disk_ttl)
        {
            cache_lock(&self.meta_cache).insert(patch, table.clone(), now_ms());
            return Ok(table);
        }
        match join_flight(self.meta_flights.as_ref(), &patch) {
            FlightRole::Follower(rx) => wait_flight(rx).await,
            FlightRole::Leader(tx) => {
                let guard = FlightGuard {
                    flights: Arc::clone(&self.meta_flights),
                    key: patch.clone(),
                };
                let result = self.load_draft_meta(&patch).await;
                let _ = tx.send(Some(share_result(&result)));
                drop(guard);
                result
            }
        }
    }

    /// Counters and synergies for one champion. Cached for 6 hours and single-flighted.
    pub async fn fetch_draft_matchup_intel(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: u8,
    ) -> Result<ChampionMatchupIntel> {
        let key = format!(
            "matchup|{champion_id}|{}|{}|{rank_bucket}|{}",
            role.as_ugg_str(),
            queue.queue_id(),
            self.current_patch()
        );
        if let Some(hit) = cache_lock(&self.matchup_cache).get(&key, now_ms()) {
            return Ok(hit);
        }
        match join_flight(self.matchup_flights.as_ref(), &key) {
            FlightRole::Follower(rx) => wait_flight(rx).await,
            FlightRole::Leader(tx) => {
                let guard = FlightGuard {
                    flights: Arc::clone(&self.matchup_flights),
                    key: key.clone(),
                };
                let result = self
                    .load_matchup(champion_id, role, queue, rank_bucket, &key)
                    .await;
                let _ = tx.send(Some(share_result(&result)));
                drop(guard);
                result
            }
        }
    }

    async fn load_draft_meta(&self, patch: &str) -> Result<DraftMetaTable> {
        match self.opgg.fetch_lane_meta_table().await {
            Ok(mut table) => {
                if table.patch.is_empty() || table.patch == "latest" {
                    table.patch = patch.to_string();
                }
                let stored_patch = table.patch.clone();
                cache_lock(&self.meta_cache).insert(patch.to_string(), table.clone(), now_ms());
                if stored_patch != patch {
                    cache_lock(&self.meta_cache).insert(stored_patch, table.clone(), now_ms());
                }
                if let Some(storage) = &self.storage {
                    let _ = storage.upsert_draft_meta(&table);
                }
                Ok(table)
            }
            Err(error) => self.stale_draft_meta(patch).ok_or(error),
        }
    }

    fn stale_draft_meta(&self, patch: &str) -> Option<DraftMetaTable> {
        let storage = self.storage.as_ref()?;
        storage
            .get_draft_meta_stale(patch)
            .ok()
            .flatten()
            .or_else(|| storage.get_latest_draft_meta().ok().flatten())
    }

    async fn load_matchup(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: u8,
        key: &str,
    ) -> Result<ChampionMatchupIntel> {
        let bundle = self
            .opgg
            .fetch_champion_matchup_intel(champion_id, role, queue, rank_bucket)
            .await?;
        if !bundle.builds.is_empty() {
            let patch = self.current_patch();
            let disk_key = build_disk_key(champion_id, role, queue, rank_bucket);
            let memory_key = format!("{disk_key}|{patch}");
            cache_lock(&self.build_cache).insert(memory_key, bundle.builds.clone(), now_ms());
            if let Some(storage) = &self.storage {
                let _ = storage.upsert_builds(&disk_key, &patch, &bundle.builds);
            }
        }
        cache_lock(&self.matchup_cache).insert(key.to_string(), bundle.intel.clone(), now_ms());
        Ok(bundle.intel)
    }

    #[cfg(test)]
    fn for_tests(
        champions: Arc<RwLock<ChampionCatalog>>,
        storage: Option<Storage>,
        endpoint: String,
        build_disk_ttl: i64,
        profile_disk_ttl: i64,
    ) -> Self {
        let mut provider = Self::assemble(
            Arc::clone(&champions),
            storage,
            Some(OpggMcpProvider::for_tests(champions, endpoint)),
        );
        provider.build_disk_ttl = build_disk_ttl;
        provider.profile_disk_ttl = profile_disk_ttl;
        provider.set_ddragon_patch("15.24.1".into());
        provider
    }

    pub fn set_data_source_mode(&self, mode: DataSourceMode) {
        *self.mode.write().unwrap_or_else(|error| error.into_inner()) = mode;
    }

    pub fn data_source_mode(&self) -> DataSourceMode {
        *self.mode.read().unwrap_or_else(|error| error.into_inner())
    }

    /// Installs or clears the optional Riot developer key used by Hybrid and Riot-only modes.
    pub fn set_riot_api_key(&self, key: Option<String>) {
        let provider = key.and_then(|value| {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(RiotApiProvider::with_client(
                    trimmed,
                    self.client.clone(),
                    Arc::clone(&self.champions),
                ))
            }
        });
        *self.riot.write().unwrap_or_else(|error| error.into_inner()) = provider;
    }

    pub fn riot_key_set(&self) -> bool {
        self.riot
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    /// Records the Data Dragon patch used to key and invalidate cached builds.
    pub fn set_ddragon_patch(&self, patch: String) {
        let patch = patch.trim().to_string();
        *self
            .ddragon_patch
            .write()
            .unwrap_or_else(|error| error.into_inner()) = patch.clone();
        self.opgg.set_patch(patch);
    }

    /// Fetches full 10-player post-game match details from OP.GG MCP or Riot match-v5.
    pub async fn fetch_match_detail(
        &self,
        riot_id: &RiotId,
        match_id: &str,
        created_at: &str,
    ) -> Result<MatchDetail> {
        let riot = self.riot();
        let route = route_profile(self.data_source_mode(), riot.is_some());
        if route == ProfileRoute::MissingRiotKey {
            anyhow::bail!(MISSING_RIOT_KEY);
        }
        let cache_key = format!(
            "{route:?}|{}|{}|{}|{}",
            riot_id.region.short_label(),
            riot_id.game_name.to_lowercase(),
            riot_id.tag_line.to_lowercase(),
            match_id
        );
        if let Some(hit) = cache_lock(&self.match_detail_cache).get(&cache_key, now_ms()) {
            return Ok(hit);
        }

        let detail = match route {
            ProfileRoute::Opgg => {
                self.opgg
                    .fetch_match_detail(riot_id, match_id, created_at)
                    .await?
            }
            ProfileRoute::Riot => {
                riot.ok_or_else(|| anyhow!(MISSING_RIOT_KEY))?
                    .fetch_match_detail(riot_id, match_id)
                    .await?
            }
            ProfileRoute::RiotThenOpgg => {
                let looks_riot_id = match_id.contains('_') && !match_id.ends_with('=');
                if looks_riot_id {
                    match riot
                        .ok_or_else(|| anyhow!(MISSING_RIOT_KEY))?
                        .fetch_match_detail(riot_id, match_id)
                        .await
                    {
                        Ok(detail) => detail,
                        Err(err) => {
                            tracing::warn!(error = %err, "riot match detail failed; trying op.gg");
                            self.opgg
                                .fetch_match_detail(riot_id, match_id, created_at)
                                .await?
                        }
                    }
                } else {
                    match self
                        .opgg
                        .fetch_match_detail(riot_id, match_id, created_at)
                        .await
                    {
                        Ok(detail) => detail,
                        Err(err) => {
                            if let Some(riot) = riot {
                                tracing::warn!(error = %err, "op.gg match detail failed; trying riot");
                                riot.fetch_match_detail(riot_id, match_id).await?
                            } else {
                                return Err(err);
                            }
                        }
                    }
                }
            }
            ProfileRoute::MissingRiotKey => anyhow::bail!(MISSING_RIOT_KEY),
        };

        cache_lock(&self.match_detail_cache).insert(cache_key, detail.clone(), now_ms());
        Ok(detail)
    }

    fn riot(&self) -> Option<RiotApiProvider> {
        self.riot
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn current_patch(&self) -> String {
        let patch = self
            .ddragon_patch
            .read()
            .unwrap_or_else(|error| error.into_inner());
        effective_patch(&patch).to_string()
    }

    /// Drops RAM profile entries and bypasses the disk TTL until the refresh finishes.
    pub fn invalidate_profile(&self, riot_id: &RiotId, game: GameId) {
        let mut cache = cache_lock(&self.profile_cache);
        for route in [
            ProfileRoute::Opgg,
            ProfileRoute::Riot,
            ProfileRoute::RiotThenOpgg,
        ] {
            cache.remove(&profile_cache_key(route, game, riot_id));
        }
        drop(cache);
        cache_lock(&self.profile_bypass).insert(profile_disk_key(game, riot_id));
        self.profile_generation.fetch_add(1, Ordering::AcqRel);
    }

    fn profile_bypass_active(&self, game: GameId, riot_id: &RiotId) -> bool {
        cache_lock(&self.profile_bypass).contains(&profile_disk_key(game, riot_id))
    }

    fn clear_profile_bypass(&self, game: GameId, riot_id: &RiotId) {
        cache_lock(&self.profile_bypass).remove(&profile_disk_key(game, riot_id));
    }

    fn fresh_profile(
        &self,
        memory_key: &str,
        game: GameId,
        riot_id: &RiotId,
    ) -> Option<PlayerProfile> {
        if let Some(hit) = cache_lock(&self.profile_cache).get(memory_key, now_ms()) {
            return Some(hit);
        }
        let storage = self.storage.as_ref()?;
        match storage.get_cached_profile(game, riot_id, self.profile_disk_ttl) {
            Ok(Some(profile)) => {
                cache_lock(&self.profile_cache).insert(
                    memory_key.to_string(),
                    profile.clone(),
                    now_ms(),
                );
                Some(profile)
            }
            Ok(None) => None,
            Err(err) => {
                tracing::warn!(error = %err, "profile disk cache read failed");
                None
            }
        }
    }

    fn stale_profile(&self, game: GameId, riot_id: &RiotId) -> Option<PlayerProfile> {
        let storage = self.storage.as_ref()?;
        match storage.get_cached_profile_stale(game, riot_id) {
            Ok(profile) => profile,
            Err(err) => {
                tracing::warn!(error = %err, "stale profile cache read failed");
                None
            }
        }
    }

    fn store_profile_if_current(&self, memory_key: &str, profile: &PlayerProfile, seen: u64) {
        if self.profile_generation.load(Ordering::Acquire) != seen {
            return;
        }
        cache_lock(&self.profile_cache).insert(memory_key.to_string(), profile.clone(), now_ms());
        if self.profile_generation.load(Ordering::Acquire) != seen {
            cache_lock(&self.profile_cache).remove(memory_key);
            return;
        }
        if let Some(storage) = &self.storage
            && let Err(err) = storage.upsert_profile(profile)
        {
            tracing::warn!(error = %err, "profile disk cache write failed");
        }
    }

    fn fresh_builds(
        &self,
        disk_key: &str,
        memory_key: &str,
        patch: &str,
    ) -> Option<Vec<ChampionBuild>> {
        if let Some(hit) = cache_lock(&self.build_cache).get(memory_key, now_ms()) {
            return Some(hit);
        }
        let storage = self.storage.as_ref()?;
        match storage.get_cached_builds(disk_key, Some(patch), self.build_disk_ttl) {
            Ok(Some(builds)) => {
                cache_lock(&self.build_cache).insert(
                    memory_key.to_string(),
                    builds.clone(),
                    now_ms(),
                );
                Some(builds)
            }
            Ok(None) => None,
            Err(err) => {
                tracing::warn!(error = %err, "build disk cache read failed");
                None
            }
        }
    }

    fn stale_builds(&self, disk_key: &str) -> Option<Vec<ChampionBuild>> {
        let storage = self.storage.as_ref()?;
        match storage.get_cached_builds_stale(disk_key) {
            Ok(builds) => builds,
            Err(err) => {
                tracing::warn!(error = %err, "stale build cache read failed");
                None
            }
        }
    }

    fn store_builds(
        &self,
        memory_key: &str,
        disk_key: &str,
        patch: &str,
        builds: &[ChampionBuild],
    ) {
        cache_lock(&self.build_cache).insert(memory_key.to_string(), builds.to_vec(), now_ms());
        if let Some(storage) = &self.storage
            && let Err(err) = storage.upsert_builds(disk_key, patch, builds)
        {
            tracing::warn!(error = %err, "build disk cache write failed");
        }
    }

    async fn load_profile(
        &self,
        route: ProfileRoute,
        riot: Option<RiotApiProvider>,
        riot_id: &RiotId,
        game: GameId,
        memory_key: &str,
        generation: u64,
        bypass: bool,
    ) -> Result<PlayerProfile> {
        let result = if !bypass && let Some(hit) = self.fresh_profile(memory_key, game, riot_id) {
            Ok(hit)
        } else {
            match self
                .fetch_profile_upstream(route, riot, riot_id, game)
                .await
            {
                Ok(profile) => {
                    self.store_profile_if_current(memory_key, &profile, generation);
                    Ok(profile)
                }
                Err(err) => {
                    if let Some(stale) = self.stale_profile(game, riot_id) {
                        tracing::warn!(error = %err, "profile upstream failed; serving stale cache");
                        Ok(stale)
                    } else {
                        Err(err)
                    }
                }
            }
        };
        if bypass {
            self.clear_profile_bypass(game, riot_id);
        }
        result
    }

    async fn fetch_profile_upstream(
        &self,
        route: ProfileRoute,
        riot: Option<RiotApiProvider>,
        riot_id: &RiotId,
        game: GameId,
    ) -> Result<PlayerProfile> {
        match route {
            ProfileRoute::Opgg => self.opgg.fetch_profile(riot_id, game).await,
            ProfileRoute::Riot => {
                riot.ok_or_else(|| anyhow!(MISSING_RIOT_KEY))?
                    .fetch_profile(riot_id, game)
                    .await
            }
            ProfileRoute::RiotThenOpgg => {
                match riot
                    .ok_or_else(|| anyhow!(MISSING_RIOT_KEY))?
                    .fetch_profile(riot_id, game)
                    .await
                {
                    Ok(profile) => Ok(profile),
                    Err(err) => {
                        tracing::warn!(error = %err, "riot profile failed; falling back to OP.GG");
                        self.opgg.fetch_profile(riot_id, game).await
                    }
                }
            }
            ProfileRoute::MissingRiotKey => anyhow::bail!(MISSING_RIOT_KEY),
        }
    }

    async fn load_builds(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
        disk_key: &str,
        memory_key: &str,
        patch: &str,
    ) -> Result<Vec<ChampionBuild>> {
        if let Some(hit) = self.fresh_builds(disk_key, memory_key, patch) {
            return Ok(hit);
        }
        match self
            .opgg
            .fetch_builds(champion_id, role, queue, opponent_champion_id, rank_bucket)
            .await
        {
            Ok(mut builds) => {
                for build in &mut builds {
                    build.patch = patch.to_string();
                }
                self.store_builds(memory_key, disk_key, patch, &builds);
                Ok(builds)
            }
            Err(err) => {
                if let Some(stale) = self.stale_builds(disk_key) {
                    tracing::warn!(error = %err, "OP.GG build request failed; serving stale cache");
                    Ok(stale)
                } else {
                    Err(err)
                }
            }
        }
    }
}

fn cache_lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn profile_cache_key(route: ProfileRoute, game: GameId, riot_id: &RiotId) -> String {
    format!(
        "{route:?}|{}|{}|{}|{}",
        game.as_str(),
        riot_id.region.platform_id(),
        riot_id.game_name.to_lowercase(),
        riot_id.tag_line.to_lowercase()
    )
}

fn profile_disk_key(game: GameId, riot_id: &RiotId) -> String {
    format!(
        "{}|{}|{}|{}",
        game.as_str(),
        riot_id.region.platform_id(),
        riot_id.game_name.trim().to_lowercase(),
        riot_id.tag_line.trim().to_lowercase()
    )
}

fn build_disk_key(champion_id: u32, role: Role, queue: QueueType, rank_bucket: u8) -> String {
    format!(
        "build|{champion_id}|{}|{}|{rank_bucket}",
        role.as_ugg_str(),
        queue.queue_id()
    )
}

fn live_cache_key(route: LiveRoute, riot_id: &RiotId) -> String {
    format!(
        "{route:?}|{}|{}|{}",
        riot_id.region.platform_id(),
        riot_id.game_name.to_lowercase(),
        riot_id.tag_line.to_lowercase()
    )
}

#[async_trait]
impl ProfileProvider for HybridProvider {
    fn name(&self) -> &'static str {
        "hybrid"
    }

    async fn fetch_profile(&self, riot_id: &RiotId, game: GameId) -> Result<PlayerProfile> {
        let riot = self.riot();
        let route = route_profile(self.data_source_mode(), riot.is_some());
        if route == ProfileRoute::MissingRiotKey {
            anyhow::bail!(MISSING_RIOT_KEY);
        }
        let memory_key = profile_cache_key(route, game, riot_id);
        let bypass = self.profile_bypass_active(game, riot_id);
        if !bypass && let Some(hit) = self.fresh_profile(&memory_key, game, riot_id) {
            return Ok(hit);
        }
        let generation = self.profile_generation.load(Ordering::Acquire);
        let flight_key = if bypass {
            format!("{memory_key}|refresh|{generation}")
        } else {
            memory_key.clone()
        };
        match join_flight(self.profile_flights.as_ref(), &flight_key) {
            FlightRole::Follower(rx) => wait_flight(rx).await,
            FlightRole::Leader(tx) => {
                let guard = FlightGuard {
                    flights: Arc::clone(&self.profile_flights),
                    key: flight_key,
                };
                let result = self
                    .load_profile(route, riot, riot_id, game, &memory_key, generation, bypass)
                    .await;
                let _ = tx.send(Some(share_result(&result)));
                drop(guard);
                result
            }
        }
    }

    async fn fetch_live_scouting(&self, riot_id: &RiotId) -> Result<Option<LiveGameScouting>> {
        let riot = self.riot();
        let route = route_live(self.data_source_mode(), riot.is_some());
        if route == LiveRoute::MissingRiotKey {
            anyhow::bail!(MISSING_RIOT_KEY);
        }
        let key = live_cache_key(route, riot_id);
        if let Some(hit) = cache_lock(&self.live_cache).get(&key, now_ms()) {
            return Ok(hit);
        }
        let result = match route {
            LiveRoute::Opgg => self.opgg.fetch_live_scouting(riot_id).await,
            LiveRoute::Riot => {
                riot.ok_or_else(|| anyhow!(MISSING_RIOT_KEY))?
                    .fetch_live_scouting(riot_id)
                    .await
            }
            LiveRoute::MissingRiotKey => anyhow::bail!(MISSING_RIOT_KEY),
        };
        if let Ok(value) = &result {
            cache_lock(&self.live_cache).insert(key, value.clone(), now_ms());
        }
        result
    }

    async fn search_suggestions(&self, query: &str, region: Region) -> Result<Vec<RiotId>> {
        let riot = self.riot();
        match route_profile(self.data_source_mode(), riot.is_some()) {
            ProfileRoute::MissingRiotKey => anyhow::bail!(MISSING_RIOT_KEY),
            ProfileRoute::Opgg => self.opgg.search_suggestions(query, region).await,
            ProfileRoute::Riot => {
                riot.ok_or_else(|| anyhow!(MISSING_RIOT_KEY))?
                    .search_suggestions(query, region)
                    .await
            }
            ProfileRoute::RiotThenOpgg => {
                if RiotId::parse(query, region).is_some()
                    && let Some(riot) = riot.as_ref()
                {
                    match riot.search_suggestions(query, region).await {
                        Ok(found) if !found.is_empty() => return Ok(found),
                        Ok(_) => {}
                        Err(error) => {
                            tracing::warn!(
                                error = %error,
                                "riot account lookup failed; falling back to OP.GG suggestions"
                            );
                        }
                    }
                }
                self.opgg.search_suggestions(query, region).await
            }
        }
    }
}

#[async_trait]
impl BuildProvider for HybridProvider {
    fn name(&self) -> &'static str {
        "hybrid"
    }

    async fn fetch_builds(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>> {
        let _route = route_builds(self.data_source_mode());
        let patch = self.current_patch();
        let disk_key = build_disk_key(champion_id, role, queue, rank_bucket);
        let memory_key = format!("{disk_key}|{patch}");
        if let Some(hit) = self.fresh_builds(&disk_key, &memory_key, &patch) {
            return Ok(hit);
        }
        match join_flight(self.build_flights.as_ref(), &memory_key) {
            FlightRole::Follower(rx) => wait_flight(rx).await,
            FlightRole::Leader(tx) => {
                let guard = FlightGuard {
                    flights: Arc::clone(&self.build_flights),
                    key: memory_key.clone(),
                };
                let result = self
                    .load_builds(
                        champion_id,
                        role,
                        queue,
                        opponent_champion_id,
                        rank_bucket,
                        &disk_key,
                        &memory_key,
                        &patch,
                    )
                    .await;
                let _ = tx.send(Some(share_result(&result)));
                drop(guard);
                result
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opgg_mcp::test_support::{
        TestReply, analysis_sample, matches_sample, mcp_result_json, profile_sample, spawn_test_mcp,
    };
    use crate::util::now_epoch_secs;
    use yumyum_core::{BuildDamageStyle, ChampionInfo, ProfileProvider};
    use yumyum_storage::Storage;

    #[test]
    fn routes_profiles_builds_and_live_games() {
        assert_eq!(
            route_profile(DataSourceMode::Hybrid, false),
            ProfileRoute::Opgg
        );
        assert_eq!(
            route_profile(DataSourceMode::Hybrid, true),
            ProfileRoute::RiotThenOpgg
        );
        assert_eq!(
            route_profile(DataSourceMode::OpggMcpOnly, true),
            ProfileRoute::Opgg
        );
        assert_eq!(
            route_profile(DataSourceMode::RiotOfficialOnly, true),
            ProfileRoute::Riot
        );
        assert_eq!(
            route_profile(DataSourceMode::RiotOfficialOnly, false),
            ProfileRoute::MissingRiotKey
        );

        assert_eq!(route_live(DataSourceMode::Hybrid, true), LiveRoute::Riot);
        assert_eq!(route_live(DataSourceMode::Hybrid, false), LiveRoute::Opgg);
        assert_eq!(
            route_live(DataSourceMode::OpggMcpOnly, true),
            LiveRoute::Opgg
        );
        assert_eq!(
            route_live(DataSourceMode::RiotOfficialOnly, true),
            LiveRoute::Riot
        );
        assert_eq!(
            route_live(DataSourceMode::RiotOfficialOnly, false),
            LiveRoute::MissingRiotKey
        );

        assert_eq!(route_builds(DataSourceMode::Hybrid), BuildRoute::Opgg);
        assert_eq!(route_builds(DataSourceMode::OpggMcpOnly), BuildRoute::Opgg);
        assert_eq!(
            route_builds(DataSourceMode::RiotOfficialOnly),
            BuildRoute::Opgg
        );

        let provider = HybridProvider::new(Arc::new(RwLock::new(ChampionCatalog::default())));
        assert!(!provider.riot_key_set());
        assert_eq!(provider.data_source_mode(), DataSourceMode::Hybrid);
        provider.set_riot_api_key(Some("  rgapi-test  ".into()));
        assert!(provider.riot_key_set());
        provider.set_riot_api_key(Some("   ".into()));
        assert!(!provider.riot_key_set());
        provider.set_data_source_mode(DataSourceMode::OpggMcpOnly);
        assert_eq!(provider.data_source_mode(), DataSourceMode::OpggMcpOnly);
        assert_eq!(
            cache_lock(&provider.profile_cache).capacity(),
            MAX_CACHED_PROFILES
        );
        assert_eq!(
            cache_lock(&provider.build_cache).capacity(),
            MAX_CACHED_BUILDS
        );
        assert_eq!(cache_lock(&provider.live_cache).capacity(), MAX_CACHED_LIVE);
        assert_eq!(
            cache_lock(&provider.profile_cache).ttl_ms(),
            PROFILE_RAM_CACHE_TTL.as_millis() as u64
        );
        assert_eq!(
            cache_lock(&provider.build_cache).ttl_ms(),
            BUILD_RAM_CACHE_TTL.as_millis() as u64
        );
        assert_eq!(
            cache_lock(&provider.live_cache).ttl_ms(),
            LIVE_CACHE_TTL.as_millis() as u64
        );
    }

    #[test]
    fn evicts_oldest_entries_and_expires_ttl() {
        let ttl = PROFILE_RAM_CACHE_TTL.as_millis() as u64;
        let mut cache = BoundedTtlCache::new(MAX_CACHED_PROFILES, ttl);
        for index in 0..MAX_CACHED_PROFILES {
            cache.insert(format!("k{index}"), index, 0);
        }
        assert_eq!(cache.len(), MAX_CACHED_PROFILES);
        cache.insert("fresh".into(), 99, 1);
        assert_eq!(cache.len(), MAX_CACHED_PROFILES);
        assert_eq!(cache.get("k0", 1), None);
        assert_eq!(cache.get("k1", 1), Some(1));
        assert_eq!(cache.get("fresh", 1), Some(99));

        cache.insert("k1".into(), 7, 2);
        cache.insert("newer".into(), 8, 2);
        assert_eq!(cache.get("k1", 2), Some(7));
        assert!(cache.len() <= MAX_CACHED_PROFILES);

        let mut tiny = BoundedTtlCache::new(2, ttl);
        tiny.insert("a".into(), 1, 0);
        tiny.insert("b".into(), 2, 1_000);
        tiny.insert("c".into(), 3, ttl);
        assert_eq!(tiny.get("a", ttl), None);
        assert_eq!(tiny.get("b", ttl), Some(2));
        assert_eq!(tiny.get("c", ttl), Some(3));
        assert_eq!(tiny.len(), 2);

        let mut expiring = BoundedTtlCache::new(4, ttl);
        expiring.insert("soon".into(), 1, 0);
        assert_eq!(expiring.get("soon", ttl - 1), Some(1));
        assert_eq!(expiring.get("soon", ttl), None);
        assert_eq!(expiring.len(), 0);

        let mut builds = BoundedTtlCache::new(MAX_CACHED_BUILDS, ttl);
        for index in 0..MAX_CACHED_BUILDS {
            builds.insert(format!("b{index}"), vec![index], 0);
        }
        builds.insert("extra".into(), vec![999], 5);
        assert_eq!(builds.len(), MAX_CACHED_BUILDS);
        assert_eq!(builds.get("b0", 5), None);
        assert_eq!(builds.get("extra", 5).as_deref(), Some(&[999][..]));
    }

    #[tokio::test]
    async fn riot_official_without_key_returns_actionable_error() {
        let provider = HybridProvider::new(Arc::new(RwLock::new(ChampionCatalog::default())));
        provider.set_data_source_mode(DataSourceMode::RiotOfficialOnly);
        let error = provider
            .fetch_profile(&RiotId::new("Player", "EUW", Region::Euw1), GameId::Lol)
            .await
            .unwrap_err();
        assert!(error.to_string().to_ascii_lowercase().contains("api key"));
        let live = provider
            .fetch_live_scouting(&RiotId::new("Player", "EUW", Region::Euw1))
            .await
            .unwrap_err();
        assert!(live.to_string().to_ascii_lowercase().contains("api key"));
        let search = provider
            .search_suggestions("Player#EUW", Region::Euw1)
            .await
            .unwrap_err();
        assert!(search.to_string().to_ascii_lowercase().contains("api key"));
    }

    #[test]
    fn invalidate_profile_removes_all_route_keys() {
        let provider = HybridProvider::new(Arc::new(RwLock::new(ChampionCatalog::default())));
        let riot_id = RiotId::new("Faker", "KR1", Region::Kr);
        let dummy = seeded_profile(riot_id.clone(), 100);
        let now = now_ms();
        {
            let mut cache = cache_lock(&provider.profile_cache);
            for route in [
                ProfileRoute::Opgg,
                ProfileRoute::Riot,
                ProfileRoute::RiotThenOpgg,
            ] {
                cache.insert(
                    profile_cache_key(route, GameId::Lol, &riot_id),
                    dummy.clone(),
                    now,
                );
            }
            assert_eq!(cache.len(), 3);
        }
        provider.invalidate_profile(&RiotId::new("faker", "kr1", Region::Kr), GameId::Lol);
        assert_eq!(cache_lock(&provider.profile_cache).len(), 0);
        assert!(
            cache_lock(&provider.profile_bypass).contains(&profile_disk_key(GameId::Lol, &riot_id))
        );
    }

    #[tokio::test]
    async fn build_cache_hits_memory_before_disk() {
        let storage = Storage::open_in_memory().unwrap();
        let key = build_disk_key(103, Role::Mid, QueueType::RankedSolo, 8);
        storage
            .upsert_builds(&key, "15.24.1", &[tiny_build("Cached")])
            .unwrap();
        let mcp = spawn_test_mcp(|_: String| async {
            TestReply::json(mcp_result_json(analysis_sample()))
        })
        .await;
        let provider = HybridProvider::for_tests(
            ahri_catalog(),
            Some(storage.clone()),
            mcp.url,
            BUILD_DISK_CACHE_TTL.as_secs() as i64,
            PROFILE_DISK_CACHE_TTL.as_secs() as i64,
        );
        let first = provider
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 8)
            .await
            .unwrap();
        assert_eq!(first[0].champion_name, "Cached");
        assert_eq!(mcp.hits.load(Ordering::SeqCst), 0);
        storage
            .upsert_builds(&key, "15.24.1", &[tiny_build("Disk")])
            .unwrap();
        let second = provider
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 8)
            .await
            .unwrap();
        assert_eq!(second[0].champion_name, "Cached");
        assert_eq!(mcp.hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn stale_builds_are_served_when_opgg_fails() {
        let storage = Storage::open_in_memory().unwrap();
        let key = build_disk_key(103, Role::Mid, QueueType::RankedSolo, 8);
        storage
            .upsert_builds(&key, "15.24.1", &[tiny_build("Stale")])
            .unwrap();
        let mcp = spawn_test_mcp(|_: String| async { TestReply::status(503, Vec::new()) }).await;
        let provider = HybridProvider::for_tests(ahri_catalog(), Some(storage), mcp.url, -1, 900);
        let builds = provider
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 8)
            .await
            .unwrap();
        assert_eq!(builds[0].champion_name, "Stale");
        assert_eq!(mcp.hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn profile_refresh_bypasses_disk_and_shares_one_upstream_call() {
        let storage = Storage::open_in_memory().unwrap();
        let riot_id = RiotId::new("Hide on bush", "KR1", Region::Kr);
        let mut seeded = seeded_profile(riot_id.clone(), 1);
        seeded.updated_at_epoch = now_epoch_secs();
        storage.upsert_profile(&seeded).unwrap();
        let mcp = spawn_test_mcp(|request: String| async move {
            if request.contains("lol_list_summoner_matches") {
                TestReply::json(mcp_result_json(matches_sample()))
            } else {
                TestReply::json(mcp_result_json(profile_sample()))
            }
        })
        .await;
        let provider =
            HybridProvider::for_tests(ahri_catalog(), Some(storage), mcp.url, 86_400, 900);
        provider.set_data_source_mode(DataSourceMode::OpggMcpOnly);
        let cached = provider.fetch_profile(&riot_id, GameId::Lol).await.unwrap();
        assert_eq!(cached.summoner_level, 1);
        assert_eq!(mcp.hits.load(Ordering::SeqCst), 0);

        provider.invalidate_profile(&riot_id, GameId::Lol);
        let (left, right) = tokio::join!(
            provider.fetch_profile(&riot_id, GameId::Lol),
            provider.fetch_profile(&riot_id, GameId::Lol),
        );
        let left = left.unwrap();
        let right = right.unwrap();
        assert_eq!(left.summoner_level, 946);
        assert_eq!(right.summoner_level, 946);
        assert_eq!(left.recent_matches[0].champion_name, "Galio");
        assert_eq!(left.recent_matches[0].carry_score, Some(69));
        assert_eq!(left.source_label, "OP.GG");
        assert_eq!(mcp.hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn concurrent_build_requests_share_one_upstream_call() {
        let mcp = spawn_test_mcp(|_: String| async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            TestReply::json(mcp_result_json(analysis_sample()))
        })
        .await;
        let provider = HybridProvider::for_tests(ahri_catalog(), None, mcp.url, 86_400, 900);
        let (left, right) = tokio::join!(
            provider.fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 8),
            provider.fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 8),
        );
        let left = left.unwrap();
        let right = right.unwrap();
        assert_eq!(left, right);
        assert!(left[0].core_items.contains(&3118));
        assert_eq!(left[0].patch, "15.24.1");
        assert_eq!(left[0].label, "OP.GG");
        assert_eq!(mcp.hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn match_detail_requires_timestamp_for_opgg_lookup() {
        let provider = HybridProvider::new(Arc::new(RwLock::new(ChampionCatalog::default())));
        let error = provider
            .fetch_match_detail(&RiotId::new("Player", "EUW", Region::Euw1), "m1", "")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("OP.GG"), "{error}");
    }

    #[tokio::test]
    async fn draft_meta_uses_disk_then_stale_fallback_and_one_flight() {
        use yumyum_core::{DraftMetaTable, LaneMetaChampion};

        let storage = Storage::open_in_memory().unwrap();
        let table = DraftMetaTable {
            patch: "15.24.1".into(),
            updated_at_epoch: now_epoch_secs(),
            lanes: vec![LaneMetaChampion {
                champion_id: 4,
                champion_name: "Twisted Fate".into(),
                role: Role::Mid,
                win_rate: 0.52,
                pick_rate: 0.1,
                ban_rate: 0.06,
                role_rate: 0.9,
                kda: 2.68,
                play: 2874,
                wins: 1503,
                tier: 1,
                rank: 1,
                is_rip: false,
            }],
        };
        storage.upsert_draft_meta(&table).unwrap();
        let fresh_mcp = spawn_test_mcp(|_: String| async {
            TestReply::json(mcp_result_json(lane_meta_sample()))
        })
        .await;
        let fresh = HybridProvider::for_tests(
            draft_catalog(),
            Some(storage.clone()),
            fresh_mcp.url,
            86_400,
            900,
        );
        let cached = fresh.fetch_draft_meta().await.unwrap();
        assert_eq!(cached.lanes[0].champion_name, "Twisted Fate");
        assert_eq!(fresh_mcp.hits.load(Ordering::SeqCst), 0);

        let stale_mcp =
            spawn_test_mcp(|_: String| async { TestReply::status(503, Vec::new()) }).await;
        let mut stale =
            HybridProvider::for_tests(draft_catalog(), Some(storage), stale_mcp.url, 86_400, 900);
        stale.draft_disk_ttl = -1;
        let fallback = stale.fetch_draft_meta().await.unwrap();
        assert_eq!(fallback.lanes[0].play, 2874);
        assert_eq!(stale_mcp.hits.load(Ordering::SeqCst), 1);

        let flight = spawn_test_mcp(|_: String| async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            TestReply::json(mcp_result_json(lane_meta_sample()))
        })
        .await;
        let shared = HybridProvider::for_tests(draft_catalog(), None, flight.url, 86_400, 900);
        let (left, right) = tokio::join!(shared.fetch_draft_meta(), shared.fetch_draft_meta());
        assert_eq!(left.unwrap().lookup(4, Role::Mid).unwrap().wins, 1503);
        assert_eq!(right.unwrap().lanes.len(), 1);
        assert_eq!(flight.hits.load(Ordering::SeqCst), 1);

        let matchup = spawn_test_mcp(|_: String| async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            TestReply::json(mcp_result_json(matchup_sample()))
        })
        .await;
        let intel = HybridProvider::for_tests(draft_catalog(), None, matchup.url, 86_400, 900);
        let (first, second) = tokio::join!(
            intel.fetch_draft_matchup_intel(103, Role::Mid, QueueType::RankedSolo, 8),
            intel.fetch_draft_matchup_intel(103, Role::Mid, QueueType::RankedSolo, 8),
        );
        assert_eq!(first.unwrap().weak_counters[0].champion_id, 64);
        assert_eq!(second.unwrap().damage_type, yumyum_core::DamageType::Ap);
        let third = intel
            .fetch_draft_matchup_intel(103, Role::Mid, QueueType::RankedSolo, 8)
            .await
            .unwrap();
        assert_eq!(third.synergies[0].champion_id, 4);
        assert_eq!(matchup.hits.load(Ordering::SeqCst), 1);
    }

    fn draft_catalog() -> Arc<RwLock<ChampionCatalog>> {
        Arc::new(RwLock::new(ChampionCatalog::from_entries(vec![
            ChampionInfo::new(103, "Ahri", "Ahri"),
            ChampionInfo::new(4, "TwistedFate", "Twisted Fate"),
            ChampionInfo::new(64, "LeeSin", "Lee Sin"),
        ])))
    }

    fn lane_meta_sample() -> &'static str {
        r#"LolListLaneMetaChampions(Data(Positions([Mid("Twisted Fate",false,2874,1503,0.52,0.1,0.9,0.06,2.68,1,1)])))"#
    }

    fn matchup_sample() -> &'static str {
        r#"class LolGetChampionAnalysis: champion,position,data
class Data: damage_type,weak_counters,strong_counters,synergies
class Counter: champion_id,champion_name,counter_win_rate,my_win_rate,play,win,win_rate
class Synergies: adc,jungle,mid,support
class Synergy: champion_id,champion_name,play,position,score,score_rank,synergy_champion_id,synergy_champion_name,synergy_position,win,win_rate
LolGetChampionAnalysis("AHRI","MID",Data("AP",[Counter(64,"Lee Sin",0.56,0.44,800,448,0.56)],[],Synergies([],[Synergy(103,"Ahri",400,"MID",10,1,4,"Twisted Fate","MID",220,0.55)],[],[])))"#
    }

    fn ahri_catalog() -> Arc<RwLock<ChampionCatalog>> {
        Arc::new(RwLock::new(ChampionCatalog::from_entries(vec![
            ChampionInfo::new(103, "Ahri", "Ahri"),
        ])))
    }

    fn tiny_build(name: &str) -> ChampionBuild {
        ChampionBuild {
            champion_id: 103,
            champion_name: name.into(),
            role: Role::Mid,
            queue: QueueType::RankedSolo,
            opponent_champion_id: None,
            style: BuildDamageStyle::Recommended,
            label: "OP.GG".into(),
            patch: "15.24.1".into(),
            wins: 1,
            matches: 2,
            primary_style_id: 8100,
            sub_style_id: 8200,
            perk_ids: vec![8112],
            stat_shards: vec![5005],
            summoner_spells: [4, 14],
            skill_order: "Q".into(),
            skill_priority: "Q".into(),
            starting_items: vec![1056],
            core_items: vec![3118],
            fourth_options: Vec::new(),
            fifth_options: Vec::new(),
            sixth_options: Vec::new(),
        }
    }

    fn seeded_profile(riot_id: RiotId, level: u32) -> PlayerProfile {
        PlayerProfile {
            game_id: GameId::Lol,
            riot_id,
            puuid: None,
            summoner_level: level,
            profile_icon_id: 1,
            ranks: Vec::new(),
            recent_matches: Vec::new(),
            champion_pool: Vec::new(),
            tags: Vec::new(),
            source_label: "seed".into(),
            updated_at_epoch: 1,
        }
    }
}
