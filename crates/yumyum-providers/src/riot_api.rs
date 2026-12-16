//! Official Riot Games API provider (`account-v1`, `summoner-v4`, `league-v4`, `match-v5`, `spectator-v5`, TFT).

use crate::live_scheduler::LiveDataSource;
use crate::util::{
    build_http_client, json_f64, json_i64, json_str, json_u32, json_u64, normalize_duration_secs,
    normalize_epoch_ms, now_epoch_secs,
};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use rustc_hash::FxHashMap;
use serde_json::Value;
use std::sync::{Arc, RwLock};
use yumyum_core::{
    ChampionCatalog, ChampionPoolEntry, GameId, LiveGameScouting, LiveScoutingPlayer, MatchDetail,
    MatchParticipant, MatchPlayerDetail, MatchSummary, PlayerProfile, ProfileProvider, QueueType,
    RankedEntry, Region, RiotId, Role, SpectatorGame, SpectatorParticipant, TeamObjectives,
    TeamSide, derive_local_player_tags,
};
use yumyum_storage::Storage;

/// A Riot HTTP failure that keeps the rate-limit delay separate from other errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RiotApiError {
    RateLimited { retry_after_secs: u64 },
    NotFound,
    Unauthorized,
    Other(String),
}

impl std::fmt::Display for RiotApiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RateLimited { retry_after_secs } => write!(
                formatter,
                "Riot API rate limit reached (429), retry after {retry_after_secs}s"
            ),
            Self::NotFound => write!(formatter, "Riot API returned 404"),
            Self::Unauthorized => write!(
                formatter,
                "Riot API key was rejected. Generate a new key in the Riot Developer Portal."
            ),
            Self::Other(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for RiotApiError {}

const RECENT_MATCH_COUNT: usize = 15;
const MATCH_FETCH_CONCURRENCY: usize = 4;

/// Official Riot developer-API provider. Requires the caller's `X-Riot-Token`.
#[derive(Clone)]
pub struct RiotApiProvider {
    api_key: String,
    client: reqwest::Client,
    champions: Arc<RwLock<ChampionCatalog>>,
    storage: Option<Storage>,
}

impl RiotApiProvider {
    pub fn new(api_key: impl Into<String>, champions: Arc<RwLock<ChampionCatalog>>) -> Self {
        Self::with_client(api_key, build_http_client(), champions)
    }

    pub fn with_client(
        api_key: impl Into<String>,
        client: reqwest::Client,
        champions: Arc<RwLock<ChampionCatalog>>,
    ) -> Self {
        Self {
            api_key: api_key.into(),
            client,
            champions,
            storage: None,
        }
    }

    /// Resolves a Riot ID to a puuid through account-v1. Live scouting uses this
    /// before Spectator-V5 and never falls back to a third-party API.
    pub async fn puuid_for(&self, riot_id: &RiotId) -> Result<String, RiotApiError> {
        let url = Self::account_url(riot_id.region, &riot_id.game_name, &riot_id.tag_line);
        let Some(body) = self.riot_exchange(&url).await? else {
            return Err(RiotApiError::NotFound);
        };
        let puuid = json_str(body.get("puuid")).trim();
        if puuid.is_empty() {
            return Err(RiotApiError::Other(format!(
                "Riot account-v1 did not return a puuid for {}.",
                riot_id.display()
            )));
        }
        Ok(puuid.to_string())
    }

    /// Shares Match-V5 payloads with Profile and the Live tab.
    pub fn with_storage(mut self, storage: Storage) -> Self {
        self.storage = Some(storage);
        self
    }

    fn platform_base(region: Region) -> String {
        format!("https://{}.api.riotgames.com", region.platform_id())
    }

    fn regional_base(region: Region) -> String {
        format!("https://{}.api.riotgames.com", region.regional_routing())
    }

    fn account_url(region: Region, game_name: &str, tag_line: &str) -> String {
        format!(
            "{}/riot/account/v1/accounts/by-riot-id/{}/{}",
            Self::regional_base(region),
            urlencoding::encode(game_name),
            urlencoding::encode(tag_line)
        )
    }

    async fn riot_get(&self, url: &str) -> Result<Option<Value>> {
        self.riot_exchange(url)
            .await
            .map_err(|error| anyhow!(error.to_string()))
    }

    pub(crate) async fn riot_exchange(&self, url: &str) -> Result<Option<Value>, RiotApiError> {
        let response = self
            .client
            .get(url)
            .header("X-Riot-Token", &self.api_key)
            .send()
            .await
            .map_err(|error| {
                RiotApiError::Other(format!("Riot API request failed for {url}: {error}"))
            })?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(RiotApiError::RateLimited {
                retry_after_secs: retry_after_secs(response.headers()),
            });
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(RiotApiError::Unauthorized);
        }
        if !status.is_success() {
            return Err(RiotApiError::Other(format!(
                "Riot API returned {status} for {url}"
            )));
        }
        let body = response.json().await.map_err(|error| {
            RiotApiError::Other(format!("Riot API returned invalid JSON for {url}: {error}"))
        })?;
        Ok(Some(body))
    }

    async fn riot_get_required(&self, url: &str) -> Result<Value> {
        self.riot_get(url)
            .await?
            .ok_or_else(|| anyhow!("Riot API returned 404 for {url}"))
    }

    async fn fetch_match_bodies(&self, region: Region, urls: &[String]) -> Vec<Value> {
        let mut bodies = Vec::with_capacity(urls.len());
        for chunk in urls.chunks(MATCH_FETCH_CONCURRENCY) {
            let batch = self.fetch_match_chunk(region, chunk).await;
            for (url, result) in chunk.iter().zip(batch) {
                match result {
                    Ok(Some(body)) => bodies.push(body),
                    Ok(None) => tracing::warn!(url, "skipping Riot match that returned 404"),
                    Err(error) => tracing::warn!(url, error = %error, "skipping Riot match detail"),
                }
            }
        }
        bodies
    }

    async fn fetch_match_chunk(
        &self,
        region: Region,
        urls: &[String],
    ) -> Vec<Result<Option<Value>>> {
        match urls.len() {
            0 => Vec::new(),
            1 => vec![self.fetch_one_match(region, &urls[0]).await],
            2 => {
                let (first, second) = tokio::join!(
                    self.fetch_one_match(region, &urls[0]),
                    self.fetch_one_match(region, &urls[1])
                );
                vec![first, second]
            }
            3 => {
                let (first, second, third) = tokio::join!(
                    self.fetch_one_match(region, &urls[0]),
                    self.fetch_one_match(region, &urls[1]),
                    self.fetch_one_match(region, &urls[2])
                );
                vec![first, second, third]
            }
            _ => {
                let (first, second, third, fourth) = tokio::join!(
                    self.fetch_one_match(region, &urls[0]),
                    self.fetch_one_match(region, &urls[1]),
                    self.fetch_one_match(region, &urls[2]),
                    self.fetch_one_match(region, &urls[3])
                );
                vec![first, second, third, fourth]
            }
        }
    }

    async fn fetch_one_match(&self, region: Region, url: &str) -> Result<Option<Value>> {
        let match_id = url
            .rsplit('/')
            .next()
            .unwrap_or(url)
            .split('?')
            .next()
            .unwrap_or(url);
        if let Some(storage) = &self.storage
            && let Ok(Some(json)) = storage.get_cached_match(match_id)
            && let Ok(value) = serde_json::from_str::<Value>(&json)
        {
            return Ok(Some(value));
        }
        let body = self.riot_get(url).await?;
        if let (Some(storage), Some(body)) = (&self.storage, &body)
            && let Ok(json) = serde_json::to_string(body)
        {
            let _ = storage.upsert_cached_match(match_id, region, &json);
        }
        Ok(body)
    }

    pub async fn fetch_match_detail(
        &self,
        riot_id: &RiotId,
        match_id: &str,
    ) -> Result<MatchDetail> {
        if self.api_key.trim().is_empty() {
            anyhow::bail!("Riot API key is not set.");
        }
        let url = format!(
            "{}/lol/match/v5/matches/{}",
            Self::regional_base(riot_id.region),
            urlencoding::encode(match_id)
        );
        let body = self.riot_get_required(&url).await?;
        let catalog = self.champions.read().unwrap_or_else(|e| e.into_inner());
        parse_riot_match_detail(&body, match_id, riot_id, &catalog)
            .ok_or_else(|| anyhow!("Riot match-v5 payload for {match_id} had no participants"))
    }
}

