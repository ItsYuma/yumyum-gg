use crate::{
    ChampionBuild, GameId, GameflowPhase, GoldDiffSnapshot, LiveGameScouting, LiveGameState,
    PlayerProfile, QueueType, Region, RiotId, Role, TftComp,
};
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Champ-select summary emitted from LCU WebSocket events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChampSelectState {
    pub queue: QueueType,
    pub local_champion_id: Option<u32>,
    pub local_role: Role,
    pub opponent_champion_id: Option<u32>,
    pub ally_champions: Vec<u32>,
    pub enemy_champions: Vec<u32>,
    pub ally_names: Vec<String>,
}

/// Detected local Riot summoner from LCU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSummoner {
    pub account_id: u64,
    pub summoner_id: u64,
    pub summoner_level: u32,
    pub riot_id: RiotId,
}

/// Unified event stream pushed from background Riot/Win32 tasks to the GPUI app.
#[derive(Debug, Clone)]
pub enum AppRuntimeEvent {
    LcuConnected(LocalSummoner),
    LcuDisconnected,
    GameflowChanged {
        phase: GameflowPhase,
        queue: QueueType,
        game_id: GameId,
    },
    ChampSelectUpdated(ChampSelectState),
    LiveGameUpdated {
        state: LiveGameState,
        gold_diff: Option<GoldDiffSnapshot>,
    },
    LiveGameEnded,
    RankedLpNotification {
        delta: i32,
    },
    HotkeyTriggered(AppHotkey),
    LeagueWindowChanged(Option<LeagueWindowRect>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppHotkey {
    ToggleGoldDiff,
    ToggleBuildOverlay,
    ToggleMainWindow,
    HoldTabDown,
    HoldTabUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeagueWindowRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub is_foreground: bool,
}

/// Pluggable player profile & live scouting data provider.
#[async_trait]
pub trait ProfileProvider: Send + Sync {
    fn name(&self) -> &'static str;

    async fn fetch_profile(&self, riot_id: &RiotId, game: GameId) -> Result<PlayerProfile>;

    async fn fetch_live_scouting(&self, riot_id: &RiotId) -> Result<Option<LiveGameScouting>>;

    async fn search_suggestions(&self, query: &str, region: Region) -> Result<Vec<RiotId>>;
}

/// Pluggable LoL champion build recommendation provider.
#[async_trait]
pub trait BuildProvider: Send + Sync {
    fn name(&self) -> &'static str;

    async fn fetch_builds(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>>;
}

/// Extension point for future TFT comp & meta providers.
#[async_trait]
pub trait TftDataProvider: Send + Sync {
    fn name(&self) -> &'static str;

    async fn fetch_meta_comps(&self) -> Result<Vec<TftComp>>;
}
