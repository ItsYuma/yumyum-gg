//! Public U.GG build JSON (`stats2.u.gg`) and profile GraphQL (`https://u.gg/api`).

use crate::util::{
    build_http_client, json_f64, json_i32, json_i64, json_id, json_str, json_u32,
    normalize_duration_secs, normalize_epoch_ms, now_epoch_secs, warn_unexpected,
};
use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use thiserror::Error;
use yumyum_core::{
    BuildDamageStyle, BuildProvider, ChampionBuild, ChampionCatalog, ChampionPoolEntry, GameId,
    ItemOption, LiveGameScouting, LiveScoutingPlayer, MatchParticipant, MatchSummary,
    PlayerProfile, PlayerTag, ProfileProvider, QueueType, RankedEntry, Region, RiotId, Role,
    TagSentiment, derive_local_player_tags,
};

const VERSIONS_URL: &str =
    "https://static.bigbrain.gg/assets/lol/riot_patch_update/prod/ugg/ugg-api-versions.json";
const STATS_ROOT: &str = "https://stats2.u.gg/lol/1.5";
const GRAPHQL_URL: &str = "https://u.gg/api";
const WORLD_REGION: u8 = 12;
const OVERALL_RANK: u8 = 8;
const EMERALD_PLUS_RANK: u8 = 17;
/// Current U.GG season id (S16 / 2026).
const UGG_SEASON_ID: i64 = 26;
const VERSION_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_SELECTED_BUILDS: usize = 4;
const MIN_SAMPLE_GAMES: u32 = 10;

const DAMAGE_STYLES: [BuildDamageStyle; 6] = [
    BuildDamageStyle::Ap,
    BuildDamageStyle::Tank,
    BuildDamageStyle::Ad,
    BuildDamageStyle::Crit,
    BuildDamageStyle::Lethality,
    BuildDamageStyle::Onhit,
];

const PROFILE_QUERY: &str = r#"
query getSummonerProfile($regionId: String!, $riotUserName: String!, $riotTagLine: String!, $seasonId: Int!) {
  fetchProfileRanks(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine, seasonId: $seasonId) {
    rankScores { queueType tier rank lp wins losses promoProgress lastUpdatedAt }
  }
  profileInitSimple(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine) {
    playerInfo { puuidV4 iconId summonerLevel riotUserName riotTagLine }
  }
}
"#;

const MATCHES_QUERY: &str = r#"
query FetchMatchSummaries($regionId: String!, $riotUserName: String!, $riotTagLine: String!, $seasonIds: [Int!]!, $page: Int) {
  fetchPlayerMatchSummaries(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine, seasonIds: $seasonIds, page: $page) {
    matchSummaries {
      matchId win championId kills deaths assists cs jungleCs gold damage visionScore
      killParticipation level items role queueType matchDuration matchCreationTime
      psHardCarry psTeamPlay
      lpInfo { lp }
      teamA { championId role teamId riotUserName riotTagLine }
      teamB { championId role teamId riotUserName riotTagLine }
    }
  }
}
"#;

const STATS_QUERY: &str = r#"
query getPlayerStats($regionId: String!, $riotUserName: String!, $riotTagLine: String!, $seasonId: Int!, $queueType: Int!) {
  jungle: fetchPlayerStatistics(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine, seasonId: $seasonId, role: 1, queueType: $queueType) {
    basicChampionPerformances { championId kills deaths assists cs gold damage wins totalMatches lpAvg }
  }
  support: fetchPlayerStatistics(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine, seasonId: $seasonId, role: 2, queueType: $queueType) {
    basicChampionPerformances { championId kills deaths assists cs gold damage wins totalMatches lpAvg }
  }
  adc: fetchPlayerStatistics(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine, seasonId: $seasonId, role: 3, queueType: $queueType) {
    basicChampionPerformances { championId kills deaths assists cs gold damage wins totalMatches lpAvg }
  }
  top: fetchPlayerStatistics(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine, seasonId: $seasonId, role: 4, queueType: $queueType) {
    basicChampionPerformances { championId kills deaths assists cs gold damage wins totalMatches lpAvg }
  }
  mid: fetchPlayerStatistics(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine, seasonId: $seasonId, role: 5, queueType: $queueType) {
    basicChampionPerformances { championId kills deaths assists cs gold damage wins totalMatches lpAvg }
  }
}
"#;

const LIVE_GAME_QUERY: &str = r#"
query GetLiveGame($regionId: String!, $riotUserName: String!, $riotTagLine: String!) {
  getLiveGame(regionId: $regionId, riotUserName: $riotUserName, riotTagLine: $riotTagLine) {
    gameType
    queueId
    gameLengthSeconds
    teamA {
      riotUserName riotTagLine championId currentRole onRole isAnonEnabled
      championWins championLosses
      currentSeasonRankScore { queueType tier rank lp wins losses }
    }
    teamB {
      riotUserName riotTagLine championId currentRole onRole isAnonEnabled
      championWins championLosses
      currentSeasonRankScore { queueType tier rank lp wins losses }
    }
  }
}
"#;

const LIVE_TAGS_QUERY: &str = r#"
query LiveGameTags($summoners: [LiveGameSummoner]!, $queueId: Int!, $regionId: String!) {
  liveGameTags(summoners: $summoners, queueId: $queueId, regionId: $regionId) {
    riotUserName
    riotTagLine
    tagList { tag type category meta }
  }
}
"#;

const SUGGESTIONS_QUERY: &str = r#"
query playerProfileSuggestions($query: String!, $regionId: String!) {
  playerProfileSuggestions(query: $query, regionId: $regionId) {
    riotUserName
    riotTagLine
    rankScore
  }
}
"#;

#[derive(Debug, Error)]
enum PublicFetchError {
    #[error("not found")]
    NotFound,
    #[error("http {0}")]
    Status(reqwest::StatusCode),
    #[error(transparent)]
    Network(reqwest::Error),
    #[error("invalid json: {0}")]
    Json(reqwest::Error),
}

#[derive(Debug, Clone)]
struct CachedVersions {
    patch: String,
    overview_hash: String,
    stored_at: Instant,
}

/// Sample counts used by U.GG's champ-select build selector (`wq`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UggTupleSamples {
    pub starting_matches: u32,
    pub core_matches: u32,
    pub overall_matches: u32,
    pub fourth_options: usize,
    pub fifth_options: usize,
    pub sixth_options: usize,
}

/// A decoded build plus the sample counts the selector filters on.
#[derive(Debug, Clone, PartialEq)]
pub struct UggBuildCandidate {
    pub build: ChampionBuild,
    pub samples: UggTupleSamples,
}

/// Public U.GG provider. Implements both build recommendations and player profiles.
#[derive(Clone)]
pub struct UggProvider {
    client: reqwest::Client,
    champions: Arc<RwLock<ChampionCatalog>>,
    versions: Arc<RwLock<Option<CachedVersions>>>,
}

impl UggProvider {
    pub fn new(champions: Arc<RwLock<ChampionCatalog>>) -> Self {
        Self::with_client(build_http_client(), champions)
    }

    pub fn with_client(client: reqwest::Client, champions: Arc<RwLock<ChampionCatalog>>) -> Self {
        Self {
            client,
            champions,
            versions: Arc::new(RwLock::new(None)),
        }
    }

    fn champion_name(&self, id: u32) -> String {
        self.champions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .name(id)
            .to_string()
    }

    async fn latest_patch(&self) -> Result<(String, String)> {
        {
            let guard = self.versions.read().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.as_ref()
                && cached.stored_at.elapsed() < VERSION_TTL
            {
                return Ok((cached.patch.clone(), cached.overview_hash.clone()));
            }
        }

        let value = self
            .get_public_json(VERSIONS_URL)
            .await
            .map_err(|e| anyhow!("failed to load U.GG patch versions: {e}"))?;
        let (patch, overview_hash) = select_latest_patch(&value)
            .ok_or_else(|| anyhow!("U.GG versions file has no overview hash"))?;
        let cached = CachedVersions {
            patch: patch.clone(),
            overview_hash: overview_hash.clone(),
            stored_at: Instant::now(),
        };
        *self.versions.write().unwrap_or_else(|e| e.into_inner()) = Some(cached);
        Ok((patch, overview_hash))
    }

