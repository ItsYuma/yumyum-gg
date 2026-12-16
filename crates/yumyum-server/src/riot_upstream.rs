//! Riot upstream with a per-host, per-method budget and a small circuit breaker.
//!
//! Match documents are archived after the first successful fetch. A later
//! profile or match request reads SQLite and does not call Riot again.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use bytes::Bytes;
use rustc_hash::FxHashMap;
use serde_json::Value;
use yumyum_core::{
    ChampionCatalog, ChampionPoolEntry, GameId, GoldDiffPoint, LiveGameScouting,
    LiveScoutingPlayer, MatchDetail, MatchParticipant, MatchPlayerDetail, MatchSummary,
    PlayerProfile, QueueType, RankedEntry, Region, RiotId, Role, TeamObjectives,
    TimelinePlayerFrame, YumyumPlayerScoreInput, compute_score_timeline, derive_local_player_tags,
    score_match_players,
};

use crate::cache::{FlightError, etag_for};
use crate::metrics::Metrics;
use crate::store::{DirectoryPlayer, MatchContext, NewArchive, PlayerContext, ServerStore};

const RECENT_MATCHES: usize = 15;
const FAILURES_TO_OPEN: u32 = 5;
const OPEN_FOR: Duration = Duration::from_secs(15);

pub struct PreparedMatch {
    pub detail: MatchDetail,
    pub body: Bytes,
    pub etag: String,
    pub context: MatchContext,
    pub directory: Vec<DirectoryPlayer>,
}

pub struct LiveFetch {
    pub body: Bytes,
    pub game_id: String,
    pub puuids: Vec<String>,
    pub directory: Vec<DirectoryPlayer>,
}

struct ResolvedId {
    puuid: String,
    game_name: String,
    tag_line: String,
}

pub struct RiotUpstream {
    api_key: String,
    platform_override: Option<String>,
    regional_override: Option<String>,
    client: reqwest::Client,
    champions: std::sync::Arc<ArcSwap<ChampionCatalog>>,
    metrics: std::sync::Arc<Metrics>,
    gate: UpstreamGate,
}

