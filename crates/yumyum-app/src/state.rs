//! Reactive desktop state. Background tasks only enqueue [`AppEvent`]s.
//! The GPUI task applies an event and calls `cx.notify` when something visible changed.

use std::path::PathBuf;
use std::sync::{Arc, RwLock as StdRwLock};

use gpui::Context;
use tokio::runtime::Handle;
use tokio::sync::{RwLock, mpsc, watch};
use yumyum_core::{
    AppConfig, AppHotkey, AppRuntimeEvent, BuildProgress, BuildProvider, ChampionBuild,
    ChampionCatalog, ChampionPoolEntry, DataSourceMode, GameId, GameflowPhase, GoldDiffSnapshot,
    ItemCatalog, ItemEntry, ItemOption, LeagueWindowRect, LiveGameScouting, LiveGameState,
    LiveItem, LivePlayer, LocalSummoner, LpSnapshot, MatchParticipant, MatchSummary,
    OverlayDisplayMode, PlayerProfile, PlayerTag, ProfileProvider, QueueType, RankedEntry, Region,
    RiotId, Role, TagSentiment, TeamSide, ThemeId, compute_build_progress, compute_gold_diff,
    strip_riot_tag,
};
use yumyum_providers::HybridProvider;
use yumyum_riot::LcuClient;
use yumyum_storage::Storage;

use crate::update::{self, UpdateOffer, UpdatePhase};

