//! Live Client Data poller.
//!
//! One keep-alive client hits `https://127.0.0.1:2999/liveclientdata/allgamedata`.
//! Identical payloads are rejected with an `FxHasher` fingerprint before `serde_json`
//! runs, and the UI is notified only when the document actually changes.

use anyhow::{Context, Result};
use rustc_hash::FxHasher;
use serde::Deserialize;
use std::hash::Hasher;
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{RwLock, mpsc, watch};
use yumyum_core::{
    AppConfig, AppRuntimeEvent, ItemCatalog, LiveAbilityLevels, LiveGameState, LiveItem,
    LiveObjectiveSummary, LivePlayer, QueueType, Role, TeamSide, compute_gold_diff, strip_riot_tag,
};

const LCD_URL: &str = "https://127.0.0.1:2999/liveclientdata/allgamedata";
const IDLE_POLL_MS: u64 = 2000;
const MIN_POLL_MS: u64 = 50;

/// Single keep-alive client for the in-game Live Client Data API.
#[derive(Clone)]
pub struct LcdPoller {
    client: reqwest::Client,
}

impl LcdPoller {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_millis(1500))
            .connect_timeout(Duration::from_millis(400))
            .pool_max_idle_per_host(1)
            .pool_idle_timeout(Duration::from_secs(60))
            .tcp_keepalive(Duration::from_secs(30))
            .tcp_nodelay(true)
            .http1_only()
            .build()
            .context("build Live Client Data http client")?;
        Ok(Self { client })
    }

    /// Polls until `events` is closed.
    ///
    /// `poll_ms` comes from [`AppConfig::lcd_poll_interval_ms`] while a game is
    /// connected (default 250). With no game the loop waits at least 2 seconds.
    pub async fn run(
        self,
        catalog: Arc<RwLock<ItemCatalog>>,
        lane_swaps: Arc<RwLock<Vec<(usize, usize)>>>,
        config: watch::Receiver<AppConfig>,
        mut queue_rx: watch::Receiver<QueueType>,
        events: mpsc::Sender<AppRuntimeEvent>,
    ) {
        let mut poll_state = LcdPollState::default();

        loop {
            if events.is_closed() {
                break;
            }
            let interval = poll_state.poll_interval_ms(config.borrow().lcd_poll_interval_ms);
            let started = Instant::now();
            let queue = *queue_rx.borrow_and_update();
            let action = match self.fetch_raw().await {
                Ok(bytes) => poll_state.on_payload(&bytes, queue),
                Err(FetchError::Refused) => poll_state.on_refused(),
                Err(FetchError::Other(err)) => poll_state.on_error(err),
            };
            match action {
                LcdPollAction::None => {}
                LcdPollAction::EmitUpdated(game) => {
                    let swaps = lane_swaps.read().await.clone();
                    let gold_diff = {
                        let items = catalog.read().await;
                        compute_gold_diff(&game, &items, &swaps)
                    };
                    if events
                        .send(AppRuntimeEvent::LiveGameUpdated {
                            state: game,
                            gold_diff,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                LcdPollAction::EmitEnded => {
                    tracing::debug!("live client connection refused");
                    if events.send(AppRuntimeEvent::LiveGameEnded).await.is_err() {
                        break;
                    }
                }
                LcdPollAction::LogInvalid(err) => {
                    tracing::debug!("live client payload was not parsed: {err:#}");
                }
                LcdPollAction::LogError(err) => {
                    tracing::debug!("live client request failed: {err}");
                }
            }

            let elapsed = started.elapsed();
            tokio::time::sleep(Duration::from_millis(interval).saturating_sub(elapsed)).await;
        }
    }

    async fn fetch_raw(&self) -> std::result::Result<bytes::Bytes, FetchError> {
        match self.client.get(LCD_URL).send().await {
            Ok(response) if response.status().is_success() => response
                .bytes()
                .await
                .map_err(|err| FetchError::Other(err.to_string())),
            Ok(response) => Err(FetchError::Other(format!("status {}", response.status()))),
            Err(err) if err.is_connect() => Err(FetchError::Refused),
            Err(err) => Err(FetchError::Other(err.to_string())),
        }
    }
}

#[derive(Debug, Error)]
enum FetchError {
    #[error("connection refused")]
    Refused,
    #[error("{0}")]
    Other(String),
}

/// Whether the Live Client port is silent or serving a fingerprinted document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LcdPollState {
    #[default]
    Idle,
    Live {
        last_hash: u64,
    },
}

/// Effect of one poll transition. The poll loop performs the side effect.
#[derive(Debug)]
enum LcdPollAction {
    None,
    EmitUpdated(LiveGameState),
    EmitEnded,
    LogInvalid(anyhow::Error),
    LogError(String),
}

impl LcdPollState {
    fn poll_interval_ms(&self, configured_ms: u64) -> u64 {
        let configured = configured_ms.max(MIN_POLL_MS);
        match self {
            Self::Live { .. } => configured,
            Self::Idle => configured.max(IDLE_POLL_MS),
        }
    }

    fn on_payload(&mut self, bytes: &[u8], queue: QueueType) -> LcdPollAction {
        let previous = match self {
            Self::Live { last_hash } => Some(*last_hash),
            Self::Idle => None,
        };
        let (hash, decoded) = decode_lcd_payload(previous, bytes, queue);
        *self = Self::Live { last_hash: hash };
        match decoded {
            LcdDecode::Unchanged => LcdPollAction::None,
            LcdDecode::Parsed(state) => LcdPollAction::EmitUpdated(state),
            LcdDecode::Invalid(err) => LcdPollAction::LogInvalid(err),
        }
    }

    fn on_refused(&mut self) -> LcdPollAction {
        match self {
            Self::Live { .. } => {
                *self = Self::Idle;
                LcdPollAction::EmitEnded
            }
            Self::Idle => LcdPollAction::None,
        }
    }

    fn on_error(&mut self, err: String) -> LcdPollAction {
        match self {
            Self::Idle | Self::Live { .. } => LcdPollAction::LogError(err),
        }
    }
}

enum LcdDecode {
    Unchanged,
    Parsed(LiveGameState),
    Invalid(anyhow::Error),
}

/// `FxHasher` over the raw response. Identical documents share a fingerprint.
pub fn fingerprint_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = FxHasher::default();
    hasher.write(bytes);
    hasher.finish()
}