    async fn get_public_json(&self, url: &str) -> Result<Value, PublicFetchError> {
        let response = self
            .client
            .get(url)
            .header("Referer", "https://u.gg/")
            .header("Origin", "https://u.gg")
            .send()
            .await
            .map_err(PublicFetchError::Network)?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(PublicFetchError::NotFound);
        }
        if !status.is_success() {
            return Err(PublicFetchError::Status(status));
        }
        response.json().await.map_err(PublicFetchError::Json)
    }

    async fn graphql(&self, operation: &str, query: &str, variables: Value) -> Result<Value> {
        let body = json!({
            "operationName": operation,
            "query": query,
            "variables": variables,
        });
        let response = self
            .client
            .post(GRAPHQL_URL)
            .header("content-type", "application/json")
            .header("x-app-type", "app_win")
            .header("Origin", "https://u.gg")
            .header("Referer", "https://u.gg/")
            .json(&body)
            .send()
            .await
            .with_context(|| format!("U.GG GraphQL {operation} request failed"))?;
        let status = response.status();
        let payload: Value = response
            .json()
            .await
            .with_context(|| format!("U.GG GraphQL {operation} returned invalid JSON"))?;
        if !status.is_success() {
            let message = first_graphql_error(&payload).unwrap_or_else(|| status.to_string());
            anyhow::bail!("U.GG GraphQL {operation} failed ({status}): {message}");
        }
        Ok(payload)
    }

    async fn fetch_recommended(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
        patch: &str,
        hash: &str,
        champion_name: &str,
    ) -> Result<UggBuildCandidate> {
        let slug = queue.ugg_build_queue_slug();
        if let Some(opponent) = opponent_champion_id.filter(|_| queue.supports_matchup_builds()) {
            let url = format!(
                "{STATS_ROOT}/overview/{patch}/{slug}/matchups/{champion_id}_{opponent}/{hash}.json"
            );
            match self.get_public_json(&url).await {
                Ok(value) => {
                    if let Some(candidate) = decode_candidate(
                        &value,
                        champion_id,
                        champion_name,
                        role,
                        queue,
                        Some(opponent),
                        rank_bucket,
                        BuildDamageStyle::Recommended,
                        patch,
                    ) {
                        return Ok(candidate);
                    }
                    tracing::warn!(
                        "u.gg matchup overview had no build row; using the general overview"
                    );
                }
                Err(PublicFetchError::NotFound) => {
                    tracing::debug!("u.gg matchup overview is missing; using the general overview");
                }
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        "u.gg matchup overview failed; using the general overview"
                    );
                }
            }
        }

        let url = overview_url(
            BuildDamageStyle::Recommended,
            patch,
            slug,
            champion_id,
            hash,
        );
        let value = self.get_public_json(&url).await.map_err(|error| {
            anyhow!("U.GG overview for champion {champion_id} on {patch} failed: {error}")
        })?;
        decode_candidate(
            &value,
            champion_id,
            champion_name,
            role,
            queue,
            None,
            rank_bucket,
            BuildDamageStyle::Recommended,
            patch,
        )
        .ok_or_else(|| anyhow!("U.GG overview did not contain a build for champion {champion_id}"))
    }

    async fn fetch_damage_style(
        &self,
        style: BuildDamageStyle,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: u8,
        patch: &str,
        hash: &str,
        champion_name: &str,
    ) -> Option<UggBuildCandidate> {
        let url = overview_url(
            style,
            patch,
            queue.ugg_build_queue_slug(),
            champion_id,
            hash,
        );
        match self.get_public_json(&url).await {
            Ok(value) => decode_candidate(
                &value,
                champion_id,
                champion_name,
                role,
                queue,
                None,
                rank_bucket,
                style,
                patch,
            ),
            Err(PublicFetchError::NotFound) => None,
            Err(error) => {
                tracing::warn!(style = style.label(), error = %error, "skipping u.gg damage-style overview");
                None
            }
        }
    }
}

fn overview_url(
    style: BuildDamageStyle,
    patch: &str,
    queue_slug: &str,
    champion_id: u32,
    hash: &str,
) -> String {
    match style.ugg_prefix() {
        Some(prefix) => {
            format!("{STATS_ROOT}/{prefix}-overview/{patch}/{queue_slug}/{champion_id}/{hash}.json")
        }
        None => format!("{STATS_ROOT}/overview/{patch}/{queue_slug}/{champion_id}/{hash}.json"),
    }
}

/// Picks the newest `major_minor` patch that publishes an `overview` hash.
/// Accepts either a flat patch map or `{ "versions": { ... } }`.
pub(crate) fn select_latest_patch(root: &Value) -> Option<(String, String)> {
    let source = root
        .get("versions")
        .and_then(Value::as_object)
        .or_else(|| root.as_object())?;
    let mut best: Option<((u32, u32), String, String)> = None;
    for (key, value) in source {
        let Some(version) = parse_patch_key(key) else {
            continue;
        };
        let Some(hash) = value
            .get("overview")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let hash = hash.trim_end_matches(".json").to_string();
        let replace = best
            .as_ref()
            .map(|(current, _, _)| version > *current)
            .unwrap_or(true);
        if replace {
            best = Some((version, key.clone(), hash));
        }
    }
    best.map(|(_, patch, hash)| (patch, hash))
}

fn parse_patch_key(key: &str) -> Option<(u32, u32)> {
    let (major, minor) = key.split_once('_')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Rank/role U.GG actually stores for a queue.
/// ARAM, URF, and Arena are overall + no role. Swiftplay, Quickplay, and Normal are overall.
pub fn ugg_effective_rank_role(queue: QueueType, role: Role, rank_bucket: u8) -> (u8, Role) {
    match queue {
        QueueType::Aram | QueueType::Urf | QueueType::Arena => (OVERALL_RANK, Role::None),
        QueueType::Swiftplay
        | QueueType::Quickplay
        | QueueType::NormalDraft
        | QueueType::NormalBlind => (OVERALL_RANK, role),
        _ => (rank_bucket, role),
    }
}

/// Decodes `file[region 12][rank][role] = [tuple, lastUpdated]` into a [`ChampionBuild`].
///
/// `overview` may be the whole stats file or a bare 13-element tuple (or `[tuple, lastUpdated]`).
/// Missing rank/role keys fall back to overall (`8`) and then to the populated role with the
/// largest sample. Returns `None` when no tuple can be read.
pub fn decode_ugg_overview_tuple(
    overview: &Value,
    champion_id: u32,
    champion_name: &str,
    role: Role,
    queue: QueueType,
    opponent_champion_id: Option<u32>,
    rank_bucket: u8,
    style: BuildDamageStyle,
    patch: &str,
) -> Option<ChampionBuild> {
    decode_candidate(
        overview,
        champion_id,
        champion_name,
        role,
        queue,
        opponent_champion_id,
        rank_bucket,
        style,
        patch,
    )
    .map(|candidate| candidate.build)
}

fn decode_candidate(
    overview: &Value,
    champion_id: u32,
    champion_name: &str,
    role: Role,
    queue: QueueType,
    opponent_champion_id: Option<u32>,
    rank_bucket: u8,
    style: BuildDamageStyle,
    patch: &str,
) -> Option<UggBuildCandidate> {
    let (tuple, resolved_role) = resolve_tuple(overview, role, queue, rank_bucket)?;
    let samples = samples_from_tuple_slice(tuple);
    let build = build_from_tuple(
        tuple,
        champion_id,
        champion_name,
        resolved_role,
        queue,
        opponent_champion_id,
        style,
        patch,
    )?;
    Some(UggBuildCandidate { build, samples })
}

fn resolve_tuple<'a>(
    overview: &'a Value,
    role: Role,
    queue: QueueType,
    rank_bucket: u8,
) -> Option<(&'a Vec<Value>, Role)> {
    if let Some(tuple) = unwrap_tuple_array(overview) {
        // A bare tuple has no rank/role map. Keep the caller's role.
        if overview.is_array() {
            return Some((tuple, role));
        }
    }

    let (effective_rank, effective_role) = ugg_effective_rank_role(queue, role, rank_bucket);
    let mut ranks = vec![effective_rank];
    if effective_rank != OVERALL_RANK {
        ranks.push(OVERALL_RANK);
    }
    if rank_bucket != effective_rank && rank_bucket != OVERALL_RANK {
        ranks.push(rank_bucket);
    }
    if !ranks.contains(&EMERALD_PLUS_RANK) {
        ranks.push(EMERALD_PLUS_RANK);
    }

    let mut roles = vec![effective_role, Role::All, Role::None];
    roles.dedup();

    let region = overview.get(WORLD_REGION.to_string())?;
    for rank in ranks {
        let Some(rank_node) = region.get(rank.to_string()) else {
            continue;
        };
        for candidate_role in &roles {
            if let Some(tuple) = rank_node
                .get(candidate_role.ugg_int().to_string())
                .and_then(unwrap_tuple_array)
            {
                return Some((tuple, *candidate_role));
            }
        }
        if let Some((tuple, fallback_role)) = best_role_tuple(rank_node) {
            return Some((tuple, fallback_role));
        }
    }
    None
}