#[async_trait]
impl ProfileProvider for RiotApiProvider {
    fn name(&self) -> &'static str {
        "riot-api"
    }

    async fn fetch_profile(&self, riot_id: &RiotId, game: GameId) -> Result<PlayerProfile> {
        if self.api_key.trim().is_empty() {
            anyhow::bail!(
                "Riot API key is not set. Add your Riot Games developer key in Settings, or switch the data source to Hybrid or OP.GG."
            );
        }
        let account_url = Self::account_url(riot_id.region, &riot_id.game_name, &riot_id.tag_line);
        let account = self.riot_get(&account_url).await?.ok_or_else(|| {
            anyhow!(
                "No Riot account found for {} on {}.",
                riot_id.display(),
                riot_id.region.short_label()
            )
        })?;
        let puuid = json_str(account.get("puuid"));
        if puuid.is_empty() {
            anyhow::bail!(
                "Riot account-v1 did not return a puuid for {}.",
                riot_id.display()
            );
        }
        let puuid_encoded = urlencoding::encode(puuid);
        let resolved = RiotId::new(
            nonempty(json_str(account.get("gameName")), &riot_id.game_name),
            nonempty(json_str(account.get("tagLine")), &riot_id.tag_line),
            riot_id.region,
        );

        let platform = Self::platform_base(riot_id.region);
        let regional = Self::regional_base(riot_id.region);
        let (summoner_url, league_url, ids_url) = match game {
            GameId::Lol => (
                format!("{platform}/lol/summoner/v4/summoners/by-puuid/{puuid_encoded}"),
                format!("{platform}/lol/league/v4/entries/by-puuid/{puuid_encoded}"),
                format!(
                    "{regional}/lol/match/v5/matches/by-puuid/{puuid_encoded}/ids?start=0&count={RECENT_MATCH_COUNT}"
                ),
            ),
            GameId::Tft => (
                format!("{platform}/tft/summoner/v1/summoners/by-puuid/{puuid_encoded}"),
                format!("{platform}/tft/league/v1/by-puuid/{puuid_encoded}"),
                format!(
                    "{regional}/tft/match/v1/matches/by-puuid/{puuid_encoded}/ids?count={RECENT_MATCH_COUNT}"
                ),
            ),
        };

        let summoner = self.riot_get_required(&summoner_url).await?;
        let league = match self.riot_get(&league_url).await {
            Ok(Some(body)) => parse_league_entries(&body),
            Ok(None) => Vec::new(),
            Err(error) => {
                tracing::warn!(error = %error, "Riot league lookup failed; continuing without ranks");
                Vec::new()
            }
        };
        let ids = match self.riot_get(&ids_url).await {
            Ok(Some(body)) => parse_match_ids(&body),
            Ok(None) => Vec::new(),
            Err(error) => {
                tracing::warn!(error = %error, "Riot match id lookup failed; continuing without matches");
                Vec::new()
            }
        };
        let match_urls: Vec<String> = ids
            .iter()
            .take(RECENT_MATCH_COUNT)
            .map(|id| match game {
                GameId::Lol => format!(
                    "{regional}/lol/match/v5/matches/{}",
                    urlencoding::encode(id)
                ),
                GameId::Tft => format!(
                    "{regional}/tft/match/v1/matches/{}",
                    urlencoding::encode(id)
                ),
            })
            .collect();
        let bodies = self.fetch_match_bodies(riot_id.region, &match_urls).await;
        let catalog = self
            .champions
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let mut recent_matches = Vec::with_capacity(bodies.len());
        for body in &bodies {
            let parsed = match game {
                GameId::Lol => parse_lol_match(body, puuid, riot_id.region, &catalog),
                GameId::Tft => parse_tft_match(body, puuid, riot_id.region),
            };
            if let Some(summary) = parsed {
                recent_matches.push(summary);
            }
        }
        recent_matches.sort_by_key(|summary| std::cmp::Reverse(summary.creation_epoch_ms));
        let champion_pool = if game == GameId::Tft {
            Vec::new()
        } else {
            pool_from_matches(&recent_matches, &catalog)
        };
        let tags = derive_local_player_tags(&recent_matches, &champion_pool);

        Ok(PlayerProfile {
            game_id: game,
            riot_id: resolved,
            puuid: Some(puuid.to_string()),
            summoner_level: json_u32(summoner.get("summonerLevel")),
            profile_icon_id: json_u32(summoner.get("profileIconId")),
            ranks: league,
            recent_matches,
            champion_pool,
            tags,
            source_label: "Riot API".to_string(),
            updated_at_epoch: now_epoch_secs(),
        })
    }

    async fn fetch_live_scouting(&self, riot_id: &RiotId) -> Result<Option<LiveGameScouting>> {
        if self.api_key.trim().is_empty() {
            anyhow::bail!(
                "Riot API key is not set. Add your Riot Games developer key in Settings, or switch the data source to Hybrid or OP.GG."
            );
        }
        let account = self
            .riot_get(&Self::account_url(
                riot_id.region,
                &riot_id.game_name,
                &riot_id.tag_line,
            ))
            .await?
            .ok_or_else(|| anyhow!("No Riot account found for {}.", riot_id.display()))?;
        let puuid = json_str(account.get("puuid"));
        if puuid.is_empty() {
            anyhow::bail!(
                "Riot account-v1 did not return a puuid for {}.",
                riot_id.display()
            );
        }
        let url = format!(
            "{}/lol/spectator/v5/active-games/by-summoner/{}",
            Self::platform_base(riot_id.region),
            urlencoding::encode(puuid)
        );
        let Some(body) = self.riot_get(&url).await? else {
            return Ok(None);
        };
        let catalog = self
            .champions
            .read()
            .unwrap_or_else(|error| error.into_inner());
        Ok(Some(parse_spectator(&body, riot_id.region, &catalog)))
    }

    async fn search_suggestions(&self, query: &str, region: Region) -> Result<Vec<RiotId>> {
        if self.api_key.trim().is_empty() {
            anyhow::bail!(
                "Riot API key is not set. Add your Riot Games developer key in Settings, or switch the data source to Hybrid or OP.GG."
            );
        }
        let Some(riot_id) = RiotId::parse(query, region) else {
            return Ok(Vec::new());
        };
        let Some(account) = self
            .riot_get(&Self::account_url(
                region,
                &riot_id.game_name,
                &riot_id.tag_line,
            ))
            .await?
        else {
            return Ok(Vec::new());
        };
        let puuid = json_str(account.get("puuid"));
        if puuid.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![RiotId::new(
            nonempty(json_str(account.get("gameName")), &riot_id.game_name),
            nonempty(json_str(account.get("tagLine")), &riot_id.tag_line),
            region,
        )])
    }
}

