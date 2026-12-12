//! Client for `yumyum-server` and for static analytics snapshots.
//!
//! Live calls go to `api_url` (`/v1/profiles`, `/v1/matches`, `/v1/live`,
//! `/v1/search`, `/v1/meta`, `/v1/builds`, `/v1/matchups`). Builds, meta, and
//! matchups fall back to gzip snapshots under `analytics_base_url` when the API
//! is unset or the request fails. Conditional GET reuses the last body when the
//! server answers `304 Not Modified`.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use rustc_hash::FxHashMap;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex as AsyncMutex, RwLock as AsyncRwLock};
use yumyum_core::{
    BuildProvider, BuildsSnapshot, ChampionBuild, ChampionMatchupIntel, DraftMetaTable, GameId,
    LiveGameScouting, MatchDetail, MatchupsSnapshot, MetaSnapshot, PlayerProfile, ProfileProvider,
    QueueType, RankBucket, Region, RiotId, Role,
};

/// Profiles, live games, and matches need the HTTP API. Static files cannot serve them.
pub(crate) const MISSING_YUMYUM_API: &str = "YumYum API URL is not set. Add it in Settings to load profiles, live games, and matches. YumYum API mode does not call OP.GG.";

/// Builds, meta, and matchups can come from the API or from an Analytics CDN.
pub(crate) const MISSING_YUMYUM_BUILDS: &str = "YumYum API is not configured. Set a YumYum API URL or an Analytics CDN URL in Settings. YumYum API mode does not call OP.GG.";

const ETAG_CACHE_CAP: usize = 128;
const SNAPSHOT_TTL: Duration = Duration::from_secs(15 * 60);

/// One conditional-GET entry. The key is the full URL, including the query string.
struct BoundedEtagCache {
    cap: usize,
    map: FxHashMap<String, (String, Vec<u8>)>,
    order: VecDeque<String>,
}

impl BoundedEtagCache {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            map: FxHashMap::default(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, url: &str) -> Option<(String, Vec<u8>)> {
        self.map.get(url).cloned()
    }