fn best_role_tuple(rank_node: &Value) -> Option<(&Vec<Value>, Role)> {
    let object = rank_node.as_object()?;
    let mut best: Option<(u32, u8, &Vec<Value>)> = None;
    for (key, value) in object {
        let Ok(role_int) = key.parse::<u8>() else {
            continue;
        };
        let Some(tuple) = unwrap_tuple_array(value) else {
            continue;
        };
        let matches = samples_from_tuple_slice(tuple).overall_matches;
        let replace = best
            .as_ref()
            .map(|(best_matches, best_role, _)| {
                matches > *best_matches || (matches == *best_matches && role_int < *best_role)
            })
            .unwrap_or(true);
        if replace {
            best = Some((matches, role_int, tuple));
        }
    }
    best.map(|(_, role_int, tuple)| (tuple, Role::from_ugg_int(role_int)))
}

fn unwrap_tuple_array(value: &Value) -> Option<&Vec<Value>> {
    let array = value.as_array()?;
    if array.len() <= 3
        && array.first().is_some_and(Value::is_array)
        && array
            .get(1)
            .is_none_or(|item| item.is_number() || item.is_null())
    {
        return array[0].as_array();
    }
    if array.len() >= 6 && array.first().is_some_and(Value::is_array) {
        return Some(array);
    }
    None
}

/// Reads sample counts from a tuple or a `[tuple, lastUpdated]` wrapper.
pub fn ugg_tuple_samples(tuple: &Value) -> UggTupleSamples {
    unwrap_tuple_array(tuple)
        .map(|tuple| samples_from_tuple_slice(tuple))
        .unwrap_or(UggTupleSamples {
            starting_matches: 0,
            core_matches: 0,
            overall_matches: 0,
            fourth_options: 0,
            fifth_options: 0,
            sixth_options: 0,
        })
}

fn samples_from_tuple_slice(tuple: &[Value]) -> UggTupleSamples {
    let groups = tuple.get(5).and_then(Value::as_array);
    let group_len = |index: usize| {
        groups
            .and_then(|groups| groups.get(index))
            .map(parse_item_options)
            .map(|options| options.len())
            .unwrap_or(0)
    };
    let mut overall_matches = wins_matches(tuple.get(6))
        .map(|(_, matches)| matches)
        .unwrap_or(0);
    if tuple.get(6).is_none() {
        overall_matches = pair_matches(tuple.get(3));
    }
    UggTupleSamples {
        starting_matches: pair_matches(tuple.get(2)),
        core_matches: pair_matches(tuple.get(3)),
        overall_matches,
        fourth_options: group_len(0),
        fifth_options: group_len(1),
        sixth_options: group_len(2),
    }
}

fn pair_matches(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_array)
        .map(|items| json_u32(items.first()))
        .unwrap_or(0)
}

fn wins_matches(value: Option<&Value>) -> Option<(u32, u32)> {
    let items = value?.as_array()?;
    Some((json_u32(items.first()), json_u32(items.get(1))))
}

/// U.GG drops a damage-style variant under 10 games or with fewer than 2 situational options.
pub fn is_insufficient_ugg_sample(samples: &UggTupleSamples) -> bool {
    samples.starting_matches < MIN_SAMPLE_GAMES
        || samples.core_matches < MIN_SAMPLE_GAMES
        || samples.overall_matches < MIN_SAMPLE_GAMES
        || (samples.fourth_options < 2 && samples.fifth_options < 2 && samples.sixth_options < 2)
}

/// Keeps at most 4 builds: drops low-sample variants, dedupes by the first non-boot core item.
/// When every candidate is low-sample, the largest one is kept so the overlay is not blank.
pub fn select_ugg_builds(candidates: Vec<UggBuildCandidate>) -> Vec<ChampionBuild> {
    let mut passing = Vec::new();
    let mut seen = rustc_hash::FxHashSet::default();
    let mut best_low: Option<&UggBuildCandidate> = None;

    for candidate in &candidates {
        if is_insufficient_ugg_sample(&candidate.samples) {
            let replace = best_low
                .map(|best| candidate.samples.overall_matches > best.samples.overall_matches)
                .unwrap_or(true);
            if replace {
                best_low = Some(candidate);
            }
            continue;
        }
        if let Some(key) = core_dedup_key(&candidate.build.core_items)
            && !seen.insert(key)
        {
            continue;
        }
        passing.push(candidate.build.clone());
        if passing.len() == MAX_SELECTED_BUILDS {
            break;
        }
    }

    if passing.is_empty()
        && let Some(best) = best_low
    {
        passing.push(best.build.clone());
    }
    passing
}

fn core_dedup_key(items: &[u32]) -> Option<u32> {
    items
        .iter()
        .copied()
        .find(|id| !is_boot_item(*id))
        .or_else(|| items.first().copied())
}

/// Boots, tier-3 boot upgrades, and their Ornn / Arena copies from Data Dragon `Boots` tags.
pub fn is_boot_item(item_id: u32) -> bool {
    matches!(
        item_id,
        1001 | 2422
            | 3005
            | 3006
            | 3008
            | 3009
            | 3010
            | 3013
            | 3020
            | 3047
            | 3111
            | 3117
            | 3158
            | 3168
            | 3170
            | 3171
            | 3173
            | 3174
            | 3175
            | 3176
            | 223005
            | 223006
            | 223008
            | 223009
            | 223020
            | 223047
            | 223111
            | 223158
            | 771001
            | 773006
            | 773009
            | 773020
            | 773047
            | 773111
            | 773117
            | 773158
    )
}

fn build_from_tuple(
    tuple: &[Value],
    champion_id: u32,
    champion_name: &str,
    role: Role,
    queue: QueueType,
    opponent_champion_id: Option<u32>,
    style: BuildDamageStyle,
    patch: &str,
) -> Option<ChampionBuild> {
    // Index 0 is required. Later indices default so a short or evolving tuple never panics.
    let runes = tuple.first()?.as_array()?;
    let perks = runes.get(4).map(parse_id_list).unwrap_or_default();
    let summoner = tuple.get(1).and_then(Value::as_array);
    let spells = summoner
        .and_then(|items| items.get(2))
        .map(parse_id_list)
        .unwrap_or_default();
    let starting = tuple
        .get(2)
        .and_then(Value::as_array)
        .and_then(|items| items.get(2))
        .map(parse_id_list)
        .unwrap_or_default();
    let core = tuple
        .get(3)
        .and_then(Value::as_array)
        .and_then(|items| items.get(2))
        .map(parse_id_list)
        .unwrap_or_default();
    let skills = tuple.get(4).and_then(Value::as_array);
    let skill_order = skills
        .and_then(|items| items.get(2))
        .map(parse_skill_order)
        .unwrap_or_default();
    let skill_priority = skills
        .map(|items| json_str(items.get(3)).to_string())
        .unwrap_or_default();
    let groups = tuple.get(5).and_then(Value::as_array);
    let option_group = |index: usize| {
        groups
            .and_then(|groups| groups.get(index))
            .map(parse_item_options)
            .unwrap_or_default()
    };
    let (wins, matches) = wins_matches(tuple.get(6)).unwrap_or_else(|| {
        let core_row = tuple.get(3).and_then(Value::as_array);
        (
            core_row.map(|items| json_u32(items.get(1))).unwrap_or(0),
            core_row.map(|items| json_u32(items.first())).unwrap_or(0),
        )
    });
    // Index 7 is the build warning (bool or text). It is not part of ChampionBuild.
    if let Some(warning) = tuple.get(7)
        && !warning.is_null()
        && !warning.is_boolean()
        && !warning.is_string()
        && !warning.is_number()
    {
        warn_unexpected("overview[7]", warning);
    }
    let shards = tuple
        .get(8)
        .and_then(Value::as_array)
        .and_then(|items| items.get(2))
        .map(parse_id_list)
        .unwrap_or_default();

    let label = if style == BuildDamageStyle::Recommended && opponent_champion_id.is_some() {
        "Matchup".to_string()
    } else {
        style.label().to_string()
    };

    Some(ChampionBuild {
        champion_id,
        champion_name: champion_name.to_string(),
        role,
        queue,
        opponent_champion_id,
        style,
        label,
        patch: patch.to_string(),
        wins,
        matches,
        primary_style_id: json_u32(runes.get(2)),
        sub_style_id: json_u32(runes.get(3)),
        perk_ids: perks,
        stat_shards: shards,
        summoner_spells: [
            spells.first().copied().unwrap_or(0),
            spells.get(1).copied().unwrap_or(0),
        ],
        skill_order,
        skill_priority,
        starting_items: starting,
        core_items: core,
        fourth_options: option_group(0),
        fifth_options: option_group(1),
        sixth_options: option_group(2),
    })
}