const POPULAR_CHAMPIONS: &[&str] = &[
    "Ahri", "Jinx", "Yasuo", "Lee Sin", "Thresh", "Kai'Sa", "Ezreal", "Jhin", "Lux", "Zed",
    "Darius", "Vayne", "Caitlyn", "Syndra", "Vi",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppTab {
    Profile,
    LiveGame,
    Builds,
    Settings,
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
    ScoutingReady {
        request: u64,
        result: std::result::Result<Option<LiveGameScouting>, String>,
    },
    BuildsReady {
        request: u64,
        result: std::result::Result<Vec<ChampionBuild>, String>,
    },
    ImportReady(ImportOutcome),
    CatalogReady(String),
    UpdateChecked {
        request: u64,
        result: std::result::Result<UpdateOffer, String>,
    },
    UpdateDownloaded {
        request: u64,
        result: std::result::Result<PathBuf, String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverlayPlan {
    pub anchor: Option<LeagueWindowRect>,
    pub gold_show: bool,
    pub build_show: bool,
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
    pub lane_swaps: Arc<RwLock<Vec<(usize, usize)>>>,
    pub config_tx: watch::Sender<AppConfig>,
    pub ui_tx: mpsc::Sender<AppEvent>,
    pub config: AppConfig,
    pub patch: String,
}

pub(crate) struct AppState {
    pub config: AppConfig,
    pub storage: Storage,
    pub provider: Arc<HybridProvider>,
    pub lcu_slot: Arc<RwLock<Option<LcuClient>>>,
    pub item_catalog: Arc<RwLock<ItemCatalog>>,
    pub champ_catalog: Arc<StdRwLock<ChampionCatalog>>,
    pub lane_swaps: Arc<RwLock<Vec<(usize, usize)>>>,
    pub config_tx: watch::Sender<AppConfig>,
    rt: Handle,
    ui_tx: mpsc::Sender<AppEvent>,

    pub active_tab: AppTab,
    pub active_game: GameId,
    pub client_game: GameId,

    pub local_summoner: Option<LocalSummoner>,
    pub lcu_connected: bool,
    pub gameflow_phase: GameflowPhase,
    pub current_queue: QueueType,
    pub champ_select: Option<yumyum_core::ChampSelectState>,
    pub ddragon_patch: String,

    pub current_profile: Option<PlayerProfile>,
    pub profile_loading: bool,
    pub profile_error: Option<String>,
    pub recent_searches: Vec<RiotId>,
    pub lp_history: Vec<LpSnapshot>,
    pub search_text: String,
    pub search_region: Region,
    pub profile_queue_filter: ProfileQueueFilter,
    pub last_lp_delta: Option<i32>,

    pub live_state: Option<LiveGameState>,
    pub gold_diff: Option<GoldDiffSnapshot>,
    pub live_scouting: Option<LiveGameScouting>,
    pub scouting_loading: bool,
    pub scouting_error: Option<String>,
    pub preview_overlay_mode: bool,

    pub available_builds: Vec<ChampionBuild>,
    pub selected_build_idx: usize,
    pub build_progress: Option<BuildProgress>,
    pub build_loading: bool,
    pub build_error: Option<String>,
    pub import_status: Option<String>,
    pub manual_champion_query: String,
    pub manual_opponent_query: String,
    pub manual_role: Role,
    pub manual_champion_id: Option<u32>,
    pub manual_opponent_id: Option<u32>,

    pub gold_overlay_visible: bool,
    pub build_overlay_visible: bool,
    pub tab_held: bool,
    pub league_window_rect: Option<LeagueWindowRect>,
    pub overlay_repaint_count: u64,

    pub api_key_draft: String,
    pub settings_status: Option<String>,
    pub update_phase: UpdatePhase,
    update_request: u64,

    gold_hotkey_on: bool,
    build_hotkey_on: bool,
    main_toggle_generation: u64,
    hibernate_request: u64,
    profile_request: u64,
    scouting_request: u64,
    build_request: u64,
    last_auto_import_key: Option<String>,
    using_preview_samples: bool,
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
            lane_swaps,
            config_tx,
            ui_tx,
            config,
            patch,
        } = deps;
        let recent_searches = storage
            .get_recent_searches(config.active_game, 8)
            .unwrap_or_default();
        let search_text = match (&config.last_riot_name, &config.last_riot_tag) {
            (Some(name), Some(tag)) if !name.is_empty() && !tag.is_empty() => {
                format!("{name}#{tag}")
            }
            _ => String::new(),
        };
        let api_key_draft = config.riot_api_key.clone().unwrap_or_default();
        let search_region = config.default_region;
        let active_game = config.active_game;
        let mut state = Self {
            config,
            storage,
            provider,
            lcu_slot,
            item_catalog,
            champ_catalog,
            lane_swaps,
            config_tx,
            rt,
            ui_tx,
            active_tab: AppTab::Profile,
            active_game,
            client_game: active_game,
            local_summoner: None,
            lcu_connected: false,
            gameflow_phase: GameflowPhase::None,
            current_queue: QueueType::RankedSolo,
            champ_select: None,
            ddragon_patch: patch,
            current_profile: None,
            profile_loading: false,
            profile_error: None,
            recent_searches,
            lp_history: Vec::new(),
            search_text,
            search_region,
            profile_queue_filter: ProfileQueueFilter::All,
            last_lp_delta: None,
            live_state: None,
            gold_diff: None,
            live_scouting: None,
            scouting_loading: false,
            scouting_error: None,
            preview_overlay_mode: false,
            available_builds: Vec::new(),
            selected_build_idx: 0,
            build_progress: None,
            build_loading: false,
            build_error: None,
            import_status: None,
            manual_champion_query: String::new(),
            manual_opponent_query: String::new(),
            manual_role: Role::Mid,
            manual_champion_id: None,
            manual_opponent_id: None,
            gold_overlay_visible: false,
            build_overlay_visible: false,
            tab_held: false,
            league_window_rect: None,
            overlay_repaint_count: 0,
            api_key_draft,
            settings_status: None,
            update_phase: UpdatePhase::Idle,
            update_request: 0,
            gold_hotkey_on: true,
            build_hotkey_on: true,
            main_toggle_generation: 0,
            hibernate_request: 0,
            profile_request: 0,
            scouting_request: 0,
            build_request: 0,
            last_auto_import_key: None,
            using_preview_samples: false,
        };
        state.refresh_overlay_flags();
        state
    }

    pub fn apply(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        let mut quit = false;
        let change = match event {
            AppEvent::Runtime(event) => self.apply_runtime(event),
            AppEvent::ProfileReady { request, result } => self.apply_profile(request, result),
            AppEvent::ScoutingReady { request, result } => self.apply_scouting(request, result),
            AppEvent::BuildsReady { request, result } => self.apply_builds(request, result),
            AppEvent::ImportReady(outcome) => self.apply_import(outcome),
            AppEvent::CatalogReady(patch) => self.apply_catalog(patch),
            AppEvent::UpdateChecked { request, result } => {
                self.apply_update_checked(request, result)
            }
            AppEvent::UpdateDownloaded { request, result } => {
                let (change, should_quit) = self.apply_update_downloaded(request, result);
                quit = should_quit;
                change
            }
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
        if !self.config.overlays_enabled {
            return false;
        }
        let gold =
            self.config.gold_diff_enabled && self.config.gold_diff_mode == OverlayDisplayMode::Hold;
        let build = self.config.build_overlay_enabled
            && self.config.build_overlay_mode == OverlayDisplayMode::Hold;
        gold || build
    }

    pub fn overlay_plan(&self) -> OverlayPlan {
        let anchor = self.overlay_anchor();
        OverlayPlan {
            gold_show: self.gold_overlay_visible && anchor.is_some(),
            build_show: self.build_overlay_visible && anchor.is_some(),
            anchor,
        }
    }

    pub fn set_tab(&mut self, tab: AppTab, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        self.finish(Change::Desktop, cx);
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

    pub fn load_sample_profile(&mut self, cx: &mut Context<Self>) {
        let riot_id = RiotId::parse(&self.search_text, self.search_region)
            .unwrap_or_else(|| RiotId::new("Yuma", "EUW", self.search_region));
        self.profile_loading = false;
        self.profile_error = None;
        self.profile_queue_filter = ProfileQueueFilter::All;
        self.current_profile = Some(demo_profile(&riot_id));
        self.lp_history = demo_lp_history(&riot_id);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_game(&mut self, game: GameId, cx: &mut Context<Self>) {
        if self.active_game == game {
            return;
        }
        self.active_game = game;
        self.config.active_game = game;
        self.current_profile = None;
        self.lp_history.clear();
        self.profile_error = None;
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

    pub fn set_champion_query(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.manual_champion_query = text.into();
        self.finish(Change::Desktop, cx);
    }

    pub fn set_opponent_query(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.manual_opponent_query = text.into();
        self.finish(Change::Desktop, cx);
    }

    pub fn search_profile(&mut self, cx: &mut Context<Self>) {
        let Some(riot_id) = RiotId::parse(&self.search_text, self.search_region) else {
            self.profile_error = Some("Enter a Riot ID as Name#TAG.".into());
            self.profile_loading = false;
            self.finish(Change::Desktop, cx);
            return;
        };
        self.queue_profile_fetch(riot_id);
        self.finish(Change::Desktop, cx);
    }

    pub fn refresh_profile(&mut self, cx: &mut Context<Self>) {
        let riot_id = self
            .current_profile
            .as_ref()
            .map(|profile| profile.riot_id.clone())
            .or_else(|| RiotId::parse(&self.search_text, self.search_region));
        let Some(riot_id) = riot_id else {
            self.profile_error = Some("Search a Name#TAG before refreshing.".into());
            self.finish(Change::Desktop, cx);
            return;
        };
        self.queue_profile_fetch(riot_id);
        self.finish(Change::Desktop, cx);
    }

    pub fn open_recent(&mut self, riot_id: RiotId, cx: &mut Context<Self>) {
        self.search_text = riot_id.display();
        self.search_region = riot_id.region;
        self.active_tab = AppTab::Profile;
        self.queue_profile_fetch(riot_id);
        self.finish(Change::Desktop, cx);
    }

    pub fn fetch_live_scouting(&mut self, cx: &mut Context<Self>) {
        let target = self
            .local_summoner
            .as_ref()
            .map(|summoner| summoner.riot_id.clone())
            .or_else(|| {
                self.current_profile
                    .as_ref()
                    .map(|profile| profile.riot_id.clone())
            })
            .or_else(|| RiotId::parse(&self.search_text, self.search_region));
        let Some(riot_id) = target else {
            self.scouting_error =
                Some("Search a player or connect to the League client first.".into());
            self.finish(Change::Desktop, cx);
            return;
        };
        self.queue_scouting(riot_id);
        self.finish(Change::Desktop, cx);
    }

    pub fn set_manual_role(&mut self, role: Role, cx: &mut Context<Self>) {
        self.manual_role = role;
        if let Some(champion_id) = self.manual_champion_id {
            let opponent = self.manual_opponent_id;
            self.queue_build_fetch(champion_id, role, opponent);
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn select_champion(&mut self, champion_id: u32, cx: &mut Context<Self>) {
        self.manual_champion_id = Some(champion_id);
        self.manual_champion_query = self.champion_name(champion_id);
        let role = self.lane_role();
        let opponent = self.manual_opponent_id;
        self.queue_build_fetch(champion_id, role, opponent);
        self.finish(Change::Desktop, cx);
    }

    pub fn load_manual_build(&mut self, cx: &mut Context<Self>) {
        let Some(champion_id) = self.find_champion_id(&self.manual_champion_query) else {
            self.build_error = Some("Pick a champion from the list.".into());
            self.finish(Change::Desktop, cx);
            return;
        };
        let opponent = if self.manual_opponent_query.trim().is_empty() {
            None
        } else {
            self.find_champion_id(&self.manual_opponent_query)
        };
        if !self.manual_opponent_query.trim().is_empty() && opponent.is_none() {
            self.build_error = Some("Opponent name didn't match one champion.".into());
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
        if index >= self.available_builds.len() || index == self.selected_build_idx {
            return;
        }
        self.selected_build_idx = index;
        self.recompute_build_progress();
        self.finish(Change::Overlay, cx);
    }

    pub fn import_now(&mut self, mut request: ImportRequest, cx: &mut Context<Self>) {
        let Some(build) = self.available_builds.get(self.selected_build_idx).cloned() else {
            self.import_status = Some("Select a build first.".into());
            self.finish(Change::Desktop, cx);
            return;
        };
        request.automatic = false;
        self.queue_import(request, build);
        self.finish(Change::Desktop, cx);
    }

    pub fn toggle_lane_swap(&mut self, index: usize, cx: &mut Context<Self>) {
        let swaps = self.mutate_lane_swaps(index);
        self.recompute_gold_with(&swaps);
        self.finish(Change::Overlay, cx);
    }

    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_overlay_mode = !self.preview_overlay_mode;
        if self.preview_overlay_mode {
            if self.live_state.is_none() || self.using_preview_samples {
                self.install_preview_samples();
            }
        } else if self.using_preview_samples {
            self.clear_live_session();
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
        match self.persist_config() {
            Ok(()) => {
                self.settings_status =
                    Some("Saved. Data source, API key, and poll interval are live.".into());
            }
            Err(err) => {
                self.settings_status = Some(format!("Couldn't save settings: {err}"));
            }
        }
        self.finish(Change::Desktop, cx);
    }

    pub fn check_for_updates(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if matches!(self.update_phase, UpdatePhase::Downloading(_)) {
            return;
        }
        if matches!(self.update_phase, UpdatePhase::Checking { quiet: false }) {
            return;
        }
        if quiet && matches!(self.update_phase, UpdatePhase::Checking { quiet: true }) {
            return;
        }
        self.update_request = self.update_request.wrapping_add(1);
        let request = self.update_request;
        self.update_phase = UpdatePhase::Checking { quiet };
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
        if update::phase_busy(&self.update_phase) || !update::phase_can_install(&self.update_phase)
        {
            return;
        }
        let Some(offer) = update::phase_offer(&self.update_phase).cloned() else {
            return;
        };
        self.update_request = self.update_request.wrapping_add(1);
        let request = self.update_request;
        self.update_phase = UpdatePhase::Downloading(offer.clone());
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
        let retry = update::phase_offer(&self.update_phase).cloned();
        self.update_phase = UpdatePhase::Failed { message, retry };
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

    pub fn champion_name(&self, id: u32) -> String {
        self.champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .name(id)
            .to_string()
    }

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
        if self.using_preview_samples || self.preview_overlay_mode {
            let label = format_item(&preview_item_catalog(), id);
            if label != "Unknown Item" {
                return label;
            }
        }
        format!("Item {id}")
    }

    fn apply_runtime(&mut self, event: AppRuntimeEvent) -> Change {
        match event {
            AppRuntimeEvent::LcuConnected(summoner) => {
                let riot_id = summoner.riot_id.clone();
                let fetch = self.current_profile.is_none() && !self.profile_loading;
                self.local_summoner = Some(summoner);
                self.lcu_connected = true;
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
                self.lcu_connected = false;
                Change::Desktop
            }
            AppRuntimeEvent::GameflowChanged {
                phase,
                queue,
                game_id,
            } => {
                self.gameflow_phase = phase;
                self.client_game = game_id;
                if queue != QueueType::Other(0) {
                    self.current_queue = queue;
                }
                if phase != GameflowPhase::ChampSelect {
                    self.champ_select = None;
                }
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
                self.champ_select = Some(champ_select);
                Change::Overlay
            }
            AppRuntimeEvent::LiveGameUpdated { state, gold_diff } => {
                self.using_preview_samples = false;
                self.live_state = Some(state);
                self.gold_diff = gold_diff;
                self.recompute_build_progress();
                Change::Overlay
            }
            AppRuntimeEvent::LiveGameEnded => {
                if self.preview_overlay_mode {
                    self.install_preview_samples();
                } else {
                    self.clear_live_session();
                    self.live_scouting = None;
                }
                Change::Overlay
            }
            AppRuntimeEvent::RankedLpNotification { delta } => {
                self.last_lp_delta = Some(delta);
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
        if request != self.profile_request {
            return Change::Silent;
        }
        self.profile_loading = false;
        match result {
            Ok(bundle) => {
                self.search_text = bundle.profile.riot_id.display();
                self.search_region = bundle.profile.riot_id.region;
                self.config.last_riot_name = Some(bundle.profile.riot_id.game_name.clone());
                self.config.last_riot_tag = Some(bundle.profile.riot_id.tag_line.clone());
                self.config.default_region = bundle.profile.riot_id.region;
                self.current_profile = Some(bundle.profile);
                self.lp_history = bundle.lp_history;
                self.recent_searches = bundle.recent;
                self.profile_error = None;
                if let Err(err) = self.persist_config() {
                    self.settings_status = Some(format!("Couldn't save settings: {err}"));
                }
                Change::Desktop
            }
            Err(err) => {
                self.profile_error = Some(err);
                Change::Desktop
            }
        }
    }

    fn apply_scouting(
        &mut self,
        request: u64,
        result: std::result::Result<Option<LiveGameScouting>, String>,
    ) -> Change {
        if request != self.scouting_request {
            return Change::Silent;
        }
        self.scouting_loading = false;
        match result {
            Ok(scouting) => {
                self.live_scouting = scouting;
                self.scouting_error = None;
                Change::Desktop
            }
            Err(err) => {
                self.scouting_error = Some(err);
                Change::Desktop
            }
        }
    }

    fn apply_builds(
        &mut self,
        request: u64,
        result: std::result::Result<Vec<ChampionBuild>, String>,
    ) -> Change {
        if request != self.build_request {
            return Change::Silent;
        }
        self.build_loading = false;
        match result {
            Ok(builds) => {
                self.available_builds = builds;
                if self.selected_build_idx >= self.available_builds.len() {
                    self.selected_build_idx = 0;
                }
                self.build_error = None;
                self.recompute_build_progress();
                self.maybe_auto_import();
                Change::Overlay
            }
            Err(err) => {
                self.build_error = Some(err);
                Change::Desktop
            }
        }
    }

    fn apply_import(&mut self, outcome: ImportOutcome) -> Change {
        if outcome.automatic && !outcome.ok {
            self.last_auto_import_key = None;
        }
        self.import_status = Some(outcome.message);
        Change::Desktop
    }

    fn apply_catalog(&mut self, patch: String) -> Change {
        self.ddragon_patch = patch;
        self.recompute_gold();
        self.recompute_build_progress();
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
        if request != self.update_request {
            return Change::Silent;
        }
        let quiet = matches!(self.update_phase, UpdatePhase::Checking { quiet: true });
        match result {
            Ok(offer) => self.update_phase = UpdatePhase::Ready(offer),
            Err(_) if quiet => self.update_phase = UpdatePhase::Idle,
            Err(message) => {
                self.update_phase = UpdatePhase::Failed {
                    message,
                    retry: None,
                }
            }
        }
        Change::Desktop
    }

    fn apply_update_downloaded(
        &mut self,
        request: u64,
        result: std::result::Result<PathBuf, String>,
    ) -> (Change, bool) {
        if request != self.update_request {
            return (Change::Silent, false);
        }
        let retry = match &self.update_phase {
            UpdatePhase::Downloading(offer) => Some(offer.clone()),
            _ => None,
        };
        match result {
            Ok(path) => match update::schedule_relaunch(&path) {
                Ok(()) => (Change::Desktop, true),
                Err(message) => {
                    self.update_phase = UpdatePhase::Failed { message, retry };
                    (Change::Desktop, false)
                }
            },
            Err(message) => {
                self.update_phase = UpdatePhase::Failed { message, retry };
                (Change::Desktop, false)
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
        self.profile_request = self.profile_request.wrapping_add(1);
        let request = self.profile_request;
        self.profile_loading = true;
        self.profile_error = None;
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
        self.scouting_request = self.scouting_request.wrapping_add(1);
        let request = self.scouting_request;
        self.scouting_loading = true;
        self.scouting_error = None;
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

    fn queue_build_fetch(&mut self, champion_id: u32, role: Role, opponent: Option<u32>) {
        self.build_request = self.build_request.wrapping_add(1);
        let request = self.build_request;
        self.build_loading = true;
        self.build_error = None;
        let provider = Arc::clone(&self.provider);
        let queue = self.build_queue();
        let rank = self.config.build_rank_bucket;
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = provider
                .fetch_builds(champion_id, role, queue, opponent, rank)
                .await
                .map_err(|err| err.to_string());
            let _ = tx.send(AppEvent::BuildsReady { request, result }).await;
        });
    }

    fn queue_import(&mut self, request: ImportRequest, build: ChampionBuild) {
        self.import_status = Some("Importing into the League client...".into());
        let slot = Arc::clone(&self.lcu_slot);
        let flash_on_f = self.config.flash_on_f;
        let swap_other = self.config.swap_other_spells;
        let level = self
            .local_summoner
            .as_ref()
            .map(|summoner| summoner.summoner_level)
            .unwrap_or(30);
        let account = self
            .local_summoner
            .as_ref()
            .map(|summoner| summoner.account_id);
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
        let Some(build) = self.available_builds.get(self.selected_build_idx).cloned() else {
            return;
        };
        let key = build.import_key();
        if self.last_auto_import_key.as_deref() == Some(key.as_str()) {
            return;
        }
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
        let Some(state) = self.live_state.clone() else {
            return;
        };
        let snapshot = self.with_catalog(|catalog| compute_gold_diff(&state, catalog, swaps));
        if let Some(snapshot) = snapshot {
            self.gold_diff = snapshot;
        }
    }

    fn recompute_build_progress(&mut self) {
        let Some(build) = self.available_builds.get(self.selected_build_idx).cloned() else {
            if !self.using_preview_samples {
                self.build_progress = None;
            }
            return;
        };
        let Some(live) = self.live_state.clone() else {
            return;
        };
        let owned = owned_item_ids(&live);
        let gold = live.active_player_current_gold;
        self.build_progress =
            self.with_catalog(|catalog| compute_build_progress(&build, &owned, gold, catalog));
    }

    fn with_catalog<T>(&self, compute: impl FnOnce(&ItemCatalog) -> T) -> Option<T> {
        if let Ok(catalog) = self.item_catalog.try_read() {
            if (self.using_preview_samples || self.preview_overlay_mode)
                && catalog.total_gold(3031) == 0
            {
                return Some(compute(&preview_item_catalog()));
            }
            return Some(compute(&catalog));
        }
        if self.using_preview_samples || self.preview_overlay_mode {
            Some(compute(&preview_item_catalog()))
        } else {
            None
        }
    }

    fn refresh_overlay_flags(&mut self) {
        let in_foreground = self.preview_overlay_mode || self.league_is_foreground();
        let effective_tab = self.tab_held || self.preview_overlay_mode;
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
    }

    fn bump_overlay_repaint(&mut self) {
        if self.gold_overlay_visible || self.build_overlay_visible {
            self.overlay_repaint_count = self.overlay_repaint_count.saturating_add(1);
        }
    }

    fn session_active(&self) -> bool {
        self.preview_overlay_mode || self.gameflow_phase.is_in_game() || self.live_state.is_some()
    }

    fn overlay_anchor(&self) -> Option<LeagueWindowRect> {
        if let Some(rect) = self.league_window_rect {
            return Some(rect);
        }
        if self.preview_overlay_mode || self.using_preview_samples {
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
        if let Some(champ_select) = &self.champ_select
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

    fn clear_live_session(&mut self) {
        self.live_state = None;
        self.gold_diff = None;
        self.build_progress = None;
        self.using_preview_samples = false;
    }

    fn install_preview_samples(&mut self) {
        self.using_preview_samples = true;
        self.live_state = Some(preview_live_state());
        self.available_builds = vec![preview_build()];
        self.selected_build_idx = 0;
        self.manual_champion_query = "Jinx".into();
        self.manual_champion_id = Some(222);
        self.manual_role = Role::Adc;
        self.manual_opponent_query.clear();
        self.manual_opponent_id = None;
        self.build_error = None;
        self.recompute_gold();
        self.recompute_build_progress();
    }

    fn persist_config(&mut self) -> std::result::Result<(), String> {
        self.config.active_game = self.active_game;
        self.config.default_region = self.search_region;
        self.provider
            .set_data_source_mode(self.config.data_source_mode);
        self.provider
            .set_riot_api_key(self.config.riot_api_key.clone());
        let _ = self.config_tx.send(self.config.clone());
        self.storage
            .save_config(&self.config)
            .map_err(|err| err.to_string())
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

fn demo_profile(riot_id: &RiotId) -> PlayerProfile {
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
            creation_epoch_ms: 1_765_400_000_000,
            items: vec![3157, 3089, 3020, 6655, 4645, 3135, 3364],
            lp_delta: Some(24),
            carry_score: Some(92),
            participants: vec![MatchParticipant {
                riot_name: riot_id.game_name.clone(),
                tag_line: riot_id.tag_line.clone(),
                champion_id: 103,
                champion_name: "Ahri".into(),
                team_id: 100,
                role: Role::Mid,
            }],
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
            creation_epoch_ms: 1_765_395_000_000,
            items: vec![3031, 3085, 3006, 3036, 3072, 3363],
            lp_delta: Some(22),
            carry_score: Some(88),
            participants: vec![],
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
            creation_epoch_ms: 1_765_390_000_000,
            items: vec![6655, 3157, 3020, 4645],
            lp_delta: Some(-18),
            carry_score: Some(74),
            participants: vec![],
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
            creation_epoch_ms: 1_765_385_000_000,
            items: vec![6655, 3089, 4645, 3157, 3020],
            lp_delta: None,
            carry_score: Some(95),
            participants: vec![],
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
                label: "Hot Streak (3W)".into(),
                tooltip: "Won the last 3 ranked games".into(),
                sentiment: TagSentiment::Positive,
            },
            PlayerTag {
                label: "Ahri Main".into(),
                tooltip: "64.6% win rate over 48 games".into(),
                sentiment: TagSentiment::Positive,
            },
            PlayerTag {
                label: "High CS (7.6/m)".into(),
                tooltip: "Consistently out-farms lane opponents".into(),
                sentiment: TagSentiment::Neutral,
            },
        ],
        source_label: "Demo Snapshot".into(),
        updated_at_epoch: 1_765_400_000,
    }
}

fn demo_lp_history(riot_id: &RiotId) -> Vec<LpSnapshot> {
    let key = riot_id.display();
    vec![
        LpSnapshot {
            puuid_or_key: key.clone(),
            game_id: GameId::Lol,
            queue_id: 420,
            tier: "EMERALD".into(),
            division: "II".into(),
            lp: 64,
            wins: 72,
            losses: 54,
            recorded_at_epoch: 1_765_400_000,
        },
        LpSnapshot {
            puuid_or_key: key,
            game_id: GameId::Lol,
            queue_id: 420,
            tier: "EMERALD".into(),
            division: "II".into(),
            lp: 40,
            wins: 71,
            losses: 54,
            recorded_at_epoch: 1_765_395_000,
        },
    ]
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
        match storage.get_lp_history(game, &key, queue.queue_id(), 12) {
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
                &[(1038, 1)],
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