    fn insert(&mut self, url: String, etag: String, body: Vec<u8>) {
        if self.map.contains_key(&url) {
            self.order.retain(|existing| existing != &url);
            self.order.push_back(url.clone());
            self.map.insert(url, (etag, body));
            return;
        }
        while self.map.len() >= self.cap {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.map.remove(&oldest);
        }
        self.order.push_back(url.clone());
        self.map.insert(url, (etag, body));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

struct RawResponse {
    status: reqwest::StatusCode,
    bytes: Vec<u8>,
}

/// Indexes borrow the snapshot, so the cache owns the snapshot and builds the index at lookup.
struct SnapshotSlot<T> {
    value: T,
    fetched_at: Instant,
}

struct SnapshotCache {
    meta: Option<SnapshotSlot<MetaSnapshot>>,
    builds: Option<SnapshotSlot<BuildsSnapshot>>,
    matchups: Option<SnapshotSlot<MatchupsSnapshot>>,
}

impl SnapshotCache {
    fn empty() -> Self {
        Self {
            meta: None,
            builds: None,
            matchups: None,
        }
    }
}

#[derive(Clone, Copy)]
enum SnapshotKind {
    Meta,
    Builds,
    Matchups,
}

enum Downloaded {
    Meta(MetaSnapshot),
    Builds(BuildsSnapshot),
    Matchups(MatchupsSnapshot),
}

/// Reads YumYum's own API and, for analytics, a static `.json.gz` CDN.
pub struct YumyumApiProvider {
    client: reqwest::Client,
    api_url: Option<String>,
    api_token: Option<String>,
    analytics_base_url: Option<String>,
    etag_cache: Mutex<BoundedEtagCache>,
    snapshots: AsyncRwLock<SnapshotCache>,
    snapshot_load: AsyncMutex<()>,
}

impl YumyumApiProvider {
    pub fn new(
        client: reqwest::Client,
        api_url: Option<String>,
        api_token: Option<String>,
        analytics_base_url: Option<String>,
    ) -> Self {
        Self {
            client,
            api_url: normalize_base(api_url),
            api_token: normalize_token(api_token),
            analytics_base_url: normalize_base(analytics_base_url),
            etag_cache: Mutex::new(BoundedEtagCache::new(ETAG_CACHE_CAP)),
            snapshots: AsyncRwLock::new(SnapshotCache::empty()),
            snapshot_load: AsyncMutex::new(()),
        }
    }

    pub fn api_configured(&self) -> bool {
        self.api_url.is_some()
    }

    pub fn analytics_configured(&self) -> bool {
        self.analytics_base_url.is_some()
    }

    pub async fn fetch_profile_with_refresh(
        &self,
        riot_id: &RiotId,
        game: GameId,
        refresh: bool,
    ) -> Result<PlayerProfile> {
        let url = self.profile_url(riot_id, game, refresh)?;
        self.get_json(&url, "profile").await
    }

    pub async fn fetch_match_detail(
        &self,
        riot_id: &RiotId,
        match_id: &str,
    ) -> Result<MatchDetail> {
        let url = self.api(&format!(
            "/v1/matches/{}/{}",
            riot_id.region.platform_id(),
            enc(match_id)
        ))?;
        self.get_json(&url, "match detail").await
    }

    pub async fn fetch_draft_meta(
        &self,
        queue: QueueType,
        rank_bucket: u8,
    ) -> Result<DraftMetaTable> {
        let analytics_ready = self.analytics_configured();
        let live = if self.api_configured() {
            Some(self.fetch_meta_api(queue, rank_bucket).await)
        } else {
            None
        };
        finish_snapshot(
            analytics_ready,
            live,
            self.fetch_meta_static(queue, rank_bucket),
        )
        .await
    }

    pub async fn fetch_draft_matchup_intel(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: u8,
    ) -> Result<ChampionMatchupIntel> {
        let analytics_ready = self.analytics_configured();
        let live = if self.api_configured() {
            Some(
                self.fetch_matchup_api(champion_id, role, queue, rank_bucket)
                    .await,
            )
        } else {
            None
        };
        finish_snapshot(
            analytics_ready,
            live,
            self.fetch_matchup_static(champion_id, role, queue, rank_bucket),
        )
        .await
    }

    async fn fetch_builds_routed(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>> {
        let analytics_ready = self.analytics_configured();
        let live = if self.api_configured() {
            Some(
                self.fetch_builds_api(champion_id, role, queue, opponent_champion_id, rank_bucket)
                    .await,
            )
        } else {
            None
        };
        finish_snapshot(
            analytics_ready,
            live,
            self.fetch_builds_static(champion_id, role, queue, opponent_champion_id, rank_bucket),
        )
        .await
    }

    async fn fetch_meta_api(&self, queue: QueueType, rank_bucket: u8) -> Result<DraftMetaTable> {
        let url = self.api(&format!("/v1/meta?{}", meta_query(queue, rank_bucket)))?;
        self.get_json(&url, "meta").await
    }

    async fn fetch_builds_api(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>> {
        let url = self.api(&format!(
            "/v1/builds/{champion_id}?{}",
            builds_query(role, queue, rank_bucket, opponent_champion_id)
        ))?;
        let response = self.request(&url).await?;
        if response.status == reqwest::StatusCode::NOT_MODIFIED || response.status.is_success() {
            return decode_builds(&response.bytes);
        }
        Err(http_error(&url, response.status, &response.bytes))
    }

    async fn fetch_matchup_api(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: u8,
    ) -> Result<ChampionMatchupIntel> {
        let url = self.api(&format!(
            "/v1/matchups/{champion_id}?{}",
            matchup_query(role, queue, rank_bucket)
        ))?;
        self.get_json(&url, "matchup").await
    }

    async fn fetch_meta_static(&self, queue: QueueType, rank_bucket: u8) -> Result<DraftMetaTable> {
        self.ensure(SnapshotKind::Meta).await?;
        let guard = self.snapshots.read().await;
        let slot = guard.meta.as_ref().context(
            "YumYum analytics meta snapshot is not loaded. Check the Analytics CDN URL.",
        )?;
        slot.value
            .to_draft_meta_table(queue, RankBucket::from_u8(rank_bucket))
            .with_context(|| {
                format!(
                    "YumYum analytics has no meta for queue {} rank {}",
                    queue.queue_id(),
                    RankBucket::from_u8(rank_bucket).as_slug()
                )
            })
    }

    async fn fetch_builds_static(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>> {
        self.ensure(SnapshotKind::Builds).await?;
        let guard = self.snapshots.read().await;
        let slot = guard.builds.as_ref().context(
            "YumYum analytics builds snapshot is not loaded. Check the Analytics CDN URL.",
        )?;
        let lookup = slot
            .value
            .index()
            .lookup(
                champion_id,
                role,
                queue,
                RankBucket::from_u8(rank_bucket),
                opponent_champion_id,
            )
            .with_context(|| {
                format!(
                    "YumYum analytics has no build for champion {champion_id} ({}) in queue {} rank {}",
                    role.as_ugg_str(),
                    queue.queue_id(),
                    RankBucket::from_u8(rank_bucket).as_slug()
                )
            })?;
        Ok(lookup.entry.builds.clone())
    }

    async fn fetch_matchup_static(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: u8,
    ) -> Result<ChampionMatchupIntel> {
        self.ensure(SnapshotKind::Matchups).await?;
        let guard = self.snapshots.read().await;
        let slot = guard.matchups.as_ref().context(
            "YumYum analytics matchups snapshot is not loaded. Check the Analytics CDN URL.",
        )?;
        let lookup = slot
            .value
            .index()
            .lookup(champion_id, role, queue, RankBucket::from_u8(rank_bucket))
            .with_context(|| {
                format!(
                    "YumYum analytics has no matchup for champion {champion_id} ({}) in queue {} rank {}",
                    role.as_ugg_str(),
                    queue.queue_id(),
                    RankBucket::from_u8(rank_bucket).as_slug()
                )
            })?;
        Ok(lookup.entry.to_champion_matchup_intel())
    }

    async fn ensure(&self, kind: SnapshotKind) -> Result<()> {
        if self.slot_fresh(kind).await {
            return Ok(());
        }
        let _load = self.snapshot_load.lock().await;
        if self.slot_fresh(kind).await {
            return Ok(());
        }
        let downloaded = match kind {
            SnapshotKind::Meta => self.download_meta().await.map(Downloaded::Meta),
            SnapshotKind::Builds => self.download_builds().await.map(Downloaded::Builds),
            SnapshotKind::Matchups => self.download_matchups().await.map(Downloaded::Matchups),
        };
        match downloaded {
            Ok(item) => {
                let mut guard = self.snapshots.write().await;
                let fetched_at = Instant::now();
                match item {
                    Downloaded::Meta(value) => {
                        guard.meta = Some(SnapshotSlot { value, fetched_at });
                    }
                    Downloaded::Builds(value) => {
                        guard.builds = Some(SnapshotSlot { value, fetched_at });
                    }
                    Downloaded::Matchups(value) => {
                        guard.matchups = Some(SnapshotSlot { value, fetched_at });
                    }
                }
                Ok(())
            }
            Err(err) => {
                let stale = {
                    let guard = self.snapshots.read().await;
                    match kind {
                        SnapshotKind::Meta => guard.meta.is_some(),
                        SnapshotKind::Builds => guard.builds.is_some(),
                        SnapshotKind::Matchups => guard.matchups.is_some(),
                    }
                };
                if stale {
                    tracing::warn!(error = %err, "analytics snapshot refresh failed; using the cached copy");
                    Ok(())
                } else {
                    Err(err)
                }
            }
        }
    }

    async fn slot_fresh(&self, kind: SnapshotKind) -> bool {
        let guard = self.snapshots.read().await;
        let fetched = match kind {
            SnapshotKind::Meta => guard.meta.as_ref().map(|slot| slot.fetched_at),
            SnapshotKind::Builds => guard.builds.as_ref().map(|slot| slot.fetched_at),
            SnapshotKind::Matchups => guard.matchups.as_ref().map(|slot| slot.fetched_at),
        };
        fetched.is_some_and(|at| at.elapsed() < SNAPSHOT_TTL)
    }

    async fn download_meta(&self) -> Result<MetaSnapshot> {
        let bytes = self
            .snapshot_bytes("meta.json.gz", "meta-latest.json.gz")
            .await?;
        MetaSnapshot::from_bytes(&bytes).context("YumYum analytics meta snapshot")
    }

    async fn download_builds(&self) -> Result<BuildsSnapshot> {
        let bytes = self
            .snapshot_bytes("builds.json.gz", "builds-latest.json.gz")
            .await?;
        BuildsSnapshot::from_bytes(&bytes).context("YumYum analytics builds snapshot")
    }

    async fn download_matchups(&self) -> Result<MatchupsSnapshot> {
        let bytes = self
            .snapshot_bytes("matchups.json.gz", "matchups-latest.json.gz")
            .await?;
        MatchupsSnapshot::from_bytes(&bytes).context("YumYum analytics matchups snapshot")
    }

    async fn snapshot_bytes(&self, primary: &str, fallback: &str) -> Result<Vec<u8>> {
        match self.fetch_analytics_file(primary).await {
            Ok(bytes) => Ok(bytes),
            Err(primary_err) => match self.fetch_analytics_file(fallback).await {
                Ok(bytes) => Ok(bytes),
                Err(fallback_err) => bail!(
                    "YumYum analytics {primary} failed ({primary_err}); {fallback} failed ({fallback_err})"
                ),
            },
        }
    }

    async fn fetch_analytics_file(&self, name: &str) -> Result<Vec<u8>> {
        let Some(base) = self.analytics_base_url.as_deref() else {
            bail!(MISSING_YUMYUM_BUILDS);
        };
        let url = format!("{base}/{name}");
        let response = self.request(&url).await?;
        if response.status == reqwest::StatusCode::NOT_MODIFIED || response.status.is_success() {
            if response.bytes.is_empty() {
                bail!("YumYum analytics file {name} was empty");
            }
            return Ok(response.bytes);
        }
        if response.status == reqwest::StatusCode::NOT_FOUND {
            bail!("YumYum analytics file {name} was not found");
        }
        Err(http_error(&url, response.status, &response.bytes))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str, what: &str) -> Result<T> {
        let response = self.request(url).await?;
        if response.status == reqwest::StatusCode::NOT_MODIFIED || response.status.is_success() {
            return decode_json(&response.bytes, what);
        }
        Err(http_error(url, response.status, &response.bytes))
    }

    async fn request(&self, url: &str) -> Result<RawResponse> {
        let cached = cache_lock(&self.etag_cache).get(url);
        let token = self.token_for(url).map(str::to_string);
        let mut builder = self.client.get(url);
        if let Some(token) = token.as_deref() {
            builder = builder.bearer_auth(token).header("X-YumYum-Token", token);
        }
        if let Some((etag, _)) = &cached {
            builder = builder.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let response = builder
            .send()
            .await
            .with_context(|| format!("YumYum request failed for {url}"))?;
        let status = response.status();
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response
            .bytes()
            .await
            .with_context(|| format!("YumYum response body for {url}"))?
            .to_vec();
        if status == reqwest::StatusCode::NOT_MODIFIED {
            let Some((_, cached_bytes)) = cached else {
                bail!("YumYum API returned 304 for {url} without a cached response");
            };
            return Ok(RawResponse {
                status,
                bytes: cached_bytes,
            });
        }
        if status.is_success()
            && let Some(etag) = etag
        {
            cache_lock(&self.etag_cache).insert(url.to_string(), etag, bytes.clone());
        }
        Ok(RawResponse { status, bytes })
    }

    fn token_for(&self, url: &str) -> Option<&str> {
        let token = self.api_token.as_deref()?;
        let base = self.api_url.as_deref()?;
        url.starts_with(base).then_some(token)
    }

    fn profile_url(&self, riot_id: &RiotId, game: GameId, refresh: bool) -> Result<String> {
        let refresh = if refresh { "true" } else { "false" };
        self.api(&format!(
            "/v1/profiles/{}/{}/{}?game={}&refresh={refresh}",
            riot_id.region.platform_id(),
            enc(&riot_id.game_name),
            enc(&riot_id.tag_line),
            game.as_str()
        ))
    }

    fn api(&self, path_and_query: &str) -> Result<String> {
        let base = self.api_url.as_deref().context(MISSING_YUMYUM_API)?;
        Ok(format!("{base}{path_and_query}"))
    }
}

async fn finish_snapshot<T>(
    analytics_ready: bool,
    live: Option<Result<T>>,
    snapshot: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    match live {
        Some(Ok(value)) => Ok(value),
        Some(Err(err)) if analytics_ready => {
            tracing::warn!(error = %err, "yumyum api failed; trying analytics snapshot");
            snapshot.await
        }
        Some(Err(err)) => Err(err),
        None if analytics_ready => snapshot.await,
        None => bail!(MISSING_YUMYUM_BUILDS),
    }
}

fn cache_lock(mutex: &Mutex<BoundedEtagCache>) -> std::sync::MutexGuard<'_, BoundedEtagCache> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn normalize_base(value: Option<String>) -> Option<String> {
    let raw = value?;
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn normalize_token(value: Option<String>) -> Option<String> {
    let raw = value?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn enc(value: &str) -> String {
    urlencoding::encode(value.trim()).into_owned()
}

fn meta_query(queue: QueueType, rank_bucket: u8) -> String {
    format!(
        "queue={}&rank={}&rich=false",
        queue.queue_id(),
        RankBucket::from_u8(rank_bucket).as_slug()
    )
}

fn builds_query(
    role: Role,
    queue: QueueType,
    rank_bucket: u8,
    opponent_champion_id: Option<u32>,
) -> String {
    let mut query = format!(
        "role={}&queue={}&rank={}",
        urlencoding::encode(role.as_ugg_str()),
        queue.queue_id(),
        RankBucket::from_u8(rank_bucket).as_slug()
    );
    if let Some(opponent) = opponent_champion_id.filter(|id| *id != 0) {
        query.push_str(&format!("&opponent={opponent}"));
    }
    query.push_str("&rich=false");
    query
}

fn matchup_query(role: Role, queue: QueueType, rank_bucket: u8) -> String {
    format!(
        "role={}&queue={}&rank={}&rich=false",
        urlencoding::encode(role.as_ugg_str()),
        queue.queue_id(),
        RankBucket::from_u8(rank_bucket).as_slug()
    )
}

fn decode_json<T: DeserializeOwned>(bytes: &[u8], what: &str) -> Result<T> {
    serde_json::from_slice(bytes).with_context(|| format!("decode YumYum {what}"))
}

/// `rich=false` is a `Vec<ChampionBuild>` in the client contract. The server also
/// sends one object for the plain view, and a build entry with a `builds` array when rich.
fn decode_builds(bytes: &[u8]) -> Result<Vec<ChampionBuild>> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).context("YumYum builds response was not JSON")?;
    if value.is_array() {
        return serde_json::from_value(value).context("decode YumYum builds");
    }
    if let Some(builds) = value.get("builds").filter(|item| item.is_array()) {
        return serde_json::from_value(builds.clone()).context("decode YumYum builds");
    }
    let one: ChampionBuild = serde_json::from_value(value).context("decode YumYum build")?;
    Ok(vec![one])
}

fn http_error(url: &str, status: reqwest::StatusCode, bytes: &[u8]) -> anyhow::Error {
    let body: String = String::from_utf8_lossy(bytes).chars().take(180).collect();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        anyhow!(
            "YumYum API rejected the token (401) for {url}. Check the API token in Settings. {body}"
        )
    } else {
        anyhow!("YumYum API {url} returned {status}: {body}")
    }
}

#[derive(serde::Deserialize)]
struct SearchHit {
    game_name: String,
    tag_line: String,
    region: String,
}

fn decode_search(bytes: &[u8]) -> Result<Vec<RiotId>> {
    let hits: Vec<SearchHit> = decode_json(bytes, "search")?;
    Ok(hits
        .into_iter()
        .filter_map(|hit| {
            let name = hit.game_name.trim();
            let tag = hit.tag_line.trim();
            if name.is_empty() || tag.is_empty() {
                None
            } else {
                Some(RiotId::new(name, tag, Region::normalize(&hit.region)))
            }
        })
        .collect())
}

#[async_trait]
impl ProfileProvider for YumyumApiProvider {
    fn name(&self) -> &'static str {
        "yumyum-api"
    }

    async fn fetch_profile(&self, riot_id: &RiotId, game: GameId) -> Result<PlayerProfile> {
        self.fetch_profile_with_refresh(riot_id, game, false).await
    }

    async fn fetch_live_scouting(&self, riot_id: &RiotId) -> Result<Option<LiveGameScouting>> {
        let url = self.api(&format!(
            "/v1/live/{}/{}/{}",
            riot_id.region.platform_id(),
            enc(&riot_id.game_name),
            enc(&riot_id.tag_line)
        ))?;
        let response = self.request(&url).await?;
        if response.status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if response.status == reqwest::StatusCode::NOT_MODIFIED || response.status.is_success() {
            return Ok(Some(decode_json(&response.bytes, "live game")?));
        }
        Err(http_error(&url, response.status, &response.bytes))
    }

    async fn search_suggestions(&self, query: &str, region: Region) -> Result<Vec<RiotId>> {
        let url = self.api(&format!(
            "/v1/search?region={}&q={}&limit=10",
            region.platform_id(),
            urlencoding::encode(query)
        ))?;
        let response = self.request(&url).await?;
        if response.status == reqwest::StatusCode::NOT_MODIFIED || response.status.is_success() {
            return decode_search(&response.bytes);
        }
        Err(http_error(&url, response.status, &response.bytes))
    }
}

#[async_trait]
impl BuildProvider for YumyumApiProvider {
    fn name(&self) -> &'static str {
        "yumyum-api"
    }

    async fn fetch_builds(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>> {
        self.fetch_builds_routed(champion_id, role, queue, opponent_champion_id, rank_bucket)
            .await
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::future::Future;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub(crate) struct ApiReply {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl ApiReply {
        pub(crate) fn json_bytes(body: Vec<u8>) -> Self {
            Self {
                status: 200,
                headers: Vec::new(),
                body,
            }
        }

        pub(crate) fn text(status: u16, body: impl AsRef<[u8]>) -> Self {
            Self {
                status,
                headers: Vec::new(),
                body: body.as_ref().to_vec(),
            }
        }

        pub(crate) fn with_headers(mut self, headers: Vec<(String, String)>) -> Self {
            self.headers = headers;
            self
        }
    }

    pub(crate) struct TestApi {
        pub url: String,
        pub hits: Arc<AtomicUsize>,
        pub requests: Arc<Mutex<Vec<String>>>,
    }

    pub(crate) async fn spawn_test_api<F, Fut>(handler: F) -> TestApi
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiReply> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let hits_task = Arc::clone(&hits);
        let requests_task = Arc::clone(&requests);
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hits_task = Arc::clone(&hits_task);
                let requests_task = Arc::clone(&requests_task);
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let Ok(request) = read_http_request(&mut socket).await else {
                        return;
                    };
                    hits_task.fetch_add(1, Ordering::SeqCst);
                    requests_task
                        .lock()
                        .unwrap_or_else(|err| err.into_inner())
                        .push(request.clone());
                    let reply = handler(request).await;
                    let _ = socket.write_all(&encode_reply(&reply)).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        TestApi {
            url: format!("http://{addr}"),
            hits,
            requests,
        }
    }

    pub(crate) fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
        request.split("\r\n").find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    pub(crate) fn request_path(request: &str) -> &str {
        request.split_whitespace().nth(1).unwrap_or("")
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> Result<String, ()> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        for _ in 0..64 {
            if request_complete(&buf) {
                return Ok(String::from_utf8_lossy(&buf).into_owned());
            }
            let n = socket.read(&mut tmp).await.map_err(|_| ())?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.len() > 1_000_000 {
                return Err(());
            }
        }
        if request_complete(&buf) {
            Ok(String::from_utf8_lossy(&buf).into_owned())
        } else {
            Err(())
        }
    }

    fn request_complete(buf: &[u8]) -> bool {
        let Some(split) = find_subsequence(buf, b"\r\n\r\n") else {
            return false;
        };
        let headers = String::from_utf8_lossy(&buf[..split]);
        let mut length = 0usize;
        for line in headers.split("\r\n") {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        buf.len() >= split + 4 + length
    }

    fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn encode_reply(reply: &ApiReply) -> Vec<u8> {
        let reason = match reply.status {
            200 => "OK",
            304 => "Not Modified",
            401 => "Unauthorized",
            404 => "Not Found",
            500 => "Internal Server Error",
            _ => "Error",
        };
        let mut out = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
            reply.status,
            reply.body.len()
        )
        .into_bytes();
        let has_type = reply
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
        if !has_type && reply.status != 304 {
            out.extend_from_slice(b"Content-Type: application/json\r\n");
        }
        for (name, value) in &reply.headers {
            out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(&reply.body);
        out
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use yumyum_core::{
        ANALYTICS_SCHEMA_VERSION, BuildDamageStyle, BuildEntry, BuildQualityMeta, BuildsSnapshot,
        DamageType, DraftCounterEntry, DraftMetaTable, GameId, LaneMetaChampion, LiveGameScouting,
        MatchDetail, MatchupsSnapshot, MetaBucketSlice, MetaSnapshot, PlayerProfile, QueueType,
        RankBucket, Region, RichCounterEntry, RichLaneMetaChampion, RichMatchupEntry, RiotId, Role,
        TeamObjectives,
    };

    use super::test_support::{ApiReply, header, request_path, spawn_test_api};
    use super::{
        BoundedEtagCache, ETAG_CACHE_CAP, MISSING_YUMYUM_API, YumyumApiProvider, decode_builds,
    };
    use crate::util::build_http_client;
    use yumyum_core::{BuildProvider, ProfileProvider};

    #[test]
    fn normalizes_urls_and_caps_the_etag_cache() {
        let provider = YumyumApiProvider::new(
            build_http_client(),
            Some(" http://127.0.0.1:9/ ".into()),
            Some("  tok  ".into()),
            Some(" https://cdn.example/analytics/ ".into()),
        );
        assert_eq!(provider.api_url.as_deref(), Some("http://127.0.0.1:9"));
        assert_eq!(provider.api_token.as_deref(), Some("tok"));
        assert_eq!(
            provider.analytics_base_url.as_deref(),
            Some("https://cdn.example/analytics")
        );
        assert!(provider.api_configured());
        assert!(provider.analytics_configured());

        let cleared = YumyumApiProvider::new(
            build_http_client(),
            Some("   ".into()),
            Some(" ".into()),
            None,
        );
        assert!(!cleared.api_configured());
        assert!(!cleared.analytics_configured());

        let mut cache = BoundedEtagCache::new(ETAG_CACHE_CAP);
        for index in 0..ETAG_CACHE_CAP {
            cache.insert(format!("u{index}"), format!("e{index}"), vec![index as u8]);
        }
        assert_eq!(cache.len(), ETAG_CACHE_CAP);
        cache.insert("extra".into(), "e".into(), vec![9]);
        assert_eq!(cache.len(), ETAG_CACHE_CAP);
        assert!(cache.get("u0").is_none());
        assert_eq!(cache.get("extra").unwrap().1, vec![9]);
        cache.insert("extra".into(), "e2".into(), vec![8]);
        assert_eq!(cache.len(), ETAG_CACHE_CAP);
        assert_eq!(cache.get("extra").unwrap().0, "e2");
    }

    #[test]
    fn decode_builds_accepts_a_list_a_single_object_or_a_rich_entry() {
        let build = sample_build("general", None);
        let list = serde_json::to_vec(&vec![build.clone()]).unwrap();
        assert_eq!(decode_builds(&list).unwrap()[0].label, "general");

        let one = serde_json::to_vec(&build).unwrap();
        assert_eq!(decode_builds(&one).unwrap()[0].label, "general");

        let rich = serde_json::json!({
            "schema_version": 1,
            "builds": [build],
            "metadata": { "sample_matches": 40 }
        });
        let encoded = serde_json::to_vec(&rich).unwrap();
        assert_eq!(decode_builds(&encoded).unwrap()[0].label, "general");
    }

    #[tokio::test]
    async fn live_api_covers_profile_refresh_match_live_search_meta_builds_matchups_etag_and_token()
    {
        let profile_cold = serde_json::to_vec(&sample_profile(7)).unwrap();
        let profile_refresh = serde_json::to_vec(&sample_profile(8)).unwrap();
        let detail = serde_json::to_vec(&sample_detail("EUW1_99")).unwrap();
        let live = serde_json::to_vec(&LiveGameScouting {
            queue: QueueType::RankedSolo,
            game_length_secs: 90,
            team_order: Vec::new(),
            team_chaos: Vec::new(),
        })
        .unwrap();
        let meta = serde_json::to_vec(&sample_meta_table("Ahri")).unwrap();
        let general = serde_json::to_vec(&vec![sample_build("general", None)]).unwrap();
        let versus = serde_json::to_vec(&vec![sample_build("vs-238", Some(238))]).unwrap();
        let intel = serde_json::to_vec(&sample_intel("Zed")).unwrap();
        let search = serde_json::json!([{
            "game_name": "Hide on bush",
            "tag_line": "KR1",
            "region": "kr",
            "puuid": "puuid-1"
        }]);
        let search_bytes = serde_json::to_vec(&search).unwrap();

        let api = spawn_test_api(move |request: String| {
            let profile_cold = profile_cold.clone();
            let profile_refresh = profile_refresh.clone();
            let detail = detail.clone();
            let live = live.clone();
            let meta = meta.clone();
            let general = general.clone();
            let versus = versus.clone();
            let intel = intel.clone();
            let search_bytes = search_bytes.clone();
            async move {
                let allowed = header(&request, "authorization") == Some("Bearer secret-token")
                    && header(&request, "x-yumyum-token") == Some("secret-token");
                if !allowed {
                    return ApiReply::text(401, r#"{"error":"client token required"}"#);
                }
                let path = request_path(&request);
                if path.contains("/v1/profiles/") {
                    if header(&request, "if-none-match") == Some("\"profile-v1\"") {
                        return ApiReply::text(304, Vec::<u8>::new())
                            .with_headers(vec![("etag".into(), "\"profile-v1\"".into())]);
                    }
                    let body = if path.contains("refresh=true") {
                        profile_refresh
                    } else {
                        profile_cold
                    };
                    return ApiReply::json_bytes(body).with_headers(vec![
                        ("etag".into(), "\"profile-v1\"".into()),
                        ("content-type".into(), "application/json".into()),
                    ]);
                }
                if path.contains("/v1/matches/") {
                    return ApiReply::json_bytes(detail);
                }
                if path.contains("/v1/live/") {
                    if path.to_ascii_lowercase().contains("/offline/") {
                        return ApiReply::text(404, r#"{"error":"not in game"}"#);
                    }
                    return ApiReply::json_bytes(live);
                }
                if path.contains("/v1/search") {
                    return ApiReply::json_bytes(search_bytes);
                }
                if path.contains("/v1/meta") {
                    return ApiReply::json_bytes(meta);
                }
                if path.contains("/v1/builds/") {
                    if path.contains("opponent=238") {
                        return ApiReply::json_bytes(versus);
                    }
                    return ApiReply::json_bytes(general);
                }
                if path.contains("/v1/matchups/") {
                    return ApiReply::json_bytes(intel);
                }
                ApiReply::text(404, r#"{"error":"missing"}"#)
            }
        })
        .await;

        let provider = YumyumApiProvider::new(
            build_http_client(),
            Some(format!("{}/", api.url)),
            Some(" secret-token ".into()),
            None,
        );
        let player = RiotId::new("Player", "EUW", Region::Euw1);
        let first = provider.fetch_profile(&player, GameId::Lol).await.unwrap();
        assert_eq!(first.summoner_level, 7);
        assert_eq!(first.source_label, "YumYum");
        let second = provider.fetch_profile(&player, GameId::Lol).await.unwrap();
        assert_eq!(second.summoner_level, 7);
        let refreshed = provider
            .fetch_profile_with_refresh(&player, GameId::Lol, true)
            .await
            .unwrap();
        assert_eq!(refreshed.summoner_level, 8);

        let detail = provider
            .fetch_match_detail(&player, "EUW1_99")
            .await
            .unwrap();
        assert_eq!(detail.match_id, "EUW1_99");
        let scouting = provider.fetch_live_scouting(&player).await.unwrap();
        assert_eq!(scouting.unwrap().game_length_secs, 90);
        let absent = provider
            .fetch_live_scouting(&RiotId::new("Offline", "EUW", Region::Euw1))
            .await
            .unwrap();
        assert!(absent.is_none());

        let found = provider
            .search_suggestions("Hide", Region::Kr)
            .await
            .unwrap();
        assert_eq!(found[0].game_name, "Hide on bush");
        assert_eq!(found[0].region, Region::Kr);

        let table = provider
            .fetch_draft_meta(QueueType::RankedSolo, 17)
            .await
            .unwrap();
        assert_eq!(table.lanes[0].champion_name, "Ahri");
        let versus = provider
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, Some(238), 17)
            .await
            .unwrap();
        assert_eq!(versus[0].label, "vs-238");
        let general = provider
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 17)
            .await
            .unwrap();
        assert_eq!(general[0].label, "general");
        let intel = provider
            .fetch_draft_matchup_intel(103, Role::Mid, QueueType::RankedSolo, 17)
            .await
            .unwrap();
        assert_eq!(intel.weak_counters[0].champion_name, "Zed");

        let requests = api.requests.lock().unwrap().clone();
        assert!(requests.iter().all(|request| {
            header(request, "authorization") == Some("Bearer secret-token")
                && header(request, "x-yumyum-token") == Some("secret-token")
        }));
        let profiles: Vec<_> = requests
            .iter()
            .filter(|request| request_path(request).contains("/v1/profiles/"))
            .collect();
        assert!(profiles.len() >= 3);
        assert!(profiles[0].contains("/v1/profiles/euw1/Player/EUW"));
        assert!(profiles[0].contains("game=lol"));
        assert!(profiles[0].contains("refresh=false"));
        assert!(header(profiles[0], "if-none-match").is_none());
        assert_eq!(header(profiles[1], "if-none-match"), Some("\"profile-v1\""));
        assert!(request_path(profiles[2]).contains("refresh=true"));
        assert!(requests.iter().any(|request| {
            let path = request_path(request);
            path.contains("/v1/builds/103")
                && path.contains("opponent=238")
                && path.contains("role=mid")
                && path.contains("queue=420")
                && path.contains("rank=emerald_plus")
                && path.contains("rich=false")
        }));
        assert!(requests.iter().any(|request| {
            let path = request_path(request);
            path.contains("/v1/search")
                && path.contains("region=kr")
                && path.contains("limit=10")
                && path.contains("q=Hide")
        }));
        assert!(
            requests
                .iter()
                .any(|request| { request_path(request).contains("/v1/matches/euw1/EUW1_99") })
        );
        let missing = YumyumApiProvider::new(build_http_client(), None, None, None);
        let error = missing
            .fetch_profile(&player, GameId::Lol)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(MISSING_YUMYUM_API), "{error}");
    }

    #[tokio::test]
    async fn static_snapshots_rank_fallback_matchup_builds_and_api_failure() {
        let meta = sample_meta_snapshot().to_gzip_bytes().unwrap();
        let builds = sample_builds_snapshot().to_gzip_bytes().unwrap();
        let matchups = sample_matchups_snapshot().to_gzip_bytes().unwrap();
        let meta_body = Arc::new(meta);
        let builds_body = Arc::new(builds);
        let matchups_body = Arc::new(matchups);
        let api = spawn_test_api(move |request: String| {
            let meta_body = Arc::clone(&meta_body);
            let builds_body = Arc::clone(&builds_body);
            let matchups_body = Arc::clone(&matchups_body);
            async move {
                let path = request_path(&request);
                if path.ends_with("/meta.json.gz") {
                    return gzip((*meta_body).clone());
                }
                if path.ends_with("/builds.json.gz") {
                    return gzip((*builds_body).clone());
                }
                if path.ends_with("/matchups.json.gz") {
                    return gzip((*matchups_body).clone());
                }
                if path.starts_with("/v1/") {
                    return ApiReply::text(500, r#"{"error":"upstream down"}"#);
                }
                ApiReply::text(404, r#"{"error":"missing"}"#)
            }
        })
        .await;

        let cdn = YumyumApiProvider::new(
            build_http_client(),
            None,
            None,
            Some(format!("{}/", api.url)),
        );
        let master = cdn
            .fetch_draft_meta(QueueType::RankedSolo, 20)
            .await
            .unwrap();
        assert_eq!(master.lanes[0].champion_name, "Emerald Lane");
        let all = cdn
            .fetch_draft_meta(QueueType::RankedSolo, 8)
            .await
            .unwrap();
        assert_eq!(all.lanes[0].champion_name, "Broad All");
        let emerald = cdn
            .fetch_draft_meta(QueueType::RankedSolo, 17)
            .await
            .unwrap();
        assert_eq!(emerald.lanes[0].champion_name, "Emerald Lane");

        let versus = cdn
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, Some(238), 17)
            .await
            .unwrap();
        assert_eq!(versus[0].label, "vs-238");
        let thin = cdn
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, Some(99), 17)
            .await
            .unwrap();
        assert_eq!(thin[0].label, "general");
        let garen = cdn
            .fetch_builds(266, Role::Top, QueueType::RankedSolo, None, 20)
            .await
            .unwrap();
        assert_eq!(garen[0].label, "garen-all");

        let exact = cdn
            .fetch_draft_matchup_intel(103, Role::Mid, QueueType::RankedSolo, 17)
            .await
            .unwrap();
        assert_eq!(exact.weak_counters[0].champion_name, "Zed");
        let fallback = cdn
            .fetch_draft_matchup_intel(266, Role::Top, QueueType::RankedSolo, 20)
            .await
            .unwrap();
        assert_eq!(fallback.weak_counters[0].champion_name, "Fallback Syndra");

        let profile_error = cdn
            .fetch_profile(&RiotId::new("Player", "EUW", Region::Euw1), GameId::Lol)
            .await
            .unwrap_err()
            .to_string();
        assert!(profile_error.contains("YumYum API URL"), "{profile_error}");

        let both = YumyumApiProvider::new(
            build_http_client(),
            Some(api.url.clone()),
            None,
            Some(api.url.clone()),
        );
        let from_cdn = both
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, Some(238), 17)
            .await
            .unwrap();
        assert_eq!(from_cdn[0].label, "vs-238");
        let requests = api.requests.lock().unwrap().clone();
        assert!(requests.iter().any(|request| {
            request_path(request).contains("/v1/builds/103")
                && request_path(request).contains("opponent=238")
        }));
        assert!(
            requests
                .iter()
                .any(|request| request_path(request).ends_with("/builds.json.gz"))
        );
    }

    #[tokio::test]
    async fn static_meta_falls_back_to_the_latest_filename() {
        let meta = sample_meta_snapshot().to_gzip_bytes().unwrap();
        let meta_body = Arc::new(meta);
        let api = spawn_test_api(move |request: String| {
            let meta_body = Arc::clone(&meta_body);
            async move {
                let path = request_path(&request);
                if path.ends_with("/meta-latest.json.gz") {
                    return gzip((*meta_body).clone());
                }
                ApiReply::text(404, r#"{"error":"missing"}"#)
            }
        })
        .await;
        let provider =
            YumyumApiProvider::new(build_http_client(), None, None, Some(api.url.clone()));
        let table = provider
            .fetch_draft_meta(QueueType::RankedSolo, 17)
            .await
            .unwrap();
        assert_eq!(table.lanes[0].champion_name, "Emerald Lane");
        let requests = api.requests.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|request| request_path(request).ends_with("/meta.json.gz"))
        );
        assert!(
            requests
                .iter()
                .any(|request| request_path(request).ends_with("/meta-latest.json.gz"))
        );
        assert!(api.hits.load(Ordering::SeqCst) >= 2);
    }

    fn gzip(body: Vec<u8>) -> ApiReply {
        ApiReply::json_bytes(body)
            .with_headers(vec![("content-type".into(), "application/gzip".into())])
    }

    fn sample_profile(level: u32) -> PlayerProfile {
        PlayerProfile {
            game_id: GameId::Lol,
            riot_id: RiotId::new("Player", "EUW", Region::Euw1),
            puuid: Some("puuid".into()),
            summoner_level: level,
            profile_icon_id: 1,
            ranks: Vec::new(),
            recent_matches: Vec::new(),
            champion_pool: Vec::new(),
            tags: Vec::new(),
            source_label: "YumYum".into(),
            updated_at_epoch: 1,
        }
    }

    fn sample_detail(match_id: &str) -> MatchDetail {
        MatchDetail {
            match_id: match_id.into(),
            winning_team: 100,
            team_blue: TeamObjectives::default(),
            team_red: TeamObjectives::default(),
            players: Vec::new(),
            primary_style: 0,
            sub_style: 0,
            runes: Vec::new(),
            stat_shards: Vec::new(),
            skill_path: Vec::new(),
            gold_diff_frames: Vec::new(),
            average_tier: None,
            bans_blue: Vec::new(),
            bans_red: Vec::new(),
            op_score_timeline: Vec::new(),
        }
    }

    fn sample_meta_table(name: &str) -> DraftMetaTable {
        DraftMetaTable {
            patch: "15.24.1".into(),
            updated_at_epoch: 1,
            lanes: vec![lane(103, name, Role::Mid)],
        }
    }

    fn lane(id: u32, name: &str, role: Role) -> LaneMetaChampion {
        LaneMetaChampion {
            champion_id: id,
            champion_name: name.into(),
            role,
            win_rate: 0.52,
            pick_rate: 0.08,
            ban_rate: 0.04,
            role_rate: 0.9,
            kda: 2.4,
            play: 400,
            wins: 208,
            tier: 1,
            rank: 1,
            is_rip: false,
        }
    }

    fn sample_intel(counter: &str) -> yumyum_core::ChampionMatchupIntel {
        yumyum_core::ChampionMatchupIntel {
            champion_id: 103,
            role: Role::Mid,
            damage_type: DamageType::Ap,
            weak_counters: vec![DraftCounterEntry {
                champion_id: 238,
                champion_name: counter.into(),
                my_win_rate: 0.48,
                counter_win_rate: 0.52,
                play: 120,
            }],
            strong_counters: Vec::new(),
            synergies: Vec::new(),
        }
    }

    fn sample_build(label: &str, opponent: Option<u32>) -> yumyum_core::ChampionBuild {
        yumyum_core::ChampionBuild {
            champion_id: 103,
            champion_name: "Ahri".into(),
            role: Role::Mid,
            queue: QueueType::RankedSolo,
            opponent_champion_id: opponent,
            style: BuildDamageStyle::Recommended,
            label: label.into(),
            patch: "15.24.1".into(),
            wins: 50,
            matches: 100,
            primary_style_id: 8200,
            sub_style_id: 8100,
            perk_ids: vec![8214],
            stat_shards: vec![5008],
            summoner_spells: [4, 14],
            skill_order: "Q".into(),
            skill_priority: "QWE".into(),
            starting_items: vec![1056],
            core_items: vec![3089],
            fourth_options: Vec::new(),
            fifth_options: Vec::new(),
            sixth_options: Vec::new(),
        }
    }

    fn sample_meta_snapshot() -> MetaSnapshot {
        MetaSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "15.24.1".into(),
            generated_at_epoch: 1,
            matches_analyzed: 900,
            regions: vec!["euw1".into()],
            buckets: vec![
                MetaBucketSlice {
                    queue: QueueType::RankedSolo,
                    rank_bucket: RankBucket::MasterPlus,
                    matches_analyzed: 10,
                    lanes: vec![rich_lane(103, "Thin Master", Role::Mid)],
                },
                MetaBucketSlice {
                    queue: QueueType::RankedSolo,
                    rank_bucket: RankBucket::EmeraldPlus,
                    matches_analyzed: 500,
                    lanes: vec![rich_lane(103, "Emerald Lane", Role::Mid)],
                },
                MetaBucketSlice {
                    queue: QueueType::RankedSolo,
                    rank_bucket: RankBucket::All,
                    matches_analyzed: 800,
                    lanes: vec![rich_lane(103, "Broad All", Role::Mid)],
                },
            ],
        }
    }

    fn rich_lane(id: u32, name: &str, role: Role) -> RichLaneMetaChampion {
        RichLaneMetaChampion {
            champion_id: id,
            champion_name: name.into(),
            role,
            win_rate: 0.52,
            pick_rate: 0.08,
            ban_rate: 0.04,
            role_rate: 0.9,
            kda: 2.4,
            play: 400,
            wins: 208,
            tier: 1,
            rank: 1,
            is_rip: false,
            shrunk_win_rate: 0.51,
            wr_ci_low: 0.48,
            wr_ci_high: 0.55,
            presence: 0.12,
            power_score: 0.2,
            damage_type: DamageType::Ap,
            physical_dmg_share: 0.2,
            magic_dmg_share: 0.7,
            true_dmg_share: 0.1,
            avg_gd15: 40.0,
            avg_csd15: 3.0,
        }
    }

    fn sample_builds_snapshot() -> BuildsSnapshot {
        BuildsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "15.24.1".into(),
            generated_at_epoch: 1,
            matches_analyzed: 1000,
            timeline_matches_analyzed: 0,
            entries: vec![
                build_entry(
                    103,
                    Role::Mid,
                    RankBucket::EmeraldPlus,
                    Some(238),
                    "vs-238",
                    50,
                ),
                build_entry(
                    103,
                    Role::Mid,
                    RankBucket::EmeraldPlus,
                    Some(99),
                    "thin-vs",
                    10,
                ),
                build_entry(
                    103,
                    Role::Mid,
                    RankBucket::EmeraldPlus,
                    None,
                    "general",
                    100,
                ),
                build_entry(266, Role::Top, RankBucket::All, None, "garen-all", 80),
            ],
        }
    }

    fn build_entry(
        champion_id: u32,
        role: Role,
        bucket: RankBucket,
        opponent: Option<u32>,
        label: &str,
        sample: u32,
    ) -> BuildEntry {
        let mut build = sample_build(label, opponent);
        build.champion_id = champion_id;
        build.role = role;
        build.champion_name = if champion_id == 266 {
            "Garen".into()
        } else {
            "Ahri".into()
        };
        BuildEntry {
            champion_id,
            role,
            queue: QueueType::RankedSolo,
            rank_bucket: bucket,
            opponent_champion_id: opponent,
            builds: vec![build],
            metadata: BuildQualityMeta {
                sample_matches: sample,
                timeline_matches: 0,
                shrunk_win_rate: 0.51,
                wr_ci_low: 0.45,
                wr_ci_high: 0.57,
                avg_core_completion_secs: Vec::new(),
                avg_game_duration_secs: 1700,
                fallback_used: None,
            },
        }
    }

    fn sample_matchups_snapshot() -> MatchupsSnapshot {
        MatchupsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "15.24.1".into(),
            generated_at_epoch: 1,
            matches_analyzed: 400,
            entries: vec![
                matchup_entry(103, Role::Mid, RankBucket::EmeraldPlus, "Zed"),
                matchup_entry(266, Role::Top, RankBucket::All, "Fallback Syndra"),
            ],
        }
    }

    fn matchup_entry(
        champion_id: u32,
        role: Role,
        bucket: RankBucket,
        counter: &str,
    ) -> RichMatchupEntry {
        RichMatchupEntry {
            champion_id,
            role,
            queue: QueueType::RankedSolo,
            rank_bucket: bucket,
            damage_type: DamageType::Ap,
            physical_dmg_share: 0.2,
            magic_dmg_share: 0.7,
            true_dmg_share: 0.1,
            weak_counters: vec![RichCounterEntry {
                champion_id: 238,
                champion_name: counter.into(),
                my_win_rate: 0.48,
                counter_win_rate: 0.52,
                delta_win_rate: -0.04,
                wr_ci_low: 0.4,
                wr_ci_high: 0.56,
                play: 80,
                gd15: None,
                csd15: None,
                xpd15: None,
                solo_kill_diff15: None,
            }],
            strong_counters: Vec::new(),
            synergies: Vec::new(),
        }
    }
}
