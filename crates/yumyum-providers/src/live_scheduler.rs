//! Progressive live-game fetch.
//!
//! Order is fixed: Spectator-V5, then League-V4 for every visible player, then
//! Match-V5 and Champion-Mastery-V4. The lane opponent is enriched before the
//! other enemies, and allies last. At most four Riot requests are in flight.
//! A 429 stops new work and reports `Retry-After`. Hidden players are not queried.
//! OP.GG is not used.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use yumyum_core::{
    AllyLaneHint, ChampionCatalog, DraftMetaTable, FetchCellStatus, LiveParticipant, LiveRoster,
    RankedEntry, RankedGameRow, RankedWindow, Region, Role, SpectatorGame, summarize_ranked_window,
};
use yumyum_storage::Storage;

use crate::riot_api::{RiotApiError, parse_lol_match};
use crate::util::{json_u32, json_u64};

const LIVE_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub enum LiveFetchUpdate {
    Spectator(SpectatorGame),
    Rank {
        puuid: String,
        rank: Option<RankedEntry>,
        status: FetchCellStatus,
    },
    History {
        puuid: String,
        window: RankedWindow,
        status: FetchCellStatus,
    },
    Mastery {
        puuid: String,
        level: Option<u32>,
        points: Option<u64>,
        known: bool,
        status: FetchCellStatus,
    },
    RateLimited {
        retry_after_secs: u64,
        incomplete: u32,
    },
    Failed {
        message: String,
    },
    Unavailable,
    Finished,
}

#[async_trait]
pub trait LiveDataSource: Send + Sync {
    async fn spectator(
        &self,
        region: Region,
        puuid: &str,
    ) -> Result<Option<SpectatorGame>, RiotApiError>;

    async fn league_entries(
        &self,
        region: Region,
        puuid: &str,
    ) -> Result<Vec<RankedEntry>, RiotApiError>;

    async fn match_ids(
        &self,
        region: Region,
        puuid: &str,
        queue: Option<u32>,
    ) -> Result<Vec<String>, RiotApiError>;

    async fn match_json(
        &self,
        region: Region,
        match_id: &str,
    ) -> Result<Option<Value>, RiotApiError>;

    async fn mastery(
        &self,
        region: Region,
        puuid: &str,
        champion_id: u32,
    ) -> Result<Option<(u32, u64)>, RiotApiError>;
}

pub struct LiveFetchPlan {
    pub region: Region,
    pub puuid: String,
    pub catalog: Arc<std::sync::RwLock<ChampionCatalog>>,
    pub storage: Option<Storage>,
    pub meta: Option<DraftMetaTable>,
    pub hints: Vec<AllyLaneHint>,
}

pub fn enrichment_order(
    game: &SpectatorGame,
    local_puuid: &str,
    hints: &[AllyLaneHint],
    meta: Option<&DraftMetaTable>,
) -> Vec<String> {
    let roster = LiveRoster::from_spectator(game, Some(local_puuid), hints, meta);
    let mut order = Vec::new();
    let local_lane = roster
        .ally_board
        .slots
        .iter()
        .find(|slot| {
            roster
                .allies
                .get(slot.player_index)
                .is_some_and(|player| player.is_local)
        })
        .map(|slot| slot.role);
    if let Some(role) = local_lane
        && let Some(slot) = roster.enemy_board.slot(role)
        && let Some(player) = roster.enemies.get(slot.player_index)
    {
        push_visible(&mut order, player);
    }
    for role in Role::LANES {
        if let Some(slot) = roster.enemy_board.slot(role)
            && let Some(player) = roster.enemies.get(slot.player_index)
        {
            push_visible(&mut order, player);
        }
    }
    for player in &roster.allies {
        push_visible(&mut order, player);
    }
    order
}

