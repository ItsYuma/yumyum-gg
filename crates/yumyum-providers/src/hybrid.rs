//! Hybrid router and a tiny bounded TTL cache.
//!
//! Profiles prefer the official Riot API when a key is configured and fall back to U.GG.
//! Builds always come from U.GG, because Riot does not publish precomputed builds.
//! Live scouting prefers U.GG's richer tags and falls back to spectator-v5.

use crate::riot_api::RiotApiProvider;
use crate::ugg::UggProvider;
use crate::util::{build_http_client, now_ms};
use anyhow::Result;
use async_trait::async_trait;
use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use yumyum_core::{
    BuildProvider, ChampionBuild, ChampionCatalog, DataSourceMode, GameId, LiveGameScouting,
    PlayerProfile, ProfileProvider, QueueType, Region, RiotId, Role,
};

/// Hard cap so a long session cannot grow the profile cache without bound.
pub const MAX_CACHED_PROFILES: usize = 32;
/// Hard cap so a long session cannot grow the build cache without bound.
pub const MAX_CACHED_BUILDS: usize = 64;
/// Shared lifetime for cached profiles and builds.
pub const CACHE_TTL: Duration = Duration::from_secs(3 * 60);

const MISSING_RIOT_KEY: &str = "Riot API key is not set. Add your Riot Games developer key in Settings, or switch the data source to Hybrid or U.GG Public.";

/// Where a profile or search request is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileRoute {
    Ugg,
    Riot,
    RiotThenUgg,
    MissingRiotKey,
}

/// Where a live-game scouting request is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveRoute {
    Ugg,
    Riot,
    UggThenRiot,
    MissingRiotKey,
}

/// Builds are precomputed. Every data-source mode reads them from U.GG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildRoute {
    Ugg,
}

pub fn route_profile(mode: DataSourceMode, riot_key_set: bool) -> ProfileRoute {
    match mode {
        DataSourceMode::UggPublicOnly => ProfileRoute::Ugg,
        DataSourceMode::RiotOfficialOnly => {
            if riot_key_set {
                ProfileRoute::Riot
            } else {
                ProfileRoute::MissingRiotKey
            }
        }
        DataSourceMode::Hybrid => {
            if riot_key_set {
                ProfileRoute::RiotThenUgg
            } else {
                ProfileRoute::Ugg
            }
        }
    }
}

pub fn route_live(mode: DataSourceMode, riot_key_set: bool) -> LiveRoute {
    match mode {
        DataSourceMode::UggPublicOnly => LiveRoute::Ugg,
        DataSourceMode::RiotOfficialOnly => {
            if riot_key_set {
                LiveRoute::Riot
            } else {
                LiveRoute::MissingRiotKey
            }
        }
        DataSourceMode::Hybrid => {
            if riot_key_set {
                LiveRoute::UggThenRiot
            } else {
                LiveRoute::Ugg
            }
        }
    }
}

pub fn route_builds(_mode: DataSourceMode) -> BuildRoute {
    BuildRoute::Ugg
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
}

/// Routes profile, build, and live-game reads and keeps both result sets inside a fixed RAM budget.
pub struct HybridProvider {
    ugg: UggProvider,
    riot: RwLock<Option<RiotApiProvider>>,
    mode: RwLock<DataSourceMode>,
    champions: Arc<RwLock<ChampionCatalog>>,
    client: reqwest::Client,
    profile_cache: Mutex<BoundedTtlCache<PlayerProfile>>,
    build_cache: Mutex<BoundedTtlCache<Vec<ChampionBuild>>>,
}