fn decode_lcd_payload(previous: Option<u64>, bytes: &[u8], queue: QueueType) -> (u64, LcdDecode) {
    let hash = fingerprint_bytes(bytes);
    if previous == Some(hash) {
        return (hash, LcdDecode::Unchanged);
    }
    match parse_allgamedata_bytes(bytes, queue) {
        Ok(state) => (hash, LcdDecode::Parsed(state)),
        Err(err) => (hash, LcdDecode::Invalid(err)),
    }
}

/// Parses one `allgamedata` document. `queue_hint` comes from the LCU session
/// because Live Client Data does not include a queue id.
pub fn parse_allgamedata_bytes(bytes: &[u8], queue_hint: QueueType) -> Result<LiveGameState> {
    let raw: RawAllGameData =
        serde_json::from_slice(bytes).context("parse live client allgamedata")?;
    let active_riot_id = compose_riot_id(
        &raw.active_player.riot_id,
        &raw.active_player.riot_id_game_name,
        &raw.active_player.riot_id_tag_line,
        &raw.active_player.summoner_name,
    );
    let mut players = Vec::with_capacity(raw.all_players.len());
    for player in raw.all_players {
        let Some(team) = TeamSide::from_lcd_str(&player.team) else {
            continue;
        };
        let items = player
            .items
            .into_iter()
            .filter(|item| item.item_id != 0)
            .enumerate()
            .map(|(index, item)| LiveItem {
                item_id: item.item_id,
                count: item.count,
                slot: u8::try_from(item.slot).unwrap_or(index.min(255) as u8),
            })
            .collect();
        players.push(LivePlayer {
            riot_id: compose_riot_id(
                &player.riot_id,
                &player.riot_id_game_name,
                &player.riot_id_tag_line,
                &player.summoner_name,
            ),
            display_name: compose_display(
                &player.riot_id_game_name,
                &player.summoner_name,
                &player.riot_id,
            ),
            champion_name: champion_label(&player.champion_name, &player.raw_champion_name),
            team,
            position: Role::from_riot_str(&player.position),
            level: finite_u32(player.level).max(1),
            kills: finite_u32(player.scores.kills),
            deaths: finite_u32(player.scores.deaths),
            assists: finite_u32(player.scores.assists),
            creep_score: finite_u32(player.scores.creep_score),
            ward_score: if player.scores.ward_score.is_finite() {
                player.scores.ward_score as f32
            } else {
                0.0
            },
            is_dead: player.is_dead,
            items,
        });
    }

    let mut level = finite_u32(raw.active_player.level);
    if level == 0 {
        level = players
            .iter()
            .find(|player| player.riot_id.eq_ignore_ascii_case(&active_riot_id))
            .map(|player| player.level)
            .unwrap_or(1);
    }
    let abilities = ability_levels(&raw.active_player.abilities);
    let objectives = summarize_objectives(&raw.events, &players);

    Ok(LiveGameState {
        game_time_secs: if raw.game_data.game_time.is_finite() {
            raw.game_data.game_time.max(0.0)
        } else {
            0.0
        },
        game_mode: raw.game_data.game_mode,
        queue_type: queue_hint,
        active_player_riot_id: active_riot_id,
        active_player_level: level.max(1),
        active_player_current_gold: if raw.active_player.current_gold.is_finite() {
            raw.active_player.current_gold
        } else {
            0.0
        },
        players,
        abilities,
        objectives,
    })
}