impl RiotUpstream {
    pub fn new(
        api_key: impl Into<String>,
        platform_override: Option<String>,
        regional_override: Option<String>,
        champions: std::sync::Arc<ArcSwap<ChampionCatalog>>,
        metrics: std::sync::Arc<Metrics>,
    ) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent("yumyum-server")
            .build()?;
        Ok(Self {
            api_key: api_key.into(),
            platform_override,
            regional_override,
            client,
            champions,
            metrics,
            gate: UpstreamGate::default(),
        })
    }

    pub async fn fetch_profile(
        &self,
        store: &dyn ServerStore,
        riot_id: &RiotId,
        game: GameId,
    ) -> Result<PlayerProfile, FlightError> {
        let identity = self.resolve_identity(store, riot_id).await?;
        let platform = self.platform(riot_id.region);
        let regional = self.regional(riot_id.region);
        let puuid = urlencoding::encode(&identity.puuid);
        let (summoner_url, league_url, ids_url) = match game {
            GameId::Lol => (
                format!("{platform}/lol/summoner/v4/summoners/by-puuid/{puuid}"),
                format!("{platform}/lol/league/v4/entries/by-puuid/{puuid}"),
                format!(
                    "{regional}/lol/match/v5/matches/by-puuid/{puuid}/ids?start=0&count={RECENT_MATCHES}"
                ),
            ),
            GameId::Tft => (
                format!("{platform}/tft/summoner/v1/summoners/by-puuid/{puuid}"),
                format!("{platform}/tft/league/v1/by-puuid/{puuid}"),
                format!(
                    "{regional}/tft/match/v1/matches/by-puuid/{puuid}/ids?count={RECENT_MATCHES}"
                ),
            ),
        };
        let summoner = self
            .get_json(
                &summoner_url,
                if game == GameId::Tft {
                    "tft_summoner"
                } else {
                    "summoner"
                },
            )
            .await?
            .ok_or_else(|| FlightError::not_found("summoner not found"))?;
        let ranks = match self
            .get_json(
                &league_url,
                if game == GameId::Tft {
                    "tft_league"
                } else {
                    "league"
                },
            )
            .await
        {
            Ok(Some(body)) => parse_league_entries(&body),
            Ok(None) => Vec::new(),
            Err(err) => {
                tracing::warn!(error = %err, "league lookup failed");
                Vec::new()
            }
        };
        if !ranks.is_empty() {
            let _ = store
                .put_ranks(&identity.puuid, riot_id.region.platform_id(), &ranks)
                .await;
        }
        let ids = match self
            .get_json(
                &ids_url,
                if game == GameId::Tft {
                    "tft_match_ids"
                } else {
                    "match_ids"
                },
            )
            .await
        {
            Ok(Some(body)) => parse_match_ids(&body),
            _ => Vec::new(),
        };
        let mut recent = Vec::new();
        for match_id in ids.into_iter().take(RECENT_MATCHES) {
            let summary = match game {
                GameId::Lol => {
                    self.summary_from_lol(store, riot_id.region, &match_id, &identity.puuid)
                        .await
                }
                GameId::Tft => {
                    self.summary_from_tft(store, riot_id.region, &match_id, &identity.puuid)
                        .await
                }
            };
            if let Some(summary) = summary {
                recent.push(summary);
            }
        }
        recent.sort_by_key(|summary| std::cmp::Reverse(summary.creation_epoch_ms));
        let catalog = self.champions.load();
        let champion_pool = if game == GameId::Tft {
            Vec::new()
        } else {
            pool_from_matches(&recent, &catalog)
        };
        let tags = derive_local_player_tags(&recent, &champion_pool);
        Ok(PlayerProfile {
            game_id: game,
            riot_id: RiotId::new(identity.game_name, identity.tag_line, riot_id.region),
            puuid: Some(identity.puuid),
            summoner_level: json_u32(summoner.get("summonerLevel")),
            profile_icon_id: json_u32(summoner.get("profileIconId")),
            ranks,
            recent_matches: recent,
            champion_pool,
            tags,
            source_label: "YumYum".to_string(),
            updated_at_epoch: unix_secs(),
        })
    }

    pub async fn fetch_lol_match(
        &self,
        store: &dyn ServerStore,
        region: Region,
        match_id: &str,
        focus: u8,
    ) -> Result<PreparedMatch, FlightError> {
        if let Some(prepared) = self.archived_lol(store, region, match_id).await? {
            return Ok(prepared);
        }
        let regional = self.regional(region);
        let encoded = urlencoding::encode(match_id);
        let match_url = format!("{regional}/lol/match/v5/matches/{encoded}");
        let timeline_url = format!("{match_url}/timeline");
        let body = self
            .get_json(&match_url, "match")
            .await?
            .ok_or_else(|| FlightError::not_found(format!("match {match_id} not found")))?;
        let timeline = match self.get_json(&timeline_url, "timeline").await {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!(error = %err, "timeline lookup failed");
                None
            }
        };
        let catalog = self.champions.load();
        let mut prepared = assemble_lol_match(
            &body,
            timeline.as_ref(),
            match_id,
            focus.max(1),
            region,
            &catalog,
        )
        .ok_or_else(|| FlightError::unavailable(format!("match {match_id} had no participants")))?;
        store
            .put_archived_match(NewArchive {
                match_id: match_id.to_string(),
                region: region.platform_id().to_string(),
                kind: "lol".to_string(),
                body: prepared.body.to_vec(),
                context_json: serde_json::to_string(&prepared.context)
                    .map_err(|err| FlightError::unavailable(err.to_string()))?,
                etag: prepared.etag.clone(),
            })
            .await
            .map_err(|err| FlightError::unavailable(err.to_string()))?;
        if !prepared.directory.is_empty() {
            let _ = store.upsert_directory(&prepared.directory).await;
        }
        prepared.detail.match_id = match_id.to_string();
        Ok(prepared)
    }

    pub async fn fetch_live(
        &self,
        store: &dyn ServerStore,
        riot_id: &RiotId,
    ) -> Result<Option<LiveFetch>, FlightError> {
        let identity = self.resolve_identity(store, riot_id).await?;
        let url = format!(
            "{}/lol/spectator/v5/active-games/by-summoner/{}",
            self.platform(riot_id.region),
            urlencoding::encode(&identity.puuid)
        );
        let Some(body) = self.get_json(&url, "spectator").await? else {
            return Ok(None);
        };
        let catalog = self.champions.load();
        let mut parsed = parse_live(&body, riot_id.region, &catalog);
        let mut directory = Vec::new();
        let participants = body
            .get("participants")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut rank_updates = Vec::new();
        for raw in &participants {
            let puuid = json_str(raw.get("puuid")).to_string();
            let identity = spectator_riot_id(raw, riot_id.region);
            if !puuid.is_empty()
                && let Ok(ranks) = store.get_ranks(&puuid).await
                && let Some(rank) = best_rank(&ranks)
            {
                rank_updates.push((identity.game_name.clone(), identity.tag_line.clone(), rank));
            }
            if !puuid.is_empty() && !identity.game_name.is_empty() {
                directory.push(DirectoryPlayer {
                    region: riot_id.region.platform_id().to_string(),
                    game_name: identity.game_name,
                    tag_line: identity.tag_line,
                    puuid,
                });
            }
        }
        for (game_name, tag_line, rank) in rank_updates {
            let matches = |player: &LiveScoutingPlayer| {
                player.riot_id.game_name.eq_ignore_ascii_case(&game_name)
                    && player.riot_id.tag_line.eq_ignore_ascii_case(&tag_line)
            };
            if let Some(player) = parsed
                .scouting
                .team_order
                .iter_mut()
                .find(|player| matches(player))
            {
                player.rank = Some(rank);
            } else if let Some(player) = parsed
                .scouting
                .team_chaos
                .iter_mut()
                .find(|player| matches(player))
            {
                player.rank = Some(rank);
            }
        }
        if !directory.is_empty() {
            let _ = store.upsert_directory(&directory).await;
        }
        let bytes = serde_json::to_vec(&parsed.scouting)
            .map_err(|err| FlightError::unavailable(err.to_string()))?;
        Ok(Some(LiveFetch {
            body: Bytes::from(bytes),
            game_id: parsed.game_id,
            puuids: parsed.puuids,
            directory,
        }))
    }

    async fn summary_from_lol(
        &self,
        store: &dyn ServerStore,
        region: Region,
        match_id: &str,
        puuid: &str,
    ) -> Option<MatchSummary> {
        let prepared = self
            .fetch_lol_match(store, region, match_id, 1)
            .await
            .ok()?;
        summary_for(&prepared.detail, &prepared.context, puuid)
    }

    async fn summary_from_tft(
        &self,
        store: &dyn ServerStore,
        region: Region,
        match_id: &str,
        puuid: &str,
    ) -> Option<MatchSummary> {
        if let Some(archived) = store.get_archived_match(match_id).await.ok().flatten()
            && archived.kind == "tft"
            && let Ok(summary) = serde_json::from_slice::<MatchSummary>(&archived.body)
        {
            return Some(summary);
        }
        let url = format!(
            "{}/tft/match/v1/matches/{}",
            self.regional(region),
            urlencoding::encode(match_id)
        );
        let body = self.get_json(&url, "tft_match").await.ok()??;
        let summary = parse_tft_match(&body, puuid, match_id)?;
        let bytes = serde_json::to_vec(&summary).ok()?;
        let etag = etag_for(&bytes);
        let _ = store
            .put_archived_match(NewArchive {
                match_id: match_id.to_string(),
                region: region.platform_id().to_string(),
                kind: "tft".to_string(),
                body: bytes,
                context_json: "{}".to_string(),
                etag,
            })
            .await;
        Some(summary)
    }

    async fn archived_lol(
        &self,
        store: &dyn ServerStore,
        region: Region,
        match_id: &str,
    ) -> Result<Option<PreparedMatch>, FlightError> {
        let Some(archived) = store
            .get_archived_match(match_id)
            .await
            .map_err(|err| FlightError::unavailable(err.to_string()))?
        else {
            return Ok(None);
        };
        if archived.kind != "lol" {
            return Ok(None);
        }
        let detail: MatchDetail = serde_json::from_slice(&archived.body)
            .map_err(|err| FlightError::unavailable(err.to_string()))?;
        let context: MatchContext =
            serde_json::from_str(&archived.context_json).unwrap_or(MatchContext {
                queue: QueueType::RankedSolo,
                duration_secs: 0,
                creation_epoch_ms: 0,
                version: String::new(),
                is_remake: false,
                players: Vec::new(),
            });
        let directory = directory_from(&detail, &context, region);
        Ok(Some(PreparedMatch {
            detail,
            body: Bytes::from(archived.body),
            etag: archived.etag,
            context,
            directory,
        }))
    }

    async fn resolve_identity(
        &self,
        store: &dyn ServerStore,
        riot_id: &RiotId,
    ) -> Result<ResolvedId, FlightError> {
        if let Some(found) = store
            .find_directory(
                riot_id.region.platform_id(),
                &riot_id.game_name,
                &riot_id.tag_line,
            )
            .await
            .map_err(|err| FlightError::unavailable(err.to_string()))?
            && !found.puuid.is_empty()
        {
            return Ok(ResolvedId {
                puuid: found.puuid,
                game_name: found.game_name,
                tag_line: found.tag_line,
            });
        }
        let url = format!(
            "{}/riot/account/v1/accounts/by-riot-id/{}/{}",
            self.regional(riot_id.region),
            urlencoding::encode(riot_id.game_name.trim()),
            urlencoding::encode(riot_id.tag_line.trim())
        );
        let body = self.get_json(&url, "account").await?.ok_or_else(|| {
            FlightError::not_found(format!("no Riot account for {}", riot_id.display()))
        })?;
        let puuid = json_str(body.get("puuid")).to_string();
        if puuid.is_empty() {
            return Err(FlightError::unavailable("account payload missing puuid"));
        }
        let game_name = nonempty(json_str(body.get("gameName")), &riot_id.game_name).to_string();
        let tag_line = nonempty(json_str(body.get("tagLine")), &riot_id.tag_line).to_string();
        let _ = store
            .upsert_directory(&[DirectoryPlayer {
                region: riot_id.region.platform_id().to_string(),
                game_name: game_name.clone(),
                tag_line: tag_line.clone(),
                puuid: puuid.clone(),
            }])
            .await;
        Ok(ResolvedId {
            puuid,
            game_name,
            tag_line,
        })
    }

    async fn get_json(&self, url: &str, method: &str) -> Result<Option<Value>, FlightError> {
        let host = host_of(url);
        self.gate.acquire(&host, method).await?;
        let response = self
            .client
            .get(url)
            .header("X-Riot-Token", &self.api_key)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(err) => {
                self.gate.record_failure(&host, method);
                self.metrics.record_riot(method, "error");
                return Err(FlightError::unavailable(err.to_string()));
            }
        };
        self.gate.observe(&host, method, &response);
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            self.gate.record_success(&host, method);
            self.metrics.record_riot(method, "miss");
            return Ok(None);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            self.gate.record_failure(&host, method);
            self.metrics.record_riot(method, "error");
            return Err(FlightError::unavailable(format!(
                "riot {status} for {method}"
            )));
        }
        if !status.is_success() {
            self.gate.record_failure(&host, method);
            self.metrics.record_riot(method, "error");
            return Err(FlightError::unavailable(format!(
                "riot {status} for {method}"
            )));
        }
        match response.json().await {
            Ok(body) => {
                self.gate.record_success(&host, method);
                self.metrics.record_riot(method, "ok");
                Ok(Some(body))
            }
            Err(err) => {
                self.gate.record_failure(&host, method);
                self.metrics.record_riot(method, "error");
                Err(FlightError::unavailable(err.to_string()))
            }
        }
    }

    fn platform(&self, region: Region) -> String {
        self.platform_override
            .clone()
            .unwrap_or_else(|| format!("https://{}.api.riotgames.com", region.platform_id()))
    }

    fn regional(&self, region: Region) -> String {
        self.regional_override
            .clone()
            .unwrap_or_else(|| format!("https://{}.api.riotgames.com", region.regional_routing()))
    }
}

