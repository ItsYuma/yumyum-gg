//! Pure app state machines. No GPUI window, no network, no clock of their own.
//!
//! Each type makes the old parallel flags mutually exclusive and exposes the
//! transitions `AppState` used to perform inline.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use yumyum_core::{
    ChampSelectState, ChampionBuild, ChampionMatchupIntel, DraftMatrixIndex, GameflowPhase,
    GoldDiffSnapshot, LiveBenchmark, LiveGameState, LiveWinProbability, LocalMasteryEntry,
    LocalSummoner, PostGameLpState, PostGameSummary, RankedEntry, Role, SkillAndTrinketAdvice,
    patch_family, same_patch,
};

use crate::state::AppTab;

const MATRIX_NOT_LOADED: &str = "Not loaded (using OP.GG MCP)";

pub(crate) fn matrix_status_text(index: &DraftMatrixIndex) -> String {
    let summary = index.summary();
    format!(
        "Patch {} · {} matches · {} pairs",
        summary.patch, summary.matches_analyzed, summary.pair_count
    )
}

// --- async loads -------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum LoadPhase {
    #[default]
    Idle,
    Loading {
        request: u64,
    },
    Failed(String),
}

/// Cached value plus a load phase. `Loading` and `Failed` cannot both be set.
/// A newer `begin` invalidates an in-flight response. `fail` does not bump the
/// request id, so a response already issued can still land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AsyncSlot<T> {
    data: Option<T>,
    phase: LoadPhase,
    latest: u64,
}

impl<T> Default for AsyncSlot<T> {
    fn default() -> Self {
        Self {
            data: None,
            phase: LoadPhase::Idle,
            latest: 0,
        }
    }
}

impl<T> AsyncSlot<T> {
    pub(crate) fn data(&self) -> Option<&T> {
        self.data.as_ref()
    }

    pub(crate) fn data_mut(&mut self) -> Option<&mut T> {
        self.data.as_mut()
    }

    pub(crate) fn is_loading(&self) -> bool {
        matches!(self.phase, LoadPhase::Loading { .. })
    }

    pub(crate) fn error(&self) -> Option<&str> {
        match &self.phase {
            LoadPhase::Failed(message) => Some(message),
            LoadPhase::Idle | LoadPhase::Loading { .. } => None,
        }
    }

    pub(crate) fn is_current(&self, request: u64) -> bool {
        request == self.latest
    }

    pub(crate) fn begin(&mut self) -> u64 {
        self.latest = self.latest.wrapping_add(1);
        let request = self.latest;
        self.phase = LoadPhase::Loading { request };
        request
    }

    /// Skips the fetch when data is already present or a request is in flight, unless `force`.
    pub(crate) fn begin_if_needed(&mut self, force: bool) -> Option<u64> {
        if !force && (self.data.is_some() || self.is_loading()) {
            return None;
        }
        Some(self.begin())
    }

    pub(crate) fn finish(&mut self, request: u64, result: Result<T, String>) -> bool {
        if !self.is_current(request) {
            return false;
        }
        match result {
            Ok(value) => self.set_ready(value),
            Err(message) => self.fail(message),
        }
        true
    }

    pub(crate) fn set_ready(&mut self, value: T) {
        self.data = Some(value);
        self.phase = LoadPhase::Idle;
    }

    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        self.phase = LoadPhase::Failed(message.into());
    }

    pub(crate) fn clear_data(&mut self) {
        self.data = None;
    }

    pub(crate) fn clear_error(&mut self) {
        if matches!(self.phase, LoadPhase::Failed(_)) {
            self.phase = LoadPhase::Idle;
        }
    }

    /// Drops the in-flight flag without writing data or an error.
    pub(crate) fn abandon(&mut self) {
        if self.is_loading() {
            self.phase = LoadPhase::Idle;
        }
    }

    pub(crate) fn complete_absent(&mut self) {
        self.data = None;
        self.phase = LoadPhase::Idle;
    }
}

/// Build list plus the selected row. The index is clamped whenever a fetch succeeds.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct BuildLoadState {
    slot: AsyncSlot<Vec<ChampionBuild>>,
    selected: usize,
}

impl BuildLoadState {
    pub(crate) fn builds(&self) -> &[ChampionBuild] {
        self.slot.data().map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn selected_index(&self) -> usize {
        self.selected
    }

    pub(crate) fn selected(&self) -> Option<&ChampionBuild> {
        self.builds().get(self.selected)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.builds().is_empty()
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.slot.is_loading()
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.slot.error()
    }

    pub(crate) fn begin(&mut self) -> u64 {
        self.slot.begin()
    }

    pub(crate) fn finish(
        &mut self,
        request: u64,
        result: Result<Vec<ChampionBuild>, String>,
    ) -> bool {
        if !self.slot.finish(request, result) {
            return false;
        }
        if self.slot.error().is_none() {
            self.clamp_selected();
        }
        true
    }

    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        self.slot.fail(message);
    }

    pub(crate) fn clear_error(&mut self) {
        self.slot.clear_error();
    }

    pub(crate) fn clear_builds(&mut self) {
        self.slot.clear_data();
        self.selected = 0;
    }

    pub(crate) fn install(&mut self, builds: Vec<ChampionBuild>) {
        self.slot.set_ready(builds);
        self.selected = 0;
    }

    /// Returns false when `index` is out of range or already selected.
    pub(crate) fn select(&mut self, index: usize) -> bool {
        if index >= self.builds().len() || index == self.selected {
            return false;
        }
        self.selected = index;
        true
    }

