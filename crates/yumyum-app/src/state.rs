//! Reactive desktop state. Background tasks only enqueue [`AppEvent`]s.
//! The GPUI task applies an event and calls `cx.notify` when something visible changed.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock as StdRwLock};

use crate::matrix_io::{self, MatrixFetchFailure};
use gpui::Context;
use rustc_hash::{FxHashMap, FxHashSet};
use tokio::runtime::Handle;
use tokio::sync::{RwLock, mpsc, watch};
use yumyum_core::{
    AppConfig, AppHotkey, AppRuntimeEvent, BuildProgress, BuildProvider, ChampSelectSeat,
    ChampSelectState, ChampionBuild, ChampionCatalog, ChampionMatchupIntel, ChampionPoolEntry,
    DataSourceMode, DraftMatrixIndex, DraftMetaTable, DraftQuestion, EditableRunePage, GameId,
    GameflowPhase, GoldDiffPoint, GoldDiffSnapshot, ItemCatalog, ItemEntry, ItemOption,
    LaneGoldDiff, LeagueWindowMode, LeagueWindowRect, LiveAbilityLevels, LiveBenchmark,
    LiveGameScouting, LiveGameState, LiveItem, LiveObjectiveSummary, LivePlayer, LiveWinInput,
    LiveWinProbability, LocalMasteryEntry, LpSnapshot, MatchDetail, MatchParticipant,
    MatchPlayerDetail, MatchSummary, OverlayDisplayMode, PlayerProfile, PlayerTag, PostGameLpState,
    PostGameSummary, ProfileLossColor, ProfileProvider, ProfileWinColor, QueueType, RankBucket,
    RankedEntry, Region, RiotId, Role, RuneTreeCatalog, TagSentiment, TeamObjectives, TeamSide,
    ThemeId, TierGrade, TierListFilter, TierListRegion, TierListSort, apply_sandbox_bench_swap,
    apply_sandbox_champion, build_tier_list, compute_build_progress, compute_cs_per_min,
    compute_gold_diff, compute_player_inventory_gold, default_draft_matrix_url, draft_stage,
    find_local_player, fullscreen_hint, live_benchmark, live_win_input, live_win_probability,
    next_lane, sample_draft_state, sample_post_game_summary, skill_and_trinket_advice,
    strip_riot_tag,
};
use yumyum_providers::{HybridProvider, LiveFetchPlan, LiveFetchUpdate};
use yumyum_riot::LcuClient;
use yumyum_storage::Storage;

use crate::icons::{IconKey, IconStore, resolve_champion_key};
use crate::state_machines::{
    AsyncSlot, AttemptedAsyncSlot, AutoTabState, BuildLoadState, DraftBoardState,
    DraftMatchupCache, DraftMatrixState, DraftRosterState, GameflowTabs, LcuConnectionState,
    LiveEnd, LiveSessionState, MatchDetailLoadState, PostGameBoard, PreviewToggle, SandboxToggle,
    matrix_status_text,
};
use crate::update::{self, DownloadOutcome, UpdateOffer, UpdateState};

#[allow(dead_code)]
const POPULAR_CHAMPIONS: &[&str] = &[
    "Ahri", "Jinx", "Yasuo", "Lee Sin", "Thresh", "Kai'Sa", "Ezreal", "Jhin", "Lux", "Zed",
    "Darius", "Vayne", "Caitlyn", "Syndra", "Vi",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppTab {
    Profile,
    Draft,
    LiveGame,
    PostGame,
    Builds,
    Settings,
}

/// Live scoreboard slice for the profile currently open as a dashboard.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProfileLiveScore {
    pub level: u32,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub creep_score: u32,
    pub cs_per_min: f32,
    pub is_dead: bool,
    pub current_gold: Option<u32>,
    pub gold_per_min: Option<f32>,
    pub kill_participation: Option<f32>,
    pub vision_per_min: Option<f32>,
    pub items: Vec<String>,
}

/// In-progress match context shown on a profile dashboard.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProfileLiveSeat {
    pub champion: String,
    pub role: String,
    pub team: &'static str,
    pub queue: String,
    pub clock: String,
    pub is_local: bool,
    pub score: Option<ProfileLiveScore>,
    pub rank: Option<String>,
    pub champion_record: Option<String>,
    pub on_role: Option<bool>,
    pub tags: Vec<String>,
}

/// Live seat dashboard for one Riot ID.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProfileDashboard {
    pub preview: bool,
    pub seat: Option<ProfileLiveSeat>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ExpandedMatchTab {
    #[default]
    PostGame,
    Build,
    Graphs,
}

impl ExpandedMatchTab {
    pub const ALL: &'static [Self] = &[Self::PostGame, Self::Build, Self::Graphs];

    pub const fn label(self) -> &'static str {
        match self {
            Self::PostGame => "Post-Game",
            Self::Build => "Build & Runes",
            Self::Graphs => "Gold & Stats",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ProfileQueueFilter {
    #[default]
    All,
    RankedSolo,
    RankedFlex,
    Aram,
}

impl ProfileQueueFilter {
    pub const ALL: &'static [Self] = &[Self::All, Self::RankedSolo, Self::RankedFlex, Self::Aram];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::RankedSolo => "Ranked Solo",
            Self::RankedFlex => "Flex",
            Self::Aram => "ARAM",
        }
    }