fn parse_id_list(value: &Value) -> Vec<u32> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| json_u32(Some(item)))
            .filter(|id| *id != 0)
            .collect(),
        Value::String(text) => text
            .parse::<u32>()
            .ok()
            .filter(|id| *id != 0)
            .into_iter()
            .collect(),
        Value::Number(_) => {
            let id = json_u32(Some(value));
            if id == 0 { Vec::new() } else { vec![id] }
        }
        other => {
            if !other.is_null() {
                warn_unexpected("id list", other);
            }
            Vec::new()
        }
    }
}

fn parse_skill_order(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().map(|part| json_str(Some(part))).collect(),
        other => {
            warn_unexpected("skill order", other);
            String::new()
        }
    }
}

fn parse_item_options(value: &Value) -> Vec<ItemOption> {
    let Some(rows) = value.as_array() else {
        warn_unexpected("situational items", value);
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let items = row.as_array()?;
            let item_id = json_u32(items.first());
            if item_id == 0 {
                return None;
            }
            Some(ItemOption {
                item_id,
                wins: json_u32(items.get(1)),
                matches: json_u32(items.get(2)),
            })
        })
        .collect()
}

#[async_trait]
impl BuildProvider for UggProvider {
    fn name(&self) -> &'static str {
        "u.gg"
    }

    async fn fetch_builds(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>> {
        let (patch, hash) = self.latest_patch().await?;
        let champion_name = self.champion_name(champion_id);
        let recommended = self
            .fetch_recommended(
                champion_id,
                role,
                queue,
                opponent_champion_id,
                rank_bucket,
                &patch,
                &hash,
                &champion_name,
            )
            .await?;

        let ap = self.clone();
        let tank = self.clone();
        let ad = self.clone();
        let crit = self.clone();
        let lethality = self.clone();
        let onhit = self.clone();
        let patch_owned = patch.clone();
        let hash_owned = hash.clone();
        let name_owned = champion_name.clone();
        let (style_ap, style_tank, style_ad, style_crit, style_lethality, style_onhit) = tokio::join!(
            ap.fetch_damage_style(
                DAMAGE_STYLES[0],
                champion_id,
                role,
                queue,
                rank_bucket,
                &patch_owned,
                &hash_owned,
                &name_owned
            ),
            tank.fetch_damage_style(
                DAMAGE_STYLES[1],
                champion_id,
                role,
                queue,
                rank_bucket,
                &patch_owned,
                &hash_owned,
                &name_owned
            ),
            ad.fetch_damage_style(
                DAMAGE_STYLES[2],
                champion_id,
                role,
                queue,
                rank_bucket,
                &patch_owned,
                &hash_owned,
                &name_owned
            ),
            crit.fetch_damage_style(
                DAMAGE_STYLES[3],
                champion_id,
                role,
                queue,
                rank_bucket,
                &patch_owned,
                &hash_owned,
                &name_owned
            ),
            lethality.fetch_damage_style(
                DAMAGE_STYLES[4],
                champion_id,
                role,
                queue,
                rank_bucket,
                &patch_owned,
                &hash_owned,
                &name_owned
            ),
            onhit.fetch_damage_style(
                DAMAGE_STYLES[5],
                champion_id,
                role,
                queue,
                rank_bucket,
                &patch_owned,
                &hash_owned,
                &name_owned
            ),
        );

        let mut candidates = vec![recommended];
        for style in [
            style_ap,
            style_tank,
            style_ad,
            style_crit,
            style_lethality,
            style_onhit,
        ] {
            if let Some(candidate) = style {
                candidates.push(candidate);
            }
        }
        Ok(select_ugg_builds(candidates))
    }
}

#[async_trait]
impl ProfileProvider for UggProvider {
    fn name(&self) -> &'static str {
        "u.gg"
    }

    async fn fetch_profile(&self, riot_id: &RiotId, game: GameId) -> Result<PlayerProfile> {
        if game == GameId::Tft {
            anyhow::bail!(
                "U.GG public data does not include TFT profiles. Add a Riot API key to load Teamfight Tactics."
            );
        }
        let (user, tag, region) = graphql_identity(riot_id);
        let profile_payload = self
            .graphql(
                "getSummonerProfile",
                PROFILE_QUERY,
                json!({
                    "regionId": region,
                    "riotUserName": user,
                    "riotTagLine": tag,
                    "seasonId": UGG_SEASON_ID,
                }),
            )
            .await?;
        if graphql_data_missing(&profile_payload, "fetchProfileRanks")
            && graphql_data_missing(&profile_payload, "profileInitSimple")
        {
            let message = first_graphql_error(&profile_payload)
                .unwrap_or_else(|| format!("no U.GG profile for {}", riot_id.display()));
            anyhow::bail!("U.GG profile lookup failed: {message}");
        }
        warn_graphql_errors("getSummonerProfile", &profile_payload);

        let matches_payload = self
            .graphql(
                "FetchMatchSummaries",
                MATCHES_QUERY,
                json!({
                    "regionId": region,
                    "riotUserName": user,
                    "riotTagLine": tag,
                    "seasonIds": [UGG_SEASON_ID],
                    "page": 1,
                }),
            )
            .await;
        let stats_payload = self
            .graphql(
                "getPlayerStats",
                STATS_QUERY,
                json!({
                    "regionId": region,
                    "riotUserName": user,
                    "riotTagLine": tag,
                    "seasonId": UGG_SEASON_ID,
                    "queueType": QueueType::RankedSolo.queue_id(),
                }),
            )
            .await;

        let catalog = self.champions.read().unwrap_or_else(|e| e.into_inner());
        let player_info = profile_payload.pointer("/data/profileInitSimple/playerInfo");
        let resolved_id = RiotId::new(
            nonempty(
                json_str(player_info.and_then(|info| info.get("riotUserName"))),
                &riot_id.game_name,
            ),
            nonempty(
                json_str(player_info.and_then(|info| info.get("riotTagLine"))),
                &riot_id.tag_line,
            ),
            riot_id.region,
        );
        let puuid = player_info
            .and_then(|info| info.get("puuidV4"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let ranks = profile_payload
            .pointer("/data/fetchProfileRanks/rankScores")
            .map(|value| parse_rank_scores(value))
            .unwrap_or_default();

        let mut recent_matches = match matches_payload {
            Ok(payload) => {
                warn_graphql_errors("FetchMatchSummaries", &payload);
                parse_match_list(
                    payload.pointer("/data/fetchPlayerMatchSummaries/matchSummaries"),
                    riot_id.region,
                    &catalog,
                )
            }
            Err(error) => {
                tracing::warn!(error = %error, "u.gg match summaries unavailable; continuing without them");
                Vec::new()
            }
        };
        recent_matches.truncate(20);

        let mut champion_pool = match stats_payload {
            Ok(payload) => {
                warn_graphql_errors("getPlayerStats", &payload);
                pool_from_stats(payload.get("data"), &catalog)
            }
            Err(error) => {
                tracing::warn!(error = %error, "u.gg champion stats unavailable; aggregating recent matches");
                Vec::new()
            }
        };
        if champion_pool.is_empty() {
            champion_pool = pool_from_matches(&recent_matches, &catalog);
        }
        let tags = derive_local_player_tags(&recent_matches, &champion_pool);

        Ok(PlayerProfile {
            game_id: game,
            riot_id: resolved_id,
            puuid,
            summoner_level: json_u32(player_info.and_then(|info| info.get("summonerLevel"))),
            profile_icon_id: json_u32(player_info.and_then(|info| info.get("iconId"))),
            ranks,
            recent_matches,
            champion_pool,
            tags,
            source_label: "U.GG".to_string(),
            updated_at_epoch: now_epoch_secs(),
        })
    }

    async fn fetch_live_scouting(&self, riot_id: &RiotId) -> Result<Option<LiveGameScouting>> {
        let (user, tag, region) = graphql_identity(riot_id);
        let payload = self
            .graphql(
                "GetLiveGame",
                LIVE_GAME_QUERY,
                json!({
                    "regionId": region,
                    "riotUserName": user,
                    "riotTagLine": tag,
                }),
            )
            .await?;
        let Some(game) = payload
            .pointer("/data/getLiveGame")
            .filter(|value| !value.is_null())
        else {
            if live_game_missing(&payload) {
                return Ok(None);
            }
            let message =
                first_graphql_error(&payload).unwrap_or_else(|| "unknown error".to_string());
            anyhow::bail!("U.GG live game lookup failed: {message}");
        };

        let (mut team_order, mut team_chaos) = {
            let catalog = self.champions.read().unwrap_or_else(|e| e.into_inner());
            (
                parse_live_team(game.get("teamA"), riot_id.region, &catalog),
                parse_live_team(game.get("teamB"), riot_id.region, &catalog),
            )
        };

        let queue = queue_from_value(game.get("queueId").unwrap_or(&Value::Null));
        let queue_id = game
            .get("queueId")
            .map(|value| json_u32(Some(value)))
            .filter(|id| *id != 0)
            .map(|id| id as i64);
        if let Some(queue_id) = queue_id {
            match self
                .fetch_live_tags(riot_id.region, queue_id, &team_order, &team_chaos)
                .await
            {
                Ok(tags) => {
                    apply_live_tags(&mut team_order, &tags);
                    apply_live_tags(&mut team_chaos, &tags);
                }
                Err(error) => {
                    tracing::warn!(error = %error, "u.gg live-game tags unavailable; returning players without tags");
                }
            }
        }

        Ok(Some(LiveGameScouting {
            queue,
            game_length_secs: json_u32(game.get("gameLengthSeconds")),
            team_order,
            team_chaos,
        }))
    }

    async fn search_suggestions(&self, query: &str, region: Region) -> Result<Vec<RiotId>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let payload = self
            .graphql(
                "playerProfileSuggestions",
                SUGGESTIONS_QUERY,
                json!({
                    "query": query,
                    "regionId": region.platform_id(),
                }),
            )
            .await?;
        warn_graphql_errors("playerProfileSuggestions", &payload);
        let Some(rows) = payload
            .pointer("/data/playerProfileSuggestions")
            .and_then(Value::as_array)
        else {
            if let Some(message) = first_graphql_error(&payload) {
                tracing::warn!(error = %message, "u.gg suggestions returned no rows");
            }
            return Ok(Vec::new());
        };
        let mut ranked: Vec<(i64, RiotId)> = rows
            .iter()
            .filter_map(|row| {
                let name = json_str(row.get("riotUserName"));
                let tag = json_str(row.get("riotTagLine"));
                if name.is_empty() || tag.is_empty() {
                    return None;
                }
                Some((
                    json_i32(row.get("rankScore")) as i64,
                    RiotId::new(name, tag, region),
                ))
            })
            .collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0));
        ranked.truncate(10);
        Ok(ranked.into_iter().map(|(_, id)| id).collect())
    }
}