struct Seed {
    participant_id: u8,
    role: Role,
    team_id: u32,
    input: YumyumPlayerScoreInput,
}

fn assemble_lol_match(
    body: &Value,
    timeline: Option<&Value>,
    match_id: &str,
    focus: u8,
    region: Region,
    catalog: &ChampionCatalog,
) -> Option<PreparedMatch> {
    let info = body.get("info")?;
    let participants = info.get("participants")?.as_array()?;
    if participants.is_empty() {
        return None;
    }
    let duration = normalize_duration(json_u32(info.get("gameDuration")));
    let early = info
        .get("gameEndedInEarlySurrender")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_remake = early || duration <= 270;
    let queue = QueueType::from_queue_id(json_u32(info.get("queueId")));
    let creation = normalize_epoch_ms(json_i64(info.get("gameCreation")));
    let version = patch_version(json_str(info.get("gameVersion")));

    let mut winning_team = 0u32;
    let mut team_blue = TeamObjectives::default();
    let mut team_red = TeamObjectives::default();
    let mut bans_blue = Vec::new();
    let mut bans_red = Vec::new();
    if let Some(teams) = info.get("teams").and_then(Value::as_array) {
        for team in teams {
            let team_id = json_u32(team.get("teamId"));
            if team.get("win").and_then(Value::as_bool).unwrap_or(false) {
                winning_team = team_id;
            }
            let objectives = team.get("objectives");
            let parsed = TeamObjectives {
                kills: json_u32(objectives.and_then(|value| value.pointer("/champion/kills"))),
                gold: 0,
                barons: json_u32(objectives.and_then(|value| value.pointer("/baron/kills"))),
                dragons: json_u32(objectives.and_then(|value| value.pointer("/dragon/kills"))),
                heralds: json_u32(objectives.and_then(|value| value.pointer("/riftHerald/kills"))),
                towers: json_u32(objectives.and_then(|value| value.pointer("/tower/kills"))),
                inhibitors: json_u32(
                    objectives.and_then(|value| value.pointer("/inhibitor/kills")),
                ),
                hordes: json_u32(objectives.and_then(|value| value.pointer("/horde/kills"))),
                atakhan: json_u32(objectives.and_then(|value| value.pointer("/atakhan/kills"))),
            };
            let bans = team
                .get("bans")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|ban| json_u32(ban.get("championId")))
                        .filter(|id| *id > 0)
                        .collect()
                })
                .unwrap_or_default();
            if team_id == 100 {
                team_blue = parsed;
                bans_blue = bans;
            } else {
                team_red = parsed;
                bans_red = bans;
            }
        }
    }

    let mut seeds = Vec::with_capacity(participants.len());
    let mut players = Vec::with_capacity(participants.len());
    let mut contexts = Vec::with_capacity(participants.len());
    for (index, participant) in participants.iter().enumerate() {
        let participant_id = {
            let parsed = json_u32(participant.get("participantId"));
            if parsed == 0 {
                (index + 1) as u8
            } else {
                parsed as u8
            }
        };
        let team_id = {
            let parsed = json_u32(participant.get("teamId"));
            if parsed == 0 {
                if participant_id <= 5 { 100 } else { 200 }
            } else {
                parsed
            }
        };
        let role = role_from_participant(participant);
        let champion_id = json_u32(participant.get("championId"));
        let champion_name = nonempty(
            json_str(participant.get("championName")),
            catalog.name(champion_id),
        )
        .to_string();
        let kills = json_u32(participant.get("kills"));
        let deaths = json_u32(participant.get("deaths"));
        let assists = json_u32(participant.get("assists"));
        let damage = json_u32(participant.get("totalDamageDealtToChampions"));
        let gold = json_u32(participant.get("goldEarned"));
        let win = participant
            .get("win")
            .and_then(Value::as_bool)
            .unwrap_or(team_id == winning_team);
        let mut items = Vec::new();
        for slot in 0..6 {
            let id = json_u32(participant.get(format!("item{slot}")));
            if id > 0 {
                items.push(id);
            }
        }
        let styles = participant
            .pointer("/perks/styles")
            .and_then(Value::as_array);
        let keystone_id = styles
            .and_then(|styles| styles.first())
            .and_then(|style| style.get("selections"))
            .and_then(Value::as_array)
            .and_then(|selections| selections.first())
            .map(|selection| json_u32(selection.get("perk")))
            .unwrap_or(0);
        let sub_style_id = styles
            .and_then(|styles| styles.get(1))
            .map(|style| json_u32(style.get("style")))
            .unwrap_or(0);
        let vision_score = json_u32(participant.get("visionScore"));
        seeds.push(Seed {
            participant_id,
            role,
            team_id,
            input: YumyumPlayerScoreInput {
                role,
                team_id,
                win,
                is_remake,
                duration_secs: duration,
                kills,
                deaths,
                assists,
                cs: json_u32(participant.get("totalMinionsKilled")),
                jungle_cs: json_u32(participant.get("neutralMinionsKilled")),
                gold,
                damage_to_champions: damage,
                damage_taken: json_u32(participant.get("totalDamageTaken")),
                damage_mitigated: json_u32(participant.get("damageSelfMitigated"))
                    .max(json_u32(participant.get("totalDamageMitigated"))),
                total_heal: json_u32(participant.get("totalHeal")),
                total_shield_on_teammates: json_u32(
                    participant.get("totalDamageShieldedOnTeammates"),
                ),
                vision_score,
                control_wards: json_u32(participant.get("visionWardsBoughtInGame")),
                wards_killed: json_u32(participant.get("wardsKilled")),
                cc_time: json_u32(participant.get("timeCCingOthers"))
                    .max(json_u32(participant.get("totalTimeCCDealt"))),
                turret_damage: json_u32(participant.get("damageDealtToTurrets")),
                objective_damage: json_u32(participant.get("damageDealtToObjectives")),
                solo_kills: 0,
                gd15: None,
                csd15: None,
                xpd15: None,
            },
        });
        players.push(MatchPlayerDetail {
            riot_name: json_str(participant.get("riotIdGameName")).to_string(),
            tag_line: json_str(participant.get("riotIdTagline")).to_string(),
            champion_id,
            champion_name,
            team_id,
            role,
            level: json_u32(participant.get("champLevel")),
            kills,
            deaths,
            assists,
            cs: json_u32(participant.get("totalMinionsKilled")),
            jungle_cs: json_u32(participant.get("neutralMinionsKilled")),
            gold,
            damage,
            damage_taken: json_u32(participant.get("totalDamageTaken")),
            wards_placed: json_u32(participant.get("wardsPlaced")),
            control_wards: json_u32(participant.get("visionWardsBoughtInGame")),
            total_heal: json_u32(participant.get("totalHeal")),
            cc_time: json_u32(participant.get("timeCCingOthers")),
            items,
            trinket_id: json_u32(participant.get("item6")),
            role_bound_item: 0,
            summoner_spells: [
                json_u32(participant.get("summoner1Id")),
                json_u32(participant.get("summoner2Id")),
            ],
            keystone_id,
            sub_style_id,
            rank_tier: None,
            rank_division: None,
            carry_score: None,
            op_score_rank: None,
            damage_share: None,
            gold_share: None,
            kill_participation: None,
        });
        contexts.push(PlayerContext {
            puuid: json_str(participant.get("puuid")).to_string(),
            vision_score,
        });
    }

    let mut team_totals: FxHashMap<u32, (u32, u32, u32)> = FxHashMap::default();
    for player in &players {
        let entry = team_totals.entry(player.team_id).or_default();
        entry.0 += player.kills;
        entry.1 += player.damage;
        entry.2 += player.gold;
    }
    team_blue.gold = team_totals.get(&100).map(|totals| totals.2).unwrap_or(0);
    team_red.gold = team_totals.get(&200).map(|totals| totals.2).unwrap_or(0);
    if team_blue.kills == 0 {
        team_blue.kills = team_totals.get(&100).map(|totals| totals.0).unwrap_or(0);
    }
    if team_red.kills == 0 {
        team_red.kills = team_totals.get(&200).map(|totals| totals.0).unwrap_or(0);
    }
    for player in &mut players {
        let (kills, damage, gold) = team_totals
            .get(&player.team_id)
            .copied()
            .unwrap_or((0, 0, 0));
        if damage > 0 {
            player.damage_share = Some(100.0 * player.damage as f32 / damage as f32);
        }
        if gold > 0 {
            player.gold_share = Some(100.0 * player.gold as f32 / gold as f32);
        }
        if kills > 0 {
            player.kill_participation =
                Some(100.0 * (player.kills + player.assists) as f32 / kills as f32);
        }
    }

    let focus = if seeds.iter().any(|seed| seed.participant_id == focus) {
        focus
    } else {
        seeds.first().map(|seed| seed.participant_id).unwrap_or(1)
    };
    let TimelineBits {
        gold_diff_frames,
        skill_path,
        op_score_timeline,
    } = timeline
        .and_then(|timeline| apply_timeline(timeline, &mut seeds, focus, !queue.is_aram()))
        .unwrap_or_default();
    let inputs: Vec<YumyumPlayerScoreInput> = seeds.iter().map(|seed| seed.input).collect();
    let scores = score_match_players(&inputs);
    for (player, score) in players.iter_mut().zip(scores) {
        player.carry_score = Some(score.total);
        player.op_score_rank = Some(u32::from(score.rank));
    }

    let focus_player = players
        .iter()
        .zip(seeds.iter())
        .find(|(_, seed)| seed.participant_id == focus);
    let (primary_style, sub_style, runes, stat_shards) = focus_player
        .map(|(player, _)| {
            (
                player.keystone_id,
                player.sub_style_id,
                Vec::new(),
                Vec::new(),
            )
        })
        .unwrap_or((0, 0, Vec::new(), Vec::new()));

    let detail = MatchDetail {
        match_id: match_id.to_string(),
        winning_team,
        team_blue,
        team_red,
        players,
        primary_style,
        sub_style,
        runes,
        stat_shards,
        skill_path,
        gold_diff_frames,
        average_tier: None,
        bans_blue,
        bans_red,
        op_score_timeline,
    };
    let context = MatchContext {
        queue,
        duration_secs: duration,
        creation_epoch_ms: creation,
        version,
        is_remake,
        players: contexts,
    };
    let body = serde_json::to_vec(&detail).ok()?;
    let etag = etag_for(&body);
    let directory = directory_from(&detail, &context, region);
    Some(PreparedMatch {
        detail,
        body: Bytes::from(body),
        etag,
        context,
        directory,
    })
}