fn compose_riot_id(riot_id: &str, game_name: &str, tag_line: &str, summoner_name: &str) -> String {
    if !riot_id.is_empty() {
        return riot_id.to_string();
    }
    if !game_name.is_empty() && !tag_line.is_empty() {
        return format!("{game_name}#{tag_line}");
    }
    if !summoner_name.is_empty() {
        return summoner_name.to_string();
    }
    game_name.to_string()
}

fn compose_display(game_name: &str, summoner_name: &str, riot_id: &str) -> String {
    if !game_name.is_empty() {
        return game_name.to_string();
    }
    let source = if !summoner_name.is_empty() {
        summoner_name
    } else {
        riot_id
    };
    source
        .split('#')
        .next()
        .unwrap_or(source)
        .trim()
        .to_string()
}

fn champion_label(name: &str, raw: &str) -> String {
    if !name.is_empty() {
        return name.to_string();
    }
    const PREFIX: &str = "game_character_displayname_";
    raw.strip_prefix(PREFIX).unwrap_or(raw).replace('_', " ")
}

fn finite_u32(value: f64) -> u32 {
    if value.is_finite() && value > 0.0 {
        value as u32
    } else {
        0
    }
}

fn default_item_count() -> u32 {
    1
}

#[derive(Debug, Default, Deserialize)]
struct RawAbilities {
    #[serde(default, rename = "Q")]
    q: RawAbility,
    #[serde(default, rename = "W")]
    w: RawAbility,
    #[serde(default, rename = "E")]
    e: RawAbility,
    #[serde(default, rename = "R")]
    r: RawAbility,
}

#[derive(Debug, Default, Deserialize)]
struct RawAbility {
    #[serde(default, rename = "abilityLevel")]
    ability_level: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct RawGameEvent {
    #[serde(default, rename = "EventName")]
    event_name: String,
    #[serde(default, rename = "EventTime")]
    event_time: f64,
    #[serde(default, rename = "KillerName")]
    killer_name: String,
    #[serde(default, rename = "Assisters")]
    assisters: Vec<String>,
    /// Accepted from the payload. Dragon type never becomes a soul or respawn timer.
    #[serde(default, rename = "DragonType")]
    #[allow(dead_code)]
    dragon_type: String,
    #[serde(default, rename = "TurretKilled")]
    turret_killed: String,
    #[serde(default, rename = "InhibKilled", alias = "InhibitorKilled")]
    inhib_killed: String,
}

#[derive(Clone, Copy)]
enum ObjectiveKind {
    Turret,
    Inhib,
    Dragon,
    Baron,
    Herald,
    Grub,
}

fn deserialize_events<'de, D>(deserializer: D) -> Result<Vec<RawGameEvent>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(events_from_value(value))
}