fn nonempty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

fn parse_match_ids(body: &Value) -> Vec<String> {
    let Some(ids) = body.as_array() else {
        tracing::warn!("Riot match id list was not an array; defaulting to none");
        return Vec::new();
    };
    ids.iter()
        .filter_map(|id| {
            let text = match id {
                Value::String(value) => value.clone(),
                Value::Number(value) => value.to_string(),
                _ => return None,
            };
            if text.is_empty() { None } else { Some(text) }
        })
        .collect()
}

fn parse_league_entries(body: &Value) -> Vec<RankedEntry> {
    if let Some(rows) = body.as_array() {
        rows.iter().filter_map(parse_league_entry).collect()
    } else {
        parse_league_entry(body).into_iter().collect()
    }
}

fn parse_league_entry(row: &Value) -> Option<RankedEntry> {
    let queue_name = json_str(row.get("queueType"));
    let queue = match queue_name {
        "RANKED_SOLO_5x5" => QueueType::RankedSolo,
        "RANKED_FLEX_SR" => QueueType::RankedFlex,
        "RANKED_TFT" => QueueType::TftRanked,
        "RANKED_TFT_DOUBLE_UP" => QueueType::TftDoubleUp,
        "RANKED_TFT_TURBO" => QueueType::TftNormal,
        _ => return None,
    };
    let tier = json_str(row.get("tier"));
    if tier.is_empty() {
        return None;
    }
    Some(RankedEntry {
        queue,
        tier: tier.to_ascii_uppercase(),
        division: json_str(row.get("rank")).to_string(),
        lp: json_i64(row.get("leaguePoints")) as i32,
        wins: json_u32(row.get("wins")),
        losses: json_u32(row.get("losses")),
    })
}

