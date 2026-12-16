//! Local draft analysis.
//!
//! Rates are fractions in `[0, 1]`. OP.GG supplies the lane table, counters, and
//! duo win rates. Data Dragon tags fill the gaps. Nothing here calls a remote API.

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::draft_matrix::DraftMatrixIndex;
use crate::{
    ChampSelectActionKind, ChampSelectSeat, ChampSelectState, ChampionCatalog, ChampionInfo,
    ChampionPoolEntry, QueueType, Role,
};

const SHRINK_PRIOR: f32 = 40.0;
const SUGGESTION_LIMIT: usize = 8;
/// Logistic scale for draft win share. Wider than `0.04`, so a noisy gap stays near 50%.
const VERDICT_LOGISTIC_SCALE: f32 = 0.065;
/// A favored side needs one term at least this large, in gap units, before we name it.
const VERDICT_REASON_FLOOR: f32 = 0.008;

/// OP.GG damage profile, blended with Data Dragon when the tool omits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DamageType {
    Ad,
    Ap,
    Mixed,
    #[default]
    Unknown,
}

impl DamageType {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "AD" | "PHYSICAL" => Self::Ad,
            "AP" | "MAGIC" => Self::Ap,
            "BOTH" | "MIXED" | "ADAP" => Self::Mixed,
            _ => Self::Unknown,
        }
    }
}

/// One champion row from OP.GG `lol_list_lane_meta_champions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneMetaChampion {
    pub champion_id: u32,
    pub champion_name: String,
    pub role: Role,
    pub win_rate: f32,
    pub pick_rate: f32,
    pub ban_rate: f32,
    pub role_rate: f32,
    pub kda: f32,
    pub play: u32,
    pub wins: u32,
    /// OP.GG tier, 1 = strongest.
    pub tier: u8,
    pub rank: u32,
    pub is_rip: bool,
}

/// Five-lane meta table cached per patch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DraftMetaTable {
    pub patch: String,
    pub updated_at_epoch: i64,
    pub lanes: Vec<LaneMetaChampion>,
}

impl DraftMetaTable {
    pub fn lookup(&self, champion_id: u32, role: Role) -> Option<&LaneMetaChampion> {
        self.lanes
            .iter()
            .find(|row| row.champion_id == champion_id && row.role == role)
    }

    pub fn for_role(&self, role: Role) -> Vec<&LaneMetaChampion> {
        let mut rows: Vec<_> = self.lanes.iter().filter(|row| row.role == role).collect();
        rows.sort_by(|left, right| left.rank.cmp(&right.rank).then(right.play.cmp(&left.play)));
        rows
    }