fn events_from_value(value: serde_json::Value) -> Vec<RawGameEvent> {
    let items = match value {
        serde_json::Value::Array(items) => items,
        serde_json::Value::Object(mut map) => {
            let Some(inner) = map.remove("Events").or_else(|| map.remove("events")) else {
                return Vec::new();
            };
            match inner {
                serde_json::Value::Array(items) => items,
                _ => return Vec::new(),
            }
        }
        _ => return Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect()
}

fn ability_levels(abilities: &RawAbilities) -> LiveAbilityLevels {
    LiveAbilityLevels {
        q: ability_rank(&abilities.q),
        w: ability_rank(&abilities.w),
        e: ability_rank(&abilities.e),
        r: ability_rank(&abilities.r),
    }
}

fn ability_rank(ability: &RawAbility) -> u32 {
    ability.ability_level.map(finite_u32).unwrap_or(0)
}

fn summarize_objectives(events: &[RawGameEvent], players: &[LivePlayer]) -> LiveObjectiveSummary {
    let mut summary = LiveObjectiveSummary::default();
    for event in events {
        if !event.event_time.is_finite() {
            continue;
        }
        let Some(kind) = objective_kind(&event.event_name) else {
            continue;
        };
        let Some(team) = objective_team(kind, event, players) else {
            continue;
        };
        add_objective(&mut summary, kind, team);
    }
    summary
}

fn objective_kind(name: &str) -> Option<ObjectiveKind> {
    match name.trim().to_ascii_uppercase().as_str() {
        "TURRETKILLED" | "TURRET_KILLED" => Some(ObjectiveKind::Turret),
        "INHIBKILLED" | "INHIBITORKILLED" | "INHIBITOR_KILLED" => Some(ObjectiveKind::Inhib),
        "DRAGONKILL" | "DRAGON_KILL" => Some(ObjectiveKind::Dragon),
        "BARONKILL" | "BARON_KILL" => Some(ObjectiveKind::Baron),
        "HERALDKILL" | "HERALD_KILL" | "RIFTHERALDKILL" => Some(ObjectiveKind::Herald),
        "HORDEKILL" | "HORDE_KILL" | "VOIDGRUBKILL" | "GRUBKILL" => Some(ObjectiveKind::Grub),
        _ => None,
    }
}

fn objective_team(
    kind: ObjectiveKind,
    event: &RawGameEvent,
    players: &[LivePlayer],
) -> Option<TeamSide> {
    match kind {
        ObjectiveKind::Turret => structure_taker(&event.turret_killed, &event.killer_name, players),
        ObjectiveKind::Inhib => structure_taker(&event.inhib_killed, &event.killer_name, players),
        ObjectiveKind::Dragon
        | ObjectiveKind::Baron
        | ObjectiveKind::Herald
        | ObjectiveKind::Grub => killer_team(&event.killer_name, &event.assisters, players),
    }
}

fn structure_taker(structure: &str, killer: &str, players: &[LivePlayer]) -> Option<TeamSide> {
    if let Some(team) = player_team(players, killer) {
        return Some(team);
    }
    // A minion or empty killer leaves the plate name as the team signal.
    // `Turret_T1_*` and `Barracks_T1_*` belong to Order, so Chaos took them.
    if let Some(owner) = team_token(structure) {
        return Some(owner.opposite());
    }
    team_token(killer)
}

fn killer_team(killer: &str, assisters: &[String], players: &[LivePlayer]) -> Option<TeamSide> {
    if let Some(team) = player_team(players, killer).or_else(|| team_token(killer)) {
        return Some(team);
    }
    assisters.iter().find_map(|name| player_team(players, name))
}

fn player_team(players: &[LivePlayer], name: &str) -> Option<TeamSide> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let bare = strip_riot_tag(name);
    players
        .iter()
        .find(|player| {
            player.riot_id.eq_ignore_ascii_case(name)
                || player.display_name.eq_ignore_ascii_case(name)
                || strip_riot_tag(&player.riot_id).eq_ignore_ascii_case(bare)
                || player.display_name.eq_ignore_ascii_case(bare)
        })
        .map(|player| player.team)
}

fn team_token(name: &str) -> Option<TeamSide> {
    let upper = name.to_ascii_uppercase();
    let order = has_team_code(&upper, "T1");
    let chaos = has_team_code(&upper, "T2");
    match (order, chaos) {
        (true, false) => Some(TeamSide::Order),
        (false, true) => Some(TeamSide::Chaos),
        _ => None,
    }
}

fn has_team_code(upper: &str, code: &str) -> bool {
    upper.match_indices(code).any(|(index, _)| {
        let before_ok = index == 0 || !upper.as_bytes()[index - 1].is_ascii_alphanumeric();
        let after = index + code.len();
        let after_ok = after >= upper.len() || !upper.as_bytes()[after].is_ascii_alphanumeric();
        before_ok && after_ok
    })
}