impl HybridProvider {
    pub fn new(champions: Arc<RwLock<ChampionCatalog>>) -> Self {
        let client = build_http_client();
        Self {
            ugg: UggProvider::with_client(client.clone(), Arc::clone(&champions)),
            riot: RwLock::new(None),
            mode: RwLock::new(DataSourceMode::Hybrid),
            champions,
            client,
            profile_cache: Mutex::new(BoundedTtlCache::new(
                MAX_CACHED_PROFILES,
                CACHE_TTL.as_millis() as u64,
            )),
            build_cache: Mutex::new(BoundedTtlCache::new(
                MAX_CACHED_BUILDS,
                CACHE_TTL.as_millis() as u64,
            )),
        }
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

    fn riot(&self) -> Option<RiotApiProvider> {
        self.riot
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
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

fn build_cache_key(
    champion_id: u32,
    role: Role,
    queue: QueueType,
    opponent_champion_id: Option<u32>,
    rank_bucket: u8,
) -> String {
    format!(
        "{champion_id}|{}|{}|{}|{rank_bucket}",
        role.ugg_int(),
        queue.queue_id(),
        opponent_champion_id.unwrap_or(0)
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
        let key = profile_cache_key(route, game, riot_id);
        if let Some(hit) = cache_lock(&self.profile_cache).get(&key, now_ms()) {
            return Ok(hit);
        }

        let profile = match route {
            ProfileRoute::Ugg => self.ugg.fetch_profile(riot_id, game).await?,
            ProfileRoute::Riot => {
                riot.ok_or_else(|| anyhow::anyhow!(MISSING_RIOT_KEY))?
                    .fetch_profile(riot_id, game)
                    .await?
            }
            ProfileRoute::RiotThenUgg => match riot
                .ok_or_else(|| anyhow::anyhow!(MISSING_RIOT_KEY))?
                .fetch_profile(riot_id, game)
                .await
            {
                Ok(profile) => profile,
                Err(error) => {
                    tracing::warn!(error = %error, "riot profile failed; falling back to u.gg");
                    self.ugg.fetch_profile(riot_id, game).await?
                }
            },
            ProfileRoute::MissingRiotKey => anyhow::bail!(MISSING_RIOT_KEY),
        };
        cache_lock(&self.profile_cache).insert(key, profile.clone(), now_ms());
        Ok(profile)
    }

    async fn fetch_live_scouting(&self, riot_id: &RiotId) -> Result<Option<LiveGameScouting>> {
        let riot = self.riot();
        match route_live(self.data_source_mode(), riot.is_some()) {
            LiveRoute::MissingRiotKey => anyhow::bail!(MISSING_RIOT_KEY),
            LiveRoute::Ugg => self.ugg.fetch_live_scouting(riot_id).await,
            LiveRoute::Riot => {
                riot.ok_or_else(|| anyhow::anyhow!(MISSING_RIOT_KEY))?
                    .fetch_live_scouting(riot_id)
                    .await
            }
            LiveRoute::UggThenRiot => match self.ugg.fetch_live_scouting(riot_id).await {
                Ok(game) => Ok(game),
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        "u.gg live scouting failed; falling back to riot spectator"
                    );
                    match riot {
                        Some(riot) => riot.fetch_live_scouting(riot_id).await,
                        None => Err(error),
                    }
                }
            },
        }
    }

    async fn search_suggestions(&self, query: &str, region: Region) -> Result<Vec<RiotId>> {
        let riot = self.riot();
        match route_profile(self.data_source_mode(), riot.is_some()) {
            ProfileRoute::MissingRiotKey => anyhow::bail!(MISSING_RIOT_KEY),
            ProfileRoute::Ugg => self.ugg.search_suggestions(query, region).await,
            ProfileRoute::Riot => {
                riot.ok_or_else(|| anyhow::anyhow!(MISSING_RIOT_KEY))?
                    .search_suggestions(query, region)
                    .await
            }
            ProfileRoute::RiotThenUgg => {
                if RiotId::parse(query, region).is_some()
                    && let Some(riot) = riot.as_ref()
                {
                    match riot.search_suggestions(query, region).await {
                        Ok(found) if !found.is_empty() => return Ok(found),
                        Ok(_) => {}
                        Err(error) => {
                            tracing::warn!(error = %error, "riot account lookup failed; falling back to u.gg suggestions");
                        }
                    }
                }
                self.ugg.search_suggestions(query, region).await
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
        let key = build_cache_key(champion_id, role, queue, opponent_champion_id, rank_bucket);
        if let Some(hit) = cache_lock(&self.build_cache).get(&key, now_ms()) {
            return Ok(hit);
        }
        let builds = self
            .ugg
            .fetch_builds(champion_id, role, queue, opponent_champion_id, rank_bucket)
            .await?;
        cache_lock(&self.build_cache).insert(key, builds.clone(), now_ms());
        Ok(builds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yumyum_core::ProfileProvider;

    #[test]
    fn routes_profiles_builds_and_live_games() {
        assert_eq!(
            route_profile(DataSourceMode::Hybrid, false),
            ProfileRoute::Ugg
        );
        assert_eq!(
            route_profile(DataSourceMode::Hybrid, true),
            ProfileRoute::RiotThenUgg
        );
        assert_eq!(
            route_profile(DataSourceMode::UggPublicOnly, true),
            ProfileRoute::Ugg
        );
        assert_eq!(
            route_profile(DataSourceMode::RiotOfficialOnly, true),
            ProfileRoute::Riot
        );
        assert_eq!(
            route_profile(DataSourceMode::RiotOfficialOnly, false),
            ProfileRoute::MissingRiotKey
        );

        assert_eq!(
            route_live(DataSourceMode::Hybrid, true),
            LiveRoute::UggThenRiot
        );
        assert_eq!(route_live(DataSourceMode::Hybrid, false), LiveRoute::Ugg);
        assert_eq!(
            route_live(DataSourceMode::UggPublicOnly, true),
            LiveRoute::Ugg
        );
        assert_eq!(
            route_live(DataSourceMode::RiotOfficialOnly, true),
            LiveRoute::Riot
        );
        assert_eq!(
            route_live(DataSourceMode::RiotOfficialOnly, false),
            LiveRoute::MissingRiotKey
        );

        assert_eq!(route_builds(DataSourceMode::Hybrid), BuildRoute::Ugg);
        assert_eq!(route_builds(DataSourceMode::UggPublicOnly), BuildRoute::Ugg);
        assert_eq!(
            route_builds(DataSourceMode::RiotOfficialOnly),
            BuildRoute::Ugg
        );

        let provider = HybridProvider::new(Arc::new(RwLock::new(ChampionCatalog::default())));
        assert!(!provider.riot_key_set());
        assert_eq!(provider.data_source_mode(), DataSourceMode::Hybrid);
        provider.set_riot_api_key(Some("  rgapi-test  ".into()));
        assert!(provider.riot_key_set());
        provider.set_riot_api_key(Some("   ".into()));
        assert!(!provider.riot_key_set());
        provider.set_data_source_mode(DataSourceMode::UggPublicOnly);
        assert_eq!(provider.data_source_mode(), DataSourceMode::UggPublicOnly);
        assert_eq!(
            cache_lock(&provider.profile_cache).capacity(),
            MAX_CACHED_PROFILES
        );
        assert_eq!(
            cache_lock(&provider.build_cache).capacity(),
            MAX_CACHED_BUILDS
        );
        assert_eq!(
            cache_lock(&provider.profile_cache).ttl_ms(),
            CACHE_TTL.as_millis() as u64
        );
    }

    #[test]
    fn evicts_oldest_entries_and_expires_ttl() {
        let ttl = CACHE_TTL.as_millis() as u64;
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
        let message = error.to_string();
        assert!(
            message.to_ascii_lowercase().contains("api key"),
            "{message}"
        );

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
}