pub async fn run_live_fetch<S>(source: S, plan: LiveFetchPlan, tx: mpsc::Sender<LiveFetchUpdate>)
where
    S: LiveDataSource + Clone + 'static,
{
    let game = match source.spectator(plan.region, &plan.puuid).await {
        Ok(Some(game)) => game,
        Ok(None) => {
            let _ = tx.send(LiveFetchUpdate::Unavailable).await;
            return;
        }
        Err(RiotApiError::RateLimited { retry_after_secs }) => {
            let _ = tx
                .send(LiveFetchUpdate::RateLimited {
                    retry_after_secs,
                    incomplete: 10,
                })
                .await;
            return;
        }
        Err(error) => {
            let _ = tx
                .send(LiveFetchUpdate::Failed {
                    message: error.to_string(),
                })
                .await;
            return;
        }
    };
    let queue = game.queue;
    let order = enrichment_order(&game, &plan.puuid, &plan.hints, plan.meta.as_ref());
    let champions: Vec<(String, u32)> = order
        .iter()
        .map(|puuid| {
            let champion_id = game
                .participants
                .iter()
                .find(|player| &player.puuid == puuid)
                .map(|player| player.champion_id)
                .unwrap_or(0);
            (puuid.clone(), champion_id)
        })
        .collect();
    let _ = tx.send(LiveFetchUpdate::Spectator(game)).await;

    let stop = Arc::new(AtomicBool::new(false));
    let semaphore = Arc::new(Semaphore::new(LIVE_CONCURRENCY));
    league_wave(&source, &plan, &order, queue, &tx, &stop, &semaphore).await;
    if stop.load(Ordering::Relaxed) {
        return;
    }
    for (puuid, champion_id) in &champions {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if !enrich_player(
            &source,
            &plan,
            puuid,
            *champion_id,
            queue,
            &tx,
            &stop,
            &semaphore,
        )
        .await
        {
            break;
        }
    }
    if !stop.load(Ordering::Relaxed) {
        let _ = tx.send(LiveFetchUpdate::Finished).await;
    }
}

fn push_visible(order: &mut Vec<String>, player: &LiveParticipant) {
    if player.is_hidden || player.puuid.is_empty() || order.iter().any(|id| id == &player.puuid) {
        return;
    }
    order.push(player.puuid.clone());
}

async fn league_wave<S: LiveDataSource + Clone + 'static>(
    source: &S,
    plan: &LiveFetchPlan,
    order: &[String],
    queue: yumyum_core::QueueType,
    tx: &mpsc::Sender<LiveFetchUpdate>,
    stop: &Arc<AtomicBool>,
    semaphore: &Arc<Semaphore>,
) {
    let mut tasks = JoinSet::new();
    for puuid in order {
        let source = source.clone();
        let puuid = puuid.clone();
        let region = plan.region;
        let stop = Arc::clone(stop);
        let semaphore = Arc::clone(semaphore);
        let sender = tx.clone();
        tasks.spawn(async move {
            let Ok(permit) = semaphore.acquire_owned().await else {
                return;
            };
            if stop.load(Ordering::Relaxed) {
                drop(permit);
                return;
            }
            let result = source.league_entries(region, &puuid).await;
            drop(permit);
            match result {
                Ok(entries) => {
                    let _ = sender
                        .send(LiveFetchUpdate::Rank {
                            puuid,
                            rank: yumyum_core::pick_ranked_entry(&entries, queue),
                            status: FetchCellStatus::Ready,
                        })
                        .await;
                }
                Err(RiotApiError::RateLimited { retry_after_secs }) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = sender
                        .send(LiveFetchUpdate::RateLimited {
                            retry_after_secs,
                            incomplete: 0,
                        })
                        .await;
                    let _ = sender
                        .send(LiveFetchUpdate::Rank {
                            puuid,
                            rank: None,
                            status: FetchCellStatus::Unavailable,
                        })
                        .await;
                }
                Err(RiotApiError::NotFound) => {
                    let _ = sender
                        .send(LiveFetchUpdate::Rank {
                            puuid,
                            rank: None,
                            status: FetchCellStatus::Ready,
                        })
                        .await;
                }
                Err(_) => {
                    let _ = sender
                        .send(LiveFetchUpdate::Rank {
                            puuid,
                            rank: None,
                            status: FetchCellStatus::Unavailable,
                        })
                        .await;
                }
            }
        });
    }
    while tasks.join_next().await.is_some() {}
}