#[derive(Clone, Copy)]
struct ParticipantSample {
    gold: i32,
    cs: i32,
    xp: i32,
}

struct TimelineFrame {
    timestamp: u64,
    stats: HashMap<u8, ParticipantSample>,
}

#[derive(Default)]
struct TimelineBits {
    gold_diff_frames: Vec<GoldDiffPoint>,
    skill_path: Vec<String>,
    op_score_timeline: Vec<(f32, f32)>,
}

fn apply_timeline(
    timeline: &Value,
    seeds: &mut [Seed],
    focus: u8,
    lanes: bool,
) -> Option<TimelineBits> {
    let frames = timeline.pointer("/info/frames")?.as_array()?;
    let mut events = Vec::new();
    for frame in frames {
        if let Some(frame_events) = frame.get("events").and_then(Value::as_array) {
            events.extend(frame_events.iter());
        }
    }
    events.sort_by_key(|event| json_u64(event.get("timestamp")));

    let mut skill_path = Vec::new();
    let mut solo_kills = [0u32; 16];
    let mut solo_deaths = [0u32; 16];
    #[derive(Clone)]
    struct Kill {
        timestamp: u64,
        killer: u8,
        victim: u8,
        assists: Vec<u8>,
    }
    let mut kills = Vec::new();
    for event in &events {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let timestamp = json_u64(event.get("timestamp"));
        match kind {
            "SKILL_LEVEL_UP" => {
                let participant = json_u32(event.get("participantId")) as u8;
                if participant != focus || !normal_level_up(event) {
                    continue;
                }
                let slot = json_u32(event.get("skillSlot"));
                if (1..=4).contains(&slot) {
                    skill_path.push(slot.to_string());
                }
            }
            "CHAMPION_KILL" => {
                let killer = json_u32(event.get("killerId")) as u8;
                let victim = json_u32(event.get("victimId")) as u8;
                let assists: Vec<u8> = event
                    .get("assistingParticipantIds")
                    .and_then(Value::as_array)
                    .map(|ids| ids.iter().map(|id| json_u32(Some(id)) as u8).collect())
                    .unwrap_or_default();
                if timestamp < 900_000
                    && assists.is_empty()
                    && killer != victim
                    && killer > 0
                    && let (Some(killer_seed), Some(victim_seed)) = (
                        seeds.iter().find(|seed| seed.participant_id == killer),
                        seeds.iter().find(|seed| seed.participant_id == victim),
                    )
                    && killer_seed.team_id != victim_seed.team_id
                    && killer_seed.role == victim_seed.role
                    && matches!(
                        killer_seed.role,
                        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
                    )
                {
                    if (killer as usize) < solo_kills.len() {
                        solo_kills[killer as usize] += 1;
                    }
                    if (victim as usize) < solo_deaths.len() {
                        solo_deaths[victim as usize] += 1;
                    }
                }
                kills.push(Kill {
                    timestamp,
                    killer,
                    victim,
                    assists,
                });
            }
            _ => {}
        }
    }
    for seed in seeds.iter_mut() {
        let index = seed.participant_id as usize;
        if index < solo_kills.len() {
            seed.input.solo_kills = solo_kills[index];
        }
    }

    let mut gold_by_minute: BTreeMap<u32, i32> = BTreeMap::new();
    let mut frame_rows: Vec<TimelineFrame> = Vec::new();
    for frame in frames {
        let timestamp = json_u64(frame.get("timestamp"));
        let Some(rows) = frame.get("participantFrames").and_then(Value::as_object) else {
            continue;
        };
        let mut stats = HashMap::new();
        let mut blue = 0i32;
        let mut red = 0i32;
        for (key, value) in rows {
            let participant_id = key.parse::<u8>().unwrap_or(0);
            let gold = json_i32(value.get("totalGold"));
            let cs = json_i32(value.get("minionsKilled"))
                .saturating_add(json_i32(value.get("jungleMinionsKilled")));
            let xp = json_i32(value.get("xp"));
            stats.insert(participant_id, ParticipantSample { gold, cs, xp });
            let team = seeds
                .iter()
                .find(|seed| seed.participant_id == participant_id)
                .map(|seed| seed.team_id);
            match team {
                Some(100) => blue += gold,
                Some(200) => red += gold,
                _ => {}
            }
        }
        gold_by_minute.insert((timestamp / 60_000) as u32, blue - red);
        frame_rows.push(TimelineFrame { timestamp, stats });
    }
    let gold_diff_frames = gold_by_minute
        .into_iter()
        .map(|(minute, diff)| GoldDiffPoint {
            minute: minute as f32,
            diff,
        })
        .collect();

    if lanes && let Some(frame) = select_lane_frame(&frame_rows) {
        let stats = &frame.stats;
        let pairs: Vec<(u8, Option<u8>)> = seeds
            .iter()
            .map(|seed| {
                let opponent = seeds.iter().find(|other| {
                    other.participant_id != seed.participant_id
                        && other.team_id != seed.team_id
                        && other.role == seed.role
                        && matches!(
                            seed.role,
                            Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
                        )
                });
                (
                    seed.participant_id,
                    opponent.map(|other| other.participant_id),
                )
            })
            .collect();
        for (seed, (_, opponent)) in seeds.iter_mut().zip(pairs) {
            let Some(opponent) = opponent else {
                continue;
            };
            let Some(mine) = stats.get(&seed.participant_id) else {
                continue;
            };
            let Some(theirs) = stats.get(&opponent) else {
                continue;
            };
            seed.input.gd15 = Some(mine.gold - theirs.gold);
            seed.input.csd15 = Some(mine.cs - theirs.cs);
            seed.input.xpd15 = Some(mine.xp - theirs.xp);
        }
    }

    let focus_seed = seeds.iter().find(|seed| seed.participant_id == focus);
    let role = focus_seed.map(|seed| seed.role).unwrap_or(Role::Mid);
    let opponent_id = focus_seed.and_then(|focus_seed| {
        seeds
            .iter()
            .find(|other| {
                other.participant_id != focus_seed.participant_id
                    && other.team_id != focus_seed.team_id
                    && other.role == focus_seed.role
            })
            .map(|other| other.participant_id)
    });
    let mut timeline_frames = Vec::new();
    for frame in &frame_rows {
        let timestamp = frame.timestamp;
        let stats = &frame.stats;
        let Some(mine) = stats.get(&focus) else {
            continue;
        };
        let (gold_diff, cs_diff, xp_diff) = opponent_id
            .and_then(|opponent| stats.get(&opponent))
            .map(|theirs| {
                (
                    mine.gold - theirs.gold,
                    mine.cs - theirs.cs,
                    mine.xp - theirs.xp,
                )
            })
            .unwrap_or((0, 0, 0));
        let mut kills_so_far = 0u32;
        let mut deaths_so_far = 0u32;
        let mut assists_so_far = 0u32;
        for kill in &kills {
            if kill.timestamp > timestamp {
                break;
            }
            if kill.killer == focus {
                kills_so_far += 1;
            }
            if kill.victim == focus {
                deaths_so_far += 1;
            }
            if kill.assists.contains(&focus) {
                assists_so_far += 1;
            }
        }
        timeline_frames.push(TimelinePlayerFrame {
            second: (timestamp / 1000) as u32,
            gold_diff_vs_lane: gold_diff,
            cs_diff_vs_lane: cs_diff,
            xp_diff_vs_lane: xp_diff,
            kills_so_far,
            deaths_so_far,
            assists_so_far,
        });
    }
    let op_score_timeline = compute_score_timeline(&timeline_frames, role)
        .into_iter()
        .map(|(second, score)| (second as f32, score))
        .collect();
    Some(TimelineBits {
        gold_diff_frames,
        skill_path,
        op_score_timeline,
    })
}

