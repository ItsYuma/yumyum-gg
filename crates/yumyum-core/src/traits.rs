use crate::{
    ChampionBuild, GameId, GameflowPhase, GoldDiffSnapshot, LiveGameScouting, LiveGameState,
    PlayerProfile, PostGameSummary, QueueType, Region, RiotId, Role, TftComp,
};
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// One champ-select seat. `champion_id` is a lock; `pick_intent` is a hover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChampSelectSeat {
    pub cell_id: i64,
    pub champion_id: u32,
    pub pick_intent: u32,
    pub locked: bool,
    pub is_local: bool,
    pub role: Role,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChampSelectActionKind {
    Pick,
    Ban,
}

/// Where a champ-select action sits in the client's turn order.
///
/// `completed` from the LCU wins over `isInProgress` when both flags are set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChampSelectActionPhase {
    Upcoming,
    InProgress,
    Completed,
}

impl ChampSelectActionPhase {
    pub fn from_lcu_flags(in_progress: bool, completed: bool) -> Self {
        if completed {
            Self::Completed
        } else if in_progress {
            Self::InProgress
        } else {
            Self::Upcoming
        }
    }

    pub const fn is_in_progress(self) -> bool {
        matches!(self, Self::InProgress)
    }

    pub const fn is_completed(self) -> bool {
        matches!(self, Self::Completed)
    }
}

/// The local player's current champ-select action, when one is in progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChampSelectAction {
    pub id: i64,
    pub kind: ChampSelectActionKind,
    pub champion_id: u32,
    pub phase: ChampSelectActionPhase,
}

impl ChampSelectAction {
    pub const fn is_in_progress(&self) -> bool {
        self.phase.is_in_progress()
    }

    pub const fn is_completed(&self) -> bool {
        self.phase.is_completed()
    }
}

/// LCU `timer` snapshot. `epoch_ms` is `internalNowInEpochMs` from that payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChampSelectTimer {
    pub phase: String,
    pub adjusted_time_left_ms: u64,
    pub total_time_ms: u64,
    pub epoch_ms: u64,
}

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
    #[serde(default)]
    pub local_cell: Option<i64>,
    #[serde(default)]
    pub local_action: Option<ChampSelectAction>,
    #[serde(default)]
    pub allies: Vec<ChampSelectSeat>,
    #[serde(default)]
    pub enemies: Vec<ChampSelectSeat>,
    #[serde(default)]
    pub ally_bans: Vec<u32>,
    #[serde(default)]
    pub enemy_bans: Vec<u32>,
    #[serde(default)]
    pub bench: Vec<u32>,
    #[serde(default)]
    pub timer: Option<ChampSelectTimer>,
}

impl Default for ChampSelectState {
    fn default() -> Self {
        Self {
            queue: QueueType::RankedSolo,
            local_champion_id: None,
            local_role: Role::Mid,
            opponent_champion_id: None,
            ally_champions: Vec::new(),
            enemy_champions: Vec::new(),
            ally_names: Vec::new(),
            local_cell: None,
            local_action: None,
            allies: Vec::new(),
            enemies: Vec::new(),
            ally_bans: Vec::new(),
            enemy_bans: Vec::new(),
            bench: Vec::new(),
            timer: None,
        }
    }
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
    PostGameReady(PostGameSummary),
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
    /// Live roster overlay key went down. Hold mode shows the overlay until up.
    LiveOverlayDown,
    /// Live roster overlay chord was released.
    LiveOverlayUp,
    /// Toggle-mode press. The app flips visibility and ignores the matching up event.
    ToggleLiveOverlay,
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

#[cfg(test)]
mod tests {
    use super::ChampSelectActionPhase;

    #[test]
    fn completed_lcu_flag_wins_over_in_progress() {
        assert_eq!(
            ChampSelectActionPhase::from_lcu_flags(false, false),
            ChampSelectActionPhase::Upcoming
        );
        assert_eq!(
            ChampSelectActionPhase::from_lcu_flags(true, false),
            ChampSelectActionPhase::InProgress
        );
        assert_eq!(
            ChampSelectActionPhase::from_lcu_flags(false, true),
            ChampSelectActionPhase::Completed
        );
        assert_eq!(
            ChampSelectActionPhase::from_lcu_flags(true, true),
            ChampSelectActionPhase::Completed
        );
        assert!(ChampSelectActionPhase::InProgress.is_in_progress());
        assert!(!ChampSelectActionPhase::Completed.is_in_progress());
        assert!(ChampSelectActionPhase::Completed.is_completed());
        assert!(!ChampSelectActionPhase::Upcoming.is_completed());
    }
}
