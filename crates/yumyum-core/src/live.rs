//! Live-tab roster math: lane inference, factual hanko stamps, team strip.
//!
//! Pure and deterministic. Empty inputs return a defined value and never panic.
//! Enemy lane corrections stay in memory and are never sent to Riot.

use crate::{
    ChampionCatalog, DraftMetaTable, QueueType, RankedEntry, Region, RiotId, Role, TeamSide,
    compute_cs_per_min, compute_kda_ratio,
};

pub const SMITE_SPELL_ID: u32 = 11;
pub const LIVE_MATCH_WINDOW: usize = 20;
pub const SPINE_WIDTH: f32 = 92.0;
/// Sidebar 188px plus the content inset used by the main shell.
pub const LIVE_CHROME_WIDTH: f32 = 232.0;
pub const LIVE_ROW_PAD: f32 = 8.0;
pub const LIVE_ROW_GAP: f32 = 8.0;
pub const LIVE_ICON: f32 = 44.0;
const RETURNING_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const CONFIDENCE_HIGH: f32 = 0.35;
const CONFIDENCE_MEDIUM: f32 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FetchCellStatus {
    #[default]
    Pending,
    Ready,
    Unavailable,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveScreen {
    #[default]
    Empty,
    ChampSelect,
    Loading,
    Loaded,
    Partial,
    Error,
    Unavailable,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneConfidence {
    High,
    Medium,
    Low,
}

impl LaneConfidence {
    pub const fn dots(self) -> u8 {
        match self {
            Self::High => 3,
            Self::Medium => 2,
            Self::Low => 1,
        }
    }

    pub const fn word(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HankoTone {
    Primary,
    Warning,
    Positive,
    Danger,
    Gold,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HankoStamp {
    pub kanji: &'static str,
    pub label: String,
    pub tone: HankoTone,
    pub tooltip: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoleShare {
    pub role: Role,
    pub share: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LanePlayerInput {
    pub champion_id: u32,
    pub champion_name: String,
    pub spells: [u32; 2],
    pub role_shares: Vec<RoleShare>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaneSlot {
    pub role: Role,
    pub player_index: usize,
    pub inferred: bool,
    pub fixed: bool,
    pub confidence: LaneConfidence,
    pub basis: String,
    pub meta_missing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaneBoard {
    pub slots: [LaneSlot; 5],
}

#[derive(Debug, Clone, PartialEq)]
pub struct RankedGameRow {
    pub champion_id: u32,
    pub role: Role,
    pub win: bool,
    pub remake: bool,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub cs: u32,
    pub duration_secs: u32,
    pub kill_participation: f32,
    pub creation_epoch_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RankedWindow {
    pub ranked_games: u32,
    pub games_on_champion: u32,
    pub champ_wins: u32,
    pub avg_kills: f32,
    pub avg_deaths: f32,
    pub avg_assists: f32,
    pub role_shares: Vec<RoleShare>,
    pub last_10: Vec<bool>,
    pub avg_cs_per_min: Option<f32>,
    pub avg_kp: Option<f32>,
    pub newest_epoch_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StampFacts {
    pub hidden: bool,
    pub ranked_games: u32,
    pub games_on_champion: u32,
    pub mastery_level: Option<u32>,
    pub mastery_points: Option<u64>,
    pub mastery_known: bool,
    pub current_lane: Role,
    pub role_shares: Vec<RoleShare>,
    pub last_10: Vec<bool>,
    pub newest_epoch_ms: Option<i64>,
    pub now_epoch_ms: i64,
    pub champion_name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveParticipant {
    pub puuid: String,
    pub riot_id: RiotId,
    pub champion_id: u32,
    pub champion_name: String,
    pub team: TeamSide,
    pub spells: [u32; 2],
    pub keystone_id: u32,
    pub sub_style_id: u32,
    pub is_hidden: bool,
    pub is_local: bool,
    pub rank: Option<RankedEntry>,
    pub champ_games: u32,
    pub champ_wins: u32,
    pub avg_kills: f32,
    pub avg_deaths: f32,
    pub avg_assists: f32,
    pub role_shares: Vec<RoleShare>,
    pub last_10: Vec<bool>,
    pub avg_cs_per_min: Option<f32>,
    pub avg_kp: Option<f32>,
    pub mastery_level: Option<u32>,
    pub mastery_points: Option<u64>,
    pub mastery_known: bool,
    pub last_ranked_epoch_ms: Option<i64>,
    pub ranked_games: u32,
    pub games_on_champion: u32,
    pub rank_status: FetchCellStatus,
    pub history_status: FetchCellStatus,
    pub mastery_status: FetchCellStatus,
    pub stamps: Vec<HankoStamp>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpectatorParticipant {
    pub puuid: String,
    pub riot_id: RiotId,
    pub champion_id: u32,
    pub champion_name: String,
    pub team: TeamSide,
    pub spells: [u32; 2],
    pub keystone_id: u32,
    pub sub_style_id: u32,
    pub is_hidden: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpectatorGame {
    pub game_id: u64,
    pub region: Region,
    pub queue: QueueType,
    pub game_length_secs: u32,
    pub participants: Vec<SpectatorParticipant>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveRoster {
    pub game_id: u64,
    pub region: Region,
    pub queue: QueueType,
    pub game_length_secs: u32,
    pub allies: Vec<LiveParticipant>,
    pub enemies: Vec<LiveParticipant>,
    pub ally_board: LaneBoard,
    pub enemy_board: LaneBoard,
    pub enemy_baseline: LaneBoard,
    pub screen: LiveScreen,
    pub loaded: u32,
    pub expected: u32,
    pub rate_limit_secs: Option<u64>,
    pub incomplete: u32,
    pub error: Option<String>,
    pub lcd_fallback: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveLaneRow {
    pub role: Role,
    pub ally_index: usize,
    pub enemy_index: usize,
    pub inferred: bool,
    pub fixed: bool,
    pub confidence: LaneConfidence,
    pub basis: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvgRankSummary {
    pub tier: String,
    pub division: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TeamStrip {
    pub ad_share: f32,
    pub ap_share: f32,
    pub season_wr: Option<f32>,
    pub ranked_samples: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveLayoutTier {
    Full,
    Medium,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveColumnLayout {
    pub tier: LiveLayoutTier,
    pub content_w: f32,
    pub spine_w: f32,
    pub half_w: f32,
    pub icon_block: f32,
    pub grip_w: f32,
    pub champ_col: f32,
    pub role_col: f32,
    pub last10_col: f32,
    pub identity_min: f32,
    pub show_mastery_chip: bool,
    pub show_last10: bool,
    pub compact_champ: bool,
    pub max_stamps: usize,
    pub short_rank: bool,
    pub short_role: bool,
    pub show_tag: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllyLaneHint {
    pub champion_id: u32,
    pub cell_id: i64,
    pub role: Role,
}

pub fn has_smite(spells: [u32; 2]) -> bool {
    spells[0] == SMITE_SPELL_ID || spells[1] == SMITE_SPELL_ID
}

pub fn lane_label(role: Role) -> &'static str {
    match role {
        Role::Top => "TOP",
        Role::Jungle => "JGL",
        Role::Mid => "MID",
        Role::Adc => "BOT",
        Role::Support => "SUP",
        Role::None | Role::All => "—",
    }
}

pub fn lane_glyph(role: Role) -> &'static str {
    match role {
        Role::Top => "⌃",
        Role::Jungle => "◇",
        Role::Mid => "╱",
        Role::Adc => "⌄",
        Role::Support => "+",
        Role::None | Role::All => "·",
    }
}

pub fn lane_spoken(role: Role) -> &'static str {
    match role {
        Role::Top => "top",
        Role::Jungle => "jungle",
        Role::Mid => "mid",
        Role::Adc => "bot",
        Role::Support => "support",
        Role::None | Role::All => "unknown",
    }
}

pub fn is_lane(role: Role) -> bool {
    Role::LANES.contains(&role)
}

pub fn queue_live_label(queue: QueueType) -> &'static str {
    match queue {
        QueueType::RankedSolo => "Ranked Solo/Duo",
        other => other.label(),
    }
}

pub fn format_game_clock(secs: u32) -> String {
    let mins = secs / 60;
    let rem = secs % 60;
    format!("{mins}:{rem:02}")
}

pub fn format_mastery_points(points: u64) -> String {
    if points >= 1_000_000 {
        format!("{:.1}m", points as f32 / 1_000_000.0)
    } else if points >= 1_000 {
        format!("{}k", (points as f32 / 1_000.0).round() as u64)
    } else {
        points.to_string()
    }
}

pub fn format_short_rank(tier: &str, division: &str, lp: i32) -> String {
    let Some(letter) = rank_letter(tier) else {
        return "—".to_string();
    };
    if rank_omits_division(letter, division) {
        format!("{letter} {lp}")
    } else {
        format!("{letter} {} {lp}", division.trim())
    }
}

/// Medium and Compact rank line: `"E II · 42 LP"`, `"M · 120 LP"` on apex, `"—"` when unknown.
pub fn format_compact_rank(tier: &str, division: &str, lp: i32) -> String {
    let Some(letter) = rank_letter(tier) else {
        return "—".to_string();
    };
    if rank_omits_division(letter, division) {
        format!("{letter} · {lp} LP")
    } else {
        format!("{letter} {} · {lp} LP", division.trim())
    }
}

fn rank_letter(tier: &str) -> Option<&'static str> {
    match tier.trim().to_ascii_uppercase().as_str() {
        "IRON" => Some("I"),
        "BRONZE" => Some("B"),
        "SILVER" => Some("S"),
        "GOLD" => Some("G"),
        "PLATINUM" => Some("P"),
        "EMERALD" => Some("E"),
        "DIAMOND" => Some("D"),
        "MASTER" => Some("M"),
        "GRANDMASTER" => Some("GM"),
        "CHALLENGER" => Some("C"),
        _ => None,
    }
}

fn rank_omits_division(letter: &str, division: &str) -> bool {
    matches!(letter, "M" | "GM" | "C") || division.trim().is_empty()
}

pub fn live_content_width(viewport_w: f32) -> f32 {
    (viewport_w - LIVE_CHROME_WIDTH).clamp(320.0, 1280.0)
}

struct ColumnBudget {
    grip_w: f32,
    champ_col: f32,
    role_col: f32,
    last10_col: f32,
    identity_min: f32,
}

struct TierPlan {
    tier: LiveLayoutTier,
    show_last10: bool,
    columns: ColumnBudget,
    show_mastery_chip: bool,
    compact_champ: bool,
    max_stamps: usize,
    short_rank: bool,
    short_role: bool,
    show_tag: bool,
}

/// Full is `content_w >= 1100`, Medium is `900..1100`, Compact is below that.
///
/// Preferred widths are the 1440 / 1280 / 1020 budgets. Those rows are wider than
/// the tier floor (Full enemy row 524px vs half 504 at content 1100; Medium enemy
/// row 444px vs half 404 at content 900), so a short half sheds identity down to
/// 112, last-10 down to 68, grip down to 14, then champion, then role.
pub fn live_column_layout(content_w: f32) -> LiveColumnLayout {
    let half_w = ((content_w - SPINE_WIDTH) * 0.5).max(0.0);
    let plan = if content_w >= 1100.0 {
        TierPlan {
            tier: LiveLayoutTier::Full,
            show_last10: true,
            columns: ColumnBudget {
                grip_w: 18.0,
                champ_col: 108.0,
                role_col: 84.0,
                last10_col: 74.0,
                identity_min: 140.0,
            },
            show_mastery_chip: true,
            compact_champ: false,
            max_stamps: 2,
            short_rank: false,
            short_role: false,
            show_tag: true,
        }
    } else if content_w >= 900.0 {
        TierPlan {
            tier: LiveLayoutTier::Medium,
            show_last10: true,
            columns: ColumnBudget {
                grip_w: 16.0,
                champ_col: 84.0,
                role_col: 54.0,
                last10_col: 70.0,
                identity_min: 120.0,
            },
            show_mastery_chip: false,
            compact_champ: true,
            max_stamps: 1,
            short_rank: true,
            short_role: true,
            show_tag: true,
        }
    } else {
        TierPlan {
            tier: LiveLayoutTier::Compact,
            show_last10: false,
            columns: ColumnBudget {
                grip_w: 14.0,
                champ_col: 74.0,
                role_col: 48.0,
                last10_col: 0.0,
                identity_min: 112.0,
            },
            show_mastery_chip: false,
            compact_champ: true,
            max_stamps: 1,
            short_rank: true,
            short_role: true,
            show_tag: false,
        }
    };
    let columns = fit_live_columns(half_w, plan.show_last10, plan.columns);
    LiveColumnLayout {
        tier: plan.tier,
        content_w,
        spine_w: SPINE_WIDTH,
        half_w,
        icon_block: LIVE_ICON,
        grip_w: columns.grip_w,
        champ_col: columns.champ_col,
        role_col: columns.role_col,
        last10_col: columns.last10_col,
        identity_min: columns.identity_min,
        show_mastery_chip: plan.show_mastery_chip,
        show_last10: plan.show_last10,
        compact_champ: plan.compact_champ,
        max_stamps: plan.max_stamps,
        short_rank: plan.short_rank,
        short_role: plan.short_role,
        show_tag: plan.show_tag,
    }
}

fn fit_live_columns(half_w: f32, show_last10: bool, mut columns: ColumnBudget) -> ColumnBudget {
    let limit = half_w + 0.5;
    let mut overflow = (enemy_row_width(show_last10, &columns) - limit).max(0.0);
    shed(&mut columns.identity_min, 112.0, &mut overflow);
    if show_last10 {
        shed(&mut columns.last10_col, 68.0, &mut overflow);
    }
    shed(&mut columns.grip_w, 14.0, &mut overflow);
    shed(&mut columns.champ_col, 48.0, &mut overflow);
    shed(&mut columns.role_col, 36.0, &mut overflow);
    columns
}

fn shed(value: &mut f32, floor: f32, overflow: &mut f32) {
    if *overflow <= 0.0 {
        return;
    }
    let room = (*value - floor).max(0.0);
    let cut = room.min(*overflow);
    *value -= cut;
    *overflow -= cut;
}

pub fn live_layout_fits(layout: &LiveColumnLayout) -> bool {
    let (ally, enemy) = row_widths(layout);
    ally <= layout.half_w + 0.5 && enemy <= layout.half_w + 0.5
}

fn row_widths(layout: &LiveColumnLayout) -> (f32, f32) {
    let stats = layout.champ_col + layout.role_col + layout.last10_col + layout.identity_min;
    let (ally_gaps, enemy_gaps) = if layout.show_last10 {
        (4.0, 5.0)
    } else {
        (3.0, 4.0)
    };
    let ally = LIVE_ROW_PAD * 2.0 + LIVE_ROW_GAP * ally_gaps + LIVE_ICON + stats;
    let enemy = LIVE_ROW_PAD * 2.0 + LIVE_ROW_GAP * enemy_gaps + layout.grip_w + LIVE_ICON + stats;
    (ally, enemy)
}

fn enemy_row_width(show_last10: bool, columns: &ColumnBudget) -> f32 {
    let gaps = if show_last10 { 5.0 } else { 4.0 };
    let stats = columns.champ_col + columns.role_col + columns.last10_col + columns.identity_min;
    LIVE_ROW_PAD * 2.0 + LIVE_ROW_GAP * gaps + columns.grip_w + LIVE_ICON + stats
}

/// Live-tab rank score. Tiers are 400 points apart so Platinum and Emerald do not overlap.
pub fn live_rank_elo(tier: &str, division: &str, lp: i32) -> i32 {
    let base = match tier.trim().to_ascii_uppercase().as_str() {
        "IRON" => 0,
        "BRONZE" => 400,
        "SILVER" => 800,
        "GOLD" => 1200,
        "PLATINUM" => 1600,
        "EMERALD" => 2000,
        "DIAMOND" => 2400,
        "MASTER" => 2800,
        "GRANDMASTER" => 3200,
        "CHALLENGER" => 3600,
        _ => return 800,
    };
    let apex = matches!(
        tier.trim().to_ascii_uppercase().as_str(),
        "MASTER" | "GRANDMASTER" | "CHALLENGER"
    );
    let div = if apex {
        0
    } else {
        match division.trim().to_ascii_uppercase().as_str() {
            "I" => 300,
            "II" => 200,
            "III" => 100,
            _ => 0,
        }
    };
    base + div + lp.max(0)
}

/// Names, champions, and lanes from the local Live Client when Spectator is missing.
pub fn roster_from_lcd(state: &crate::LiveGameState, region: Region) -> Option<LiveRoster> {
    if state.players.is_empty() {
        return None;
    }
    let local_team = state
        .players
        .iter()
        .find(|player| {
            player.riot_id == state.active_player_riot_id
                || player.display_name == state.active_player_riot_id
        })
        .map(|player| player.team)
        .unwrap_or(TeamSide::Order);
    let mut participants = Vec::new();
    let mut local_puuid = None;
    for (index, player) in state.players.iter().enumerate() {
        let puuid = format!("lcd-{index}");
        if player.riot_id == state.active_player_riot_id
            || player.display_name == state.active_player_riot_id
        {
            local_puuid = Some(puuid.clone());
        }
        let (name, tag) = player
            .display_name
            .split_once('#')
            .unwrap_or((player.display_name.as_str(), ""));
        participants.push(SpectatorParticipant {
            puuid,
            riot_id: RiotId::new(name, tag, region),
            champion_id: 0,
            champion_name: player.champion_name.clone(),
            team: player.team,
            spells: [0, 0],
            keystone_id: 0,
            sub_style_id: 0,
            is_hidden: false,
        });
    }
    let game = SpectatorGame {
        game_id: 0,
        region,
        queue: state.queue_type,
        game_length_secs: state.game_time_secs.max(0.0) as u32,
        participants,
    };
    let mut roster = LiveRoster::from_spectator(&game, local_puuid.as_deref(), &[], None);
    apply_lcd_positions(
        &mut roster.allies,
        &mut roster.ally_board,
        state,
        local_team,
    );
    let enemy_team = match local_team {
        TeamSide::Order => TeamSide::Chaos,
        TeamSide::Chaos => TeamSide::Order,
    };
    apply_lcd_positions(
        &mut roster.enemies,
        &mut roster.enemy_board,
        state,
        enemy_team,
    );
    for player in roster.allies.iter_mut().chain(roster.enemies.iter_mut()) {
        if player.rank_status == FetchCellStatus::Pending {
            player.rank_status = FetchCellStatus::Unavailable;
        }
        if player.history_status == FetchCellStatus::Pending {
            player.history_status = FetchCellStatus::Unavailable;
        }
        if player.mastery_status == FetchCellStatus::Pending {
            player.mastery_status = FetchCellStatus::Skipped;
        }
    }
    roster.lcd_fallback = true;
    roster.screen = LiveScreen::Loaded;
    roster.recount();
    Some(roster)
}

fn apply_lcd_positions(
    players: &mut [LiveParticipant],
    board: &mut LaneBoard,
    state: &crate::LiveGameState,
    team: TeamSide,
) {
    if board.slots.iter().any(|slot| slot.fixed) || players.len() != 5 {
        return;
    }
    let positions: Vec<(usize, Role)> = players
        .iter()
        .enumerate()
        .filter_map(|(index, player)| {
            state
                .players
                .iter()
                .find(|live| {
                    live.team == team
                        && (live.champion_name == player.champion_name
                            || live.display_name == player.riot_id.game_name)
                })
                .filter(|live| is_lane(live.position))
                .map(|live| (index, live.position))
        })
        .collect();
    confirm_lanes_from_positions(board, &positions);
}

/// Reuse a stored profile puuid only when it belongs to the summoner being scouted.
pub fn matching_profile_puuid(target: &RiotId, profile_id: &RiotId, puuid: &str) -> Option<String> {
    if target == profile_id && !puuid.trim().is_empty() {
        Some(puuid.trim().to_string())
    } else {
        None
    }
}

pub fn live_match_queue_filter(queue: QueueType) -> Option<u32> {
    match queue {
        QueueType::RankedSolo => Some(420),
        QueueType::RankedFlex => Some(440),
        _ => None,
    }
}

pub fn compute_team_damage_split(champion_ids: &[u32], catalog: &ChampionCatalog) -> (f32, f32) {
    let mut attack = 0u32;
    let mut magic = 0u32;
    for id in champion_ids {
        if let Some(info) = catalog.by_id.get(id) {
            attack += u32::from(info.attack);
            magic += u32::from(info.magic);
        }
    }
    let sum = attack + magic;
    if sum == 0 {
        return (0.5, 0.5);
    }
    let ad = attack as f32 / sum as f32;
    (ad, 1.0 - ad)
}

pub fn rank_from_elo_score(score: i32) -> AvgRankSummary {
    let ladder = [
        ("IRON", "IV", 0),
        ("IRON", "III", 100),
        ("IRON", "II", 200),
        ("IRON", "I", 300),
        ("BRONZE", "IV", 400),
        ("BRONZE", "III", 500),
        ("BRONZE", "II", 600),
        ("BRONZE", "I", 700),
        ("SILVER", "IV", 800),
        ("SILVER", "III", 900),
        ("SILVER", "II", 1000),
        ("SILVER", "I", 1100),
        ("GOLD", "IV", 1200),
        ("GOLD", "III", 1300),
        ("GOLD", "II", 1400),
        ("GOLD", "I", 1500),
        ("PLATINUM", "IV", 1600),
        ("PLATINUM", "III", 1700),
        ("PLATINUM", "II", 1800),
        ("PLATINUM", "I", 1900),
        ("EMERALD", "IV", 2000),
        ("EMERALD", "III", 2100),
        ("EMERALD", "II", 2200),
        ("EMERALD", "I", 2300),
        ("DIAMOND", "IV", 2400),
        ("DIAMOND", "III", 2500),
        ("DIAMOND", "II", 2600),
        ("DIAMOND", "I", 2700),
        ("MASTER", "", 2800),
        ("GRANDMASTER", "", 3200),
        ("CHALLENGER", "", 3600),
    ];
    let mut chosen = ladder[0];
    for step in ladder {
        if step.2 <= score {
            chosen = step;
        }
    }
    let label = if chosen.1.is_empty() {
        title_word(chosen.0)
    } else {
        format!("{} {}", title_word(chosen.0), chosen.1)
    };
    AvgRankSummary {
        tier: chosen.0.to_string(),
        division: chosen.1.to_string(),
        label,
    }
}

pub fn compute_team_avg_rank(entries: &[RankedEntry]) -> Option<AvgRankSummary> {
    let scores: Vec<i32> = entries
        .iter()
        .filter(|entry| !entry.tier.eq_ignore_ascii_case("UNRANKED") && !entry.tier.is_empty())
        .map(|entry| live_rank_elo(&entry.tier, &entry.division, entry.lp))
        .collect();
    if scores.len() < 3 {
        return None;
    }
    let mean = scores.iter().sum::<i32>() as f32 / scores.len() as f32;
    Some(rank_from_elo_score(mean.round() as i32))
}

pub fn compute_team_season_wr(entries: &[RankedEntry]) -> Option<f32> {
    let mut wins = 0u32;
    let mut games = 0u32;
    for entry in entries {
        let played = entry.wins.saturating_add(entry.losses);
        if played == 0 {
            continue;
        }
        wins = wins.saturating_add(entry.wins);
        games = games.saturating_add(played);
    }
    if games == 0 {
        None
    } else {
        Some(wins as f32 / games as f32)
    }
}

pub fn team_damage_for(players: &[LiveParticipant], catalog: &ChampionCatalog) -> (f32, f32) {
    let ids: Vec<u32> = players
        .iter()
        .filter(|player| player.champion_id > 0)
        .map(|player| player.champion_id)
        .collect();
    compute_team_damage_split(&ids, catalog)
}

pub fn pick_ranked_entry(entries: &[RankedEntry], queue: QueueType) -> Option<RankedEntry> {
    let preferred = if queue == QueueType::RankedFlex {
        [QueueType::RankedFlex, QueueType::RankedSolo]
    } else {
        [QueueType::RankedSolo, QueueType::RankedFlex]
    };
    for want in preferred {
        if let Some(entry) = entries.iter().find(|entry| entry.queue == want) {
            return Some(entry.clone());
        }
    }
    entries.first().cloned()
}

pub fn summarize_ranked_window(champion_id: u32, rows: &[RankedGameRow]) -> RankedWindow {
    let mut ordered: Vec<&RankedGameRow> = rows.iter().collect();
    ordered.sort_by_key(|row| std::cmp::Reverse(row.creation_epoch_ms));
    let window: Vec<&RankedGameRow> = ordered
        .into_iter()
        .filter(|row| !row.remake)
        .take(LIVE_MATCH_WINDOW)
        .collect();
    let ranked_games = window.len() as u32;
    let on_champ: Vec<&&RankedGameRow> = window
        .iter()
        .filter(|row| row.champion_id == champion_id)
        .collect();
    let games_on_champion = on_champ.len() as u32;
    let champ_wins = on_champ.iter().filter(|row| row.win).count() as u32;
    let (avg_kills, avg_deaths, avg_assists) = if games_on_champion == 0 {
        (0.0, 0.0, 0.0)
    } else {
        let n = games_on_champion as f32;
        (
            on_champ.iter().map(|row| row.kills as f32).sum::<f32>() / n,
            on_champ.iter().map(|row| row.deaths as f32).sum::<f32>() / n,
            on_champ.iter().map(|row| row.assists as f32).sum::<f32>() / n,
        )
    };
    let mut counts = [0u32; 5];
    for row in &window {
        if let Some(index) = lane_index(row.role) {
            counts[index] += 1;
        }
    }
    let known: u32 = counts.iter().sum();
    let mut role_shares = Vec::new();
    if known > 0 {
        for (index, role) in Role::LANES.into_iter().enumerate() {
            if counts[index] > 0 {
                role_shares.push(RoleShare {
                    role,
                    share: counts[index] as f32 / known as f32,
                });
            }
        }
    }
    let newest_first: Vec<bool> = window.iter().take(10).map(|row| row.win).collect();
    let mut last_10 = newest_first;
    last_10.reverse();
    let sample: Vec<&&RankedGameRow> = window.iter().take(10).collect();
    let avg_cs_per_min = if sample.is_empty() {
        None
    } else {
        Some(
            sample
                .iter()
                .map(|row| compute_cs_per_min(row.cs, row.duration_secs))
                .sum::<f32>()
                / sample.len() as f32,
        )
    };
    let avg_kp = if sample.is_empty() {
        None
    } else {
        Some(sample.iter().map(|row| row.kill_participation).sum::<f32>() / sample.len() as f32)
    };
    RankedWindow {
        ranked_games,
        games_on_champion,
        champ_wins,
        avg_kills,
        avg_deaths,
        avg_assists,
        role_shares,
        last_10,
        avg_cs_per_min,
        avg_kp,
        newest_epoch_ms: window.first().map(|row| row.creation_epoch_ms),
    }
}

pub fn derive_live_stamps(facts: &StampFacts) -> Vec<HankoStamp> {
    if facts.hidden {
        return Vec::new();
    }
    let limited = facts.ranked_games < 5;
    let mut stamps = Vec::new();
    if facts.games_on_champion == 0 {
        let low_mastery = facts
            .mastery_points
            .map(|points| points < 10_000)
            .unwrap_or(true);
        let unknown = !facts.mastery_known;
        if low_mastery || unknown {
            stamps.push(HankoStamp {
                kanji: "初",
                label: "First time".to_string(),
                tone: HankoTone::Primary,
                tooltip: format!(
                    "0 ranked games on {} in the last {LIVE_MATCH_WINDOW}",
                    facts.champion_name
                ),
            });
        }
    }
    if !limited && let Some(stamp) = off_role_stamp(facts) {
        stamps.push(stamp);
    }
    if !limited && let Some(stamp) = streak_stamp(&facts.last_10) {
        stamps.push(stamp);
    }
    if !limited
        && facts.ranked_games > 0
        && facts.games_on_champion >= 8
        && (facts.games_on_champion as f32 / facts.ranked_games as f32) >= 0.60
    {
        let pct =
            (100.0 * facts.games_on_champion as f32 / facts.ranked_games as f32).round() as u32;
        stamps.push(HankoStamp {
            kanji: "一",
            label: format!("One-trick {pct}%"),
            tone: HankoTone::Gold,
            tooltip: format!(
                "{} of {} recent ranked games on {}",
                facts.games_on_champion, facts.ranked_games, facts.champion_name
            ),
        });
    }
    if !limited && let Some(level) = facts.mastery_level.filter(|level| *level >= 6) {
        let points = facts.mastery_points.unwrap_or(0);
        stamps.push(HankoStamp {
            kanji: "熟",
            label: format!("Mastery {level}"),
            tone: HankoTone::Gold,
            tooltip: format!("Mastery {level} · {} pts", format_mastery_points(points)),
        });
    }
    if facts.ranked_games >= 1
        && let Some(newest) = facts.newest_epoch_ms
        && facts.now_epoch_ms.saturating_sub(newest) > RETURNING_MS
    {
        stamps.push(HankoStamp {
            kanji: "帰",
            label: "Returning".to_string(),
            tone: HankoTone::Neutral,
            tooltip: "No ranked game in the last 30 days".to_string(),
        });
    }
    stamps.truncate(2);
    stamps
}

pub fn infer_lanes(players: &[LanePlayerInput], meta: Option<&DraftMetaTable>) -> LaneBoard {
    if players.len() != 5 {
        return fallback_board(players.len());
    }
    let smite_owners: Vec<usize> = players
        .iter()
        .enumerate()
        .filter(|(_, player)| has_smite(player.spells))
        .map(|(index, _)| index)
        .collect();
    let locked_jungle = if smite_owners.len() == 1 {
        Some(smite_owners[0])
    } else {
        None
    };
    let missing: Vec<bool> = players
        .iter()
        .map(|player| champion_meta_missing(player.champion_id, meta))
        .collect();
    let mut scores = [[0.0f32; 5]; 5];
    for (player_index, player) in players.iter().enumerate() {
        for (lane_index, role) in Role::LANES.into_iter().enumerate() {
            let player_share = share_of(&player.role_shares, role);
            scores[player_index][lane_index] = if missing[player_index] {
                player_share
            } else {
                0.55 * player_share + 0.45 * champion_role_share(player.champion_id, role, meta)
            };
        }
    }
    let perms = permutations();
    let mut best_score = f32::MIN;
    let mut best_perm = [0usize, 1, 2, 3, 4];
    for perm in &perms {
        if let Some(locked) = locked_jungle
            && perm[1] != locked
        {
            continue;
        }
        let score = assignment_score(&scores, perm);
        if score > best_score {
            best_score = score;
            best_perm = *perm;
        }
    }
    let mut slots = Vec::with_capacity(5);
    for (lane_index, role) in Role::LANES.into_iter().enumerate() {
        let mut alt = f32::MIN;
        let mut found_alt = false;
        for perm in &perms {
            if perm[lane_index] == best_perm[lane_index] {
                continue;
            }
            if let Some(locked) = locked_jungle
                && perm[1] != locked
            {
                continue;
            }
            found_alt = true;
            alt = alt.max(assignment_score(&scores, perm));
        }
        let margin = if found_alt { best_score - alt } else { 1.0 };
        let player_index = best_perm[lane_index];
        let smite_locked = locked_jungle == Some(player_index) && role == Role::Jungle;
        let mut confidence = if smite_locked || margin >= CONFIDENCE_HIGH {
            LaneConfidence::High
        } else if margin >= CONFIDENCE_MEDIUM {
            LaneConfidence::Medium
        } else {
            LaneConfidence::Low
        };
        if missing[player_index] && confidence == LaneConfidence::High {
            confidence = LaneConfidence::Medium;
        }
        let player = &players[player_index];
        slots.push(LaneSlot {
            role,
            player_index,
            inferred: true,
            fixed: false,
            confidence,
            basis: inference_basis(&player.champion_name, &player.role_shares),
            meta_missing: missing[player_index],
        });
    }
    LaneBoard {
        slots: slots.try_into().unwrap_or_else(|_| fallback_board(5).slots),
    }
}

pub fn assign_ally_lanes(players: &[LanePlayerInput], hints: &[AllyLaneHint]) -> Option<LaneBoard> {
    if players.len() != 5 {
        return None;
    }
    let mut used = [false; 64];
    let mut matched = [None; 5];
    for (player_index, player) in players.iter().enumerate() {
        let hint = hints.iter().enumerate().find(|(hint_index, hint)| {
            *hint_index < used.len()
                && !used[*hint_index]
                && hint.champion_id == player.champion_id
                && is_lane(hint.role)
        });
        let (hint_index, hint) = hint?;
        used[hint_index] = true;
        matched[player_index] = Some(hint.role);
    }
    let roles: Vec<Role> = matched.iter().filter_map(|role| *role).collect();
    if roles.len() != 5 || !lanes_unique(&roles) {
        return None;
    }
    let mut slots = Vec::with_capacity(5);
    for role in Role::LANES {
        let player_index = matched
            .iter()
            .position(|assigned| *assigned == Some(role))
            .unwrap_or(0);
        slots.push(LaneSlot {
            role,
            player_index,
            inferred: false,
            fixed: false,
            confidence: LaneConfidence::High,
            basis: "Assigned in champ select.".to_string(),
            meta_missing: false,
        });
    }
    Some(LaneBoard {
        slots: slots.try_into().unwrap_or_else(|_| fallback_board(5).slots),
    })
}

pub fn confirm_lanes_from_positions(board: &mut LaneBoard, positions: &[(usize, Role)]) {
    if board.slots.iter().any(|slot| slot.fixed) || positions.len() != 5 {
        return;
    }
    let mut by_player = [None; 8];
    for (player, role) in positions {
        if *player >= by_player.len() || !is_lane(*role) {
            return;
        }
        if by_player[*player].is_some() {
            return;
        }
        by_player[*player] = Some(*role);
    }
    let roles: Vec<Role> = (0..5).filter_map(|index| by_player[index]).collect();
    if roles.len() != 5 || !lanes_unique(&roles) {
        return;
    }
    for role in Role::LANES {
        let Some(player_index) = (0..5).find(|index| by_player[*index] == Some(role)) else {
            return;
        };
        let Some(slot_index) = lane_index(role) else {
            return;
        };
        board.slots[slot_index].player_index = player_index;
        board.slots[slot_index].inferred = false;
        board.slots[slot_index].confidence = LaneConfidence::High;
        board.slots[slot_index].basis = "Confirmed by the live client.".to_string();
    }
}

impl LaneBoard {
    pub fn slot(&self, role: Role) -> Option<&LaneSlot> {
        lane_index(role).map(|index| &self.slots[index])
    }

    pub fn swap_roles(&mut self, left: Role, right: Role) -> bool {
        let Some(a) = lane_index(left) else {
            return false;
        };
        let Some(b) = lane_index(right) else {
            return false;
        };
        if a == b {
            return false;
        }
        self.slots.swap(a, b);
        self.slots[a].role = Role::LANES[a];
        self.slots[b].role = Role::LANES[b];
        for index in [a, b] {
            self.slots[index].fixed = true;
            self.slots[index].inferred = false;
        }
        true
    }

    pub fn nudge(&mut self, role: Role, delta: i32) -> bool {
        let Some(index) = lane_index(role) else {
            return false;
        };
        let next = index as i32 + delta;
        if !(0..5).contains(&next) {
            return false;
        }
        self.swap_roles(role, Role::LANES[next as usize])
    }

    pub fn reset_from(&mut self, baseline: &LaneBoard) {
        *self = baseline.clone();
    }
}

impl LiveParticipant {
    pub fn skeleton(team: TeamSide) -> Self {
        Self {
            puuid: String::new(),
            riot_id: RiotId::new("", "", Region::Euw1),
            champion_id: 0,
            champion_name: String::new(),
            team,
            spells: [0, 0],
            keystone_id: 0,
            sub_style_id: 0,
            is_hidden: false,
            is_local: false,
            rank: None,
            champ_games: 0,
            champ_wins: 0,
            avg_kills: 0.0,
            avg_deaths: 0.0,
            avg_assists: 0.0,
            role_shares: Vec::new(),
            last_10: Vec::new(),
            avg_cs_per_min: None,
            avg_kp: None,
            mastery_level: None,
            mastery_points: None,
            mastery_known: false,
            last_ranked_epoch_ms: None,
            ranked_games: 0,
            games_on_champion: 0,
            rank_status: FetchCellStatus::Pending,
            history_status: FetchCellStatus::Pending,
            mastery_status: FetchCellStatus::Pending,
            stamps: Vec::new(),
        }
    }

    pub fn from_spectator(part: &SpectatorParticipant, is_local: bool) -> Self {
        let skipped = part.is_hidden;
        let status = if skipped {
            FetchCellStatus::Skipped
        } else {
            FetchCellStatus::Pending
        };
        Self {
            puuid: part.puuid.clone(),
            riot_id: part.riot_id.clone(),
            champion_id: part.champion_id,
            champion_name: part.champion_name.clone(),
            team: part.team,
            spells: part.spells,
            keystone_id: part.keystone_id,
            sub_style_id: part.sub_style_id,
            is_hidden: part.is_hidden,
            is_local,
            rank: None,
            champ_games: 0,
            champ_wins: 0,
            avg_kills: 0.0,
            avg_deaths: 0.0,
            avg_assists: 0.0,
            role_shares: Vec::new(),
            last_10: Vec::new(),
            avg_cs_per_min: None,
            avg_kp: None,
            mastery_level: None,
            mastery_points: None,
            mastery_known: false,
            last_ranked_epoch_ms: None,
            ranked_games: 0,
            games_on_champion: 0,
            rank_status: status,
            history_status: status,
            mastery_status: status,
            stamps: Vec::new(),
        }
    }

    pub fn apply_window(&mut self, window: &RankedWindow, now_epoch_ms: i64, lane: Role) {
        self.champ_games = window.games_on_champion;
        self.champ_wins = window.champ_wins;
        self.avg_kills = window.avg_kills;
        self.avg_deaths = window.avg_deaths;
        self.avg_assists = window.avg_assists;
        self.role_shares = window.role_shares.clone();
        self.last_10 = window.last_10.clone();
        self.avg_cs_per_min = window.avg_cs_per_min;
        self.avg_kp = window.avg_kp;
        self.last_ranked_epoch_ms = window.newest_epoch_ms;
        self.ranked_games = window.ranked_games;
        self.games_on_champion = window.games_on_champion;
        self.history_status = FetchCellStatus::Ready;
        self.refresh_stamps(now_epoch_ms, lane);
    }

    pub fn refresh_stamps(&mut self, now_epoch_ms: i64, lane: Role) {
        self.stamps = derive_live_stamps(&StampFacts {
            hidden: self.is_hidden,
            ranked_games: self.ranked_games,
            games_on_champion: self.games_on_champion,
            mastery_level: self.mastery_level,
            mastery_points: self.mastery_points,
            mastery_known: self.mastery_known,
            current_lane: lane,
            role_shares: self.role_shares.clone(),
            last_10: self.last_10.clone(),
            newest_epoch_ms: self.last_ranked_epoch_ms,
            now_epoch_ms,
            champion_name: self.champion_name.clone(),
        });
    }

    pub fn resolved(&self) -> bool {
        !matches!(
            (self.rank_status, self.history_status, self.mastery_status),
            (FetchCellStatus::Pending, _, _)
                | (_, FetchCellStatus::Pending, _)
                | (_, _, FetchCellStatus::Pending)
        )
    }

    pub fn kda(&self) -> f32 {
        compute_kda_ratio(self.avg_kills, self.avg_deaths, self.avg_assists)
    }

    pub fn champ_win_rate(&self) -> Option<f32> {
        if self.champ_games == 0 {
            None
        } else {
            Some(self.champ_wins as f32 / self.champ_games as f32)
        }
    }
}

impl LiveRoster {
    pub fn from_spectator(
        game: &SpectatorGame,
        local_puuid: Option<&str>,
        hints: &[AllyLaneHint],
        meta: Option<&DraftMetaTable>,
    ) -> Self {
        let local_team = game
            .participants
            .iter()
            .find(|part| local_puuid.is_some_and(|puuid| part.puuid == puuid))
            .map(|part| part.team)
            .unwrap_or(TeamSide::Order);
        let mut allies = Vec::new();
        let mut enemies = Vec::new();
        for part in &game.participants {
            let is_local = local_puuid.is_some_and(|puuid| part.puuid == puuid);
            let player = LiveParticipant::from_spectator(part, is_local);
            if part.team == local_team {
                allies.push(player);
            } else {
                enemies.push(player);
            }
        }
        pad_side(&mut allies, local_team);
        let enemy_team = match local_team {
            TeamSide::Order => TeamSide::Chaos,
            TeamSide::Chaos => TeamSide::Order,
        };
        pad_side(&mut enemies, enemy_team);
        allies.truncate(5);
        enemies.truncate(5);
        let ally_inputs = lane_inputs(&allies);
        let enemy_inputs = lane_inputs(&enemies);
        let ally_board = assign_ally_lanes(&ally_inputs, hints)
            .unwrap_or_else(|| infer_lanes(&ally_inputs, meta));
        let enemy_board = infer_lanes(&enemy_inputs, meta);
        let mut roster = Self {
            game_id: game.game_id,
            region: game.region,
            queue: game.queue,
            game_length_secs: game.game_length_secs,
            allies,
            enemies,
            ally_board,
            enemy_board: enemy_board.clone(),
            enemy_baseline: enemy_board,
            screen: LiveScreen::Loading,
            loaded: 0,
            expected: 10,
            rate_limit_secs: None,
            incomplete: 0,
            error: None,
            lcd_fallback: false,
        };
        roster.recount();
        roster
    }

    pub fn rows(&self) -> Vec<LiveLaneRow> {
        Role::LANES
            .into_iter()
            .filter_map(|role| {
                let ally = self.ally_board.slot(role)?;
                let enemy = self.enemy_board.slot(role)?;
                Some(LiveLaneRow {
                    role,
                    ally_index: ally.player_index,
                    enemy_index: enemy.player_index,
                    inferred: enemy.inferred,
                    fixed: enemy.fixed,
                    confidence: enemy.confidence,
                    basis: enemy.basis.clone(),
                })
            })
            .collect()
    }

    pub fn player_mut(&mut self, puuid: &str) -> Option<&mut LiveParticipant> {
        if puuid.is_empty() {
            return None;
        }
        self.allies
            .iter_mut()
            .chain(self.enemies.iter_mut())
            .find(|player| player.puuid == puuid)
    }

    pub fn reinfer_enemies(&mut self, meta: Option<&DraftMetaTable>) {
        let inputs = lane_inputs(&self.enemies);
        let fresh = infer_lanes(&inputs, meta);
        if self.enemy_board.slots.iter().any(|slot| slot.fixed) {
            return;
        }
        self.enemy_board = fresh.clone();
        self.enemy_baseline = fresh;
    }

    /// Keep manually fixed enemy lanes when the same game is fetched again.
    pub fn preserve_enemy_fixes(&mut self, previous: &LiveRoster) {
        if previous.game_id == 0 || previous.game_id != self.game_id {
            return;
        }
        let mut desired = [None; 5];
        for slot in &previous.enemy_board.slots {
            if !slot.fixed {
                continue;
            }
            let Some(previous_player) = previous.enemies.get(slot.player_index) else {
                continue;
            };
            if previous_player.puuid.is_empty() {
                continue;
            }
            let Some(new_index) = self
                .enemies
                .iter()
                .position(|player| player.puuid == previous_player.puuid)
            else {
                continue;
            };
            let Some(lane_index) = lane_index(slot.role) else {
                continue;
            };
            desired[lane_index] = Some(new_index);
        }
        if desired.iter().all(Option::is_none) {
            return;
        }
        let inferred = self.enemy_board.clone();
        let mut used = [false; 5];
        for lane_index in 0..5 {
            let Some(index) = desired[lane_index] else {
                continue;
            };
            if index >= 5 || used[index] {
                desired[lane_index] = None;
                continue;
            }
            used[index] = true;
            self.enemy_board.slots[lane_index].player_index = index;
            self.enemy_board.slots[lane_index].fixed = true;
            self.enemy_board.slots[lane_index].inferred = false;
        }
        for lane_index in 0..5 {
            if desired[lane_index].is_some() {
                continue;
            }
            let prefer = inferred.slots[lane_index].player_index;
            let pick = if prefer < 5 && !used[prefer] {
                prefer
            } else if let Some(index) = (0..5).find(|index| !used[*index]) {
                index
            } else {
                continue;
            };
            used[pick] = true;
            self.enemy_board.slots[lane_index].player_index = pick;
            self.enemy_board.slots[lane_index].fixed = false;
            self.enemy_board.slots[lane_index].inferred = true;
        }
    }

    pub fn confirm_lcd_positions(&mut self, state: &crate::LiveGameState) {
        let local_team = state
            .players
            .iter()
            .find(|player| {
                player.riot_id == state.active_player_riot_id
                    || player.display_name == state.active_player_riot_id
            })
            .map(|player| player.team)
            .unwrap_or(TeamSide::Order);
        apply_lcd_positions(&mut self.allies, &mut self.ally_board, state, local_team);
        let enemy_team = match local_team {
            TeamSide::Order => TeamSide::Chaos,
            TeamSide::Chaos => TeamSide::Order,
        };
        apply_lcd_positions(&mut self.enemies, &mut self.enemy_board, state, enemy_team);
    }

    pub fn refresh_enemy_stamps(&mut self, now_epoch_ms: i64) {
        let lanes: Vec<(usize, Role)> = self
            .enemy_board
            .slots
            .iter()
            .map(|slot| (slot.player_index, slot.role))
            .collect();
        for (index, role) in lanes {
            if let Some(player) = self.enemies.get_mut(index) {
                player.refresh_stamps(now_epoch_ms, role);
            }
        }
    }

    pub fn recount(&mut self) {
        let players = self.allies.iter().chain(self.enemies.iter());
        self.loaded = players.filter(|player| player.resolved()).count() as u32;
        self.incomplete = self
            .allies
            .iter()
            .chain(self.enemies.iter())
            .filter(|player| {
                !player.is_hidden
                    && (player.rank_status == FetchCellStatus::Unavailable
                        || player.history_status == FetchCellStatus::Unavailable
                        || player.mastery_status == FetchCellStatus::Unavailable)
            })
            .count() as u32;
        if self.screen != LiveScreen::Ended && self.screen != LiveScreen::Error {
            self.screen = if self.rate_limit_secs.is_some() || self.incomplete > 0 {
                LiveScreen::Partial
            } else if self.loaded >= self.expected {
                LiveScreen::Loaded
            } else {
                LiveScreen::Loading
            };
        }
    }

    pub fn record_label(last_10: &[bool]) -> String {
        let wins = last_10.iter().filter(|win| **win).count();
        let losses = last_10.len() - wins;
        format!("{wins}W {losses}L")
    }
}

pub struct RoleReadout {
    pub headline: String,
    pub off_role: bool,
    pub detail: String,
}

pub fn role_readout(player: &LiveParticipant, lane: Role) -> Option<RoleReadout> {
    if player.history_status != FetchCellStatus::Ready || player.role_shares.is_empty() {
        return None;
    }
    let current = share_of(&player.role_shares, lane);
    let mut best_role = lane;
    let mut best_share = -1.0f32;
    for share in &player.role_shares {
        if share.share > best_share {
            best_share = share.share;
            best_role = share.role;
        }
    }
    let off_role = best_role != lane;
    let headline = if off_role {
        "Off-role".to_string()
    } else {
        "Main".to_string()
    };
    let detail = if off_role {
        format!(
            "{}% {}",
            (best_share * 100.0).round() as u32,
            lane_label(best_role)
        )
    } else {
        format!("{}% of games", (current * 100.0).round() as u32)
    };
    Some(RoleReadout {
        headline,
        off_role,
        detail,
    })
}

fn pad_side(players: &mut Vec<LiveParticipant>, team: TeamSide) {
    while players.len() < 5 {
        players.push(LiveParticipant::skeleton(team));
    }
}

fn lane_inputs(players: &[LiveParticipant]) -> Vec<LanePlayerInput> {
    players
        .iter()
        .take(5)
        .map(|player| LanePlayerInput {
            champion_id: player.champion_id,
            champion_name: player.champion_name.clone(),
            spells: player.spells,
            role_shares: player.role_shares.clone(),
        })
        .collect()
}

fn off_role_stamp(facts: &StampFacts) -> Option<HankoStamp> {
    if !is_lane(facts.current_lane) || facts.role_shares.is_empty() {
        return None;
    }
    let current = share_of(&facts.role_shares, facts.current_lane);
    let max_share = facts
        .role_shares
        .iter()
        .map(|share| share.share)
        .fold(0.0f32, f32::max);
    if max_share <= 0.0 {
        return None;
    }
    let is_most = current + 0.000_1 >= max_share;
    if is_most || current > 0.35 {
        return None;
    }
    let pct = (current * 100.0).round() as u32;
    Some(HankoStamp {
        kanji: "外",
        label: "Off-role".to_string(),
        tone: HankoTone::Warning,
        tooltip: format!(
            "{} is {pct}% of recent ranked games",
            lane_label(facts.current_lane)
        ),
    })
}

fn streak_stamp(last_10: &[bool]) -> Option<HankoStamp> {
    let newest = *last_10.last()?;
    let mut count = 0usize;
    for win in last_10.iter().rev() {
        if *win != newest {
            break;
        }
        count += 1;
    }
    if count < 3 {
        return None;
    }
    if newest {
        Some(HankoStamp {
            kanji: "連",
            label: format!("{count}W streak"),
            tone: HankoTone::Positive,
            tooltip: format!("Won the last {count} ranked games"),
        })
    } else {
        Some(HankoStamp {
            kanji: "連",
            label: format!("{count}L streak"),
            tone: HankoTone::Danger,
            tooltip: format!("Lost the last {count} ranked games"),
        })
    }
}

fn inference_basis(champion: &str, shares: &[RoleShare]) -> String {
    let mut ordered = shares.to_vec();
    ordered.sort_by(|left, right| {
        right
            .share
            .partial_cmp(&left.share)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let Some(top) = ordered.first() else {
        return format!("Inferred: no recent ranked roles for {champion}.");
    };
    let top_pct = (top.share * 100.0).round() as u32;
    if let Some(second) = ordered.get(1).filter(|share| share.share > 0.0) {
        let second_pct = (second.share * 100.0).round() as u32;
        format!(
            "Inferred: {champion} plays {} in {top_pct}% of recent games; {} in {second_pct}%.",
            lane_spoken(top.role),
            lane_spoken(second.role)
        )
    } else {
        format!(
            "Inferred: {champion} plays {} in {top_pct}% of recent games.",
            lane_spoken(top.role)
        )
    }
}

fn champion_meta_missing(champion_id: u32, meta: Option<&DraftMetaTable>) -> bool {
    let Some(meta) = meta else {
        return true;
    };
    !meta.lanes.iter().any(|row| {
        row.champion_id == champion_id && is_lane(row.role) && as_share(row.role_rate) > 0.0
    })
}

fn champion_role_share(champion_id: u32, role: Role, meta: Option<&DraftMetaTable>) -> f32 {
    let Some(meta) = meta else {
        return 0.0;
    };
    meta.lookup(champion_id, role)
        .map(|row| as_share(row.role_rate))
        .unwrap_or(0.0)
}

fn as_share(value: f32) -> f32 {
    if (1.0..=100.0).contains(&value) && value > 1.0 {
        value / 100.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn share_of(shares: &[RoleShare], role: Role) -> f32 {
    shares
        .iter()
        .find(|share| share.role == role)
        .map(|share| as_share(share.share))
        .unwrap_or(0.0)
}

fn assignment_score(scores: &[[f32; 5]; 5], perm: &[usize; 5]) -> f32 {
    let mut total = 0.0;
    for (lane, player) in perm.iter().enumerate() {
        total += scores[*player][lane];
    }
    total
}

fn permutations() -> Vec<[usize; 5]> {
    let mut current = [0usize, 1, 2, 3, 4];
    let mut out = Vec::with_capacity(120);
    permute_rec(&mut current, 0, &mut out);
    out
}

fn permute_rec(current: &mut [usize; 5], start: usize, out: &mut Vec<[usize; 5]>) {
    if start == 5 {
        out.push(*current);
        return;
    }
    for index in start..5 {
        current.swap(start, index);
        permute_rec(current, start + 1, out);
        current.swap(start, index);
    }
}

fn fallback_board(count: usize) -> LaneBoard {
    let slots = Role::LANES
        .into_iter()
        .enumerate()
        .map(|(index, role)| LaneSlot {
            role,
            player_index: index.min(count.saturating_sub(1)),
            inferred: true,
            fixed: false,
            confidence: LaneConfidence::Low,
            basis: "Not enough players to infer lanes.".to_string(),
            meta_missing: true,
        })
        .collect::<Vec<_>>();
    LaneBoard {
        slots: slots.try_into().unwrap_or_else(|_| {
            std::array::from_fn(|index| LaneSlot {
                role: Role::LANES[index],
                player_index: 0,
                inferred: true,
                fixed: false,
                confidence: LaneConfidence::Low,
                basis: String::new(),
                meta_missing: true,
            })
        }),
    }
}

fn lanes_unique(roles: &[Role]) -> bool {
    Role::LANES.iter().all(|lane| roles.contains(lane))
}

fn lane_index(role: Role) -> Option<usize> {
    Role::LANES.iter().position(|lane| *lane == role)
}

fn title_word(upper: &str) -> String {
    let mut chars = upper.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            first.to_uppercase().collect::<String>() + &chars.as_str().to_ascii_lowercase()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChampionInfo, LaneMetaChampion};

    fn share(role: Role, value: f32) -> RoleShare {
        RoleShare { role, share: value }
    }

    fn player(name: &str, spells: [u32; 2], shares: Vec<RoleShare>) -> LanePlayerInput {
        LanePlayerInput {
            champion_id: name.len() as u32,
            champion_name: name.to_string(),
            spells,
            role_shares: shares,
        }
    }

    fn meta_row(id: u32, role: Role, rate: f32) -> LaneMetaChampion {
        LaneMetaChampion {
            champion_id: id,
            champion_name: id.to_string(),
            role,
            win_rate: 0.5,
            pick_rate: 0.1,
            ban_rate: 0.1,
            role_rate: rate,
            kda: 2.0,
            play: 100,
            wins: 50,
            tier: 1,
            rank: 1,
            is_rip: false,
        }
    }

    fn facts_base() -> StampFacts {
        StampFacts {
            hidden: false,
            ranked_games: 20,
            games_on_champion: 4,
            mastery_level: Some(4),
            mastery_points: Some(20_000),
            mastery_known: true,
            current_lane: Role::Mid,
            role_shares: vec![share(Role::Mid, 0.8)],
            last_10: vec![true, false, true, false, true],
            newest_epoch_ms: Some(1_700_000_000_000),
            now_epoch_ms: 1_700_000_000_000,
            champion_name: "Ahri".into(),
        }
    }

    #[test]
    fn smite_locks_jungle_and_blocks_everyone_else() {
        let players = vec![
            player("Top", [4, 12], vec![share(Role::Top, 1.0)]),
            player("Mid", [4, 14], vec![share(Role::Mid, 1.0)]),
            player("SmiteMid", [4, 11], vec![share(Role::Mid, 1.0)]),
            player("Bot", [4, 7], vec![share(Role::Adc, 1.0)]),
            player("Sup", [4, 3], vec![share(Role::Support, 1.0)]),
        ];
        let board = infer_lanes(&players, None);
        let jungle = board.slot(Role::Jungle).unwrap();
        assert_eq!(jungle.player_index, 2);
        assert_eq!(jungle.confidence, LaneConfidence::Medium);
        assert!(jungle.basis.contains("SmiteMid") || jungle.inferred);
        assert!(
            board
                .slots
                .iter()
                .filter(|slot| slot.player_index == 2)
                .count()
                == 1
        );
    }

    #[test]
    fn clear_roles_pick_the_obvious_permutation() {
        let mut players = Vec::new();
        let mut lanes = Vec::new();
        for (index, role) in Role::LANES.into_iter().enumerate() {
            let spells = if role == Role::Jungle {
                [11, 4]
            } else {
                [4, 12]
            };
            players.push(LanePlayerInput {
                champion_id: 100 + index as u32,
                champion_name: lane_label(role).to_string(),
                spells,
                role_shares: vec![share(role, 1.0)],
            });
            lanes.push(meta_row(100 + index as u32, role, 0.9));
        }
        let meta = DraftMetaTable {
            patch: "16.24".into(),
            updated_at_epoch: 0,
            lanes,
        };
        let board = infer_lanes(&players, Some(&meta));
        for (index, role) in Role::LANES.into_iter().enumerate() {
            let slot = board.slot(role).unwrap();
            assert_eq!(slot.player_index, index, "{role:?}");
            assert_eq!(slot.confidence, LaneConfidence::High);
        }
    }

    #[test]
    fn missing_meta_caps_confidence_at_medium() {
        let players = Role::LANES
            .into_iter()
            .map(|role| {
                let spells = if role == Role::Jungle {
                    [11, 4]
                } else {
                    [4, 12]
                };
                player(lane_label(role), spells, vec![share(role, 1.0)])
            })
            .collect::<Vec<_>>();
        let board = infer_lanes(&players, None);
        assert!(
            board
                .slots
                .iter()
                .all(|slot| slot.confidence != LaneConfidence::High)
        );
        assert!(board.slots.iter().all(|slot| slot.meta_missing));
    }

    #[test]
    fn ally_hints_win_and_a_missing_cache_infers() {
        let players = Role::LANES
            .into_iter()
            .enumerate()
            .map(|(index, role)| LanePlayerInput {
                champion_id: 10 + index as u32,
                champion_name: lane_label(role).into(),
                spells: [4, 12],
                role_shares: vec![share(role, 1.0)],
            })
            .collect::<Vec<_>>();
        let hints: Vec<AllyLaneHint> = players
            .iter()
            .enumerate()
            .map(|(index, player)| AllyLaneHint {
                champion_id: player.champion_id,
                cell_id: index as i64,
                role: Role::LANES[index],
            })
            .collect();
        let board = assign_ally_lanes(&players, &hints).unwrap();
        assert!(board.slots.iter().all(|slot| !slot.inferred));
        assert!(assign_ally_lanes(&players, &[]).is_none());
    }

    #[test]
    fn manual_swap_sticks_and_lcd_does_not_overwrite_it() {
        let players = Role::LANES
            .into_iter()
            .map(|role| player(lane_label(role), [4, 12], vec![share(role, 1.0)]))
            .collect::<Vec<_>>();
        let mut board = infer_lanes(&players, None);
        let baseline = board.clone();
        let positions: Vec<(usize, Role)> = Role::LANES.into_iter().enumerate().collect();
        confirm_lanes_from_positions(&mut board, &positions);
        assert!(!board.slot(Role::Top).unwrap().inferred);
        assert!(board.swap_roles(Role::Mid, Role::Adc));
        assert!(board.slot(Role::Mid).unwrap().fixed);
        assert!(board.slot(Role::Adc).unwrap().fixed);
        let swapped_mid = board.slot(Role::Mid).unwrap().player_index;
        confirm_lanes_from_positions(&mut board, &positions);
        assert_eq!(board.slot(Role::Mid).unwrap().player_index, swapped_mid);
        assert!(!board.nudge(Role::Top, -1));
        assert!(board.nudge(Role::Support, -1));
        board.reset_from(&baseline);
        assert!(!board.slots.iter().any(|slot| slot.fixed));
    }

    #[test]
    fn stamps_keep_two_highest_priority_facts() {
        let mut facts = facts_base();
        facts.games_on_champion = 0;
        facts.mastery_points = Some(100);
        facts.mastery_level = Some(7);
        facts.current_lane = Role::Adc;
        facts.role_shares = vec![share(Role::Mid, 0.7), share(Role::Adc, 0.2)];
        facts.last_10 = vec![true, true, true, true];
        let stamps = derive_live_stamps(&facts);
        assert_eq!(stamps.len(), 2);
        assert_eq!(stamps[0].kanji, "初");
        assert_eq!(stamps[1].kanji, "外");
        assert!(stamps.iter().all(|stamp| {
            !stamp.label.contains("Hot Streak")
                && !stamp.label.contains("OTP")
                && !stamp.label.contains("High CS")
        }));
    }

    #[test]
    fn short_history_only_allows_first_time_and_returning() {
        let mut facts = facts_base();
        facts.ranked_games = 3;
        facts.games_on_champion = 3;
        facts.mastery_level = Some(7);
        facts.last_10 = vec![false, false, false];
        facts.newest_epoch_ms = Some(1_000);
        facts.now_epoch_ms = 1_000 + RETURNING_MS + 1;
        facts.current_lane = Role::Top;
        facts.role_shares = vec![share(Role::Mid, 0.9)];
        let stamps = derive_live_stamps(&facts);
        assert_eq!(stamps.len(), 1);
        assert_eq!(stamps[0].kanji, "帰");

        facts.games_on_champion = 0;
        facts.mastery_known = false;
        facts.mastery_points = None;
        facts.mastery_level = None;
        let stamps = derive_live_stamps(&facts);
        assert_eq!(stamps[0].kanji, "初");
        assert_eq!(stamps[1].kanji, "帰");
    }

    #[test]
    fn hidden_players_and_mastery_edges() {
        let mut facts = facts_base();
        facts.hidden = true;
        assert!(derive_live_stamps(&facts).is_empty());
        facts.hidden = false;
        facts.games_on_champion = 0;
        facts.mastery_points = Some(50_000);
        facts.mastery_level = Some(5);
        assert!(derive_live_stamps(&facts).is_empty());
        facts.mastery_level = Some(6);
        facts.ranked_games = 20;
        let stamps = derive_live_stamps(&facts);
        assert_eq!(stamps[0].label, "Mastery 6");
    }

    #[test]
    fn off_role_respects_the_35_percent_line() {
        let mut facts = facts_base();
        facts.current_lane = Role::Adc;
        facts.role_shares = vec![share(Role::Mid, 0.40), share(Role::Adc, 0.35)];
        assert_eq!(derive_live_stamps(&facts)[0].kanji, "外");
        facts.role_shares = vec![share(Role::Mid, 0.40), share(Role::Adc, 0.36)];
        assert!(derive_live_stamps(&facts).is_empty());
        facts.role_shares = vec![share(Role::Adc, 0.30), share(Role::Mid, 0.20)];
        assert!(derive_live_stamps(&facts).is_empty());
    }

    #[test]
    fn one_trick_needs_eight_games_and_sixty_percent() {
        let mut facts = facts_base();
        facts.games_on_champion = 8;
        facts.ranked_games = 12;
        let stamps = derive_live_stamps(&facts);
        assert_eq!(stamps[0].kanji, "一");
        assert!(stamps[0].tooltip.contains("8 of 12"));
        facts.games_on_champion = 7;
        assert!(derive_live_stamps(&facts).is_empty());
    }

    #[test]
    fn damage_split_and_average_rank_are_finite() {
        let catalog = ChampionCatalog::from_entries(vec![
            ChampionInfo::new(1, "A", "A").with_info(8, 2, 2, 1),
            ChampionInfo::new(2, "B", "B").with_info(2, 2, 8, 1),
        ]);
        let (ad, ap) = compute_team_damage_split(&[1, 2, 99], &catalog);
        assert!((ad - 0.5).abs() < 0.001);
        assert!((ap - 0.5).abs() < 0.001);
        assert_eq!(compute_team_damage_split(&[], &catalog), (0.5, 0.5));
        assert!(compute_team_avg_rank(&[]).is_none());
        let emerald = RankedEntry {
            queue: QueueType::RankedSolo,
            tier: "EMERALD".into(),
            division: "III".into(),
            lp: 0,
            wins: 54,
            losses: 46,
        };
        let avg = compute_team_avg_rank(&[emerald.clone(), emerald.clone(), emerald]).unwrap();
        assert_eq!(avg.label, "Emerald III");
        assert!(compute_team_season_wr(&[]).is_none());
    }

    #[test]
    fn column_budgets_fit_the_qa_widths() {
        let windows = [
            (1020.0, LiveLayoutTier::Compact),
            (1132.0, LiveLayoutTier::Medium),
            (1280.0, LiveLayoutTier::Medium),
            (1332.0, LiveLayoutTier::Full),
            (1440.0, LiveLayoutTier::Full),
            (1920.0, LiveLayoutTier::Full),
        ];
        for (window, tier) in windows {
            let content = live_content_width(window);
            let layout = live_column_layout(content);
            assert_eq!(layout.tier, tier, "window {window} content {content}");
            assert!(
                live_layout_fits(&layout),
                "window {window} content {content} half {} champ {} role {} last10 {} identity {}",
                layout.half_w,
                layout.champ_col,
                layout.role_col,
                layout.last10_col,
                layout.identity_min
            );
            assert!((layout.half_w * 2.0 + layout.spine_w - content).abs() < 0.6);
            assert!(
                layout.identity_min >= 112.0,
                "window {window} identity {}",
                layout.identity_min
            );
            if layout.show_last10 {
                assert!(
                    layout.last10_col >= 68.0,
                    "window {window} last10 {}",
                    layout.last10_col
                );
            }
        }

        let full = live_column_layout(live_content_width(1440.0));
        assert_eq!(full.grip_w, 18.0);
        assert_eq!(full.champ_col, 108.0);
        assert_eq!(full.role_col, 84.0);
        assert_eq!(full.last10_col, 74.0);
        assert_eq!(full.identity_min, 140.0);
        assert!(full.show_mastery_chip);
        assert!(full.show_last10);
        assert!(!full.compact_champ);
        assert_eq!(full.max_stamps, 2);
        assert!(!full.short_rank);
        assert!(!full.short_role);
        assert!(full.show_tag);

        let wide = live_column_layout(live_content_width(1920.0));
        assert_eq!(wide.tier, LiveLayoutTier::Full);
        assert_eq!(wide.champ_col, 108.0);
        assert_eq!(wide.role_col, 84.0);
        assert_eq!(wide.last10_col, 74.0);
        assert_eq!(wide.identity_min, 140.0);
        assert_eq!(wide.max_stamps, 2);
        assert!(wide.show_tag);

        let medium = live_column_layout(live_content_width(1280.0));
        assert_eq!(medium.grip_w, 16.0);
        assert_eq!(medium.champ_col, 84.0);
        assert_eq!(medium.role_col, 54.0);
        assert_eq!(medium.last10_col, 70.0);
        assert_eq!(medium.identity_min, 120.0);
        assert!(!medium.show_mastery_chip);
        assert!(medium.show_last10);
        assert!(medium.compact_champ);
        assert_eq!(medium.max_stamps, 1);
        assert!(medium.short_rank);
        assert!(medium.short_role);
        assert!(medium.show_tag);

        let compact = live_column_layout(live_content_width(1020.0));
        assert_eq!(compact.grip_w, 14.0);
        assert_eq!(compact.champ_col, 74.0);
        assert_eq!(compact.role_col, 48.0);
        assert_eq!(compact.last10_col, 0.0);
        assert_eq!(compact.identity_min, 112.0);
        assert!(!compact.show_mastery_chip);
        assert!(!compact.show_last10);
        assert!(compact.compact_champ);
        assert_eq!(compact.max_stamps, 1);
        assert!(compact.short_rank);
        assert!(compact.short_role);
        assert!(!compact.show_tag);

        let full_floor = live_column_layout(1100.0);
        assert_eq!(full_floor.tier, LiveLayoutTier::Full);
        assert_eq!(full_floor.grip_w, 18.0);
        assert_eq!(full_floor.champ_col, 108.0);
        assert_eq!(full_floor.role_col, 84.0);
        assert_eq!(full_floor.last10_col, 74.0);
        assert!(full_floor.identity_min >= 112.0 && full_floor.identity_min < 140.0);
        assert!(live_layout_fits(&full_floor));

        let medium_floor = live_column_layout(900.0);
        assert_eq!(medium_floor.tier, LiveLayoutTier::Medium);
        assert!(medium_floor.show_last10);
        assert!(medium_floor.last10_col >= 68.0);
        assert!(medium_floor.identity_min >= 112.0);
        assert!(live_layout_fits(&medium_floor));

        assert_eq!(live_column_layout(1208.0).tier, LiveLayoutTier::Full);
        assert_eq!(live_column_layout(1048.0).tier, LiveLayoutTier::Medium);
        assert_eq!(live_column_layout(788.0).tier, LiveLayoutTier::Compact);
        assert!(!live_column_layout(788.0).show_last10);

        let mut tight = live_column_layout(788.0);
        tight.half_w = 344.0;
        assert!(live_layout_fits(&tight));
        tight.show_last10 = true;
        assert!(!live_layout_fits(&tight));
    }

    #[test]
    fn compact_rank_formats_letter_division_and_lp() {
        assert_eq!(format_compact_rank("EMERALD", "II", 42), "E II · 42 LP");
        assert_eq!(
            format_compact_rank("  emerald ", " II ", 42),
            "E II · 42 LP"
        );
        assert_eq!(format_compact_rank("MASTER", "", 120), "M · 120 LP");
        assert_eq!(format_compact_rank("MASTER", "I", 120), "M · 120 LP");
        assert_eq!(format_compact_rank("GRANDMASTER", "", 12), "GM · 12 LP");
        assert_eq!(format_compact_rank("CHALLENGER", "I", 400), "C · 400 LP");
        assert_eq!(format_compact_rank("IRON", "IV", 0), "I IV · 0 LP");
        assert_eq!(format_compact_rank("DIAMOND", "", 50), "D · 50 LP");
        assert_eq!(format_compact_rank("UNRANKED", "", 0), "—");
        assert_eq!(format_compact_rank("", "II", 10), "—");
        assert_eq!(format_compact_rank("bronze", "iii", 7), "B iii · 7 LP");
    }

    #[test]
    fn ranked_window_skips_remakes_and_counts_roles() {
        let mut rows = Vec::new();
        for index in 0..6 {
            rows.push(RankedGameRow {
                champion_id: if index < 4 { 7 } else { 8 },
                role: if index == 5 { Role::Top } else { Role::Mid },
                win: index < 3,
                remake: index == 1,
                kills: 3,
                deaths: 1,
                assists: 2,
                cs: 200,
                duration_secs: 1800,
                kill_participation: 60.0,
                creation_epoch_ms: 1_000 + index as i64,
            });
        }
        let window = summarize_ranked_window(7, &rows);
        assert_eq!(window.ranked_games, 5);
        assert_eq!(window.games_on_champion, 3);
        assert_eq!(window.last_10.len(), 5);
        assert!(window.last_10.first().copied().unwrap_or(false));
        assert!(!window.last_10.last().copied().unwrap_or(true));
        let mid = share_of(&window.role_shares, Role::Mid);
        assert!(mid > 0.7);
    }

    #[test]
    fn clock_and_short_rank_format() {
        assert_eq!(format_game_clock(754), "12:34");
        assert_eq!(format_short_rank("EMERALD", "II", 42), "E II 42");
        assert_eq!(format_mastery_points(188_000), "188k");
        assert_eq!(queue_live_label(QueueType::RankedSolo), "Ranked Solo/Duo");
    }

    fn ranked(tier: &str, division: &str, lp: i32) -> RankedEntry {
        RankedEntry {
            queue: QueueType::RankedSolo,
            tier: tier.into(),
            division: division.into(),
            lp,
            wins: 10,
            losses: 10,
        }
    }

    #[test]
    fn average_rank_round_trips_platinum_emerald_and_master() {
        let average = |entry: RankedEntry| {
            compute_team_avg_rank(&[
                entry.clone(),
                entry.clone(),
                entry.clone(),
                entry.clone(),
                entry,
            ])
            .unwrap()
        };
        assert_eq!(average(ranked("PLATINUM", "I", 0)).label, "Platinum I");
        assert_eq!(average(ranked("EMERALD", "II", 0)).label, "Emerald II");
        assert_eq!(average(ranked("MASTER", "", 80)).label, "Master");
        assert_eq!(average(ranked("GRANDMASTER", "", 12)).label, "Grandmaster");
        assert_eq!(average(ranked("CHALLENGER", "", 400)).label, "Challenger");
        assert_eq!(live_rank_elo("EMERALD", "II", 0), 2200);
        assert_eq!(rank_from_elo_score(1900).label, "Platinum I");
    }

    #[test]
    fn profile_puuid_is_used_only_for_the_same_summoner() {
        let local = RiotId::new("Night", "YUM", Region::Euw1);
        let other = RiotId::new("Other", "EUW", Region::Euw1);
        assert_eq!(
            matching_profile_puuid(&local, &local, "local-puuid").as_deref(),
            Some("local-puuid")
        );
        assert!(matching_profile_puuid(&local, &other, "other-puuid").is_none());
        assert!(matching_profile_puuid(&local, &local, "  ").is_none());
    }

    fn scout_game() -> SpectatorGame {
        let mut participants = Vec::new();
        for index in 0..5 {
            participants.push(SpectatorParticipant {
                puuid: format!("ally-{index}"),
                riot_id: RiotId::new(format!("A{index}"), "EUW", Region::Euw1),
                champion_id: 10 + index,
                champion_name: format!("A{index}"),
                team: TeamSide::Order,
                spells: if index == 1 { [11, 4] } else { [4, 12] },
                keystone_id: 0,
                sub_style_id: 0,
                is_hidden: false,
            });
        }
        for index in 0..5 {
            participants.push(SpectatorParticipant {
                puuid: format!("enemy-{index}"),
                riot_id: RiotId::new(format!("E{index}"), "EUW", Region::Euw1),
                champion_id: 20 + index,
                champion_name: format!("E{index}"),
                team: TeamSide::Chaos,
                spells: if index == 1 { [11, 4] } else { [4, 12] },
                keystone_id: 0,
                sub_style_id: 0,
                is_hidden: false,
            });
        }
        SpectatorGame {
            game_id: 99,
            region: Region::Euw1,
            queue: QueueType::RankedSolo,
            game_length_secs: 30,
            participants,
        }
    }

    #[test]
    fn same_game_refresh_keeps_a_fixed_enemy_pairing() {
        let game = scout_game();
        let mut fixed = LiveRoster::from_spectator(&game, Some("ally-2"), &[], None);
        let before = fixed.enemies[fixed.enemy_board.slot(Role::Adc).unwrap().player_index]
            .puuid
            .clone();
        assert!(fixed.enemy_board.swap_roles(Role::Mid, Role::Adc));
        let moved = fixed.enemies[fixed.enemy_board.slot(Role::Mid).unwrap().player_index]
            .puuid
            .clone();
        assert_eq!(moved, before);
        let mut refreshed = LiveRoster::from_spectator(&game, Some("ally-2"), &[], None);
        refreshed.preserve_enemy_fixes(&fixed);
        assert!(refreshed.enemy_board.slot(Role::Mid).unwrap().fixed);
        assert_eq!(
            refreshed.enemies[refreshed.enemy_board.slot(Role::Mid).unwrap().player_index].puuid,
            moved
        );
    }

    #[test]
    fn enemy_stamp_follows_the_lane_after_a_swap() {
        let mut player = LiveParticipant::skeleton(TeamSide::Chaos);
        player.champion_name = "Ahri".into();
        player.ranked_games = 20;
        player.games_on_champion = 4;
        player.mastery_known = true;
        player.mastery_level = Some(4);
        player.mastery_points = Some(20_000);
        player.role_shares = vec![RoleShare {
            role: Role::Mid,
            share: 0.8,
        }];
        player.refresh_stamps(0, Role::Mid);
        assert!(player.stamps.iter().all(|stamp| stamp.kanji != "外"));
        player.refresh_stamps(0, Role::Adc);
        assert_eq!(player.stamps.first().map(|stamp| stamp.kanji), Some("外"));
    }
}