#[allow(clippy::too_many_arguments)]
async fn enrich_player<S: LiveDataSource + Clone + 'static>(
    source: &S,
    plan: &LiveFetchPlan,
    puuid: &str,
    champion_id: u32,
    queue: yumyum_core::QueueType,
    tx: &mpsc::Sender<LiveFetchUpdate>,
    stop: &Arc<AtomicBool>,
    semaphore: &Arc<Semaphore>,
) -> bool {
    let ids = match source
        .match_ids(
            plan.region,
            puuid,
            yumyum_core::live_match_queue_filter(queue),
        )
        .await
    {
        Ok(ids) => ids.into_iter().take(20).collect::<Vec<_>>(),
        Err(RiotApiError::RateLimited { retry_after_secs }) => {
            stop.store(true, Ordering::Relaxed);
            let _ = tx
                .send(LiveFetchUpdate::RateLimited {
                    retry_after_secs,
                    incomplete: 1,
                })
                .await;
            let _ = tx
                .send(LiveFetchUpdate::History {
                    puuid: puuid.to_string(),
                    window: summarize_ranked_window(0, &[]),
                    status: FetchCellStatus::Unavailable,
                })
                .await;
            return false;
        }
        Err(_) => {
            let _ = tx
                .send(LiveFetchUpdate::History {
                    puuid: puuid.to_string(),
                    window: summarize_ranked_window(champion_id, &[]),
                    status: FetchCellStatus::Unavailable,
                })
                .await;
            return fetch_mastery(source, plan, puuid, champion_id, tx, stop).await;
        }
    };
    let mut rows = Vec::new();
    let mut tasks = JoinSet::new();
    for match_id in ids {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let source = source.clone();
        let region = plan.region;
        let storage = plan.storage.clone();
        let semaphore = Arc::clone(semaphore);
        let stop = Arc::clone(stop);
        tasks.spawn(async move {
            let Ok(permit) = semaphore.acquire_owned().await else {
                return MatchLoad::Miss;
            };
            if stop.load(Ordering::Relaxed) {
                drop(permit);
                return MatchLoad::Miss;
            }
            let loaded = load_match(&source, storage.as_ref(), region, &match_id).await;
            drop(permit);
            match loaded {
                Ok(Some(body)) => MatchLoad::Body(body),
                Ok(None) => MatchLoad::Miss,
                Err(RiotApiError::RateLimited { retry_after_secs }) => {
                    MatchLoad::Limited(retry_after_secs)
                }
                Err(_) => MatchLoad::Miss,
            }
        });
    }
    let mut limited_for = None;
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(MatchLoad::Body(body)) => {
                let catalog = plan
                    .catalog
                    .read()
                    .unwrap_or_else(|error| error.into_inner());
                if let Some(summary) = parse_lol_match(&body, puuid, plan.region, &catalog) {
                    rows.push(row_from_summary(&summary));
                }
            }
            Ok(MatchLoad::Limited(retry_after_secs)) => {
                limited_for = Some(retry_after_secs);
                stop.store(true, Ordering::Relaxed);
            }
            _ => {}
        }
    }
    if let Some(retry_after_secs) = limited_for {
        let _ = tx
            .send(LiveFetchUpdate::RateLimited {
                retry_after_secs,
                incomplete: 1,
            })
            .await;
        let _ = tx
            .send(LiveFetchUpdate::History {
                puuid: puuid.to_string(),
                window: summarize_ranked_window(champion_id, &[]),
                status: FetchCellStatus::Unavailable,
            })
            .await;
        let _ = tx
            .send(LiveFetchUpdate::Mastery {
                puuid: puuid.to_string(),
                level: None,
                points: None,
                known: false,
                status: FetchCellStatus::Unavailable,
            })
            .await;
        return false;
    }
    let window = summarize_ranked_window(champion_id, &rows);
    let _ = tx
        .send(LiveFetchUpdate::History {
            puuid: puuid.to_string(),
            window,
            status: FetchCellStatus::Ready,
        })
        .await;
    if stop.load(Ordering::Relaxed) {
        return false;
    }
    fetch_mastery(source, plan, puuid, champion_id, tx, stop).await
}

enum MatchLoad {
    Body(Value),
    Limited(u64),
    Miss,
}