    /// Best-sampled row for a champion when the draft has no lane, such as ARAM.
    pub fn best_row(&self, champion_id: u32) -> Option<&LaneMetaChampion> {
        self.lanes
            .iter()
            .filter(|row| row.champion_id == champion_id)
            .max_by_key(|row| row.play)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftCounterEntry {
    pub champion_id: u32,
    pub champion_name: String,
    pub my_win_rate: f32,
    pub counter_win_rate: f32,
    pub play: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftSynergyEntry {
    pub champion_id: u32,
    pub champion_name: String,
    pub position: Role,
    pub win_rate: f32,
    pub score: f32,
    pub play: u32,
}

/// Counters, synergies, and damage type for one champion in one role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChampionMatchupIntel {
    pub champion_id: u32,
    pub role: Role,
    pub damage_type: DamageType,
    pub weak_counters: Vec<DraftCounterEntry>,
    pub strong_counters: Vec<DraftCounterEntry>,
    pub synergies: Vec<DraftSynergyEntry>,
}

/// LCU `lol-champion-mastery` row for the local player.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMasteryEntry {
    pub champion_id: u32,
    pub level: u32,
    pub points: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftStage {
    Planning,
    Ban,
    Pick,
    Locked,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftQuestion {
    Pick,
    Ban,
    Build,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasonTag {
    Counter,
    Synergy,
    Comfort,
    Meta,
}

impl ReasonTag {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Counter => "Counter",
            Self::Synergy => "Synergy",
            Self::Comfort => "Comfort",
            Self::Meta => "Meta",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftSuggestion {
    pub champion_id: u32,
    pub champion_name: String,
    pub score: f32,
    pub win_rate_delta_pp: f32,
    /// Counterfactual change in team win probability, in percentage points.
    pub win_prob_delta_pp: f32,
    pub meta_win_rate: f32,
    pub has_meta: bool,
    pub pick_rate: f32,
    pub ban_rate: f32,
    pub tier_label: String,
    pub physical_share: f32,
    pub magic_share: f32,
    pub mastery_level: u32,
    pub reason_tag: ReasonTag,
    pub vs_champion_id: Option<u32>,
    pub vs_champion_name: Option<String>,
    /// Matchup win rate in percent (0.0..=100.0) against `vs_champion_id`, when known.
    pub vs_win_rate: Option<f32>,
    pub reasons: Vec<String>,
    pub off_meta: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftSeatView {
    pub role: Role,
    pub champion_id: u32,
    pub champion_name: String,
    pub locked: bool,
    pub hovered: bool,
    pub is_local: bool,
    pub meta_win_rate: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PairSynergy {
    pub left: Role,
    pub right: Role,
    pub value: f32,
    /// Real pairwise sample (OP.GG duo or the draft matrix). Tag guesses are `false`,
    /// so insights can ignore them. The name stays `from_opgg` for existing callers.
    pub from_opgg: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TeamDraftModel {
    pub seats: Vec<DraftSeatView>,
    pub pairs: Vec<PairSynergy>,
    pub bans: Vec<u32>,
    pub picked: u32,
    pub meta_mean: f32,
    pub early: f32,
    pub mid: f32,
    pub late: f32,
    pub damage: f32,
    pub frontline: f32,
    pub synergy: f32,
    pub physical_share: f32,
    pub magic_share: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadarAxis {
    pub label: &'static str,
    pub blue: f32,
    pub red: f32,
    pub blue_share: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaneSpotlight {
    pub local_id: u32,
    pub local_name: String,
    pub enemy_id: u32,
    pub enemy_name: String,
    pub counter_win_rate: Option<f32>,
    pub source: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftAnalysis {
    pub stage: DraftStage,
    pub question: DraftQuestion,
    pub aram: bool,
    pub suggestions: Vec<DraftSuggestion>,
    pub allies: TeamDraftModel,
    pub enemies: TeamDraftModel,
    pub axes: Vec<RadarAxis>,
    pub win_probability: f32,
    /// Why the favored side is ahead, in gap units from the decomposed verdict.
    /// `None` when the draft is even, or when no single term is large enough to name.
    pub verdict_reason: Option<String>,
    pub insights: Vec<String>,
    pub spotlight: LaneSpotlight,
}

/// Everything the pure engine needs. Callers own the caches.
pub struct DraftInput<'a> {
    pub state: &'a ChampSelectState,
    pub catalog: &'a ChampionCatalog,
    pub meta: Option<&'a DraftMetaTable>,
    pub matchups: &'a [ChampionMatchupIntel],
    pub mastery: &'a [LocalMasteryEntry],
    pub personal: &'a [ChampionPoolEntry],
    pub owned: Option<&'a FxHashSet<u32>>,
    pub champion_pool: &'a [u32],
    pub ban_list: &'a [u32],
    pub min_mastery: u8,
    pub off_meta: bool,
    pub pool_only: bool,
    pub search: &'a str,
    pub question: DraftQuestion,
    pub role_override: Option<Role>,
    pub enemy_lane_overrides: &'a FxHashMap<u32, Role>,
    pub ally_lane_overrides: &'a FxHashMap<u32, Role>,
    pub show_hover_picks: bool,
    /// Loaded pairwise matrix. `None` keeps the OP.GG plus mastery curve.
    pub matrix: Option<&'a DraftMatrixIndex>,
}

/// Empirical Bayes shrink toward a 50% prior. A 40-game prior pulls a 3-game
/// 100% down to about 53.5%, so that streak cannot outrank a 5,000-game 54%.
pub fn shrunk_win_rate(win_rate: f32, games: f32) -> f32 {
    let games = if games.is_finite() {
        games.max(0.0)
    } else {
        0.0
    };
    let win_rate = if win_rate.is_finite() {
        win_rate.clamp(0.0, 1.0)
    } else {
        0.5
    };
    (games / (games + SHRINK_PRIOR)) * win_rate + (SHRINK_PRIOR / (games + SHRINK_PRIOR)) * 0.5
}

/// OP.GG sometimes sends `52.1` and sometimes `0.521`.
pub fn normalize_rate(value: f32) -> f32 {
    if !value.is_finite() || value <= 0.0 {
        return 0.0;
    }
    if value > 1.0 {
        (value / 100.0).clamp(0.0, 1.0)
    } else {
        value
    }
}

/// `blue / (blue + red)`, or `0.5` when both sides are zero.
/// Non-finite and negative inputs are treated as zero before the ratio, so a
/// negative side cannot push the share above 1.
pub fn axis_share(blue: f32, red: f32) -> f32 {
    let blue = if blue.is_finite() && blue > 0.0 {
        blue
    } else {
        0.0
    };
    let red = if red.is_finite() && red > 0.0 {
        red
    } else {
        0.0
    };
    let sum = blue + red;
    if sum > 0.0 { blue / sum } else { 0.5 }
}

/// Lifts negative synergy so the radar ratio stays defined. A 0–0 tie becomes 0.05 / 0.05.
pub fn synergy_shift(blue: f32, red: f32) -> (f32, f32) {
    let blue = if blue.is_finite() { blue } else { 0.0 };
    let red = if red.is_finite() { red } else { 0.0 };
    let shift = 0.0_f32.max(-blue).max(-red) + 0.05;
    (blue + shift, red + shift)
}

pub fn draft_stage(state: &ChampSelectState) -> DraftStage {
    let local_locked = state
        .allies
        .iter()
        .any(|seat| seat.is_local && seat.locked && seat.champion_id != 0)
        || state.local_action.as_ref().is_some_and(|action| {
            action.is_completed()
                && action.kind == ChampSelectActionKind::Pick
                && state.local_champion_id.is_some()
        });
    if local_locked {
        return DraftStage::Locked;
    }
    let phase = state
        .timer
        .as_ref()
        .map(|timer| timer.phase.to_ascii_uppercase())
        .unwrap_or_default();
    if phase == "PLANNING" {
        return DraftStage::Planning;
    }
    if let Some(action) = &state.local_action
        && !action.is_completed()
    {
        return match action.kind {
            ChampSelectActionKind::Ban => DraftStage::Ban,
            ChampSelectActionKind::Pick => DraftStage::Pick,
        };
    }
    if phase.contains("BAN") && !phase.contains("PICK") {
        return DraftStage::Ban;
    }
    let empty = state.allies.is_empty()
        && state.enemies.is_empty()
        && state.local_action.is_none()
        && state.timer.is_none()
        && state.local_champion_id.is_none();
    if empty {
        DraftStage::Idle
    } else if state.local_champion_id.is_some() && phase.contains("FINAL") {
        DraftStage::Locked
    } else {
        DraftStage::Pick
    }
}

pub fn tier_label(tier: u8, win_rate: f32) -> String {
    match tier {
        1 if win_rate >= 0.525 => "OP".to_string(),
        1 => "S".to_string(),
        2 => "A".to_string(),
        3 => "B".to_string(),
        4 => "C".to_string(),
        5 => "D".to_string(),
        _ => win_rate_tier(win_rate).to_string(),
    }
}

fn win_rate_tier(win_rate: f32) -> &'static str {
    if win_rate >= 0.53 {
        "OP"
    } else if win_rate >= 0.515 {
        "S"
    } else if win_rate >= 0.505 {
        "A"
    } else if win_rate >= 0.495 {
        "B"
    } else if win_rate >= 0.485 {
        "C"
    } else {
        "D"
    }
}

pub fn next_lane(role: Role) -> Role {
    match role {
        Role::Top => Role::Jungle,
        Role::Jungle => Role::Mid,
        Role::Mid => Role::Adc,
        Role::Adc => Role::Support,
        _ => Role::Top,
    }
}

pub fn analyze_draft(input: &DraftInput<'_>) -> DraftAnalysis {
    let stage = draft_stage(input.state);
    let aram = input.state.queue.is_aram();
    let role = effective_role(input);
    let allies = build_team(
        &input.state.allies,
        &input.state.ally_bans,
        input,
        false,
        aram,
    );
    let enemies = build_team(
        &input.state.enemies,
        &input.state.enemy_bans,
        input,
        true,
        aram,
    );
    let spotlight = spotlight(input, &allies, &enemies, role);
    let (win_probability, verdict_reason) = evaluate_verdict(input, &allies, &enemies);
    let axes = radar_axes(&allies, &enemies);
    let insights = draft_insights(&allies, &enemies, &spotlight, &axes);
    let suggestions = if input.question == DraftQuestion::Build {
        Vec::new()
    } else {
        rank_suggestions(input, role, &allies, &enemies, &spotlight)
    };
    DraftAnalysis {
        stage,
        question: input.question,
        aram,
        suggestions,
        allies,
        enemies,
        axes,
        win_probability,
        verdict_reason,
        insights,
        spotlight,
    }
}

fn effective_role(input: &DraftInput<'_>) -> Role {
    if input.state.queue.is_aram() {
        return Role::All;
    }
    if let Some(role) = input.role_override.filter(|role| is_lane(*role)) {
        return role;
    }
    if is_lane(input.state.local_role) {
        return input.state.local_role;
    }
    input
        .state
        .allies
        .iter()
        .find(|seat| seat.is_local)
        .map(|seat| seat.role)
        .filter(|role| is_lane(*role))
        .unwrap_or(Role::Mid)
}

#[cfg(test)]
fn empty_role_map() -> &'static FxHashMap<u32, Role> {
    static EMPTY: std::sync::OnceLock<FxHashMap<u32, Role>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(FxHashMap::default)
}

fn is_lane(role: Role) -> bool {
    matches!(
        role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    )
}

fn shown_id(seat: &ChampSelectSeat, show_hover: bool) -> u32 {
    if seat.champion_id != 0 {
        seat.champion_id
    } else if show_hover && seat.pick_intent != 0 {
        seat.pick_intent
    } else {
        0
    }
}

fn build_team(
    seats: &[ChampSelectSeat],
    bans: &[u32],
    input: &DraftInput<'_>,
    enemy_side: bool,
    aram: bool,
) -> TeamDraftModel {
    let overrides = if enemy_side {
        input.enemy_lane_overrides
    } else {
        input.ally_lane_overrides
    };
    let placed = if aram {
        seats
            .iter()
            .map(|seat| {
                seat_view(
                    seat,
                    seat.role,
                    shown_id(seat, input.show_hover_picks),
                    input,
                )
            })
            .collect()
    } else {
        place_lanes(seats, overrides, input).to_vec()
    };
    assemble_team(placed, bans.to_vec(), input, aram)
}

fn assemble_team(
    seats: Vec<DraftSeatView>,
    bans: Vec<u32>,
    input: &DraftInput<'_>,
    aram: bool,
) -> TeamDraftModel {
    let picked_views: Vec<_> = seats.iter().filter(|seat| seat.champion_id != 0).collect();
    let picked = picked_views.len() as u32;
    let mut meta_sum = 0.0;
    let mut early = 0.0;
    let mut mid = 0.0;
    let mut late = 0.0;
    let mut damage_sum = 0.0;
    let mut front_sum = 0.0;
    let mut physical_sum = 0.0;
    for seat in &picked_views {
        let info = input.catalog.by_id.get(&seat.champion_id);
        let damage = damage_type_for(input.matchups, seat.champion_id, seat.role);
        let (physical, _) = damage_shares(info, damage);
        let meta = champion_strength(input, seat.champion_id, seat.role);
        let (early_w, mid_w, late_w) = scaling_weights(info);
        meta_sum += meta;
        early += meta * early_w;
        mid += meta * mid_w;
        late += meta * late_w;
        physical_sum += physical;
        if !has_tag(info, "tank") {
            damage_sum += meta;
        }
        if has_tag(info, "tank") || has_tag(info, "fighter") {
            front_sum += meta;
        }
    }
    let denom = (picked as f32).max(1.0);
    let pairs = if aram {
        Vec::new()
    } else {
        adjacent_pairs(&seats, input)
    };
    let synergy = if pairs.is_empty() {
        if aram {
            aram_synergy(&picked_views, input)
        } else {
            0.0
        }
    } else {
        pairs.iter().map(|pair| pair.value).sum::<f32>() / pairs.len() as f32
    };
    TeamDraftModel {
        seats,
        pairs,
        bans,
        picked,
        meta_mean: if picked == 0 { 0.5 } else { meta_sum / denom },
        early: if picked == 0 { 0.0 } else { early / denom },
        mid: if picked == 0 { 0.0 } else { mid / denom },
        late: if picked == 0 { 0.0 } else { late / denom },
        damage: if picked == 0 { 0.0 } else { damage_sum / denom },
        frontline: if picked == 0 { 0.0 } else { front_sum / denom },
        synergy,
        physical_share: if picked == 0 {
            0.5
        } else {
            physical_sum / denom
        },
        magic_share: if picked == 0 {
            0.5
        } else {
            1.0 - physical_sum / denom
        },
    }
}

/// Explicit overrides take their lane first. A champion pushed off that lane
/// takes the role the override vacated, so a drag swaps the two emplacements
/// even when an earlier lane is still open.
fn place_lanes(
    seats: &[ChampSelectSeat],
    overrides: &FxHashMap<u32, Role>,
    input: &DraftInput<'_>,
) -> [DraftSeatView; 5] {
    struct Pending<'a> {
        seat: &'a ChampSelectSeat,
        shown: u32,
        natural: Role,
        target: Role,
        explicit: bool,
    }

    let pending: Vec<Pending<'_>> = seats
        .iter()
        .map(|seat| {
            let shown = shown_id(seat, input.show_hover_picks);
            let explicit = if shown == 0 {
                None
            } else {
                overrides.get(&shown).copied().filter(|role| is_lane(*role))
            };
            Pending {
                seat,
                shown,
                natural: seat.role,
                target: explicit.unwrap_or(seat.role),
                explicit: explicit.is_some(),
            }
        })
        .collect();

    let mut slots: [Option<DraftSeatView>; 5] = Default::default();
    let mut vacated = [false; 5];
    let mut placed = vec![false; pending.len()];

    for (index, claim) in pending.iter().enumerate() {
        if !claim.explicit {
            continue;
        }
        let Some(lane) = lane_index(claim.target) else {
            continue;
        };
        if slots[lane].is_some() {
            continue;
        }
        if claim.natural != claim.target
            && let Some(natural_lane) = lane_index(claim.natural)
        {
            vacated[natural_lane] = true;
        }
        slots[lane] = Some(seat_view(claim.seat, claim.target, claim.shown, input));
        placed[index] = true;
    }

    // Picked champions beat an empty seat that was assigned the same role.
    for champions_first in [true, false] {
        for (index, claim) in pending.iter().enumerate() {
            if placed[index] || (claim.shown != 0) != champions_first {
                continue;
            }
            let Some(lane) = lane_index(claim.natural) else {
                continue;
            };
            if slots[lane].is_some() {
                continue;
            }
            slots[lane] = Some(seat_view(claim.seat, claim.natural, claim.shown, input));
            placed[index] = true;
            vacated[lane] = false;
        }
    }

    for (index, claim) in pending.iter().enumerate() {
        if placed[index] {
            continue;
        }
        let lane = (0..5)
            .find(|lane| slots[*lane].is_none() && vacated[*lane])
            .or_else(|| slots.iter().position(|slot| slot.is_none()));
        let Some(lane) = lane else {
            continue;
        };
        vacated[lane] = false;
        slots[lane] = Some(seat_view(claim.seat, role_at(lane), claim.shown, input));
    }

    std::array::from_fn(|index| {
        slots[index]
            .clone()
            .unwrap_or_else(|| blank_seat(role_at(index)))
    })
}

fn seat_view(
    seat: &ChampSelectSeat,
    role: Role,
    shown: u32,
    input: &DraftInput<'_>,
) -> DraftSeatView {
    let meta_win_rate = if shown == 0 {
        None
    } else {
        meta_row(input.meta, shown, role).map(|row| normalize_rate(row.win_rate))
    };
    DraftSeatView {
        role,
        champion_id: shown,
        champion_name: if shown == 0 {
            String::new()
        } else {
            input.catalog.name(shown).to_string()
        },
        locked: seat.locked && seat.champion_id != 0,
        hovered: shown != 0 && !seat.locked,
        is_local: seat.is_local,
        meta_win_rate,
    }
}

fn blank_seat(role: Role) -> DraftSeatView {
    DraftSeatView {
        role,
        champion_id: 0,
        champion_name: String::new(),
        locked: false,
        hovered: false,
        is_local: false,
        meta_win_rate: None,
    }
}

fn lane_index(role: Role) -> Option<usize> {
    Some(match role {
        Role::Top => 0,
        Role::Jungle => 1,
        Role::Mid => 2,
        Role::Adc => 3,
        Role::Support => 4,
        _ => return None,
    })
}

fn role_at(index: usize) -> Role {
    match index {
        0 => Role::Top,
        1 => Role::Jungle,
        2 => Role::Mid,
        3 => Role::Adc,
        _ => Role::Support,
    }
}

fn adjacent_pairs(seats: &[DraftSeatView], input: &DraftInput<'_>) -> Vec<PairSynergy> {
    const PAIRS: [(usize, usize); 3] = [(0, 1), (1, 2), (3, 4)];
    let mut pairs = Vec::new();
    for (left_index, right_index) in PAIRS {
        let Some(left) = seats.get(left_index) else {
            continue;
        };
        let Some(right) = seats.get(right_index) else {
            continue;
        };
        if left.champion_id == 0 || right.champion_id == 0 {
            continue;
        }
        let (value, from_opgg) = synergy_between(
            left.champion_id,
            left.role,
            right.champion_id,
            right.role,
            input,
        );
        pairs.push(PairSynergy {
            left: left.role,
            right: right.role,
            value,
            from_opgg,
        });
    }
    pairs
}

fn aram_synergy(seats: &[&DraftSeatView], input: &DraftInput<'_>) -> f32 {
    let mut total = 0.0;
    let mut count = 0.0;
    for (index, left) in seats.iter().enumerate() {
        for right in seats.iter().skip(index + 1) {
            let (value, _) = synergy_between(
                left.champion_id,
                Role::All,
                right.champion_id,
                Role::All,
                input,
            );
            total += value;
            count += 1.0;
        }
    }
    if count == 0.0 { 0.0 } else { total / count }
}

fn synergy_between(
    left_id: u32,
    left_role: Role,
    right_id: u32,
    right_role: Role,
    input: &DraftInput<'_>,
) -> (f32, bool) {
    if let Some(delta) =
        opgg_synergy_delta(input.matchups, left_id, left_role, right_id, right_role).or_else(|| {
            opgg_synergy_delta(input.matchups, right_id, right_role, left_id, left_role)
        })
    {
        return (delta.clamp(-0.08, 0.08), true);
    }
    if let Some(matrix) = input.matrix
        && let Some((delta, games)) = matrix.ally_synergy_delta(left_id, right_id)
        && games >= 30
        && delta.is_finite()
    {
        return (delta.clamp(-0.08, 0.08), true);
    }
    let left = input.catalog.by_id.get(&left_id);
    let right = input.catalog.by_id.get(&right_id);
    (
        tag_synergy(left, right, Some((left_role, right_role))).clamp(-0.02, 0.02),
        false,
    )
}

fn opgg_synergy_delta(
    matchups: &[ChampionMatchupIntel],
    owner: u32,
    owner_role: Role,
    partner: u32,
    partner_role: Role,
) -> Option<f32> {
    let mut fallback = None;
    for intel in matchups.iter().filter(|intel| intel.champion_id == owner) {
        let Some(delta) = synergy_delta_in(intel, partner, partner_role) else {
            continue;
        };
        if role_compatible(intel.role, owner_role) {
            return Some(delta);
        }
        if fallback.is_none() {
            fallback = Some(delta);
        }
    }
    fallback
}

fn synergy_delta_in(intel: &ChampionMatchupIntel, partner: u32, partner_role: Role) -> Option<f32> {
    let mut fallback = None;
    for entry in intel
        .synergies
        .iter()
        .filter(|entry| entry.champion_id == partner)
    {
        let Some(delta) = entry_synergy_delta(entry) else {
            continue;
        };
        if role_compatible(entry.position, partner_role) {
            return Some(delta);
        }
        if fallback.is_none() {
            fallback = Some(delta);
        }
    }
    fallback
}

fn entry_synergy_delta(entry: &DraftSynergyEntry) -> Option<f32> {
    let win_rate = normalize_rate(entry.win_rate);
    if win_rate <= 0.0 {
        return None;
    }
    Some(if entry.play > 0 {
        shrunk_win_rate(win_rate, entry.play as f32) - 0.5
    } else {
        win_rate - 0.5
    })
}

fn role_compatible(left: Role, right: Role) -> bool {
    left == right || left == Role::All || right == Role::All
}

fn tag_synergy(
    left: Option<&ChampionInfo>,
    right: Option<&ChampionInfo>,
    roles: Option<(Role, Role)>,
) -> f32 {
    let marksman_support = (has_tag(left, "marksman") && has_tag(right, "support"))
        || (has_tag(right, "marksman") && has_tag(left, "support"));
    if marksman_support {
        // Stay under the 0.012 insight floor. Tag guesses are not real pair data.
        return 0.008;
    }
    if has_tag(left, "marksman") && has_tag(right, "marksman") {
        return -0.01;
    }
    if is_enchanter(left) && is_enchanter(right) {
        return -0.01;
    }
    let assassin_tank = (has_tag(left, "assassin") && has_tag(right, "tank"))
        || (has_tag(right, "assassin") && has_tag(left, "tank"));
    if assassin_tank && skirmish_pair(roles) {
        return 0.01;
    }
    0.0
}

fn is_enchanter(info: Option<&ChampionInfo>) -> bool {
    has_tag(info, "support")
        && !has_tag(info, "tank")
        && !has_tag(info, "fighter")
        && !has_tag(info, "marksman")
}

fn skirmish_pair(roles: Option<(Role, Role)>) -> bool {
    let Some((left, right)) = roles else {
        return false;
    };
    let pair = (left, right);
    matches!(
        pair,
        (Role::Top, Role::Jungle)
            | (Role::Jungle, Role::Top)
            | (Role::Jungle, Role::Mid)
            | (Role::Mid, Role::Jungle)
    )
}

fn has_tag(info: Option<&ChampionInfo>, tag: &str) -> bool {
    info.is_some_and(|info| {
        info.tags
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(tag))
    })
}

fn scaling_weights(info: Option<&ChampionInfo>) -> (f32, f32, f32) {
    if has_tag(info, "marksman") {
        (0.15, 0.35, 0.50)
    } else if has_tag(info, "assassin") {
        (0.45, 0.40, 0.15)
    } else if has_tag(info, "tank") {
        (0.30, 0.40, 0.30)
    } else if has_tag(info, "mage") {
        (0.25, 0.40, 0.35)
    } else if has_tag(info, "support") {
        (0.20, 0.40, 0.40)
    } else if has_tag(info, "fighter") {
        (0.35, 0.40, 0.25)
    } else {
        (0.33, 0.34, 0.33)
    }
}

fn damage_shares(info: Option<&ChampionInfo>, damage: DamageType) -> (f32, f32) {
    let from_kit = kit_shares(info);
    let prior = match damage {
        DamageType::Ad => Some((0.82, 0.18)),
        DamageType::Ap => Some((0.18, 0.82)),
        DamageType::Mixed => Some((0.50, 0.50)),
        DamageType::Unknown => None,
    };
    let Some((physical, magic)) = prior else {
        return from_kit;
    };
    if info.is_some_and(|info| info.attack + info.magic > 0) {
        let blended = 0.65 * physical + 0.35 * from_kit.0;
        (blended, 1.0 - blended)
    } else {
        (physical, magic)
    }
}

fn kit_shares(info: Option<&ChampionInfo>) -> (f32, f32) {
    let Some(info) = info else {
        return (0.5, 0.5);
    };
    let attack = f32::from(info.attack);
    let magic = f32::from(info.magic);
    let sum = attack + magic;
    if sum > 0.0 {
        return (attack / sum, magic / sum);
    }
    let physical = has_tag(Some(info), "marksman")
        || has_tag(Some(info), "fighter")
        || has_tag(Some(info), "assassin");
    let magical = has_tag(Some(info), "mage");
    match (physical, magical) {
        (true, false) => (0.75, 0.25),
        (false, true) => (0.25, 0.75),
        _ => (0.5, 0.5),
    }
}

fn damage_type_for(matchups: &[ChampionMatchupIntel], champion_id: u32, role: Role) -> DamageType {
    matchups
        .iter()
        .find(|intel| {
            intel.champion_id == champion_id
                && (intel.role == role || intel.role == Role::All || role == Role::All)
        })
        .map(|intel| intel.damage_type)
        .unwrap_or(DamageType::Unknown)
}

fn meta_row(
    table: Option<&DraftMetaTable>,
    champion_id: u32,
    role: Role,
) -> Option<&LaneMetaChampion> {
    let table = table?;
    if is_lane(role) {
        table.lookup(champion_id, role)
    } else {
        table.best_row(champion_id)
    }
}

/// OP.GG win rate, blended with the matrix role rate when both exist.
/// A missing or non-positive win rate is absent, not a 0% sample.
fn champion_strength(input: &DraftInput<'_>, champion_id: u32, role: Role) -> f32 {
    let opgg = meta_row(input.meta, champion_id, role).and_then(|row| {
        let rate = normalize_rate(row.win_rate);
        (rate > 0.0).then(|| shrunk_win_rate(rate, row.play as f32))
    });
    let matrix = input.matrix.and_then(|matrix| {
        let (rate, games) = matrix.champion_role_win_rate(champion_id, role)?;
        if !rate.is_finite() || rate <= 0.0 || games == 0 {
            None
        } else {
            Some(shrunk_win_rate(rate, games as f32))
        }
    });
    match (opgg, matrix) {
        (Some(opgg), Some(matrix)) => 0.55 * opgg + 0.45 * matrix,
        (Some(opgg), None) => opgg,
        (None, Some(matrix)) => matrix,
        (None, None) => 0.5,
    }
}

fn spotlight(
    input: &DraftInput<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
    role: Role,
) -> LaneSpotlight {
    let local = allies
        .seats
        .iter()
        .find(|seat| seat.is_local && seat.champion_id != 0)
        .or_else(|| {
            input
                .state
                .local_champion_id
                .and_then(|id| allies.seats.iter().find(|seat| seat.champion_id == id))
        });
    let local_id = local
        .map(|seat| seat.champion_id)
        .or(input.state.local_champion_id)
        .unwrap_or(0);
    let enemy = if is_lane(role) {
        enemies
            .seats
            .iter()
            .find(|seat| seat.role == role && seat.champion_id != 0)
    } else {
        enemies.seats.iter().find(|seat| seat.champion_id != 0)
    };
    let enemy_id = enemy
        .map(|seat| seat.champion_id)
        .or(input.state.opponent_champion_id)
        .filter(|id| *id != 0)
        .unwrap_or(0);
    let (counter_win_rate, source) = if local_id != 0 && enemy_id != 0 {
        if let Some(rate) = counter_win_rate(input.matchups, enemy_id, role, local_id) {
            (Some(rate), "OP.GG counter")
        } else if meta_row(input.meta, local_id, role).is_some() {
            (None, "OP.GG meta")
        } else {
            (None, "none")
        }
    } else {
        (None, "none")
    };
    LaneSpotlight {
        local_id,
        local_name: champion_label(input.catalog, local_id),
        enemy_id,
        enemy_name: champion_label(input.catalog, enemy_id),
        counter_win_rate,
        source,
    }
}

fn champion_label(catalog: &ChampionCatalog, id: u32) -> String {
    if id == 0 {
        String::new()
    } else {
        let name = catalog.name(id);
        if name == "Unknown" {
            format!("Champion {id}")
        } else {
            name.to_string()
        }
    }
}

fn counter_win_rate(
    matchups: &[ChampionMatchupIntel],
    subject_id: u32,
    role: Role,
    other_id: u32,
) -> Option<f32> {
    let entry = counter_entry(matchups, subject_id, role, other_id)?;
    let rate = if entry.counter_win_rate > 0.0 {
        normalize_rate(entry.counter_win_rate)
    } else if entry.my_win_rate > 0.0 {
        1.0 - normalize_rate(entry.my_win_rate)
    } else {
        return None;
    };
    (rate > 0.0).then_some(rate)
}

/// Resolves `local_id`'s lane win rate (0.0..=1.0) against `enemy_id` from
/// enemy matchup intel, reverse candidate matchup intel, or the pairwise draft matrix.
fn lane_vs_win_rate(
    input: &DraftInput<'_>,
    local_id: u32,
    role: Role,
    enemy_id: u32,
) -> Option<f32> {
    if let Some(rate) = counter_win_rate(input.matchups, enemy_id, role, local_id) {
        return Some(rate);
    }
    if let Some(entry) = counter_entry(input.matchups, local_id, role, enemy_id) {
        let rate = if entry.my_win_rate > 0.0 {
            normalize_rate(entry.my_win_rate)
        } else if entry.counter_win_rate > 0.0 {
            1.0 - normalize_rate(entry.counter_win_rate)
        } else {
            0.0
        };
        if rate > 0.0 {
            return Some(rate);
        }
    }
    if let Some(matrix) = input.matrix
        && let Some((rate, games)) = matrix.enemy_win_rate(local_id, enemy_id)
        && games > 0
    {
        return Some(rate);
    }
    None
}

fn counter_entry(
    matchups: &[ChampionMatchupIntel],
    subject_id: u32,
    role: Role,
    other_id: u32,
) -> Option<&DraftCounterEntry> {
    let intel = matchups.iter().find(|intel| {
        intel.champion_id == subject_id
            && (intel.role == role || intel.role == Role::All || role == Role::All)
    })?;
    intel
        .weak_counters
        .iter()
        .chain(intel.strong_counters.iter())
        .find(|entry| entry.champion_id == other_id)
}

fn lane_matchup(input: &DraftInput<'_>, local_id: u32, enemy_id: u32, role: Role) -> (f32, bool) {
    if local_id == 0 || enemy_id == 0 {
        return (0.0, false);
    }
    if let Some(entry) = counter_entry(input.matchups, enemy_id, role, local_id) {
        let rate = counter_win_rate(input.matchups, enemy_id, role, local_id).unwrap_or(0.5);
        return (shrunk_win_rate(rate, entry.play as f32) - 0.5, true);
    }
    let local_meta = meta_row(input.meta, local_id, role)
        .map(|row| shrunk_win_rate(normalize_rate(row.win_rate), row.play as f32));
    let enemy_meta = meta_row(input.meta, enemy_id, role)
        .map(|row| shrunk_win_rate(normalize_rate(row.win_rate), row.play as f32));
    match (local_meta, enemy_meta) {
        (Some(local), Some(enemy)) => (local - enemy, false),
        _ => (0.0, false),
    }
}

/// Which side the draft win share favors. A rounded gap under 3 points stays even.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftEdge {
    Blue,
    Red,
    Even,
}

impl DraftEdge {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Blue => "Your team favored",
            Self::Red => "Enemy favored",
            Self::Even => "Even",
        }
    }
}

pub fn draft_edge(blue_share: f32) -> DraftEdge {
    let share = if blue_share.is_finite() {
        blue_share.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let points = (share * 100.0).round() as i32 - 50;
    if points >= 3 {
        DraftEdge::Blue
    } else if points <= -3 {
        DraftEdge::Red
    } else {
        DraftEdge::Even
    }
}

#[derive(Clone, Copy)]
struct VerdictTerms {
    meta: f32,
    synergy: f32,
    matchup: f32,
    frontline: f32,
    damage_mix: f32,
    matrix: f32,
}

impl VerdictTerms {
    fn sum(self) -> f32 {
        self.meta + self.synergy + self.matchup + self.frontline + self.damage_mix + self.matrix
    }

    fn negated(self) -> Self {
        Self {
            meta: -self.meta,
            synergy: -self.synergy,
            matchup: -self.matchup,
            frontline: -self.frontline,
            damage_mix: -self.damage_mix,
            matrix: -self.matrix,
        }
    }
}

/// Team win share and the single sentence that explains a non-even edge.
///
/// Swapping the two teams complements the share exactly. A mirror (same
/// champions in the same seats) is `0.5`. Mastery and champion-pool comfort
/// stay out of this curve; they only affect pick suggestions.
fn evaluate_verdict(
    input: &DraftInput<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
) -> (f32, Option<String>) {
    let ally_key = team_key(allies);
    let enemy_key = team_key(enemies);
    if ally_key == enemy_key {
        return (0.5, None);
    }
    let canonical = ally_key < enemy_key;
    let (first, second) = if canonical {
        (allies, enemies)
    } else {
        (enemies, allies)
    };
    let terms = verdict_terms(input, first, second);
    let share = logistic_share(terms.sum(), verdict_confidence(first, second));
    let (share, terms) = if canonical {
        (share, terms)
    } else {
        (1.0 - share, terms.negated())
    };
    (share, verdict_reason(share, terms))
}

fn team_key(team: &TeamDraftModel) -> Vec<(u8, u32)> {
    team.seats
        .iter()
        .map(|seat| (role_key(seat.role), seat.champion_id))
        .collect()
}

fn role_key(role: Role) -> u8 {
    match role {
        Role::Top => 0,
        Role::Jungle => 1,
        Role::Mid => 2,
        Role::Adc => 3,
        Role::Support => 4,
        Role::None => 5,
        Role::All => 6,
    }
}

fn verdict_confidence(allies: &TeamDraftModel, enemies: &TeamDraftModel) -> f32 {
    let filled = ((allies.picked.min(5) + enemies.picked.min(5)) as f32 / 10.0).clamp(0.0, 1.0);
    0.50 + 0.50 * filled
}

fn logistic_share(gap: f32, confidence: f32) -> f32 {
    let x = gap * confidence / VERDICT_LOGISTIC_SCALE;
    if !x.is_finite() {
        return if gap > 0.0 {
            1.0
        } else if gap < 0.0 {
            0.0
        } else {
            0.5
        };
    }
    let share = 1.0 / (1.0 + (-x).exp());
    if share.is_finite() {
        share.clamp(0.0, 1.0)
    } else if gap > 0.0 {
        1.0
    } else if gap < 0.0 {
        0.0
    } else {
        0.5
    }
}

fn verdict_terms(
    input: &DraftInput<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
) -> VerdictTerms {
    if allies.picked == 0 && enemies.picked == 0 {
        return VerdictTerms {
            meta: 0.0,
            synergy: 0.0,
            matchup: 0.0,
            frontline: 0.0,
            damage_mix: 0.0,
            matrix: 0.0,
        };
    }
    let (frontline, damage_mix) = composition_terms(allies, enemies);
    VerdictTerms {
        meta: 0.65 * allies.meta_mean - 0.65 * enemies.meta_mean,
        synergy: 0.20 * allies.synergy - 0.20 * enemies.synergy,
        matchup: 0.10 * symmetric_matchup_edge(input, allies, enemies),
        frontline,
        damage_mix,
        matrix: matrix_matchup_gap(input, allies, enemies),
    }
}

fn verdict_reason(share: f32, terms: VerdictTerms) -> Option<String> {
    if draft_edge(share) == DraftEdge::Even {
        return None;
    }
    let favored_positive = draft_edge(share) == DraftEdge::Blue;
    let candidates = [
        (terms.meta, "Stronger meta picks"),
        (terms.synergy, "Stronger pair synergy"),
        (terms.matchup, "Favorable lane matchups"),
        (terms.frontline, "Stronger frontline"),
        (terms.damage_mix, "Better damage mix"),
        (terms.matrix, "Stronger matchup data"),
    ];
    let mut best_value = f32::NEG_INFINITY;
    let mut best_label: Option<&str> = None;
    for (value, label) in candidates {
        if !value.is_finite() {
            continue;
        }
        let directed = if favored_positive { value } else { -value };
        if directed > best_value {
            best_value = directed;
            best_label = Some(label);
        }
    }
    if best_value < VERDICT_REASON_FLOOR {
        None
    } else {
        best_label.map(str::to_string)
    }
}

/// Mean lane edge from real counter samples. Positive means `allies` win the lanes.
/// Missing lanes are skipped. There is no meta-rate fallback.
fn symmetric_matchup_edge(
    input: &DraftInput<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
) -> f32 {
    let mut sum = 0.0;
    let mut count = 0.0;
    let use_lanes = allies
        .seats
        .iter()
        .chain(enemies.seats.iter())
        .any(|seat| is_lane(seat.role));
    if use_lanes {
        for role in Role::LANES {
            let Some(ally) = allies
                .seats
                .iter()
                .find(|seat| seat.role == role && seat.champion_id != 0)
            else {
                continue;
            };
            let Some(enemy) = enemies
                .seats
                .iter()
                .find(|seat| seat.role == role && seat.champion_id != 0)
            else {
                continue;
            };
            if let Some(edge) =
                lane_counter_edge(input.matchups, ally.champion_id, enemy.champion_id, role)
            {
                sum += edge;
                count += 1.0;
            }
        }
    } else {
        for (ally, enemy) in allies.seats.iter().zip(enemies.seats.iter()) {
            if ally.champion_id == 0 || enemy.champion_id == 0 {
                continue;
            }
            if let Some(edge) = lane_counter_edge(
                input.matchups,
                ally.champion_id,
                enemy.champion_id,
                Role::All,
            ) {
                sum += edge;
                count += 1.0;
            }
        }
    }
    if count == 0.0 { 0.0 } else { sum / count }
}

/// Ally win-rate edge in one lane. Both counter sheets are averaged when present,
/// and a single sheet is read in the direction that stays antisymmetric after a swap.
fn lane_counter_edge(
    matchups: &[ChampionMatchupIntel],
    ally_id: u32,
    enemy_id: u32,
    role: Role,
) -> Option<f32> {
    if ally_id == 0 || enemy_id == 0 || ally_id == enemy_id {
        return None;
    }
    let (rate, play) = symmetric_ally_win_rate(matchups, ally_id, enemy_id, role)?;
    Some(shrunk_win_rate(rate, play) - 0.5)
}

fn symmetric_ally_win_rate(
    matchups: &[ChampionMatchupIntel],
    ally_id: u32,
    enemy_id: u32,
    role: Role,
) -> Option<(f32, f32)> {
    let from_enemy = counter_observation(matchups, enemy_id, role, ally_id);
    let from_ally = counter_observation(matchups, ally_id, role, enemy_id)
        .map(|(enemy_rate, play)| (1.0 - enemy_rate, play));
    match (from_enemy, from_ally) {
        (Some((left, left_play)), Some((right, right_play))) => {
            Some(((left + right) * 0.5, (left_play + right_play) * 0.5))
        }
        (Some(rate), None) | (None, Some(rate)) => Some(rate),
        (None, None) => None,
    }
}

fn counter_observation(
    matchups: &[ChampionMatchupIntel],
    subject_id: u32,
    role: Role,
    other_id: u32,
) -> Option<(f32, f32)> {
    let entry = counter_entry(matchups, subject_id, role, other_id)?;
    let rate = counter_win_rate(matchups, subject_id, role, other_id)?;
    Some((rate, entry.play as f32))
}

fn matrix_matchup_gap(
    input: &DraftInput<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
) -> f32 {
    let Some(matrix) = input.matrix else {
        return 0.0;
    };
    let ally_syn = weighted_ally_synergy(matrix, &allies.seats);
    let enemy_syn = weighted_ally_synergy(matrix, &enemies.seats);
    let counters = weighted_enemy_counters(matrix, &allies.seats, &enemies.seats);
    (0.50 * (ally_syn - enemy_syn) + 0.35 * counters).clamp(-0.10, 0.10)
}

fn weighted_ally_synergy(matrix: &DraftMatrixIndex, seats: &[DraftSeatView]) -> f32 {
    let picked: Vec<_> = seats.iter().filter(|seat| seat.champion_id != 0).collect();
    let mut sum = 0.0;
    let mut count = 0.0;
    for left in 0..picked.len() {
        for right in (left + 1)..picked.len() {
            let Some((delta, _)) =
                matrix.ally_synergy_delta(picked[left].champion_id, picked[right].champion_id)
            else {
                continue;
            };
            let pair_weight = if adjacent_lane(picked[left].role, picked[right].role) {
                1.5
            } else {
                1.0
            };
            sum += delta * pair_weight;
            count += 1.0;
        }
    }
    if count == 0.0 { 0.0 } else { sum / count }
}

fn weighted_enemy_counters(
    matrix: &DraftMatrixIndex,
    allies: &[DraftSeatView],
    enemies: &[DraftSeatView],
) -> f32 {
    let mut sum = 0.0;
    let mut count = 0.0;
    for ally in allies.iter().filter(|seat| seat.champion_id != 0) {
        for enemy in enemies.iter().filter(|seat| seat.champion_id != 0) {
            let Some((delta, _)) = matrix.enemy_counter_delta(ally.champion_id, enemy.champion_id)
            else {
                continue;
            };
            let pair_weight = if is_lane(ally.role) && ally.role == enemy.role {
                2.0
            } else {
                1.0
            };
            sum += delta * pair_weight;
            count += 1.0;
        }
    }
    if count == 0.0 { 0.0 } else { sum / count }
}

fn adjacent_lane(left: Role, right: Role) -> bool {
    matches!(
        (left, right),
        (Role::Top, Role::Jungle)
            | (Role::Jungle, Role::Top)
            | (Role::Jungle, Role::Mid)
            | (Role::Mid, Role::Jungle)
            | (Role::Adc, Role::Support)
            | (Role::Support, Role::Adc)
    )
}

fn composition_terms(allies: &TeamDraftModel, enemies: &TeamDraftModel) -> (f32, f32) {
    if allies.picked == 0 || enemies.picked == 0 {
        return (0.0, 0.0);
    }
    let front = (allies.frontline - enemies.frontline).clamp(-0.35, 0.35);
    let mix = (damage_stack(enemies.physical_share) - damage_stack(allies.physical_share))
        .clamp(-0.35, 0.35);
    (0.06 * 0.6 * front, 0.06 * 0.4 * mix)
}

fn damage_stack(physical_share: f32) -> f32 {
    let extreme = (physical_share.clamp(0.0, 1.0) - 0.5).abs();
    ((extreme - 0.18) / 0.32).clamp(0.0, 1.0)
}

fn radar_axes(allies: &TeamDraftModel, enemies: &TeamDraftModel) -> Vec<RadarAxis> {
    let (synergy_blue, synergy_red) = synergy_shift(allies.synergy, enemies.synergy);
    let axes = vec![
        plain_axis("Early", allies.early, enemies.early),
        plain_axis("Mid", allies.mid, enemies.mid),
        plain_axis("Late", allies.late, enemies.late),
        plain_axis("Damage", allies.damage, enemies.damage),
        plain_axis("Frontline", allies.frontline, enemies.frontline),
        RadarAxis {
            label: "Synergy",
            blue: synergy_blue,
            red: synergy_red,
            blue_share: axis_share(synergy_blue, synergy_red),
        },
    ];
    debug_assert_eq!(
        axes.iter().map(|axis| axis.label).collect::<Vec<_>>(),
        ["Early", "Mid", "Late", "Damage", "Frontline", "Synergy"]
    );
    axes
}

fn plain_axis(label: &'static str, blue: f32, red: f32) -> RadarAxis {
    RadarAxis {
        label,
        blue,
        red,
        blue_share: axis_share(blue, red),
    }
}

fn draft_insights(
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
    spotlight: &LaneSpotlight,
    axes: &[RadarAxis],
) -> Vec<String> {
    let mut insights = Vec::new();
    if allies.picked > 0 && allies.physical_share >= 0.72 {
        insights.push("Blue side is stacked AD".to_string());
    } else if allies.picked > 0 && allies.physical_share <= 0.28 {
        insights.push("Blue side is stacked AP".to_string());
    }
    if enemies.picked > 0 && enemies.physical_share >= 0.72 {
        insights.push("Red side is stacked AD".to_string());
    } else if enemies.picked > 0 && enemies.physical_share <= 0.28 {
        insights.push("Red side is stacked AP".to_string());
    }
    if allies.picked > 0 && allies.frontline < 0.2 {
        let share = axes
            .iter()
            .find(|axis| axis.label == "Frontline")
            .map(|axis| axis.blue_share)
            .unwrap_or(0.5);
        if share < 0.42 {
            insights.push("Blue frontline is thin".to_string());
        }
    }
    if let Some(late) = axes.iter().find(|axis| axis.label == "Late") {
        if late.blue_share >= 0.56 {
            insights.push("Blue scales harder into late game".to_string());
        } else if late.blue_share <= 0.44 && allies.picked > 0 && enemies.picked > 0 {
            insights.push("Red side scales harder".to_string());
        }
    }
    if let Some(pair) = allies
        .pairs
        .iter()
        .filter(|pair| pair.from_opgg && pair.value >= 0.012)
        .max_by(|left, right| {
            left.value
                .partial_cmp(&right.value)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    {
        insights.push(format!("Strong {} synergy", pair_label(pair)));
    }
    if let Some(rate) = spotlight.counter_win_rate {
        if rate >= 0.53 && !spotlight.enemy_name.is_empty() {
            insights.push(format!("You counter {}", spotlight.enemy_name));
        } else if rate <= 0.47 && !spotlight.enemy_name.is_empty() {
            insights.push(format!("{} counters your lane", spotlight.enemy_name));
        }
    }
    insights.truncate(4);
    insights
}

fn pair_label(pair: &PairSynergy) -> &'static str {
    match (pair.left, pair.right) {
        (Role::Adc, Role::Support) | (Role::Support, Role::Adc) => "bot",
        (Role::Jungle, Role::Mid) | (Role::Mid, Role::Jungle) => "mid",
        _ => "jungle",
    }
}

fn rank_suggestions(
    input: &DraftInput<'_>,
    role: Role,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
    spotlight: &LaneSpotlight,
) -> Vec<DraftSuggestion> {
    let ban_mode = input.question == DraftQuestion::Ban;
    let search = input.search.trim().to_ascii_lowercase();
    let searching = !search.is_empty();
    let mut ids: Vec<u32> = input
        .catalog
        .by_id
        .keys()
        .copied()
        .filter(|id| *id != 0)
        .collect();
    if ids.is_empty()
        && let Some(meta) = input.meta
    {
        ids.extend(meta.lanes.iter().map(|row| row.champion_id));
    }
    ids.sort_unstable();
    ids.dedup();
    let excluded = excluded_ids(input, ban_mode);
    let mut ranked = Vec::new();
    for id in ids {
        if excluded.contains(&id) {
            continue;
        }
        let name = input.catalog.name(id).to_string();
        if searching && !name.to_ascii_lowercase().contains(&search) {
            continue;
        }
        let row = meta_row(input.meta, id, role);
        let off_meta = is_off_meta(input, row, id, role);
        let in_list = if ban_mode {
            input.ban_list.contains(&id)
        } else {
            input.champion_pool.contains(&id)
        };
        if input.pool_only && !in_list {
            continue;
        }
        let mastery = input
            .mastery
            .iter()
            .find(|entry| entry.champion_id == id)
            .map(|entry| entry.level)
            .unwrap_or(0);
        if !in_list {
            let allow_off = if ban_mode {
                searching
            } else {
                input.off_meta || searching
            };
            if off_meta && !allow_off {
                continue;
            }
            let floor = if ban_mode { 0 } else { input.min_mastery };
            if u32::from(floor) > mastery {
                continue;
            }
        }
        if !ban_mode
            && let Some(owned) = input.owned
            && !owned.contains(&id)
        {
            continue;
        }
        let candidate = ScoreCandidate {
            id,
            name: &name,
            role,
            row,
            off_meta,
            mastery,
            in_list,
        };
        let suggestion = if ban_mode {
            score_ban(input, candidate, allies, enemies)
        } else {
            score_pick(input, candidate, allies, enemies, spotlight)
        };
        ranked.push(suggestion);
    }
    ranked.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                right
                    .win_prob_delta_pp
                    .partial_cmp(&left.win_prob_delta_pp)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                right
                    .win_rate_delta_pp
                    .partial_cmp(&left.win_rate_delta_pp)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| left.champion_name.cmp(&right.champion_name))
    });
    ranked.truncate(SUGGESTION_LIMIT);
    ranked
}

fn excluded_ids(input: &DraftInput<'_>, ban_mode: bool) -> FxHashSet<u32> {
    let mut ids = FxHashSet::default();
    for id in input
        .state
        .ally_bans
        .iter()
        .chain(input.state.enemy_bans.iter())
    {
        if *id != 0 {
            ids.insert(*id);
        }
    }
    for seat in input.state.allies.iter().chain(input.state.enemies.iter()) {
        if seat.champion_id != 0 && (seat.locked || ban_mode) {
            ids.insert(seat.champion_id);
        }
        if !seat.is_local
            && seat.champion_id == 0
            && input.show_hover_picks
            && seat.pick_intent != 0
        {
            if ban_mode {
                continue;
            }
            if input
                .state
                .enemies
                .iter()
                .any(|enemy| enemy.cell_id == seat.cell_id)
            {
                ids.insert(seat.pick_intent);
            }
        }
    }
    for id in &input.state.enemy_champions {
        if *id != 0 && !ban_mode {
            ids.insert(*id);
        }
    }
    ids
}

fn is_off_meta(
    input: &DraftInput<'_>,
    row: Option<&LaneMetaChampion>,
    id: u32,
    role: Role,
) -> bool {
    if let Some(row) = row {
        return row.pick_rate < 0.015 || row.play < 200 || (row.tier >= 5 && row.pick_rate < 0.04);
    }
    input
        .matrix
        .and_then(|matrix| matrix.champion_role_win_rate(id, role))
        .is_none_or(|(_, games)| games < 200)
}

struct ScoreCandidate<'a> {
    id: u32,
    name: &'a str,
    role: Role,
    row: Option<&'a LaneMetaChampion>,
    off_meta: bool,
    mastery: u32,
    in_list: bool,
}

fn score_pick(
    input: &DraftInput<'_>,
    candidate: ScoreCandidate<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
    _spotlight: &LaneSpotlight,
) -> DraftSuggestion {
    let ScoreCandidate {
        id,
        name,
        role,
        row,
        off_meta,
        mastery,
        in_list: in_pool,
    } = candidate;
    let current = comp_win_probability(input, allies, enemies);
    let seated = seat_with_candidate(allies, input, role, id, name);
    let next = comp_win_probability(input, &seated, enemies);
    let win_prob_delta_pp = if current.is_finite() && next.is_finite() {
        100.0 * (next - current)
    } else {
        0.0
    };
    let mastery_bonus = if mastery >= 7 {
        0.06
    } else if mastery >= 5 {
        0.035
    } else if mastery > 0 || personal_games(input, id) > 0 {
        0.02
    } else {
        0.0
    };
    let pool_bonus = if in_pool { 0.045 } else { 0.0 };
    let score = win_prob_delta_pp / 100.0 + mastery_bonus + pool_bonus;
    let info = input.catalog.by_id.get(&id);
    let damage = damage_type_for(input.matchups, id, role);
    let (physical, magic) = damage_shares(info, damage);
    let matrix_rate = input
        .matrix
        .and_then(|matrix| matrix.champion_role_win_rate(id, role));
    let has_meta = row.is_some() || matrix_rate.is_some_and(|(_, games)| games >= 50);
    let meta_win_rate = row
        .map(|row| normalize_rate(row.win_rate))
        .or_else(|| matrix_rate.map(|(rate, _)| rate))
        .unwrap_or(0.0);
    let pick_rate = row.map(|row| normalize_rate(row.pick_rate)).unwrap_or(0.0);
    let tier_label = row
        .map(|row| tier_label(row.tier, normalize_rate(row.win_rate)))
        .unwrap_or_default();
    let comp_need = comp_need_reason(input, allies, id, physical, magic);
    let counter_label = best_counter_label(input, id, role, enemies);
    let synergy_label = best_synergy_label(input, id, role, allies);

    let (vs_champion_id, vs_champion_name, vs_win_rate) = enemies
        .seats
        .iter()
        .find(|seat| seat.champion_id != 0 && (seat.role == role || !is_lane(role)))
        .and_then(|seat| {
            lane_vs_win_rate(input, id, role, seat.champion_id).map(|rate| {
                let enemy_name = seat_name(input, seat);
                (
                    Some(seat.champion_id),
                    (!enemy_name.is_empty()).then_some(enemy_name),
                    Some(rate * 100.0),
                )
            })
        })
        .unwrap_or((None, None, None));

    let has_counter = vs_win_rate.is_some();
    let has_synergy = synergy_label.is_some() || comp_need.is_some();
    let has_comfort = mastery >= 5 || in_pool || personal_games(input, id) > 0;
    let reason_tag = classify_reason_tag(has_counter, has_synergy, has_comfort);

    let mut reasons = Vec::new();
    if let Some(reason) = comp_need {
        reasons.push(reason);
    }
    if let Some(enemy) = counter_label {
        reasons.push(format!("Counters {enemy}"));
    }
    if let Some(ally) = synergy_label {
        reasons.push(format!("Synergy w/ {ally}"));
    }
    if tier_label == "OP" || tier_label == "S" {
        reasons.push("OP Tier".to_string());
    }
    if mastery >= 7 {
        reasons.push("Mastery 7".to_string());
    } else if mastery >= 5 {
        reasons.push(format!("Mastery {mastery}"));
    }
    if in_pool {
        reasons.push("My Pool".to_string());
    }
    if !has_meta {
        reasons.push("Limited data".to_string());
    }
    reasons.truncate(3);
    DraftSuggestion {
        champion_id: id,
        champion_name: name.to_string(),
        score,
        win_rate_delta_pp: win_prob_delta_pp,
        win_prob_delta_pp,
        meta_win_rate: if has_meta { meta_win_rate } else { 0.0 },
        has_meta,
        pick_rate,
        ban_rate: row.map(|row| normalize_rate(row.ban_rate)).unwrap_or(0.0),
        tier_label,
        physical_share: physical,
        magic_share: magic,
        mastery_level: mastery,
        reason_tag,
        vs_champion_id,
        vs_champion_name,
        vs_win_rate,
        reasons,
        off_meta,
    }
}

fn classify_reason_tag(has_counter: bool, has_synergy: bool, has_comfort: bool) -> ReasonTag {
    if has_counter {
        ReasonTag::Counter
    } else if has_synergy {
        ReasonTag::Synergy
    } else if has_comfort {
        ReasonTag::Comfort
    } else {
        ReasonTag::Meta
    }
}

fn comp_win_probability(
    input: &DraftInput<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
) -> f32 {
    evaluate_verdict(input, allies, enemies).0
}

fn seat_with_candidate(
    allies: &TeamDraftModel,
    input: &DraftInput<'_>,
    role: Role,
    id: u32,
    name: &str,
) -> TeamDraftModel {
    let mut seats = allies.seats.clone();
    let index = seats
        .iter()
        .position(|seat| seat.is_local)
        .or_else(|| seats.iter().position(|seat| seat.role == role))
        .or_else(|| seats.iter().position(|seat| seat.champion_id == 0));
    let seat_role = index
        .map(|index| {
            if is_lane(role) {
                role
            } else {
                seats[index].role
            }
        })
        .unwrap_or(role);
    let view = DraftSeatView {
        role: seat_role,
        champion_id: id,
        champion_name: name.to_string(),
        locked: false,
        hovered: false,
        is_local: true,
        meta_win_rate: meta_row(input.meta, id, seat_role).map(|row| normalize_rate(row.win_rate)),
    };
    if let Some(index) = index {
        seats[index] = view;
    } else {
        seats.push(view);
    }
    assemble_team(
        seats,
        allies.bans.clone(),
        input,
        input.state.queue.is_aram(),
    )
}

fn comp_need_reason(
    input: &DraftInput<'_>,
    allies: &TeamDraftModel,
    id: u32,
    physical: f32,
    magic: f32,
) -> Option<String> {
    if allies.picked == 0 {
        return None;
    }
    let info = input.catalog.by_id.get(&id);
    if frontline_players(input, allies) == 0 && (has_tag(info, "tank") || has_tag(info, "fighter"))
    {
        return Some("Adds frontline".to_string());
    }
    if allies.physical_share >= 0.68 && magic >= 0.60 {
        return Some("Fixes AP gap".to_string());
    }
    if allies.physical_share <= 0.32 && physical >= 0.62 {
        return Some("Fixes AD gap".to_string());
    }
    None
}

fn frontline_players(input: &DraftInput<'_>, team: &TeamDraftModel) -> usize {
    team.seats
        .iter()
        .filter(|seat| {
            seat.champion_id != 0
                && !seat.is_local
                && (has_tag(input.catalog.by_id.get(&seat.champion_id), "tank")
                    || has_tag(input.catalog.by_id.get(&seat.champion_id), "fighter"))
        })
        .count()
}

fn best_counter_label(
    input: &DraftInput<'_>,
    id: u32,
    role: Role,
    enemies: &TeamDraftModel,
) -> Option<String> {
    let mut best = 0.02_f32;
    let mut label = None;
    for seat in &enemies.seats {
        if seat.champion_id == 0 || seat.champion_id == id {
            continue;
        }
        let mut edge = 0.0_f32;
        if seat.role == role || !is_lane(role) {
            let (term, from_counter) = lane_matchup(input, id, seat.champion_id, role);
            if from_counter {
                edge = edge.max(term);
            }
        }
        if let Some(matrix) = input.matrix
            && let Some((delta, games)) = matrix.enemy_counter_delta(id, seat.champion_id)
            && games >= 30
        {
            edge = edge.max(delta);
        }
        if edge > best {
            best = edge;
            let name = seat_name(input, seat);
            if !name.is_empty() {
                label = Some(name);
            }
        }
    }
    label
}

fn best_synergy_label(
    input: &DraftInput<'_>,
    id: u32,
    role: Role,
    allies: &TeamDraftModel,
) -> Option<String> {
    let mut best = 0.012_f32;
    let mut label = None;
    for seat in &allies.seats {
        if seat.champion_id == 0 || seat.champion_id == id || seat.is_local {
            continue;
        }
        let (value, from_opgg) = synergy_between(id, role, seat.champion_id, seat.role, input);
        let mut edge = if from_opgg { value } else { 0.0 };
        if let Some(matrix) = input.matrix
            && let Some((delta, games)) = matrix.ally_synergy_delta(id, seat.champion_id)
            && games >= 30
        {
            edge = edge.max(delta);
        }
        if edge > best {
            best = edge;
            let name = seat_name(input, seat);
            if !name.is_empty() {
                label = Some(name);
            }
        }
    }
    label
}

fn seat_name(input: &DraftInput<'_>, seat: &DraftSeatView) -> String {
    if seat.champion_name.is_empty() {
        champion_label(input.catalog, seat.champion_id)
    } else {
        seat.champion_name.clone()
    }
}

fn enemy_threat_delta(
    input: &DraftInput<'_>,
    id: u32,
    name: &str,
    role: Role,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
) -> f32 {
    let current = comp_win_probability(input, allies, enemies);
    let mut seats = enemies.seats.clone();
    let Some(index) = seats
        .iter()
        .position(|seat| seat.role == role && seat.champion_id == 0)
        .or_else(|| seats.iter().position(|seat| seat.champion_id == 0))
    else {
        return 0.0;
    };
    let seat_role = if is_lane(role) {
        role
    } else {
        seats[index].role
    };
    seats[index].champion_id = id;
    seats[index].champion_name = name.to_string();
    seats[index].role = seat_role;
    seats[index].is_local = false;
    seats[index].hovered = false;
    let threatened = assemble_team(
        seats,
        enemies.bans.clone(),
        input,
        input.state.queue.is_aram(),
    );
    let next = comp_win_probability(input, allies, &threatened);
    if current.is_finite() && next.is_finite() {
        100.0 * (current - next)
    } else {
        0.0
    }
}

fn score_ban(
    input: &DraftInput<'_>,
    candidate: ScoreCandidate<'_>,
    allies: &TeamDraftModel,
    enemies: &TeamDraftModel,
) -> DraftSuggestion {
    let ScoreCandidate {
        id,
        name,
        role,
        row,
        off_meta,
        mastery,
        in_list: in_ban_list,
    } = candidate;
    let has_meta = row.is_some();
    let meta = row
        .map(|row| shrunk_win_rate(normalize_rate(row.win_rate), row.play as f32))
        .unwrap_or(0.5);
    let our_laner = allies
        .seats
        .iter()
        .find(|seat| seat.role == role && seat.champion_id != 0)
        .map(|seat| seat.champion_id)
        .unwrap_or(0);
    let (matchup_term, from_counter) = if our_laner != 0 {
        lane_matchup(input, id, our_laner, role)
    } else {
        (0.0, false)
    };
    let their_synergy = mean_synergy(input, id, role, &enemies.seats);
    let threat = mean_synergy(input, id, role, &allies.seats);
    let ban_rate = row.map(|row| normalize_rate(row.ban_rate)).unwrap_or(0.0);
    let mut counter_boost = 0.0;
    let mut threatened: Option<(u32, String, f32)> = None;
    for seat in &allies.seats {
        if seat.champion_id == 0 {
            continue;
        }
        if let Some(rate) = counter_win_rate(input.matchups, seat.champion_id, seat.role, id) {
            let edge = shrunk_win_rate(rate, 80.0) - 0.5;
            if edge > counter_boost {
                counter_boost = edge;
                threatened = Some((seat.champion_id, seat_name(input, seat), rate * 100.0));
            }
        }
    }
    let score = 0.55 * (meta - 0.5) + 0.20 * matchup_term + 0.15 * their_synergy - 0.10 * threat
        + 0.20 * ban_rate
        + 0.25 * counter_boost;
    let delta = 100.0 * (meta + matchup_term + their_synergy - threat - 0.5);
    let win_prob_delta_pp = enemy_threat_delta(input, id, name, role, allies, enemies);
    let info = input.catalog.by_id.get(&id);
    let (physical, magic) = damage_shares(info, damage_type_for(input.matchups, id, role));
    let meta_win_rate = row.map(|row| normalize_rate(row.win_rate)).unwrap_or(0.0);
    let pick_rate = row.map(|row| normalize_rate(row.pick_rate)).unwrap_or(0.0);
    let tier_label = row
        .map(|row| tier_label(row.tier, normalize_rate(row.win_rate)))
        .unwrap_or_default();
    let (vs_champion_id, vs_champion_name, vs_win_rate) = match &threatened {
        Some((ally_id, ally_name, rate_pct)) => (
            Some(*ally_id),
            (!ally_name.is_empty()).then(|| ally_name.clone()),
            Some(*rate_pct),
        ),
        None => (None, None, None),
    };
    let reason_tag = classify_reason_tag(
        vs_win_rate.is_some() || from_counter || counter_boost > 0.01,
        false,
        in_ban_list,
    );
    let mut reasons = Vec::new();
    if from_counter || counter_boost > 0.01 {
        if let Some((_, ally_name, _)) = threatened {
            reasons.push(format!("Threatens {ally_name}"));
        } else if our_laner != 0 {
            reasons.push(format!(
                "Threatens {}",
                champion_label(input.catalog, our_laner)
            ));
        }
    }
    if ban_rate >= 0.10 {
        reasons.push("High Ban".to_string());
    }
    if tier_label == "OP" || tier_label == "S" {
        reasons.push("OP Tier".to_string());
    }
    if in_ban_list {
        reasons.push("My Bans".to_string());
    }
    if !has_meta {
        reasons.push("Limited data".to_string());
    }
    reasons.truncate(3);
    DraftSuggestion {
        champion_id: id,
        champion_name: name.to_string(),
        score,
        win_rate_delta_pp: delta,
        win_prob_delta_pp,
        meta_win_rate: if has_meta { meta_win_rate } else { 0.0 },
        has_meta,
        pick_rate,
        ban_rate,
        tier_label,
        physical_share: physical,
        magic_share: magic,
        mastery_level: mastery,
        reason_tag,
        vs_champion_id,
        vs_champion_name,
        vs_win_rate,
        reasons,
        off_meta,
    }
}

fn personal_games(input: &DraftInput<'_>, champion_id: u32) -> u32 {
    input
        .personal
        .iter()
        .find(|entry| entry.champion_id == champion_id)
        .map(|entry| entry.games)
        .unwrap_or(0)
}

fn mean_synergy(
    input: &DraftInput<'_>,
    champion_id: u32,
    role: Role,
    seats: &[DraftSeatView],
) -> f32 {
    let mut total = 0.0;
    let mut count = 0.0;
    for seat in seats {
        if seat.champion_id == 0 || seat.champion_id == champion_id {
            continue;
        }
        let (value, _) = synergy_between(champion_id, role, seat.champion_id, seat.role, input);
        total += value;
        count += 1.0;
    }
    if count == 0.0 { 0.0 } else { total / count }
}

/// A Summoner's Rift champ select the Draft tab can render with no League client.
pub fn sample_draft_state(catalog: &ChampionCatalog) -> ChampSelectState {
    let id = |name: &str, fallback: u32| catalog.find_id_by_name(name).unwrap_or(fallback);
    let darius = id("Darius", 122);
    let lee = id("Lee Sin", 64);
    let ahri = id("Ahri", 103);
    let jinx = id("Jinx", 222);
    let thresh = id("Thresh", 412);
    let garen = id("Garen", 86);
    let viego = id("Viego", 234);
    let syndra = id("Syndra", 134);
    let kaisa = id("Kai'Sa", 145);
    let nautilus = id("Nautilus", 111);
    let mut state = ChampSelectState {
        queue: QueueType::RankedSolo,
        local_cell: Some(2),
        local_role: Role::Mid,
        local_champion_id: Some(ahri),
        opponent_champion_id: Some(syndra),
        local_action: Some(crate::ChampSelectAction {
            id: 42,
            kind: ChampSelectActionKind::Pick,
            champion_id: ahri,
            phase: crate::ChampSelectActionPhase::InProgress,
        }),
        timer: Some(crate::ChampSelectTimer {
            phase: "BAN_PICK".into(),
            adjusted_time_left_ms: 27_000,
            total_time_ms: 30_000,
            epoch_ms: 0,
        }),
        ally_bans: vec![id("Teemo", 17), id("Shaco", 35), 0, 0, 0],
        enemy_bans: vec![id("Yasuo", 157), id("Blitzcrank", 53), 0, 0, 0],
        ..ChampSelectState::default()
    };
    state.allies = vec![
        locked_seat(0, darius, Role::Top, false),
        locked_seat(1, lee, Role::Jungle, false),
        hover_seat(2, ahri, Role::Mid, true),
        locked_seat(3, jinx, Role::Adc, false),
        locked_seat(4, thresh, Role::Support, false),
    ];
    state.enemies = vec![
        locked_seat(5, garen, Role::Top, false),
        locked_seat(6, viego, Role::Jungle, false),
        locked_seat(7, syndra, Role::Mid, false),
        locked_seat(8, kaisa, Role::Adc, false),
        locked_seat(9, nautilus, Role::Support, false),
    ];
    state.ally_champions = vec![darius, lee, ahri, jinx, thresh];
    state.enemy_champions = vec![garen, viego, syndra, kaisa, nautilus];
    state.bench = vec![id("Lux", 99), id("Brand", 63)];
    state
}

fn locked_seat(cell_id: i64, champion_id: u32, role: Role, is_local: bool) -> ChampSelectSeat {
    ChampSelectSeat {
        cell_id,
        champion_id,
        pick_intent: 0,
        locked: true,
        is_local,
        role,
    }
}

fn hover_seat(cell_id: i64, champion_id: u32, role: Role, is_local: bool) -> ChampSelectSeat {
    ChampSelectSeat {
        cell_id,
        champion_id: 0,
        pick_intent: champion_id,
        locked: false,
        is_local,
        role,
    }
}

pub fn apply_sandbox_champion(
    state: &mut ChampSelectState,
    champion_id: u32,
    role: Role,
    lock: bool,
) {
    if is_lane(role) {
        state.local_role = role;
    }
    state.local_champion_id = Some(champion_id);
    if let Some(seat) = state.allies.iter_mut().find(|seat| seat.is_local) {
        if is_lane(role) {
            seat.role = role;
        }
        if lock {
            seat.champion_id = champion_id;
            seat.pick_intent = 0;
            seat.locked = true;
        } else {
            seat.champion_id = 0;
            seat.pick_intent = champion_id;
            seat.locked = false;
        }
    } else {
        let cell = state.local_cell.unwrap_or(0);
        state.local_cell = Some(cell);
        state.allies.push(if lock {
            locked_seat(cell, champion_id, role, true)
        } else {
            hover_seat(cell, champion_id, role, true)
        });
    }
    state.local_action = Some(crate::ChampSelectAction {
        id: state
            .local_action
            .as_ref()
            .map(|action| action.id)
            .unwrap_or(1),
        kind: ChampSelectActionKind::Pick,
        champion_id,
        phase: if lock {
            crate::ChampSelectActionPhase::Completed
        } else {
            crate::ChampSelectActionPhase::InProgress
        },
    });
    refresh_champion_lists(state);
}

pub fn apply_sandbox_bench_swap(state: &mut ChampSelectState, champion_id: u32) {
    if champion_id == 0 {
        return;
    }
    let previous = state
        .allies
        .iter()
        .find(|seat| seat.is_local)
        .map(|seat| {
            if seat.champion_id != 0 {
                seat.champion_id
            } else {
                seat.pick_intent
            }
        })
        .unwrap_or(0);
    state.bench.retain(|id| *id != champion_id);
    if previous != 0 && previous != champion_id {
        state.bench.insert(0, previous);
    }
    let role = if is_lane(state.local_role) {
        state.local_role
    } else {
        Role::Mid
    };
    apply_sandbox_champion(state, champion_id, role, true);
}

fn refresh_champion_lists(state: &mut ChampSelectState) {
    state.ally_champions = state
        .allies
        .iter()
        .filter_map(|seat| {
            let id = if seat.champion_id != 0 {
                seat.champion_id
            } else {
                seat.pick_intent
            };
            (id != 0).then_some(id)
        })
        .collect();
    state.enemy_champions = state
        .enemies
        .iter()
        .filter_map(|seat| {
            let id = if seat.champion_id != 0 {
                seat.champion_id
            } else {
                seat.pick_intent
            };
            (id != 0).then_some(id)
        })
        .collect();
    state.opponent_champion_id = state
        .enemies
        .iter()
        .find(|seat| seat.role == state.local_role)
        .and_then(|seat| {
            let id = if seat.champion_id != 0 {
                seat.champion_id
            } else {
                seat.pick_intent
            };
            (id != 0).then_some(id)
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChampSelectAction, ChampSelectActionPhase, ChampSelectTimer};

    fn info(id: u32, name: &str, tags: &[&str], attack: u8, magic: u8) -> ChampionInfo {
        ChampionInfo::new(id, name, name)
            .with_tags(tags.iter().copied())
            .with_info(attack, 5, magic, 4)
    }

    fn catalog() -> ChampionCatalog {
        ChampionCatalog::from_entries(vec![
            info(103, "Ahri", &["Mage"], 3, 8),
            info(61, "Orianna", &["Mage"], 3, 8),
            info(238, "Zed", &["Assassin"], 8, 2),
            info(222, "Jinx", &["Marksman"], 9, 1),
            info(51, "Caitlyn", &["Marksman"], 9, 1),
            info(412, "Thresh", &["Support", "Tank"], 5, 6),
            info(201, "Braum", &["Support", "Tank"], 3, 4),
            info(99, "Lux", &["Mage", "Support"], 2, 9),
            info(122, "Darius", &["Fighter", "Tank"], 8, 2),
            info(64, "Lee Sin", &["Fighter", "Assassin"], 8, 3),
            info(134, "Syndra", &["Mage"], 2, 9),
        ])
    }

    fn row(
        id: u32,
        name: &str,
        role: Role,
        win_rate: f32,
        play: u32,
        tier: u8,
    ) -> LaneMetaChampion {
        LaneMetaChampion {
            champion_id: id,
            champion_name: name.into(),
            role,
            win_rate,
            pick_rate: 0.08,
            ban_rate: 0.04,
            role_rate: 0.9,
            kda: 2.4,
            play,
            wins: (win_rate * play as f32) as u32,
            tier,
            rank: 1,
            is_rip: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn input<'a>(
        state: &'a ChampSelectState,
        catalog: &'a ChampionCatalog,
        meta: Option<&'a DraftMetaTable>,
        matchups: &'a [ChampionMatchupIntel],
        mastery: &'a [LocalMasteryEntry],
        owned: Option<&'a FxHashSet<u32>>,
        pool: &'a [u32],
        question: DraftQuestion,
    ) -> DraftInput<'a> {
        DraftInput {
            state,
            catalog,
            meta,
            matchups,
            mastery,
            personal: &[],
            owned,
            champion_pool: pool,
            ban_list: pool,
            min_mastery: 0,
            off_meta: false,
            pool_only: false,
            search: "",
            question,
            role_override: None,
            enemy_lane_overrides: empty_role_map(),
            ally_lane_overrides: empty_role_map(),
            show_hover_picks: true,
            matrix: None,
        }
    }

    #[test]
    fn shrinkage_prefers_a_large_sample_over_a_tiny_streak() {
        let streak = shrunk_win_rate(1.0, 3.0);
        let steady = shrunk_win_rate(0.52, 5000.0);
        let stronger = shrunk_win_rate(0.54, 5000.0);
        assert!((streak - (23.0 / 43.0)).abs() < 1e-4, "{streak}");
        assert!(
            stronger > streak,
            "54% over 5000 games should beat a 3-game streak"
        );
        assert!(steady > 0.5 && steady < 0.52, "{steady}");
        assert!(streak < 0.6);
        assert!((shrunk_win_rate(0.5, 0.0) - 0.5).abs() < 1e-6);
        assert!((normalize_rate(52.0) - 0.52).abs() < 1e-6);
        assert!((normalize_rate(0.52) - 0.52).abs() < 1e-6);
    }

    #[test]
    fn radar_share_and_synergy_shift_cover_ties_and_negatives() {
        assert!((axis_share(0.0, 0.0) - 0.5).abs() < 1e-6);
        assert!((axis_share(3.0, 1.0) - 0.75).abs() < 1e-6);
        let (blue, red) = synergy_shift(0.0, 0.0);
        assert!((blue - 0.05).abs() < 1e-6);
        assert!((axis_share(blue, red) - 0.5).abs() < 1e-6);
        let (blue, red) = synergy_shift(-0.04, -0.01);
        assert!((blue - 0.05).abs() < 1e-6, "blue {blue}");
        assert!((red - 0.08).abs() < 1e-6, "red {red}");
        assert!((axis_share(blue, red) - (0.05 / 0.13)).abs() < 1e-5);
        assert!(
            (axis_share(0.2, -0.1) - 1.0).abs() < 1e-5,
            "a negative side is zero, not an invalid ratio"
        );
        assert!((axis_share(-0.2, 0.1) - 0.0).abs() < 1e-5);
        assert!((axis_share(-0.4, -0.2) - 0.5).abs() < 1e-5);
        assert!((axis_share(f32::NAN, 1.0) - 0.0).abs() < 1e-5);
        assert!((axis_share(f32::INFINITY, f32::NEG_INFINITY) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn empty_draft_stays_at_fifty_and_synergy_axis_is_a_tie() {
        let state = ChampSelectState::default();
        let catalog = catalog();
        let analysis = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(analysis.stage, DraftStage::Idle);
        assert!((analysis.win_probability - 0.5).abs() < 1e-6);
        let synergy = analysis
            .axes
            .iter()
            .find(|axis| axis.label == "Synergy")
            .unwrap();
        assert!((synergy.blue_share - 0.5).abs() < 1e-6);
    }

    #[test]
    fn mastery_and_pool_outrank_and_bypass_filters() {
        let catalog = catalog();
        let meta = DraftMetaTable {
            patch: "test".into(),
            updated_at_epoch: 1,
            lanes: vec![
                row(103, "Ahri", Role::Mid, 0.51, 2000, 2),
                row(61, "Orianna", Role::Mid, 0.51, 2000, 2),
            ],
        };
        let state = ChampSelectState {
            local_role: Role::Mid,
            local_cell: Some(0),
            local_action: Some(ChampSelectAction {
                id: 1,
                kind: ChampSelectActionKind::Pick,
                champion_id: 0,
                phase: ChampSelectActionPhase::InProgress,
            }),
            ..ChampSelectState::default()
        };
        let mastery = [LocalMasteryEntry {
            champion_id: 103,
            level: 7,
            points: 100_000,
        }];
        let analysis = analyze_draft(&input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &mastery,
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(analysis.suggestions[0].champion_id, 103);
        assert!(
            analysis.suggestions[0]
                .reasons
                .iter()
                .any(|reason| reason == "Mastery 7")
        );

        let owned = FxHashSet::from_iter([61]);
        let filtered = analyze_draft(&input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &mastery,
            Some(&owned),
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            filtered
                .suggestions
                .iter()
                .all(|row| row.champion_id != 103)
        );
        assert!(filtered.suggestions.iter().any(|row| row.champion_id == 61));

        let mut strict = input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[238],
            DraftQuestion::Pick,
        );
        strict.min_mastery = 7;
        strict.pool_only = false;
        strict.off_meta = false;
        let bypass = analyze_draft(&strict);
        assert!(
            bypass.suggestions.iter().any(|row| row.champion_id == 238),
            "pool membership bypasses the mastery floor"
        );
        assert!(bypass.suggestions.iter().all(|row| row.champion_id != 61));
    }

    #[test]
    fn bans_are_excluded_and_ban_mode_ranks_the_counter_first() {
        let catalog = catalog();
        let meta = DraftMetaTable {
            patch: "test".into(),
            updated_at_epoch: 1,
            lanes: vec![
                row(238, "Zed", Role::Mid, 0.51, 2000, 2),
                row(61, "Orianna", Role::Mid, 0.51, 2000, 2),
                row(103, "Ahri", Role::Mid, 0.51, 2000, 2),
            ],
        };
        let state = ChampSelectState {
            local_role: Role::Mid,
            local_cell: Some(1),
            allies: vec![
                locked_seat(0, 103, Role::Mid, false),
                ChampSelectSeat {
                    cell_id: 1,
                    champion_id: 0,
                    pick_intent: 0,
                    locked: false,
                    is_local: true,
                    role: Role::Jungle,
                },
            ],
            ally_champions: vec![103],
            ally_bans: vec![51],
            local_action: Some(ChampSelectAction {
                id: 7,
                kind: ChampSelectActionKind::Ban,
                champion_id: 0,
                phase: ChampSelectActionPhase::InProgress,
            }),
            ..ChampSelectState::default()
        };
        let matchups = [ChampionMatchupIntel {
            champion_id: 103,
            role: Role::Mid,
            damage_type: DamageType::Ap,
            weak_counters: vec![DraftCounterEntry {
                champion_id: 238,
                champion_name: "Zed".into(),
                my_win_rate: 0.44,
                counter_win_rate: 0.56,
                play: 800,
            }],
            strong_counters: Vec::new(),
            synergies: Vec::new(),
        }];
        let bans = analyze_draft(&input(
            &state,
            &catalog,
            Some(&meta),
            &matchups,
            &[],
            None,
            &[],
            DraftQuestion::Ban,
        ));
        assert_eq!(bans.stage, DraftStage::Ban);
        assert_eq!(bans.suggestions[0].champion_id, 238);
        assert!(bans.suggestions.iter().all(|row| row.champion_id != 51));
        assert!(bans.suggestions.iter().all(|row| row.champion_id != 103));
        assert!(
            bans.suggestions[0]
                .reasons
                .iter()
                .any(|reason| reason.contains("Ahri"))
        );
    }

    #[test]
    fn win_probability_is_symmetric_and_bounded() {
        let catalog = catalog();
        let meta = DraftMetaTable {
            patch: "test".into(),
            updated_at_epoch: 1,
            lanes: vec![
                row(103, "Ahri", Role::Mid, 0.53, 4000, 1),
                row(222, "Jinx", Role::Adc, 0.48, 4000, 4),
                row(134, "Syndra", Role::Mid, 0.50, 4000, 3),
            ],
        };
        let mut mirror = ChampSelectState {
            allies: vec![locked_seat(0, 103, Role::Mid, true)],
            enemies: vec![locked_seat(5, 103, Role::Mid, false)],
            local_role: Role::Mid,
            local_champion_id: Some(103),
            local_action: Some(ChampSelectAction {
                id: 1,
                kind: ChampSelectActionKind::Pick,
                champion_id: 103,
                phase: ChampSelectActionPhase::Completed,
            }),
            ..ChampSelectState::default()
        };
        let even = analyze_draft(&input(
            &mirror,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            (even.win_probability - 0.5).abs() < 0.02,
            "{}",
            even.win_probability
        );

        mirror.enemies = vec![locked_seat(5, 134, Role::Mid, false)];
        let ahead = analyze_draft(&input(
            &mirror,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(ahead.win_probability > 0.5);
        assert!(ahead.win_probability < 0.85, "{}", ahead.win_probability);
        assert_eq!(draft_edge(0.5), DraftEdge::Even);
        assert_eq!(draft_edge(0.52), DraftEdge::Even);
        assert_eq!(draft_edge(0.54), DraftEdge::Blue);
        assert_eq!(draft_edge(0.46), DraftEdge::Red);
        assert_eq!(DraftEdge::Blue.label(), "Your team favored");
        assert_eq!(DraftEdge::Red.label(), "Enemy favored");
        assert_eq!(DraftEdge::Even.label(), "Even");
    }

    #[test]
    fn hover_and_counters_move_win_probability_and_a_full_comp_does_too() {
        let catalog = catalog();
        let meta = DraftMetaTable {
            patch: "test".into(),
            updated_at_epoch: 1,
            lanes: vec![row(103, "Ahri", Role::Mid, 0.56, 4000, 1)],
        };
        let state = ChampSelectState {
            local_role: Role::Mid,
            allies: vec![hover_seat(0, 103, Role::Mid, true)],
            ..ChampSelectState::default()
        };
        let hovered = analyze_draft(&input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let mut hidden = input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        hidden.show_hover_picks = false;
        let concealed = analyze_draft(&hidden);
        assert!(
            hovered.win_probability > concealed.win_probability,
            "hover {} vs hidden {}",
            hovered.win_probability,
            concealed.win_probability
        );
        assert!((concealed.win_probability - 0.5).abs() < 1e-4);
        assert!(
            hovered.win_probability < 0.70,
            "{}",
            hovered.win_probability
        );

        let countered = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(238),
            allies: vec![locked_seat(0, 238, Role::Mid, true)],
            enemies: vec![locked_seat(5, 103, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let matchups = [ChampionMatchupIntel {
            champion_id: 103,
            role: Role::Mid,
            damage_type: DamageType::Ap,
            weak_counters: vec![DraftCounterEntry {
                champion_id: 238,
                champion_name: "Zed".into(),
                my_win_rate: 0.44,
                counter_win_rate: 0.58,
                play: 2000,
            }],
            strong_counters: Vec::new(),
            synergies: Vec::new(),
        }];
        let with_counter = analyze_draft(&input(
            &countered,
            &catalog,
            None,
            &matchups,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let without_counter = analyze_draft(&input(
            &countered,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            with_counter.win_probability > without_counter.win_probability,
            "counter {} vs plain {}",
            with_counter.win_probability,
            without_counter.win_probability
        );

        let balanced = ChampSelectState {
            allies: vec![
                locked_seat(0, 122, Role::Top, true),
                locked_seat(1, 201, Role::Jungle, false),
                locked_seat(2, 103, Role::Mid, false),
                locked_seat(3, 222, Role::Adc, false),
                locked_seat(4, 412, Role::Support, false),
            ],
            enemies: vec![
                locked_seat(5, 238, Role::Top, false),
                locked_seat(6, 134, Role::Jungle, false),
                locked_seat(7, 61, Role::Mid, false),
                locked_seat(8, 51, Role::Adc, false),
                locked_seat(9, 99, Role::Support, false),
            ],
            local_role: Role::Top,
            local_champion_id: Some(122),
            ..ChampSelectState::default()
        };
        let comp = analyze_draft(&input(
            &balanced,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            comp.win_probability > 0.53,
            "frontline comp {}",
            comp.win_probability
        );
        assert_eq!(draft_edge(comp.win_probability), DraftEdge::Blue);
        assert_eq!(comp.verdict_reason.as_deref(), Some("Stronger frontline"));
        assert!(
            comp.insights
                .iter()
                .all(|line| line != "Strong bot synergy"),
            "tag guesses are not pair data: {:?}",
            comp.insights
        );
    }

    #[test]
    fn damage_split_follows_marksman_and_mage_kits() {
        let catalog = catalog();
        let state = ChampSelectState {
            allies: vec![
                locked_seat(0, 222, Role::Adc, true),
                locked_seat(1, 51, Role::Top, false),
            ],
            enemies: vec![
                locked_seat(5, 103, Role::Mid, false),
                locked_seat(6, 134, Role::Top, false),
            ],
            local_champion_id: Some(222),
            local_role: Role::Adc,
            local_action: Some(ChampSelectAction {
                id: 1,
                kind: ChampSelectActionKind::Pick,
                champion_id: 222,
                phase: ChampSelectActionPhase::Completed,
            }),
            ..ChampSelectState::default()
        };
        let analysis = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            analysis.allies.physical_share > 0.7,
            "{}",
            analysis.allies.physical_share
        );
        assert!(
            analysis.enemies.magic_share > 0.7,
            "{}",
            analysis.enemies.magic_share
        );
        assert!(analysis.allies.magic_share < 0.3);
        assert_eq!(analysis.stage, DraftStage::Locked);
        assert!(analysis.insights.iter().any(|line| line.contains("AD")));
        assert!(analysis.insights.iter().any(|line| line.contains("AP")));
    }

    #[test]
    fn sample_draft_is_a_pick_with_five_seats() {
        let state = sample_draft_state(&catalog());
        assert_eq!(draft_stage(&state), DraftStage::Pick);
        assert_eq!(state.allies.len(), 5);
        assert_eq!(state.enemies.len(), 5);
        assert!(state.local_champion_id.is_some());
        assert!(state.timer.is_some());
        let mut edited = state.clone();
        apply_sandbox_champion(&mut edited, 238, Role::Mid, true);
        assert_eq!(draft_stage(&edited), DraftStage::Locked);
        assert_eq!(edited.local_champion_id, Some(238));
    }

    #[test]
    fn planning_phase_and_timer_defaults_deserialize() {
        let state = ChampSelectState {
            timer: Some(ChampSelectTimer {
                phase: "PLANNING".into(),
                adjusted_time_left_ms: 10,
                total_time_ms: 10,
                epoch_ms: 1,
            }),
            ..ChampSelectState::default()
        };
        assert_eq!(draft_stage(&state), DraftStage::Planning);
        let legacy: ChampSelectState = serde_json::from_str(
            r#"{"queue":"RankedSolo","local_champion_id":null,"local_role":"mid","opponent_champion_id":null,"ally_champions":[],"enemy_champions":[],"ally_names":[]}"#,
        )
        .unwrap();
        assert!(legacy.allies.is_empty());
        assert!(legacy.bench.is_empty());
    }

    fn analyze_lanes<'a>(
        state: &'a ChampSelectState,
        catalog: &'a ChampionCatalog,
        ally: &'a rustc_hash::FxHashMap<u32, Role>,
        enemy: &'a rustc_hash::FxHashMap<u32, Role>,
    ) -> DraftAnalysis {
        let mut draft = input(
            state,
            catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        draft.ally_lane_overrides = ally;
        draft.enemy_lane_overrides = enemy;
        analyze_draft(&draft)
    }

    fn lane(seats: &[DraftSeatView], role: Role) -> &DraftSeatView {
        seats.iter().find(|seat| seat.role == role).expect("lane")
    }

    fn lanes_in_order(seats: &[DraftSeatView]) {
        assert_eq!(
            seats.iter().map(|seat| seat.role).collect::<Vec<_>>(),
            Role::LANES.to_vec()
        );
    }

    #[test]
    fn lane_overrides_swap_champions_on_both_sides() {
        let catalog = catalog();
        let state = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(103),
            allies: vec![
                locked_seat(0, 122, Role::Top, false),
                locked_seat(1, 64, Role::Jungle, false),
                locked_seat(2, 103, Role::Mid, true),
                locked_seat(3, 222, Role::Adc, false),
                locked_seat(4, 412, Role::Support, false),
            ],
            enemies: vec![
                locked_seat(5, 238, Role::Top, false),
                locked_seat(6, 134, Role::Jungle, false),
                locked_seat(7, 61, Role::Mid, false),
                locked_seat(8, 51, Role::Adc, false),
                locked_seat(9, 99, Role::Support, false),
            ],
            ..ChampSelectState::default()
        };
        let mut ally = rustc_hash::FxHashMap::default();
        ally.insert(103, Role::Top);
        ally.insert(122, Role::Mid);
        ally.insert(64, Role::Support);
        ally.insert(412, Role::Jungle);
        let mut enemy = rustc_hash::FxHashMap::default();
        enemy.insert(51, Role::Support);
        enemy.insert(99, Role::Adc);
        enemy.insert(134, Role::Top);
        enemy.insert(238, Role::Jungle);

        let analysis = analyze_lanes(&state, &catalog, &ally, &enemy);
        lanes_in_order(&analysis.allies.seats);
        lanes_in_order(&analysis.enemies.seats);
        let allies = &analysis.allies.seats;
        assert_eq!(lane(allies, Role::Top).champion_id, 103);
        assert!(lane(allies, Role::Top).is_local);
        assert_eq!(lane(allies, Role::Jungle).champion_id, 412);
        assert!(!lane(allies, Role::Jungle).is_local);
        assert_eq!(lane(allies, Role::Mid).champion_id, 122);
        assert_eq!(lane(allies, Role::Adc).champion_id, 222);
        assert_eq!(lane(allies, Role::Support).champion_id, 64);
        let enemies = &analysis.enemies.seats;
        assert_eq!(lane(enemies, Role::Top).champion_id, 134);
        assert_eq!(lane(enemies, Role::Jungle).champion_id, 238);
        assert_eq!(lane(enemies, Role::Mid).champion_id, 61);
        assert_eq!(lane(enemies, Role::Adc).champion_id, 99);
        assert_eq!(lane(enemies, Role::Support).champion_id, 51);

        let empty = rustc_hash::FxHashMap::default();
        let allies_only = analyze_lanes(&state, &catalog, &ally, &empty);
        assert_eq!(lane(&allies_only.enemies.seats, Role::Top).champion_id, 238);
        assert_eq!(lane(&allies_only.allies.seats, Role::Top).champion_id, 103);
        let enemies_only = analyze_lanes(&state, &catalog, &empty, &enemy);
        assert_eq!(lane(&enemies_only.allies.seats, Role::Mid).champion_id, 103);
        assert!(lane(&enemies_only.allies.seats, Role::Mid).is_local);
        assert_eq!(lane(&enemies_only.enemies.seats, Role::Adc).champion_id, 99);
    }

    #[test]
    fn lane_override_displaces_the_occupant_into_the_vacated_role() {
        let catalog = catalog();
        // Top is open, so the first empty lane is not the one Lee leaves.
        let state = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(103),
            allies: vec![
                locked_seat(1, 64, Role::Jungle, false),
                locked_seat(2, 103, Role::Mid, true),
            ],
            enemies: vec![
                locked_seat(7, 61, Role::Mid, false),
                locked_seat(8, 51, Role::Adc, false),
            ],
            ..ChampSelectState::default()
        };
        let mut ally = rustc_hash::FxHashMap::default();
        ally.insert(64, Role::Mid);
        let mut enemy = rustc_hash::FxHashMap::default();
        enemy.insert(51, Role::Mid);
        let analysis = analyze_lanes(&state, &catalog, &ally, &enemy);
        lanes_in_order(&analysis.allies.seats);
        lanes_in_order(&analysis.enemies.seats);

        let allies = &analysis.allies.seats;
        assert_eq!(lane(allies, Role::Top).champion_id, 0);
        assert_eq!(lane(allies, Role::Jungle).champion_id, 103);
        assert!(lane(allies, Role::Jungle).is_local);
        assert_eq!(lane(allies, Role::Mid).champion_id, 64);
        assert!(!lane(allies, Role::Mid).is_local);

        let enemies = &analysis.enemies.seats;
        assert_eq!(lane(enemies, Role::Top).champion_id, 0);
        assert_eq!(lane(enemies, Role::Mid).champion_id, 51);
        assert_eq!(lane(enemies, Role::Adc).champion_id, 61);
        assert_eq!(lane(enemies, Role::Support).champion_id, 0);
    }

    #[test]
    fn lane_overrides_move_into_open_roles_on_both_sides() {
        let catalog = catalog();
        let state = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(103),
            allies: vec![
                hover_seat(2, 103, Role::Mid, true),
                locked_seat(1, 64, Role::Jungle, false),
            ],
            enemies: vec![locked_seat(7, 238, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let mut ally = rustc_hash::FxHashMap::default();
        ally.insert(103, Role::Support);
        let mut enemy = rustc_hash::FxHashMap::default();
        enemy.insert(238, Role::Adc);
        let analysis = analyze_lanes(&state, &catalog, &ally, &enemy);

        let allies = &analysis.allies.seats;
        let moved = lane(allies, Role::Support);
        assert_eq!(moved.champion_id, 103);
        assert!(moved.is_local);
        assert!(moved.hovered);
        assert_eq!(lane(allies, Role::Mid).champion_id, 0);
        assert_eq!(lane(allies, Role::Jungle).champion_id, 64);
        assert!(!lane(allies, Role::Jungle).is_local);

        let enemies = &analysis.enemies.seats;
        assert_eq!(lane(enemies, Role::Adc).champion_id, 238);
        assert_eq!(lane(enemies, Role::Mid).champion_id, 0);
        assert_eq!(lane(allies, Role::Top).champion_id, 0);
    }

    fn matrix_row(id: u32, role: Role, wins: u32, games: u32) -> crate::MatrixChampionRole {
        crate::MatrixChampionRole {
            champion_id: id,
            role,
            wins,
            games,
        }
    }

    fn matrix_pair(a: u32, b: u32, wins: u32, games: u32) -> crate::MatrixPair {
        crate::MatrixPair { a, b, wins, games }
    }

    fn indexed(matrix: crate::DraftMatrix) -> crate::DraftMatrixIndex {
        matrix.index()
    }

    #[test]
    fn ap_and_frontline_picks_raise_counterfactual_win_probability() {
        let catalog = catalog();
        let meta = DraftMetaTable {
            patch: "test".into(),
            updated_at_epoch: 1,
            lanes: vec![
                row(103, "Ahri", Role::Mid, 0.51, 4000, 2),
                row(238, "Zed", Role::Mid, 0.51, 4000, 2),
                row(201, "Braum", Role::Support, 0.51, 4000, 2),
                row(99, "Lux", Role::Support, 0.51, 4000, 2),
            ],
        };
        let ad_board = ChampSelectState {
            local_role: Role::Mid,
            allies: vec![
                locked_seat(0, 122, Role::Top, false),
                locked_seat(1, 64, Role::Jungle, false),
                ChampSelectSeat {
                    cell_id: 2,
                    champion_id: 0,
                    pick_intent: 0,
                    locked: false,
                    is_local: true,
                    role: Role::Mid,
                },
                locked_seat(3, 222, Role::Adc, false),
            ],
            enemies: vec![locked_seat(7, 134, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let ad = analyze_draft(&input(
            &ad_board,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let ahri = ad
            .suggestions
            .iter()
            .find(|row| row.champion_id == 103)
            .unwrap();
        let zed = ad
            .suggestions
            .iter()
            .find(|row| row.champion_id == 238)
            .unwrap();
        assert!(
            ahri.win_prob_delta_pp > zed.win_prob_delta_pp,
            "ahri {} vs zed {}",
            ahri.win_prob_delta_pp,
            zed.win_prob_delta_pp
        );
        assert_eq!(ad.suggestions[0].champion_id, 103);
        assert!(ahri.reasons.iter().any(|reason| reason == "Fixes AP gap"));

        let thin = ChampSelectState {
            local_role: Role::Support,
            allies: vec![
                locked_seat(2, 103, Role::Mid, false),
                locked_seat(3, 222, Role::Adc, false),
                locked_seat(6, 61, Role::Jungle, false),
                ChampSelectSeat {
                    cell_id: 4,
                    champion_id: 0,
                    pick_intent: 0,
                    locked: false,
                    is_local: true,
                    role: Role::Support,
                },
            ],
            // A solo tank used to saturate the frontline clamp, so one added
            // tank could not move the team average. A squishy enemy leaves room.
            enemies: vec![locked_seat(5, 134, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let front = analyze_draft(&input(
            &thin,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let braum = front
            .suggestions
            .iter()
            .find(|row| row.champion_id == 201)
            .unwrap();
        let lux = front
            .suggestions
            .iter()
            .find(|row| row.champion_id == 99)
            .unwrap();
        assert!(
            braum.win_prob_delta_pp > lux.win_prob_delta_pp,
            "braum {} vs lux {}",
            braum.win_prob_delta_pp,
            lux.win_prob_delta_pp
        );
        assert!(
            braum
                .reasons
                .iter()
                .any(|reason| reason == "Adds frontline"),
            "{:?}",
            braum.reasons
        );
    }

    #[test]
    fn matrix_cross_role_pairs_move_win_probability_and_pick_reasons() {
        let catalog = catalog();
        let meta = DraftMetaTable {
            patch: "15.24".into(),
            updated_at_epoch: 1,
            lanes: vec![
                row(103, "Ahri", Role::Mid, 0.50, 4000, 3),
                row(61, "Orianna", Role::Mid, 0.50, 4000, 3),
                row(222, "Jinx", Role::Adc, 0.50, 4000, 3),
                row(122, "Darius", Role::Top, 0.50, 4000, 3),
            ],
        };
        let synergy = indexed(crate::DraftMatrix {
            schema_version: 1,
            patch: "15.24".into(),
            generated_at_epoch: 10,
            matches_analyzed: 4_000,
            regions: vec!["euw1".into()],
            champions: vec![
                matrix_row(103, Role::Mid, 2000, 4000),
                matrix_row(222, Role::Adc, 2000, 4000),
            ],
            ally_pairs: vec![matrix_pair(103, 222, 2800, 4000)],
            enemy_pairs: Vec::new(),
        });
        let paired = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(103),
            allies: vec![
                locked_seat(2, 103, Role::Mid, true),
                locked_seat(3, 222, Role::Adc, false),
            ],
            ..ChampSelectState::default()
        };
        let mut with_matrix = input(
            &paired,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        with_matrix.matrix = Some(&synergy);
        let boosted = analyze_draft(&with_matrix);
        let plain = analyze_draft(&input(
            &paired,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            boosted.win_probability > plain.win_probability,
            "matrix {} vs plain {}",
            boosted.win_probability,
            plain.win_probability
        );

        let counter = indexed(crate::DraftMatrix {
            schema_version: 1,
            patch: "15.24".into(),
            generated_at_epoch: 10,
            matches_analyzed: 4_000,
            regions: vec!["euw1".into()],
            champions: vec![
                matrix_row(103, Role::Mid, 2000, 4000),
                matrix_row(61, Role::Mid, 2000, 4000),
                matrix_row(122, Role::Top, 2000, 4000),
            ],
            ally_pairs: Vec::new(),
            enemy_pairs: vec![matrix_pair(103, 122, 2800, 4000)],
        });
        let cross = ChampSelectState {
            local_role: Role::Mid,
            allies: vec![ChampSelectSeat {
                cell_id: 2,
                champion_id: 0,
                pick_intent: 0,
                locked: false,
                is_local: true,
                role: Role::Mid,
            }],
            enemies: vec![locked_seat(5, 122, Role::Top, false)],
            ..ChampSelectState::default()
        };
        let mut cross_input = input(
            &cross,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        cross_input.matrix = Some(&counter);
        let picks = analyze_draft(&cross_input);
        let ahri = picks
            .suggestions
            .iter()
            .find(|row| row.champion_id == 103)
            .unwrap();
        let orianna = picks
            .suggestions
            .iter()
            .find(|row| row.champion_id == 61)
            .unwrap();
        assert!(
            ahri.win_prob_delta_pp > orianna.win_prob_delta_pp,
            "ahri {} vs orianna {}",
            ahri.win_prob_delta_pp,
            orianna.win_prob_delta_pp
        );
        assert!(
            ahri.reasons
                .iter()
                .any(|reason| reason == "Counters Darius"),
            "{:?}",
            ahri.reasons
        );

        let lane_matrix = indexed(crate::DraftMatrix {
            schema_version: 1,
            patch: "15.24".into(),
            generated_at_epoch: 10,
            matches_analyzed: 2_000,
            regions: vec!["euw1".into()],
            champions: vec![
                matrix_row(103, Role::Mid, 1000, 2000),
                matrix_row(122, Role::Top, 1000, 2000),
                matrix_row(122, Role::Mid, 1000, 2000),
            ],
            ally_pairs: Vec::new(),
            enemy_pairs: vec![matrix_pair(103, 122, 1400, 2000)],
        });
        let same_lane = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(103),
            allies: vec![locked_seat(2, 103, Role::Mid, true)],
            enemies: vec![locked_seat(7, 122, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let cross_lane = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(103),
            allies: vec![locked_seat(2, 103, Role::Mid, true)],
            enemies: vec![locked_seat(5, 122, Role::Top, false)],
            ..ChampSelectState::default()
        };
        let mut same_input = input(
            &same_lane,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        same_input.matrix = Some(&lane_matrix);
        let mut cross_only = input(
            &cross_lane,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        cross_only.matrix = Some(&lane_matrix);
        let direct = analyze_draft(&same_input);
        let wide = analyze_draft(&cross_only);
        assert!(
            direct.win_probability > wide.win_probability,
            "lane {} vs cross {}",
            direct.win_probability,
            wide.win_probability
        );
    }

    #[test]
    fn reason_tag_priority_follows_counter_synergy_comfort_meta() {
        assert_eq!(classify_reason_tag(true, true, true), ReasonTag::Counter);
        assert_eq!(classify_reason_tag(true, false, false), ReasonTag::Counter);
        assert_eq!(classify_reason_tag(false, true, true), ReasonTag::Synergy);
        assert_eq!(classify_reason_tag(false, true, false), ReasonTag::Synergy);
        assert_eq!(classify_reason_tag(false, false, true), ReasonTag::Comfort);
        assert_eq!(classify_reason_tag(false, false, false), ReasonTag::Meta);
    }

    fn balanced(id: u32, name: &str, tags: &[&str]) -> ChampionInfo {
        info(id, name, tags, 5, 5)
    }

    fn lineup(ids: [u32; 5]) -> Vec<ChampSelectSeat> {
        let roles = [Role::Top, Role::Jungle, Role::Mid, Role::Adc, Role::Support];
        ids.into_iter()
            .zip(roles)
            .enumerate()
            .map(|(index, (id, role))| locked_seat(index as i64, id, role, index == 2))
            .collect()
    }

    fn flat_meta(specs: &[(u32, Role, f32)]) -> DraftMetaTable {
        DraftMetaTable {
            patch: "test".into(),
            updated_at_epoch: 1,
            lanes: specs
                .iter()
                .copied()
                .map(|(id, role, win_rate)| row(id, "c", role, win_rate, 20_000, 3))
                .collect(),
        }
    }

    fn swapped_sides(state: &ChampSelectState) -> ChampSelectState {
        let mut next = state.clone();
        std::mem::swap(&mut next.allies, &mut next.enemies);
        std::mem::swap(&mut next.ally_bans, &mut next.enemy_bans);
        next
    }

    fn assert_complement(left: f32, right: f32) {
        assert!(
            left == 1.0 - right || right == 1.0 - left,
            "win shares {left} and {right} are not complements"
        );
    }

    fn synergy_intel(
        owner: u32,
        role: Role,
        partner: u32,
        partner_role: Role,
        win_rate: f32,
        play: u32,
    ) -> ChampionMatchupIntel {
        ChampionMatchupIntel {
            champion_id: owner,
            role,
            damage_type: DamageType::Unknown,
            weak_counters: Vec::new(),
            strong_counters: Vec::new(),
            synergies: vec![DraftSynergyEntry {
                champion_id: partner,
                champion_name: String::new(),
                position: partner_role,
                win_rate,
                score: 0.0,
                play,
            }],
        }
    }

    fn bot_pair_state() -> ChampSelectState {
        ChampSelectState {
            local_role: Role::Adc,
            local_champion_id: Some(222),
            allies: vec![
                locked_seat(3, 222, Role::Adc, true),
                locked_seat(4, 412, Role::Support, false),
            ],
            ..ChampSelectState::default()
        }
    }

    #[test]
    fn different_drafts_name_the_term_that_actually_decides_them() {
        let catalog = ChampionCatalog::from_entries(vec![
            balanced(1, "AllyMage", &["Mage"]),
            balanced(2, "EnemyMage", &["Mage"]),
            balanced(11, "A1", &["Mage"]),
            balanced(12, "A2", &["Mage"]),
            balanced(13, "A3", &["Mage"]),
            balanced(14, "A4", &["Mage"]),
            balanced(15, "A5", &["Mage"]),
            balanced(21, "E1", &["Tank"]),
            balanced(22, "E2", &["Tank"]),
            balanced(23, "E3", &["Tank"]),
            balanced(24, "E4", &["Tank"]),
            balanced(25, "E5", &["Tank"]),
        ]);
        let meta = flat_meta(&[
            (1, Role::Mid, 0.62),
            (2, Role::Mid, 0.42),
            (11, Role::Top, 0.50),
            (12, Role::Jungle, 0.50),
            (13, Role::Mid, 0.50),
            (14, Role::Adc, 0.50),
            (15, Role::Support, 0.50),
            (21, Role::Top, 0.50),
            (22, Role::Jungle, 0.50),
            (23, Role::Mid, 0.50),
            (24, Role::Adc, 0.50),
            (25, Role::Support, 0.50),
        ]);
        let meta_state = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(1),
            allies: vec![locked_seat(2, 1, Role::Mid, true)],
            enemies: vec![locked_seat(7, 2, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let meta_edge = analyze_draft(&input(
            &meta_state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(
            draft_edge(meta_edge.win_probability),
            DraftEdge::Blue,
            "{}",
            meta_edge.win_probability
        );
        assert_eq!(
            meta_edge.verdict_reason.as_deref(),
            Some("Stronger meta picks")
        );

        let front_state = ChampSelectState {
            allies: lineup([11, 12, 13, 14, 15]),
            enemies: lineup([21, 22, 23, 24, 25]),
            local_role: Role::Mid,
            local_champion_id: Some(13),
            ..ChampSelectState::default()
        };
        let front_edge = analyze_draft(&input(
            &front_state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(
            draft_edge(front_edge.win_probability),
            DraftEdge::Red,
            "{}",
            front_edge.win_probability
        );
        assert_eq!(
            front_edge.verdict_reason.as_deref(),
            Some("Stronger frontline")
        );
        assert_ne!(meta_edge.verdict_reason, front_edge.verdict_reason);
        assert_ne!(
            draft_edge(meta_edge.win_probability),
            draft_edge(front_edge.win_probability)
        );
    }

    #[test]
    fn swapping_sides_complements_the_verdict_and_a_mirror_is_even() {
        let catalog = ChampionCatalog::from_entries(vec![
            balanced(238, "Zed", &["Mage"]),
            balanced(103, "Ahri", &["Mage"]),
        ]);
        let meta = flat_meta(&[(238, Role::Mid, 0.60), (103, Role::Mid, 0.42)]);
        let state = ChampSelectState {
            local_role: Role::Mid,
            local_champion_id: Some(238),
            allies: vec![locked_seat(2, 238, Role::Mid, true)],
            enemies: vec![locked_seat(7, 103, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let ahead = analyze_draft(&input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let behind_state = swapped_sides(&state);
        let behind = analyze_draft(&input(
            &behind_state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(draft_edge(ahead.win_probability), DraftEdge::Blue);
        assert_eq!(draft_edge(behind.win_probability), DraftEdge::Red);
        assert_eq!(ahead.verdict_reason.as_deref(), Some("Stronger meta picks"));
        assert_eq!(
            behind.verdict_reason.as_deref(),
            Some("Stronger meta picks")
        );
        assert_complement(ahead.win_probability, behind.win_probability);

        let mut mirror_state = state.clone();
        mirror_state.enemies = vec![locked_seat(7, 238, Role::Mid, false)];
        let mirror = analyze_draft(&input(
            &mirror_state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(mirror.win_probability, 0.5);
        assert_eq!(draft_edge(mirror.win_probability), DraftEdge::Even);
        assert_eq!(mirror.verdict_reason, None);
    }

    #[test]
    fn lane_counter_edge_is_antisymmetric_without_a_meta_fallback() {
        let catalog = ChampionCatalog::from_entries(vec![
            balanced(10, "Left", &["Mage"]),
            balanced(20, "Right", &["Mage"]),
        ]);
        let meta = flat_meta(&[(10, Role::Mid, 0.50), (20, Role::Mid, 0.50)]);
        let matchups = [ChampionMatchupIntel {
            champion_id: 20,
            role: Role::Mid,
            damage_type: DamageType::Unknown,
            weak_counters: vec![DraftCounterEntry {
                champion_id: 10,
                champion_name: "Left".into(),
                my_win_rate: 0.30,
                counter_win_rate: 0.70,
                play: 5_000,
            }],
            strong_counters: Vec::new(),
            synergies: Vec::new(),
        }];
        let state = ChampSelectState {
            local_role: Role::Mid,
            allies: vec![locked_seat(2, 10, Role::Mid, true)],
            enemies: vec![locked_seat(7, 20, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let favored = analyze_draft(&input(
            &state,
            &catalog,
            Some(&meta),
            &matchups,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let flipped = analyze_draft(&input(
            &swapped_sides(&state),
            &catalog,
            Some(&meta),
            &matchups,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(
            draft_edge(favored.win_probability),
            DraftEdge::Blue,
            "{}",
            favored.win_probability
        );
        assert_eq!(
            favored.verdict_reason.as_deref(),
            Some("Favorable lane matchups")
        );
        assert_eq!(draft_edge(flipped.win_probability), DraftEdge::Red);
        assert_eq!(
            flipped.verdict_reason.as_deref(),
            Some("Favorable lane matchups")
        );
        assert_complement(favored.win_probability, flipped.win_probability);
    }

    #[test]
    fn mastery_and_pool_do_not_override_an_enemy_meta_edge() {
        let catalog = ChampionCatalog::from_entries(vec![
            balanced(103, "Ahri", &["Mage"]),
            balanced(134, "Syndra", &["Mage"]),
        ]);
        let meta = flat_meta(&[(103, Role::Mid, 0.50), (134, Role::Mid, 0.54)]);
        let state = ChampSelectState {
            local_role: Role::Mid,
            allies: vec![hover_seat(2, 103, Role::Mid, true)],
            enemies: vec![locked_seat(7, 134, Role::Mid, false)],
            ..ChampSelectState::default()
        };
        let mastery = [LocalMasteryEntry {
            champion_id: 103,
            level: 7,
            points: 400_000,
        }];
        let personal = [crate::ChampionPoolEntry {
            champion_id: 103,
            champion_name: "Ahri".into(),
            games: 80,
            wins: 64,
            avg_kills: 8.0,
            avg_deaths: 3.0,
            avg_assists: 7.0,
            avg_cs: 180.0,
            avg_gold: 12_000.0,
            avg_damage: 20_000.0,
        }];
        let pool = [103];
        let mut draft = input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &mastery,
            None,
            &pool,
            DraftQuestion::Pick,
        );
        draft.personal = &personal;
        let analysis = analyze_draft(&draft);
        assert_eq!(
            draft_edge(analysis.win_probability),
            DraftEdge::Red,
            "comfort must not flip {}",
            analysis.win_probability
        );
        assert_eq!(
            analysis.suggestions[0].champion_id, 103,
            "mastery still ranks the comfort pick"
        );
        assert!(
            analysis.suggestions[0]
                .reasons
                .iter()
                .any(|reason| reason == "Mastery 7")
        );
    }

    #[test]
    fn a_favored_draft_with_only_a_tiny_term_names_no_reason() {
        let mut entries = Vec::new();
        let mut specs = Vec::new();
        for id in 1..=5 {
            entries.push(balanced(id, "ally", &["Mage"]));
            specs.push((id, role_at(id as usize - 1), 0.506));
        }
        for id in 6..=10 {
            entries.push(balanced(id, "enemy", &["Mage"]));
            specs.push((id, role_at(id as usize - 6), 0.494));
        }
        let catalog = ChampionCatalog::from_entries(entries);
        let meta = flat_meta(&specs);
        let state = ChampSelectState {
            allies: lineup([1, 2, 3, 4, 5]),
            enemies: lineup([6, 7, 8, 9, 10]),
            local_role: Role::Mid,
            ..ChampSelectState::default()
        };
        let analysis = analyze_draft(&input(
            &state,
            &catalog,
            Some(&meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert_eq!(
            draft_edge(analysis.win_probability),
            DraftEdge::Blue,
            "{}",
            analysis.win_probability
        );
        assert_eq!(analysis.verdict_reason, None);
    }

    #[test]
    fn tag_guesses_never_read_as_strong_synergy_but_real_pairs_do() {
        let catalog = catalog();
        let state = bot_pair_state();
        let tagged = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let bot = tagged
            .allies
            .pairs
            .iter()
            .find(|pair| pair.left == Role::Adc && pair.right == Role::Support)
            .expect("bot pair");
        assert!(!bot.from_opgg);
        assert!(bot.value <= 0.008, "{}", bot.value);
        assert!(
            tagged
                .insights
                .iter()
                .all(|line| line != "Strong bot synergy")
        );

        let real = [synergy_intel(
            222,
            Role::Adc,
            412,
            Role::Support,
            0.58,
            4_000,
        )];
        let sampled = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &real,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            sampled
                .insights
                .iter()
                .any(|line| line == "Strong bot synergy"),
            "{:?}",
            sampled.insights
        );

        let role_first = [
            synergy_intel(222, Role::Mid, 412, Role::Support, 0.42, 5_000),
            synergy_intel(222, Role::Adc, 412, Role::Support, 0.62, 5_000),
        ];
        let preferred = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &role_first,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            preferred
                .insights
                .iter()
                .any(|line| line == "Strong bot synergy"),
            "role match should beat an earlier champion-id row: {:?}",
            preferred.insights
        );

        let position_fallback = [ChampionMatchupIntel {
            champion_id: 222,
            role: Role::Adc,
            damage_type: DamageType::Unknown,
            weak_counters: Vec::new(),
            strong_counters: Vec::new(),
            synergies: vec![
                DraftSynergyEntry {
                    champion_id: 412,
                    champion_name: String::new(),
                    position: Role::Support,
                    win_rate: 0.42,
                    score: 0.0,
                    play: 5_000,
                },
                DraftSynergyEntry {
                    champion_id: 412,
                    champion_name: String::new(),
                    position: Role::Mid,
                    win_rate: 0.70,
                    score: 0.0,
                    play: 5_000,
                },
            ],
        }];
        let stayed = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &position_fallback,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            stayed
                .insights
                .iter()
                .all(|line| line != "Strong bot synergy"),
            "support row wins over a stronger off-role row: {:?}",
            stayed.insights
        );

        let unsampled = [synergy_intel(222, Role::Adc, 412, Role::Support, 0.70, 1)];
        let shrunk = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &unsampled,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            shrunk
                .insights
                .iter()
                .all(|line| line != "Strong bot synergy")
        );

        let raw = [synergy_intel(222, Role::Adc, 412, Role::Support, 0.56, 0)];
        let unshrunk = analyze_draft(&input(
            &state,
            &catalog,
            None,
            &raw,
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            unshrunk
                .insights
                .iter()
                .any(|line| line == "Strong bot synergy"),
            "{:?}",
            unshrunk.insights
        );

        let matrix = indexed(crate::DraftMatrix {
            schema_version: 1,
            patch: "test".into(),
            generated_at_epoch: 1,
            matches_analyzed: 4_000,
            regions: vec!["euw1".into()],
            champions: vec![
                matrix_row(222, Role::Adc, 2_000, 4_000),
                matrix_row(412, Role::Support, 2_000, 4_000),
            ],
            ally_pairs: vec![matrix_pair(222, 412, 2_600, 4_000)],
            enemy_pairs: Vec::new(),
        });
        let mut with_matrix = input(
            &state,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        with_matrix.matrix = Some(&matrix);
        let from_matrix = analyze_draft(&with_matrix);
        assert!(
            from_matrix
                .allies
                .pairs
                .iter()
                .any(|pair| pair.from_opgg && pair.value >= 0.012)
        );
        assert!(
            from_matrix
                .insights
                .iter()
                .any(|line| line == "Strong bot synergy"),
            "{:?}",
            from_matrix.insights
        );
    }

    #[test]
    fn damage_and_frontline_use_the_whole_team_and_ignore_missing_win_rates() {
        let catalog = ChampionCatalog::from_entries(vec![
            balanced(1, "C1", &["Mage"]),
            balanced(2, "C2", &["Mage"]),
            balanced(3, "C3", &["Mage"]),
            balanced(4, "C4", &["Mage"]),
            balanced(5, "C5", &["Mage"]),
            balanced(6, "T1", &["Tank"]),
            balanced(7, "T2", &["Tank"]),
            balanced(8, "T3", &["Tank"]),
            balanced(9, "T4", &["Tank"]),
            balanced(10, "T5", &["Tank"]),
            balanced(11, "F", &["Fighter"]),
            balanced(12, "S1", &["Mage"]),
            balanced(13, "S2", &["Mage"]),
            balanced(14, "S3", &["Mage"]),
            balanced(15, "S4", &["Mage"]),
            balanced(16, "Early", &["Assassin"]),
            balanced(17, "Late", &["Marksman"]),
        ]);
        let carries = analyze_draft(&input(
            &ChampSelectState {
                allies: lineup([1, 2, 3, 4, 5]),
                ..ChampSelectState::default()
            },
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let one_carry = analyze_draft(&input(
            &ChampSelectState {
                allies: lineup([1, 6, 7, 8, 9]),
                ..ChampSelectState::default()
            },
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            (carries.allies.damage - 0.5).abs() < 1e-4,
            "{}",
            carries.allies.damage
        );
        assert!(
            (one_carry.allies.damage - 0.1).abs() < 1e-4,
            "{}",
            one_carry.allies.damage
        );
        assert!(carries.allies.damage > one_carry.allies.damage);

        let three_tanks = analyze_draft(&input(
            &ChampSelectState {
                allies: lineup([6, 7, 8, 1, 2]),
                ..ChampSelectState::default()
            },
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let one_fighter = analyze_draft(&input(
            &ChampSelectState {
                allies: lineup([11, 12, 13, 14, 15]),
                ..ChampSelectState::default()
            },
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            (three_tanks.allies.frontline - 0.3).abs() < 1e-4,
            "{}",
            three_tanks.allies.frontline
        );
        assert!(
            (one_fighter.allies.frontline - 0.1).abs() < 1e-4,
            "{}",
            one_fighter.allies.frontline
        );
        assert!(three_tanks.allies.frontline > one_fighter.allies.frontline);

        let five_tanks = analyze_draft(&input(
            &ChampSelectState {
                allies: lineup([6, 7, 8, 9, 10]),
                enemies: lineup([1, 2, 3, 4, 5]),
                ..ChampSelectState::default()
            },
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(five_tanks.allies.frontline > one_fighter.allies.frontline);
        let damage = five_tanks
            .axes
            .iter()
            .find(|axis| axis.label == "Damage")
            .unwrap();
        let frontline = five_tanks
            .axes
            .iter()
            .find(|axis| axis.label == "Frontline")
            .unwrap();
        assert!(
            damage.blue_share < 0.5,
            "tanks are blue, carries are red, damage share {}",
            damage.blue_share
        );
        assert!(frontline.blue_share > 0.5, "{}", frontline.blue_share);

        let scaling = analyze_draft(&input(
            &ChampSelectState {
                allies: vec![locked_seat(1, 16, Role::Jungle, true)],
                enemies: vec![locked_seat(6, 17, Role::Adc, false)],
                ..ChampSelectState::default()
            },
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        let early = scaling
            .axes
            .iter()
            .find(|axis| axis.label == "Early")
            .unwrap();
        let late = scaling
            .axes
            .iter()
            .find(|axis| axis.label == "Late")
            .unwrap();
        assert!(early.blue_share > 0.5, "{}", early.blue_share);
        assert!(late.blue_share < 0.5, "{}", late.blue_share);

        let zero_meta = flat_meta(&[(1, Role::Mid, 0.0)]);
        let missing = analyze_draft(&input(
            &ChampSelectState {
                allies: vec![locked_seat(2, 1, Role::Mid, true)],
                ..ChampSelectState::default()
            },
            &catalog,
            Some(&zero_meta),
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        ));
        assert!(
            (missing.allies.meta_mean - 0.5).abs() < 1e-4,
            "0% meta row {}",
            missing.allies.meta_mean
        );

        let matrix = indexed(crate::DraftMatrix {
            schema_version: 1,
            patch: "test".into(),
            generated_at_epoch: 1,
            matches_analyzed: 5_000,
            regions: vec!["euw1".into()],
            champions: vec![matrix_row(1, Role::Mid, 0, 5_000)],
            ally_pairs: Vec::new(),
            enemy_pairs: Vec::new(),
        });
        let zero_state = ChampSelectState {
            allies: vec![locked_seat(2, 1, Role::Mid, true)],
            ..ChampSelectState::default()
        };
        let mut matrix_input = input(
            &zero_state,
            &catalog,
            None,
            &[],
            &[],
            None,
            &[],
            DraftQuestion::Pick,
        );
        matrix_input.matrix = Some(&matrix);
        let matrix_missing = analyze_draft(&matrix_input);
        assert!(
            (matrix_missing.allies.meta_mean - 0.5).abs() < 1e-4,
            "0% matrix rate {}",
            matrix_missing.allies.meta_mean
        );
    }
}