fn select_lane_frame(frames: &[TimelineFrame]) -> Option<&TimelineFrame> {
    let mut nearest: Option<&TimelineFrame> = None;
    let mut nearest_distance = u64::MAX;
    let mut last_after_ten = None;
    for frame in frames {
        if frame.timestamp >= 600_000 {
            last_after_ten = Some(frame);
        }
        if frame.timestamp >= 870_000 {
            let distance = frame.timestamp.abs_diff(900_000);
            let replace = match nearest {
                None => true,
                Some(current) => {
                    distance < nearest_distance
                        || (distance == nearest_distance && frame.timestamp < current.timestamp)
                }
            };
            if replace {
                nearest = Some(frame);
                nearest_distance = distance;
            }
        }
    }
    nearest.or(last_after_ten)
}

fn normal_level_up(event: &Value) -> bool {
    match event.get("levelUpType").and_then(Value::as_str) {
        None => true,
        Some(kind) => kind.eq_ignore_ascii_case("NORMAL"),
    }
}

fn summary_for(detail: &MatchDetail, context: &MatchContext, puuid: &str) -> Option<MatchSummary> {
    let index = context
        .players
        .iter()
        .position(|player| player.puuid == puuid)?;
    let player = detail.players.get(index)?;
    let meta = &context.players[index];
    let participants = detail
        .players
        .iter()
        .map(|player| MatchParticipant {
            riot_name: player.riot_name.clone(),
            tag_line: player.tag_line.clone(),
            champion_id: player.champion_id,
            champion_name: player.champion_name.clone(),
            team_id: player.team_id,
            role: player.role,
        })
        .collect();
    Some(MatchSummary {
        match_id: detail.match_id.clone(),
        game_id: GameId::Lol,
        queue: context.queue,
        champion_id: player.champion_id,
        champion_name: player.champion_name.clone(),
        role: player.role,
        win: player.team_id == detail.winning_team,
        is_remake: context.is_remake,
        kills: player.kills,
        deaths: player.deaths,
        assists: player.assists,
        cs: player.cs,
        jungle_cs: player.jungle_cs,
        gold: player.gold,
        damage: player.damage,
        vision_score: meta.vision_score,
        kill_participation: player.kill_participation.unwrap_or(0.0),
        level: player.level,
        duration_secs: context.duration_secs,
        creation_epoch_ms: context.creation_epoch_ms,
        items: player.items.clone(),
        trinket_id: player.trinket_id,
        summoner_spells: player.summoner_spells,
        keystone_id: player.keystone_id,
        sub_style_id: player.sub_style_id,
        max_multikill: 0,
        version: context.version.clone(),
        lp_delta: None,
        carry_score: player.carry_score,
        participants,
    })
}