pub(crate) fn parse_lol_match(
    body: &Value,
    puuid: &str,
    _region: Region,
    catalog: &ChampionCatalog,
) -> Option<MatchSummary> {
    let info = body.get("info")?;
    let participants = info.get("participants")?.as_array()?;
    let player = participants
        .iter()
        .find(|participant| json_str(participant.get("puuid")) == puuid)?;
    let team_id = json_u32(player.get("teamId"));
    let team_kills: u32 = participants
        .iter()
        .filter(|participant| json_u32(participant.get("teamId")) == team_id)
        .map(|participant| json_u32(participant.get("kills")))
        .sum();
    let kills = json_u32(player.get("kills"));
    let assists = json_u32(player.get("assists"));
    let kill_participation = if let Some(fraction) = player.pointer("/challenges/killParticipation")
    {
        let value = json_f64(Some(fraction));
        if value <= 1.0 { value * 100.0 } else { value }
    } else if team_kills > 0 {
        100.0 * f64::from(kills + assists) / f64::from(team_kills)
    } else {
        0.0
    };
    let duration = normalize_duration_secs(json_u32(info.get("gameDuration")));
    let early_surrender = info
        .get("gameEndedInEarlySurrender")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || player
            .get("gameEndedInEarlySurrender")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let champion_id = json_u32(player.get("championId"));
    let champion_name = nonempty(
        json_str(player.get("championName")),
        catalog.name(champion_id),
    )
    .to_string();
    let items = (0..6)
        .filter_map(|slot| {
            let id = json_u32(player.get(format!("item{slot}")));
            if id == 0 { None } else { Some(id) }
        })
        .collect();
    let trinket_id = json_u32(player.get("item6"));
    let summoner_spells = [
        json_u32(player.get("summoner1Id")),
        json_u32(player.get("summoner2Id")),
    ];
    let keystone_id = {
        let perk = json_u32(player.pointer("/perks/styles/0/selections/0/perk"));
        if perk != 0 {
            perk
        } else {
            json_u32(player.pointer("/perks/styles/0/style"))
        }
    };
    let sub_style_id = json_u32(player.pointer("/perks/styles/1/style"));
    let max_multikill = json_u32(player.get("largestMultiKill"));
    let roster = participants
        .iter()
        .map(|participant| {
            let champion_id = json_u32(participant.get("championId"));
            MatchParticipant {
                riot_name: json_str(participant.get("riotIdGameName")).to_string(),
                tag_line: json_str(participant.get("riotIdTagline")).to_string(),
                champion_id,
                champion_name: nonempty(
                    json_str(participant.get("championName")),
                    catalog.name(champion_id),
                )
                .to_string(),
                team_id: json_u32(participant.get("teamId")),
                role: role_from_participant(participant),
            }
        })
        .collect();
    let match_id = json_str(body.pointer("/metadata/matchId"));
    let match_id = if match_id.is_empty() {
        json_i64(info.get("gameId")).to_string()
    } else {
        match_id.to_string()
    };

    Some(MatchSummary {
        match_id,
        game_id: GameId::Lol,
        queue: QueueType::from_queue_id(json_u32(info.get("queueId"))),
        champion_id,
        champion_name,
        role: role_from_participant(player),
        win: player.get("win").and_then(Value::as_bool).unwrap_or(false),
        is_remake: early_surrender || duration <= 270,
        kills,
        deaths: json_u32(player.get("deaths")),
        assists,
        cs: json_u32(player.get("totalMinionsKilled")),
        jungle_cs: json_u32(player.get("neutralMinionsKilled")),
        gold: json_u32(player.get("goldEarned")),
        damage: json_u32(player.get("totalDamageDealtToChampions")),
        vision_score: json_u32(player.get("visionScore")),
        kill_participation: kill_participation as f32,
        level: json_u32(player.get("champLevel")),
        duration_secs: duration,
        creation_epoch_ms: normalize_epoch_ms(json_i64(info.get("gameCreation"))),
        items,
        trinket_id,
        summoner_spells,
        keystone_id,
        sub_style_id,
        max_multikill,
        version: {
            let gv = json_str(info.get("gameVersion"));
            let mut parts = gv.split('.');
            match (parts.next(), parts.next()) {
                (Some(maj), Some(min)) if !maj.is_empty() && !min.is_empty() => {
                    format!("{maj}_{min}")
                }
                _ => String::new(),
            }
        },
        lp_delta: None,
        carry_score: None,
        participants: roster,
    })
}