async fn fetch_mastery<S: LiveDataSource>(
    source: &S,
    plan: &LiveFetchPlan,
    puuid: &str,
    champion_id: u32,
    tx: &mpsc::Sender<LiveFetchUpdate>,
    stop: &Arc<AtomicBool>,
) -> bool {
    match source.mastery(plan.region, puuid, champion_id).await {
        Ok(mastery) => {
            let (level, points, known) = match mastery {
                Some((level, points)) => (Some(level), Some(points), true),
                None => (Some(0), Some(0), true),
            };
            let _ = tx
                .send(LiveFetchUpdate::Mastery {
                    puuid: puuid.to_string(),
                    level,
                    points,
                    known,
                    status: FetchCellStatus::Ready,
                })
                .await;
            true
        }
        Err(RiotApiError::RateLimited { retry_after_secs }) => {
            stop.store(true, Ordering::Relaxed);
            let _ = tx
                .send(LiveFetchUpdate::RateLimited {
                    retry_after_secs,
                    incomplete: 1,
                })
                .await;
            let _ = tx
                .send(LiveFetchUpdate::Mastery {
                    puuid: puuid.to_string(),
                    level: None,
                    points: None,
                    known: false,
                    status: FetchCellStatus::Unavailable,
                })
                .await;
            false
        }
        Err(_) => {
            let _ = tx
                .send(LiveFetchUpdate::Mastery {
                    puuid: puuid.to_string(),
                    level: None,
                    points: None,
                    known: false,
                    status: FetchCellStatus::Unavailable,
                })
                .await;
            true
        }
    }
}

fn row_from_summary(summary: &yumyum_core::MatchSummary) -> RankedGameRow {
    RankedGameRow {
        champion_id: summary.champion_id,
        role: summary.role,
        win: summary.win,
        remake: summary.is_remake,
        kills: summary.kills,
        deaths: summary.deaths,
        assists: summary.assists,
        cs: summary.cs.saturating_add(summary.jungle_cs),
        duration_secs: summary.duration_secs,
        kill_participation: summary.kill_participation,
        creation_epoch_ms: summary.creation_epoch_ms,
    }
}

async fn load_match<S: LiveDataSource>(
    source: &S,
    storage: Option<&Storage>,
    region: Region,
    match_id: &str,
) -> Result<Option<Value>, RiotApiError> {
    if let Some(storage) = storage
        && let Ok(Some(json)) = storage.get_cached_match(match_id)
        && let Ok(value) = serde_json::from_str::<Value>(&json)
    {
        return Ok(Some(value));
    }
    let value = source.match_json(region, match_id).await?;
    if let (Some(storage), Some(value)) = (storage, &value)
        && let Ok(json) = serde_json::to_string(value)
    {
        let _ = storage.upsert_cached_match(match_id, region, &json);
    }
    Ok(value)
}