impl UggProvider {
    async fn fetch_live_tags(
        &self,
        region: Region,
        queue_id: i64,
        order: &[LiveScoutingPlayer],
        chaos: &[LiveScoutingPlayer],
    ) -> Result<FxHashMap<String, Vec<PlayerTag>>> {
        let summoners: Vec<Value> = order
            .iter()
            .chain(chaos.iter())
            .filter(|player| !player.is_anonymous && !player.riot_id.game_name.is_empty())
            .map(|player| {
                json!({
                    "riotUserName": player.riot_id.game_name,
                    "riotTagLine": player.riot_id.tag_line,
                    "championId": player.champion_id,
                })
            })
            .collect();
        if summoners.is_empty() {
            return Ok(FxHashMap::default());
        }
        let payload = self
            .graphql(
                "LiveGameTags",
                LIVE_TAGS_QUERY,
                json!({
                    "regionId": region.platform_id(),
                    "queueId": queue_id,
                    "summoners": summoners,
                }),
            )
            .await?;
        warn_graphql_errors("LiveGameTags", &payload);
        let Some(rows) = payload
            .pointer("/data/liveGameTags")
            .and_then(Value::as_array)
        else {
            return Ok(FxHashMap::default());
        };
        let mut tags = FxHashMap::default();
        for row in rows {
            let key = identity_key(
                json_str(row.get("riotUserName")),
                json_str(row.get("riotTagLine")),
            );
            tags.insert(key, parse_tag_list(row.get("tagList")));
        }
        Ok(tags)
    }
}

fn apply_live_tags(players: &mut [LiveScoutingPlayer], tags: &FxHashMap<String, Vec<PlayerTag>>) {
    for player in players {
        let key = identity_key(&player.riot_id.game_name, &player.riot_id.tag_line);
        if let Some(found) = tags.get(&key) {
            player.tags = found
                .iter()
                .map(|tag| PlayerTag {
                    label: tag.label.clone(),
                    tooltip: tag.tooltip.replace("%champion", &player.champion_name),
                    sentiment: tag.sentiment.clone(),
                })
                .collect();
        }
    }
}

fn parse_tag_list(value: Option<&Value>) -> Vec<PlayerTag> {
    let Some(rows) = value.and_then(Value::as_array) else {
        if let Some(value) = value {
            warn_unexpected("tagList", value);
        }
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let label = json_str(row.get("tag"));
            if label.is_empty() {
                return None;
            }
            let meta = json_str(row.get("meta"));
            let tooltip = if meta.is_empty() {
                label.to_string()
            } else {
                meta.to_string()
            };
            Some(PlayerTag {
                label: label.to_string(),
                tooltip,
                sentiment: tag_sentiment(json_str(row.get("type"))),
            })
        })
        .collect()
}

fn tag_sentiment(kind: &str) -> TagSentiment {
    match kind.to_ascii_lowercase().as_str() {
        "positive" | "good" => TagSentiment::Positive,
        "negative" | "bad" | "warning" => TagSentiment::Warning,
        _ => TagSentiment::Neutral,
    }
}

fn parse_live_team(
    value: Option<&Value>,
    region: Region,
    catalog: &ChampionCatalog,
) -> Vec<LiveScoutingPlayer> {
    let Some(rows) = value.and_then(Value::as_array) else {
        if let Some(value) = value {
            warn_unexpected("live team", value);
        }
        return Vec::new();
    };
    rows.iter()
        .map(|row| parse_live_player(row, region, catalog))
        .collect()
}

fn parse_live_player(row: &Value, region: Region, catalog: &ChampionCatalog) -> LiveScoutingPlayer {
    let champion_id = json_u32(row.get("championId"));
    let name = json_str(row.get("riotUserName"));
    let tag = json_str(row.get("riotTagLine"));
    let anonymous = match row.get("isAnonEnabled") {
        Some(Value::Bool(value)) => *value,
        Some(other) => {
            warn_unexpected("isAnonEnabled", other);
            false
        }
        None => false,
    };
    let game_name = if name.is_empty() { "Anonymous" } else { name };
    let on_role = match row.get("onRole") {
        Some(Value::Bool(value)) => *value,
        Some(Value::Null) | None => true,
        Some(other) => {
            warn_unexpected("onRole", other);
            true
        }
    };
    LiveScoutingPlayer {
        riot_id: RiotId::new(game_name, tag, region),
        champion_id,
        champion_name: catalog.name(champion_id).to_string(),
        role: role_from_value(row.get("currentRole").unwrap_or(&Value::Null)),
        on_role,
        rank: row.get("currentSeasonRankScore").and_then(parse_one_rank),
        champ_wins: json_u32(row.get("championWins")),
        champ_losses: json_u32(row.get("championLosses")),
        tags: Vec::new(),
        is_anonymous: anonymous || name.is_empty(),
    }
}

fn parse_rank_scores(value: &Value) -> Vec<RankedEntry> {
    let Some(rows) = value.as_array() else {
        warn_unexpected("rankScores", value);
        return Vec::new();
    };
    rows.iter().filter_map(parse_one_rank).collect()
}

fn parse_one_rank(row: &Value) -> Option<RankedEntry> {
    if !row.is_object() {
        warn_unexpected("rank score", row);
        return None;
    }
    let queue_raw = row.get("queueType").unwrap_or(&Value::Null);
    if json_str(Some(queue_raw)).is_empty() && !queue_raw.is_number() {
        return None;
    }
    let wins = json_u32(row.get("wins"));
    let losses = json_u32(row.get("losses"));
    let tier = json_str(row.get("tier"));
    if tier.is_empty() && wins == 0 && losses == 0 {
        return None;
    }
    Some(RankedEntry {
        queue: queue_from_value(queue_raw),
        tier: if tier.is_empty() {
            "UNRANKED".to_string()
        } else {
            tier.to_ascii_uppercase()
        },
        division: json_str(row.get("rank")).to_string(),
        lp: json_i32(row.get("lp")),
        wins,
        losses,
    })
}