fn parse_riot_match_detail(
    body: &Value,
    match_id: &str,
    riot_id: &RiotId,
    catalog: &ChampionCatalog,
) -> Option<MatchDetail> {
    let info = body.get("info")?;
    let participants = info.get("participants")?.as_array()?;
    if participants.is_empty() {
        return None;
    }

    let mut winning_team = 0u32;
    let mut team_blue = TeamObjectives::default();
    let mut team_red = TeamObjectives::default();
    let mut bans_blue = Vec::new();
    let mut bans_red = Vec::new();

    if let Some(teams) = info.get("teams").and_then(Value::as_array) {
        for team in teams {
            let tid = json_u32(team.get("teamId"));
            if team.get("win").and_then(Value::as_bool).unwrap_or(false) {
                winning_team = tid;
            }
            let obj = team.get("objectives");
            let parsed = TeamObjectives {
                kills: json_u32(obj.and_then(|o| o.pointer("/champion/kills"))),
                gold: 0,
                barons: json_u32(obj.and_then(|o| o.pointer("/baron/kills"))),
                dragons: json_u32(obj.and_then(|o| o.pointer("/dragon/kills"))),
                heralds: json_u32(obj.and_then(|o| o.pointer("/riftHerald/kills"))),
                towers: json_u32(obj.and_then(|o| o.pointer("/tower/kills"))),
                inhibitors: json_u32(obj.and_then(|o| o.pointer("/inhibitor/kills"))),
                hordes: json_u32(obj.and_then(|o| o.pointer("/horde/kills"))),
                atakhan: json_u32(obj.and_then(|o| o.pointer("/atakhan/kills"))),
            };
            let bans: Vec<u32> = team
                .get("bans")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|b| json_u32(b.get("championId")))
                        .filter(|&id| id > 0)
                        .collect()
                })
                .unwrap_or_default();
            if tid == 100 {
                team_blue = parsed;
                bans_blue = bans;
            } else {
                team_red = parsed;
                bans_red = bans;
            }
        }
    }

    let mut team_totals: FxHashMap<u32, (u32, u32, u32)> = FxHashMap::default();
    for p in participants {
        let tid = json_u32(p.get("teamId"));
        let entry = team_totals.entry(tid).or_default();
        entry.0 += json_u32(p.get("kills"));
        entry.1 += json_u32(p.get("totalDamageDealtToChampions"));
        entry.2 += json_u32(p.get("goldEarned"));
    }
    team_blue.gold = team_totals.get(&100).map(|t| t.2).unwrap_or(0);
    team_red.gold = team_totals.get(&200).map(|t| t.2).unwrap_or(0);
    if team_blue.kills == 0 {
        team_blue.kills = team_totals.get(&100).map(|t| t.0).unwrap_or(0);
    }
    if team_red.kills == 0 {
        team_red.kills = team_totals.get(&200).map(|t| t.0).unwrap_or(0);
    }

    let mut primary_style = 0u32;
    let mut sub_style = 0u32;
    let mut runes = Vec::new();
    let mut stat_shards = Vec::new();
    let mut players = Vec::with_capacity(participants.len());

    for p in participants {
        let tid = json_u32(p.get("teamId"));
        let riot_name = json_str(p.get("riotIdGameName")).to_string();
        let tag_line = json_str(p.get("riotIdTagline")).to_string();
        let champion_id = json_u32(p.get("championId"));
        let kills = json_u32(p.get("kills"));
        let deaths = json_u32(p.get("deaths"));
        let assists = json_u32(p.get("assists"));
        let damage = json_u32(p.get("totalDamageDealtToChampions"));
        let gold = json_u32(p.get("goldEarned"));

        let mut items = Vec::new();
        for slot in 0..6 {
            let id = json_u32(p.get(format!("item{slot}")));
            if id > 0 {
                items.push(id);
            }
        }
        let trinket_id = json_u32(p.get("item6"));
        let styles = p.pointer("/perks/styles").and_then(Value::as_array);
        let p_primary = styles
            .and_then(|s| s.first())
            .map(|s| json_u32(s.get("style")))
            .unwrap_or(0);
        let keystone_id = styles
            .and_then(|s| s.first())
            .and_then(|s| s.get("selections"))
            .and_then(Value::as_array)
            .and_then(|sel| sel.first())
            .map(|sel| json_u32(sel.get("perk")))
            .unwrap_or(0);
        let sub_style_id = styles
            .and_then(|s| s.get(1))
            .map(|s| json_u32(s.get("style")))
            .unwrap_or(0);

        if riot_name.eq_ignore_ascii_case(&riot_id.game_name)
            && (tag_line.is_empty() || tag_line.eq_ignore_ascii_case(&riot_id.tag_line))
        {
            primary_style = p_primary;
            sub_style = sub_style_id;
            if let Some(styles) = styles {
                for style in styles {
                    if let Some(sels) = style.get("selections").and_then(Value::as_array) {
                        for sel in sels {
                            let perk = json_u32(sel.get("perk"));
                            if perk > 0 {
                                runes.push(perk);
                            }
                        }
                    }
                }
            }
            if let Some(stat_perks) = p.pointer("/perks/statPerks") {
                for key in ["offense", "flex", "defense"] {
                    let id = json_u32(stat_perks.get(key));
                    if id > 0 {
                        stat_shards.push(id);
                    }
                }
            }
        }

        let (t_kills, t_dmg, t_gold) = team_totals.get(&tid).copied().unwrap_or((0, 0, 0));
        players.push(MatchPlayerDetail {
            riot_name,
            tag_line,
            champion_id,
            champion_name: catalog.name(champion_id).to_string(),
            team_id: tid,
            role: role_from_participant(p),
            level: json_u32(p.get("champLevel")),
            kills,
            deaths,
            assists,
            cs: json_u32(p.get("totalMinionsKilled")),
            jungle_cs: json_u32(p.get("neutralMinionsKilled")),
            gold,
            damage,
            damage_taken: json_u32(p.get("totalDamageTaken")),
            wards_placed: json_u32(p.get("wardsPlaced")),
            control_wards: json_u32(p.get("visionWardsBoughtInGame")),
            total_heal: json_u32(p.get("totalHeal")),
            cc_time: json_u32(p.get("timeCCingOthers")),
            items,
            trinket_id,
            role_bound_item: 0,
            summoner_spells: [
                json_u32(p.get("summoner1Id")),
                json_u32(p.get("summoner2Id")),
            ],
            keystone_id,
            sub_style_id,
            rank_tier: None,
            rank_division: None,
            carry_score: None,
            op_score_rank: None,
            damage_share: (t_dmg > 0).then(|| 100.0 * damage as f32 / t_dmg as f32),
            gold_share: (t_gold > 0).then(|| 100.0 * gold as f32 / t_gold as f32),
            kill_participation: (t_kills > 0)
                .then(|| 100.0 * (kills + assists) as f32 / t_kills as f32),
        });
    }

    Some(MatchDetail {
        match_id: match_id.to_string(),
        winning_team,
        team_blue,
        team_red,
        players,
        primary_style,
        sub_style,
        runes,
        stat_shards,
        skill_path: Vec::new(),
        gold_diff_frames: Vec::new(),
        average_tier: None,
        bans_blue,
        bans_red,
        op_score_timeline: Vec::new(),
    })
}

fn role_from_participant(participant: &Value) -> Role {
    let position = json_str(participant.get("individualPosition"));
    if !position.is_empty() && !position.eq_ignore_ascii_case("INVALID") {
        return Role::from_riot_str(position);
    }
    let team_position = json_str(participant.get("teamPosition"));
    if !team_position.is_empty() && !team_position.eq_ignore_ascii_case("INVALID") {
        return Role::from_riot_str(team_position);
    }
    Role::from_riot_str(json_str(participant.get("role")))
}