fn add_objective(summary: &mut LiveObjectiveSummary, kind: ObjectiveKind, team: TeamSide) {
    let slot = match (kind, team) {
        (ObjectiveKind::Turret, TeamSide::Order) => &mut summary.order_turrets,
        (ObjectiveKind::Turret, TeamSide::Chaos) => &mut summary.chaos_turrets,
        (ObjectiveKind::Inhib, TeamSide::Order) => &mut summary.order_inhibs,
        (ObjectiveKind::Inhib, TeamSide::Chaos) => &mut summary.chaos_inhibs,
        (ObjectiveKind::Dragon, TeamSide::Order) => &mut summary.order_dragons,
        (ObjectiveKind::Dragon, TeamSide::Chaos) => &mut summary.chaos_dragons,
        (ObjectiveKind::Baron, TeamSide::Order) => &mut summary.order_barons,
        (ObjectiveKind::Baron, TeamSide::Chaos) => &mut summary.chaos_barons,
        (ObjectiveKind::Herald, TeamSide::Order) => &mut summary.order_heralds,
        (ObjectiveKind::Herald, TeamSide::Chaos) => &mut summary.chaos_heralds,
        (ObjectiveKind::Grub, TeamSide::Order) => &mut summary.order_grubs,
        (ObjectiveKind::Grub, TeamSide::Chaos) => &mut summary.chaos_grubs,
    };
    *slot = slot.saturating_add(1);
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAllGameData {
    #[serde(default)]
    active_player: RawActivePlayer,
    #[serde(default)]
    all_players: Vec<RawPlayer>,
    #[serde(default)]
    game_data: RawGameData,
    #[serde(default, deserialize_with = "deserialize_events")]
    events: Vec<RawGameEvent>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawActivePlayer {
    #[serde(default)]
    summoner_name: String,
    #[serde(default)]
    riot_id: String,
    #[serde(default)]
    riot_id_game_name: String,
    #[serde(default)]
    riot_id_tag_line: String,
    #[serde(default)]
    level: f64,
    #[serde(default)]
    current_gold: f64,
    #[serde(default)]
    abilities: RawAbilities,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawGameData {
    #[serde(default)]
    game_time: f64,
    #[serde(default)]
    game_mode: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPlayer {
    #[serde(default)]
    summoner_name: String,
    #[serde(default)]
    riot_id: String,
    #[serde(default)]
    riot_id_game_name: String,
    #[serde(default)]
    riot_id_tag_line: String,
    #[serde(default)]
    champion_name: String,
    #[serde(default)]
    raw_champion_name: String,
    #[serde(default)]
    team: String,
    #[serde(default)]
    position: String,
    #[serde(default)]
    level: f64,
    #[serde(default)]
    is_dead: bool,
    #[serde(default)]
    scores: RawScores,
    #[serde(default)]
    items: Vec<RawItem>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawScores {
    #[serde(default)]
    kills: f64,
    #[serde(default)]
    deaths: f64,
    #[serde(default)]
    assists: f64,
    #[serde(default)]
    creep_score: f64,
    #[serde(default)]
    ward_score: f64,
}

#[derive(Debug, Deserialize)]
struct RawItem {
    #[serde(default, rename = "itemID", alias = "itemId")]
    item_id: u32,
    #[serde(default = "default_item_count")]
    count: u32,
    #[serde(default)]
    slot: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use yumyum_core::{ItemEntry, LiveAbilityLevels, LiveObjectiveSummary, Role, TeamSide};

    fn ranked_fixture() -> &'static str {
        r#"{
          "activePlayer": {
            "summonerName": "Faker#KR1",
            "riotId": "Faker#KR1",
            "riotIdGameName": "Faker",
            "riotIdTagLine": "KR1",
            "level": 10,
            "currentGold": 950.0
          },
          "allPlayers": [
            {
              "summonerName": "Faker",
              "riotId": "Faker#KR1",
              "riotIdGameName": "Faker",
              "riotIdTagLine": "KR1",
              "championName": "Ahri",
              "team": "ORDER",
              "position": "MIDDLE",
              "level": 10,
              "isDead": false,
              "scores": {"kills": 3, "deaths": 1, "assists": 2, "creepScore": 90, "wardScore": 12.0},
              "items": [
                {"itemID": 3031, "count": 1, "slot": 0},
                {"itemID": 2003, "count": 2, "slot": 1},
                {"itemID": 0, "count": 1, "slot": 2}
              ]
            },
            {
              "summonerName": "Chovy",
              "riotIdGameName": "Chovy",
              "riotIdTagLine": "KR1",
              "rawChampionName": "game_character_displayname_Orianna",
              "team": "CHAOS",
              "position": "MIDDLE",
              "level": 10,
              "scores": {"kills": 1, "deaths": 2, "assists": 0, "creepScore": 88, "wardScore": 10},
              "items": [
                {"itemId": 1055, "slot": 0}
              ]
            }
          ],
          "gameData": {"gameTime": 600.0, "gameMode": "CLASSIC", "mapNumber": 11}
        }"#
    }

    fn sample_catalog() -> ItemCatalog {
        ItemCatalog::from_entries(
            "15.24.1",
            vec![
                ItemEntry {
                    id: 1055,
                    name: "Doran's Blade".into(),
                    total_gold: 450,
                    base_gold: 450,
                    sell_gold: 180,
                    from: vec![],
                    into: vec![],
                    is_boot: false,
                    is_consumable: false,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
                ItemEntry {
                    id: 3031,
                    name: "Infinity Edge".into(),
                    total_gold: 3600,
                    base_gold: 725,
                    sell_gold: 2520,
                    from: vec![1038],
                    into: vec![],
                    is_boot: false,
                    is_consumable: false,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
                ItemEntry {
                    id: 2003,
                    name: "Health Potion".into(),
                    total_gold: 50,
                    base_gold: 50,
                    sell_gold: 20,
                    from: vec![],
                    into: vec![],
                    is_boot: false,
                    is_consumable: true,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
            ],
        )
    }

    #[test]
    fn parses_allgamedata_into_live_state_and_gold() {
        let state =
            parse_allgamedata_bytes(ranked_fixture().as_bytes(), QueueType::RankedSolo).unwrap();
        assert_eq!(state.game_time_secs, 600.0);
        assert_eq!(state.game_mode, "CLASSIC");
        assert_eq!(state.queue_type, QueueType::RankedSolo);
        assert_eq!(state.active_player_riot_id, "Faker#KR1");
        assert_eq!(state.active_player_level, 10);
        assert_eq!(state.active_player_current_gold, 950.0);
        assert_eq!(state.abilities, LiveAbilityLevels::default());
        assert_eq!(state.objectives, LiveObjectiveSummary::default());
        assert_eq!(state.players.len(), 2);

        let faker = &state.players[0];
        assert_eq!(faker.display_name, "Faker");
        assert_eq!(faker.champion_name, "Ahri");
        assert_eq!(faker.team, TeamSide::Order);
        assert_eq!(faker.position, Role::Mid);
        assert_eq!(faker.creep_score, 90);
        assert_eq!(faker.ward_score, 12.0);
        assert_eq!(faker.items.len(), 2);
        assert_eq!(faker.items[1].count, 2);

        let chovy = &state.players[1];
        assert_eq!(chovy.riot_id, "Chovy#KR1");
        assert_eq!(chovy.champion_name, "Orianna");
        assert_eq!(chovy.team, TeamSide::Chaos);
        assert_eq!(chovy.items.len(), 1);
        assert_eq!(chovy.items[0].count, 1);

        let snap = compute_gold_diff(&state, &sample_catalog(), &[]).unwrap();
        assert_eq!(snap.order_total_gold, 3700);
        assert_eq!(snap.chaos_total_gold, 450);
        assert_eq!(snap.team_gold_diff, 3250);
        assert!(snap.lanes[0].is_local_lane);
    }

    #[test]
    fn queue_hint_is_stored_for_modes_without_a_queue_field() {
        let raw = br#"{"gameData":{"gameMode":"ARAM","gameTime":12},"activePlayer":{"summonerName":"A#B","level":3,"currentGold":20},"allPlayers":[]}"#;
        let state = parse_allgamedata_bytes(raw, QueueType::Aram).unwrap();
        assert_eq!(state.queue_type, QueueType::Aram);
        assert_eq!(state.game_mode, "ARAM");
        assert_eq!(state.active_player_riot_id, "A#B");
        assert!(state.players.is_empty());
        assert_eq!(state.abilities, LiveAbilityLevels::default());
        assert_eq!(state.objectives, LiveObjectiveSummary::default());
    }

    #[test]
    fn parses_active_player_ability_levels() {
        let raw = br#"{
            "activePlayer": {
                "summonerName": "A#B",
                "level": 7,
                "abilities": {
                    "Passive": {"displayName": "Essence Theft"},
                    "Q": {"abilityLevel": 3, "displayName": "Orb of Deception"},
                    "W": {"abilityLevel": 1},
                    "E": {"abilityLevel": 2},
                    "R": {"abilityLevel": 1}
                }
            },
            "allPlayers": [],
            "gameData": {"gameTime": 400, "gameMode": "CLASSIC"}
        }"#;
        let state = parse_allgamedata_bytes(raw, QueueType::RankedSolo).unwrap();
        assert_eq!(
            state.abilities,
            LiveAbilityLevels {
                q: 3,
                w: 1,
                e: 2,
                r: 1
            }
        );
        assert_eq!(state.objectives, LiveObjectiveSummary::default());
    }

    #[test]
    fn counts_completed_objectives_without_respawn_timers() {
        let raw = br#"{
            "activePlayer": {"summonerName": "Faker#KR1", "level": 11, "currentGold": 400},
            "allPlayers": [
                {
                    "riotId": "Faker#KR1",
                    "riotIdGameName": "Faker",
                    "championName": "Ahri",
                    "team": "ORDER",
                    "position": "MIDDLE",
                    "level": 11,
                    "scores": {"kills": 2, "deaths": 0, "assists": 1, "creepScore": 90, "wardScore": 8},
                    "items": []
                },
                {
                    "riotId": "Chovy#KR1",
                    "riotIdGameName": "Chovy",
                    "championName": "Orianna",
                    "team": "CHAOS",
                    "position": "MIDDLE",
                    "level": 11,
                    "scores": {"kills": 1, "deaths": 2, "assists": 0, "creepScore": 80, "wardScore": 6},
                    "items": []
                }
            ],
            "events": {"Events": [
                {"EventName": "GameStart", "EventTime": 0.0},
                {"EventName": "ChampionKill", "EventTime": 180.0, "KillerName": "Faker", "Assisters": ["Chovy"]},
                {"EventName": "TurretKilled", "EventTime": 600.0, "KillerName": "Faker", "TurretKilled": "Turret_T2_C_05_A", "Assisters": []},
                {"EventName": "TurretKilled", "EventTime": 700.0, "KillerName": "Minion_T1_R_03", "TurretKilled": "Turret_T2_L_03_A", "Assisters": []},
                {"EventName": "TurretKilled", "EventTime": 740.0, "KillerName": "Chovy", "TurretKilled": "Turret_T1_R_03_A", "Assisters": []},
                {"EventName": "InhibKilled", "EventTime": 900.0, "KillerName": "Minion_T2_C_02", "InhibKilled": "Barracks_T1_C1", "Assisters": ["Chovy"]},
                {"EventName": "DragonKill", "EventTime": 360.0, "KillerName": "Chovy", "DragonType": "Fire", "Assisters": []},
                {"EventName": "BaronKill", "EventTime": 1200.0, "KillerName": "Faker", "Assisters": []},
                {"EventName": "HeraldKill", "EventTime": 480.0, "KillerName": "", "Assisters": ["Faker"]},
                {"EventName": "HordeKill", "EventTime": 300.0, "KillerName": "Chovy", "Assisters": []},
                {"EventName": "HordeKill", "EventTime": 301.0, "KillerName": "Chovy", "Assisters": []}
            ]},
            "gameData": {"gameTime": 800.0, "gameMode": "CLASSIC"}
        }"#;
        let state = parse_allgamedata_bytes(raw, QueueType::RankedSolo).unwrap();
        assert_eq!(state.objectives.order_turrets, 2);
        assert_eq!(state.objectives.chaos_turrets, 1);
        assert_eq!(state.objectives.order_inhibs, 0);
        assert_eq!(state.objectives.chaos_inhibs, 1);
        assert_eq!(state.objectives.order_dragons, 0);
        assert_eq!(state.objectives.chaos_dragons, 1);
        assert_eq!(state.objectives.order_barons, 1);
        assert_eq!(state.objectives.chaos_barons, 0);
        assert_eq!(state.objectives.order_heralds, 1);
        assert_eq!(state.objectives.chaos_heralds, 0);
        assert_eq!(state.objectives.order_grubs, 0);
        assert_eq!(state.objectives.chaos_grubs, 2);
        assert_eq!(state.abilities, LiveAbilityLevels::default());
    }

    #[test]
    fn identical_payloads_skip_parsing() {
        let bytes = ranked_fixture().as_bytes();
        assert_eq!(fingerprint_bytes(bytes), fingerprint_bytes(bytes));
        assert_ne!(fingerprint_bytes(bytes), fingerprint_bytes(b"{\"no\":1}"));

        let (hash, first) = decode_lcd_payload(None, bytes, QueueType::RankedSolo);
        assert!(matches!(first, LcdDecode::Parsed(_)));
        let (_, second) = decode_lcd_payload(Some(hash), bytes, QueueType::RankedSolo);
        assert!(matches!(second, LcdDecode::Unchanged));

        let (bad_hash, bad) = decode_lcd_payload(None, b"not-json", QueueType::RankedSolo);
        assert!(matches!(bad, LcdDecode::Invalid(_)));
        let (_, again) = decode_lcd_payload(Some(bad_hash), b"not-json", QueueType::RankedSolo);
        assert!(matches!(again, LcdDecode::Unchanged));
    }

    #[test]
    fn poll_state_walks_idle_live_unchanged_refused_without_a_duplicate_end() {
        let mut state = LcdPollState::default();
        assert_eq!(state, LcdPollState::Idle);
        assert_eq!(state.poll_interval_ms(250), IDLE_POLL_MS);
        assert_eq!(state.poll_interval_ms(0), IDLE_POLL_MS);
        assert_eq!(state.poll_interval_ms(5_000), 5_000);

        let bytes = ranked_fixture().as_bytes();
        match state.on_payload(bytes, QueueType::RankedSolo) {
            LcdPollAction::EmitUpdated(game) => {
                assert_eq!(game.game_time_secs, 600.0);
                assert_eq!(game.queue_type, QueueType::RankedSolo);
            }
            other => panic!("first payload should emit, got {other:?}"),
        }
        assert_eq!(state.poll_interval_ms(250), 250);
        assert_eq!(state.poll_interval_ms(10), MIN_POLL_MS);
        let live_hash = match state {
            LcdPollState::Live { last_hash } => last_hash,
            LcdPollState::Idle => panic!("payload should enter Live"),
        };

        assert!(matches!(
            state.on_payload(bytes, QueueType::RankedSolo),
            LcdPollAction::None
        ));
        assert_eq!(
            state,
            LcdPollState::Live {
                last_hash: live_hash
            }
        );

        let changed = ranked_fixture().replace("600.0", "601.0");
        match state.on_payload(changed.as_bytes(), QueueType::RankedSolo) {
            LcdPollAction::EmitUpdated(game) => assert_eq!(game.game_time_secs, 601.0),
            other => panic!("new hash should emit, got {other:?}"),
        }
        assert!(matches!(
            state,
            LcdPollState::Live { last_hash } if last_hash != live_hash
        ));

        assert!(matches!(state.on_refused(), LcdPollAction::EmitEnded));
        assert_eq!(state, LcdPollState::Idle);
        assert_eq!(state.poll_interval_ms(250), IDLE_POLL_MS);
        assert!(matches!(state.on_refused(), LcdPollAction::None));
        assert_eq!(state, LcdPollState::Idle);
    }

    #[test]
    fn invalid_payloads_stay_live_until_refused_and_errors_do_not_end_the_game() {
        let mut state = LcdPollState::default();
        assert!(matches!(
            state.on_error("connect timeout".into()),
            LcdPollAction::LogError(err) if err == "connect timeout"
        ));
        assert_eq!(state, LcdPollState::Idle);
        assert!(matches!(state.on_refused(), LcdPollAction::None));

        assert!(matches!(
            state.on_payload(b"not-json", QueueType::Aram),
            LcdPollAction::LogInvalid(_)
        ));
        assert!(matches!(state, LcdPollState::Live { .. }));
        assert_eq!(state.poll_interval_ms(250), 250);
        assert!(matches!(
            state.on_payload(b"not-json", QueueType::Aram),
            LcdPollAction::None
        ));
        assert!(matches!(
            state.on_payload(b"also-not-json", QueueType::Aram),
            LcdPollAction::LogInvalid(_)
        ));

        assert!(matches!(
            state.on_error("status 500".into()),
            LcdPollAction::LogError(err) if err == "status 500"
        ));
        assert!(matches!(state, LcdPollState::Live { .. }));
        assert!(matches!(state.on_refused(), LcdPollAction::EmitEnded));
        assert_eq!(state, LcdPollState::Idle);
        assert!(matches!(state.on_refused(), LcdPollAction::None));
    }
}