fn parse_match_list(
    value: Option<&Value>,
    region: Region,
    catalog: &ChampionCatalog,
) -> Vec<MatchSummary> {
    let Some(rows) = value.and_then(Value::as_array) else {
        if let Some(value) = value {
            warn_unexpected("matchSummaries", value);
        }
        return Vec::new();
    };
    let mut matches: Vec<MatchSummary> = rows
        .iter()
        .filter_map(|row| parse_ugg_match(row, region, catalog))
        .collect();
    matches.sort_by(|a, b| b.creation_epoch_ms.cmp(&a.creation_epoch_ms));
    matches
}

fn parse_ugg_match(row: &Value, region: Region, catalog: &ChampionCatalog) -> Option<MatchSummary> {
    if !row.is_object() {
        warn_unexpected("match summary", row);
        return None;
    }
    let match_id = json_id(row.get("matchId"));
    if match_id.is_empty() {
        return None;
    }
    let champion_id = json_u32(row.get("championId"));
    let duration = normalize_duration_secs(json_u32(row.get("matchDuration")));
    let items = row.get("items").map(parse_id_list).unwrap_or_default();
    let carry_score = match (row.get("psHardCarry"), row.get("psTeamPlay")) {
        (Some(hard), Some(team)) if !hard.is_null() && !team.is_null() => Some(
            ((json_f64(Some(hard)) + json_f64(Some(team))) / 2.0)
                .round()
                .max(0.0) as u32,
        ),
        _ => None,
    };
    let lp_delta = match row.get("lpInfo") {
        Some(Value::Object(map)) => Some(json_i32(map.get("lp").or_else(|| row.get("lp")))),
        Some(Value::Null) | None => None,
        Some(other) => {
            warn_unexpected("lpInfo", other);
            None
        }
    };
    let mut participants = parse_roster(row.get("teamA"), region, catalog);
    participants.extend(parse_roster(row.get("teamB"), region, catalog));

    Some(MatchSummary {
        match_id,
        game_id: GameId::Lol,
        queue: queue_from_value(row.get("queueType").unwrap_or(&Value::Null)),
        champion_id,
        champion_name: catalog.name(champion_id).to_string(),
        role: role_from_value(row.get("role").unwrap_or(&Value::Null)),
        win: match row.get("win") {
            Some(Value::Bool(value)) => *value,
            Some(other) => {
                warn_unexpected("win", other);
                false
            }
            None => false,
        },
        is_remake: duration <= 270,
        kills: json_u32(row.get("kills")),
        deaths: json_u32(row.get("deaths")),
        assists: json_u32(row.get("assists")),
        cs: json_u32(row.get("cs")),
        jungle_cs: json_u32(row.get("jungleCs")),
        gold: json_u32(row.get("gold")),
        damage: json_u32(row.get("damage")),
        vision_score: json_u32(row.get("visionScore")),
        kill_participation: json_f64(row.get("killParticipation")) as f32,
        level: json_u32(row.get("level")),
        duration_secs: duration,
        creation_epoch_ms: normalize_epoch_ms(json_i64(row.get("matchCreationTime"))),
        items,
        lp_delta,
        carry_score,
        participants,
    })
}

fn parse_roster(
    value: Option<&Value>,
    _region: Region,
    catalog: &ChampionCatalog,
) -> Vec<MatchParticipant> {
    let Some(rows) = value.and_then(Value::as_array) else {
        if let Some(value) = value {
            warn_unexpected("match roster", value);
        }
        return Vec::new();
    };
    rows.iter()
        .map(|row| {
            let champion_id = json_u32(row.get("championId"));
            MatchParticipant {
                riot_name: json_str(row.get("riotUserName")).to_string(),
                tag_line: json_str(row.get("riotTagLine")).to_string(),
                champion_id,
                champion_name: catalog.name(champion_id).to_string(),
                team_id: json_u32(row.get("teamId")),
                role: role_from_value(row.get("role").unwrap_or(&Value::Null)),
            }
        })
        .collect()
}

fn pool_from_stats(data: Option<&Value>, catalog: &ChampionCatalog) -> Vec<ChampionPoolEntry> {
    let Some(data) = data else {
        return Vec::new();
    };
    let mut totals: FxHashMap<u32, PoolTotals> = FxHashMap::default();
    let groups = match data {
        Value::Object(map) => map.values().collect::<Vec<_>>(),
        Value::Array(items) => items.iter().collect(),
        other => {
            warn_unexpected("fetchPlayerStatistics", other);
            return Vec::new();
        }
    };
    for group in groups {
        let performances = if let Some(rows) = group.as_array() {
            rows.iter()
                .filter_map(|row| row.get("basicChampionPerformances"))
                .collect::<Vec<_>>()
        } else if group.get("basicChampionPerformances").is_some() {
            vec![group.get("basicChampionPerformances").unwrap()]
        } else {
            Vec::new()
        };
        for performance in performances {
            let Some(rows) = performance.as_array() else {
                warn_unexpected("basicChampionPerformances", performance);
                continue;
            };
            for row in rows {
                let champion_id = json_u32(row.get("championId"));
                let games = json_u32(row.get("totalMatches").or_else(|| row.get("games")));
                if champion_id == 0 || games == 0 {
                    continue;
                }
                let entry = totals.entry(champion_id).or_default();
                entry.games += games;
                entry.wins += json_u32(row.get("wins"));
                entry.kills += json_f64(row.get("kills"));
                entry.deaths += json_f64(row.get("deaths"));
                entry.assists += json_f64(row.get("assists"));
                entry.cs += json_f64(row.get("cs"));
                entry.gold += json_f64(row.get("gold"));
                entry.damage += json_f64(row.get("damage"));
            }
        }
    }
    totals_to_pool(totals, catalog)
}

fn pool_from_matches(
    matches: &[MatchSummary],
    catalog: &ChampionCatalog,
) -> Vec<ChampionPoolEntry> {
    let mut totals: FxHashMap<u32, PoolTotals> = FxHashMap::default();
    for summary in matches.iter().filter(|summary| !summary.is_remake) {
        let entry = totals.entry(summary.champion_id).or_default();
        entry.games += 1;
        entry.wins += u32::from(summary.win);
        entry.kills += f64::from(summary.kills);
        entry.deaths += f64::from(summary.deaths);
        entry.assists += f64::from(summary.assists);
        entry.cs += f64::from(summary.cs + summary.jungle_cs);
        entry.gold += f64::from(summary.gold);
        entry.damage += f64::from(summary.damage);
    }
    totals_to_pool(totals, catalog)
}

#[derive(Default)]
struct PoolTotals {
    games: u32,
    wins: u32,
    kills: f64,
    deaths: f64,
    assists: f64,
    cs: f64,
    gold: f64,
    damage: f64,
}

fn totals_to_pool(
    totals: FxHashMap<u32, PoolTotals>,
    catalog: &ChampionCatalog,
) -> Vec<ChampionPoolEntry> {
    let mut pool: Vec<ChampionPoolEntry> = totals
        .into_iter()
        .filter(|(_, totals)| totals.games > 0)
        .map(|(champion_id, totals)| {
            let games = totals.games as f32;
            ChampionPoolEntry {
                champion_id,
                champion_name: catalog.name(champion_id).to_string(),
                games: totals.games,
                wins: totals.wins,
                avg_kills: (totals.kills as f32) / games,
                avg_deaths: (totals.deaths as f32) / games,
                avg_assists: (totals.assists as f32) / games,
                avg_cs: (totals.cs as f32) / games,
                avg_gold: (totals.gold as f32) / games,
                avg_damage: (totals.damage as f32) / games,
            }
        })
        .collect();
    pool.sort_by(|a, b| {
        b.games
            .cmp(&a.games)
            .then(a.champion_id.cmp(&b.champion_id))
    });
    pool
}

fn graphql_identity(riot_id: &RiotId) -> (String, String, &'static str) {
    (
        riot_id.game_name.to_lowercase(),
        riot_id.tag_line.to_lowercase(),
        riot_id.region.platform_id(),
    )
}