pub fn mastery_from_json(body: &Value) -> Option<(u32, u64)> {
    let level = json_u32(body.get("championLevel"));
    let points = json_u64(body.get("championPoints"));
    if level == 0 && points == 0 && body.get("championId").is_none() {
        return None;
    }
    Some((level, points))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use yumyum_core::{QueueType, RiotId, Role, TeamSide};

    #[derive(Clone)]
    struct Mock {
        log: Arc<Mutex<Vec<String>>>,
        inflight: Arc<std::sync::atomic::AtomicUsize>,
        max_inflight: Arc<std::sync::atomic::AtomicUsize>,
        rate_limit_league: bool,
        limit_matches: bool,
        fail_ids: bool,
    }

    impl Mock {
        fn fresh(rate_limit_league: bool) -> Self {
            Self {
                log: Arc::new(Mutex::new(Vec::new())),
                inflight: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                max_inflight: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                rate_limit_league,
                limit_matches: false,
                fail_ids: false,
            }
        }

        fn note(&self, label: &str) {
            self.log.lock().unwrap().push(label.to_string());
        }

        async fn track(&self) {
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_inflight.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            self.inflight.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn part(
        puuid: &str,
        team: TeamSide,
        champ: u32,
        role_spell: [u32; 2],
        hidden: bool,
    ) -> yumyum_core::SpectatorParticipant {
        yumyum_core::SpectatorParticipant {
            puuid: puuid.to_string(),
            riot_id: RiotId::new(puuid, "EUW", Region::Euw1),
            champion_id: champ,
            champion_name: puuid.to_string(),
            team,
            spells: role_spell,
            keystone_id: 8112,
            sub_style_id: 8000,
            is_hidden: hidden,
        }
    }

    fn sample_game() -> SpectatorGame {
        let smite = [11, 4];
        let flash = [4, 12];
        SpectatorGame {
            game_id: 42,
            region: Region::Euw1,
            queue: QueueType::RankedSolo,
            game_length_secs: 12,
            participants: vec![
                part("top", TeamSide::Order, 1, flash, false),
                part("jgl", TeamSide::Order, 2, smite, false),
                part("local", TeamSide::Order, 3, flash, false),
                part("bot", TeamSide::Order, 4, flash, false),
                part("sup", TeamSide::Order, 5, flash, false),
                part("etop", TeamSide::Chaos, 6, flash, false),
                part("ejgl", TeamSide::Chaos, 7, smite, false),
                part("opp", TeamSide::Chaos, 8, flash, false),
                part("ebot", TeamSide::Chaos, 9, flash, false),
                part("ghost", TeamSide::Chaos, 10, flash, true),
            ],
        }
    }

    #[async_trait]
    impl LiveDataSource for Mock {
        async fn spectator(
            &self,
            _region: Region,
            _puuid: &str,
        ) -> Result<Option<SpectatorGame>, RiotApiError> {
            self.note("spectator");
            Ok(Some(sample_game()))
        }

        async fn league_entries(
            &self,
            _region: Region,
            puuid: &str,
        ) -> Result<Vec<RankedEntry>, RiotApiError> {
            self.track().await;
            self.note(&format!("league:{puuid}"));
            if self.rate_limit_league && puuid == "opp" {
                return Err(RiotApiError::RateLimited {
                    retry_after_secs: 40,
                });
            }
            Ok(Vec::new())
        }

        async fn match_ids(
            &self,
            _region: Region,
            puuid: &str,
            _queue: Option<u32>,
        ) -> Result<Vec<String>, RiotApiError> {
            self.note(&format!("ids:{puuid}"));
            if self.fail_ids {
                return Err(RiotApiError::Other("match ids unavailable".into()));
            }
            Ok(vec!["SHARED".to_string()])
        }

        async fn match_json(
            &self,
            _region: Region,
            match_id: &str,
        ) -> Result<Option<Value>, RiotApiError> {
            self.track().await;
            self.note(&format!("match:{match_id}"));
            if self.limit_matches {
                return Err(RiotApiError::RateLimited {
                    retry_after_secs: 40,
                });
            }
            Ok(Some(serde_json::json!({"metadata": {"matchId": match_id}})))
        }

        async fn mastery(
            &self,
            _region: Region,
            puuid: &str,
            _champion_id: u32,
        ) -> Result<Option<(u32, u64)>, RiotApiError> {
            self.note(&format!("mastery:{puuid}"));
            Ok(None)
        }
    }

    #[test]
    fn opponent_is_enriched_before_other_enemies_and_allies() {
        let game = sample_game();
        let mut allies = Vec::new();
        for (index, role) in Role::LANES.into_iter().enumerate() {
            allies.push(AllyLaneHint {
                champion_id: (index as u32) + 1,
                cell_id: index as i64,
                role,
            });
        }
        let order = enrichment_order(&game, "local", &allies, None);
        assert_eq!(order.first().map(String::as_str), Some("opp"));
        assert!(!order.iter().any(|id| id == "ghost"));
        let opp = order.iter().position(|id| id == "opp").unwrap();
        let ally = order.iter().position(|id| id == "local").unwrap();
        assert!(opp < ally);
        assert!(order.iter().position(|id| id == "etop").unwrap() < ally);
    }

    #[tokio::test]
    async fn scheduler_keeps_league_before_matches_and_caps_concurrency() {
        let mock = Mock::fresh(false);
        let (tx, mut rx) = mpsc::channel(64);
        let plan = LiveFetchPlan {
            region: Region::Euw1,
            puuid: "local".into(),
            catalog: Arc::new(std::sync::RwLock::new(ChampionCatalog::default())),
            storage: Some(Storage::open_in_memory().unwrap()),
            meta: None,
            hints: Role::LANES
                .into_iter()
                .enumerate()
                .map(|(index, role)| AllyLaneHint {
                    champion_id: (index as u32) + 1,
                    cell_id: index as i64,
                    role,
                })
                .collect(),
        };
        run_live_fetch(mock.clone(), plan, tx).await;
        let mut saw_spectator = false;
        let mut saw_finished = false;
        while let Ok(update) = rx.try_recv() {
            match update {
                LiveFetchUpdate::Spectator(_) => saw_spectator = true,
                LiveFetchUpdate::Finished => saw_finished = true,
                _ => {}
            }
        }
        assert!(saw_spectator);
        assert!(saw_finished);
        let log = mock.log.lock().unwrap().clone();
        let league_at = log
            .iter()
            .position(|line| line.starts_with("league:"))
            .unwrap();
        let ids_at = log
            .iter()
            .position(|line| line.starts_with("ids:"))
            .unwrap();
        assert!(league_at < ids_at);
        assert_eq!(
            log.iter()
                .find(|line| line.starts_with("ids:"))
                .map(String::as_str),
            Some("ids:opp")
        );
        assert!(!log.iter().any(|line| line.contains("ghost")));
        let match_calls = log.iter().filter(|line| line.starts_with("match:")).count();
        assert_eq!(match_calls, 1, "shared match id is fetched once: {log:?}");
        assert!(mock.max_inflight.load(Ordering::SeqCst) <= LIVE_CONCURRENCY);
        assert!(mock.max_inflight.load(Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn rate_limit_stops_before_match_history() {
        let mock = Mock::fresh(true);
        let (tx, mut rx) = mpsc::channel(64);
        let plan = LiveFetchPlan {
            region: Region::Euw1,
            puuid: "local".into(),
            catalog: Arc::new(std::sync::RwLock::new(ChampionCatalog::default())),
            storage: None,
            meta: None,
            hints: Vec::new(),
        };
        run_live_fetch(mock.clone(), plan, tx).await;
        let mut limited = false;
        while let Ok(update) = rx.try_recv() {
            if matches!(
                update,
                LiveFetchUpdate::RateLimited {
                    retry_after_secs: 40,
                    ..
                }
            ) {
                limited = true;
            }
        }
        assert!(limited);
        let log = mock.log.lock().unwrap();
        assert!(!log.iter().any(|line| line.starts_with("ids:")));
    }

    #[test]
    fn mastery_json_reads_level_and_points() {
        let parsed = mastery_from_json(&serde_json::json!({
            "championId": 134,
            "championLevel": 7,
            "championPoints": 188234
        }));
        assert_eq!(parsed, Some((7, 188234)));
        assert_eq!(mastery_from_json(&serde_json::json!({})), None);
    }

    fn plan() -> LiveFetchPlan {
        LiveFetchPlan {
            region: Region::Euw1,
            puuid: "local".into(),
            catalog: Arc::new(std::sync::RwLock::new(ChampionCatalog::default())),
            storage: None,
            meta: None,
            hints: Vec::new(),
        }
    }

    #[tokio::test]
    async fn match_detail_rate_limit_does_not_mark_history_ready() {
        let mut mock = Mock::fresh(false);
        mock.limit_matches = true;
        let (tx, mut rx) = mpsc::channel(64);
        run_live_fetch(mock, plan(), tx).await;
        let mut limited = false;
        let mut history_unavailable = false;
        let mut history_ready = false;
        while let Ok(update) = rx.try_recv() {
            match update {
                LiveFetchUpdate::RateLimited {
                    retry_after_secs: 40,
                    ..
                } => limited = true,
                LiveFetchUpdate::History {
                    status: FetchCellStatus::Unavailable,
                    ..
                } => history_unavailable = true,
                LiveFetchUpdate::History {
                    status: FetchCellStatus::Ready,
                    ..
                } => history_ready = true,
                _ => {}
            }
        }
        assert!(limited);
        assert!(history_unavailable);
        assert!(!history_ready);
    }

    #[tokio::test]
    async fn match_id_failure_still_fetches_mastery() {
        let mut mock = Mock::fresh(false);
        mock.fail_ids = true;
        let (tx, mut rx) = mpsc::channel(32);
        let logged = mock.clone();
        run_live_fetch(mock, plan(), tx).await;
        let mut mastery = false;
        let mut history_unavailable = false;
        while let Ok(update) = rx.try_recv() {
            match update {
                LiveFetchUpdate::Mastery {
                    status: FetchCellStatus::Ready,
                    ..
                } => mastery = true,
                LiveFetchUpdate::History {
                    status: FetchCellStatus::Unavailable,
                    ..
                } => history_unavailable = true,
                _ => {}
            }
        }
        assert!(history_unavailable);
        assert!(mastery);
        assert!(
            logged
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.starts_with("mastery:"))
        );
    }
}