fn directory_from(
    detail: &MatchDetail,
    context: &MatchContext,
    region: Region,
) -> Vec<DirectoryPlayer> {
    detail
        .players
        .iter()
        .enumerate()
        .filter_map(|(index, player)| {
            if player.riot_name.trim().is_empty() {
                return None;
            }
            let puuid = context
                .players
                .get(index)
                .map(|meta| meta.puuid.clone())
                .unwrap_or_default();
            Some(DirectoryPlayer {
                region: region.platform_id().to_string(),
                game_name: player.riot_name.clone(),
                tag_line: player.tag_line.clone(),
                puuid,
            })
        })
        .collect()
}

struct ParsedLive {
    scouting: LiveGameScouting,
    game_id: String,
    puuids: Vec<String>,
}

fn parse_live(body: &Value, region: Region, catalog: &ChampionCatalog) -> ParsedLive {
    let mut team_order = Vec::new();
    let mut team_chaos = Vec::new();
    let mut puuids = Vec::new();
    if let Some(participants) = body.get("participants").and_then(Value::as_array) {
        for participant in participants {
            let puuid = json_str(participant.get("puuid")).to_string();
            if !puuid.is_empty() {
                puuids.push(puuid);
            }
            let champion_id = json_u32(participant.get("championId"));
            let player = LiveScoutingPlayer {
                riot_id: spectator_riot_id(participant, region),
                champion_id,
                champion_name: nonempty(
                    json_str(participant.get("championName")),
                    catalog.name(champion_id),
                )
                .to_string(),
                role: Role::None,
                on_role: true,
                rank: None,
                champ_wins: 0,
                champ_losses: 0,
                tags: Vec::new(),
                is_anonymous: participant
                    .get("bot")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            if json_u32(participant.get("teamId")) == 200 {
                team_chaos.push(player);
            } else {
                team_order.push(player);
            }
        }
    }
    let game_id = {
        let raw = json_str(body.get("gameId"));
        if raw.is_empty() {
            json_i64(body.get("gameId")).to_string()
        } else {
            raw.to_string()
        }
    };
    let game_id = if game_id == "0" || game_id.is_empty() {
        puuids.join("-")
    } else {
        game_id
    };
    ParsedLive {
        scouting: LiveGameScouting {
            queue: QueueType::from_queue_id(json_u32(body.get("gameQueueConfigId"))),
            game_length_secs: json_u32(body.get("gameLength")),
            team_order,
            team_chaos,
        },
        game_id,
        puuids,
    }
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
    RiotId::new(name, json_str(participant.get("riotIdTagline")), region)
}

fn best_rank(ranks: &[RankedEntry]) -> Option<RankedEntry> {
    ranks
        .iter()
        .find(|rank| rank.queue == QueueType::RankedSolo)
        .cloned()
        .or_else(|| ranks.first().cloned())
}

fn parse_tft_match(body: &Value, puuid: &str, fallback_id: &str) -> Option<MatchSummary> {
    let info = body.get("info")?;
    let participants = info.get("participants")?.as_array()?;
    let player = participants
        .iter()
        .find(|participant| json_str(participant.get("puuid")) == puuid)?;
    let placement = json_u32(player.get("placement"));
    let match_id = nonempty(json_str(body.pointer("/metadata/match_id")), fallback_id);
    Some(MatchSummary {
        match_id: match_id.to_string(),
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
        duration_secs: normalize_duration(
            json_u32(info.get("game_length")).max(json_f64(info.get("game_length")) as u32),
        ),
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
    let mut pool: Vec<_> = totals
        .into_iter()
        .filter(|(_, totals)| totals.games > 0)
        .map(|(champion_id, totals)| {
            let games_f = f64::from(totals.games);
            ChampionPoolEntry {
                champion_id,
                champion_name: catalog.name(champion_id).to_string(),
                games: totals.games,
                wins: totals.wins,
                avg_kills: (totals.kills / games_f) as f32,
                avg_deaths: (totals.deaths / games_f) as f32,
                avg_assists: (totals.assists / games_f) as f32,
                avg_cs: (totals.cs / games_f) as f32,
                avg_gold: (totals.gold / games_f) as f32,
                avg_damage: (totals.damage / games_f) as f32,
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

fn parse_league_entries(body: &Value) -> Vec<RankedEntry> {
    let rows = body.as_array().map(|rows| rows.as_slice()).unwrap_or(&[]);
    if rows.is_empty() && body.is_object() {
        return parse_league_entry(body).into_iter().collect();
    }
    rows.iter().filter_map(parse_league_entry).collect()
}

fn parse_league_entry(row: &Value) -> Option<RankedEntry> {
    let queue = match json_str(row.get("queueType")) {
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

fn parse_match_ids(body: &Value) -> Vec<String> {
    body.as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(|id| match id {
                    Value::String(value) if !value.is_empty() => Some(value.clone()),
                    Value::Number(value) => Some(value.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn role_from_participant(participant: &Value) -> Role {
    for key in ["individualPosition", "teamPosition", "role"] {
        let position = json_str(participant.get(key));
        if !position.is_empty() && !position.eq_ignore_ascii_case("INVALID") {
            return Role::from_riot_str(position);
        }
    }
    Role::None
}

fn patch_version(raw: &str) -> String {
    let mut parts = raw.split('.');
    match (parts.next(), parts.next()) {
        (Some(major), Some(minor)) if !major.is_empty() && !minor.is_empty() => {
            format!("{major}_{minor}")
        }
        _ => String::new(),
    }
}

fn normalize_duration(raw: u32) -> u32 {
    if raw > 20_000 { raw / 1000 } else { raw }
}

fn normalize_epoch_ms(raw: i64) -> i64 {
    if (0..1_000_000_000_000).contains(&raw) {
        raw.saturating_mul(1000)
    } else {
        raw
    }
}

fn nonempty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split('/').next().unwrap_or(rest).to_string()
}

fn unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn json_u32(value: Option<&Value>) -> u32 {
    let Some(value) = value else {
        return 0;
    };
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().map(|value| value.max(0) as u64))
            .or_else(|| number.as_f64().map(|value| value.max(0.0) as u64))
            .unwrap_or(0)
            .min(u64::from(u32::MAX)) as u32,
        Value::String(text) => text
            .parse::<f64>()
            .ok()
            .map(|value| value.max(0.0) as u32)
            .unwrap_or(0),
        Value::Bool(true) => 1,
        _ => 0,
    }
}

fn json_u64(value: Option<&Value>) -> u64 {
    json_i64(value).max(0) as u64
}

fn json_i64(value: Option<&Value>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    match value {
        Value::Number(number) => number
            .as_i64()
            .unwrap_or_else(|| number.as_f64().unwrap_or(0.0) as i64),
        Value::String(text) => text.parse().unwrap_or(0),
        _ => 0,
    }
}

fn json_i32(value: Option<&Value>) -> i32 {
    json_i64(value).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn json_f64(value: Option<&Value>) -> f64 {
    let Some(value) = value else {
        return 0.0;
    };
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn json_str(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).unwrap_or("")
}

/// App or method throttle. `Penalized` blocks until `until`; a past deadline
/// behaves as active again without a separate reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ThrottleState {
    #[default]
    Active,
    Penalized {
        until: Instant,
    },
}

impl ThrottleState {
    fn blocked_wait(&self, now: Instant) -> Option<Duration> {
        match self {
            Self::Penalized { until } if *until > now => Some(until.saturating_duration_since(now)),
            _ => None,
        }
    }

    fn penalize(&mut self, until: Instant) {
        *self = Self::Penalized { until };
    }
}

/// Consecutive upstream failures open the breaker. Success, or the first
/// check after `until` elapses, returns to a fresh closed streak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CircuitBreaker {
    Closed { consecutive_failures: u32 },
    Open { until: Instant },
}

impl Default for CircuitBreaker {
    fn default() -> Self {
        Self::Closed {
            consecutive_failures: 0,
        }
    }
}

impl CircuitBreaker {
    fn is_open(&self, now: Instant) -> bool {
        matches!(self, Self::Open { until } if *until > now)
    }

    fn record_success(&mut self) {
        *self = Self::Closed {
            consecutive_failures: 0,
        };
    }

    fn record_failure(&mut self, now: Instant) {
        if matches!(self, Self::Open { until } if *until <= now) {
            *self = Self::Closed {
                consecutive_failures: 0,
            };
        }
        match *self {
            Self::Open { .. } => {
                *self = Self::Open {
                    until: now + OPEN_FOR,
                };
            }
            Self::Closed {
                consecutive_failures,
            } => {
                let next = consecutive_failures.saturating_add(1);
                if next >= FAILURES_TO_OPEN {
                    *self = Self::Open {
                        until: now + OPEN_FOR,
                    };
                } else {
                    *self = Self::Closed {
                        consecutive_failures: next,
                    };
                }
            }
        }
    }
}

#[derive(Debug)]
struct Budget {
    short_limit: u32,
    short_secs: u64,
    long_limit: u32,
    long_secs: u64,
    hits: VecDeque<Instant>,
    throttle: ThrottleState,
}

impl Budget {
    fn personal() -> Self {
        Self {
            short_limit: 18,
            short_secs: 1,
            long_limit: 95,
            long_secs: 120,
            hits: VecDeque::new(),
            throttle: ThrottleState::Active,
        }
    }

    fn blocked_wait(&self, now: Instant) -> Option<Duration> {
        self.throttle.blocked_wait(now)
    }

    fn needs_wait(&mut self, now: Instant) -> Option<Duration> {
        self.prune(now);
        let short_used = self
            .hits
            .iter()
            .filter(|hit| now.duration_since(**hit) < Duration::from_secs(self.short_secs.max(1)))
            .count() as u32;
        if short_used < self.short_limit && (self.hits.len() as u32) < self.long_limit {
            None
        } else {
            Some(Duration::from_millis(40))
        }
    }

    fn prune(&mut self, now: Instant) {
        let window = Duration::from_secs(self.long_secs.max(1));
        while self
            .hits
            .front()
            .is_some_and(|hit| now.duration_since(*hit) >= window)
        {
            self.hits.pop_front();
        }
    }

    fn observe(&mut self, header: &str) {
        for (count, seconds) in parse_rate_pairs(header) {
            let budget = ((count as f32) * 0.9).floor().max(1.0) as u32;
            if seconds <= 10 {
                self.short_limit = budget;
                self.short_secs = seconds.max(1);
            } else {
                self.long_limit = budget;
                self.long_secs = seconds.max(1);
            }
        }
    }
}

struct RouteState {
    app: Budget,
    method: Budget,
    breaker: CircuitBreaker,
}

impl RouteState {
    fn new() -> Self {
        Self {
            app: Budget::personal(),
            method: Budget::personal(),
            breaker: CircuitBreaker::default(),
        }
    }
}

#[derive(Default)]
struct UpstreamGate {
    routes: std::sync::Mutex<HashMap<(String, String), RouteState>>,
}

impl UpstreamGate {
    async fn acquire(&self, host: &str, method: &str) -> Result<(), FlightError> {
        if self.is_open(host, method) {
            return Err(FlightError::unavailable(format!(
                "circuit open for {host} {method}"
            )));
        }
        loop {
            let wait = {
                let mut routes = self.routes.lock().unwrap_or_else(|err| err.into_inner());
                let state = routes
                    .entry((host.to_string(), method.to_string()))
                    .or_insert_with(RouteState::new);
                let now = Instant::now();
                if let Some(wait) = state.app.blocked_wait(now) {
                    Some(wait)
                } else if let Some(wait) = state.method.blocked_wait(now) {
                    Some(wait)
                } else if let Some(wait) = state.app.needs_wait(now) {
                    Some(wait)
                } else if let Some(wait) = state.method.needs_wait(now) {
                    Some(wait)
                } else {
                    state.app.hits.push_back(now);
                    state.method.hits.push_back(now);
                    None
                }
            };
            match wait {
                None => return Ok(()),
                Some(delay) => {
                    tokio::time::sleep(
                        delay
                            .max(Duration::from_millis(20))
                            .min(Duration::from_millis(400)),
                    )
                    .await;
                }
            }
        }
    }

    fn observe(&self, host: &str, method: &str, response: &reqwest::Response) {
        let app = header_str(response, "x-app-rate-limit");
        let method_limit = header_str(response, "x-method-rate-limit");
        let retry = header_str(response, "retry-after");
        let mut routes = self.routes.lock().unwrap_or_else(|err| err.into_inner());
        let state = routes
            .entry((host.to_string(), method.to_string()))
            .or_insert_with(RouteState::new);
        if let Some(header) = app {
            state.app.observe(header);
        }
        if let Some(header) = method_limit {
            state.method.observe(header);
        }
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let seconds = retry
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(1);
            let until = Instant::now() + Duration::from_secs(seconds.max(1));
            state.app.throttle.penalize(until);
            state.method.throttle.penalize(until);
        }
    }

    fn is_open(&self, host: &str, method: &str) -> bool {
        let now = Instant::now();
        let routes = self.routes.lock().unwrap_or_else(|err| err.into_inner());
        routes
            .get(&(host.to_string(), method.to_string()))
            .is_some_and(|state| state.breaker.is_open(now))
    }

    fn record_success(&self, host: &str, method: &str) {
        let mut routes = self.routes.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(state) = routes.get_mut(&(host.to_string(), method.to_string())) {
            state.breaker.record_success();
        }
    }

    fn record_failure(&self, host: &str, method: &str) {
        let mut routes = self.routes.lock().unwrap_or_else(|err| err.into_inner());
        let state = routes
            .entry((host.to_string(), method.to_string()))
            .or_insert_with(RouteState::new);
        state.breaker.record_failure(Instant::now());
    }
}

fn header_str<'a>(response: &'a reqwest::Response, name: &str) -> Option<&'a str> {
    response.headers().get(name)?.to_str().ok()
}

fn parse_rate_pairs(header: &str) -> Vec<(u32, u64)> {
    header
        .split(',')
        .filter_map(|part| {
            let (count, seconds) = part.trim().split_once(':')?;
            let count = count.trim().parse::<u32>().ok()?;
            let seconds = seconds.trim().parse::<u64>().ok()?;
            (count > 0 && seconds > 0).then_some((count, seconds))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_fills_gold_skill_and_lane_deltas() {
        let (body, timeline) = sample_bundle();
        let prepared = assemble_lol_match(
            &body,
            Some(&timeline),
            "EUW1_9001",
            1,
            Region::Euw1,
            &ChampionCatalog::default(),
        )
        .unwrap();
        assert_eq!(prepared.detail.skill_path, vec!["1", "2", "3", "1"]);
        let minute_one = prepared
            .detail
            .gold_diff_frames
            .iter()
            .find(|point| (point.minute - 1.0).abs() < 0.01)
            .unwrap();
        assert_eq!(minute_one.diff, 1000);
        assert!(!prepared.detail.op_score_timeline.is_empty());
        assert_eq!(prepared.detail.players.len(), 10);
        for player in &prepared.detail.players {
            assert!(player.carry_score.is_some());
            let rank = player.op_score_rank.unwrap();
            assert!((1..=10).contains(&rank));
        }
        assert_eq!(prepared.directory.len(), 10);
    }

    #[test]
    fn five_failures_open_the_breaker_and_headers_widen_the_budget() {
        let gate = UpstreamGate::default();
        for _ in 0..4 {
            gate.record_failure("europe", "match");
        }
        assert!(!gate.is_open("europe", "match"));
        gate.record_failure("europe", "match");
        assert!(gate.is_open("europe", "match"));
        gate.record_success("europe", "timeline");
        assert!(!gate.is_open("europe", "timeline"));
        let mut budget = Budget::personal();
        budget.observe("100:1,1000:120");
        assert_eq!(budget.short_limit, 90);
        assert_eq!(budget.long_limit, 900);
    }

    #[test]
    fn circuit_breaker_opens_at_five_and_closes_on_success_or_expiry() {
        let start = Instant::now();
        let mut breaker = CircuitBreaker::default();
        assert!(!breaker.is_open(start));
        for _ in 0..4 {
            breaker.record_failure(start);
            assert!(!breaker.is_open(start));
        }
        breaker.record_failure(start);
        assert!(matches!(breaker, CircuitBreaker::Open { .. }));
        assert!(breaker.is_open(start + OPEN_FOR - Duration::from_millis(1)));
        assert!(!breaker.is_open(start + OPEN_FOR));

        breaker.record_failure(start + Duration::from_secs(10));
        assert!(
            breaker.is_open(start + Duration::from_secs(10) + OPEN_FOR - Duration::from_millis(1))
        );
        assert!(!breaker.is_open(start + Duration::from_secs(10) + OPEN_FOR));

        let expired = start + Duration::from_secs(10) + OPEN_FOR;
        breaker.record_failure(expired);
        assert!(matches!(
            breaker,
            CircuitBreaker::Closed {
                consecutive_failures: 1
            }
        ));
        assert!(!breaker.is_open(expired));

        breaker.record_success();
        assert_eq!(
            breaker,
            CircuitBreaker::Closed {
                consecutive_failures: 0
            }
        );
        for _ in 0..4 {
            breaker.record_failure(expired);
        }
        assert!(!breaker.is_open(expired));
        breaker.record_failure(expired);
        assert!(breaker.is_open(expired));
        breaker.record_success();
        assert!(!breaker.is_open(expired));
    }

    #[test]
    fn throttle_penalizes_until_the_deadline_then_recovers() {
        let now = Instant::now();
        let until = now + Duration::from_secs(3);
        let mut throttle = ThrottleState::Active;
        assert_eq!(throttle.blocked_wait(now), None);
        throttle.penalize(until);
        assert_eq!(throttle.blocked_wait(now), Some(Duration::from_secs(3)));
        assert!(
            throttle
                .blocked_wait(until - Duration::from_millis(1))
                .is_some()
        );
        assert_eq!(throttle.blocked_wait(until), None);
        assert_eq!(throttle.blocked_wait(until + Duration::from_secs(1)), None);

        let mut budget = Budget::personal();
        assert_eq!(budget.blocked_wait(now), None);
        budget.throttle.penalize(until);
        assert_eq!(budget.blocked_wait(now), Some(Duration::from_secs(3)));
        assert_eq!(budget.blocked_wait(until), None);
    }

    fn sample_bundle() -> (Value, Value) {
        let mut participants = Vec::new();
        for id in 1..=10 {
            let team = if id <= 5 { 100 } else { 200 };
            let role = match (id - 1) % 5 {
                0 => "TOP",
                1 => "JUNGLE",
                2 => "MIDDLE",
                3 => "BOTTOM",
                _ => "UTILITY",
            };
            participants.push(serde_json::json!({
                "participantId": id,
                "puuid": format!("puuid-{id}"),
                "riotIdGameName": format!("Player{id}"),
                "riotIdTagline": "EUW",
                "teamId": team,
                "championId": 100 + id,
                "championName": format!("Champ{id}"),
                "individualPosition": role,
                "win": team == 100,
                "kills": if id == 1 { 12 } else { id },
                "deaths": 2,
                "assists": 4,
                "totalMinionsKilled": 150 + id,
                "neutralMinionsKilled": 10,
                "goldEarned": 12000 + id * 100,
                "totalDamageDealtToChampions": 18000 + id * 50,
                "totalDamageTaken": 10000,
                "visionScore": 20,
                "champLevel": 16,
                "item0": 3006,
                "summoner1Id": 4,
                "summoner2Id": 14
            }));
        }
        let body = serde_json::json!({
            "metadata": {"matchId": "EUW1_9001"},
            "info": {
                "gameDuration": 1800,
                "gameCreation": 1_700_000_000_000_i64,
                "queueId": 420,
                "gameVersion": "16.1.1.1",
                "participants": participants,
                "teams": [
                    {"teamId": 100, "win": true, "objectives": {"champion": {"kills": 30}, "tower": {"kills": 8}}},
                    {"teamId": 200, "win": false, "objectives": {"champion": {"kills": 18}, "tower": {"kills": 3}}}
                ]
            }
        });
        let mut frames = Vec::new();
        for (minute, blue_gold, red_gold) in [(0, 500, 500), (1, 1000, 800), (15, 5000, 4200)] {
            let mut participant_frames = serde_json::Map::new();
            for id in 1..=10 {
                let gold = if id <= 5 { blue_gold } else { red_gold };
                let cs = if minute == 15 { 100 + id } else { minute * 6 };
                let xp = if minute == 15 {
                    4000 + id * 10
                } else {
                    minute * 200
                };
                participant_frames.insert(
                    id.to_string(),
                    serde_json::json!({
                        "participantId": id,
                        "totalGold": gold,
                        "minionsKilled": cs,
                        "jungleMinionsKilled": 0,
                        "xp": xp
                    }),
                );
            }
            let mut events = Vec::new();
            if minute == 0 {
                for (offset, slot) in [(10_000, 1), (20_000, 2), (30_000, 3), (40_000, 1)] {
                    events.push(serde_json::json!({
                        "type": "SKILL_LEVEL_UP",
                        "participantId": 1,
                        "skillSlot": slot,
                        "timestamp": offset,
                        "levelUpType": "NORMAL"
                    }));
                }
            }
            frames.push(serde_json::json!({
                "timestamp": minute * 60_000,
                "participantFrames": participant_frames,
                "events": events
            }));
        }
        let timeline = serde_json::json!({"info": {"frames": frames}});
        (body, timeline)
    }
}