fn identity_key(name: &str, tag: &str) -> String {
    format!("{}#{}", name.to_lowercase(), tag.to_lowercase())
}

fn nonempty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

fn graphql_data_missing(payload: &Value, field: &str) -> bool {
    match payload.pointer(&format!("/data/{field}")) {
        None | Some(Value::Null) => true,
        Some(_) => false,
    }
}

fn first_graphql_error(payload: &Value) -> Option<String> {
    payload
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn warn_graphql_errors(operation: &str, payload: &Value) {
    let Some(errors) = payload.get("errors").and_then(Value::as_array) else {
        return;
    };
    for error in errors {
        let message = json_str(error.get("message"));
        if message.is_empty() {
            continue;
        }
        let lowered = message.to_ascii_lowercase();
        if lowered.contains("no live game") {
            continue;
        }
        tracing::warn!(
            operation,
            error = message,
            "u.gg graphql returned a partial error"
        );
    }
}

fn live_game_missing(payload: &Value) -> bool {
    let missing = payload
        .pointer("/data/getLiveGame")
        .is_none_or(Value::is_null);
    if !missing {
        return false;
    }
    match payload.get("errors").and_then(Value::as_array) {
        None => true,
        Some(errors) => errors.iter().all(|error| {
            let message = json_str(error.get("message")).to_ascii_lowercase();
            message.is_empty()
                || message.contains("no live game")
                || message.contains("not found")
                || message.contains("no active")
        }),
    }
}

fn queue_from_value(value: &Value) -> QueueType {
    match value {
        Value::Number(_) => QueueType::from_queue_id(json_u32(Some(value))),
        Value::String(text) => queue_from_ugg_str(text),
        other => {
            if !other.is_null() {
                warn_unexpected("queue", other);
            }
            QueueType::RankedSolo
        }
    }
}

fn queue_from_ugg_str(text: &str) -> QueueType {
    if let Ok(id) = text.trim().parse::<u32>() {
        return QueueType::from_queue_id(id);
    }
    match text.trim().to_ascii_lowercase().as_str() {
        "ranked_solo_5x5" | "ranked_solo" | "solo" => QueueType::RankedSolo,
        "ranked_flex_sr" | "ranked_flex" | "flex" => QueueType::RankedFlex,
        "normal_draft_5x5" | "normal_draft" | "draft" => QueueType::NormalDraft,
        "normal_blind_5x5" | "normal_blind" | "blind" => QueueType::NormalBlind,
        "quickplay" | "normal_quickplay" => QueueType::Quickplay,
        "swiftplay" => QueueType::Swiftplay,
        "normal_aram" | "aram" => QueueType::Aram,
        "arena" | "cherry" => QueueType::Arena,
        "clash" => QueueType::Clash,
        "urf" | "pick_urf" => QueueType::Urf,
        "nexus_blitz" => QueueType::NexusBlitz,
        "one_for_all" => QueueType::OneForAll,
        "ultbook" | "ultimate_spellbook" => QueueType::UltimateSpellbook,
        "ranked_tft" => QueueType::TftRanked,
        "ranked_tft_double_up" => QueueType::TftDoubleUp,
        "" => QueueType::RankedSolo,
        _ => QueueType::Other(0),
    }
}

fn role_from_value(value: &Value) -> Role {
    match value {
        Value::Number(_) => Role::from_ugg_int(json_u32(Some(value)) as u8),
        Value::String(text) => {
            if let Ok(role) = text.trim().parse::<u8>() {
                Role::from_ugg_int(role)
            } else {
                Role::from_riot_str(text)
            }
        }
        other => {
            if !other.is_null() {
                warn_unexpected("role", other);
            }
            Role::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_tuple() -> Value {
        json!([
            [23, 15, 8200, 8400, [8992, 8210, 8226, 8237, 8451, 8473]],
            [36, 25, [3, 4]],
            [903, 482, [1056, 2003, 2003]],
            [42, 27, [2503, 3020, 3100]],
            [117, 67, ["W", "E", "Q", "Q"], "QWE"],
            [
                [[3089, 61, 102], [3041, 21, 27]],
                [[3089, 36, 60]],
                [[3157, 5, 5]],
                [[2055, 231, 408]],
                [],
                [[3111, 10, 20]],
                [[3135, 3, 8]]
            ],
            [496, 926],
            false,
            [177, 105, ["5005", "5008", "5011"]],
            [10, 6, "QWE"],
            [[103, 1, 2, 3, 4]],
            [[1, 0, 10]],
            739399
        ])
    }

    fn assert_ahri_build(build: &ChampionBuild) {
        assert_eq!(build.champion_id, 103);
        assert_eq!(build.primary_style_id, 8200);
        assert_eq!(build.sub_style_id, 8400);
        assert_eq!(build.perk_ids, vec![8992, 8210, 8226, 8237, 8451, 8473]);
        assert_eq!(build.summoner_spells, [3, 4]);
        assert_eq!(build.starting_items, vec![1056, 2003, 2003]);
        assert_eq!(build.core_items, vec![2503, 3020, 3100]);
        assert_eq!(build.skill_order, "WEQQ");
        assert_eq!(build.skill_priority, "QWE");
        assert_eq!(build.fourth_options.len(), 2);
        assert_eq!(build.fourth_options[0].item_id, 3089);
        assert_eq!(build.fourth_options[0].wins, 61);
        assert_eq!(build.fourth_options[0].matches, 102);
        assert_eq!(build.fifth_options[0].item_id, 3089);
        assert_eq!(build.sixth_options[0].item_id, 3157);
        assert_eq!(build.wins, 496);
        assert_eq!(build.matches, 926);
        assert_eq!(build.stat_shards, vec![5005, 5008, 5011]);
        assert_eq!(build.patch, "16_24");
    }

    #[test]
    fn decodes_all_thirteen_tuple_indices() {
        let tuple = full_tuple();
        let direct = decode_ugg_overview_tuple(
            &tuple,
            103,
            "Ahri",
            Role::Mid,
            QueueType::RankedSolo,
            None,
            17,
            BuildDamageStyle::Recommended,
            "16_24",
        )
        .expect("raw tuple");
        assert_ahri_build(&direct);
        assert_eq!(direct.role, Role::Mid);
        assert_eq!(direct.champion_name, "Ahri");

        let wrapped = json!([tuple, 1_700_000_000]);
        let from_wrapper = decode_ugg_overview_tuple(
            &wrapped,
            103,
            "Ahri",
            Role::Mid,
            QueueType::RankedSolo,
            None,
            17,
            BuildDamageStyle::Recommended,
            "16_24",
        )
        .expect("wrapped tuple");
        assert_ahri_build(&from_wrapper);

        let file = json!({ "12": { "17": { "4": [full_tuple(), 123] } } });
        let from_file = decode_ugg_overview_tuple(
            &file,
            103,
            "Ahri",
            Role::Top,
            QueueType::RankedSolo,
            None,
            17,
            BuildDamageStyle::Recommended,
            "16_24",
        )
        .expect("file");
        assert_ahri_build(&from_file);
        assert_eq!(from_file.role, Role::Top);

        let samples = ugg_tuple_samples(&full_tuple());
        assert_eq!(samples.starting_matches, 903);
        assert_eq!(samples.core_matches, 42);
        assert_eq!(samples.overall_matches, 926);
        assert_eq!(samples.fourth_options, 2);
        assert_eq!(samples.fifth_options, 1);
        assert_eq!(samples.sixth_options, 1);
        assert!(!is_insufficient_ugg_sample(&samples));
    }

    fn mini_tuple(perk: u32) -> Value {
        json!([
            [80, 40, 8000, 8100, [perk]],
            [80, 40, [4, 14]],
            [80, 40, [1055]],
            [80, 40, [3031]],
            [80, 40, ["Q", "W"], "Q"],
            [
                [[3031, 40, 80], [3071, 20, 40]],
                [[3031, 10, 20], [3071, 8, 16]],
                [[3089, 4, 8], [3135, 3, 6]]
            ],
            [40, 80],
            false,
            [80, 40, ["5005", "5008", "5011"]]
        ])
    }

    #[test]
    fn falls_back_to_overall_rank_when_bucket_missing() {
        let file = json!({ "12": { "8": { "5": [mini_tuple(333), 1] } } });
        let build = decode_ugg_overview_tuple(
            &file,
            103,
            "Ahri",
            Role::Mid,
            QueueType::RankedSolo,
            None,
            17,
            BuildDamageStyle::Recommended,
            "16_24",
        )
        .expect("overall fallback");
        assert_eq!(build.perk_ids, vec![333]);
        assert_eq!(build.role, Role::Mid);
    }

    #[test]
    fn falls_back_to_available_role_when_requested_role_missing() {
        let file = json!({ "12": { "17": { "3": [mini_tuple(111), 1] } } });
        let build = decode_ugg_overview_tuple(
            &file,
            222,
            "Jinx",
            Role::Mid,
            QueueType::RankedSolo,
            None,
            17,
            BuildDamageStyle::Recommended,
            "16_24",
        )
        .expect("role fallback");
        assert_eq!(build.perk_ids, vec![111]);
        assert_eq!(build.role, Role::Adc);
    }

    fn candidate(
        style: BuildDamageStyle,
        core: Vec<u32>,
        matches: u32,
        situational: usize,
    ) -> UggBuildCandidate {
        let options = (0..situational)
            .map(|index| ItemOption {
                item_id: 3000 + index as u32,
                wins: matches / 2,
                matches,
            })
            .collect();
        UggBuildCandidate {
            build: ChampionBuild {
                champion_id: 103,
                champion_name: "Ahri".into(),
                role: Role::Mid,
                queue: QueueType::RankedSolo,
                opponent_champion_id: None,
                style,
                label: style.label().into(),
                patch: "16_24".into(),
                wins: matches / 2,
                matches,
                primary_style_id: 8000,
                sub_style_id: 8100,
                perk_ids: vec![1],
                stat_shards: vec![5005],
                summoner_spells: [4, 14],
                skill_order: "Q".into(),
                skill_priority: "Q".into(),
                starting_items: vec![1056],
                core_items: core,
                fourth_options: options,
                fifth_options: Vec::new(),
                sixth_options: Vec::new(),
            },
            samples: UggTupleSamples {
                starting_matches: matches,
                core_matches: matches,
                overall_matches: matches,
                fourth_options: situational,
                fifth_options: situational,
                sixth_options: situational,
            },
        }
    }

    #[test]
    fn filters_low_sample_and_thin_situational_lists() {
        let selected = select_ugg_builds(vec![
            candidate(BuildDamageStyle::Recommended, vec![3031], 100, 2),
            candidate(BuildDamageStyle::Ap, vec![3089], 5, 2),
            candidate(BuildDamageStyle::Tank, vec![3068], 100, 0),
        ]);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].style, BuildDamageStyle::Recommended);

        let only_low = select_ugg_builds(vec![candidate(
            BuildDamageStyle::Recommended,
            vec![3031],
            4,
            2,
        )]);
        assert_eq!(only_low.len(), 1);
        assert_eq!(only_low[0].matches, 4);

        let thin = UggTupleSamples {
            starting_matches: 100,
            core_matches: 100,
            overall_matches: 100,
            fourth_options: 1,
            fifth_options: 1,
            sixth_options: 1,
        };
        assert!(is_insufficient_ugg_sample(&thin));
    }

    #[test]
    fn dedupes_by_first_non_boot_and_caps_at_four() {
        let selected = select_ugg_builds(vec![
            candidate(BuildDamageStyle::Recommended, vec![3006, 3031], 100, 2),
            candidate(BuildDamageStyle::Ap, vec![3020, 3031], 90, 2),
            candidate(BuildDamageStyle::Tank, vec![3089], 80, 2),
        ]);
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0].core_items, vec![3006, 3031]);
        assert_eq!(selected[1].core_items, vec![3089]);

        let capped = select_ugg_builds(vec![
            candidate(BuildDamageStyle::Recommended, vec![3031], 100, 2),
            candidate(BuildDamageStyle::Ap, vec![3089], 100, 2),
            candidate(BuildDamageStyle::Tank, vec![3068], 100, 2),
            candidate(BuildDamageStyle::Ad, vec![3071], 100, 2),
            candidate(BuildDamageStyle::Crit, vec![3153], 100, 2),
            candidate(BuildDamageStyle::Lethality, vec![3508], 100, 2),
        ]);
        assert_eq!(capped.len(), 4);
        assert_eq!(
            capped
                .iter()
                .map(|build| build.core_items[0])
                .collect::<Vec<_>>(),
            vec![3031, 3089, 3068, 3071]
        );
    }

    #[test]
    fn parses_match_summary_rank_and_champion_pool() {
        let catalog = ChampionCatalog::default();
        let row = json!({
            "matchId": 8421752997u64,
            "win": true,
            "championId": 3,
            "kills": 7,
            "deaths": 4,
            "assists": 6,
            "cs": 123,
            "jungleCs": 4,
            "gold": 8205,
            "damage": 13660,
            "visionScore": 11,
            "killParticipation": 45,
            "level": 12,
            "items": [3152, 0, 2055],
            "role": 5,
            "queueType": "ranked_solo_5x5",
            "matchDuration": 1011,
            "matchCreationTime": 1792168583474i64,
            "psHardCarry": 80,
            "psTeamPlay": 86,
            "lpInfo": { "lp": 19 },
            "teamA": [{ "championId": 42, "role": 3, "teamId": 100, "riotUserName": "Peyz", "riotTagLine": "KR11" }],
            "teamB": [{ "championId": 3, "role": 5, "teamId": 200, "riotUserName": "Hide on bush", "riotTagLine": "KR1" }]
        });
        let summary = parse_ugg_match(&row, Region::Kr, &catalog).unwrap();
        assert_eq!(summary.match_id, "8421752997");
        assert!(summary.win);
        assert!(!summary.is_remake);
        assert_eq!(summary.role, Role::Mid);
        assert_eq!(summary.queue, QueueType::RankedSolo);
        assert_eq!(summary.carry_score, Some(83));
        assert_eq!(summary.lp_delta, Some(19));
        assert_eq!(summary.items, vec![3152, 2055]);
        assert_eq!(summary.participants.len(), 2);
        assert_eq!(summary.participants[0].riot_name, "Peyz");
        assert!((summary.kill_participation - 45.0).abs() < 0.01);

        let remake = json!({
            "matchId": "1",
            "win": false,
            "championId": 1,
            "matchDuration": 200,
            "psHardCarry": null,
            "lpInfo": null,
            "role": 4,
            "queueType": "normal_aram"
        });
        let remake = parse_ugg_match(&remake, Region::Kr, &catalog).unwrap();
        assert!(remake.is_remake);
        assert_eq!(remake.carry_score, None);
        assert_eq!(remake.lp_delta, None);
        assert_eq!(remake.queue, QueueType::Aram);
        assert_eq!(remake.role, Role::Top);

        let ranks = parse_rank_scores(&json!([
            { "queueType": "ranked_solo_5x5", "tier": "diamond", "rank": "I", "lp": 75, "wins": 448, "losses": 371 },
            { "queueType": "", "tier": "", "rank": "", "lp": 0, "wins": 0, "losses": 0 }
        ]));
        assert_eq!(ranks.len(), 1);
        assert_eq!(ranks[0].tier, "DIAMOND");
        assert_eq!(ranks[0].division, "I");
        assert_eq!(ranks[0].lp, 75);
        assert_eq!(ranks[0].queue, QueueType::RankedSolo);

        let stats = json!({
            "mid": [{ "basicChampionPerformances": [
                { "championId": 777, "kills": 300, "deaths": 270, "assists": 362, "cs": 14562, "gold": 720160, "damage": 1501704, "wins": 30, "totalMatches": 61 },
                { "championId": 13, "kills": 10, "deaths": 8, "assists": 12, "cs": 400, "gold": 20000, "damage": 30000, "wins": 2, "totalMatches": 4 }
            ]}]
        });
        let pool = pool_from_stats(Some(&stats), &catalog);
        assert_eq!(pool[0].champion_id, 777);
        assert_eq!(pool[0].games, 61);
        assert!((pool[0].avg_kills - (300.0 / 61.0)).abs() < 0.01);
        assert_eq!(pool[1].champion_id, 13);
    }

    #[test]
    fn selects_the_newest_patch_with_an_overview_hash() {
        let flat = json!({
            "15_24": { "overview": "1.5.0" },
            "16_9": { "overview": "1.5.0" },
            "16_24": { "overview": "1.5.0.json" },
            "note": { "overview": "skip" }
        });
        assert_eq!(
            select_latest_patch(&flat).unwrap(),
            ("16_24".to_string(), "1.5.0".to_string())
        );

        let wrapped = json!({ "versions": { "14_1": { "overview": "1.4.0" }, "14_10": { "overview": "1.5.0" } } });
        assert_eq!(select_latest_patch(&wrapped).unwrap().0, "14_10");
    }
}