    fn clamp_selected(&mut self) {
        if self.selected >= self.builds().len() {
            self.selected = 0;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum AttemptedLoadPhase {
    #[default]
    Untried,
    Loading {
        request: u64,
    },
    Ready,
    Failed(String),
}

/// Draft meta: `Untried` is the only phase a non-forced fetch will start from,
/// unless a refresh raced an in-flight failure that stored no table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttemptedAsyncSlot<T> {
    data: Option<T>,
    phase: AttemptedLoadPhase,
    latest: u64,
    /// Set when refresh is requested while a fetch is already running.
    /// A failure with no cached table then counts as untried for the next quiet fetch.
    retry_if_empty_fail: bool,
}

impl<T> Default for AttemptedAsyncSlot<T> {
    fn default() -> Self {
        Self {
            data: None,
            phase: AttemptedLoadPhase::Untried,
            latest: 0,
            retry_if_empty_fail: false,
        }
    }
}

impl<T> AttemptedAsyncSlot<T> {
    pub(crate) fn data(&self) -> Option<&T> {
        self.data.as_ref()
    }

    pub(crate) fn is_loading(&self) -> bool {
        matches!(self.phase, AttemptedLoadPhase::Loading { .. })
    }

    pub(crate) fn error(&self) -> Option<&str> {
        match &self.phase {
            AttemptedLoadPhase::Failed(message) => Some(message),
            AttemptedLoadPhase::Untried
            | AttemptedLoadPhase::Loading { .. }
            | AttemptedLoadPhase::Ready => None,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn phase(&self) -> &AttemptedLoadPhase {
        &self.phase
    }

    pub(crate) fn prepare_refresh(&mut self) {
        if self.is_loading() {
            self.retry_if_empty_fail = true;
        } else {
            self.phase = AttemptedLoadPhase::Untried;
            self.retry_if_empty_fail = false;
        }
    }

    pub(crate) fn begin(&mut self, force: bool) -> Option<u64> {
        if self.is_loading() {
            if force {
                self.retry_if_empty_fail = true;
            }
            return None;
        }
        let attempted = !matches!(self.phase, AttemptedLoadPhase::Untried);
        let retry = self.retry_if_empty_fail && self.data.is_none();
        if !force && (self.data.is_some() || attempted) && !retry {
            return None;
        }
        self.retry_if_empty_fail = false;
        self.latest = self.latest.wrapping_add(1);
        let request = self.latest;
        self.phase = AttemptedLoadPhase::Loading { request };
        Some(request)
    }

    pub(crate) fn finish(&mut self, request: u64, result: Result<T, String>) -> bool {
        let AttemptedLoadPhase::Loading { request: current } = self.phase else {
            return false;
        };
        if request != current {
            return false;
        }
        match result {
            Ok(value) => {
                self.data = Some(value);
                self.phase = AttemptedLoadPhase::Ready;
                self.retry_if_empty_fail = false;
            }
            Err(message) => {
                let retry = self.retry_if_empty_fail && self.data.is_none();
                self.phase = AttemptedLoadPhase::Failed(message);
                self.retry_if_empty_fail = retry;
            }
        }
        true
    }
}

// --- draft roster & matchups -------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RosterFetchPhase {
    #[default]
    Untried,
    Loading {
        request: u64,
    },
    Settled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftRosterState {
    phase: RosterFetchPhase,
    latest: u64,
    owned: Option<FxHashSet<u32>>,
    mastery: Vec<LocalMasteryEntry>,
}

impl Default for DraftRosterState {
    fn default() -> Self {
        Self {
            phase: RosterFetchPhase::Untried,
            latest: 0,
            owned: None,
            mastery: Vec::new(),
        }
    }
}

impl DraftRosterState {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn phase(&self) -> RosterFetchPhase {
        self.phase
    }

    pub(crate) fn owned(&self) -> Option<&FxHashSet<u32>> {
        self.owned.as_ref()
    }

    pub(crate) fn mastery(&self) -> &[LocalMasteryEntry] {
        &self.mastery
    }

    pub(crate) fn begin_if_needed(&mut self) -> Option<u64> {
        if !matches!(self.phase, RosterFetchPhase::Untried) {
            return None;
        }
        self.latest = self.latest.wrapping_add(1);
        let request = self.latest;
        self.phase = RosterFetchPhase::Loading { request };
        Some(request)
    }

    /// Leaving champ select forgets the attempt. Cached ownership and mastery stay.
    /// An in-flight response is then stale.
    pub(crate) fn reset_for_new_lobby(&mut self) {
        self.phase = RosterFetchPhase::Untried;
    }

    pub(crate) fn finish(
        &mut self,
        request: u64,
        owned: Result<Vec<u32>, String>,
        mastery: Result<Vec<LocalMasteryEntry>, String>,
    ) -> bool {
        let RosterFetchPhase::Loading { request: current } = self.phase else {
            return false;
        };
        if request != current {
            return false;
        }
        if let Ok(ids) = owned {
            self.owned = Some(ids.into_iter().collect());
        }
        if let Ok(rows) = mastery {
            self.mastery = rows;
        }
        self.phase = RosterFetchPhase::Settled;
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MatchupFetchState {
    InFlight,
    Ready(Box<ChampionMatchupIntel>),
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct DraftMatchupCache {
    entries: FxHashMap<(u32, Role), MatchupFetchState>,
}

impl DraftMatchupCache {
    pub(crate) fn try_begin(&mut self, key: (u32, Role)) -> bool {
        if self.entries.contains_key(&key) {
            return false;
        }
        self.entries.insert(key, MatchupFetchState::InFlight);
        true
    }

    pub(crate) fn finish(
        &mut self,
        key: (u32, Role),
        result: Result<ChampionMatchupIntel, String>,
    ) {
        let state = match result {
            Ok(intel) => MatchupFetchState::Ready(Box::new(intel)),
            Err(_) => MatchupFetchState::Failed,
        };
        self.entries.insert(key, state);
    }

    /// Drops ready and failed rows. In-flight keys stay so a late response still applies
    /// and a second fetch is not started.
    pub(crate) fn clear_for_refresh(&mut self) {
        self.entries
            .retain(|_, state| matches!(state, MatchupFetchState::InFlight));
    }

    pub(crate) fn ready_values(&self) -> Vec<ChampionMatchupIntel> {
        self.entries
            .values()
            .filter_map(|state| match state {
                MatchupFetchState::Ready(intel) => Some((**intel).clone()),
                MatchupFetchState::InFlight | MatchupFetchState::Failed => None,
            })
            .collect()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn get(&self, key: &(u32, Role)) -> Option<&MatchupFetchState> {
        self.entries.get(key)
    }
}

// --- match detail & matrix ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum MatchDetailLoadState {
    #[default]
    Idle,
    Loading {
        match_id: String,
    },
    Failed {
        match_id: String,
        message: String,
    },
}

impl MatchDetailLoadState {
    pub(crate) fn begin(&mut self, match_id: impl Into<String>) {
        *self = Self::Loading {
            match_id: match_id.into(),
        };
    }

    pub(crate) fn finish_ok(&mut self, match_id: &str) {
        match self {
            Self::Loading { match_id: current } if current == match_id => *self = Self::Idle,
            Self::Failed { .. } => *self = Self::Idle,
            Self::Idle | Self::Loading { .. } => {}
        }
    }

    pub(crate) fn finish_err(&mut self, match_id: &str, message: impl Into<String>, report: bool) {
        if report {
            *self = Self::Failed {
                match_id: match_id.to_string(),
                message: message.into(),
            };
            return;
        }
        if self.is_loading_match(match_id) {
            *self = Self::Idle;
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::Idle;
    }

    pub(crate) fn clear_error(&mut self) {
        if matches!(self, Self::Failed { .. }) {
            *self = Self::Idle;
        }
    }

    pub(crate) fn is_loading_match(&self, match_id: &str) -> bool {
        matches!(self, Self::Loading { match_id: current } if current == match_id)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn loading_id(&self) -> Option<&str> {
        match self {
            Self::Loading { match_id } => Some(match_id),
            Self::Idle | Self::Failed { .. } => None,
        }
    }

    pub(crate) fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { message, .. } => Some(message),
            Self::Idle | Self::Loading { .. } => None,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn error_for_match(&self, match_id: &str) -> Option<&str> {
        match self {
            Self::Failed {
                match_id: current,
                message,
            } if current == match_id => Some(message),
            Self::Failed { .. } | Self::Idle | Self::Loading { .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LoadedDraftMatrix {
    pub index: Arc<DraftMatrixIndex>,
    pub source: String,
    pub status: String,
    pub fetched_at_epoch: i64,
}

#[derive(Debug, Clone)]
pub(crate) enum DraftMatrixData {
    Unloaded { status: String },
    Loaded(Box<LoadedDraftMatrix>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MatrixRefreshPhase {
    #[default]
    Idle,
    Loading {
        request: u64,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct DraftMatrixState {
    data: DraftMatrixData,
    refresh: MatrixRefreshPhase,
    note: Option<String>,
    next_request: u64,
}

impl Default for DraftMatrixState {
    fn default() -> Self {
        Self {
            data: DraftMatrixData::Unloaded {
                status: MATRIX_NOT_LOADED.to_string(),
            },
            refresh: MatrixRefreshPhase::Idle,
            note: None,
            next_request: 0,
        }
    }
}

impl DraftMatrixState {
    pub(crate) fn load_cached(
        &mut self,
        index: Arc<DraftMatrixIndex>,
        source: String,
        fetched_at_epoch: i64,
    ) {
        let status = matrix_status_text(&index);
        self.data = DraftMatrixData::Loaded(Box::new(LoadedDraftMatrix {
            index,
            source,
            status,
            fetched_at_epoch,
        }));
    }

    pub(crate) fn mark_unavailable(&mut self) {
        if self.is_loaded() {
            return;
        }
        self.data = DraftMatrixData::Unloaded {
            status: MATRIX_NOT_LOADED.to_string(),
        };
    }

    pub(crate) fn needs_refresh(&self, ddragon_patch: &str, now: i64) -> bool {
        let DraftMatrixData::Loaded(loaded) = &self.data else {
            return true;
        };
        let summary = loaded.index.summary();
        if !ddragon_patch.is_empty() && !same_patch(&summary.patch, ddragon_patch) {
            return true;
        }
        now.saturating_sub(loaded.fetched_at_epoch) > 86_400
    }

    pub(crate) fn begin_refresh(&mut self) -> Option<u64> {
        if self.is_loading() {
            return None;
        }
        self.next_request = self.next_request.wrapping_add(1);
        let request = self.next_request;
        self.refresh = MatrixRefreshPhase::Loading { request };
        Some(request)
    }

    pub(crate) fn finish_ok(&mut self, request: u64, loaded: LoadedDraftMatrix) -> bool {
        if !self.is_current(request) {
            return false;
        }
        self.refresh = MatrixRefreshPhase::Idle;
        self.note = None;
        self.data = DraftMatrixData::Loaded(Box::new(loaded));
        true
    }

    pub(crate) fn finish_err(&mut self, request: u64, note: Option<String>) -> bool {
        if !self.is_current(request) {
            return false;
        }
        self.refresh = MatrixRefreshPhase::Idle;
        if let Some(note) = note {
            self.note = Some(note);
        }
        if matches!(self.data, DraftMatrixData::Unloaded { .. }) {
            self.data = DraftMatrixData::Unloaded {
                status: MATRIX_NOT_LOADED.to_string(),
            };
        }
        true
    }

    pub(crate) fn clear(&mut self) {
        self.next_request = self.next_request.wrapping_add(1);
        self.refresh = MatrixRefreshPhase::Idle;
        self.data = DraftMatrixData::Unloaded {
            status: MATRIX_NOT_LOADED.to_string(),
        };
        self.note = None;
    }

    pub(crate) fn clear_note(&mut self) {
        self.note = None;
    }

    pub(crate) fn set_note(&mut self, note: impl Into<String>) {
        self.note = Some(note.into());
    }

    pub(crate) fn status_line(&self) -> String {
        if self.is_loading() {
            return "Refreshing the 5v5 matrix".to_string();
        }
        match &self.data {
            DraftMatrixData::Loaded(loaded) => loaded.status.clone(),
            DraftMatrixData::Unloaded { status } => status.clone(),
        }
    }

    pub(crate) fn caption(&self) -> Option<String> {
        let index = self.index()?;
        let patch = patch_family(&index.summary().patch);
        if patch.is_empty() {
            Some("5v5 Matrix".to_string())
        } else {
            Some(format!("5v5 Matrix · {patch}"))
        }
    }

    pub(crate) fn index(&self) -> Option<&DraftMatrixIndex> {
        match &self.data {
            DraftMatrixData::Loaded(loaded) => Some(loaded.index.as_ref()),
            DraftMatrixData::Unloaded { .. } => None,
        }
    }

    pub(crate) fn is_loading(&self) -> bool {
        matches!(self.refresh, MatrixRefreshPhase::Loading { .. })
    }

    pub(crate) fn is_loaded(&self) -> bool {
        matches!(self.data, DraftMatrixData::Loaded(_))
    }

    pub(crate) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub(crate) fn source(&self) -> Option<&str> {
        match &self.data {
            DraftMatrixData::Loaded(loaded) => Some(loaded.source.as_str()),
            DraftMatrixData::Unloaded { .. } => None,
        }
    }

    pub(crate) fn is_current(&self, request: u64) -> bool {
        matches!(self.refresh, MatrixRefreshPhase::Loading { request: current } if current == request)
    }
}

// --- client connection -------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) enum LcuConnectionState {
    Disconnected {
        last_summoner: Option<LocalSummoner>,
    },
    Connected(LocalSummoner),
}

impl Default for LcuConnectionState {
    fn default() -> Self {
        Self::Disconnected {
            last_summoner: None,
        }
    }
}

impl LcuConnectionState {
    pub(crate) fn connect(&mut self, summoner: LocalSummoner) {
        *self = Self::Connected(summoner);
    }

    pub(crate) fn disconnect(&mut self) {
        let last_summoner = self.summoner().cloned();
        *self = Self::Disconnected { last_summoner };
    }

    pub(crate) fn is_connected(&self) -> bool {
        matches!(self, Self::Connected(_))
    }

    pub(crate) fn summoner(&self) -> Option<&LocalSummoner> {
        match self {
            Self::Disconnected { last_summoner } => last_summoner.as_ref(),
            Self::Connected(summoner) => Some(summoner),
        }
    }
}

// --- draft board -------------------------------------------------------------------------------

/// What the draft tab is showing. Live champ select, the sandbox, and idle are exclusive.
/// A sandbox that was on when champ select started is parked in `saved_sandbox` and restored
/// when the live session leaves.
#[derive(Debug, Clone, Default)]
pub(crate) enum DraftBoardMode {
    #[default]
    Idle,
    Live(Box<ChampSelectState>),
    Sandbox(Box<ChampSelectState>),
}

#[derive(Debug, Clone)]
pub(crate) struct DraftBoardState {
    mode: DraftBoardMode,
    last_snapshot: Option<ChampSelectState>,
    /// Sandbox board kept while `mode` is [`DraftBoardMode::Live`]. `Some` means the sandbox toggle is on.
    saved_sandbox: Option<Box<ChampSelectState>>,
    /// Sandbox board kept while the toggle is off.
    retained_sandbox: ChampSelectState,
}

impl Default for DraftBoardState {
    fn default() -> Self {
        Self {
            mode: DraftBoardMode::Idle,
            last_snapshot: None,
            saved_sandbox: None,
            retained_sandbox: ChampSelectState::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SandboxToggle {
    Ignored,
    Disabled,
    Enabled,
    NeedsSample,
}

impl DraftBoardState {
    pub(crate) fn draft_is_live(&self, phase_is_champ_select: bool) -> bool {
        phase_is_champ_select && self.live_session().is_some()
    }

    pub(crate) fn board(&self, phase_is_champ_select: bool) -> Option<&ChampSelectState> {
        if self.draft_is_live(phase_is_champ_select) {
            return self.live_session();
        }
        if self.is_sandbox() {
            return Some(self.sandbox_state());
        }
        self.last_snapshot.as_ref()
    }

    pub(crate) fn live_session(&self) -> Option<&ChampSelectState> {
        match &self.mode {
            DraftBoardMode::Live(state) => Some(state),
            DraftBoardMode::Idle | DraftBoardMode::Sandbox(_) => None,
        }
    }

    pub(crate) fn is_sandbox(&self) -> bool {
        matches!(self.mode, DraftBoardMode::Sandbox(_)) || self.saved_sandbox.is_some()
    }

    pub(crate) fn sandbox_state(&self) -> &ChampSelectState {
        if let DraftBoardMode::Sandbox(state) = &self.mode {
            return state;
        }
        if let Some(state) = &self.saved_sandbox {
            return state;
        }
        &self.retained_sandbox
    }

    pub(crate) fn sandbox_mut(&mut self) -> Option<&mut ChampSelectState> {
        if let DraftBoardMode::Sandbox(state) = &mut self.mode {
            return Some(state);
        }
        self.saved_sandbox.as_deref_mut()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn last_snapshot(&self) -> Option<&ChampSelectState> {
        self.last_snapshot.as_ref()
    }

    pub(crate) fn set_live(&mut self, session: ChampSelectState) {
        if let DraftBoardMode::Sandbox(state) =
            std::mem::replace(&mut self.mode, DraftBoardMode::Idle)
        {
            self.saved_sandbox = Some(state);
        }
        self.mode = DraftBoardMode::Live(Box::new(session));
    }

    pub(crate) fn leave_live_session(&mut self) {
        let mode = std::mem::replace(&mut self.mode, DraftBoardMode::Idle);
        match mode {
            DraftBoardMode::Live(session) => {
                self.last_snapshot = Some(*session);
                if let Some(sandbox) = self.saved_sandbox.take() {
                    self.mode = DraftBoardMode::Sandbox(sandbox);
                }
            }
            other => self.mode = other,
        }
    }

    pub(crate) fn disarm_sandbox(&mut self) {
        if let DraftBoardMode::Sandbox(state) =
            std::mem::replace(&mut self.mode, DraftBoardMode::Idle)
        {
            self.retained_sandbox = *state;
        }
        if let Some(state) = self.saved_sandbox.take() {
            self.retained_sandbox = *state;
        }
    }

    pub(crate) fn install_sandbox(&mut self, state: ChampSelectState) {
        self.arm(state);
    }

    pub(crate) fn edit_sandbox(&mut self, edit: impl FnOnce(&mut ChampSelectState)) {
        if let Some(state) = self.sandbox_mut() {
            edit(state);
        }
    }

    pub(crate) fn toggle(&mut self, phase_is_champ_select: bool) -> SandboxToggle {
        if self.draft_is_live(phase_is_champ_select) {
            return SandboxToggle::Ignored;
        }
        if self.is_sandbox() {
            self.disarm_sandbox();
            return SandboxToggle::Disabled;
        }
        if self.sandbox_state().allies.is_empty() {
            return SandboxToggle::NeedsSample;
        }
        let state = self.sandbox_state().clone();
        self.arm(state);
        SandboxToggle::Enabled
    }

    fn arm(&mut self, state: ChampSelectState) {
        self.retained_sandbox = state.clone();
        match &self.mode {
            DraftBoardMode::Live(_) => {
                self.saved_sandbox = Some(Box::new(state));
            }
            DraftBoardMode::Idle | DraftBoardMode::Sandbox(_) => {
                self.saved_sandbox = None;
                self.mode = DraftBoardMode::Sandbox(Box::new(state));
            }
        }
    }
}

// --- post game & auto tab ----------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub(crate) enum PostGameBoard {
    #[default]
    Empty,
    Sample(Box<PostGameSummary>),
    Live {
        summary: Box<PostGameSummary>,
        unseen: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PostGameKind {
    Sample,
    Live { unseen: bool },
}

impl PostGameBoard {
    pub(crate) fn summary(&self) -> Option<&PostGameSummary> {
        match self {
            Self::Empty => None,
            Self::Sample(summary) | Self::Live { summary, .. } => Some(summary),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub(crate) fn is_sandbox(&self) -> bool {
        matches!(self, Self::Sample(_))
    }

    pub(crate) fn is_unseen(&self) -> bool {
        matches!(self, Self::Live { unseen: true, .. })
    }

    pub(crate) fn same_live_game(&self, game_id: u64) -> bool {
        match self {
            Self::Live { summary, .. } => game_id != 0 && summary.game_id == game_id,
            Self::Empty | Self::Sample(_) => false,
        }
    }

    pub(crate) fn live_lp(&self) -> Option<PostGameLpState> {
        match self {
            Self::Live { summary, .. } => Some(summary.lp),
            Self::Empty | Self::Sample(_) => None,
        }
    }

    pub(crate) fn live_rank(&self) -> Option<&RankedEntry> {
        match self {
            Self::Live { summary, .. } => summary.local_rank.as_ref(),
            Self::Empty | Self::Sample(_) => None,
        }
    }

    pub(crate) fn install_sample(&mut self, summary: PostGameSummary) {
        *self = Self::Sample(Box::new(summary));
    }

    /// `unseen == None` keeps the current unseen bit (same-game refresh).
    pub(crate) fn install_live(&mut self, summary: PostGameSummary, unseen: Option<bool>) {
        let unseen = unseen.unwrap_or_else(|| self.is_unseen());
        *self = Self::Live {
            summary: Box::new(summary),
            unseen,
        };
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::Empty;
    }

    pub(crate) fn mark_seen(&mut self) {
        if let Self::Live { unseen, .. } = self {
            *unseen = false;
        }
    }

    pub(crate) fn apply_lp_notification(&mut self, delta: i32) {
        if let Self::Live { summary, .. } = self {
            summary.lp.settle(delta);
        }
    }

    pub(crate) fn take_summary(&mut self) -> Option<(PostGameKind, PostGameSummary)> {
        match std::mem::replace(self, Self::Empty) {
            Self::Empty => None,
            Self::Sample(summary) => Some((PostGameKind::Sample, *summary)),
            Self::Live { summary, unseen } => Some((PostGameKind::Live { unseen }, *summary)),
        }
    }

    pub(crate) fn restore(&mut self, kind: PostGameKind, summary: PostGameSummary) {
        *self = match kind {
            PostGameKind::Sample => Self::Sample(Box::new(summary)),
            PostGameKind::Live { unseen } => Self::Live {
                summary: Box::new(summary),
                unseen,
            },
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum AutoTabState {
    #[default]
    Idle,
    HoldingForPostGame,
    ReturnAfterMatch {
        tab: AppTab,
        hold_for_post_game: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GameflowTabs {
    pub previous: GameflowPhase,
    pub phase: GameflowPhase,
    pub active_tab: AppTab,
    pub draft_auto_switch: bool,
    pub post_game_auto_switch: bool,
    pub supported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct TabEffect {
    pub active_tab: Option<AppTab>,
    pub disarm_sandbox: bool,
    pub queue_draft: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PostGameTabEffect {
    pub active_tab: Option<AppTab>,
    pub unseen: Option<bool>,
}

impl AutoTabState {
    pub(crate) fn on_gameflow(&mut self, input: GameflowTabs) -> TabEffect {
        let mut tab = input.active_tab;
        let mut effect = TabEffect::default();
        if input.draft_auto_switch && input.phase == GameflowPhase::ChampSelect && input.supported {
            if tab != AppTab::Draft {
                self.remember(tab);
                tab = AppTab::Draft;
            }
            effect.disarm_sandbox = true;
            effect.queue_draft = true;
        }
        if matches!(
            input.phase,
            GameflowPhase::GameStart | GameflowPhase::InProgress
        ) && (input.previous == GameflowPhase::ChampSelect || tab == AppTab::Draft)
        {
            tab = AppTab::LiveGame;
        }
        if input.post_game_auto_switch
            && matches!(
                input.phase,
                GameflowPhase::WaitingForStats
                    | GameflowPhase::PreEndOfGame
                    | GameflowPhase::EndOfGame
            )
        {
            self.set_hold(true);
        }
        if matches!(
            input.phase,
            GameflowPhase::Matchmaking
                | GameflowPhase::ReadyCheck
                | GameflowPhase::ChampSelect
                | GameflowPhase::GameStart
                | GameflowPhase::InProgress
        ) {
            self.set_hold(false);
        }
        if matches!(
            input.phase,
            GameflowPhase::None | GameflowPhase::Lobby | GameflowPhase::EndOfGame
        ) && input.previous != input.phase
            && matches!(tab, AppTab::Draft | AppTab::LiveGame)
            && !self.hold()
            && let Some(saved) = self.take_return_tab()
        {
            tab = saved;
        }
        if tab != input.active_tab {
            effect.active_tab = Some(tab);
        }
        effect
    }

    /// Champ-select payload arrived while the draft tab is not showing.
    pub(crate) fn enter_draft(&mut self, active_tab: AppTab) -> Option<AppTab> {
        if active_tab == AppTab::Draft {
            return None;
        }
        self.remember(active_tab);
        Some(AppTab::Draft)
    }

    pub(crate) fn on_post_game_installed(
        &mut self,
        active_tab: AppTab,
        auto_switch: bool,
        in_match: bool,
        same_game: bool,
    ) -> PostGameTabEffect {
        self.set_hold(false);
        if same_game {
            return PostGameTabEffect::default();
        }
        if auto_switch && !in_match {
            PostGameTabEffect {
                active_tab: Some(AppTab::PostGame),
                unseen: Some(false),
            }
        } else {
            PostGameTabEffect {
                active_tab: None,
                unseen: Some(active_tab != AppTab::PostGame),
            }
        }
    }

    pub(crate) fn clear_post_game(&mut self, active_tab: AppTab) -> Option<AppTab> {
        self.set_hold(false);
        if active_tab == AppTab::PostGame {
            Some(AppTab::Profile)
        } else {
            None
        }
    }

    fn remember(&mut self, tab: AppTab) {
        match self {
            Self::Idle => {
                *self = Self::ReturnAfterMatch {
                    tab,
                    hold_for_post_game: false,
                };
            }
            Self::HoldingForPostGame => {
                *self = Self::ReturnAfterMatch {
                    tab,
                    hold_for_post_game: true,
                };
            }
            Self::ReturnAfterMatch { tab: slot, .. } => *slot = tab,
        }
    }

    fn set_hold(&mut self, hold: bool) {
        match self {
            Self::Idle if hold => *self = Self::HoldingForPostGame,
            Self::HoldingForPostGame if !hold => *self = Self::Idle,
            Self::ReturnAfterMatch {
                hold_for_post_game, ..
            } => *hold_for_post_game = hold,
            Self::Idle | Self::HoldingForPostGame => {}
        }
    }

    fn hold(&self) -> bool {
        match self {
            Self::Idle => false,
            Self::HoldingForPostGame => true,
            Self::ReturnAfterMatch {
                hold_for_post_game, ..
            } => *hold_for_post_game,
        }
    }

    fn take_return_tab(&mut self) -> Option<AppTab> {
        match self {
            Self::ReturnAfterMatch {
                tab,
                hold_for_post_game,
            } => {
                let tab = *tab;
                let hold = *hold_for_post_game;
                *self = if hold {
                    Self::HoldingForPostGame
                } else {
                    Self::Idle
                };
                Some(tab)
            }
            Self::Idle | Self::HoldingForPostGame => None,
        }
    }
}

// --- live session ------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct LiveSessionData {
    pub state: LiveGameState,
    pub gold_diff: Option<GoldDiffSnapshot>,
    pub benchmark: Option<LiveBenchmark>,
    pub skill_trinket: Option<SkillAndTrinketAdvice>,
    pub win_prob: Option<LiveWinProbability>,
}

/// Gold, benchmark, and win probability with no live client game.
/// The offline Live tab demo uses this so the read block can show numbers
/// without turning the preview overlay on.
#[derive(Clone, Debug, Default)]
pub(crate) struct DetachedReadout {
    gold_diff: Option<GoldDiffSnapshot>,
    benchmark: Option<LiveBenchmark>,
    skill_trinket: Option<SkillAndTrinketAdvice>,
    win_prob: Option<LiveWinProbability>,
}

/// Preview samples always imply the overlay is on. A real game may show the overlay
/// without being a sample. A detached readout has numbers and no game. Idle has neither.
#[derive(Clone, Debug, Default)]
pub(crate) enum LiveSessionState {
    #[default]
    Idle,
    PreviewSample(Box<LiveSessionData>),
    Live {
        data: Box<LiveSessionData>,
        preview_overlay: bool,
        build_fetch_key: Option<(u32, Role)>,
    },
    DetachedReadout(Box<DetachedReadout>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewToggle {
    InstallSample,
    ClearedSample,
    OverlayOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveEnd {
    RestorePreview,
    Cleared,
}

impl LiveSessionState {
    pub(crate) fn game(&self) -> Option<&LiveGameState> {
        self.data().map(|data| &data.state)
    }

    pub(crate) fn game_cloned(&self) -> Option<LiveGameState> {
        self.game().cloned()
    }

    pub(crate) fn has_game(&self) -> bool {
        self.game().is_some()
    }

    pub(crate) fn gold_diff(&self) -> Option<&GoldDiffSnapshot> {
        match self {
            Self::DetachedReadout(readout) => readout.gold_diff.as_ref(),
            Self::PreviewSample(data) | Self::Live { data, .. } => data.gold_diff.as_ref(),
            Self::Idle => None,
        }
    }

    pub(crate) fn set_gold_diff(&mut self, snapshot: GoldDiffSnapshot) {
        match self {
            Self::DetachedReadout(readout) => readout.gold_diff = Some(snapshot),
            Self::PreviewSample(data) | Self::Live { data, .. } => {
                data.gold_diff = Some(snapshot);
            }
            Self::Idle => {}
        }
    }

    pub(crate) fn benchmark(&self) -> Option<&LiveBenchmark> {
        match self {
            Self::DetachedReadout(readout) => readout.benchmark.as_ref(),
            Self::PreviewSample(data) | Self::Live { data, .. } => data.benchmark.as_ref(),
            Self::Idle => None,
        }
    }

    pub(crate) fn set_benchmark(&mut self, benchmark: Option<LiveBenchmark>) {
        match self {
            Self::DetachedReadout(readout) => readout.benchmark = benchmark,
            Self::PreviewSample(data) | Self::Live { data, .. } => data.benchmark = benchmark,
            Self::Idle => {}
        }
    }

    pub(crate) fn skill_trinket(&self) -> Option<&SkillAndTrinketAdvice> {
        match self {
            Self::DetachedReadout(readout) => readout.skill_trinket.as_ref(),
            Self::PreviewSample(data) | Self::Live { data, .. } => data.skill_trinket.as_ref(),
            Self::Idle => None,
        }
    }

    pub(crate) fn set_skill_trinket(&mut self, advice: Option<SkillAndTrinketAdvice>) {
        match self {
            Self::DetachedReadout(readout) => readout.skill_trinket = advice,
            Self::PreviewSample(data) | Self::Live { data, .. } => data.skill_trinket = advice,
            Self::Idle => {}
        }
    }

    pub(crate) fn win_prob(&self) -> Option<&LiveWinProbability> {
        match self {
            Self::DetachedReadout(readout) => readout.win_prob.as_ref(),
            Self::PreviewSample(data) | Self::Live { data, .. } => data.win_prob.as_ref(),
            Self::Idle => None,
        }
    }

    pub(crate) fn set_win_prob(&mut self, win: Option<LiveWinProbability>) {
        match self {
            Self::DetachedReadout(readout) => readout.win_prob = win,
            Self::PreviewSample(data) | Self::Live { data, .. } => data.win_prob = win,
            Self::Idle => {}
        }
    }

    pub(crate) fn clear_derived(&mut self) {
        match self {
            Self::DetachedReadout(readout) => {
                readout.benchmark = None;
                readout.skill_trinket = None;
                readout.win_prob = None;
            }
            Self::PreviewSample(data) | Self::Live { data, .. } => {
                data.benchmark = None;
                data.skill_trinket = None;
                data.win_prob = None;
            }
            Self::Idle => {}
        }
    }

    pub(crate) fn preview_overlay(&self) -> bool {
        match self {
            Self::PreviewSample(_) => true,
            Self::Live {
                preview_overlay, ..
            } => *preview_overlay,
            Self::Idle | Self::DetachedReadout(_) => false,
        }
    }

    pub(crate) fn using_preview_samples(&self) -> bool {
        matches!(self, Self::PreviewSample(_))
    }

    pub(crate) fn build_fetch_key(&self) -> Option<(u32, Role)> {
        match self {
            Self::Live {
                build_fetch_key, ..
            } => *build_fetch_key,
            Self::Idle | Self::PreviewSample(_) | Self::DetachedReadout(_) => None,
        }
    }

    pub(crate) fn set_build_fetch_key(&mut self, key: Option<(u32, Role)>) {
        if let Self::Live {
            build_fetch_key, ..
        } = self
        {
            *build_fetch_key = key;
        }
    }

    /// Stores the offline Live-tab read block. There is still no live client game.
    pub(crate) fn install_detached_readout(
        &mut self,
        gold_diff: GoldDiffSnapshot,
        benchmark: LiveBenchmark,
        win_prob: LiveWinProbability,
    ) {
        *self = Self::DetachedReadout(Box::new(DetachedReadout {
            gold_diff: Some(gold_diff),
            benchmark: Some(benchmark),
            skill_trinket: None,
            win_prob: Some(win_prob),
        }));
    }

    pub(crate) fn toggle_preview(&mut self) -> PreviewToggle {
        match self {
            Self::Idle | Self::DetachedReadout(_) => PreviewToggle::InstallSample,
            Self::PreviewSample(_) => {
                *self = Self::Idle;
                PreviewToggle::ClearedSample
            }
            Self::Live {
                preview_overlay, ..
            } => {
                *preview_overlay = !*preview_overlay;
                PreviewToggle::OverlayOnly
            }
        }
    }

    /// Returns whether the previous session was a preview sample (builds should be cleared).
    pub(crate) fn apply_live_update(
        &mut self,
        state: LiveGameState,
        gold_diff: Option<GoldDiffSnapshot>,
    ) -> bool {
        let was_preview = self.using_preview_samples();
        let preview_overlay = self.preview_overlay();
        let build_fetch_key = if was_preview {
            None
        } else {
            self.build_fetch_key()
        };
        *self = Self::Live {
            data: Box::new(LiveSessionData {
                state,
                gold_diff,
                benchmark: None,
                skill_trinket: None,
                win_prob: None,
            }),
            preview_overlay,
            build_fetch_key,
        };
        was_preview
    }

    pub(crate) fn install_preview(&mut self, state: LiveGameState) {
        *self = Self::PreviewSample(Box::new(LiveSessionData {
            state,
            gold_diff: None,
            benchmark: None,
            skill_trinket: None,
            win_prob: None,
        }));
    }

    pub(crate) fn on_game_ended(&mut self) -> LiveEnd {
        if self.preview_overlay() {
            LiveEnd::RestorePreview
        } else {
            *self = Self::Idle;
            LiveEnd::Cleared
        }
    }

    /// Returns whether this was a preview sample, which also clears the captured draft win share.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn clear(&mut self) -> bool {
        let was_preview = self.using_preview_samples();
        *self = Self::Idle;
        was_preview
    }

    fn data(&self) -> Option<&LiveSessionData> {
        match self {
            Self::PreviewSample(data) | Self::Live { data, .. } => Some(data),
            Self::Idle | Self::DetachedReadout(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yumyum_core::{
        BuildDamageStyle, DamageType, DraftMatrix, LiveAbilityLevels, LiveObjectiveSummary,
        MatrixChampionRole, QueueType, RiotId,
    };

    fn build(id: u32) -> ChampionBuild {
        ChampionBuild {
            champion_id: id,
            champion_name: format!("C{id}"),
            role: Role::Mid,
            queue: QueueType::RankedSolo,
            opponent_champion_id: None,
            style: BuildDamageStyle::Recommended,
            label: "L".into(),
            patch: "p".into(),
            wins: 1,
            matches: 2,
            primary_style_id: 0,
            sub_style_id: 0,
            perk_ids: Vec::new(),
            stat_shards: Vec::new(),
            summoner_spells: [0, 0],
            skill_order: String::new(),
            skill_priority: String::new(),
            starting_items: Vec::new(),
            core_items: Vec::new(),
            fourth_options: Vec::new(),
            fifth_options: Vec::new(),
            sixth_options: Vec::new(),
        }
    }

    fn live_game(tag: &str) -> LiveGameState {
        LiveGameState {
            game_time_secs: 12.0,
            game_mode: String::new(),
            queue_type: QueueType::RankedSolo,
            active_player_riot_id: tag.into(),
            active_player_level: 4,
            active_player_current_gold: 300.0,
            players: Vec::new(),
            abilities: LiveAbilityLevels::default(),
            objectives: LiveObjectiveSummary::default(),
        }
    }

    fn summoner(name: &str) -> LocalSummoner {
        LocalSummoner {
            account_id: 1,
            summoner_id: 2,
            summoner_level: 30,
            riot_id: RiotId::new(name, "EUW", yumyum_core::Region::Euw1),
        }
    }

    fn empty_team() -> yumyum_core::PostGameTeam {
        yumyum_core::PostGameTeam {
            team_id: 100,
            win: true,
            kills: 0,
            deaths: 0,
            assists: 0,
            gold: 0,
            damage_dealt: 0,
            vision_score: 0,
            objectives: yumyum_core::PostGameObjectives::default(),
            players: Vec::new(),
        }
    }

    fn summary(game_id: u64, lp: PostGameLpState) -> PostGameSummary {
        PostGameSummary {
            game_id,
            queue: QueueType::RankedSolo,
            duration_secs: 60,
            win: true,
            is_remake: false,
            local_puuid: None,
            local_summoner_id: None,
            local_riot_id: None,
            lp,
            local_rank: None,
            teams: [empty_team(), empty_team()],
            local_team_index: 0,
            local_player_index: 0,
        }
    }

    fn intel(id: u32) -> ChampionMatchupIntel {
        ChampionMatchupIntel {
            champion_id: id,
            role: Role::Mid,
            damage_type: DamageType::Ap,
            weak_counters: Vec::new(),
            strong_counters: Vec::new(),
            synergies: Vec::new(),
        }
    }

    fn matrix(patch: &str) -> Arc<DraftMatrixIndex> {
        let matrix = DraftMatrix {
            schema_version: yumyum_core::DRAFT_MATRIX_SCHEMA_VERSION,
            patch: patch.into(),
            generated_at_epoch: 1,
            matches_analyzed: 10,
            regions: vec!["euw".into()],
            champions: vec![MatrixChampionRole {
                champion_id: 103,
                role: Role::Mid,
                wins: 6,
                games: 10,
            }],
            ally_pairs: Vec::new(),
            enemy_pairs: Vec::new(),
        };
        Arc::new(matrix.index())
    }

    #[test]
    fn async_slot_rejects_stale_results_and_keeps_data_on_failure() {
        let mut slot = AsyncSlot::default();
        let first = slot.begin();
        let second = slot.begin();
        assert!(slot.is_loading());
        assert!(!slot.finish(first, Ok(7_u32)));
        assert!(slot.finish(second, Ok(9)));
        assert_eq!(slot.data(), Some(&9));
        assert!(!slot.is_loading());
        let third = slot.begin();
        assert!(slot.finish(third, Err("nope".into())));
        assert_eq!(slot.data(), Some(&9));
        assert_eq!(slot.error(), Some("nope"));
        assert!(slot.begin_if_needed(false).is_none());
        assert!(slot.begin_if_needed(true).is_some());
        slot.abandon();
        assert!(!slot.is_loading());
        assert_eq!(slot.data(), Some(&9));
        assert!(slot.begin_if_needed(false).is_none());
        slot.clear_data();
        slot.fail("missing");
        assert!(slot.data().is_none());
        assert_eq!(slot.error(), Some("missing"));
    }

    #[test]
    fn build_selection_clamps_after_a_shorter_list() {
        let mut builds = BuildLoadState::default();
        let request = builds.begin();
        assert!(builds.finish(request, Ok(vec![build(1), build(2), build(3)])));
        assert!(builds.select(2));
        assert!(!builds.select(2));
        assert!(!builds.select(9));
        let next = builds.begin();
        assert!(!builds.finish(request, Ok(vec![build(8)])));
        assert!(builds.finish(next, Ok(vec![build(8)])));
        assert_eq!(builds.selected_index(), 0);
        assert_eq!(builds.selected().map(|row| row.champion_id), Some(8));
        let failed = builds.begin();
        assert!(builds.finish(failed, Err("down".into())));
        assert_eq!(builds.selected().map(|row| row.champion_id), Some(8));
        assert_eq!(builds.error(), Some("down"));
        builds.clear_builds();
        assert!(builds.is_empty());
        assert!(builds.error().is_some());
    }

    #[test]
    fn attempted_meta_skips_repeat_fetches_until_refresh() {
        let mut slot = AttemptedAsyncSlot::default();
        let request = slot.begin(false).expect("first");
        assert!(slot.begin(false).is_none());
        slot.prepare_refresh();
        assert!(slot.begin(true).is_none());
        assert!(!slot.finish(0, Err("late".into())));
        assert!(matches!(slot.phase(), AttemptedLoadPhase::Loading { .. }));
        assert!(slot.finish(request, Err("empty".into())));
        assert!(slot.data().is_none());
        assert!(slot.error().is_some());
        let retry = slot.begin(false).expect("retry after raced failure");
        assert!(slot.finish(retry, Ok("table")));
        assert!(slot.begin(false).is_none());
        slot.prepare_refresh();
        let forced = slot.begin(true).expect("force");
        assert!(slot.finish(forced, Err("nope".into())));
        assert!(slot.begin(false).is_none());
        assert_eq!(slot.data(), Some(&"table"));
    }

    #[test]
    fn roster_reset_drops_the_in_flight_response_and_keeps_cache() {
        let mut roster = DraftRosterState::default();
        let request = roster.begin_if_needed().expect("start");
        assert!(roster.begin_if_needed().is_none());
        roster.reset_for_new_lobby();
        assert_eq!(roster.phase(), RosterFetchPhase::Untried);
        assert!(!roster.finish(
            request,
            Ok(vec![1]),
            Ok(vec![LocalMasteryEntry {
                champion_id: 1,
                level: 5,
                points: 10,
            }])
        ));
        assert!(roster.owned().is_none());
        let next = roster.begin_if_needed().expect("again");
        assert!(roster.finish(next, Err("owned".into()), Ok(Vec::new())));
        assert_eq!(roster.phase(), RosterFetchPhase::Settled);
        assert!(roster.owned().is_none());
        assert!(roster.mastery().is_empty());
        assert!(roster.begin_if_needed().is_none());
    }

    #[test]
    fn matchup_cache_cannot_be_ready_and_failed_together() {
        let mut cache = DraftMatchupCache::default();
        let key = (103, Role::Mid);
        assert!(cache.try_begin(key));
        assert!(!cache.try_begin(key));
        cache.clear_for_refresh();
        assert!(matches!(cache.get(&key), Some(MatchupFetchState::InFlight)));
        cache.finish(key, Ok(intel(103)));
        assert_eq!(cache.ready_values().len(), 1);
        cache.finish(key, Err("x".into()));
        assert!(cache.ready_values().is_empty());
        assert!(matches!(cache.get(&key), Some(MatchupFetchState::Failed)));
        assert!(!cache.try_begin(key));
    }

    #[test]
    fn match_detail_loading_and_failure_are_exclusive() {
        let mut load = MatchDetailLoadState::default();
        load.begin("A");
        assert_eq!(load.loading_id(), Some("A"));
        assert!(load.is_loading_match("A"));
        load.finish_err("A", "missing", true);
        assert!(!load.is_loading_match("A"));
        assert_eq!(load.error_for_match("A"), Some("missing"));
        load.finish_ok("B");
        assert!(load.error().is_none());
        load.begin("C");
        load.finish_err("C", "hidden", false);
        assert!(matches!(load, MatchDetailLoadState::Idle));
        load.begin("D");
        load.finish_ok("D");
        assert!(matches!(load, MatchDetailLoadState::Idle));
        load.begin("E");
        load.finish_ok("other");
        assert!(load.is_loading_match("E"));
        load.reset();
        assert!(matches!(load, MatchDetailLoadState::Idle));
    }

    #[test]
    fn matrix_refresh_ignores_stale_work_and_keeps_a_loaded_copy() {
        let mut matrix_state = DraftMatrixState::default();
        assert!(matrix_state.needs_refresh("16.1", 10_000));
        let index = matrix("16.1");
        matrix_state.load_cached(Arc::clone(&index), "cache".into(), 1_000);
        assert!(!matrix_state.needs_refresh("16.1", 1_000 + 86_400));
        assert!(matrix_state.needs_refresh("16.1", 1_000 + 86_401));
        assert!(matrix_state.needs_refresh("15.24", 1_200));
        let request = matrix_state.begin_refresh().expect("refresh");
        assert!(matrix_state.begin_refresh().is_none());
        assert_eq!(matrix_state.status_line(), "Refreshing the 5v5 matrix");
        assert!(!matrix_state.finish_err(request - 1, Some("stale".into())));
        assert!(matrix_state.finish_err(request, Some("offline".into())));
        assert!(matrix_state.is_loaded());
        assert_eq!(matrix_state.note(), Some("offline"));
        assert_eq!(matrix_state.source(), Some("cache"));
        assert!(matrix_state.caption().unwrap().contains("16.1"));
        let again = matrix_state.begin_refresh().expect("again");
        let loaded = LoadedDraftMatrix {
            index: matrix("16.2"),
            source: "url".into(),
            status: "fresh".into(),
            fetched_at_epoch: 9_000,
        };
        assert!(matrix_state.finish_ok(again, loaded));
        assert!(matrix_state.note().is_none());
        assert_eq!(matrix_state.status_line(), "fresh");
        matrix_state.clear();
        assert!(!matrix_state.is_loaded());
        assert!(!matrix_state.finish_ok(
            again,
            LoadedDraftMatrix {
                index,
                source: "late".into(),
                status: "late".into(),
                fetched_at_epoch: 1,
            }
        ));
    }

    #[test]
    fn lcu_disconnect_keeps_the_last_summoner() {
        let mut lcu = LcuConnectionState::default();
        assert!(!lcu.is_connected());
        assert!(lcu.summoner().is_none());
        lcu.connect(summoner("Yuma"));
        assert!(lcu.is_connected());
        assert_eq!(lcu.summoner().unwrap().riot_id.game_name, "Yuma");
        lcu.disconnect();
        assert!(!lcu.is_connected());
        assert_eq!(lcu.summoner().unwrap().riot_id.game_name, "Yuma");
        lcu.connect(summoner("Mina"));
        assert_eq!(lcu.summoner().unwrap().riot_id.game_name, "Mina");
    }

    #[test]
    fn draft_board_sandbox_resumes_after_live_champ_select() {
        let mut board = DraftBoardState::default();
        assert!(matches!(board.toggle(false), SandboxToggle::NeedsSample));
        let mut sandbox = ChampSelectState {
            local_role: Role::Mid,
            ..ChampSelectState::default()
        };
        sandbox.allies.push(yumyum_core::ChampSelectSeat {
            cell_id: 0,
            champion_id: 103,
            pick_intent: 0,
            locked: true,
            is_local: true,
            role: Role::Mid,
        });
        board.install_sandbox(sandbox);
        assert!(board.is_sandbox());
        assert!(!board.draft_is_live(true));
        assert_eq!(board.board(false).unwrap().local_role, Role::Mid);

        board.set_live(ChampSelectState {
            local_champion_id: Some(222),
            ..ChampSelectState::default()
        });
        assert!(board.draft_is_live(true));
        assert!(board.is_sandbox());
        assert_eq!(board.board(true).unwrap().local_champion_id, Some(222));
        assert_eq!(board.board(false).unwrap().local_role, Role::Mid);
        assert!(matches!(board.toggle(true), SandboxToggle::Ignored));

        board.leave_live_session();
        assert!(!board.draft_is_live(false));
        assert!(board.is_sandbox());
        assert_eq!(board.last_snapshot().unwrap().local_champion_id, Some(222));
        assert_eq!(board.board(false).unwrap().local_role, Role::Mid);
        assert!(matches!(board.toggle(false), SandboxToggle::Disabled));
        assert!(!board.is_sandbox());
        assert_eq!(board.board(false).unwrap().local_champion_id, Some(222));
        assert!(matches!(board.toggle(false), SandboxToggle::Enabled));
        assert!(board.is_sandbox());
    }

    #[test]
    fn auto_tab_matches_gameflow_hold_and_return() {
        let mut tabs = AutoTabState::default();
        let entered = tabs.on_gameflow(GameflowTabs {
            previous: GameflowPhase::Lobby,
            phase: GameflowPhase::ChampSelect,
            active_tab: AppTab::Profile,
            draft_auto_switch: true,
            post_game_auto_switch: true,
            supported: true,
        });
        assert_eq!(entered.active_tab, Some(AppTab::Draft));
        assert!(entered.disarm_sandbox);
        assert!(entered.queue_draft);

        let live = tabs.on_gameflow(GameflowTabs {
            previous: GameflowPhase::ChampSelect,
            phase: GameflowPhase::InProgress,
            active_tab: AppTab::Draft,
            draft_auto_switch: true,
            post_game_auto_switch: true,
            supported: true,
        });
        assert_eq!(live.active_tab, Some(AppTab::LiveGame));
        assert!(!live.disarm_sandbox);

        let end = tabs.on_gameflow(GameflowTabs {
            previous: GameflowPhase::InProgress,
            phase: GameflowPhase::EndOfGame,
            active_tab: AppTab::LiveGame,
            draft_auto_switch: true,
            post_game_auto_switch: true,
            supported: true,
        });
        assert_eq!(end.active_tab, None);

        let none = tabs.on_gameflow(GameflowTabs {
            previous: GameflowPhase::EndOfGame,
            phase: GameflowPhase::None,
            active_tab: AppTab::LiveGame,
            draft_auto_switch: true,
            post_game_auto_switch: true,
            supported: true,
        });
        assert_eq!(none.active_tab, None);

        let effect = tabs.on_post_game_installed(AppTab::LiveGame, true, false, false);
        assert_eq!(effect.active_tab, Some(AppTab::PostGame));
        assert_eq!(effect.unseen, Some(false));
        let back = tabs.on_gameflow(GameflowTabs {
            previous: GameflowPhase::None,
            phase: GameflowPhase::Lobby,
            active_tab: AppTab::Profile,
            draft_auto_switch: true,
            post_game_auto_switch: true,
            supported: true,
        });
        assert_eq!(back.active_tab, None);

        let mut fresh = AutoTabState::default();
        fresh.on_gameflow(GameflowTabs {
            previous: GameflowPhase::Lobby,
            phase: GameflowPhase::ChampSelect,
            active_tab: AppTab::Builds,
            draft_auto_switch: true,
            post_game_auto_switch: false,
            supported: true,
        });
        let restore = fresh.on_gameflow(GameflowTabs {
            previous: GameflowPhase::ChampSelect,
            phase: GameflowPhase::None,
            active_tab: AppTab::Draft,
            draft_auto_switch: true,
            post_game_auto_switch: false,
            supported: true,
        });
        assert_eq!(restore.active_tab, Some(AppTab::Builds));
        assert!(matches!(fresh, AutoTabState::Idle));
    }

    #[test]
    fn post_game_board_preserves_unseen_on_the_same_game() {
        let mut board = PostGameBoard::default();
        board.install_live(summary(7, PostGameLpState::Pending), Some(true));
        assert!(board.is_unseen());
        assert!(!board.is_sandbox());
        board.install_live(summary(7, PostGameLpState::Pending), None);
        assert!(board.is_unseen());
        board.apply_lp_notification(18);
        assert_eq!(board.summary().unwrap().lp.delta(), Some(18));
        board.mark_seen();
        assert!(!board.is_unseen());
        board.install_sample(summary(1, PostGameLpState::Settled(3)));
        assert!(board.is_sandbox());
        assert!(!board.is_unseen());
        board.apply_lp_notification(4);
        assert_eq!(board.summary().unwrap().lp.delta(), Some(3));
        let (kind, taken) = board.take_summary().unwrap();
        assert!(board.is_empty());
        board.restore(kind, taken);
        assert!(board.is_sandbox());
        board.clear();
        assert!(board.is_empty());
    }

    #[test]
    fn live_session_preview_and_real_games_stay_distinct() {
        let mut live = LiveSessionState::default();
        assert!(matches!(
            live.toggle_preview(),
            PreviewToggle::InstallSample
        ));
        live.install_preview(live_game("sample"));
        assert!(live.preview_overlay());
        assert!(live.using_preview_samples());
        assert!(live.apply_live_update(live_game("real"), None));
        assert!(live.preview_overlay());
        assert!(!live.using_preview_samples());
        assert_eq!(live.game().unwrap().active_player_riot_id, "real");
        assert!(matches!(live.toggle_preview(), PreviewToggle::OverlayOnly));
        assert!(!live.preview_overlay());
        assert!(live.has_game());
        live.set_build_fetch_key(Some((222, Role::Adc)));
        assert_eq!(live.build_fetch_key(), Some((222, Role::Adc)));
        assert!(matches!(live.on_game_ended(), LiveEnd::Cleared));
        assert!(!live.has_game());
        assert!(!live.preview_overlay());

        live.install_preview(live_game("sample"));
        assert!(matches!(live.on_game_ended(), LiveEnd::RestorePreview));
        assert!(matches!(
            live.toggle_preview(),
            PreviewToggle::ClearedSample
        ));
        assert!(matches!(live, LiveSessionState::Idle));
        assert!(!live.clear());

        let win = yumyum_core::live_win_probability(yumyum_core::LiveWinInput {
            ally_gold_diff: 1,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 0,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 60.0,
            draft_win_prob: None,
        });
        live.install_detached_readout(
            GoldDiffSnapshot {
                game_time_secs: 1.0,
                local_team: yumyum_core::TeamSide::Order,
                order_total_gold: 2,
                chaos_total_gold: 1,
                ally_total_gold: 2,
                enemy_total_gold: 1,
                team_gold_diff: 1,
                lanes: Vec::new(),
                local_gold_per_min: 0.0,
                local_cs_per_min: 0.0,
                local_kill_participation: 0.0,
                local_vision_per_min: 0.0,
                local_level: 1,
            },
            LiveBenchmark {
                cs_per_min: 1.0,
                gold_per_min: 2.0,
                kill_participation: 3.0,
                vision_per_min: 4.0,
                opponent_cs_per_min: None,
                cs_per_min_delta: 0.0,
                opponent_champion: None,
                comparing_opponent: false,
                gpm_delta: 0.0,
                vision_delta: 0.0,
                pace_label: "Even".into(),
            },
            win,
        );
        assert!(live.gold_diff().is_some());
        assert!(live.benchmark().is_some());
        assert!(live.win_prob().is_some());
        assert!(!live.has_game());
        assert!(!live.preview_overlay());
        assert!(!live.using_preview_samples());
    }
}