pub(crate) fn parse_tft_match(body: &Value, puuid: &str, _region: Region) -> Option<MatchSummary> {
    let info = body.get("info")?;
    let participants = info.get("participants")?.as_array()?;
    let player = participants
        .iter()
        .find(|participant| json_str(participant.get("puuid")) == puuid)?;
    let placement = json_u32(player.get("placement"));
    let duration = normalize_duration_secs(
        json_u32(info.get("game_length")).max(json_f64(info.get("game_length")) as u32),
    );
    let match_id = json_str(body.pointer("/metadata/match_id"));
    Some(MatchSummary {
        match_id: if match_id.is_empty() {
            "tft".to_string()
        } else {
            match_id.to_string()
        },
        game_id: GameId::Tft,
        queue: QueueType::from_queue_id(json_u32(info.get("queue_id"))),
        champion_id: 0,
        champion_name: if placement == 0 {
            "TFT".to_string()
        } else {
            format!("#{placement}")
        },
        role: Role::None,
        win: (1..=4).contains(&placement),
        is_remake: false,
        kills: json_u32(player.get("players_eliminated")),
        deaths: 0,
        assists: 0,
        cs: 0,
        jungle_cs: 0,
        gold: json_u32(player.get("gold_left")),
        damage: json_u32(player.get("total_damage_to_players")),
        vision_score: 0,
        kill_participation: 0.0,
        level: json_u32(player.get("level")),
        duration_secs: duration,
        creation_epoch_ms: normalize_epoch_ms(json_i64(info.get("game_datetime"))),
        items: Vec::new(),
        trinket_id: 0,
        summoner_spells: [0, 0],
        keystone_id: 0,
        sub_style_id: 0,
        max_multikill: 0,
        version: String::new(),
        lp_delta: None,
        carry_score: None,
        participants: Vec::new(),
    })
}

pub(crate) fn parse_spectator(
    body: &Value,
    region: Region,
    catalog: &ChampionCatalog,
) -> LiveGameScouting {
    let game = parse_spectator_game(body, region, catalog);
    let mut team_order = Vec::new();
    let mut team_chaos = Vec::new();
    for player in game.participants {
        let row = LiveScoutingPlayer {
            riot_id: player.riot_id,
            champion_id: player.champion_id,
            champion_name: player.champion_name,
            role: Role::None,
            on_role: true,
            rank: None,
            champ_wins: 0,
            champ_losses: 0,
            tags: Vec::new(),
            is_anonymous: player.is_hidden,
        };
        if player.team == TeamSide::Chaos {
            team_chaos.push(row);
        } else {
            team_order.push(row);
        }
    }
    LiveGameScouting {
        queue: game.queue,
        game_length_secs: game.game_length_secs,
        team_order,
        team_chaos,
    }
}

pub(crate) fn parse_spectator_game(
    body: &Value,
    region: Region,
    catalog: &ChampionCatalog,
) -> SpectatorGame {
    let mut participants = Vec::new();
    if let Some(rows) = body.get("participants").and_then(Value::as_array) {
        for participant in rows {
            let champion_id = json_u32(participant.get("championId"));
            let perks = participant.get("perks");
            let keystone = perks
                .and_then(|perks| perks.get("perkIds"))
                .and_then(Value::as_array)
                .and_then(|ids| ids.first())
                .map(|value| json_u32(Some(value)))
                .unwrap_or(0);
            participants.push(SpectatorParticipant {
                puuid: json_str(participant.get("puuid")).trim().to_string(),
                riot_id: spectator_riot_id(participant, region),
                champion_id,
                champion_name: catalog.name(champion_id).to_string(),
                team: if json_u32(participant.get("teamId")) == 200 {
                    TeamSide::Chaos
                } else {
                    TeamSide::Order
                },
                spells: [
                    json_u32(participant.get("spell1Id")),
                    json_u32(participant.get("spell2Id")),
                ],
                keystone_id: keystone,
                sub_style_id: json_u32(perks.and_then(|perks| perks.get("perkSubStyle"))),
                is_hidden: spectator_hidden(participant),
            });
        }
    }
    SpectatorGame {
        game_id: json_u64(body.get("gameId")),
        region,
        queue: QueueType::from_queue_id(json_u32(body.get("gameQueueConfigId"))),
        game_length_secs: json_u32(body.get("gameLength")),
        participants,
    }
}