    pub fn matches(self, queue: QueueType) -> bool {
        match self {
            Self::All => true,
            Self::RankedSolo => queue == QueueType::RankedSolo,
            Self::RankedFlex => queue == QueueType::RankedFlex,
            Self::Aram => queue == QueueType::Aram,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum BuildsDetailTab {
    #[default]
    Overview,
    Matchups,
    Stats,
}

impl BuildsDetailTab {
    pub const ALL: &'static [Self] = &[Self::Overview, Self::Matchups, Self::Stats];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => "Build",
            Self::Matchups => "Matchups",
            Self::Stats => "Stats & Trends",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum BuildsMatchupFilter {
    #[default]
    All,
    HardCounters,
    EasyMatchups,
    Synergies,
}

impl BuildsMatchupFilter {
    pub const ALL: &'static [Self] = &[
        Self::All,
        Self::HardCounters,
        Self::EasyMatchups,
        Self::Synergies,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::HardCounters => "Hard Counters",
            Self::EasyMatchups => "Easy Matchups",
            Self::Synergies => "Duo Synergies",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum BuildsMatchupSort {
    #[default]
    WinRate,
    Games,
}

impl BuildsMatchupSort {
    pub const ALL: &'static [Self] = &[Self::WinRate, Self::Games];

    pub const fn label(self) -> &'static str {
        match self {
            Self::WinRate => "Win rate",
            Self::Games => "Games",
        }
    }
}

/// Which compact builds filter tray is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuildsFilterMenu {
    Scope,
    Overflow,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ImportRequest {
    pub runes: bool,
    pub items: bool,
    pub spells: bool,
    pub automatic: bool,
}

impl ImportRequest {
    pub fn runes() -> Self {
        Self {
            runes: true,
            items: false,
            spells: false,
            automatic: false,
        }
    }

    pub fn items() -> Self {
        Self {
            runes: false,
            items: true,
            spells: false,
            automatic: false,
        }
    }

    pub fn spells() -> Self {
        Self {
            runes: false,
            items: false,
            spells: true,
            automatic: false,
        }
    }

    pub fn all() -> Self {
        Self {
            runes: true,
            items: true,
            spells: true,
            automatic: false,
        }
    }
}

pub(crate) struct ImportOutcome {
    pub automatic: bool,
    pub ok: bool,
    pub message: String,
}

pub(crate) struct ProfileBundle {
    pub profile: PlayerProfile,
    pub lp_history: Vec<LpSnapshot>,
    pub recent: Vec<RiotId>,
}

pub(crate) enum AppEvent {
    Runtime(AppRuntimeEvent),
    ProfileReady {
        request: u64,
        result: std::result::Result<ProfileBundle, String>,
    },
    MatchDetailReady {
        match_id: String,
        result: std::result::Result<MatchDetail, String>,
    },
    ScoutingReady {
        request: u64,
        result: std::result::Result<Option<LiveGameScouting>, String>,
    },
    LiveFetch {
        request: u64,
        local_puuid: String,
        update: LiveFetchUpdate,
    },
    BuildsReady {
        request: u64,
        result: std::result::Result<Vec<ChampionBuild>, String>,
    },
    TierListMetaReady {
        request: u64,
        queue: QueueType,
        rank: RankBucket,
        result: std::result::Result<DraftMetaTable, String>,
    },
    DraftMetaReady {
        request: u64,
        result: std::result::Result<DraftMetaTable, String>,
    },
    DraftMatrixReady {
        request: u64,
        quiet: bool,
        result: std::result::Result<FetchedDraftMatrix, MatrixFetchFailure>,
    },
    DraftMatchupReady {
        champion_id: u32,
        role: Role,
        result: std::result::Result<ChampionMatchupIntel, String>,
    },
    BuildsMatchupReady {
        request: u64,
        champion_id: u32,
        role: Role,
        result: std::result::Result<ChampionMatchupIntel, String>,
    },
    DraftRosterReady {
        request: u64,
        owned: std::result::Result<Vec<u32>, String>,
        mastery: std::result::Result<Vec<LocalMasteryEntry>, String>,
    },
    DraftActionReady(String),
    ImportReady(ImportOutcome),
    CatalogReady {
        patch: String,
        runes: RuneTreeCatalog,
    },
    IconsReady,
    UpdateChecked {
        request: u64,
        result: std::result::Result<UpdateOffer, String>,
    },
    UpdateDownloaded {
        request: u64,
        result: std::result::Result<PathBuf, String>,
    },
    /// `Config/game.cfg` `WindowMode` read for the current game start.
    LeagueWindowModeRead(Option<LeagueWindowMode>),
}

pub(crate) struct FetchedDraftMatrix {
    pub index: Arc<DraftMatrixIndex>,
    pub patch: String,
    pub source: String,
    pub payload: Vec<u8>,
}

enum MatrixJob {
    Url(String),
    File(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverlayPlan {
    pub anchor: Option<LeagueWindowRect>,
    pub gold_show: bool,
    pub build_show: bool,
    pub live_show: bool,
    pub skill_show: bool,
    pub trinket_show: bool,
    pub benchmark_show: bool,
}

enum Change {
    Silent,
    Desktop,
    Overlay,
}

pub(crate) struct AppDeps {
    pub rt: Handle,
    pub storage: Storage,
    pub provider: Arc<HybridProvider>,
    pub lcu_slot: Arc<RwLock<Option<LcuClient>>>,
    pub item_catalog: Arc<RwLock<ItemCatalog>>,
    pub champ_catalog: Arc<StdRwLock<ChampionCatalog>>,
    pub rune_catalog: RuneTreeCatalog,
    pub lane_swaps: Arc<RwLock<Vec<(usize, usize)>>>,
    pub config_tx: watch::Sender<AppConfig>,
    pub ui_tx: mpsc::Sender<AppEvent>,
    pub icons: IconStore,
    pub config: AppConfig,
    pub patch: String,
    pub live_hotkey: Arc<Mutex<yumyum_core::HotkeyChord>>,
    pub hotkey_wake: yumyum_win32::HotkeyWake,
}

pub(crate) struct AppState {
    pub config: AppConfig,
    pub storage: Storage,
    pub provider: Arc<HybridProvider>,
    pub icons: IconStore,
    pub lcu_slot: Arc<RwLock<Option<LcuClient>>>,
    pub item_catalog: Arc<RwLock<ItemCatalog>>,
    pub champ_catalog: Arc<StdRwLock<ChampionCatalog>>,
    pub rune_catalog: Arc<RuneTreeCatalog>,
    pub lane_swaps: Arc<RwLock<Vec<(usize, usize)>>>,
    pub config_tx: watch::Sender<AppConfig>,
    rt: Handle,
    ui_tx: mpsc::Sender<AppEvent>,
    live_hotkey: Arc<Mutex<yumyum_core::HotkeyChord>>,
    hotkey_wake: yumyum_win32::HotkeyWake,

    pub active_tab: AppTab,
    pub active_game: GameId,
    pub client_game: GameId,

    pub lcu: LcuConnectionState,
    pub gameflow_phase: GameflowPhase,
    pub current_queue: QueueType,
    pub draft: DraftBoardState,
    pub ddragon_patch: String,
    pub draft_meta: AttemptedAsyncSlot<DraftMetaTable>,
    pub draft_matchups: DraftMatchupCache,
    roster: DraftRosterState,
    auto_tab: AutoTabState,
    pub draft_question: Option<DraftQuestion>,
    pub draft_off_meta: bool,
    pub draft_pool_only: bool,
    pub draft_search: String,
    pub draft_role_override: Option<Role>,
    pub enemy_lane_overrides: FxHashMap<u32, Role>,
    pub ally_lane_overrides: FxHashMap<u32, Role>,
    pub draft_status: Option<String>,
    pub matrix: DraftMatrixState,

    pub profile: AsyncSlot<PlayerProfile>,
    pub recent_searches: Vec<RiotId>,
    pub lp_history: Vec<LpSnapshot>,
    pub search_text: String,
    pub search_region: Region,
    pub profile_queue_filter: ProfileQueueFilter,
    pub profile_champion_filter: Option<u32>,
    pub expanded_match_id: Option<String>,
    pub expanded_match_tab: ExpandedMatchTab,
    pub match_details: FxHashMap<String, MatchDetail>,
    pub match_detail: MatchDetailLoadState,
    pub last_lp_delta: Option<i32>,
    pub post_game: PostGameBoard,

    pub live: LiveSessionState,
    /// Draft win share captured when champ select becomes a live game.
    pub draft_win_prob_for_match: Option<f32>,
    /// Live tab roster, drawers, and the Ctrl+Shift+L overlay hold.
    pub live_board: crate::live_demo::LiveSession,
    pub scouting: AsyncSlot<LiveGameScouting>,

    pub builds: BuildLoadState,
    /// Edited page keyed by the base build's `import_key`. A mismatch means the edit is stale.
    pub edited_runes: Option<(String, EditableRunePage)>,
    pub build_progress: Option<BuildProgress>,
    pub import_status: Option<String>,
    pub manual_champion_query: String,
    pub manual_opponent_query: String,
    pub manual_role: Role,
    pub manual_champion_id: Option<u32>,
    pub manual_opponent_id: Option<u32>,
    pub tier_list_filter: TierListFilter,
    pub tier_list: AsyncSlot<DraftMetaTable>,
    pub tier_list_history: Vec<DraftMetaTable>,
    pub builds_selected_champion: Option<(u32, Role)>,
    pub builds_open_menu: Option<BuildsFilterMenu>,
    pub builds_rune_edit_open: bool,
    pub builds_detail_tab: BuildsDetailTab,
    pub builds_matchup_filter: BuildsMatchupFilter,
    pub builds_matchup_sort: BuildsMatchupSort,
    pub builds_matchup: AsyncSlot<ChampionMatchupIntel>,

    pub gold_overlay_visible: bool,
    pub build_overlay_visible: bool,
    pub benchmark_overlay_visible: bool,
    pub skill_overlay_visible: bool,
    pub trinket_overlay_visible: bool,
    pub tab_held: bool,
    pub league_window_rect: Option<LeagueWindowRect>,
    /// Latest `Config/game.cfg` `WindowMode`. `None` until a game-start read, or when that read finds nothing usable.
    pub league_window_mode: Option<LeagueWindowMode>,
    /// Set once a read has been queued for the current live game.
    league_window_mode_read: bool,
    pub overlay_repaint_count: u64,

    pub api_key_draft: String,
    pub yumyum_api_url_draft: String,
    pub analytics_base_url_draft: String,
    pub settings_status: Option<String>,
    pub update: UpdateState,

    gold_hotkey_on: bool,
    build_hotkey_on: bool,
    main_toggle_generation: u64,
    hibernate_request: u64,
    last_auto_import_key: Option<String>,
}

/// Offline stand-in for the Live read block. The clock matches the loaded demo roster.
fn demo_live_win_probability() -> LiveWinProbability {
    live_win_probability(LiveWinInput {
        ally_gold_diff: 1_280,
        ally_kill_diff: 4,
        ally_turret_diff: 1,
        ally_dragon_diff: 2,
        ally_baron_diff: 0,
        ally_grub_diff: 1,
        game_time_secs: (12 * 60 + 34) as f64,
        draft_win_prob: Some(0.56),
    })
}

/// Shen top at 12:34, ahead of Iron Brush's Malphite. Role baselines are top lane.
fn demo_live_benchmark() -> LiveBenchmark {
    LiveBenchmark {
        cs_per_min: 7.8,
        gold_per_min: 412.0,
        kill_participation: 62.0,
        vision_per_min: 0.70,
        opponent_cs_per_min: Some(6.8),
        cs_per_min_delta: 1.0,
        opponent_champion: Some("Malphite".into()),
        comparing_opponent: true,
        gpm_delta: 42.0,
        vision_delta: 0.15,
        pace_label: "Ahead".into(),
    }
}

/// Blue +1,280 at 12:34 across the five demo lanes. Local player is Night Courier (Shen, top).
fn demo_gold_diff() -> GoldDiffSnapshot {
    let specs = [
        (
            Role::Top,
            "Night Courier",
            "Shen",
            9_200u32,
            "Iron Brush",
            "Malphite",
            8_100u32,
            true,
        ),
        (
            Role::Jungle,
            "Moss Lantern",
            "Kindred",
            8_600,
            "Hidden",
            "Viego",
            8_400,
            false,
        ),
        (
            Role::Mid,
            "Paper Kite",
            "Syndra",
            8_900,
            "Silk Comet",
            "Ahri",
            9_100,
            false,
        ),
        (
            Role::Adc,
            "Static Bloom",
            "Jinx",
            9_400,
            "Low Tide",
            "Caitlyn",
            8_800,
            false,
        ),
        (
            Role::Support,
            "Quiet Ferry",
            "Nami",
            6_700,
            "Honey Ink",
            "Soraka",
            7_120,
            false,
        ),
    ];
    let lanes: Vec<LaneGoldDiff> = specs
        .into_iter()
        .map(
            |(
                role,
                order_player,
                order_champion,
                order_gold,
                chaos_player,
                chaos_champion,
                chaos_gold,
                local,
            )| {
                let order_diff = order_gold as i32 - chaos_gold as i32;
                LaneGoldDiff {
                    role,
                    order_player: order_player.into(),
                    order_champion: order_champion.into(),
                    order_gold,
                    chaos_player: chaos_player.into(),
                    chaos_champion: chaos_champion.into(),
                    chaos_gold,
                    ally_diff: order_diff,
                    order_diff,
                    is_local_lane: local,
                }
            },
        )
        .collect();
    let order_total_gold = lanes.iter().map(|lane| lane.order_gold).sum();
    let chaos_total_gold = lanes.iter().map(|lane| lane.chaos_gold).sum();
    GoldDiffSnapshot {
        game_time_secs: (12 * 60 + 34) as f64,
        local_team: TeamSide::Order,
        order_total_gold,
        chaos_total_gold,
        ally_total_gold: order_total_gold,
        enemy_total_gold: chaos_total_gold,
        team_gold_diff: order_total_gold as i32 - chaos_total_gold as i32,
        lanes,
        local_gold_per_min: 412.0,
        local_cs_per_min: 7.8,
        local_kill_participation: 62.0,
        local_vision_per_min: 0.70,
        local_level: 11,
    }
}

impl AppState {
    pub fn new(deps: AppDeps) -> Self {
        let AppDeps {
            rt,
            storage,
            provider,
            lcu_slot,
            item_catalog,
            champ_catalog,
            rune_catalog,
            lane_swaps,
            config_tx,
            ui_tx,
            icons,
            config,
            patch,
            live_hotkey,
            hotkey_wake,
        } = deps;
        let recent_searches = storage
            .get_recent_searches(config.active_game, 8)
            .unwrap_or_default();
        let tier_list_history = storage.list_recent_draft_meta(3).unwrap_or_default();
        let search_text = match (&config.last_riot_name, &config.last_riot_tag) {
            (Some(name), Some(tag)) if !name.is_empty() && !tag.is_empty() => {
                format!("{name}#{tag}")
            }
            _ => String::new(),
        };
        let api_key_draft = config.riot_api_key.clone().unwrap_or_default();
        let yumyum_api_url_draft = config.yumyum_api_url.clone();
        let analytics_base_url_draft = config.analytics_base_url.clone();
        let search_region = config.default_region;
        let active_game = config.active_game;
        let mut state = Self {
            config,
            storage,
            provider,
            icons,
            lcu_slot,
            item_catalog,
            champ_catalog,
            rune_catalog: Arc::new(rune_catalog),
            lane_swaps,
            config_tx,
            rt,
            ui_tx,
            live_hotkey,
            hotkey_wake,
            active_tab: AppTab::Profile,
            active_game,
            client_game: active_game,
            lcu: LcuConnectionState::default(),
            gameflow_phase: GameflowPhase::None,
            current_queue: QueueType::RankedSolo,
            draft: DraftBoardState::default(),
            ddragon_patch: patch,
            draft_meta: AttemptedAsyncSlot::default(),
            draft_matchups: DraftMatchupCache::default(),
            roster: DraftRosterState::default(),
            auto_tab: AutoTabState::default(),
            draft_question: None,
            draft_off_meta: false,
            draft_pool_only: false,
            draft_search: String::new(),
            draft_role_override: None,
            enemy_lane_overrides: FxHashMap::default(),
            ally_lane_overrides: FxHashMap::default(),
            draft_status: None,
            matrix: DraftMatrixState::default(),
            profile: AsyncSlot::default(),
            recent_searches,
            lp_history: Vec::new(),
            search_text,
            search_region,
            profile_queue_filter: ProfileQueueFilter::All,
            profile_champion_filter: None,
            expanded_match_id: None,
            expanded_match_tab: ExpandedMatchTab::PostGame,
            match_details: FxHashMap::default(),
            match_detail: MatchDetailLoadState::default(),
            last_lp_delta: None,
            post_game: PostGameBoard::default(),
            live: LiveSessionState::default(),
            draft_win_prob_for_match: None,
            live_board: crate::live_demo::LiveSession::idle(),
            scouting: AsyncSlot::default(),
            builds: BuildLoadState::default(),
            edited_runes: None,
            build_progress: None,
            import_status: None,
            manual_champion_query: String::new(),
            manual_opponent_query: String::new(),
            manual_role: Role::Mid,
            manual_champion_id: None,
            manual_opponent_id: None,
            tier_list_filter: TierListFilter::default(),
            tier_list: AsyncSlot::default(),
            tier_list_history,
            builds_selected_champion: None,
            builds_open_menu: None,
            builds_rune_edit_open: false,
            builds_detail_tab: BuildsDetailTab::Overview,
            builds_matchup_filter: BuildsMatchupFilter::All,
            builds_matchup_sort: BuildsMatchupSort::WinRate,
            builds_matchup: AsyncSlot::default(),
            gold_overlay_visible: false,
            build_overlay_visible: false,
            benchmark_overlay_visible: false,
            skill_overlay_visible: false,
            trinket_overlay_visible: false,
            tab_held: false,
            league_window_rect: None,
            league_window_mode: None,
            league_window_mode_read: false,
            overlay_repaint_count: 0,
            api_key_draft,
            yumyum_api_url_draft,
            analytics_base_url_draft,
            settings_status: None,
            update: UpdateState::default(),
            gold_hotkey_on: true,
            build_hotkey_on: true,
            main_toggle_generation: 0,
            hibernate_request: 0,
            last_auto_import_key: None,
        };
        state.load_cached_draft_matrix();
        state.refresh_overlay_flags();
        if let Some(launch) = crate::live_demo::live_demo() {
            state.live_board = crate::live_demo::LiveSession::from_demo(launch);
            state.live_board.read_expanded = launch.expand_live_read;
            if state.live_board.roster.is_some() {
                state.live.install_detached_readout(
                    demo_gold_diff(),
                    demo_live_benchmark(),
                    demo_live_win_probability(),
                );
            }
            state.active_tab = AppTab::LiveGame;
            if launch.kind == crate::live_demo::LiveDemoKind::Overlay {
                state.live_board.overlay_held = true;
            }
        }
        state
    }

    pub fn apply(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        let mut quit = false;
        let change = match event {
            AppEvent::Runtime(event) => self.apply_runtime(event),
            AppEvent::ProfileReady { request, result } => self.apply_profile(request, result),
            AppEvent::MatchDetailReady { match_id, result } => {
                self.apply_match_detail(match_id, result)
            }
            AppEvent::ScoutingReady { request, result } => self.apply_scouting(request, result),
            AppEvent::LiveFetch {
                request,
                local_puuid,
                update,
            } => self.apply_live_fetch(request, local_puuid, update),
            AppEvent::BuildsReady { request, result } => self.apply_builds(request, result),
            AppEvent::TierListMetaReady {
                request,
                queue,
                rank,
                result,
            } => self.apply_tier_list_meta(request, queue, rank, result),
            AppEvent::DraftMetaReady { request, result } => self.apply_draft_meta(request, result),
            AppEvent::DraftMatrixReady {
                request,
                quiet,
                result,
            } => self.apply_draft_matrix(request, quiet, result),
            AppEvent::DraftMatchupReady {
                champion_id,
                role,
                result,
            } => self.apply_draft_matchup(champion_id, role, result),
            AppEvent::BuildsMatchupReady {
                request,
                champion_id,
                role,
                result,
            } => self.apply_builds_matchup(request, champion_id, role, result),
            AppEvent::DraftRosterReady {
                request,
                owned,
                mastery,
            } => self.apply_draft_roster(request, owned, mastery),
            AppEvent::DraftActionReady(message) => {
                self.draft_status = Some(message);
                Change::Desktop
            }
            AppEvent::ImportReady(outcome) => self.apply_import(outcome),
            AppEvent::CatalogReady { patch, runes } => self.apply_catalog(patch, runes),
            AppEvent::IconsReady => Change::Desktop,
            AppEvent::UpdateChecked { request, result } => {
                self.apply_update_checked(request, result)
            }
            AppEvent::UpdateDownloaded { request, result } => {
                let (change, should_quit) = self.apply_update_downloaded(request, result);
                quit = should_quit;
                change
            }
            AppEvent::LeagueWindowModeRead(mode) => self.apply_league_window_mode_read(mode),
        };
        self.finish(change, cx);
        if quit {
            cx.quit();
        }
    }

    pub fn main_toggle_generation(&self) -> u64 {
        self.main_toggle_generation
    }

    pub fn hibernate_request(&self) -> u64 {
        self.hibernate_request
    }

    pub fn league_is_foreground(&self) -> bool {
        self.league_window_rect
            .is_some_and(|rect| rect.is_foreground)
    }

    pub fn hold_tab_sampling(&self) -> bool {
        hold_tab_wanted(&self.config)
    }

    pub fn overlay_plan(&self) -> OverlayPlan {
        let anchor = self.overlay_anchor();
        let placed = anchor.is_some();
        OverlayPlan {
            gold_show: self.gold_overlay_visible && placed,
            build_show: self.build_overlay_visible && placed,
            live_show: self.live_overlay_should_show() && placed,
            skill_show: self.skill_overlay_visible && placed,
            trinket_show: self.trinket_overlay_visible && placed,
            benchmark_show: self.benchmark_overlay_visible && placed,
            anchor,
        }
    }

    pub fn set_tab(&mut self, tab: AppTab, cx: &mut Context<Self>) {
        let changed = self.active_tab != tab;
        self.active_tab = tab;
        if tab == AppTab::Draft {
            self.queue_draft_meta(false);
            self.queue_relevant_matchups();
            self.prefetch_draft_icons();
            self.finish(Change::Desktop, cx);
            return;
        }
        if tab == AppTab::Builds {
            self.ensure_tier_list_meta(false);
            self.prefetch_builds_icons();
            self.finish(Change::Desktop, cx);
            return;
        }
        if tab == AppTab::PostGame {
            self.post_game.mark_seen();
            self.prefetch_post_game_icons();
        }
        if changed || tab == AppTab::PostGame {
            self.finish(Change::Desktop, cx);
        }
    }

    pub fn set_profile_queue_filter(&mut self, filter: ProfileQueueFilter, cx: &mut Context<Self>) {
        if self.profile_queue_filter == filter {
            return;
        }
        self.profile_queue_filter = filter;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_theme(&mut self, theme: ThemeId, cx: &mut Context<Self>) {
        if self.config.theme == theme {
            return;
        }
        self.config.theme = theme;
        crate::theme::set_active_theme(theme);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_profile_win_color(&mut self, color: ProfileWinColor, cx: &mut Context<Self>) {
        if self.config.profile_win_color == color {
            return;
        }
        self.config.profile_win_color = color;
        crate::theme::set_profile_win_color(color);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_profile_loss_color(&mut self, color: ProfileLossColor, cx: &mut Context<Self>) {
        if self.config.profile_loss_color == color {
            return;
        }
        self.config.profile_loss_color = color;
        crate::theme::set_profile_loss_color(color);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn load_sample_profile(&mut self, cx: &mut Context<Self>) {
        let riot_id = RiotId::parse(&self.search_text, self.search_region)
            .unwrap_or_else(|| RiotId::new("Yuma", "EUW", self.search_region));
        self.profile.clear_error();
        self.profile_queue_filter = ProfileQueueFilter::All;
        self.profile_champion_filter = None;
        self.expanded_match_id = None;
        self.expanded_match_tab = ExpandedMatchTab::PostGame;
        self.match_detail.reset();
        let profile = demo_profile(&riot_id);
        self.match_details = demo_match_details(&riot_id, &profile.recent_matches);
        self.profile.set_ready(profile);
        self.lp_history = demo_lp_history(&riot_id);
        self.prefetch_profile_icons();
        for detail in self.match_details.values() {
            self.prefetch_match_detail_icons(detail);
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn set_game(&mut self, game: GameId, cx: &mut Context<Self>) {
        if self.active_game == game {
            return;
        }
        self.active_game = game;
        self.config.active_game = game;
        self.profile.clear_data();
        self.lp_history.clear();
        self.profile.clear_error();
        self.profile_champion_filter = None;
        self.expanded_match_id = None;
        self.match_details.clear();
        self.match_detail.reset();
        self.recent_searches = self
            .storage
            .get_recent_searches(game, 8)
            .unwrap_or_default();
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn cycle_search_region(&mut self, cx: &mut Context<Self>) {
        let regions = Region::ALL;
        let index = regions
            .iter()
            .position(|region| *region == self.search_region)
            .unwrap_or(0);
        self.search_region = regions[(index + 1) % regions.len()];
        self.config.default_region = self.search_region;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_search_text(&mut self, text: impl Into<String>) {
        self.search_text = text.into();
    }

    pub fn set_api_key_draft(&mut self, text: impl Into<String>) {
        self.api_key_draft = text.into();
    }

    pub fn set_yumyum_api_url_draft(&mut self, text: impl Into<String>) {
        self.yumyum_api_url_draft = text.into();
    }

    pub fn set_analytics_base_url_draft(&mut self, text: impl Into<String>) {
        self.analytics_base_url_draft = text.into();
    }

    pub fn set_champion_query(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.manual_champion_query = text.clone();
        self.tier_list_filter.search = text;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_opponent_query(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.manual_opponent_query = text.into();
        self.finish(Change::Desktop, cx);
    }

    pub fn toggle_builds_menu(&mut self, menu: BuildsFilterMenu, cx: &mut Context<Self>) {
        self.builds_open_menu = if self.builds_open_menu == Some(menu) {
            None
        } else {
            Some(menu)
        };
        self.finish(Change::Desktop, cx);
    }

    pub fn close_builds_menu(&mut self, cx: &mut Context<Self>) {
        if self.builds_open_menu.is_none() {
            return;
        }
        self.builds_open_menu = None;
        self.finish(Change::Desktop, cx);
    }

    pub fn toggle_rune_editor(&mut self, cx: &mut Context<Self>) {
        self.builds_rune_edit_open = !self.builds_rune_edit_open;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_tier_list_role(&mut self, role: Role, cx: &mut Context<Self>) {
        self.builds_open_menu = None;
        if self.tier_list_filter.role != role {
            self.tier_list_filter.role = role;
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn set_tier_list_rank(&mut self, rank: RankBucket, cx: &mut Context<Self>) {
        self.builds_open_menu = None;
        if self.tier_list_filter.rank_bucket != rank {
            self.tier_list_filter.rank_bucket = rank;
            self.ensure_tier_list_meta(true);
            if let Some((champion_id, role)) = self.builds_selected_champion {
                self.queue_filtered_build(champion_id, role, self.manual_opponent_id);
                self.queue_builds_matchup(champion_id, role);
            }
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn set_tier_list_queue(&mut self, queue: QueueType, cx: &mut Context<Self>) {
        self.builds_open_menu = None;
        if self.tier_list_filter.queue != queue {
            self.tier_list_filter.queue = queue;
            self.ensure_tier_list_meta(true);
            if let Some((champion_id, role)) = self.builds_selected_champion {
                self.queue_filtered_build(champion_id, role, self.manual_opponent_id);
                self.queue_builds_matchup(champion_id, role);
            }
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn set_tier_list_region(&mut self, region: TierListRegion, cx: &mut Context<Self>) {
        self.builds_open_menu = None;
        if self.tier_list_filter.region != region {
            self.tier_list_filter.region = region;
            self.ensure_tier_list_meta(true);
            if let Some((champion_id, role)) = self.builds_selected_champion {
                self.queue_filtered_build(champion_id, role, self.manual_opponent_id);
                self.queue_builds_matchup(champion_id, role);
            }
        }
        self.finish(Change::Desktop, cx);
    }

    /// Sets the tier pill. Passing the active grade again clears it.
    pub fn set_tier_list_tier(&mut self, tier: Option<TierGrade>, cx: &mut Context<Self>) {
        let next = if tier.is_some() && self.tier_list_filter.tier == tier {
            None
        } else {
            tier
        };
        if self.tier_list_filter.tier == next {
            return;
        }
        self.tier_list_filter.tier = next;
        self.finish(Change::Desktop, cx);
    }

    pub fn toggle_tier_list_off_meta(&mut self, cx: &mut Context<Self>) {
        self.tier_list_filter.off_meta = !self.tier_list_filter.off_meta;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_tier_list_sort(&mut self, sort: TierListSort, cx: &mut Context<Self>) {
        if self.tier_list_filter.sort == sort {
            self.tier_list_filter.sort_asc = !self.tier_list_filter.sort_asc;
        } else {
            self.tier_list_filter.sort = sort;
            // `sort_asc` reverses the comparator. Champion's base order is A–Z,
            // so the first click stores `true` and lists Z–A until toggled.
            // Every other column is highest-first when the flag is false.
            self.tier_list_filter.sort_asc = sort == TierListSort::Champion;
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn reset_tier_list_filters(&mut self, cx: &mut Context<Self>) {
        self.tier_list_filter.role = Role::All;
        self.tier_list_filter.tier = None;
        self.tier_list_filter.off_meta = false;
        self.tier_list_filter.search.clear();
        self.manual_champion_query.clear();
        self.finish(Change::Desktop, cx);
    }

    pub fn refresh_tier_list(&mut self, cx: &mut Context<Self>) {
        self.ensure_tier_list_meta(true);
        self.prefetch_builds_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn open_champion_detail(&mut self, champion_id: u32, role: Role, cx: &mut Context<Self>) {
        let role = if Role::LANES.contains(&role) {
            role
        } else {
            Role::Mid
        };
        self.builds_selected_champion = Some((champion_id, role));
        self.builds_open_menu = None;
        self.builds_rune_edit_open = false;
        self.builds_detail_tab = BuildsDetailTab::Overview;
        self.manual_champion_id = Some(champion_id);
        self.manual_role = role;
        self.manual_opponent_id = None;
        self.manual_opponent_query.clear();
        self.import_status = None;
        self.builds_matchup.clear_data();
        self.builds_matchup.clear_error();
        self.builds.clear_builds();
        self.build_progress = None;
        self.queue_filtered_build(champion_id, role, None);
        self.queue_builds_matchup(champion_id, role);
        self.prefetch_builds_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn back_to_tier_list(&mut self, cx: &mut Context<Self>) {
        self.builds_selected_champion = None;
        self.builds_open_menu = None;
        self.builds_rune_edit_open = false;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_builds_detail_tab(&mut self, tab: BuildsDetailTab, cx: &mut Context<Self>) {
        if self.builds_detail_tab == tab {
            return;
        }
        self.builds_detail_tab = tab;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_builds_detail_role(&mut self, role: Role, cx: &mut Context<Self>) {
        let Some((champion_id, current)) = self.builds_selected_champion else {
            return;
        };
        if !Role::LANES.contains(&role) || current == role {
            return;
        }
        self.builds_selected_champion = Some((champion_id, role));
        self.manual_role = role;
        self.import_status = None;
        self.builds.clear_builds();
        self.build_progress = None;
        self.queue_filtered_build(champion_id, role, self.manual_opponent_id);
        self.queue_builds_matchup(champion_id, role);
        self.prefetch_builds_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn select_builds_opponent(&mut self, opponent_id: Option<u32>, cx: &mut Context<Self>) {
        self.manual_opponent_id = opponent_id;
        self.manual_opponent_query = match opponent_id {
            Some(id) => self.champion_name(id),
            None => String::new(),
        };
        if let Some((champion_id, role)) = self.builds_selected_champion {
            self.builds.clear_builds();
            self.build_progress = None;
            self.queue_filtered_build(champion_id, role, opponent_id);
        }
        if opponent_id.is_some() {
            self.builds_detail_tab = BuildsDetailTab::Overview;
        }
        self.prefetch_builds_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn set_builds_matchup_filter(
        &mut self,
        filter: BuildsMatchupFilter,
        cx: &mut Context<Self>,
    ) {
        if self.builds_matchup_filter == filter {
            return;
        }
        self.builds_matchup_filter = filter;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_builds_matchup_sort(&mut self, sort: BuildsMatchupSort, cx: &mut Context<Self>) {
        if self.builds_matchup_sort == sort {
            return;
        }
        self.builds_matchup_sort = sort;
        self.finish(Change::Desktop, cx);
    }

    pub fn retry_builds_champion(&mut self, cx: &mut Context<Self>) {
        let Some((champion_id, role)) = self.builds_selected_champion else {
            self.refresh_tier_list(cx);
            return;
        };
        self.queue_filtered_build(champion_id, role, self.manual_opponent_id);
        self.queue_builds_matchup(champion_id, role);
        self.finish(Change::Desktop, cx);
    }

    pub fn reset_builds_matchup_filters(&mut self, cx: &mut Context<Self>) {
        self.builds_matchup_filter = BuildsMatchupFilter::All;
        self.builds_matchup_sort = BuildsMatchupSort::WinRate;
        self.manual_opponent_query.clear();
        self.finish(Change::Desktop, cx);
    }

    pub fn search_profile(&mut self, cx: &mut Context<Self>) {
        let Some(riot_id) = RiotId::parse(&self.search_text, self.search_region) else {
            self.profile
                .fail("Enter a Riot ID as Name#TAG.".to_string());
            self.finish(Change::Desktop, cx);
            return;
        };
        self.queue_profile_fetch(riot_id);
        self.finish(Change::Desktop, cx);
    }

    pub fn refresh_profile(&mut self, cx: &mut Context<Self>) {
        let riot_id = self
            .profile
            .data()
            .map(|profile| profile.riot_id.clone())
            .or_else(|| RiotId::parse(&self.search_text, self.search_region));
        let Some(riot_id) = riot_id else {
            self.profile
                .fail("Search a Name#TAG before refreshing.".to_string());
            self.finish(Change::Desktop, cx);
            return;
        };
        self.provider.invalidate_profile(&riot_id, self.active_game);
        self.queue_profile_fetch(riot_id);
        self.finish(Change::Desktop, cx);
    }

    pub fn open_recent(&mut self, riot_id: RiotId, cx: &mut Context<Self>) {
        self.open_profile_dashboard(riot_id, cx);
    }

    /// Opens one summoner as the profile dashboard. A different Riot ID drops the
    /// previous profile so the loading state belongs to the player just chosen.
    pub fn open_profile_dashboard(&mut self, riot_id: RiotId, cx: &mut Context<Self>) {
        let same = self
            .profile
            .data()
            .is_some_and(|profile| riot_ids_match(&profile.riot_id, &riot_id));
        self.search_text = riot_id.display();
        self.search_region = riot_id.region;
        self.active_tab = AppTab::Profile;
        if same {
            self.profile.clear_error();
            self.finish(Change::Desktop, cx);
            return;
        }
        self.profile.clear_data();
        self.lp_history.clear();
        self.profile_queue_filter = ProfileQueueFilter::All;
        self.profile_champion_filter = None;
        self.expanded_match_id = None;
        self.match_details.clear();
        self.match_detail.reset();
        self.queue_profile_fetch(riot_id);
        self.finish(Change::Desktop, cx);
    }

    /// Profile nav and the client pill: the logged-in summoner, or the local
    /// player in the current live game when the client has not identified itself.
    pub fn open_client_profile(&mut self, cx: &mut Context<Self>) {
        if let Some(riot_id) = self.client_riot_id() {
            self.open_profile_dashboard(riot_id, cx);
            return;
        }
        self.active_tab = AppTab::Profile;
        self.profile.fail(
            "Connect the League client, or start a live game, to open that profile.".to_string(),
        );
        self.finish(Change::Desktop, cx);
    }

    pub fn open_live_player(&mut self, riot_raw: &str, cx: &mut Context<Self>) {
        let region = self
            .lcu
            .summoner()
            .map(|summoner| summoner.riot_id.region)
            .unwrap_or(self.search_region);
        let Some(riot_id) = RiotId::parse(riot_raw, region) else {
            return;
        };
        self.open_profile_dashboard(riot_id, cx);
    }

    pub(crate) fn client_riot_id(&self) -> Option<RiotId> {
        if let Some(summoner) = self.lcu.summoner() {
            return Some(summoner.riot_id.clone());
        }
        let live = self.live.game()?;
        RiotId::parse(&live.active_player_riot_id, self.search_region)
    }

    pub(crate) fn profile_dashboard(&self, profile: &RiotId) -> ProfileDashboard {
        let show_client = self
            .client_riot_id()
            .is_some_and(|riot_id| riot_ids_match(&riot_id, profile));
        let mut seat = self.live.game().and_then(|live| {
            live_seat_for_profile(profile, live, self.live.gold_diff(), |item_id| {
                self.item_label(item_id)
            })
        });
        if let Some(scouting) = self.scouting.data()
            && let Some(scout) = scouting_seat_for_profile(profile, scouting, false)
        {
            match seat.as_mut() {
                Some(existing) => merge_scout_into(existing, scout),
                None => seat = Some(scout),
            }
        }
        if let Some(existing) = seat.as_mut() {
            if self.live.using_preview_samples() {
                existing.is_local = false;
            } else if self.lcu.summoner().is_some() {
                existing.is_local = show_client;
            } else if show_client {
                existing.is_local = true;
            }
        }
        ProfileDashboard {
            preview: self.live.using_preview_samples(),
            seat,
        }
    }

    pub fn toggle_profile_champion_filter(&mut self, champion_id: u32, cx: &mut Context<Self>) {
        if self.profile_champion_filter == Some(champion_id) {
            self.profile_champion_filter = None;
        } else {
            self.profile_champion_filter = Some(champion_id);
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn clear_profile_champion_filter(&mut self, cx: &mut Context<Self>) {
        if self.profile_champion_filter.is_some() {
            self.profile_champion_filter = None;
            self.finish(Change::Desktop, cx);
        }
    }

    pub fn toggle_expanded_match(&mut self, match_id: String, cx: &mut Context<Self>) {
        if self.expanded_match_id.as_deref() == Some(match_id.as_str()) {
            self.expanded_match_id = None;
            self.match_detail.clear_error();
        } else {
            self.expanded_match_id = Some(match_id.clone());
            self.expanded_match_tab = ExpandedMatchTab::PostGame;
            self.match_detail.clear_error();
            if let Some(detail) = self.match_details.get(&match_id).cloned() {
                self.prefetch_match_detail_icons(&detail);
            } else if let Some(profile) = self.profile.data() {
                let riot_id = profile.riot_id.clone();
                let version = profile
                    .recent_matches
                    .iter()
                    .find(|m| m.match_id == match_id)
                    .map(|m| {
                        if !m.version.trim().is_empty() {
                            m.version.clone()
                        } else if m.creation_epoch_ms > 0 {
                            m.creation_epoch_ms.to_string()
                        } else {
                            String::new()
                        }
                    })
                    .unwrap_or_default();
                self.match_detail.begin(match_id.clone());
                let provider = Arc::clone(&self.provider);
                let tx = self.ui_tx.clone();
                self.rt.spawn(async move {
                    let result = provider
                        .fetch_match_detail(&riot_id, &match_id, &version)
                        .await
                        .map_err(|err| err.to_string());
                    let _ = tx
                        .send(AppEvent::MatchDetailReady { match_id, result })
                        .await;
                });
            }
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn set_expanded_match_tab(&mut self, tab: ExpandedMatchTab, cx: &mut Context<Self>) {
        if self.expanded_match_tab == tab {
            return;
        }
        self.expanded_match_tab = tab;
        self.finish(Change::Desktop, cx);
    }

    pub fn open_participant_profile(
        &mut self,
        name: String,
        tag: String,
        region: Region,
        cx: &mut Context<Self>,
    ) {
        let name = name.trim();
        let tag = tag.trim();
        if name.is_empty() || tag.is_empty() {
            return;
        }
        self.open_profile_dashboard(RiotId::new(name, tag, region), cx);
    }

    pub fn refresh_live(&mut self, cx: &mut Context<Self>) {
        self.queue_live_roster();
        self.fetch_live_scouting(cx);
    }

    pub fn toggle_live_drawer(&mut self, role: Role, cx: &mut Context<Self>) {
        self.live_board.open_lane = if self.live_board.open_lane == Some(role) {
            None
        } else {
            Some(role)
        };
        self.finish(Change::Desktop, cx);
    }

    pub fn swap_live_lanes(&mut self, left: Role, right: Role, cx: &mut Context<Self>) {
        self.live_board.swap_enemy(left, right);
        self.finish(Change::Desktop, cx);
    }

    pub fn nudge_live_lane(&mut self, role: Role, delta: i32, cx: &mut Context<Self>) {
        self.live_board.nudge_enemy(role, delta);
        self.finish(Change::Desktop, cx);
    }

    pub fn reset_live_lanes(&mut self, cx: &mut Context<Self>) {
        self.live_board.reset_enemy();
        self.finish(Change::Desktop, cx);
    }

    pub fn toggle_live_read(&mut self, cx: &mut Context<Self>) {
        self.live_board.read_expanded = !self.live_board.read_expanded;
        self.finish(Change::Desktop, cx);
    }

    pub fn set_live_overlay_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.live_overlay_enabled = enabled;
        let _ = self.persist_config();
        self.finish(Change::Overlay, cx);
    }

    pub fn set_live_overlay_mode(
        &mut self,
        mode: yumyum_core::LiveOverlayMode,
        cx: &mut Context<Self>,
    ) {
        self.config.live_overlay_mode = mode;
        let _ = self.persist_config();
        self.finish(Change::Overlay, cx);
    }

    pub fn set_live_hotkey(&mut self, chord: yumyum_core::HotkeyChord, cx: &mut Context<Self>) {
        match yumyum_win32::publish_live_chord(&self.live_hotkey, chord) {
            Ok(chord) => {
                self.config.live_overlay_hotkey = chord;
                self.hotkey_wake.notify();
                self.settings_status = Some(format!(
                    "Live overlay hotkey set to {}.",
                    self.config.live_overlay_hotkey.display()
                ));
                let _ = self.persist_config();
            }
            Err(_) => {
                self.settings_status = Some(
                    "That shortcut is reserved. Ctrl+G, Ctrl+K, Ctrl+Shift+Y, and Alt+X are unavailable."
                        .into(),
                );
            }
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn clear_live_drawer(&mut self, cx: &mut Context<Self>) {
        if self.live_board.open_lane.take().is_some() {
            self.finish(Change::Desktop, cx);
        }
    }

    fn sync_live_phase(&mut self, phase: GameflowPhase) {
        if self.live_board.demo.is_some() {
            return;
        }
        match phase {
            GameflowPhase::ChampSelect => {
                self.live_board.screen = yumyum_core::LiveScreen::ChampSelect;
                self.live_board.roster = None;
                self.live_board.fetching = false;
                self.live_board.open_lane = None;
            }
            GameflowPhase::GameStart | GameflowPhase::InProgress | GameflowPhase::Reconnect => {
                if !self.live_board.fetching && self.live_board.roster.is_none() {
                    self.queue_live_roster();
                }
            }
            GameflowPhase::EndOfGame
            | GameflowPhase::PreEndOfGame
            | GameflowPhase::WaitingForStats => {
                self.live_board.screen = yumyum_core::LiveScreen::Ended;
                if let Some(roster) = self.live_board.roster.as_mut() {
                    roster.screen = yumyum_core::LiveScreen::Ended;
                }
            }
            GameflowPhase::None
            | GameflowPhase::Lobby
            | GameflowPhase::Matchmaking
            | GameflowPhase::ReadyCheck => {
                self.live_board.screen = yumyum_core::LiveScreen::Empty;
                self.live_board.roster = None;
                self.live_board.fetching = false;
                self.live_board.open_lane = None;
            }
        }
    }

    fn absorb_lcd_roster(&mut self, snapshot: &LiveGameState) {
        if self.live_board.demo.is_some() {
            return;
        }
        if let Some(roster) = self.live_board.roster.as_mut() {
            if !roster.lcd_fallback {
                roster.confirm_lcd_positions(snapshot);
            }
            return;
        }
        if self.live_board.fetching {
            return;
        }
        let in_game = matches!(
            self.gameflow_phase,
            GameflowPhase::GameStart | GameflowPhase::InProgress | GameflowPhase::Reconnect
        );
        let blocked = self.provider.riot_api().is_none()
            || matches!(
                self.live_board.screen,
                yumyum_core::LiveScreen::Error | yumyum_core::LiveScreen::Partial
            );
        if !in_game && !blocked {
            return;
        }
        if let Some(roster) = yumyum_core::roster_from_lcd(snapshot, self.search_region) {
            self.live_board.screen = roster.screen;
            self.live_board.notice =
                Some("In-game client roster. Rank and match history need the Riot API.".into());
            self.live_board.roster = Some(roster);
        }
    }

    fn queue_live_roster(&mut self) {
        if self.live_board.demo.is_some() {
            return;
        }
        let Some(riot) = self.provider.riot_api() else {
            self.live_board.screen = yumyum_core::LiveScreen::Error;
            self.live_board.notice = Some(
                "Add a Riot API key in Settings. Live scouting uses official Riot APIs only."
                    .into(),
            );
            return;
        };
        let target = self
            .lcu
            .summoner()
            .map(|summoner| summoner.riot_id.clone())
            .or_else(|| self.profile.data().map(|profile| profile.riot_id.clone()))
            .or_else(|| RiotId::parse(&self.search_text, self.search_region));
        let Some(riot_id) = target else {
            self.live_board.screen = yumyum_core::LiveScreen::Error;
            self.live_board.notice =
                Some("Connect to the League client or open a profile first.".into());
            return;
        };
        self.live_board.local_puuid = self.profile.data().and_then(|profile| {
            yumyum_core::matching_profile_puuid(
                &riot_id,
                &profile.riot_id,
                profile.puuid.as_deref().unwrap_or(""),
            )
        });
        self.live_board.hints = self
            .draft
            .last_snapshot()
            .map(|draft| {
                draft
                    .allies
                    .iter()
                    .map(|seat| yumyum_core::AllyLaneHint {
                        champion_id: if seat.champion_id > 0 {
                            seat.champion_id
                        } else {
                            seat.pick_intent
                        },
                        cell_id: seat.cell_id,
                        role: seat.role,
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.live_board.meta = self
            .draft_meta
            .data()
            .cloned()
            .or_else(|| self.tier_list.data().cloned());
        self.live_board.request = self.live_board.request.wrapping_add(1);
        let request = self.live_board.request;
        self.live_board.fetching = true;
        self.live_board.screen = yumyum_core::LiveScreen::Loading;
        let hints = self.live_board.hints.clone();
        let meta = self.live_board.meta.clone();
        let catalog = Arc::clone(&self.champ_catalog);
        let storage = self.storage.clone();
        let tx = self.ui_tx.clone();
        let known_puuid = self.live_board.local_puuid.clone();
        self.rt.spawn(async move {
            let puuid = if let Some(puuid) = known_puuid {
                puuid
            } else {
                match riot.puuid_for(&riot_id).await {
                    Ok(puuid) => puuid,
                    Err(error) => {
                        let _ = tx
                            .send(AppEvent::LiveFetch {
                                request,
                                local_puuid: String::new(),
                                update: LiveFetchUpdate::Failed {
                                    message: error.to_string(),
                                },
                            })
                            .await;
                        return;
                    }
                }
            };
            let (send, mut recv) = tokio::sync::mpsc::channel(64);
            let plan = LiveFetchPlan {
                region: riot_id.region,
                puuid: puuid.clone(),
                catalog,
                storage: Some(storage),
                meta,
                hints,
            };
            let fetch = yumyum_providers::run_live_fetch(riot, plan, send);
            let forward = async {
                while let Some(update) = recv.recv().await {
                    if tx
                        .send(AppEvent::LiveFetch {
                            request,
                            local_puuid: puuid.clone(),
                            update,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            };
            tokio::join!(fetch, forward);
        });
    }

    fn apply_live_fetch(
        &mut self,
        request: u64,
        local_puuid: String,
        update: LiveFetchUpdate,
    ) -> Change {
        if request != self.live_board.request {
            return Change::Silent;
        }
        if !local_puuid.is_empty() {
            self.live_board.local_puuid = Some(local_puuid);
        }
        self.live_board.apply_fetch(update);
        Change::Desktop
    }

    fn live_overlay_should_show(&self) -> bool {
        if self.live_board.demo == Some(crate::live_demo::LiveDemoKind::Overlay) {
            return true;
        }
        if self.gameflow_phase == GameflowPhase::ChampSelect {
            return false;
        }
        if !self.config.overlays_enabled
            || !self.config.live_overlay_enabled
            || self.config.live_overlay_mode == yumyum_core::LiveOverlayMode::Never
        {
            return false;
        }
        let session = self.gameflow_phase.is_in_game() || self.live_board.roster.is_some();
        if !session {
            return false;
        }
        match self.config.live_overlay_mode {
            yumyum_core::LiveOverlayMode::Hold => self.live_board.overlay_held,
            yumyum_core::LiveOverlayMode::Toggle => self.live_board.overlay_toggled,
            yumyum_core::LiveOverlayMode::Never => false,
        }
    }

    #[allow(dead_code)]
    pub fn set_manual_role(&mut self, role: Role, cx: &mut Context<Self>) {
        self.manual_role = role;
        if let Some(champion_id) = self.manual_champion_id {
            let opponent = self.manual_opponent_id;
            self.queue_build_fetch(champion_id, role, opponent);
        }
        self.finish(Change::Desktop, cx);
    }

    #[allow(dead_code)]
    pub fn select_champion(&mut self, champion_id: u32, cx: &mut Context<Self>) {
        self.manual_champion_id = Some(champion_id);
        self.manual_champion_query = self.champion_name(champion_id);
        let role = self.lane_role();
        let opponent = self.manual_opponent_id;
        self.queue_build_fetch(champion_id, role, opponent);
        self.finish(Change::Desktop, cx);
    }

    #[allow(dead_code)]
    pub fn load_manual_build(&mut self, cx: &mut Context<Self>) {
        let Some(champion_id) = self.find_champion_id(&self.manual_champion_query) else {
            self.builds
                .fail("Pick a champion from the list.".to_string());
            self.finish(Change::Desktop, cx);
            return;
        };
        let opponent = if self.manual_opponent_query.trim().is_empty() {
            None
        } else {
            self.find_champion_id(&self.manual_opponent_query)
        };
        if !self.manual_opponent_query.trim().is_empty() && opponent.is_none() {
            self.builds
                .fail("Opponent name didn't match one champion.".to_string());
            self.finish(Change::Desktop, cx);
            return;
        }
        self.manual_champion_id = Some(champion_id);
        self.manual_opponent_id = opponent;
        let role = self.lane_role();
        self.queue_build_fetch(champion_id, role, opponent);
        self.finish(Change::Desktop, cx);
    }

    pub fn select_build(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.builds.select(index) {
            return;
        }
        self.drop_stale_rune_edits();
        self.recompute_build_progress();
        self.recompute_live_intel();
        self.prefetch_builds_icons();
        self.finish(Change::Overlay, cx);
    }

    pub fn import_now(&mut self, mut request: ImportRequest, cx: &mut Context<Self>) {
        let Some(build) = self.effective_selected_build() else {
            self.import_status = Some("Select a build first.".into());
            self.finish(Change::Desktop, cx);
            return;
        };
        request.automatic = false;
        self.queue_import(request, build);
        self.finish(Change::Desktop, cx);
    }

    /// Selected build with the in-progress rune edit applied when that edit still matches.
    pub(crate) fn effective_selected_build(&self) -> Option<ChampionBuild> {
        let build = self.builds.selected()?.clone();
        let key = build.import_key();
        if let Some((stored, page)) = &self.edited_runes
            && stored == &key
            && page.is_valid(&self.rune_catalog)
        {
            return Some(page.apply_to_build(&build));
        }
        Some(build)
    }

    /// Current editor page and whether it differs from the selected build.
    pub(crate) fn current_rune_page(&self) -> Option<(EditableRunePage, bool)> {
        let build = self.builds.selected()?;
        let key = build.import_key();
        if let Some((stored, page)) = &self.edited_runes
            && stored == &key
        {
            let modified = page.differs_from_build(build, &self.rune_catalog);
            return Some((page.clone(), modified));
        }
        Some((
            EditableRunePage::from_build(build, &self.rune_catalog),
            false,
        ))
    }

    pub(crate) fn edit_primary_tree(&mut self, style_id: u32, cx: &mut Context<Self>) {
        self.mutate_runes(cx, |page, catalog| {
            page.select_primary_tree(style_id, catalog);
        });
    }

    pub(crate) fn edit_primary_perk(&mut self, row: usize, perk_id: u32, cx: &mut Context<Self>) {
        self.mutate_runes(cx, |page, catalog| {
            page.select_primary_perk(row, perk_id, catalog);
        });
    }

    pub(crate) fn edit_secondary_tree(&mut self, style_id: u32, cx: &mut Context<Self>) {
        self.mutate_runes(cx, |page, catalog| {
            page.select_secondary_tree(style_id, catalog);
        });
    }

    pub(crate) fn edit_secondary_perk(&mut self, row: usize, perk_id: u32, cx: &mut Context<Self>) {
        self.mutate_runes(cx, |page, catalog| {
            page.select_secondary_perk(row, perk_id, catalog);
        });
    }

    pub(crate) fn edit_stat_shard(&mut self, row: usize, shard_id: u32, cx: &mut Context<Self>) {
        self.mutate_runes(cx, |page, _catalog| {
            page.select_stat_shard(row, shard_id);
        });
    }

    pub(crate) fn reset_edited_runes(&mut self, cx: &mut Context<Self>) {
        if self.edited_runes.is_none() {
            return;
        }
        self.edited_runes = None;
        self.finish(Change::Desktop, cx);
    }

    fn mutate_runes(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut EditableRunePage, &RuneTreeCatalog),
    ) {
        let Some(build) = self.builds.selected().cloned() else {
            return;
        };
        let key = build.import_key();
        let catalog = Arc::clone(&self.rune_catalog);
        let mut page = match &self.edited_runes {
            Some((stored, page)) if stored == &key => page.clone(),
            _ => EditableRunePage::from_build(&build, &catalog),
        };
        let before = page.clone();
        mutate(&mut page, &catalog);
        if page == before {
            return;
        }
        if page.differs_from_build(&build, &catalog) {
            self.edited_runes = Some((key, page));
        } else {
            self.edited_runes = None;
        }
        self.finish(Change::Desktop, cx);
    }

    fn drop_stale_rune_edits(&mut self) {
        let current = self.builds.selected().map(|build| build.import_key());
        let stale = match (&self.edited_runes, &current) {
            (None, _) => false,
            (Some((stored, _)), Some(key)) => stored != key,
            (Some(_), None) => true,
        };
        if stale {
            self.edited_runes = None;
        }
    }

    pub fn toggle_lane_swap(&mut self, index: usize, cx: &mut Context<Self>) {
        let swaps = self.mutate_lane_swaps(index);
        self.recompute_gold_with(&swaps);
        self.recompute_live_intel_with(&swaps);
        self.finish(Change::Overlay, cx);
    }

    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        match self.live.toggle_preview() {
            PreviewToggle::InstallSample => self.install_preview_samples(),
            PreviewToggle::ClearedSample => {
                self.build_progress = None;
                self.draft_win_prob_for_match = None;
            }
            PreviewToggle::OverlayOnly => {}
        }
        self.finish(Change::Overlay, cx);
    }

    pub fn set_data_source(&mut self, mode: DataSourceMode, cx: &mut Context<Self>) {
        if self.config.data_source_mode == mode {
            return;
        }
        self.config.data_source_mode = mode;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn save_settings(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.api_key_draft.trim();
        self.config.riot_api_key = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
        self.config.yumyum_api_url = self.yumyum_api_url_draft.trim().to_string();
        self.config.analytics_base_url = self.analytics_base_url_draft.trim().to_string();
        match self.persist_config() {
            Ok(()) => {
                self.settings_status = Some(self.saved_settings_line());
            }
            Err(err) => {
                self.settings_status = Some(format!("Couldn't save settings: {err}"));
            }
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn check_for_updates(&mut self, quiet: bool, cx: &mut Context<Self>) {
        let Some(request) = self.update.begin_check(quiet) else {
            return;
        };
        let local_sha = update::local_commit().to_string();
        let dirty = update::local_dirty();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = update::check_github(&local_sha, dirty).await;
            let _ = tx.send(AppEvent::UpdateChecked { request, result }).await;
        });
        self.finish(Change::Desktop, cx);
    }

    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some((request, offer)) = self.update.begin_download() else {
            return;
        };
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = update::download_update(&offer).await;
            let _ = tx
                .send(AppEvent::UpdateDownloaded { request, result })
                .await;
        });
        self.finish(Change::Desktop, cx);
    }

    pub fn note_update_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.update.note_error(message);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_hibernate(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.hibernate_main_window_in_game = enabled;
        if enabled && self.gameflow_phase == GameflowPhase::InProgress {
            self.hibernate_request = self.hibernate_request.wrapping_add(1);
        }
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_poll_interval(&mut self, millis: u64, cx: &mut Context<Self>) {
        self.config.lcd_poll_interval_ms = millis;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_overlays_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.overlays_enabled = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_gold_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.gold_diff_enabled = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_build_overlay_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.build_overlay_enabled = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_live_win_prob_overlay(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.show_live_win_prob_overlay = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_live_benchmark_overlay(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.show_live_benchmark_overlay = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_benchmark_mode(&mut self, mode: OverlayDisplayMode, cx: &mut Context<Self>) {
        self.config.benchmark_overlay_mode = mode;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_skill_overlay_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.skill_overlay_enabled = enabled;
        self.sync_legacy_skill_flag();
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_skill_mode(&mut self, mode: OverlayDisplayMode, cx: &mut Context<Self>) {
        self.config.skill_overlay_mode = mode;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_trinket_overlay_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.trinket_overlay_enabled = enabled;
        self.sync_legacy_skill_flag();
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_trinket_mode(&mut self, mode: OverlayDisplayMode, cx: &mut Context<Self>) {
        self.config.trinket_overlay_mode = mode;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    fn sync_legacy_skill_flag(&mut self) {
        self.config.show_skill_trinket_overlay =
            self.config.skill_overlay_enabled || self.config.trinket_overlay_enabled;
    }

    pub fn set_gold_mode(&mut self, mode: OverlayDisplayMode, cx: &mut Context<Self>) {
        self.config.gold_diff_mode = mode;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_build_mode(&mut self, mode: OverlayDisplayMode, cx: &mut Context<Self>) {
        self.config.build_overlay_mode = mode;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_skill_bar_x(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.config.skill_bar_offset_x = (self.config.skill_bar_offset_x + delta).clamp(-400, 400);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_skill_bar_y(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.config.skill_bar_offset_y = (self.config.skill_bar_offset_y + delta).clamp(-400, 400);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_skill_bar_scale(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.config.skill_bar_scale = (self.config.skill_bar_scale + delta).clamp(0.60, 1.80);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn reset_skill_bar_calibration(&mut self, cx: &mut Context<Self>) {
        let defaults = AppConfig::default();
        self.config.skill_bar_offset_x = defaults.skill_bar_offset_x;
        self.config.skill_bar_offset_y = defaults.skill_bar_offset_y;
        self.config.skill_bar_scale = defaults.skill_bar_scale;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.config.overlay_opacity = opacity;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_scoreboard_scale(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.config.scoreboard_scale = (self.config.scoreboard_scale + delta).clamp(0.60, 1.60);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_scoreboard_y(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.config.scoreboard_offset_y =
            (self.config.scoreboard_offset_y + delta).clamp(-400, 400);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_scoreboard_row_step(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.config.scoreboard_row_step =
            (self.config.scoreboard_row_step + delta).clamp(40.0, 120.0);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_scoreboard_left_x(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.config.scoreboard_left_col_x =
            (self.config.scoreboard_left_col_x + delta).clamp(0.0, 480.0);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn nudge_scoreboard_right_x(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.config.scoreboard_right_col_x =
            (self.config.scoreboard_right_col_x + delta).clamp(480.0, 960.0);
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn reset_scoreboard_calibration(&mut self, cx: &mut Context<Self>) {
        let defaults = AppConfig::default();
        self.config.scoreboard_scale = defaults.scoreboard_scale;
        self.config.scoreboard_offset_x = defaults.scoreboard_offset_x;
        self.config.scoreboard_offset_y = defaults.scoreboard_offset_y;
        self.config.scoreboard_first_row_y = defaults.scoreboard_first_row_y;
        self.config.scoreboard_row_step = defaults.scoreboard_row_step;
        self.config.scoreboard_left_col_x = defaults.scoreboard_left_col_x;
        self.config.scoreboard_right_col_x = defaults.scoreboard_right_col_x;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Overlay, cx);
    }

    pub fn set_auto_runes(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.auto_import_runes = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_auto_items(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.auto_import_items = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_auto_spells(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.auto_import_spells = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_flash_on_f(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.flash_on_f = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_auto_switch(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.draft_auto_switch = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_post_game_auto_switch(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.post_game_auto_switch = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn open_post_game_sample(&mut self, cx: &mut Context<Self>) {
        let mut summary = sample_post_game_summary();
        self.fill_post_game(&mut summary);
        self.post_game.install_sample(summary);
        self.active_tab = AppTab::PostGame;
        self.prefetch_post_game_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn clear_post_game(&mut self, cx: &mut Context<Self>) {
        self.post_game.clear();
        if let Some(tab) = self.auto_tab.clear_post_game(self.active_tab) {
            self.active_tab = tab;
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn open_post_game_profile(&mut self, riot_id: &str, cx: &mut Context<Self>) {
        let trimmed = riot_id.trim();
        if let Some(riot_id) = RiotId::parse(trimmed, self.search_region) {
            self.open_profile_dashboard(riot_id, cx);
            return;
        }
        self.search_text = trimmed.to_string();
        self.active_tab = AppTab::Profile;
        self.profile.fail(if trimmed.is_empty() {
            "This scoreboard row has no Riot ID.".to_string()
        } else {
            "Enter a Riot ID as Name#TAG.".to_string()
        });
        self.finish(Change::Desktop, cx);
    }

    pub fn post_game_unseen(&self) -> bool {
        self.post_game.is_unseen()
    }

    pub fn set_draft_show_hovers(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.draft_show_hover_picks = enabled;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.queue_relevant_matchups();
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_min_mastery(&mut self, level: u8, cx: &mut Context<Self>) {
        self.config.draft_min_mastery = level;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_off_meta(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.draft_off_meta = enabled;
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_pool_only(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.draft_pool_only = enabled;
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_search(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if self.draft_search == text {
            return;
        }
        self.draft_search = text;
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_role(&mut self, role: Role, cx: &mut Context<Self>) {
        self.draft_role_override = Some(role);
        self.draft.edit_sandbox(|state| {
            state.local_role = role;
            if let Some(seat) = state.allies.iter_mut().find(|seat| seat.is_local) {
                seat.role = role;
            }
        });
        self.queue_relevant_matchups();
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_question(&mut self, question: DraftQuestion, cx: &mut Context<Self>) {
        self.draft_question = Some(question);
        if question == DraftQuestion::Build {
            self.ensure_draft_build();
        }
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn refresh_draft_meta(&mut self, cx: &mut Context<Self>) {
        self.draft_meta.prepare_refresh();
        self.draft_matchups.clear_for_refresh();
        self.queue_draft_meta(true);
        self.queue_relevant_matchups();
        self.finish(Change::Desktop, cx);
    }

    pub fn boot_draft_matrix(&mut self, cx: &mut Context<Self>) {
        if self.draft_matrix_needs_refresh() {
            self.spawn_matrix_job(MatrixJob::Url(self.config.draft_matrix_url.clone()), true);
            self.finish(Change::Desktop, cx);
        }
    }

    pub fn refresh_draft_matrix(&mut self, cx: &mut Context<Self>) {
        self.matrix.clear_note();
        self.spawn_matrix_job(MatrixJob::Url(self.config.draft_matrix_url.clone()), false);
        self.finish(Change::Desktop, cx);
    }

    pub fn import_draft_matrix_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = yumyum_win32::open_draft_matrix_file() else {
            return;
        };
        self.matrix.clear_note();
        self.spawn_matrix_job(MatrixJob::File(path), false);
        self.finish(Change::Desktop, cx);
    }

    pub fn clear_draft_matrix(&mut self, cx: &mut Context<Self>) {
        self.matrix.clear();
        if let Err(err) = self.storage.clear_draft_matrix() {
            self.matrix
                .set_note(format!("Couldn't clear the cached matrix: {err}"));
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn set_draft_matrix_url(&mut self, url: String, cx: &mut Context<Self>) {
        let trimmed = url.trim();
        let url = if trimmed.is_empty() {
            default_draft_matrix_url()
        } else {
            trimmed.to_string()
        };
        if self.config.draft_matrix_url == url {
            return;
        }
        self.config.draft_matrix_url = url;
        let saved = self.persist_config();
        self.note_settings(saved);
        self.finish(Change::Desktop, cx);
    }

    pub fn draft_matrix_status_line(&self) -> String {
        self.matrix.status_line()
    }

    pub fn draft_matrix_caption(&self) -> Option<String> {
        self.matrix.caption()
    }

    fn load_cached_draft_matrix(&mut self) {
        match self.storage.load_draft_matrix() {
            Ok(Some(stored)) => match yumyum_core::DraftMatrix::from_bytes(&stored.payload) {
                Ok(matrix) => {
                    self.matrix.load_cached(
                        Arc::new(matrix.index()),
                        stored.source,
                        stored.fetched_at_epoch,
                    );
                }
                Err(err) => {
                    tracing::warn!(error = %err, "cached draft matrix could not be read");
                    self.matrix.mark_unavailable();
                }
            },
            Ok(None) => self.matrix.mark_unavailable(),
            Err(err) => {
                tracing::warn!(error = %err, "could not read the draft matrix cache");
                self.matrix.mark_unavailable();
            }
        }
    }

    fn draft_matrix_needs_refresh(&self) -> bool {
        self.matrix.needs_refresh(&self.ddragon_patch, unix_now())
    }

    fn spawn_matrix_job(&mut self, job: MatrixJob, quiet: bool) {
        let Some(request) = self.matrix.begin_refresh() else {
            return;
        };
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = load_matrix_job(job).await;
            let _ = tx
                .send(AppEvent::DraftMatrixReady {
                    request,
                    quiet,
                    result,
                })
                .await;
        });
    }

    fn apply_draft_matrix(
        &mut self,
        request: u64,
        quiet: bool,
        result: std::result::Result<FetchedDraftMatrix, MatrixFetchFailure>,
    ) -> Change {
        if !self.matrix.is_current(request) {
            return Change::Silent;
        }
        match result {
            Ok(fetched) => {
                if let Err(err) = self.storage.save_draft_matrix(
                    &fetched.patch,
                    &fetched.source,
                    &fetched.payload,
                ) {
                    tracing::warn!(error = %err, "could not cache the draft matrix");
                }
                let status = matrix_status_text(fetched.index.as_ref());
                self.matrix.finish_ok(
                    request,
                    crate::state_machines::LoadedDraftMatrix {
                        index: fetched.index,
                        source: fetched.source,
                        status,
                        fetched_at_epoch: unix_now(),
                    },
                );
            }
            Err(err) => {
                tracing::debug!(error = %err, quiet, "draft matrix refresh skipped");
                let note = (!quiet).then(|| matrix_failure_note(&err, self.matrix.is_loaded()));
                self.matrix.finish_err(request, note);
            }
        }
        Change::Desktop
    }

    pub fn load_sample_draft(&mut self, cx: &mut Context<Self>) {
        self.install_sample_draft();
        self.finish(Change::Desktop, cx);
    }

    pub fn reset_sandbox(&mut self, cx: &mut Context<Self>) {
        self.install_sample_draft();
        self.finish(Change::Desktop, cx);
    }

    pub fn toggle_sandbox(&mut self, cx: &mut Context<Self>) {
        let toggled = self
            .draft
            .toggle(self.gameflow_phase == GameflowPhase::ChampSelect);
        if matches!(toggled, SandboxToggle::Ignored) {
            return;
        }
        if matches!(toggled, SandboxToggle::NeedsSample) {
            self.install_sample_draft();
        }
        self.queue_relevant_matchups();
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn draft_choose(&mut self, champion_id: u32, lock: bool, cx: &mut Context<Self>) {
        if champion_id == 0 {
            return;
        }
        if self.draft_is_live() {
            self.queue_lcu_champion(champion_id, lock);
        } else {
            if !self.draft.is_sandbox() {
                self.install_sample_draft();
            }
            let role = self
                .draft_role_override
                .filter(|role| is_draft_lane(*role))
                .unwrap_or(self.draft.sandbox_state().local_role);
            self.draft
                .edit_sandbox(|state| apply_sandbox_champion(state, champion_id, role, lock));
            if lock {
                self.draft_question = Some(DraftQuestion::Build);
                self.ensure_draft_build();
            }
            self.queue_relevant_matchups();
            self.prefetch_draft_icons();
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn cycle_enemy_lane(&mut self, champion_id: u32, current: Role, cx: &mut Context<Self>) {
        if champion_id == 0 {
            return;
        }
        let current = self
            .enemy_lane_overrides
            .get(&champion_id)
            .copied()
            .unwrap_or(current);
        self.enemy_lane_overrides
            .insert(champion_id, next_lane(current));
        self.queue_relevant_matchups();
        self.finish(Change::Desktop, cx);
    }

    pub fn move_draft_seat(
        &mut self,
        enemy_side: bool,
        from_role: Role,
        to_role: Role,
        cx: &mut Context<Self>,
    ) {
        if from_role == to_role {
            return;
        }
        let Some(analysis) = self.current_draft_analysis() else {
            return;
        };
        let seats = if enemy_side {
            &analysis.enemies.seats
        } else {
            &analysis.allies.seats
        };
        let Some(src_seat) = seats.iter().find(|seat| seat.role == from_role) else {
            return;
        };
        let Some(dst_seat) = seats.iter().find(|seat| seat.role == to_role) else {
            return;
        };
        if src_seat.champion_id == 0 {
            return;
        }
        let src_id = src_seat.champion_id;
        let dst_id = dst_seat.champion_id;
        let src_local = src_seat.is_local;
        let dst_local = dst_seat.is_local;
        let overrides = if enemy_side {
            &mut self.enemy_lane_overrides
        } else {
            &mut self.ally_lane_overrides
        };
        overrides.insert(src_id, to_role);
        if dst_id != 0 {
            overrides.insert(dst_id, from_role);
        }
        if !enemy_side {
            if src_local {
                self.draft_role_override = Some(to_role);
            } else if dst_local {
                self.draft_role_override = Some(from_role);
            }
        }
        self.queue_relevant_matchups();
        self.prefetch_draft_icons();
        self.finish(Change::Desktop, cx);
    }

    pub fn swap_aram_bench(&mut self, champion_id: u32, cx: &mut Context<Self>) {
        if champion_id == 0 {
            return;
        }
        if self.draft_is_live() {
            self.queue_bench_swap(champion_id);
        } else {
            if !self.draft.is_sandbox() {
                self.install_sample_draft();
            }
            self.draft
                .edit_sandbox(|state| apply_sandbox_bench_swap(state, champion_id));
            self.draft_question = Some(DraftQuestion::Build);
            self.ensure_draft_build();
            self.prefetch_draft_icons();
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn draft_is_live(&self) -> bool {
        self.draft
            .draft_is_live(self.gameflow_phase == GameflowPhase::ChampSelect)
    }

    pub fn draft_board(&self) -> Option<&ChampSelectState> {
        self.draft
            .board(self.gameflow_phase == GameflowPhase::ChampSelect)
    }

    pub fn draft_question_now(&self) -> DraftQuestion {
        if let Some(question) = self.draft_question {
            return question;
        }
        match self
            .draft_board()
            .map(draft_stage)
            .unwrap_or(yumyum_core::DraftStage::Idle)
        {
            yumyum_core::DraftStage::Ban => DraftQuestion::Ban,
            yumyum_core::DraftStage::Locked => DraftQuestion::Build,
            _ => DraftQuestion::Pick,
        }
    }

    pub fn current_draft_analysis(&self) -> Option<yumyum_core::DraftAnalysis> {
        let state = self.draft_board()?;
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        let matchups = self.draft_matchups.ready_values();
        let personal = self
            .profile
            .data()
            .map(|profile| profile.champion_pool.clone())
            .unwrap_or_default();
        let question = self.draft_question_now();
        let owned = self
            .roster
            .owned()
            .filter(|_| self.draft_is_live() && question == DraftQuestion::Pick);
        Some(yumyum_core::analyze_draft(&yumyum_core::DraftInput {
            state,
            catalog: &catalog,
            meta: self.draft_meta.data(),
            matchups: &matchups,
            mastery: self.roster.mastery(),
            personal: &personal,
            owned,
            champion_pool: &self.config.draft_champion_pool,
            ban_list: &self.config.draft_ban_list,
            min_mastery: self.config.draft_min_mastery,
            off_meta: self.draft_off_meta,
            pool_only: self.draft_pool_only,
            search: &self.draft_search,
            question,
            role_override: self.draft_role_override,
            enemy_lane_overrides: &self.enemy_lane_overrides,
            ally_lane_overrides: &self.ally_lane_overrides,
            show_hover_picks: self.config.draft_show_hover_picks,
            matrix: self.matrix.index(),
        }))
    }

    pub fn prefetch_profile_icons(&self) {
        let Some(profile) = self.profile.data() else {
            return;
        };
        let mut keys = Vec::new();
        keys.push(IconKey::Profile(profile.profile_icon_id));

        for rank in &profile.ranks {
            keys.push(IconKey::rank(&rank.tier));
        }
        for tier in [
            "iron",
            "bronze",
            "silver",
            "gold",
            "platinum",
            "emerald",
            "diamond",
            "master",
            "grandmaster",
            "challenger",
            "unranked",
        ] {
            keys.push(IconKey::rank(tier));
        }

        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        for entry in &profile.champion_pool {
            if let Some(key) =
                resolve_champion_key(&catalog, entry.champion_id, &entry.champion_name)
            {
                keys.push(IconKey::Champion(key));
            }
        }
        for summary in &profile.recent_matches {
            if let Some(key) =
                resolve_champion_key(&catalog, summary.champion_id, &summary.champion_name)
            {
                keys.push(IconKey::Champion(key));
            }
            for &item_id in &summary.items {
                if item_id > 0 {
                    keys.push(IconKey::Item(item_id));
                }
            }
            if summary.trinket_id > 0 {
                keys.push(IconKey::Item(summary.trinket_id));
            }
            for spell_id in summary.summoner_spells {
                if spell_id > 0 {
                    keys.push(IconKey::Spell(spell_id));
                }
            }
            if summary.keystone_id > 0 {
                keys.push(IconKey::Rune(summary.keystone_id));
            }
            if summary.sub_style_id > 0 {
                keys.push(IconKey::Rune(summary.sub_style_id));
            }
            for participant in &summary.participants {
                if let Some(key) = resolve_champion_key(
                    &catalog,
                    participant.champion_id,
                    &participant.champion_name,
                ) {
                    keys.push(IconKey::Champion(key));
                }
            }
        }
        drop(catalog);

        self.icons
            .ensure_batch(keys, &self.ddragon_patch, &self.rt, self.ui_tx.clone());
    }

    pub fn prefetch_match_detail_icons(&self, detail: &MatchDetail) {
        let mut keys = Vec::new();
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        for player in &detail.players {
            if let Some(key) =
                resolve_champion_key(&catalog, player.champion_id, &player.champion_name)
            {
                keys.push(IconKey::Champion(key));
            }
            for &item_id in &player.items {
                if item_id > 0 {
                    keys.push(IconKey::Item(item_id));
                }
            }
            if player.trinket_id > 0 {
                keys.push(IconKey::Item(player.trinket_id));
            }
            if player.role_bound_item > 0 {
                keys.push(IconKey::Item(player.role_bound_item));
            }
            for spell_id in player.summoner_spells {
                if spell_id > 0 {
                    keys.push(IconKey::Spell(spell_id));
                }
            }
            if player.keystone_id > 0 {
                keys.push(IconKey::Rune(player.keystone_id));
            }
            if player.sub_style_id > 0 {
                keys.push(IconKey::Rune(player.sub_style_id));
            }
            if let Some(tier) = player.rank_tier.as_deref() {
                keys.push(IconKey::rank(tier));
            }
        }
        drop(catalog);

        if detail.primary_style > 0 {
            keys.push(IconKey::Rune(detail.primary_style));
        }
        if detail.sub_style > 0 {
            keys.push(IconKey::Rune(detail.sub_style));
        }
        for &rune_id in &detail.runes {
            if rune_id > 0 {
                keys.push(IconKey::Rune(rune_id));
            }
        }
        for &shard_id in &detail.stat_shards {
            if shard_id > 0 {
                keys.push(IconKey::Rune(shard_id));
            }
        }

        self.icons
            .ensure_batch(keys, &self.ddragon_patch, &self.rt, self.ui_tx.clone());
    }

    fn repair_profile_champion_names(&mut self) {
        let Some(profile) = self.profile.data_mut() else {
            return;
        };
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        for entry in &mut profile.champion_pool {
            if entry.champion_id != 0 && entry.champion_name == "Unknown" {
                let name = catalog.name(entry.champion_id);
                if name != "Unknown" {
                    entry.champion_name = name.to_string();
                }
            }
        }
        for summary in &mut profile.recent_matches {
            if summary.champion_id != 0 && summary.champion_name == "Unknown" {
                let name = catalog.name(summary.champion_id);
                if name != "Unknown" {
                    summary.champion_name = name.to_string();
                }
            }
            for participant in &mut summary.participants {
                if participant.champion_id != 0 && participant.champion_name == "Unknown" {
                    let name = catalog.name(participant.champion_id);
                    if name != "Unknown" {
                        participant.champion_name = name.to_string();
                    }
                }
            }
        }
    }

    pub fn champion_name(&self, id: u32) -> String {
        self.champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .name(id)
            .to_string()
    }

    #[allow(dead_code)]
    pub fn find_champion_id(&self, query: &str) -> Option<u32> {
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(id) = catalog.find_id_by_name(query) {
            return Some(id);
        }
        let needle = query.trim().to_ascii_lowercase();
        if needle.len() < 2 {
            return None;
        }
        let mut hits = catalog.by_id.values().filter(|champion| {
            champion.name.to_ascii_lowercase().contains(&needle)
                || champion.key.to_ascii_lowercase().contains(&needle)
        });
        let first = hits.next()?;
        if hits.next().is_some() {
            None
        } else {
            Some(first.id)
        }
    }

    #[allow(dead_code)]
    pub fn champion_choices(&self, query: &str) -> Vec<(u32, String)> {
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return POPULAR_CHAMPIONS
                .iter()
                .filter_map(|name| {
                    catalog
                        .find_id_by_name(name)
                        .map(|id| (id, catalog.name(id).to_string()))
                })
                .collect();
        }
        let mut hits: Vec<(u32, String)> = catalog
            .by_id
            .values()
            .filter(|champion| {
                champion.name.to_ascii_lowercase().contains(&needle)
                    || champion.key.to_ascii_lowercase().contains(&needle)
            })
            .map(|champion| (champion.id, champion.name.clone()))
            .collect();
        hits.sort_by(|left, right| left.1.cmp(&right.1));
        hits.truncate(16);
        hits
    }

    pub fn item_label(&self, id: u32) -> String {
        if let Ok(catalog) = self.item_catalog.try_read() {
            let label = format_item(&catalog, id);
            if !label.starts_with("Item ") && label != "Unknown Item" {
                return label;
            }
        }
        if self.live.using_preview_samples() || self.live.preview_overlay() {
            let label = format_item(&preview_item_catalog(), id);
            if label != "Unknown Item" {
                return label;
            }
        }
        format!("Item {id}")
    }

    fn install_post_game(&mut self, mut summary: PostGameSummary) -> Change {
        let same_game = self.post_game.same_live_game(summary.game_id);
        let previous_lp = same_game.then(|| self.post_game.live_lp()).flatten();
        let previous_rank = same_game
            .then(|| self.post_game.live_rank().cloned())
            .flatten();
        self.fill_post_game(&mut summary);
        summary.lp = PostGameLpState::for_match(
            summary.queue.is_ranked(),
            summary.is_remake,
            self.last_lp_delta,
        );
        if let Some(previous) = previous_lp {
            summary.lp = summary.lp.preserve_from(previous);
        }
        if summary.local_rank.is_none() {
            summary.local_rank = previous_rank;
        }
        let in_match = matches!(
            self.gameflow_phase,
            GameflowPhase::ChampSelect
                | GameflowPhase::GameStart
                | GameflowPhase::InProgress
                | GameflowPhase::Reconnect
        );
        let effect = self.auto_tab.on_post_game_installed(
            self.active_tab,
            self.config.post_game_auto_switch,
            in_match,
            same_game,
        );
        if let Some(tab) = effect.active_tab {
            self.active_tab = tab;
        }
        self.post_game.install_live(summary, effect.unseen);
        self.prefetch_post_game_icons();
        Change::Desktop
    }

    fn fill_post_game(&self, summary: &mut PostGameSummary) {
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        for team in &mut summary.teams {
            for player in &mut team.players {
                if player.champion_id != 0
                    && (player.champion_name.is_empty() || player.champion_name == "Unknown")
                {
                    let name = catalog.name(player.champion_id);
                    if name != "Unknown" {
                        player.champion_name = name.to_string();
                    }
                }
            }
        }
        drop(catalog);
        if summary.local_rank.is_none()
            && let Some(profile) = self.profile.data()
        {
            summary.local_rank = profile
                .ranks
                .iter()
                .find(|rank| rank.queue == summary.queue)
                .cloned();
        }
    }

    fn prefetch_post_game_icons(&self) {
        let Some(summary) = self.post_game.summary() else {
            return;
        };
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        let mut keys = Vec::new();
        for team in &summary.teams {
            for player in &team.players {
                if let Some(key) =
                    resolve_champion_key(&catalog, player.champion_id, &player.champion_name)
                {
                    keys.push(IconKey::Champion(key));
                }
                for item_id in player.items {
                    if item_id > 0 {
                        keys.push(IconKey::Item(item_id));
                    }
                }
                if player.trinket > 0 {
                    keys.push(IconKey::Item(player.trinket));
                }
            }
        }
        if let Some(rank) = summary.local_rank.as_ref() {
            keys.push(IconKey::rank(&rank.tier));
        }
        drop(catalog);
        self.icons
            .ensure_batch(keys, &self.ddragon_patch, &self.rt, self.ui_tx.clone());
    }

    /// Hint when the last game-start read found exclusive fullscreen.
    pub fn league_fullscreen_hint(&self) -> Option<&'static str> {
        self.league_window_watch().hint()
    }

    fn league_window_watch(&self) -> LeagueWindowModeWatch {
        LeagueWindowModeWatch {
            mode: self.league_window_mode,
            read_for_game: self.league_window_mode_read,
        }
    }

    fn set_league_window_watch(&mut self, watch: LeagueWindowModeWatch) {
        self.league_window_mode = watch.mode;
        self.league_window_mode_read = watch.read_for_game;
    }

    fn note_league_window_mode_gameflow(&mut self, phase: GameflowPhase, previous: GameflowPhase) {
        let (watch, queue) = self.league_window_watch().on_gameflow(phase, previous);
        self.set_league_window_watch(watch);
        if queue {
            self.spawn_league_window_mode_read();
        }
    }

    fn note_league_window_mode_live_update(&mut self) {
        let (watch, queue) = self.league_window_watch().on_live_update();
        self.set_league_window_watch(watch);
        if queue {
            self.spawn_league_window_mode_read();
        }
    }

    fn note_league_window_mode_live_ended(&mut self) {
        self.set_league_window_watch(self.league_window_watch().on_live_ended());
    }

    fn apply_league_window_mode_read(&mut self, mode: Option<LeagueWindowMode>) -> Change {
        let watch = self.league_window_watch().apply_read(mode);
        if watch.mode == self.league_window_mode {
            Change::Silent
        } else {
            self.set_league_window_watch(watch);
            Change::Desktop
        }
    }

    fn spawn_league_window_mode_read(&self) {
        let tx = self.ui_tx.clone();
        let _task = self.rt.spawn_blocking(move || {
            let mode = yumyum_riot::read_league_window_mode();
            let _ = tx.blocking_send(AppEvent::LeagueWindowModeRead(mode));
        });
    }

    fn apply_runtime(&mut self, event: AppRuntimeEvent) -> Change {
        match event {
            AppRuntimeEvent::LcuConnected(summoner) => {
                let riot_id = summoner.riot_id.clone();
                let fetch = self.profile.data().is_none() && !self.profile.is_loading();
                self.lcu.connect(summoner);
                if self.search_text.is_empty() {
                    self.search_text = riot_id.display();
                    self.search_region = riot_id.region;
                }
                if fetch {
                    self.queue_profile_fetch(riot_id);
                }
                Change::Desktop
            }
            AppRuntimeEvent::LcuDisconnected => {
                self.lcu.disconnect();
                Change::Desktop
            }
            AppRuntimeEvent::GameflowChanged {
                phase,
                queue,
                game_id,
            } => {
                let previous = self.gameflow_phase;
                self.gameflow_phase = phase;
                self.client_game = game_id;
                if queue != QueueType::Other(0) {
                    self.current_queue = queue;
                }
                if matches!(
                    phase,
                    GameflowPhase::ChampSelect
                        | GameflowPhase::GameStart
                        | GameflowPhase::InProgress
                ) && previous != phase
                {
                    self.last_lp_delta = None;
                }
                let supported = game_id == GameId::Lol && !queue.is_tft();
                if phase != GameflowPhase::ChampSelect {
                    self.draft.leave_live_session();
                    self.roster.reset_for_new_lobby();
                }
                if phase == GameflowPhase::ChampSelect && previous != GameflowPhase::ChampSelect {
                    self.draft_win_prob_for_match = None;
                }
                if matches!(phase, GameflowPhase::GameStart | GameflowPhase::InProgress)
                    && previous == GameflowPhase::ChampSelect
                {
                    self.draft_win_prob_for_match = self
                        .current_draft_analysis()
                        .map(|analysis| analysis.win_probability);
                }
                let effect = self.auto_tab.on_gameflow(GameflowTabs {
                    previous,
                    phase,
                    active_tab: self.active_tab,
                    draft_auto_switch: self.config.draft_auto_switch,
                    post_game_auto_switch: self.config.post_game_auto_switch,
                    supported,
                });
                if let Some(tab) = effect.active_tab {
                    self.active_tab = tab;
                }
                if effect.disarm_sandbox {
                    self.draft.disarm_sandbox();
                }
                if effect.queue_draft {
                    self.queue_draft_meta(false);
                    self.queue_draft_roster();
                }
                self.sync_live_phase(phase);
                self.note_league_window_mode_gameflow(phase, previous);
                Change::Overlay
            }
            AppRuntimeEvent::ChampSelectUpdated(champ_select) => {
                if champ_select.queue != QueueType::Other(0) {
                    self.current_queue = champ_select.queue;
                }
                if let Some(champion_id) = champ_select.local_champion_id {
                    self.manual_champion_id = Some(champion_id);
                    self.manual_champion_query = self.champion_name(champion_id);
                    self.manual_role = lane_or(champ_select.local_role, Role::Mid);
                    self.manual_opponent_id = champ_select.opponent_champion_id;
                    if let Some(opponent) = champ_select.opponent_champion_id {
                        let name = self.champion_name(opponent);
                        if name != "Unknown" {
                            self.manual_opponent_query = name;
                        }
                    }
                    let role = self.lane_role();
                    let opponent = champ_select.opponent_champion_id;
                    self.queue_build_fetch(champion_id, role, opponent);
                }
                let supported = self.client_game == GameId::Lol && !champ_select.queue.is_tft();
                if self.config.draft_auto_switch
                    && self.gameflow_phase == GameflowPhase::ChampSelect
                    && supported
                    && let Some(tab) = self.auto_tab.enter_draft(self.active_tab)
                {
                    self.active_tab = tab;
                    self.draft.disarm_sandbox();
                }
                if self.draft.live_session().is_none() {
                    self.clear_draft_lane_overrides();
                }
                self.draft.set_live(champ_select);
                self.queue_draft_meta(false);
                self.queue_draft_roster();
                self.queue_relevant_matchups();
                self.prefetch_draft_icons();
                Change::Overlay
            }
            AppRuntimeEvent::LiveGameUpdated { state, gold_diff } => {
                if self.live_board.demo.is_some() {
                    return Change::Silent;
                }
                self.note_league_window_mode_live_update();
                if self.live.using_preview_samples() {
                    self.builds.clear_builds();
                }
                self.absorb_lcd_roster(&state);
                self.live.apply_live_update(state, gold_diff);
                if let Some(game) = self.live.game_cloned() {
                    self.maybe_queue_live_build(&game);
                }
                self.recompute_build_progress();
                self.recompute_live_intel();
                Change::Overlay
            }
            AppRuntimeEvent::LiveGameEnded => {
                if self.live_board.demo.is_some() {
                    return Change::Silent;
                }
                self.note_league_window_mode_live_ended();
                match self.live.on_game_ended() {
                    LiveEnd::RestorePreview => self.install_preview_samples(),
                    LiveEnd::Cleared => {
                        self.build_progress = None;
                        self.scouting.clear_data();
                        self.draft_win_prob_for_match = None;
                    }
                }
                Change::Overlay
            }
            AppRuntimeEvent::PostGameReady(summary) => self.install_post_game(summary),
            AppRuntimeEvent::RankedLpNotification { delta } => {
                self.last_lp_delta = Some(delta);
                self.post_game.apply_lp_notification(delta);
                Change::Desktop
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::ToggleGoldDiff) => {
                self.gold_hotkey_on = !self.gold_hotkey_on;
                Change::Overlay
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::ToggleBuildOverlay) => {
                self.build_hotkey_on = !self.build_hotkey_on;
                Change::Overlay
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::ToggleMainWindow) => {
                self.main_toggle_generation = self.main_toggle_generation.wrapping_add(1);
                Change::Desktop
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::HoldTabDown) => {
                if self.tab_held {
                    Change::Silent
                } else {
                    self.tab_held = true;
                    Change::Overlay
                }
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::HoldTabUp) => {
                if !self.tab_held {
                    Change::Silent
                } else {
                    self.tab_held = false;
                    Change::Overlay
                }
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::LiveOverlayDown) => {
                match self.config.live_overlay_mode {
                    yumyum_core::LiveOverlayMode::Hold => self.live_board.overlay_held = true,
                    yumyum_core::LiveOverlayMode::Toggle => {
                        self.live_board.overlay_toggled = !self.live_board.overlay_toggled;
                    }
                    yumyum_core::LiveOverlayMode::Never => {}
                }
                Change::Overlay
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::LiveOverlayUp) => {
                self.live_board.overlay_held = false;
                Change::Overlay
            }
            AppRuntimeEvent::HotkeyTriggered(AppHotkey::ToggleLiveOverlay) => {
                self.live_board.overlay_toggled = !self.live_board.overlay_toggled;
                Change::Overlay
            }
            AppRuntimeEvent::LeagueWindowChanged(rect) => {
                if self.league_window_rect == rect {
                    Change::Silent
                } else {
                    self.league_window_rect = rect;
                    if rect.is_none_or(|r| !r.is_foreground) {
                        self.tab_held = false;
                    }
                    Change::Overlay
                }
            }
        }
    }

    fn apply_profile(
        &mut self,
        request: u64,
        result: std::result::Result<ProfileBundle, String>,
    ) -> Change {
        if !self.profile.is_current(request) {
            return Change::Silent;
        }
        match result {
            Ok(bundle) => {
                self.search_text = bundle.profile.riot_id.display();
                self.search_region = bundle.profile.riot_id.region;
                self.config.last_riot_name = Some(bundle.profile.riot_id.game_name.clone());
                self.config.last_riot_tag = Some(bundle.profile.riot_id.tag_line.clone());
                self.config.default_region = bundle.profile.riot_id.region;
                self.profile.set_ready(bundle.profile);
                self.lp_history = bundle.lp_history;
                self.recent_searches = bundle.recent;
                self.profile_champion_filter = None;
                self.expanded_match_id = None;
                self.match_details.clear();
                self.match_detail.reset();
                self.repair_profile_champion_names();
                self.prefetch_profile_icons();
                self.queue_background_roster_hydration();
                if let Err(err) = self.persist_config() {
                    self.settings_status = Some(format!("Couldn't save settings: {err}"));
                }
                Change::Desktop
            }
            Err(err) => {
                self.profile.fail(err);
                Change::Desktop
            }
        }
    }

    /// Hydrates full 10-player rosters in the background for recent matches that only
    /// returned the target player (e.g. OP.GG's `lol_list_summoner_matches`).
    fn queue_background_roster_hydration(&self) {
        let Some(profile) = self.profile.data() else {
            return;
        };
        if profile.game_id != GameId::Lol {
            return;
        }
        let riot_id = profile.riot_id.clone();
        let jobs: Vec<(String, String)> = profile
            .recent_matches
            .iter()
            .filter(|m| m.participants.len() < 10)
            .take(10)
            .filter_map(|m| {
                let created_at = if !m.version.trim().is_empty() {
                    m.version.clone()
                } else if m.creation_epoch_ms > 0 {
                    m.creation_epoch_ms.to_string()
                } else {
                    return None;
                };
                Some((m.match_id.clone(), created_at))
            })
            .collect();
        if jobs.is_empty() {
            return;
        }

        let provider = Arc::clone(&self.provider);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            for (match_id, created_at) in jobs {
                match provider
                    .fetch_match_detail(&riot_id, &match_id, &created_at)
                    .await
                {
                    Ok(detail) => {
                        if tx
                            .send(AppEvent::MatchDetailReady {
                                match_id,
                                result: Ok(detail),
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(err) => {
                        tracing::debug!(
                            error = %err,
                            match_id,
                            "background roster hydration skipped"
                        );
                    }
                }
            }
        });
    }

    fn apply_match_detail(
        &mut self,
        match_id: String,
        result: std::result::Result<MatchDetail, String>,
    ) -> Change {
        let report = self.expanded_match_id.as_deref() == Some(match_id.as_str());
        match result {
            Ok(mut detail) => {
                {
                    let catalog = self
                        .champ_catalog
                        .read()
                        .unwrap_or_else(|err| err.into_inner());
                    for player in &mut detail.players {
                        if player.champion_id != 0 && player.champion_name == "Unknown" {
                            let name = catalog.name(player.champion_id);
                            if name != "Unknown" {
                                player.champion_name = name.to_string();
                            }
                        }
                    }
                }
                // Backfill 10-player roster (and any missing trinket/role-bound item)
                // onto the collapsed match summary and persist to SQLite cache.
                let mut profile_updated = false;
                if let Some(profile) = self.profile.data_mut()
                    && let Some(summary) = profile
                        .recent_matches
                        .iter_mut()
                        .find(|m| m.match_id == match_id)
                {
                    if detail.players.len() > summary.participants.len() {
                        summary.participants = detail
                            .players
                            .iter()
                            .map(|pl| MatchParticipant {
                                riot_name: pl.riot_name.clone(),
                                tag_line: pl.tag_line.clone(),
                                champion_id: pl.champion_id,
                                champion_name: pl.champion_name.clone(),
                                team_id: pl.team_id,
                                role: pl.role,
                            })
                            .collect();
                        profile_updated = true;
                    }
                    if let Some(self_pl) = detail.players.iter().find(|pl| {
                        pl.riot_name
                            .eq_ignore_ascii_case(&profile.riot_id.game_name)
                            && (pl.tag_line.is_empty()
                                || pl.tag_line.eq_ignore_ascii_case(&profile.riot_id.tag_line))
                    }) {
                        if summary.trinket_id == 0 && self_pl.trinket_id > 0 {
                            summary.trinket_id = self_pl.trinket_id;
                            profile_updated = true;
                        }
                        if self_pl.role_bound_item > 0
                            && !summary.items.contains(&self_pl.role_bound_item)
                            && summary.items.len() < 6
                        {
                            summary.items.push(self_pl.role_bound_item);
                            profile_updated = true;
                        }
                    }
                }
                if profile_updated && let Some(profile) = self.profile.data() {
                    let _ = self.storage.upsert_profile(profile);
                }
                self.prefetch_match_detail_icons(&detail);
                self.match_detail.finish_ok(&match_id);
                self.match_details.insert(match_id, detail);
                Change::Desktop
            }
            Err(err) => {
                self.match_detail.finish_err(&match_id, err, report);
                Change::Desktop
            }
        }
    }

    fn apply_scouting(
        &mut self,
        request: u64,
        result: std::result::Result<Option<LiveGameScouting>, String>,
    ) -> Change {
        if !self.scouting.is_current(request) {
            return Change::Silent;
        }
        match result {
            Ok(Some(scouting)) => self.scouting.set_ready(scouting),
            Ok(None) => self.scouting.complete_absent(),
            Err(err) => self.scouting.fail(err),
        }
        Change::Desktop
    }

    fn apply_builds(
        &mut self,
        request: u64,
        result: std::result::Result<Vec<ChampionBuild>, String>,
    ) -> Change {
        if !self.builds.finish(request, result) {
            return Change::Silent;
        }
        if self.builds.error().is_none() {
            self.drop_stale_rune_edits();
            self.recompute_build_progress();
            self.recompute_live_intel();
            self.maybe_auto_import();
            self.prefetch_draft_icons();
            self.prefetch_builds_icons();
            Change::Overlay
        } else {
            Change::Desktop
        }
    }

    fn apply_import(&mut self, outcome: ImportOutcome) -> Change {
        if outcome.automatic && !outcome.ok {
            self.last_auto_import_key = None;
        }
        self.import_status = Some(outcome.message);
        Change::Desktop
    }

    fn apply_catalog(&mut self, patch: String, runes: RuneTreeCatalog) -> Change {
        let invalid = self
            .edited_runes
            .as_ref()
            .is_some_and(|(_, page)| !page.is_valid(&runes));
        self.rune_catalog = Arc::new(runes);
        if invalid {
            self.edited_runes = None;
        }
        self.provider.set_ddragon_patch(patch.clone());
        self.ddragon_patch = patch;
        self.icons.clear_failed();
        if self.active_tab == AppTab::Draft
            || self.draft.is_sandbox()
            || self.draft.live_session().is_some()
        {
            self.prefetch_draft_icons();
        }
        self.repair_profile_champion_names();
        if let Some((kind, mut summary)) = self.post_game.take_summary() {
            self.fill_post_game(&mut summary);
            self.post_game.restore(kind, summary);
            self.prefetch_post_game_icons();
        }
        self.prefetch_profile_icons();
        for detail in self.match_details.values() {
            self.prefetch_match_detail_icons(detail);
        }
        self.recompute_gold();
        self.recompute_build_progress();
        self.recompute_live_intel();
        if let Some(state) = self.live.game_cloned() {
            self.maybe_queue_live_build(&state);
        }
        if self.session_active() {
            Change::Overlay
        } else {
            Change::Desktop
        }
    }

    fn apply_update_checked(
        &mut self,
        request: u64,
        result: std::result::Result<UpdateOffer, String>,
    ) -> Change {
        if !self.update.finish_check(request, result) {
            return Change::Silent;
        }
        Change::Desktop
    }

    fn apply_update_downloaded(
        &mut self,
        request: u64,
        result: std::result::Result<PathBuf, String>,
    ) -> (Change, bool) {
        match self.update.finish_download(request, result) {
            DownloadOutcome::Stale => (Change::Silent, false),
            DownloadOutcome::Failed => (Change::Desktop, false),
            DownloadOutcome::ReadyToInstall { path, retry } => {
                match update::schedule_relaunch(&path) {
                    Ok(()) => (Change::Desktop, true),
                    Err(message) => {
                        self.update.fail_relaunch(message, retry);
                        (Change::Desktop, false)
                    }
                }
            }
        }
    }

    fn finish(&mut self, change: Change, cx: &mut Context<Self>) {
        if matches!(change, Change::Silent) {
            return;
        }
        self.refresh_overlay_flags();
        if matches!(change, Change::Overlay) {
            self.bump_overlay_repaint();
        }
        cx.notify();
    }

    fn queue_profile_fetch(&mut self, riot_id: RiotId) {
        let request = self.profile.begin();
        let provider = Arc::clone(&self.provider);
        let storage = self.storage.clone();
        let game = self.active_game;
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = fetch_profile_bundle(provider, storage, game, riot_id).await;
            let _ = tx.send(AppEvent::ProfileReady { request, result }).await;
        });
    }

    fn queue_scouting(&mut self, riot_id: RiotId) {
        let request = self.scouting.begin();
        let provider = Arc::clone(&self.provider);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = provider
                .fetch_live_scouting(&riot_id)
                .await
                .map_err(|err| err.to_string());
            let _ = tx.send(AppEvent::ScoutingReady { request, result }).await;
        });
    }

    pub fn fetch_live_scouting(&mut self, cx: &mut Context<Self>) {
        let target = self
            .lcu
            .summoner()
            .map(|summoner| summoner.riot_id.clone())
            .or_else(|| self.profile.data().map(|profile| profile.riot_id.clone()))
            .or_else(|| RiotId::parse(&self.search_text, self.search_region));
        let Some(riot_id) = target else {
            self.scouting
                .fail("Search a player or connect to the League client first.".to_string());
            self.finish(Change::Desktop, cx);
            return;
        };
        self.queue_scouting(riot_id);
        self.finish(Change::Desktop, cx);
    }

    fn apply_draft_meta(
        &mut self,
        request: u64,
        result: std::result::Result<DraftMetaTable, String>,
    ) -> Change {
        if !self.draft_meta.finish(request, result) {
            return Change::Silent;
        }
        if self.draft_meta.error().is_none() {
            self.prefetch_draft_icons();
        }
        Change::Desktop
    }

    fn apply_draft_matchup(
        &mut self,
        champion_id: u32,
        role: Role,
        result: std::result::Result<ChampionMatchupIntel, String>,
    ) -> Change {
        self.draft_matchups.finish((champion_id, role), result);
        Change::Desktop
    }

    fn apply_draft_roster(
        &mut self,
        request: u64,
        owned: std::result::Result<Vec<u32>, String>,
        mastery: std::result::Result<Vec<LocalMasteryEntry>, String>,
    ) -> Change {
        if !self.roster.finish(request, owned, mastery) {
            return Change::Silent;
        }
        self.prefetch_draft_icons();
        Change::Desktop
    }

    fn clear_draft_lane_overrides(&mut self) {
        self.enemy_lane_overrides.clear();
        self.ally_lane_overrides.clear();
    }

    fn install_sample_draft(&mut self) {
        let state = {
            let catalog = self
                .champ_catalog
                .read()
                .unwrap_or_else(|err| err.into_inner());
            sample_draft_state(&catalog)
        };
        self.draft.install_sandbox(state);
        self.clear_draft_lane_overrides();
        self.draft_role_override = Some(self.draft.sandbox_state().local_role);
        self.draft_question = None;
        self.queue_draft_meta(false);
        self.queue_relevant_matchups();
        self.ensure_draft_build();
        self.prefetch_draft_icons();
    }

    fn ensure_draft_build(&mut self) {
        let Some(board) = self.draft_board().cloned() else {
            return;
        };
        let Some(champion_id) = board.local_champion_id else {
            return;
        };
        let role = self
            .draft_role_override
            .filter(|role| is_draft_lane(*role))
            .unwrap_or(lane_or(board.local_role, Role::Mid));
        self.manual_champion_id = Some(champion_id);
        self.manual_role = role;
        self.manual_opponent_id = board.opponent_champion_id;
        self.queue_build_fetch(champion_id, role, board.opponent_champion_id);
    }

    fn queue_draft_meta(&mut self, force: bool) {
        let Some(request) = self.draft_meta.begin(force) else {
            return;
        };
        let provider = Arc::clone(&self.provider);
        let queue = self.build_queue();
        let rank = self.config.build_rank_bucket;
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = provider
                .fetch_draft_meta_for(queue, rank)
                .await
                .map_err(|err| err.to_string());
            let _ = tx.send(AppEvent::DraftMetaReady { request, result }).await;
        });
    }

    fn queue_draft_roster(&mut self) {
        if self.gameflow_phase != GameflowPhase::ChampSelect {
            return;
        }
        let Some(request) = self.roster.begin_if_needed() else {
            return;
        };
        let slot = Arc::clone(&self.lcu_slot);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let client = slot.read().await.clone();
            let Some(client) = client else {
                let _ = tx
                    .send(AppEvent::DraftRosterReady {
                        request,
                        owned: Err("League client is not connected.".into()),
                        mastery: Err("League client is not connected.".into()),
                    })
                    .await;
                return;
            };
            let owned = client
                .fetch_owned_champion_ids()
                .await
                .map_err(|err| err.to_string());
            let mastery = client
                .fetch_local_champion_mastery()
                .await
                .map_err(|err| err.to_string());
            let _ = tx
                .send(AppEvent::DraftRosterReady {
                    request,
                    owned,
                    mastery,
                })
                .await;
        });
    }

    fn queue_relevant_matchups(&mut self) {
        let Some(board) = self.draft_board().cloned() else {
            return;
        };
        let targets = draft_matchup_targets(
            &board,
            self.draft_role_override,
            &self.ally_lane_overrides,
            &self.enemy_lane_overrides,
            self.config.draft_show_hover_picks,
        );
        for (champion_id, role) in targets {
            self.queue_matchup(champion_id, role);
        }
    }

    fn queue_matchup(&mut self, champion_id: u32, role: Role) {
        let key = (champion_id, role);
        if !self.draft_matchups.try_begin(key) {
            return;
        }
        let provider = Arc::clone(&self.provider);
        let queue = self.build_queue();
        let rank = self.config.build_rank_bucket;
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = provider
                .fetch_draft_matchup_intel(champion_id, role, queue, rank)
                .await
                .map_err(|err| err.to_string());
            let _ = tx
                .send(AppEvent::DraftMatchupReady {
                    champion_id,
                    role,
                    result,
                })
                .await;
        });
    }

    fn queue_lcu_champion(&mut self, champion_id: u32, lock: bool) {
        let Some(action_id) = self
            .draft
            .live_session()
            .and_then(|state| state.local_action.as_ref())
            .map(|action| action.id)
        else {
            self.draft_status = Some("No champ-select action is in progress.".into());
            return;
        };
        let slot = Arc::clone(&self.lcu_slot);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let message = match slot.read().await.clone() {
                Some(client) => match client
                    .hover_or_lock_action(action_id, champion_id, lock)
                    .await
                {
                    Ok(()) if lock => "Locked into League.".to_string(),
                    Ok(()) => "Hovered in League.".to_string(),
                    Err(err) => format!("Champ select action failed: {err}"),
                },
                None => "League client is not connected.".to_string(),
            };
            let _ = tx.send(AppEvent::DraftActionReady(message)).await;
        });
    }

    fn queue_bench_swap(&mut self, champion_id: u32) {
        let slot = Arc::clone(&self.lcu_slot);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let message = match slot.read().await.clone() {
                Some(client) => match client.swap_bench_champion(champion_id).await {
                    Ok(()) => "Swapped the ARAM bench champion.".to_string(),
                    Err(err) => format!("Bench swap failed: {err}"),
                },
                None => "League client is not connected.".to_string(),
            };
            let _ = tx.send(AppEvent::DraftActionReady(message)).await;
        });
    }

    fn prefetch_draft_icons(&self) {
        let Some(analysis) = self.current_draft_analysis() else {
            return;
        };
        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        let mut keys = Vec::new();
        let mut push_champion = |id: u32, loading: bool| {
            if id == 0 {
                return;
            }
            if let Some(key) = resolve_champion_key(&catalog, id, "") {
                if loading {
                    keys.push(IconKey::Champion(key.clone()));
                    keys.push(IconKey::ChampionLoading(key));
                } else {
                    keys.push(IconKey::Champion(key));
                }
            }
        };
        for seat in analysis
            .allies
            .seats
            .iter()
            .chain(analysis.enemies.seats.iter())
        {
            push_champion(seat.champion_id, true);
        }
        for id in analysis
            .allies
            .bans
            .iter()
            .chain(analysis.enemies.bans.iter())
        {
            push_champion(*id, false);
        }
        for suggestion in analysis.suggestions.iter().take(12) {
            push_champion(suggestion.champion_id, true);
        }
        if let Some(board) = self.draft_board() {
            for id in &board.bench {
                push_champion(*id, true);
            }
        }
        if let Some(build) = self.builds.selected() {
            for id in build
                .starting_items
                .iter()
                .chain(build.core_items.iter())
                .copied()
                .chain(build.fourth_options.iter().map(|option| option.item_id))
                .chain(build.fifth_options.iter().map(|option| option.item_id))
            {
                if id > 0 {
                    keys.push(IconKey::Item(id));
                }
            }
            for spell in build.summoner_spells {
                if spell > 0 {
                    keys.push(IconKey::Spell(spell));
                }
            }
            for rune in build
                .perk_ids
                .iter()
                .copied()
                .chain(build.stat_shards.iter().copied())
            {
                if rune > 0 {
                    keys.push(IconKey::Rune(rune));
                }
            }
            keys.extend(crate::ui::rune_matrix::matrix_icon_keys(
                build,
                &self.rune_catalog,
            ));
        }
        drop(catalog);
        self.icons
            .ensure_batch(keys, &self.ddragon_patch, &self.rt, self.ui_tx.clone());
    }

    fn queue_build_fetch(&mut self, champion_id: u32, role: Role, opponent: Option<u32>) {
        let (queue, rank_bucket) = if self.active_tab == AppTab::Builds {
            (
                self.tier_list_filter.queue,
                self.tier_list_filter.rank_bucket.to_u8(),
            )
        } else {
            (self.build_queue(), self.config.build_rank_bucket)
        };
        self.queue_build_fetch_for(champion_id, role, queue, opponent, rank_bucket);
    }

    fn queue_build_fetch_for(
        &mut self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        opponent: Option<u32>,
        rank_bucket: u8,
    ) {
        let request = self.builds.begin();
        let provider = Arc::clone(&self.provider);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = provider
                .fetch_builds(champion_id, role, queue, opponent, rank_bucket)
                .await
                .map_err(|err| err.to_string());
            let _ = tx.send(AppEvent::BuildsReady { request, result }).await;
        });
    }

    fn queue_filtered_build(&mut self, champion_id: u32, role: Role, opponent: Option<u32>) {
        let queue = self.tier_list_filter.queue;
        let rank_bucket = self.tier_list_filter.rank_bucket.to_u8();
        self.queue_build_fetch_for(champion_id, role, queue, opponent, rank_bucket);
    }

    fn ensure_tier_list_meta(&mut self, force: bool) {
        self.tier_list_history = self.storage.list_recent_draft_meta(3).unwrap_or_default();
        let Some(request) = self.tier_list.begin_if_needed(force) else {
            return;
        };
        let queue = self.tier_list_filter.queue;
        let rank = self.tier_list_filter.rank_bucket;
        let region = self.tier_list_filter.region.opgg_region();
        let provider = Arc::clone(&self.provider);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = provider
                .fetch_draft_meta_scoped(queue, rank.to_u8(), region)
                .await
                .map_err(|err| err.to_string());
            let _ = tx
                .send(AppEvent::TierListMetaReady {
                    request,
                    queue,
                    rank,
                    result,
                })
                .await;
        });
    }

    fn apply_tier_list_meta(
        &mut self,
        request: u64,
        queue: QueueType,
        rank: RankBucket,
        result: std::result::Result<DraftMetaTable, String>,
    ) -> Change {
        if !self.tier_list.is_current(request) {
            return Change::Silent;
        }
        if self.tier_list_filter.queue != queue || self.tier_list_filter.rank_bucket != rank {
            self.tier_list.abandon();
            return Change::Desktop;
        }
        if self.tier_list.finish(request, result) && self.tier_list.error().is_none() {
            self.tier_list_history = self.storage.list_recent_draft_meta(3).unwrap_or_default();
            self.prefetch_builds_icons();
        }
        Change::Desktop
    }

    fn queue_builds_matchup(&mut self, champion_id: u32, role: Role) {
        self.builds_matchup.clear_data();
        let request = self.builds_matchup.begin();
        let provider = Arc::clone(&self.provider);
        let queue = self.tier_list_filter.queue;
        let rank = self.tier_list_filter.rank_bucket.to_u8();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = provider
                .fetch_draft_matchup_intel(champion_id, role, queue, rank)
                .await
                .map_err(|err| err.to_string());
            let _ = tx
                .send(AppEvent::BuildsMatchupReady {
                    request,
                    champion_id,
                    role,
                    result,
                })
                .await;
        });
    }

    fn apply_builds_matchup(
        &mut self,
        request: u64,
        champion_id: u32,
        role: Role,
        result: std::result::Result<ChampionMatchupIntel, String>,
    ) -> Change {
        if !self.builds_matchup.is_current(request) {
            return Change::Silent;
        }
        if self.builds_selected_champion != Some((champion_id, role)) {
            self.builds_matchup.abandon();
            return Change::Desktop;
        }
        if self.builds_matchup.finish(request, result) && self.builds_matchup.error().is_none() {
            self.prefetch_builds_icons();
        }
        Change::Desktop
    }

    fn prefetch_builds_icons(&self) {
        fn push(
            keys: &mut Vec<IconKey>,
            catalog: &ChampionCatalog,
            id: u32,
            name: &str,
            loading: bool,
        ) {
            if id == 0 {
                return;
            }
            let Some(key) = resolve_champion_key(catalog, id, name) else {
                return;
            };
            if loading {
                keys.push(IconKey::Champion(key.clone()));
                keys.push(IconKey::ChampionLoading(key));
            } else {
                keys.push(IconKey::Champion(key));
            }
        }

        let catalog = self
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        let mut keys = Vec::new();
        if let Some(table) = self.tier_list.data() {
            let mut seen = FxHashSet::default();
            for row in &table.lanes {
                if seen.insert(row.champion_id) {
                    push(
                        &mut keys,
                        &catalog,
                        row.champion_id,
                        &row.champion_name,
                        false,
                    );
                }
            }
            let entries = build_tier_list(table, &self.tier_list_history, &self.tier_list_filter);
            let spotlight: Vec<_> = if entries.iter().any(|entry| entry.grade == TierGrade::Z) {
                entries
                    .iter()
                    .filter(|entry| entry.grade == TierGrade::Z)
                    .take(4)
                    .collect()
            } else {
                entries.iter().take(4).collect()
            };
            for entry in spotlight {
                push(
                    &mut keys,
                    &catalog,
                    entry.champion_id,
                    &entry.champion_name,
                    true,
                );
            }
        }
        if let Some((id, _)) = self.builds_selected_champion {
            let name = catalog.name(id).to_string();
            push(&mut keys, &catalog, id, &name, true);
        }
        if let Some(id) = self.manual_opponent_id {
            let name = catalog.name(id).to_string();
            push(&mut keys, &catalog, id, &name, false);
        }
        if self.gameflow_phase == GameflowPhase::ChampSelect
            && let Some(select) = self.draft.live_session()
        {
            if let Some(id) = select.local_champion_id {
                let name = catalog.name(id).to_string();
                push(&mut keys, &catalog, id, &name, true);
            }
            if let Some(id) = select.opponent_champion_id {
                let name = catalog.name(id).to_string();
                push(&mut keys, &catalog, id, &name, false);
            }
        }
        if let Some(build) = self.builds.selected() {
            for id in build
                .starting_items
                .iter()
                .copied()
                .chain(build.core_items.iter().copied())
                .chain(build.fourth_options.iter().map(|option| option.item_id))
                .chain(build.fifth_options.iter().map(|option| option.item_id))
                .chain(build.sixth_options.iter().map(|option| option.item_id))
            {
                if id > 0 {
                    keys.push(IconKey::Item(id));
                }
            }
            for spell in build.summoner_spells {
                if spell > 0 {
                    keys.push(IconKey::Spell(spell));
                }
            }
            for rune in [build.primary_style_id, build.sub_style_id]
                .into_iter()
                .chain(build.perk_ids.iter().copied())
                .chain(build.stat_shards.iter().copied())
            {
                if rune > 0 {
                    keys.push(IconKey::Rune(rune));
                }
            }
            keys.extend(crate::ui::rune_matrix::matrix_icon_keys(
                build,
                &self.rune_catalog,
            ));
        }
        if let Some(intel) = self.builds_matchup.data() {
            let mut strong: Vec<_> = intel.strong_counters.iter().collect();
            strong.sort_by(|left, right| right.my_win_rate.total_cmp(&left.my_win_rate));
            let mut tough: Vec<_> = intel.weak_counters.iter().collect();
            tough.sort_by(|left, right| left.my_win_rate.total_cmp(&right.my_win_rate));
            for row in strong.into_iter().take(5).chain(tough.into_iter().take(5)) {
                push(
                    &mut keys,
                    &catalog,
                    row.champion_id,
                    &row.champion_name,
                    true,
                );
            }
            for row in intel.weak_counters.iter().chain(&intel.strong_counters) {
                push(
                    &mut keys,
                    &catalog,
                    row.champion_id,
                    &row.champion_name,
                    false,
                );
            }
            for row in &intel.synergies {
                push(
                    &mut keys,
                    &catalog,
                    row.champion_id,
                    &row.champion_name,
                    false,
                );
            }
        }
        drop(catalog);
        self.icons
            .ensure_batch(keys, &self.ddragon_patch, &self.rt, self.ui_tx.clone());
    }

    fn queue_import(&mut self, request: ImportRequest, build: ChampionBuild) {
        self.import_status = Some("Importing into the League client...".into());
        let slot = Arc::clone(&self.lcu_slot);
        let flash_on_f = self.config.flash_on_f;
        let swap_other = self.config.swap_other_spells;
        let level = self
            .lcu
            .summoner()
            .map(|summoner| summoner.summoner_level)
            .unwrap_or(30);
        let account = self.lcu.summoner().map(|summoner| summoner.account_id);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let outcome =
                run_import(slot, build, request, level, account, flash_on_f, swap_other).await;
            let _ = tx.send(AppEvent::ImportReady(outcome)).await;
        });
    }

    fn maybe_auto_import(&mut self) {
        if self.gameflow_phase != GameflowPhase::ChampSelect {
            return;
        }
        let request = ImportRequest {
            runes: self.config.auto_import_runes,
            items: self.config.auto_import_items,
            spells: self.config.auto_import_spells,
            automatic: true,
        };
        if !request.runes && !request.items && !request.spells {
            return;
        }
        let Some(base) = self.builds.selected() else {
            return;
        };
        let key = base.import_key();
        if self.last_auto_import_key.as_deref() == Some(key.as_str()) {
            return;
        }
        let Some(build) = self.effective_selected_build() else {
            return;
        };
        self.last_auto_import_key = Some(key);
        self.queue_import(request, build);
    }

    fn mutate_lane_swaps(&self, index: usize) -> Vec<(usize, usize)> {
        let next = (index + 1) % 5;
        if let Ok(mut guard) = self.lane_swaps.try_write() {
            toggle_pair(&mut guard, index, next);
            return guard.clone();
        }
        let mut pairs = self
            .lane_swaps
            .try_read()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        toggle_pair(&mut pairs, index, next);
        let lock = Arc::clone(&self.lane_swaps);
        let send = pairs.clone();
        self.rt.spawn(async move {
            *lock.write().await = send;
        });
        pairs
    }

    fn recompute_gold(&mut self) {
        let swaps = self
            .lane_swaps
            .try_read()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        self.recompute_gold_with(&swaps);
    }

    fn recompute_gold_with(&mut self, swaps: &[(usize, usize)]) {
        let Some(state) = self.live.game_cloned() else {
            return;
        };
        let snapshot = self.with_catalog(|catalog| compute_gold_diff(&state, catalog, swaps));
        if let Some(Some(snapshot)) = snapshot {
            self.live.set_gold_diff(snapshot);
        }
    }

    fn recompute_build_progress(&mut self) {
        let Some(build) = self.builds.selected().cloned() else {
            if !self.live.using_preview_samples() {
                self.build_progress = None;
            }
            return;
        };
        let Some(live) = self.live.game_cloned() else {
            return;
        };
        let owned = owned_item_ids(&live);
        let gold = live.active_player_current_gold;
        self.build_progress =
            self.with_catalog(|catalog| compute_build_progress(&build, &owned, gold, catalog));
    }

    fn with_catalog<T>(&self, compute: impl FnOnce(&ItemCatalog) -> T) -> Option<T> {
        if let Ok(catalog) = self.item_catalog.try_read() {
            if (self.live.using_preview_samples() || self.live.preview_overlay())
                && catalog.total_gold(3031) == 0
            {
                return Some(compute(&preview_item_catalog()));
            }
            return Some(compute(&catalog));
        }
        if self.live.using_preview_samples() || self.live.preview_overlay() {
            Some(compute(&preview_item_catalog()))
        } else {
            None
        }
    }

    fn refresh_overlay_flags(&mut self) {
        let preview = self.live.preview_overlay();
        let in_foreground = preview || self.league_is_foreground();
        let effective_tab = self.tab_held || preview;
        let session = self.session_active() && in_foreground;
        self.gold_overlay_visible = overlay_should_show(
            self.config.overlays_enabled,
            self.config.gold_diff_enabled,
            self.config.gold_diff_mode,
            self.gold_hotkey_on,
            effective_tab,
            session,
        );
        self.build_overlay_visible = overlay_should_show(
            self.config.overlays_enabled,
            self.config.build_overlay_enabled,
            self.config.build_overlay_mode,
            self.build_hotkey_on,
            effective_tab,
            session,
        );
        let gate = |feature_enabled, mode| OverlayGate {
            overlays_enabled: self.config.overlays_enabled,
            feature_enabled,
            mode,
            tab_held: self.tab_held,
            session_active: session,
            preview,
        };
        self.benchmark_overlay_visible = gate(
            self.config.show_live_benchmark_overlay,
            self.config.benchmark_overlay_mode,
        )
        .visible();
        let level_up = self
            .live
            .skill_trinket()
            .is_some_and(|advice| advice.level_up_now);
        self.skill_overlay_visible = gate(
            self.config.skill_overlay_enabled,
            self.config.skill_overlay_mode,
        )
        .skill(level_up);
        let has_trinket = self
            .live
            .skill_trinket()
            .is_some_and(|advice| advice.trinket.is_some());
        self.trinket_overlay_visible = gate(
            self.config.trinket_overlay_enabled,
            self.config.trinket_overlay_mode,
        )
        .trinket(has_trinket);
    }

    fn bump_overlay_repaint(&mut self) {
        if self.gold_overlay_visible
            || self.build_overlay_visible
            || self.benchmark_overlay_visible
            || self.skill_overlay_visible
            || self.trinket_overlay_visible
            || self.live_overlay_should_show()
        {
            self.overlay_repaint_count = self.overlay_repaint_count.saturating_add(1);
        }
    }

    fn session_active(&self) -> bool {
        self.live.preview_overlay() || self.gameflow_phase.is_in_game() || self.live.has_game()
    }

    fn overlay_anchor(&self) -> Option<LeagueWindowRect> {
        if self.live_board.demo == Some(crate::live_demo::LiveDemoKind::Overlay) {
            return Some(LeagueWindowRect {
                left: 80,
                top: 40,
                width: 1920,
                height: 1080,
                is_foreground: true,
            });
        }
        if let Some(rect) = self.league_window_rect {
            return Some(rect);
        }
        if self.live.preview_overlay() || self.live.using_preview_samples() {
            return Some(LeagueWindowRect {
                left: 80,
                top: 48,
                width: 1600,
                height: 900,
                is_foreground: false,
            });
        }
        None
    }

    fn build_queue(&self) -> QueueType {
        if let Some(champ_select) = self.draft.live_session()
            && champ_select.queue != QueueType::Other(0)
        {
            return champ_select.queue;
        }
        if self.current_queue != QueueType::Other(0) {
            self.current_queue
        } else {
            QueueType::RankedSolo
        }
    }

    fn lane_role(&self) -> Role {
        lane_or(self.manual_role, Role::Mid)
    }

    fn recompute_live_intel(&mut self) {
        let swaps = self
            .lane_swaps
            .try_read()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        self.recompute_live_intel_with(&swaps);
    }

    fn recompute_live_intel_with(&mut self, swaps: &[(usize, usize)]) {
        if self.live_board.demo.is_some() {
            return;
        }
        if let Some(state) = self.live.game_cloned() {
            let inventory = self.local_inventory_gold(&state);
            let benchmark = live_benchmark(&state, swaps, inventory);
            let advice = skill_and_trinket_advice(&state, self.builds.selected());
            let gold_diff = self
                .live
                .gold_diff()
                .map(|snapshot| snapshot.team_gold_diff)
                .unwrap_or(0);
            let win = live_win_probability(live_win_input(
                &state,
                gold_diff,
                self.draft_win_prob_for_match,
            ));
            self.live.set_benchmark(Some(benchmark));
            self.live.set_skill_trinket(Some(advice));
            self.live.set_win_prob(Some(win));
        } else {
            self.live.clear_derived();
        }
        self.prefetch_overlay_icons();
    }

    fn maybe_queue_live_build(&mut self, state: &LiveGameState) {
        let Some(player) = find_local_player(state) else {
            return;
        };
        let champion_id = {
            let catalog = self
                .champ_catalog
                .read()
                .unwrap_or_else(|err| err.into_inner());
            catalog.find_id_loose(&player.champion_name)
        };
        let Some((champion_id, role)) = live_build_fetch_request(
            self.builds.is_empty(),
            self.live.build_fetch_key(),
            champion_id,
            player.position,
        ) else {
            return;
        };
        self.live.set_build_fetch_key(Some((champion_id, role)));
        self.queue_build_fetch(champion_id, role, None);
    }

    fn prefetch_overlay_icons(&self) {
        let build = self.builds.selected();
        let suggested = self.live.skill_trinket().and_then(|advice| {
            advice
                .trinket
                .as_ref()
                .map(|hint| hint.suggested_trinket_id)
        });
        let mut keys: Vec<IconKey> = overlay_prefetch_item_ids(build, suggested)
            .into_iter()
            .map(IconKey::Item)
            .collect();
        if let Some(name) = self
            .live
            .benchmark()
            .and_then(|bench| bench.opponent_champion.clone())
        {
            let catalog = self
                .champ_catalog
                .read()
                .unwrap_or_else(|err| err.into_inner());
            if let Some(key) = resolve_champion_key(&catalog, 0, &name) {
                keys.push(IconKey::Champion(key));
            }
        }
        self.icons
            .ensure_batch(keys, &self.ddragon_patch, &self.rt, self.ui_tx.clone());
    }

    fn local_inventory_gold(&self, state: &LiveGameState) -> u32 {
        let Some(player) = find_local_player(state) else {
            return 0;
        };
        self.with_catalog(|catalog| compute_player_inventory_gold(&player.items, catalog))
            .unwrap_or(0)
    }

    fn install_preview_samples(&mut self) {
        self.live.install_preview(preview_live_state());
        self.builds.install(vec![preview_build()]);
        self.drop_stale_rune_edits();
        self.manual_champion_query = "Jinx".into();
        self.manual_champion_id = Some(222);
        self.manual_role = Role::Adc;
        self.manual_opponent_query.clear();
        self.manual_opponent_id = None;
        self.builds.clear_error();
        self.draft_win_prob_for_match = Some(0.57);
        self.recompute_gold();
        self.recompute_build_progress();
        self.recompute_live_intel();
    }

    fn persist_config(&mut self) -> std::result::Result<(), String> {
        self.config.active_game = self.active_game;
        self.config.default_region = self.search_region;
        self.provider
            .set_data_source_mode(self.config.data_source_mode);
        self.provider
            .set_riot_api_key(self.config.riot_api_key.clone());
        self.provider.set_yumyum_api_config(
            Some(self.config.yumyum_api_url.clone()),
            self.config.yumyum_api_token.clone(),
            Some(self.config.analytics_base_url.clone()),
        );
        let _ = self.config_tx.send(self.config.clone());
        self.storage
            .save_config(&self.config)
            .map_err(|err| err.to_string())
    }

    fn saved_settings_line(&self) -> String {
        let api = if self.provider.yumyum_api_configured() {
            "YumYum API on"
        } else {
            "YumYum API off"
        };
        let cdn = if self.provider.yumyum_analytics_configured() {
            "Analytics CDN on"
        } else {
            "Analytics CDN off"
        };
        let key = if self.provider.riot_key_set() {
            "Riot key saved"
        } else {
            "no Riot key"
        };
        format!("Saved. {api}. {cdn}. {key}.")
    }

    fn note_settings(&mut self, result: std::result::Result<(), String>) {
        match result {
            Ok(()) => {
                if self
                    .settings_status
                    .as_ref()
                    .is_some_and(|text| text.starts_with("Couldn't"))
                {
                    self.settings_status = None;
                }
            }
            Err(err) => {
                self.settings_status = Some(format!("Couldn't save settings: {err}"));
            }
        }
    }
}

pub(crate) fn riot_ids_match(left: &RiotId, right: &RiotId) -> bool {
    left.game_name.eq_ignore_ascii_case(&right.game_name)
        && left.tag_line.eq_ignore_ascii_case(&right.tag_line)
}

pub(crate) fn live_player_matches(profile: &RiotId, player: &LivePlayer) -> bool {
    if let Some((name, tag)) = split_name_tag(&player.riot_id) {
        return name.eq_ignore_ascii_case(&profile.game_name)
            && tag.eq_ignore_ascii_case(&profile.tag_line);
    }
    let name = if player.display_name.trim().is_empty() {
        player.riot_id.trim()
    } else {
        player.display_name.trim()
    };
    !name.is_empty() && name.eq_ignore_ascii_case(&profile.game_name)
}

pub(crate) fn live_seat_for_profile(
    profile: &RiotId,
    live: &LiveGameState,
    gold: Option<&GoldDiffSnapshot>,
    mut item_name: impl FnMut(u32) -> String,
) -> Option<ProfileLiveSeat> {
    let player = live
        .players
        .iter()
        .find(|player| live_player_matches(profile, player))?;
    let is_local = RiotId::parse(&live.active_player_riot_id, profile.region)
        .is_some_and(|active| live_player_matches(&active, player))
        || player
            .riot_id
            .eq_ignore_ascii_case(&live.active_player_riot_id);
    let secs = live.game_time_secs.max(0.0) as u32;
    let (current_gold, gold_per_min, kill_participation, vision_per_min) = if is_local {
        (
            Some(live.active_player_current_gold.round().max(0.0) as u32),
            gold.map(|snap| snap.local_gold_per_min),
            gold.map(|snap| snap.local_kill_participation),
            gold.map(|snap| snap.local_vision_per_min),
        )
    } else {
        (None, None, None, None)
    };
    let items = player
        .items
        .iter()
        .filter(|item| item.item_id != 0)
        .map(|item| {
            let name = item_name(item.item_id);
            if item.count > 1 {
                format!("{name} x{}", item.count)
            } else {
                name
            }
        })
        .filter(|name| !name.is_empty())
        .collect();
    Some(ProfileLiveSeat {
        champion: player.champion_name.clone(),
        role: role_label(player.position),
        team: team_label(player.team),
        queue: live.queue_type.label().to_string(),
        clock: clock_label(secs),
        is_local,
        score: Some(ProfileLiveScore {
            level: player.level,
            kills: player.kills,
            deaths: player.deaths,
            assists: player.assists,
            creep_score: player.creep_score,
            cs_per_min: compute_cs_per_min(player.creep_score, secs),
            is_dead: player.is_dead,
            current_gold,
            gold_per_min,
            kill_participation,
            vision_per_min,
            items,
        }),
        rank: None,
        champion_record: None,
        on_role: None,
        tags: Vec::new(),
    })
}

pub(crate) fn scouting_seat_for_profile(
    profile: &RiotId,
    scouting: &LiveGameScouting,
    is_local: bool,
) -> Option<ProfileLiveSeat> {
    let (player, team) = if let Some(player) = scouting
        .team_order
        .iter()
        .find(|player| riot_ids_match(&player.riot_id, profile))
    {
        (player, "Blue")
    } else {
        let player = scouting
            .team_chaos
            .iter()
            .find(|player| riot_ids_match(&player.riot_id, profile))?;
        (player, "Red")
    };
    if player.is_anonymous {
        return None;
    }
    let games = player.champ_wins + player.champ_losses;
    let champion_record = if games == 0 {
        None
    } else {
        Some(format!("{}W {}L", player.champ_wins, player.champ_losses))
    };
    Some(ProfileLiveSeat {
        champion: player.champion_name.clone(),
        role: role_label(player.role),
        team,
        queue: scouting.queue.label().to_string(),
        clock: clock_label(scouting.game_length_secs),
        is_local,
        score: None,
        rank: player.rank.as_ref().map(|rank| rank.display_rank()),
        champion_record,
        on_role: Some(player.on_role),
        tags: player.tags.iter().map(|tag| tag.label.clone()).collect(),
    })
}

fn merge_scout_into(existing: &mut ProfileLiveSeat, scout: ProfileLiveSeat) {
    if existing.rank.is_none() {
        existing.rank = scout.rank;
    }
    if existing.champion_record.is_none() {
        existing.champion_record = scout.champion_record;
    }
    if existing.on_role.is_none() {
        existing.on_role = scout.on_role;
    }
    if existing.tags.is_empty() {
        existing.tags = scout.tags;
    }
    if existing.role == "—" && scout.role != "—" {
        existing.role = scout.role;
    }
    if existing.champion.is_empty() && !scout.champion.is_empty() {
        existing.champion = scout.champion;
    }
}

fn split_name_tag(raw: &str) -> Option<(&str, &str)> {
    let (name, tag) = raw.split_once('#')?;
    let name = name.trim();
    let tag = tag.trim();
    if name.is_empty() || tag.is_empty() {
        None
    } else {
        Some((name, tag))
    }
}

fn role_label(role: Role) -> String {
    match role {
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support => {
            role.short_label().to_string()
        }
        Role::None | Role::All => "—".into(),
    }
}

fn team_label(team: TeamSide) -> &'static str {
    match team {
        TeamSide::Order => "Blue",
        TeamSide::Chaos => "Red",
    }
}

fn clock_label(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn demo_participant(
    name: &str,
    tag: &str,
    champion_id: u32,
    champion_name: &str,
    team_id: u32,
    role: Role,
) -> MatchParticipant {
    MatchParticipant {
        riot_name: name.into(),
        tag_line: tag.into(),
        champion_id,
        champion_name: champion_name.into(),
        team_id,
        role,
    }
}

fn demo_profile(riot_id: &RiotId) -> PlayerProfile {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let tag = &riot_id.tag_line;
    let matches = vec![
        MatchSummary {
            match_id: "EUW1_demo_1".into(),
            game_id: GameId::Lol,
            queue: QueueType::RankedSolo,
            champion_id: 103,
            champion_name: "Ahri".into(),
            role: Role::Mid,
            win: true,
            is_remake: false,
            kills: 11,
            deaths: 2,
            assists: 9,
            cs: 214,
            jungle_cs: 18,
            gold: 14820,
            damage: 32400,
            vision_score: 29,
            kill_participation: 68.0,
            level: 17,
            duration_secs: 1840,
            creation_epoch_ms: now_ms - 25 * 60_000,
            items: vec![6655, 3157, 3089, 4645, 3135, 3020],
            trinket_id: 3364,
            summoner_spells: [12, 4],
            keystone_id: 8112,
            sub_style_id: 8200,
            max_multikill: 3,
            version: "16_24".into(),
            lp_delta: Some(24),
            carry_score: Some(92),
            participants: vec![
                demo_participant("ZeusTop", tag, 150, "Gnar", 100, Role::Top),
                demo_participant("OnerJgl", tag, 64, "Lee Sin", 100, Role::Jungle),
                demo_participant(&riot_id.game_name, tag, 103, "Ahri", 100, Role::Mid),
                demo_participant("GumaBot", tag, 222, "Jinx", 100, Role::Adc),
                demo_participant("KeriaSup", tag, 412, "Thresh", 100, Role::Support),
                demo_participant("DoranTop", tag, 122, "Darius", 200, Role::Top),
                demo_participant("CanyonJgl", tag, 254, "Vi", 200, Role::Jungle),
                demo_participant("ChovyMid", tag, 134, "Syndra", 200, Role::Mid),
                demo_participant("PeyzBot", tag, 51, "Caitlyn", 200, Role::Adc),
                demo_participant("LehendsSup", tag, 267, "Nami", 200, Role::Support),
            ],
        },
        MatchSummary {
            match_id: "EUW1_demo_2".into(),
            game_id: GameId::Lol,
            queue: QueueType::RankedSolo,
            champion_id: 222,
            champion_name: "Jinx".into(),
            role: Role::Adc,
            win: true,
            is_remake: false,
            kills: 8,
            deaths: 3,
            assists: 11,
            cs: 248,
            jungle_cs: 12,
            gold: 15600,
            damage: 38900,
            vision_score: 21,
            kill_participation: 61.0,
            level: 16,
            duration_secs: 1920,
            creation_epoch_ms: now_ms - 2 * 3_600_000,
            items: vec![3031, 3085, 3006, 3036, 3072, 1055],
            trinket_id: 3363,
            summoner_spells: [7, 4],
            keystone_id: 8008,
            sub_style_id: 8200,
            max_multikill: 2,
            version: "16_24".into(),
            lp_delta: Some(22),
            carry_score: Some(88),
            participants: vec![
                demo_participant("BinBlade", tag, 164, "Camille", 100, Role::Top),
                demo_participant("WeiJgl", tag, 59, "Jarvan IV", 100, Role::Jungle),
                demo_participant("KnightMid", tag, 61, "Orianna", 100, Role::Mid),
                demo_participant(&riot_id.game_name, tag, 222, "Jinx", 100, Role::Adc),
                demo_participant("OnSup", tag, 111, "Nautilus", 100, Role::Support),
                demo_participant("KingenTop", tag, 58, "Renekton", 200, Role::Top),
                demo_participant("PeanutJgl", tag, 234, "Viego", 200, Role::Jungle),
                demo_participant("ZekaMid", tag, 112, "Viktor", 200, Role::Mid),
                demo_participant("ViperAdc", tag, 145, "Kai'Sa", 200, Role::Adc),
                demo_participant("DelightSup", tag, 43, "Karma", 200, Role::Support),
            ],
        },
        MatchSummary {
            match_id: "EUW1_demo_3".into(),
            game_id: GameId::Lol,
            queue: QueueType::RankedFlex,
            champion_id: 134,
            champion_name: "Syndra".into(),
            role: Role::Mid,
            win: false,
            is_remake: false,
            kills: 5,
            deaths: 4,
            assists: 6,
            cs: 196,
            jungle_cs: 8,
            gold: 11900,
            damage: 24100,
            vision_score: 24,
            kill_participation: 55.0,
            level: 15,
            duration_secs: 1690,
            creation_epoch_ms: now_ms - 5 * 3_600_000,
            items: vec![6655, 3157, 3020, 4645, 1058],
            trinket_id: 3364,
            summoner_spells: [12, 4],
            keystone_id: 8369,
            sub_style_id: 8200,
            max_multikill: 0,
            version: "16_24".into(),
            lp_delta: Some(-18),
            carry_score: Some(74),
            participants: vec![
                demo_participant("KiinTop", tag, 266, "Aatrox", 100, Role::Top),
                demo_participant("TarzanJgl", tag, 104, "Graves", 100, Role::Jungle),
                demo_participant(&riot_id.game_name, tag, 134, "Syndra", 100, Role::Mid),
                demo_participant("RulerAdc", tag, 81, "Ezreal", 100, Role::Adc),
                demo_participant("BeryLSup", tag, 89, "Leona", 100, Role::Support),
                demo_participant("TheShyTop", tag, 150, "Gnar", 200, Role::Top),
                demo_participant("TianJgl", tag, 64, "Lee Sin", 200, Role::Jungle),
                demo_participant("RookieMid", tag, 238, "Zed", 200, Role::Mid),
                demo_participant("JackeyAdc", tag, 21, "Miss Fortune", 200, Role::Adc),
                demo_participant("MeikoSup", tag, 412, "Thresh", 200, Role::Support),
            ],
        },
        MatchSummary {
            match_id: "EUW1_demo_4".into(),
            game_id: GameId::Lol,
            queue: QueueType::Aram,
            champion_id: 99,
            champion_name: "Lux".into(),
            role: Role::None,
            win: true,
            is_remake: false,
            kills: 14,
            deaths: 5,
            assists: 22,
            cs: 64,
            jungle_cs: 0,
            gold: 16200,
            damage: 41200,
            vision_score: 0,
            kill_participation: 79.0,
            level: 18,
            duration_secs: 1120,
            creation_epoch_ms: now_ms - 26 * 3_600_000,
            items: vec![6655, 3089, 4645, 3157, 3020, 3135],
            trinket_id: 0,
            summoner_spells: [32, 4],
            keystone_id: 8229,
            sub_style_id: 8000,
            max_multikill: 4,
            version: "16_24".into(),
            lp_delta: None,
            carry_score: Some(95),
            participants: vec![
                demo_participant(&riot_id.game_name, tag, 99, "Lux", 100, Role::Top),
                demo_participant("CapsAram", tag, 157, "Yasuo", 100, Role::Jungle),
                demo_participant("JankosAram", tag, 64, "Lee Sin", 100, Role::Mid),
                demo_participant("HansAram", tag, 222, "Jinx", 100, Role::Adc),
                demo_participant("MikyAram", tag, 267, "Nami", 100, Role::Support),
                demo_participant("FakerAram", tag, 3, "Galio", 200, Role::Top),
                demo_participant("ShowAram", tag, 134, "Syndra", 200, Role::Jungle),
                demo_participant("DeftAram", tag, 51, "Caitlyn", 200, Role::Mid),
                demo_participant("KingenAram", tag, 122, "Darius", 200, Role::Adc),
                demo_participant("CoreAram", tag, 111, "Nautilus", 200, Role::Support),
            ],
        },
    ];
    let pool = vec![
        ChampionPoolEntry {
            champion_id: 103,
            champion_name: "Ahri".into(),
            games: 48,
            wins: 31,
            avg_kills: 7.4,
            avg_deaths: 3.1,
            avg_assists: 8.6,
            avg_cs: 212.0,
            avg_gold: 13400.0,
            avg_damage: 26800.0,
        },
        ChampionPoolEntry {
            champion_id: 134,
            champion_name: "Syndra".into(),
            games: 26,
            wins: 15,
            avg_kills: 6.2,
            avg_deaths: 3.8,
            avg_assists: 6.9,
            avg_cs: 218.0,
            avg_gold: 12900.0,
            avg_damage: 25400.0,
        },
        ChampionPoolEntry {
            champion_id: 222,
            champion_name: "Jinx".into(),
            games: 19,
            wins: 12,
            avg_kills: 8.1,
            avg_deaths: 4.0,
            avg_assists: 7.5,
            avg_cs: 239.0,
            avg_gold: 14200.0,
            avg_damage: 31100.0,
        },
        ChampionPoolEntry {
            champion_id: 99,
            champion_name: "Lux".into(),
            games: 14,
            wins: 9,
            avg_kills: 6.8,
            avg_deaths: 3.9,
            avg_assists: 11.4,
            avg_cs: 168.0,
            avg_gold: 12100.0,
            avg_damage: 27900.0,
        },
        ChampionPoolEntry {
            champion_id: 61,
            champion_name: "Orianna".into(),
            games: 11,
            wins: 5,
            avg_kills: 4.9,
            avg_deaths: 4.1,
            avg_assists: 8.2,
            avg_cs: 224.0,
            avg_gold: 12600.0,
            avg_damage: 24300.0,
        },
        ChampionPoolEntry {
            champion_id: 64,
            champion_name: "Lee Sin".into(),
            games: 8,
            wins: 3,
            avg_kills: 5.5,
            avg_deaths: 4.9,
            avg_assists: 7.3,
            avg_cs: 156.0,
            avg_gold: 11400.0,
            avg_damage: 17200.0,
        },
    ];
    PlayerProfile {
        game_id: GameId::Lol,
        riot_id: riot_id.clone(),
        puuid: None,
        summoner_level: 342,
        profile_icon_id: 29,
        ranks: vec![
            RankedEntry {
                queue: QueueType::RankedSolo,
                tier: "EMERALD".into(),
                division: "II".into(),
                lp: 64,
                wins: 72,
                losses: 54,
            },
            RankedEntry {
                queue: QueueType::RankedFlex,
                tier: "PLATINUM".into(),
                division: "I".into(),
                lp: 38,
                wins: 18,
                losses: 14,
            },
        ],
        recent_matches: matches,
        champion_pool: pool,
        tags: vec![
            PlayerTag {
                label: "3W streak".into(),
                tooltip: "Won the last 3 ranked games".into(),
                sentiment: TagSentiment::Positive,
            },
            PlayerTag {
                label: "Ahri Main".into(),
                tooltip: "64.6% win rate over 48 games".into(),
                sentiment: TagSentiment::Positive,
            },
        ],
        source_label: "Demo Snapshot".into(),
        updated_at_epoch: 1_765_400_000,
    }
}

fn demo_lp_history(riot_id: &RiotId) -> Vec<LpSnapshot> {
    let key = riot_id.display();
    let now = 1_765_400_000_i64;
    let day = 86_400_i64;
    // Chronological 30-day climb from Gold I -> Platinum -> Emerald II (reversed below to newest-first).
    let steps: &[(&str, &str, i32, u32, u32, i64)] = &[
        ("GOLD", "I", 38, 48, 44, now - 30 * day),
        ("GOLD", "I", 59, 49, 44, now - 28 * day),
        ("GOLD", "I", 64, 50, 45, now - 26 * day),
        ("GOLD", "I", 86, 51, 45, now - 25 * day),
        ("PLATINUM", "IV", 18, 52, 45, now - 24 * day),
        ("PLATINUM", "IV", 42, 53, 45, now - 22 * day),
        ("PLATINUM", "IV", 22, 53, 46, now - 21 * day),
        ("PLATINUM", "IV", 46, 54, 46, now - 19 * day),
        ("PLATINUM", "III", 12, 55, 46, now - 18 * day),
        ("PLATINUM", "III", 34, 56, 46, now - 16 * day),
        ("PLATINUM", "III", 55, 57, 46, now - 15 * day),
        ("PLATINUM", "III", 78, 58, 46, now - 14 * day),
        ("PLATINUM", "II", 16, 59, 46, now - 13 * day),
        ("PLATINUM", "II", 40, 60, 46, now - 11 * day),
        ("PLATINUM", "II", 68, 61, 46, now - 10 * day),
        ("PLATINUM", "I", 12, 62, 46, now - 9 * day),
        ("PLATINUM", "I", 48, 64, 47, now - 7 * day),
        ("PLATINUM", "I", 82, 66, 48, now - 6 * day),
        ("EMERALD", "IV", 24, 67, 48, now - 5 * day),
        ("EMERALD", "IV", 62, 69, 49, now - 4 * day),
        ("EMERALD", "III", 28, 70, 50, now - 3 * day),
        ("EMERALD", "III", 76, 71, 51, now - 2 * day),
        ("EMERALD", "II", 40, 71, 54, now - day),
        ("EMERALD", "II", 64, 72, 54, now),
    ];

    steps
        .iter()
        .rev()
        .map(|&(tier, division, lp, wins, losses, ts)| LpSnapshot {
            puuid_or_key: key.clone(),
            game_id: GameId::Lol,
            queue_id: 420,
            tier: tier.into(),
            division: division.into(),
            lp,
            wins,
            losses,
            recorded_at_epoch: ts,
        })
        .collect()
}

fn demo_match_details(
    riot_id: &RiotId,
    matches: &[MatchSummary],
) -> FxHashMap<String, MatchDetail> {
    let mut map = FxHashMap::default();
    struct DemoSlotBuild {
        items: &'static [u32],
        trinket: u32,
        spells: [u32; 2],
        keystone: u32,
        sub: u32,
        tier: &'static str,
        div: &'static str,
    }
    let sample_builds = [
        DemoSlotBuild {
            items: &[3078, 3053, 3047, 3071, 3026],
            trinket: 3340,
            spells: [12, 4],
            keystone: 8437,
            sub: 8000,
            tier: "EMERALD",
            div: "II",
        },
        DemoSlotBuild {
            items: &[6692, 3071, 3111, 6333, 3156],
            trinket: 3364,
            spells: [11, 4],
            keystone: 8010,
            sub: 8100,
            tier: "EMERALD",
            div: "III",
        },
        DemoSlotBuild {
            items: &[6655, 3157, 3089, 4645, 3020],
            trinket: 3364,
            spells: [12, 4],
            keystone: 8112,
            sub: 8200,
            tier: "EMERALD",
            div: "II",
        },
        DemoSlotBuild {
            items: &[3031, 3085, 3006, 3036, 3072],
            trinket: 3363,
            spells: [7, 4],
            keystone: 8008,
            sub: 8200,
            tier: "PLATINUM",
            div: "I",
        },
        DemoSlotBuild {
            items: &[3190, 3109, 3111, 3050, 2055],
            trinket: 3364,
            spells: [14, 4],
            keystone: 8439,
            sub: 8300,
            tier: "EMERALD",
            div: "IV",
        },
    ];

    for m in matches {
        let winning_team = if m.win { 100 } else { 200 };
        let mut players = Vec::with_capacity(m.participants.len());
        let mut blue_kills = 0u32;
        let mut blue_gold = 0u32;
        let mut red_kills = 0u32;
        let mut red_gold = 0u32;

        for (i, part) in m.participants.iter().enumerate() {
            let is_self = part.riot_name.eq_ignore_ascii_case(&riot_id.game_name);
            let slot = i % 5;
            let tpl = &sample_builds[slot];
            let (items, trinket, spells, keystone, sub, tier, div) = (
                tpl.items,
                tpl.trinket,
                tpl.spells,
                tpl.keystone,
                tpl.sub,
                tpl.tier,
                tpl.div,
            );
            let team_won = part.team_id == winning_team;
            let (
                k,
                d,
                a,
                cs,
                jg,
                gold,
                dmg,
                dmg_taken,
                wards,
                lvl,
                p_items,
                p_trinket,
                p_spells,
                p_key,
                p_sub,
                score,
            ) = if is_self {
                (
                    m.kills,
                    m.deaths,
                    m.assists,
                    m.cs,
                    m.jungle_cs,
                    m.gold,
                    m.damage,
                    m.damage * 7 / 10,
                    m.vision_score.max(12),
                    m.level,
                    m.items.clone(),
                    m.trinket_id,
                    m.summoner_spells,
                    m.keystone_id,
                    m.sub_style_id,
                    m.carry_score.unwrap_or(88),
                )
            } else if team_won {
                (
                    4 + (slot as u32 * 2) % 7,
                    2 + (slot as u32) % 4,
                    6 + (slot as u32 * 3) % 9,
                    if slot == 4 {
                        32
                    } else {
                        170 + slot as u32 * 14
                    },
                    if slot == 1 { 118 } else { 8 },
                    11_400 + slot as u32 * 950,
                    16_500 + slot as u32 * 3_400,
                    18_000 + slot as u32 * 2_200,
                    if slot == 4 { 34 } else { 11 + slot as u32 * 3 },
                    15 + (slot as u32) % 3,
                    items.to_vec(),
                    trinket,
                    spells,
                    keystone,
                    sub,
                    74 + (slot as u32 * 3),
                )
            } else {
                (
                    2 + (slot as u32) % 5,
                    5 + (slot as u32 * 2) % 5,
                    4 + (slot as u32) % 6,
                    if slot == 4 {
                        28
                    } else {
                        148 + slot as u32 * 12
                    },
                    if slot == 1 { 96 } else { 4 },
                    9_800 + slot as u32 * 700,
                    13_200 + slot as u32 * 2_600,
                    22_000 + slot as u32 * 2_800,
                    if slot == 4 { 26 } else { 8 + slot as u32 * 2 },
                    14 + (slot as u32) % 2,
                    items.to_vec(),
                    trinket,
                    spells,
                    keystone,
                    sub,
                    58 + (slot as u32 * 4),
                )
            };

            if part.team_id == 100 {
                blue_kills += k;
                blue_gold += gold;
            } else {
                red_kills += k;
                red_gold += gold;
            }

            players.push(MatchPlayerDetail {
                riot_name: part.riot_name.clone(),
                tag_line: part.tag_line.clone(),
                champion_id: part.champion_id,
                champion_name: part.champion_name.clone(),
                team_id: part.team_id,
                role: part.role,
                level: lvl,
                kills: k,
                deaths: d,
                assists: a,
                cs,
                jungle_cs: jg,
                gold,
                damage: dmg,
                damage_taken: dmg_taken,
                wards_placed: wards,
                control_wards: if slot == 4 { 6 } else { 2 },
                total_heal: 4200 + slot as u32 * 900,
                cc_time: 18 + slot as u32 * 6,
                items: p_items,
                trinket_id: p_trinket,
                role_bound_item: 0,
                summoner_spells: p_spells,
                keystone_id: p_key,
                sub_style_id: p_sub,
                rank_tier: Some(tier.into()),
                rank_division: Some(div.into()),
                carry_score: Some(score),
                op_score_rank: Some(if is_self { 1 } else { (slot as u32) + 2 }),
                damage_share: None,
                gold_share: None,
                kill_participation: None,
            });
        }

        let frames = if m.win {
            vec![
                GoldDiffPoint {
                    minute: 0.0,
                    diff: 0,
                },
                GoldDiffPoint {
                    minute: 5.0,
                    diff: 280,
                },
                GoldDiffPoint {
                    minute: 10.0,
                    diff: -190,
                },
                GoldDiffPoint {
                    minute: 15.0,
                    diff: 820,
                },
                GoldDiffPoint {
                    minute: 20.0,
                    diff: 1640,
                },
                GoldDiffPoint {
                    minute: 25.0,
                    diff: 2350,
                },
                GoldDiffPoint {
                    minute: 30.0,
                    diff: 3120,
                },
            ]
        } else {
            vec![
                GoldDiffPoint {
                    minute: 0.0,
                    diff: 0,
                },
                GoldDiffPoint {
                    minute: 5.0,
                    diff: 140,
                },
                GoldDiffPoint {
                    minute: 10.0,
                    diff: -420,
                },
                GoldDiffPoint {
                    minute: 15.0,
                    diff: -960,
                },
                GoldDiffPoint {
                    minute: 20.0,
                    diff: -1480,
                },
                GoldDiffPoint {
                    minute: 25.0,
                    diff: -1820,
                },
            ]
        };

        map.insert(
            m.match_id.clone(),
            MatchDetail {
                match_id: m.match_id.clone(),
                winning_team,
                team_blue: TeamObjectives {
                    kills: blue_kills,
                    gold: blue_gold,
                    barons: if winning_team == 100 { 1 } else { 0 },
                    dragons: if winning_team == 100 { 3 } else { 1 },
                    heralds: if winning_team == 100 { 1 } else { 0 },
                    towers: if winning_team == 100 { 9 } else { 3 },
                    inhibitors: if winning_team == 100 { 2 } else { 0 },
                    hordes: if winning_team == 100 { 3 } else { 1 },
                    atakhan: if winning_team == 100 { 1 } else { 0 },
                },
                team_red: TeamObjectives {
                    kills: red_kills,
                    gold: red_gold,
                    barons: if winning_team == 200 { 1 } else { 0 },
                    dragons: if winning_team == 200 { 3 } else { 1 },
                    heralds: if winning_team == 200 { 1 } else { 0 },
                    towers: if winning_team == 200 { 9 } else { 3 },
                    inhibitors: if winning_team == 200 { 2 } else { 0 },
                    hordes: if winning_team == 200 { 3 } else { 1 },
                    atakhan: if winning_team == 200 { 1 } else { 0 },
                },
                players,
                primary_style: 8100,
                sub_style: m.sub_style_id,
                runes: vec![m.keystone_id, 8139, 8138, 8106, 8226, 8210],
                stat_shards: vec![5008, 5008, 5001],
                skill_path: vec![
                    "Q", "E", "W", "Q", "Q", "R", "Q", "W", "Q", "W", "R", "W", "W", "E", "E", "R",
                ]
                .into_iter()
                .map(String::from)
                .collect(),
                gold_diff_frames: frames,
                average_tier: Some("EMERALD II".into()),
                bans_blue: vec![157, 238, 83, 517, 523],
                bans_red: vec![104, 122, 64, 51, 412],
                op_score_timeline: vec![
                    (5.0, 56.0),
                    (10.0, 64.0),
                    (15.0, 75.0),
                    (20.0, 82.0),
                    (25.0, 88.0),
                    (30.0, 92.0),
                ],
            },
        );
    }
    map
}

/// `game.cfg` read queued for the current live game, plus the mode that read returned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LeagueWindowModeWatch {
    mode: Option<LeagueWindowMode>,
    read_for_game: bool,
}

impl LeagueWindowModeWatch {
    fn hint(self) -> Option<&'static str> {
        fullscreen_hint(self.mode)
    }

    /// Queue on the transition into `GameStart` or `InProgress` from any other phase.
    /// Leaving the live game clears the latch so the next start reads again.
    fn on_gameflow(self, phase: GameflowPhase, previous: GameflowPhase) -> (Self, bool) {
        if should_read_league_window_mode(phase, previous) && !self.read_for_game {
            (
                Self {
                    read_for_game: true,
                    ..self
                },
                true,
            )
        } else if !league_window_mode_latch_phase(phase) {
            (
                Self {
                    read_for_game: false,
                    ..self
                },
                false,
            )
        } else {
            (self, false)
        }
    }

    /// One read when the live client reports a game before gameflow does.
    fn on_live_update(self) -> (Self, bool) {
        if self.read_for_game {
            (self, false)
        } else {
            (
                Self {
                    read_for_game: true,
                    ..self
                },
                true,
            )
        }
    }

    fn on_live_ended(self) -> Self {
        Self {
            read_for_game: false,
            ..self
        }
    }

    fn apply_read(self, mode: Option<LeagueWindowMode>) -> Self {
        Self { mode, ..self }
    }
}

/// True when gameflow just entered `GameStart` or `InProgress`.
fn should_read_league_window_mode(phase: GameflowPhase, previous: GameflowPhase) -> bool {
    matches!(phase, GameflowPhase::GameStart | GameflowPhase::InProgress)
        && !matches!(
            previous,
            GameflowPhase::GameStart | GameflowPhase::InProgress
        )
}

fn league_window_mode_latch_phase(phase: GameflowPhase) -> bool {
    matches!(
        phase,
        GameflowPhase::GameStart | GameflowPhase::InProgress | GameflowPhase::Reconnect
    )
}

pub(crate) fn should_hibernate(
    phase: GameflowPhase,
    previous: GameflowPhase,
    enabled: bool,
) -> bool {
    enabled && phase == GameflowPhase::InProgress && previous != GameflowPhase::InProgress
}

pub(crate) fn should_restore_main(phase: GameflowPhase) -> bool {
    matches!(phase, GameflowPhase::EndOfGame | GameflowPhase::None)
}

pub(crate) fn hold_tab_wanted(config: &AppConfig) -> bool {
    if !config.overlays_enabled {
        return false;
    }
    let hold =
        |enabled: bool, mode: OverlayDisplayMode| enabled && mode == OverlayDisplayMode::Hold;
    hold(config.gold_diff_enabled, config.gold_diff_mode)
        || hold(config.build_overlay_enabled, config.build_overlay_mode)
        || hold(
            config.show_live_benchmark_overlay,
            config.benchmark_overlay_mode,
        )
        || hold(config.skill_overlay_enabled, config.skill_overlay_mode)
        || hold(config.trinket_overlay_enabled, config.trinket_overlay_mode)
}

#[derive(Clone, Copy)]
struct OverlayGate {
    overlays_enabled: bool,
    feature_enabled: bool,
    mode: OverlayDisplayMode,
    tab_held: bool,
    session_active: bool,
    preview: bool,
}

impl OverlayGate {
    fn base(self) -> bool {
        overlay_should_show(
            self.overlays_enabled,
            self.feature_enabled,
            self.mode,
            true,
            self.tab_held || self.preview,
            self.session_active,
        )
    }

    fn visible(self) -> bool {
        self.base()
    }

    fn skill(self, level_up_now: bool) -> bool {
        self.gated(level_up_now)
    }

    fn trinket(self, has_hint: bool) -> bool {
        self.gated(has_hint)
    }

    fn gated(self, content_ready: bool) -> bool {
        if !self.base() {
            return false;
        }
        match self.mode {
            OverlayDisplayMode::Never => false,
            OverlayDisplayMode::Hold => true,
            OverlayDisplayMode::Always => content_ready || self.preview,
        }
    }
}

pub(crate) fn live_build_fetch_request(
    builds_empty: bool,
    fetched: Option<(u32, Role)>,
    champion_id: Option<u32>,
    role: Role,
) -> Option<(u32, Role)> {
    if !builds_empty {
        return None;
    }
    let champion_id = champion_id.filter(|id| *id > 0)?;
    let role = lane_or(role, Role::Mid);
    let key = (champion_id, role);
    if fetched == Some(key) {
        None
    } else {
        Some(key)
    }
}

pub(crate) fn overlay_prefetch_item_ids(
    build: Option<&ChampionBuild>,
    suggested_trinket: Option<u32>,
) -> Vec<u32> {
    let mut ids = vec![3340, 3364, 3363];
    if let Some(build) = build {
        ids.extend(build.starting_items.iter().copied());
        ids.extend(build.core_items.iter().copied());
        for options in [
            &build.fourth_options,
            &build.fifth_options,
            &build.sixth_options,
        ] {
            ids.extend(options.iter().map(|option| option.item_id));
        }
    }
    if let Some(id) = suggested_trinket {
        ids.push(id);
    }
    ids.retain(|id| *id > 0);
    ids
}

pub(crate) fn overlay_should_show(
    overlays_enabled: bool,
    feature_enabled: bool,
    mode: OverlayDisplayMode,
    hotkey_on: bool,
    tab_held: bool,
    session_active: bool,
) -> bool {
    if !overlays_enabled || !feature_enabled || !hotkey_on || !session_active {
        return false;
    }
    match mode {
        OverlayDisplayMode::Never => false,
        OverlayDisplayMode::Always => true,
        OverlayDisplayMode::Hold => tab_held,
    }
}

/// Locked and hovered champions to fetch, one row per champion and role.
///
/// Summoner's Rift uses the seat lane. The local role override replaces that
/// seat's lane, then an ally or enemy lane override. ARAM queues every shown
/// champion as [`Role::All`]. A locked champion wins over a hover.
pub(crate) fn draft_matchup_targets(
    board: &ChampSelectState,
    role_override: Option<Role>,
    ally_lane_overrides: &FxHashMap<u32, Role>,
    enemy_lane_overrides: &FxHashMap<u32, Role>,
    show_hover_picks: bool,
) -> Vec<(u32, Role)> {
    let aram = board.queue.is_aram();
    let mut targets = Vec::new();
    push_matchup_side(
        &mut targets,
        &board.allies,
        aram,
        role_override,
        ally_lane_overrides,
        show_hover_picks,
    );
    push_matchup_side(
        &mut targets,
        &board.enemies,
        aram,
        None,
        enemy_lane_overrides,
        show_hover_picks,
    );
    let mut seen = FxHashSet::default();
    targets.retain(|target| seen.insert(*target));
    targets
}

fn push_matchup_side(
    targets: &mut Vec<(u32, Role)>,
    seats: &[ChampSelectSeat],
    aram: bool,
    role_override: Option<Role>,
    overrides: &FxHashMap<u32, Role>,
    show_hover_picks: bool,
) {
    for seat in seats {
        let champion_id = shown_draft_champion(seat, show_hover_picks);
        if champion_id == 0 {
            continue;
        }
        targets.push((
            champion_id,
            matchup_role(seat, champion_id, aram, role_override, overrides),
        ));
    }
}

fn shown_draft_champion(seat: &ChampSelectSeat, show_hover_picks: bool) -> u32 {
    if seat.champion_id != 0 {
        seat.champion_id
    } else if show_hover_picks && seat.pick_intent != 0 {
        seat.pick_intent
    } else {
        0
    }
}

fn matchup_role(
    seat: &ChampSelectSeat,
    champion_id: u32,
    aram: bool,
    role_override: Option<Role>,
    overrides: &FxHashMap<u32, Role>,
) -> Role {
    if aram {
        return Role::All;
    }
    if seat.is_local
        && let Some(role) = role_override.filter(|role| is_draft_lane(*role))
    {
        return role;
    }
    if let Some(role) = overrides
        .get(&champion_id)
        .copied()
        .filter(|role| is_draft_lane(*role))
    {
        return role;
    }
    lane_or(seat.role, Role::Mid)
}

fn is_draft_lane(role: Role) -> bool {
    matches!(
        role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    )
}

fn lane_or(role: Role, fallback: Role) -> Role {
    match role {
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support => role,
        _ => fallback,
    }
}

fn toggle_pair(pairs: &mut Vec<(usize, usize)>, left: usize, right: usize) {
    if let Some(index) = pairs
        .iter()
        .position(|pair| *pair == (left, right) || *pair == (right, left))
    {
        pairs.remove(index);
    } else {
        pairs.push((left, right));
    }
}

fn profile_key(profile: &PlayerProfile) -> String {
    profile
        .puuid
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| profile.riot_id.display())
}

fn owned_item_ids(state: &LiveGameState) -> Vec<u32> {
    let active = strip_riot_tag(&state.active_player_riot_id);
    let Some(player) = state.players.iter().find(|player| {
        player
            .riot_id
            .eq_ignore_ascii_case(&state.active_player_riot_id)
            || strip_riot_tag(&player.riot_id).eq_ignore_ascii_case(active)
            || player.display_name.eq_ignore_ascii_case(active)
    }) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for item in &player.items {
        for _ in 0..item.count.max(1) {
            ids.push(item.item_id);
        }
    }
    ids
}

fn format_item(catalog: &ItemCatalog, id: u32) -> String {
    let name = catalog.name(id);
    if name == "Unknown Item" {
        return format!("Item {id}");
    }
    let gold = catalog.total_gold(id);
    if gold > 0 {
        format!("{name} · {gold}g")
    } else {
        name.to_string()
    }
}

async fn fetch_profile_bundle(
    provider: Arc<HybridProvider>,
    storage: Storage,
    game: GameId,
    riot_id: RiotId,
) -> std::result::Result<ProfileBundle, String> {
    let profile = provider
        .fetch_profile(&riot_id, game)
        .await
        .map_err(|err| err.to_string())?;
    let key = profile_key(&profile);
    if let Err(err) = storage.upsert_profile(&profile) {
        tracing::warn!("profile cache write failed: {err:#}");
    }
    if let Err(err) = storage.add_recent_search(game, &profile.riot_id) {
        tracing::warn!("recent search write failed: {err:#}");
    }
    for rank in &profile.ranks {
        let snapshot = LpSnapshot {
            puuid_or_key: key.clone(),
            game_id: game,
            queue_id: rank.queue.queue_id(),
            tier: rank.tier.clone(),
            division: rank.division.clone(),
            lp: rank.lp,
            wins: rank.wins,
            losses: rank.losses,
            recorded_at_epoch: profile.updated_at_epoch,
        };
        if let Err(err) = storage.record_lp_snapshot(&snapshot) {
            tracing::warn!("lp snapshot failed: {err:#}");
        }
    }
    let mut queues = vec![
        QueueType::RankedSolo,
        QueueType::RankedFlex,
        QueueType::TftRanked,
    ];
    for rank in &profile.ranks {
        if !queues.contains(&rank.queue) {
            queues.push(rank.queue);
        }
    }
    let mut lp_history = Vec::new();
    for queue in queues {
        match storage.get_lp_history(game, &key, queue.queue_id(), 120) {
            Ok(rows) => lp_history.extend(rows),
            Err(err) => tracing::warn!("lp history read failed: {err:#}"),
        }
    }
    let recent = storage.get_recent_searches(game, 8).unwrap_or_else(|err| {
        tracing::warn!("recent search read failed: {err:#}");
        Vec::new()
    });
    Ok(ProfileBundle {
        profile,
        lp_history,
        recent,
    })
}

async fn run_import(
    slot: Arc<RwLock<Option<LcuClient>>>,
    build: ChampionBuild,
    request: ImportRequest,
    level: u32,
    account: Option<u64>,
    flash_on_f: bool,
    swap_other: bool,
) -> ImportOutcome {
    let client = slot.read().await.clone();
    let Some(client) = client else {
        return ImportOutcome {
            automatic: request.automatic,
            ok: false,
            message: "League client is not connected.".into(),
        };
    };
    let mut ok = true;
    let mut parts = Vec::new();
    if request.runes {
        match client.import_rune_page(&build).await {
            Ok(()) => parts.push("runes imported".to_string()),
            Err(err) => {
                ok = false;
                parts.push(format!("runes failed ({err})"));
            }
        }
    }
    if request.items {
        match account {
            Some(account_id) => match client.import_item_set(account_id, &build).await {
                Ok(()) => parts.push("item set imported".to_string()),
                Err(err) => {
                    ok = false;
                    parts.push(format!("item set failed ({err})"));
                }
            },
            None => {
                ok = false;
                parts.push("item set skipped (no summoner)".to_string());
            }
        }
    }
    if request.spells {
        match client
            .import_summoner_spells(&build, level, flash_on_f, swap_other)
            .await
        {
            Ok(true) => parts.push("spells imported".to_string()),
            Ok(false) => parts.push("spells skipped (locked or Spellbook)".to_string()),
            Err(err) => {
                ok = false;
                parts.push(format!("spells failed ({err})"));
            }
        }
    }
    ImportOutcome {
        automatic: request.automatic,
        ok,
        message: if parts.is_empty() {
            "Nothing to import.".into()
        } else {
            parts.join(" · ")
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn preview_item(
    id: u32,
    name: &str,
    total: u32,
    base: u32,
    from: Vec<u32>,
    into: Vec<u32>,
    boot: bool,
    consumable: bool,
) -> ItemEntry {
    ItemEntry {
        id,
        name: name.into(),
        total_gold: total,
        base_gold: base,
        sell_gold: total / 2,
        from,
        into,
        is_boot: boot,
        is_consumable: consumable,
        is_special_recipe: false,
        is_ornn_upgrade: false,
    }
}

pub(crate) fn preview_item_catalog() -> ItemCatalog {
    ItemCatalog::from_entries(
        "preview",
        vec![
            preview_item(
                1038,
                "B. F. Sword",
                1300,
                1300,
                vec![],
                vec![3031],
                false,
                false,
            ),
            preview_item(1037, "Pickaxe", 875, 875, vec![], vec![3031], false, false),
            preview_item(
                3031,
                "Infinity Edge",
                3600,
                1425,
                vec![1038, 1037],
                vec![],
                false,
                false,
            ),
            preview_item(
                1055,
                "Doran's Blade",
                450,
                450,
                vec![],
                vec![],
                false,
                false,
            ),
            preview_item(
                1054,
                "Doran's Shield",
                450,
                450,
                vec![],
                vec![],
                false,
                false,
            ),
            preview_item(1056, "Doran's Ring", 400, 400, vec![], vec![], false, false),
            preview_item(1001, "Boots", 300, 300, vec![], vec![3006], true, false),
            preview_item(
                3006,
                "Berserker's Greaves",
                1100,
                500,
                vec![1001],
                vec![],
                true,
                false,
            ),
            preview_item(2003, "Health Potion", 50, 50, vec![], vec![], false, true),
            preview_item(
                3089,
                "Rabadon's Deathcap",
                3600,
                1100,
                vec![1026],
                vec![],
                false,
                false,
            ),
            preview_item(
                6672,
                "Kraken Slayer",
                3000,
                625,
                vec![1043],
                vec![],
                false,
                false,
            ),
        ],
    )
}

#[allow(clippy::too_many_arguments)]
fn preview_player(
    riot_id: &str,
    champion: &str,
    team: TeamSide,
    role: Role,
    kills: u32,
    deaths: u32,
    assists: u32,
    cs: u32,
    wards: f32,
    items: &[(u32, u32)],
) -> LivePlayer {
    LivePlayer {
        riot_id: riot_id.into(),
        display_name: strip_riot_tag(riot_id).into(),
        champion_name: champion.into(),
        team,
        position: role,
        level: 12,
        kills,
        deaths,
        assists,
        creep_score: cs,
        ward_score: wards,
        is_dead: false,
        items: items
            .iter()
            .enumerate()
            .map(|(slot, (id, count))| LiveItem {
                item_id: *id,
                count: *count,
                slot: slot as u8,
            })
            .collect(),
    }
}

pub(crate) fn preview_live_state() -> LiveGameState {
    LiveGameState {
        game_time_secs: 754.0,
        game_mode: "PREVIEW".into(),
        queue_type: QueueType::RankedSolo,
        active_player_riot_id: "Jinx#NA1".into(),
        active_player_level: 12,
        active_player_current_gold: 2400.0,
        players: vec![
            preview_player(
                "Gnar#NA1",
                "Gnar",
                TeamSide::Order,
                Role::Top,
                2,
                2,
                3,
                148,
                10.0,
                &[(1055, 1), (3006, 1)],
            ),
            preview_player(
                "LeeSin#NA1",
                "Lee Sin",
                TeamSide::Order,
                Role::Jungle,
                3,
                3,
                6,
                102,
                22.0,
                &[(1054, 1)],
            ),
            preview_player(
                "Ahri#NA1",
                "Ahri",
                TeamSide::Order,
                Role::Mid,
                5,
                1,
                4,
                156,
                14.0,
                &[(3089, 1)],
            ),
            preview_player(
                "Jinx#NA1",
                "Jinx",
                TeamSide::Order,
                Role::Adc,
                4,
                1,
                6,
                168,
                18.0,
                &[(1038, 1), (3340, 1)],
            ),
            preview_player(
                "Thresh#NA1",
                "Thresh",
                TeamSide::Order,
                Role::Support,
                1,
                4,
                11,
                28,
                41.0,
                &[(1054, 1), (2003, 2)],
            ),
            preview_player(
                "Camille#NA1",
                "Camille",
                TeamSide::Chaos,
                Role::Top,
                1,
                3,
                2,
                132,
                9.0,
                &[(1055, 1)],
            ),
            preview_player(
                "Vi#NA1",
                "Vi",
                TeamSide::Chaos,
                Role::Jungle,
                2,
                4,
                3,
                96,
                16.0,
                &[(1001, 1)],
            ),
            preview_player(
                "Syndra#NA1",
                "Syndra",
                TeamSide::Chaos,
                Role::Mid,
                2,
                4,
                1,
                140,
                11.0,
                &[(1056, 1)],
            ),
            preview_player(
                "Caitlyn#NA1",
                "Caitlyn",
                TeamSide::Chaos,
                Role::Adc,
                3,
                3,
                2,
                154,
                15.0,
                &[(1055, 1), (1001, 1)],
            ),
            preview_player(
                "Nami#NA1",
                "Nami",
                TeamSide::Chaos,
                Role::Support,
                0,
                5,
                8,
                18,
                33.0,
                &[(2003, 2)],
            ),
        ],
        abilities: LiveAbilityLevels {
            q: 5,
            w: 3,
            e: 1,
            r: 2,
        },
        objectives: LiveObjectiveSummary {
            order_turrets: 3,
            chaos_turrets: 1,
            order_dragons: 2,
            chaos_dragons: 1,
            order_grubs: 2,
            chaos_grubs: 1,
            order_heralds: 1,
            ..LiveObjectiveSummary::default()
        },
    }
}

pub(crate) fn preview_build() -> ChampionBuild {
    ChampionBuild {
        champion_id: 222,
        champion_name: "Jinx".into(),
        role: Role::Adc,
        queue: QueueType::RankedSolo,
        opponent_champion_id: None,
        style: yumyum_core::BuildDamageStyle::Recommended,
        label: "Recommended".into(),
        patch: "preview".into(),
        wins: 5400,
        matches: 9800,
        primary_style_id: 8000,
        sub_style_id: 8200,
        perk_ids: vec![8008, 9111, 9104, 8014, 8234, 8236],
        stat_shards: vec![5005, 5008, 5011],
        summoner_spells: [4, 7],
        skill_order: "QWEQQRQWQWRWEE".into(),
        skill_priority: "QWE".into(),
        starting_items: vec![1055, 2003],
        core_items: vec![3031],
        fourth_options: vec![ItemOption {
            item_id: 6672,
            wins: 2100,
            matches: 3900,
        }],
        fifth_options: vec![ItemOption {
            item_id: 3031,
            wins: 1800,
            matches: 3400,
        }],
        sixth_options: vec![ItemOption {
            item_id: 3089,
            wins: 900,
            matches: 1900,
        }],
    }
}

fn matrix_failure_note(err: &MatrixFetchFailure, loaded: bool) -> String {
    match err {
        MatrixFetchFailure::NotFound if loaded => "No newer matrix is published yet.".to_string(),
        MatrixFetchFailure::NotFound => "No matrix is published at this URL yet.".to_string(),
        MatrixFetchFailure::Offline if loaded => {
            "Couldn't reach the matrix URL. The cached matrix is still in use.".to_string()
        }
        MatrixFetchFailure::Offline => "Couldn't reach the matrix URL.".to_string(),
        MatrixFetchFailure::Other(message) if loaded => {
            format!("Couldn't refresh the matrix. The cached copy is still in use. {message}")
        }
        MatrixFetchFailure::Other(message) => format!("Couldn't load the matrix. {message}"),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

async fn load_matrix_job(
    job: MatrixJob,
) -> std::result::Result<FetchedDraftMatrix, MatrixFetchFailure> {
    let (bytes, source) = match job {
        MatrixJob::Url(url) => {
            let bytes = matrix_io::download_matrix(&url).await?;
            (bytes, url)
        }
        MatrixJob::File(path) => {
            let bytes = matrix_io::read_matrix_file(&path).await?;
            (bytes, path.display().to_string())
        }
    };
    let decoded = matrix_io::decode_matrix(&bytes)?;
    Ok(FetchedDraftMatrix {
        index: Arc::new(decoded.index),
        patch: decoded.matrix.patch,
        source,
        payload: bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_live_fixtures_match_the_loaded_roster_clock() {
        let win = demo_live_win_probability();
        assert_eq!(win.summary, "Gold +1.3k · 2 Dragons");
        let bench = demo_live_benchmark();
        assert_eq!(bench.opponent_champion.as_deref(), Some("Malphite"));
        assert!(bench.comparing_opponent);
        assert_eq!(bench.pace_label, "Ahead");
        assert!((bench.cs_per_min - 7.8).abs() < f32::EPSILON);
        let gold = demo_gold_diff();
        assert_eq!(gold.game_time_secs, (12 * 60 + 34) as f64);
        assert_eq!(gold.team_gold_diff, 1_280);
        assert_eq!(gold.lanes.len(), 5);
        assert!(gold.lanes[0].is_local_lane);
        assert_eq!(gold.lanes[0].chaos_player, "Iron Brush");
        assert_eq!(gold.order_total_gold, 42_800);
        assert_eq!(gold.chaos_total_gold, 41_520);
    }

    #[test]
    fn hibernate_only_on_the_transition_into_a_game() {
        assert!(should_hibernate(
            GameflowPhase::InProgress,
            GameflowPhase::GameStart,
            true
        ));
        assert!(!should_hibernate(
            GameflowPhase::InProgress,
            GameflowPhase::InProgress,
            true
        ));
        assert!(!should_hibernate(
            GameflowPhase::InProgress,
            GameflowPhase::ChampSelect,
            false
        ));
        assert!(should_restore_main(GameflowPhase::EndOfGame));
        assert!(should_restore_main(GameflowPhase::None));
        assert!(!should_restore_main(GameflowPhase::WaitingForStats));
    }

    #[test]
    fn league_window_mode_reads_once_per_game_and_hint_tracks_mode() {
        assert!(should_read_league_window_mode(
            GameflowPhase::GameStart,
            GameflowPhase::ChampSelect
        ));
        assert!(should_read_league_window_mode(
            GameflowPhase::InProgress,
            GameflowPhase::None
        ));
        assert!(should_read_league_window_mode(
            GameflowPhase::InProgress,
            GameflowPhase::Lobby
        ));
        assert!(should_read_league_window_mode(
            GameflowPhase::GameStart,
            GameflowPhase::Reconnect
        ));
        assert!(!should_read_league_window_mode(
            GameflowPhase::InProgress,
            GameflowPhase::GameStart
        ));
        assert!(!should_read_league_window_mode(
            GameflowPhase::InProgress,
            GameflowPhase::InProgress
        ));
        assert!(!should_read_league_window_mode(
            GameflowPhase::GameStart,
            GameflowPhase::InProgress
        ));
        assert!(!should_read_league_window_mode(
            GameflowPhase::ChampSelect,
            GameflowPhase::Lobby
        ));
        assert!(!should_read_league_window_mode(
            GameflowPhase::Reconnect,
            GameflowPhase::InProgress
        ));
        assert!(!should_read_league_window_mode(
            GameflowPhase::EndOfGame,
            GameflowPhase::InProgress
        ));

        let watch = LeagueWindowModeWatch::default();
        assert_eq!(watch.hint(), None);

        let (watch, queue) =
            watch.on_gameflow(GameflowPhase::GameStart, GameflowPhase::ChampSelect);
        assert!(queue);
        let (watch, queue) = watch.on_live_update();
        assert!(!queue);
        let (watch, queue) = watch.on_live_update();
        assert!(!queue);
        let (watch, queue) = watch.on_gameflow(GameflowPhase::InProgress, GameflowPhase::GameStart);
        assert!(!queue);
        let watch = watch.apply_read(Some(LeagueWindowMode::Fullscreen));
        assert_eq!(watch.hint(), Some(yumyum_core::LEAGUE_FULLSCREEN_HINT));

        let (watch, queue) = watch.on_gameflow(GameflowPhase::EndOfGame, GameflowPhase::InProgress);
        assert!(!queue);
        assert!(!watch.read_for_game);
        assert_eq!(watch.hint(), Some(yumyum_core::LEAGUE_FULLSCREEN_HINT));

        let (watch, queue) = watch.on_gameflow(GameflowPhase::GameStart, GameflowPhase::Lobby);
        assert!(queue);
        let watch = watch.apply_read(Some(LeagueWindowMode::Borderless));
        assert_eq!(watch.hint(), None);

        let (watch, queue) = watch.on_gameflow(GameflowPhase::None, GameflowPhase::GameStart);
        assert!(!queue);
        let (watch, queue) = watch.on_gameflow(GameflowPhase::InProgress, GameflowPhase::None);
        assert!(queue);
        let watch = watch.apply_read(Some(LeagueWindowMode::Fullscreen));
        assert_eq!(watch.hint(), Some(yumyum_core::LEAGUE_FULLSCREEN_HINT));

        let watch = watch.apply_read(None);
        assert_eq!(watch.hint(), None);
        let watch = watch.apply_read(Some(LeagueWindowMode::Windowed));
        assert_eq!(watch.hint(), None);

        let ended = watch.on_live_ended();
        assert!(!ended.read_for_game);
        let (again, queue) = ended.on_live_update();
        assert!(queue);
        let (_, queue) = again.on_live_update();
        assert!(!queue);
    }

    #[test]
    fn overlay_visibility_respects_mode_tab_and_hotkey() {
        assert!(overlay_should_show(
            true,
            true,
            OverlayDisplayMode::Always,
            true,
            false,
            true
        ));
        assert!(!overlay_should_show(
            true,
            true,
            OverlayDisplayMode::Hold,
            true,
            false,
            true
        ));
        assert!(overlay_should_show(
            true,
            true,
            OverlayDisplayMode::Hold,
            true,
            true,
            true
        ));
        assert!(!overlay_should_show(
            true,
            true,
            OverlayDisplayMode::Never,
            true,
            true,
            true
        ));
        assert!(!overlay_should_show(
            true,
            true,
            OverlayDisplayMode::Always,
            false,
            true,
            true
        ));
        assert!(!overlay_should_show(
            true,
            true,
            OverlayDisplayMode::Always,
            true,
            true,
            false
        ));
        let defaults = AppConfig::default();
        assert_eq!(defaults.gold_diff_mode, OverlayDisplayMode::Hold);
        assert_eq!(defaults.build_overlay_mode, OverlayDisplayMode::Hold);
        assert_eq!(defaults.benchmark_overlay_mode, OverlayDisplayMode::Always);
        assert_eq!(defaults.skill_overlay_mode, OverlayDisplayMode::Always);
        assert_eq!(defaults.trinket_overlay_mode, OverlayDisplayMode::Always);
        assert!(defaults.skill_overlay_enabled);
        assert!(defaults.trinket_overlay_enabled);
        assert_eq!(defaults.skill_bar_scale, 1.0);
    }

    #[test]
    fn skill_trinket_and_benchmark_overlays_have_separate_visibility() {
        let mut gate = OverlayGate {
            overlays_enabled: true,
            feature_enabled: true,
            mode: OverlayDisplayMode::Always,
            tab_held: false,
            session_active: true,
            preview: false,
        };
        assert!(!gate.skill(false));
        assert!(gate.skill(true));
        assert!(!gate.trinket(false));
        assert!(gate.trinket(true));
        assert!(gate.visible());

        gate.mode = OverlayDisplayMode::Hold;
        assert!(!gate.skill(true));
        gate.tab_held = true;
        assert!(gate.skill(false));
        assert!(gate.trinket(false));
        assert!(gate.visible());

        gate.tab_held = false;
        gate.preview = true;
        gate.mode = OverlayDisplayMode::Always;
        assert!(gate.skill(false));
        assert!(gate.trinket(false));

        gate.preview = false;
        gate.feature_enabled = false;
        gate.tab_held = true;
        gate.mode = OverlayDisplayMode::Always;
        assert!(!gate.skill(true));
        assert!(!gate.visible());

        gate.feature_enabled = true;
        gate.session_active = false;
        assert!(!gate.visible());

        gate.session_active = true;
        gate.mode = OverlayDisplayMode::Never;
        assert!(!gate.skill(true));
        assert!(!gate.trinket(true));
        assert!(!gate.visible());
    }

    #[test]
    fn mid_game_build_fetch_runs_once_when_no_build_is_loaded() {
        assert_eq!(
            live_build_fetch_request(true, None, Some(222), Role::Adc),
            Some((222, Role::Adc))
        );
        assert_eq!(
            live_build_fetch_request(true, Some((222, Role::Adc)), Some(222), Role::Adc),
            None
        );
        assert_eq!(
            live_build_fetch_request(false, None, Some(222), Role::Adc),
            None
        );
        assert_eq!(live_build_fetch_request(true, None, None, Role::Mid), None);
        assert_eq!(
            live_build_fetch_request(true, None, Some(103), Role::None),
            Some((103, Role::Mid))
        );
        assert_eq!(
            live_build_fetch_request(true, None, Some(0), Role::Mid),
            None
        );
    }

    #[test]
    fn overlay_icon_prefetch_includes_build_slots_and_trinkets() {
        let build = preview_build();
        let ids = overlay_prefetch_item_ids(Some(&build), Some(3364));
        for id in [1055, 2003, 3031, 6672, 3089, 3340, 3363, 3364] {
            assert!(ids.contains(&id), "missing {id}");
        }
    }

    #[test]
    fn preview_samples_show_a_gold_lead_and_an_affordable_buy() {
        let catalog = preview_item_catalog();
        let state = preview_live_state();
        let snapshot = compute_gold_diff(&state, &catalog, &[]).expect("preview gold");
        assert!(snapshot.order_total_gold > snapshot.chaos_total_gold);
        assert!(snapshot.lanes.iter().any(|lane| lane.is_local_lane));
        let build = preview_build();
        let progress = compute_build_progress(&build, &[1038], 2400.0, &catalog);
        let next = progress.next_buy.expect("next buy");
        assert_eq!(next.item_id, 3031);
        assert!(next.affordable_now);
        assert_eq!(next.remaining_gold, 2300);
    }

    #[test]
    fn live_seat_follows_the_clicked_riot_id() {
        let live = preview_live_state();
        let gold = compute_gold_diff(&live, &preview_item_catalog(), &[]);
        let jinx = RiotId::parse("jinx#na1", Region::Na1).expect("jinx");
        let seat = live_seat_for_profile(&jinx, &live, gold.as_ref(), |id| format!("Item {id}"))
            .expect("jinx seat");
        assert!(seat.is_local);
        assert_eq!(seat.champion, "Jinx");
        assert_eq!(seat.role, "ADC");
        assert_eq!(seat.team, "Blue");
        assert_eq!(seat.queue, "Ranked Solo");
        let score = seat.score.expect("scoreboard");
        assert_eq!(score.kills, 4);
        assert_eq!(score.deaths, 1);
        assert_eq!(score.assists, 6);
        assert_eq!(score.creep_score, 168);
        assert_eq!(score.current_gold, Some(2400));
        assert!(score.gold_per_min.is_some());
        assert!(score.items.iter().any(|item| item.contains("1038")));

        let camille = RiotId::parse("Camille#NA1", Region::Na1).expect("camille");
        let enemy = live_seat_for_profile(&camille, &live, gold.as_ref(), |_| String::new())
            .expect("camille seat");
        assert!(!enemy.is_local);
        assert_eq!(enemy.team, "Red");
        assert_eq!(enemy.role, "TOP");
        assert!(enemy.score.unwrap().current_gold.is_none());

        let other_tag = RiotId::parse("Jinx#EUW", Region::Euw1).expect("other tag");
        assert!(live_seat_for_profile(&other_tag, &live, None, |_| String::new()).is_none());
        assert!(riot_ids_match(
            &jinx,
            &RiotId::parse("Jinx#NA1", Region::Kr).unwrap()
        ));
        assert!(!riot_ids_match(&jinx, &other_tag));
    }

    #[test]
    fn scouting_seat_opens_that_players_dashboard_context() {
        let ahri = RiotId::new("Ahri", "NA1", Region::Na1);
        let scouting = LiveGameScouting {
            queue: QueueType::RankedSolo,
            game_length_secs: 754,
            team_order: vec![yumyum_core::LiveScoutingPlayer {
                riot_id: ahri.clone(),
                champion_id: 103,
                champion_name: "Ahri".into(),
                role: Role::Mid,
                on_role: true,
                rank: Some(RankedEntry {
                    queue: QueueType::RankedSolo,
                    tier: "EMERALD".into(),
                    division: "II".into(),
                    lp: 40,
                    wins: 20,
                    losses: 10,
                }),
                champ_wins: 8,
                champ_losses: 3,
                tags: vec![PlayerTag {
                    label: "Hot streak".into(),
                    tooltip: String::new(),
                    sentiment: TagSentiment::Positive,
                }],
                is_anonymous: false,
            }],
            team_chaos: vec![yumyum_core::LiveScoutingPlayer {
                riot_id: RiotId::new("Bot", "NA1", Region::Na1),
                champion_id: 1,
                champion_name: "Annie".into(),
                role: Role::Mid,
                on_role: false,
                rank: None,
                champ_wins: 0,
                champ_losses: 0,
                tags: Vec::new(),
                is_anonymous: true,
            }],
        };
        let seat = scouting_seat_for_profile(&ahri, &scouting, true).expect("ahri");
        assert_eq!(seat.champion, "Ahri");
        assert_eq!(seat.role, "MID");
        assert_eq!(seat.team, "Blue");
        assert_eq!(seat.clock, "12:34");
        assert_eq!(seat.rank.as_deref(), Some("Emerald II · 40 LP"));
        assert_eq!(seat.champion_record.as_deref(), Some("8W 3L"));
        assert_eq!(seat.on_role, Some(true));
        assert_eq!(seat.tags, vec!["Hot streak".to_string()]);
        assert!(seat.score.is_none());
        let bot = RiotId::new("Bot", "NA1", Region::Na1);
        assert!(scouting_seat_for_profile(&bot, &scouting, false).is_none());
    }

    #[test]
    fn builds_page_tabs_and_matchup_filters_have_stable_labels() {
        assert_eq!(BuildsDetailTab::default(), BuildsDetailTab::Overview);
        assert_eq!(
            BuildsDetailTab::ALL
                .iter()
                .copied()
                .map(BuildsDetailTab::label)
                .collect::<Vec<_>>(),
            ["Build", "Matchups", "Stats & Trends"]
        );
        assert_eq!(BuildsMatchupFilter::default(), BuildsMatchupFilter::All);
        assert_eq!(
            BuildsMatchupFilter::ALL
                .iter()
                .copied()
                .map(BuildsMatchupFilter::label)
                .collect::<Vec<_>>(),
            ["All", "Hard Counters", "Easy Matchups", "Duo Synergies"]
        );
        assert_eq!(BuildsMatchupSort::default(), BuildsMatchupSort::WinRate);
        assert_eq!(
            BuildsMatchupSort::ALL
                .iter()
                .copied()
                .map(BuildsMatchupSort::label)
                .collect::<Vec<_>>(),
            ["Win rate", "Games"]
        );
    }

    fn draft_seat(
        cell_id: i64,
        champion_id: u32,
        pick_intent: u32,
        role: Role,
        is_local: bool,
    ) -> ChampSelectSeat {
        ChampSelectSeat {
            cell_id,
            champion_id,
            pick_intent,
            locked: champion_id != 0,
            is_local,
            role,
        }
    }

    fn ranked_board(
        allies: Vec<ChampSelectSeat>,
        enemies: Vec<ChampSelectSeat>,
    ) -> ChampSelectState {
        ChampSelectState {
            queue: QueueType::RankedSolo,
            allies,
            enemies,
            ..ChampSelectState::default()
        }
    }

    #[test]
    fn matchup_targets_queue_every_draft_champion_on_its_lane() {
        let lanes = [Role::Top, Role::Jungle, Role::Mid, Role::Adc, Role::Support];
        let allies: Vec<_> = lanes
            .iter()
            .enumerate()
            .map(|(index, role)| {
                draft_seat(
                    index as i64,
                    10 + index as u32,
                    0,
                    *role,
                    *role == Role::Mid,
                )
            })
            .collect();
        let enemies: Vec<_> = lanes
            .iter()
            .enumerate()
            .map(|(index, role)| draft_seat(10 + index as i64, 20 + index as u32, 0, *role, false))
            .collect();
        let targets = draft_matchup_targets(
            &ranked_board(allies, enemies),
            None,
            &FxHashMap::default(),
            &FxHashMap::default(),
            false,
        );
        let mut expected = Vec::new();
        for (index, role) in lanes.into_iter().enumerate() {
            expected.push((10 + index as u32, role));
        }
        for (index, role) in lanes.into_iter().enumerate() {
            expected.push((20 + index as u32, role));
        }
        assert_eq!(targets, expected);
        assert_eq!(targets.len(), 10);
    }

    #[test]
    fn matchup_targets_include_hovers_only_when_enabled() {
        let board = ranked_board(
            vec![
                draft_seat(0, 1, 99, Role::Top, false),
                draft_seat(1, 0, 2, Role::Jungle, false),
                draft_seat(2, 0, 0, Role::Mid, true),
            ],
            vec![draft_seat(5, 3, 4, Role::Mid, false)],
        );
        assert_eq!(
            draft_matchup_targets(
                &board,
                None,
                &FxHashMap::default(),
                &FxHashMap::default(),
                true,
            ),
            vec![(1, Role::Top), (2, Role::Jungle), (3, Role::Mid)]
        );
        assert_eq!(
            draft_matchup_targets(
                &board,
                None,
                &FxHashMap::default(),
                &FxHashMap::default(),
                false,
            ),
            vec![(1, Role::Top), (3, Role::Mid)]
        );

        let mut ally_overrides = FxHashMap::default();
        ally_overrides.insert(42, Role::Adc);
        let hover = ranked_board(vec![draft_seat(0, 0, 42, Role::Mid, false)], vec![]);
        assert_eq!(
            draft_matchup_targets(&hover, None, &ally_overrides, &FxHashMap::default(), true),
            vec![(42, Role::Adc)]
        );
        assert!(
            draft_matchup_targets(&hover, None, &ally_overrides, &FxHashMap::default(), false)
                .is_empty()
        );
    }

    #[test]
    fn matchup_targets_apply_local_and_lane_overrides() {
        let allies = vec![
            draft_seat(0, 1, 0, Role::Top, false),
            draft_seat(1, 2, 0, Role::Jungle, false),
            draft_seat(2, 103, 0, Role::Mid, true),
            draft_seat(3, 4, 0, Role::Adc, false),
            draft_seat(4, 5, 0, Role::Support, false),
        ];
        let enemies = vec![
            draft_seat(5, 10, 0, Role::Top, false),
            draft_seat(6, 8, 0, Role::Jungle, false),
            draft_seat(7, 11, 0, Role::Mid, false),
            draft_seat(8, 9, 0, Role::Adc, false),
            draft_seat(9, 12, 0, Role::Support, false),
        ];
        let mut ally_overrides = FxHashMap::default();
        ally_overrides.insert(1, Role::Adc);
        let mut enemy_overrides = FxHashMap::default();
        enemy_overrides.insert(8, Role::Support);
        assert_eq!(
            draft_matchup_targets(
                &ranked_board(allies, enemies),
                Some(Role::Top),
                &ally_overrides,
                &enemy_overrides,
                false,
            ),
            vec![
                (1, Role::Adc),
                (2, Role::Jungle),
                (103, Role::Top),
                (4, Role::Adc),
                (5, Role::Support),
                (10, Role::Top),
                (8, Role::Support),
                (11, Role::Mid),
                (9, Role::Adc),
                (12, Role::Support),
            ]
        );
    }

    #[test]
    fn matchup_targets_queue_aram_champions_as_all() {
        let allies = vec![
            draft_seat(0, 1, 0, Role::Top, true),
            draft_seat(1, 2, 0, Role::Jungle, false),
            draft_seat(2, 3, 0, Role::Mid, false),
            draft_seat(3, 4, 0, Role::Adc, false),
            draft_seat(4, 0, 11, Role::Support, false),
        ];
        let enemies = vec![
            draft_seat(5, 1, 0, Role::Top, false),
            draft_seat(6, 6, 0, Role::Jungle, false),
            draft_seat(7, 7, 0, Role::Mid, false),
            draft_seat(8, 8, 0, Role::Adc, false),
            draft_seat(9, 9, 0, Role::Support, false),
        ];
        let board = ChampSelectState {
            queue: QueueType::Aram,
            allies,
            enemies,
            ..ChampSelectState::default()
        };
        assert_eq!(
            draft_matchup_targets(
                &board,
                Some(Role::Mid),
                &FxHashMap::default(),
                &FxHashMap::default(),
                true,
            ),
            vec![
                (1, Role::All),
                (2, Role::All),
                (3, Role::All),
                (4, Role::All),
                (11, Role::All),
                (6, Role::All),
                (7, Role::All),
                (8, Role::All),
                (9, Role::All),
            ]
        );
        assert_eq!(
            draft_matchup_targets(
                &board,
                Some(Role::Mid),
                &FxHashMap::default(),
                &FxHashMap::default(),
                false,
            ),
            vec![
                (1, Role::All),
                (2, Role::All),
                (3, Role::All),
                (4, Role::All),
                (6, Role::All),
                (7, Role::All),
                (8, Role::All),
                (9, Role::All),
            ]
        );
    }
}