fn spectator_hidden(participant: &Value) -> bool {
    if participant
        .get("bot")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    if json_str(participant.get("puuid")).trim().is_empty() {
        return true;
    }
    let riot_id = participant
        .get("riotId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let game_name = json_str(participant.get("riotIdGameName")).trim();
    let summoner = json_str(participant.get("summonerName")).trim();
    riot_id.is_empty() && game_name.is_empty() && summoner.is_empty()
}

pub(crate) fn retry_after_secs(headers: &reqwest::header::HeaderMap) -> u64 {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(1)
}

fn spectator_riot_id(participant: &Value, region: Region) -> RiotId {
    if let Some(riot_id) = participant.get("riotId").and_then(Value::as_str)
        && let Some(parsed) = RiotId::parse(riot_id, region)
    {
        return parsed;
    }
    let name = nonempty(
        json_str(participant.get("riotIdGameName")),
        nonempty(json_str(participant.get("summonerName")), "Player"),
    );
    let tag = json_str(participant.get("riotIdTagline"));
    RiotId::new(name, tag, region)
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
    let mut pool: Vec<ChampionPoolEntry> = totals
        .into_iter()
        .filter(|(_, totals)| totals.games > 0)
        .map(|(champion_id, totals)| {
            let divisor = totals.games as f32;
            ChampionPoolEntry {
                champion_id,
                champion_name: catalog.name(champion_id).to_string(),
                games: totals.games,
                wins: totals.wins,
                avg_kills: (totals.kills as f32) / divisor,
                avg_deaths: (totals.deaths as f32) / divisor,
                avg_assists: (totals.assists as f32) / divisor,
                avg_cs: (totals.cs as f32) / divisor,
                avg_gold: (totals.gold as f32) / divisor,
                avg_damage: (totals.damage as f32) / divisor,
            }
        })
        .collect();
    pool.sort_by(|left, right| {
        right
            .games
            .cmp(&left.games)
            .then(left.champion_id.cmp(&right.champion_id))
    });
    pool
}

#[async_trait]
impl LiveDataSource for RiotApiProvider {
    async fn spectator(
        &self,
        region: Region,
        puuid: &str,
    ) -> Result<Option<SpectatorGame>, RiotApiError> {
        let url = format!(
            "{}/lol/spectator/v5/active-games/by-summoner/{}",
            Self::platform_base(region),
            urlencoding::encode(puuid)
        );
        let Some(body) = self.riot_exchange(&url).await? else {
            return Ok(None);
        };
        let catalog = self
            .champions
            .read()
            .unwrap_or_else(|error| error.into_inner());
        Ok(Some(parse_spectator_game(&body, region, &catalog)))
    }

    async fn league_entries(
        &self,
        region: Region,
        puuid: &str,
    ) -> Result<Vec<RankedEntry>, RiotApiError> {
        let url = format!(
            "{}/lol/league/v4/entries/by-puuid/{}",
            Self::platform_base(region),
            urlencoding::encode(puuid)
        );
        let Some(body) = self.riot_exchange(&url).await? else {
            return Ok(Vec::new());
        };
        Ok(parse_league_entries(&body))
    }

    async fn match_ids(
        &self,
        region: Region,
        puuid: &str,
        queue: Option<u32>,
    ) -> Result<Vec<String>, RiotApiError> {
        let filter = match queue {
            Some(queue_id) => format!("&queue={queue_id}"),
            None => String::new(),
        };
        let url = format!(
            "{}/lol/match/v5/matches/by-puuid/{}/ids?start=0&count=20{filter}",
            Self::regional_base(region),
            urlencoding::encode(puuid)
        );
        let Some(body) = self.riot_exchange(&url).await? else {
            return Ok(Vec::new());
        };
        Ok(parse_match_ids(&body))
    }

    async fn match_json(
        &self,
        region: Region,
        match_id: &str,
    ) -> Result<Option<Value>, RiotApiError> {
        if let Some(storage) = &self.storage
            && let Ok(Some(json)) = storage.get_cached_match(match_id)
            && let Ok(value) = serde_json::from_str::<Value>(&json)
        {
            return Ok(Some(value));
        }
        let url = format!(
            "{}/lol/match/v5/matches/{}",
            Self::regional_base(region),
            urlencoding::encode(match_id)
        );
        let body = self.riot_exchange(&url).await?;
        if let (Some(storage), Some(body)) = (&self.storage, &body)
            && let Ok(json) = serde_json::to_string(body)
        {
            let _ = storage.upsert_cached_match(match_id, region, &json);
        }
        Ok(body)
    }

    async fn mastery(
        &self,
        region: Region,
        puuid: &str,
        champion_id: u32,
    ) -> Result<Option<(u32, u64)>, RiotApiError> {
        let url = format!(
            "{}/lol/champion-mastery/v4/champion-masteries/by-puuid/{}/by-champion/{champion_id}",
            Self::platform_base(region),
            urlencoding::encode(puuid)
        );
        let Some(body) = self.riot_exchange(&url).await? else {
            return Ok(None);
        };
        Ok(crate::live_scheduler::mastery_from_json(&body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lol_match_league_entry_and_spectator() {
        let catalog = ChampionCatalog::default();
        let perks = serde_json::json!({
            "styles": [
                { "style": 8200, "selections": [{ "perk": 8230 }] },
                { "style": 8400, "selections": [] }
            ]
        });
        let body = serde_json::json!({
            "metadata": { "matchId": "KR_8421752997" },
            "info": {
                "queueId": 420,
                "gameDuration": 1011,
                "gameCreation": 1792168583474i64,
                "gameEndedInEarlySurrender": false,
                "participants": [
                    {
                        "puuid": "abc",
                        "riotIdGameName": "Hide on bush",
                        "riotIdTagline": "KR1",
                        "championId": 3,
                        "championName": "Galio",
                        "teamId": 200,
                        "individualPosition": "MIDDLE",
                        "win": true,
                        "kills": 7,
                        "deaths": 4,
                        "assists": 6,
                        "totalMinionsKilled": 123,
                        "neutralMinionsKilled": 4,
                        "goldEarned": 8205,
                        "totalDamageDealtToChampions": 13660,
                        "visionScore": 11,
                        "champLevel": 12,
                        "item0": 3152,
                        "item1": 0,
                        "item2": 2055,
                        "item6": 3364,
                        "summoner1Id": 12,
                        "summoner2Id": 4,
                        "largestMultiKill": 3,
                        "perks": perks,
                        "challenges": { "killParticipation": 0.45 }
                    },
                    {
                        "puuid": "ally",
                        "riotIdGameName": "Kingen",
                        "riotIdTagline": "KR1",
                        "championId": 58,
                        "championName": "Renekton",
                        "teamId": 200,
                        "teamPosition": "TOP",
                        "kills": 1,
                        "win": true
                    }
                ]
            }
        });
        let summary = parse_lol_match(&body, "abc", Region::Kr, &catalog).unwrap();
        assert_eq!(summary.match_id, "KR_8421752997");
        assert_eq!(summary.queue, QueueType::RankedSolo);
        assert_eq!(summary.role, Role::Mid);
        assert_eq!(summary.champion_name, "Galio");
        assert!(summary.win);
        assert!(!summary.is_remake);
        assert_eq!(summary.cs, 123);
        assert_eq!(summary.jungle_cs, 4);
        assert_eq!(summary.items, vec![3152, 2055]);
        assert_eq!(summary.trinket_id, 3364);
        assert_eq!(summary.summoner_spells, [12, 4]);
        assert_eq!(summary.keystone_id, 8230);
        assert_eq!(summary.sub_style_id, 8400);
        assert_eq!(summary.max_multikill, 3);
        assert!((summary.kill_participation - 45.0).abs() < 0.01);
        assert_eq!(summary.participants.len(), 2);
        assert_eq!(summary.creation_epoch_ms, 1792168583474);

        let ranks = parse_league_entries(&serde_json::json!([
            { "queueType": "RANKED_SOLO_5x5", "tier": "DIAMOND", "rank": "I", "leaguePoints": 75, "wins": 10, "losses": 4 },
            { "queueType": "RANKED_FLEX_SR", "tier": "GOLD", "rank": "II", "leaguePoints": 20, "wins": 3, "losses": 3 },
            { "queueType": "CHERRY", "tier": "SILVER", "rank": "I", "leaguePoints": 1, "wins": 1, "losses": 1 }
        ]));
        assert_eq!(ranks.len(), 2);
        assert_eq!(ranks[0].queue, QueueType::RankedSolo);
        assert_eq!(ranks[0].lp, 75);
        assert_eq!(ranks[1].queue, QueueType::RankedFlex);

        let live = parse_spectator(
            &serde_json::json!({
                "gameQueueConfigId": 420,
                "gameLength": 84,
                "participants": [
                    { "teamId": 100, "championId": 103, "riotId": "Faker#KR1" },
                    { "teamId": 200, "championId": 84, "riotIdGameName": "Chovy", "riotIdTagline": "KR1" }
                ]
            }),
            Region::Kr,
            &catalog,
        );
        assert_eq!(live.queue, QueueType::RankedSolo);
        assert_eq!(live.game_length_secs, 84);
        assert_eq!(live.team_order.len(), 1);
        assert_eq!(live.team_order[0].riot_id.display(), "Faker#KR1");
        assert_eq!(live.team_chaos[0].riot_id.game_name, "Chovy");
    }

    #[test]
    fn parses_tft_match_as_placement() {
        let summary = parse_tft_match(
            &serde_json::json!({
                "metadata": { "match_id": "KR_1" },
                "info": {
                    "queue_id": 1100,
                    "game_datetime": 1_700_000_000_000i64,
                    "game_length": 1810.4,
                    "participants": [{
                        "puuid": "tft",
                        "placement": 3,
                        "level": 8,
                        "gold_left": 12,
                        "players_eliminated": 2,
                        "total_damage_to_players": 90
                    }]
                }
            }),
            "tft",
            Region::Kr,
        )
        .unwrap();
        assert_eq!(summary.game_id, GameId::Tft);
        assert_eq!(summary.queue, QueueType::TftRanked);
        assert!(summary.win);
        assert_eq!(summary.champion_name, "#3");
        assert_eq!(summary.kills, 2);
        assert_eq!(summary.level, 8);
        assert_eq!(summary.duration_secs, 1810);
    }

    #[test]
    fn spectator_keeps_puuid_spells_perks_and_hides_streamer_mode() {
        let catalog = ChampionCatalog::default();
        let game = parse_spectator_game(
            &serde_json::json!({
                "gameId": 9876543210u64,
                "gameQueueConfigId": 420,
                "gameLength": 90,
                "participants": [
                    {
                        "puuid": "visible-puuid",
                        "riotId": "Night Courier#YUM",
                        "championId": 98,
                        "teamId": 100,
                        "spell1Id": 4,
                        "spell2Id": 12,
                        "perks": { "perkIds": [8112, 8143], "perkStyle": 8100, "perkSubStyle": 8000 }
                    },
                    {
                        "puuid": "",
                        "championId": 234,
                        "teamId": 200,
                        "bot": false
                    }
                ]
            }),
            Region::Euw1,
            &catalog,
        );
        assert_eq!(game.game_id, 9_876_543_210);
        assert_eq!(game.participants.len(), 2);
        assert_eq!(game.participants[0].puuid, "visible-puuid");
        assert_eq!(game.participants[0].spells, [4, 12]);
        assert_eq!(game.participants[0].keystone_id, 8112);
        assert_eq!(game.participants[0].sub_style_id, 8000);
        assert!(!game.participants[0].is_hidden);
        assert!(game.participants[1].is_hidden);
        let legacy = parse_spectator(
            &serde_json::json!({
                "gameQueueConfigId": 420,
                "gameLength": 1,
                "participants": [{ "teamId": 100, "championId": 1, "riotId": "Named#EUW" }]
            }),
            Region::Euw1,
            &catalog,
        );
        assert!(legacy.team_order[0].is_anonymous);
    }

    #[tokio::test]
    async fn retry_after_header_is_a_rate_limit_error() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            // Drain the request before responding. A partial `try_read` leaves
            // unread bytes in the socket; dropping it then makes Winsock abort
            // the connection with WSAECONNRESET instead of delivering the 429.
            let mut request = [0u8; 4096];
            let mut filled = 0usize;
            while filled < request.len()
                && !request[..filled]
                    .windows(4)
                    .any(|window| window == b"\r\n\r\n")
            {
                match socket.read(&mut request[filled..]).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => filled += read,
                }
            }
            let response = b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 40\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(response).await;
            let _ = socket.flush().await;
            let _ = socket.shutdown().await;
            // Half-close, then wait until the client finishes reading and closes
            // its side. Dropping the socket before that FIN also resets Windows.
            let _ = tokio::time::timeout(std::time::Duration::from_millis(500), async move {
                let mut discard = [0u8; 256];
                while let Ok(read) = socket.read(&mut discard).await {
                    if read == 0 {
                        break;
                    }
                }
            })
            .await;
        });
        let provider = RiotApiProvider::with_client(
            "test-key",
            crate::util::build_http_client(),
            std::sync::Arc::new(std::sync::RwLock::new(ChampionCatalog::default())),
        );
        let error = provider
            .riot_exchange(&format!(
                "http://{address}/lol/spectator/v5/active-games/by-summoner/x"
            ))
            .await
            .unwrap_err();
        assert_eq!(
            error,
            RiotApiError::RateLimited {
                retry_after_secs: 40
            }
        );
    }
}
