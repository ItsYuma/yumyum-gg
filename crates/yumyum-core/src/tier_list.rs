//! Tier list for the builds page.
//!
//! Grades sit on the cached lane table. `Z` is the prestige cut above `S`
//! (there is no separate S+ / OP grade), then `A` through `D`. Rates on each
//! entry are fractions in `[0, 1]`. Region, rank, and queue live on the filter
//! so the caller can pick which table to pass in.

use std::cmp::Ordering;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::{
    DraftMetaTable, LaneMetaChampion, QueueType, RankBucket, Role, compute_meta_tier,
    empirical_bayes_rate,
};

const RATE_PRIOR_GAMES: f32 = 40.0;
const OFF_META_ROLE_RATE: f32 = 0.08;
const OFF_META_PICK_RATE: f32 = 0.012;
const Z_TOP_RANK: u32 = 3;
const Z_WIN_RATE: f32 = 0.512;
const Z_POWER: f32 = 1.25;
const TREND_PATCHES: usize = 3;

/// Prestige grade for a lane row. `Z` is highest and `D` is lowest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TierGrade {
    Z,
    S,
    A,
    B,
    C,
    D,
}

impl TierGrade {
    pub const ALL: [Self; 6] = [Self::Z, Self::S, Self::A, Self::B, Self::C, Self::D];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Z => "S+",
            Self::S => "S",
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
        }
    }

    /// `0` for [`TierGrade::Z`] through `5` for [`TierGrade::D`].
    pub const fn rank_order(self) -> u8 {
        match self {
            Self::Z => 0,
            Self::S => 1,
            Self::A => 2,
            Self::B => 3,
            Self::C => 4,
            Self::D => 5,
        }
    }

    /// Maps core draft tier labels (`"OP"`, `"S"`, `"A"`, `"B"`, `"C"`, `"D"`) to a [`TierGrade`].
    /// `"OP"` (and `"S+"` / `"Z"`) map to [`TierGrade::Z`] (the S+ badge).
    pub fn from_draft_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_uppercase().as_str() {
            "OP" | "S+" | "Z" => Some(Self::Z),
            "S" => Some(Self::S),
            "A" => Some(Self::A),
            "B" => Some(Self::B),
            "C" => Some(Self::C),
            "D" => Some(Self::D),
            _ => None,
        }
    }
}

/// Region slice the builds page asks the meta cache for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TierListRegion {
    #[default]
    World,
    Kr,
    Euw,
    Na,
    Eune,
    Br,
    Jp,
    Oce,
}

impl TierListRegion {
    pub const ALL: [Self; 8] = [
        Self::World,
        Self::Kr,
        Self::Euw,
        Self::Na,
        Self::Eune,
        Self::Br,
        Self::Jp,
        Self::Oce,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::World => "World",
            Self::Kr => "Korea",
            Self::Euw => "Europe West",
            Self::Na => "North America",
            Self::Eune => "Europe Nordic & East",
            Self::Br => "Brazil",
            Self::Jp => "Japan",
            Self::Oce => "Oceania",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::World => "World",
            Self::Kr => "KR",
            Self::Euw => "EUW",
            Self::Na => "NA",
            Self::Eune => "EUNE",
            Self::Br => "BR",
            Self::Jp => "JP",
            Self::Oce => "OCE",
        }
    }

    /// OP.GG region slug. [`TierListRegion::World`] omits the argument.
    pub const fn opgg_region(self) -> Option<&'static str> {
        match self {
            Self::World => None,
            Self::Kr => Some("kr"),
            Self::Euw => Some("euw"),
            Self::Na => Some("na"),
            Self::Eune => Some("eune"),
            Self::Br => Some("br"),
            Self::Jp => Some("jp"),
            Self::Oce => Some("oce"),
        }
    }

    pub const fn api_slug(self) -> &'static str {
        match self {
            Self::World => "world",
            Self::Kr => "kr",
            Self::Euw => "euw",
            Self::Na => "na",
            Self::Eune => "eune",
            Self::Br => "br",
            Self::Jp => "jp",
            Self::Oce => "oce",
        }
    }
}

/// Column the tier list is ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TierListSort {
    #[default]
    Tier,
    Champion,
    WinRate,
    PickRate,
    BanRate,
    Presence,
    Kda,
    Games,
    Trend,
}

/// Builds-page controls.
///
/// `role`, `tier`, `off_meta`, and `search` narrow rows. `region`, `rank_bucket`,
/// and `queue` record which cached table the caller should load.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TierListFilter {
    pub role: Role,
    pub rank_bucket: RankBucket,
    pub region: TierListRegion,
    pub queue: QueueType,
    pub tier: Option<TierGrade>,
    pub off_meta: bool,
    pub search: String,
    pub sort: TierListSort,
    pub sort_asc: bool,
}

impl Default for TierListFilter {
    fn default() -> Self {
        Self {
            role: Role::All,
            rank_bucket: RankBucket::EmeraldPlus,
            region: TierListRegion::World,
            queue: QueueType::RankedSolo,
            tier: None,
            off_meta: false,
            search: String::new(),
            sort: TierListSort::Tier,
            sort_asc: false,
        }
    }
}

/// One patch on a champion's recent win, pick, and ban curve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchTrendPoint {
    pub patch: String,
    pub win_rate: f32,
    pub pick_rate: f32,
    pub ban_rate: f32,
    pub games: u32,
}

/// One graded row in the tier list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TierListEntry {
    pub rank_in_list: usize,
    pub champion_id: u32,
    pub champion_name: String,
    pub role: Role,
    pub grade: TierGrade,
    pub power_score: f32,
    pub win_rate: f32,
    pub pick_rate: f32,
    pub ban_rate: f32,
    pub presence: f32,
    pub role_rate: f32,
    pub kda: f32,
    pub play: u32,
    pub wins: u32,
    pub is_off_meta: bool,
    /// Oldest patch first, at most three points.
    pub trend: Vec<PatchTrendPoint>,
    /// Percentage-point win-rate change from the previous patch to the latest.
    pub win_rate_delta_pp: Option<f32>,
}

/// Unweighted means for the champions in one lane.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LaneAverages {
    pub win_rate: f32,
    pub pick_rate: f32,
    pub ban_rate: f32,
    pub kda: f32,
    pub avg_games: f32,
    pub champion_count: usize,
}

impl Default for LaneAverages {
    fn default() -> Self {
        Self {
            win_rate: 0.0,
            pick_rate: 0.0,
            ban_rate: 0.0,
            kda: 0.0,
            avg_games: 0.0,
            champion_count: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct LaneSpread {
    mean_wr: f32,
    std_wr: f32,
    mean_pr: f32,
    std_pr: f32,
}

impl LaneSpread {
    fn from_rows(rows: &[&LaneMetaChampion]) -> Self {
        let win_rates: Vec<f32> = rows.iter().map(|row| unit_rate(row.win_rate)).collect();
        let pick_rates: Vec<f32> = rows.iter().map(|row| unit_rate(row.pick_rate)).collect();
        let (mean_wr, std_wr) = mean_std(&win_rates);
        let (mean_pr, std_pr) = mean_std(&pick_rates);
        Self {
            mean_wr,
            std_wr,
            mean_pr,
            std_pr,
        }
    }
}

/// Grades, filters, and sorts `current` into a tier list.
///
/// `history` is oldest first. A table whose patch matches `current` is dropped
/// so the live row is the newest point, then at most the last three patches are
/// kept. Lane means used for [`compute_meta_tier`] include every row in that
/// role, including rows the filter later hides.
pub fn build_tier_list(
    current: &DraftMetaTable,
    history: &[DraftMetaTable],
    filter: &TierListFilter,
) -> Vec<TierListEntry> {
    let spreads = lane_spreads(&current.lanes);
    let window = trend_window(current, history);
    let needle = filter.search.to_lowercase();
    let mut entries = Vec::new();

    for row in &current.lanes {
        if !role_included(filter.role, row.role) {
            continue;
        }
        let spread = spreads
            .get(&row.role)
            .copied()
            .unwrap_or_else(|| LaneSpread::from_rows(&[]));
        let power_score = row_power(row, spread);
        let grade = classify_grade(row, power_score);
        let is_off_meta = row_is_off_meta(row);
        if !filter.off_meta && is_off_meta {
            continue;
        }
        if filter.tier.is_some_and(|wanted| wanted != grade) {
            continue;
        }
        if !needle.is_empty() && !row.champion_name.to_lowercase().contains(&needle) {
            continue;
        }
        let (win_rate, pick_rate, ban_rate) = rates_of(row);
        let (trend, win_rate_delta_pp) = trend_points(row, &current.patch, &window);
        entries.push(TierListEntry {
            rank_in_list: 0,
            champion_id: row.champion_id,
            champion_name: row.champion_name.clone(),
            role: row.role,
            grade,
            power_score,
            win_rate,
            pick_rate,
            ban_rate,
            presence: (pick_rate + ban_rate).clamp(0.0, 1.0),
            role_rate: unit_rate(row.role_rate),
            kda: finite_or_zero(row.kda),
            play: row.play,
            wins: row.wins,
            is_off_meta,
            trend,
            win_rate_delta_pp,
        });
    }

    sort_entries(&mut entries, filter.sort, filter.sort_asc);
    for (index, entry) in entries.iter_mut().enumerate() {
        entry.rank_in_list = index + 1;
    }
    entries
}

/// Unweighted lane means. [`Role::All`] covers the five lanes.
pub fn lane_averages(table: &DraftMetaTable, role: Role) -> LaneAverages {
    let rows: Vec<&LaneMetaChampion> = table
        .lanes
        .iter()
        .filter(|row| role_included(role, row.role))
        .collect();
    if rows.is_empty() {
        return LaneAverages::default();
    }
    let count = rows.len() as f32;
    LaneAverages {
        win_rate: rows.iter().map(|row| unit_rate(row.win_rate)).sum::<f32>() / count,
        pick_rate: rows.iter().map(|row| unit_rate(row.pick_rate)).sum::<f32>() / count,
        ban_rate: rows.iter().map(|row| unit_rate(row.ban_rate)).sum::<f32>() / count,
        kda: rows.iter().map(|row| finite_or_zero(row.kda)).sum::<f32>() / count,
        avg_games: rows.iter().map(|row| row.play as f32).sum::<f32>() / count,
        champion_count: rows.len(),
    }
}

/// Roles a champion appears in, highest play count first.
///
/// Each item is `(role, role_rate, play)`. Equal play counts break toward the
/// lower U.GG role id.
pub fn champion_roles_in_meta(table: &DraftMetaTable, champion_id: u32) -> Vec<(Role, f32, u32)> {
    let mut rows: Vec<&LaneMetaChampion> = table
        .lanes
        .iter()
        .filter(|row| row.champion_id == champion_id)
        .collect();
    rows.sort_by(|left, right| {
        right
            .play
            .cmp(&left.play)
            .then(left.role.ugg_int().cmp(&right.role.ugg_int()))
    });
    rows.into_iter()
        .map(|row| (row.role, row.role_rate, row.play))
        .collect()
}

fn lane_spreads(lanes: &[LaneMetaChampion]) -> FxHashMap<Role, LaneSpread> {
    let mut grouped: FxHashMap<Role, Vec<&LaneMetaChampion>> = FxHashMap::default();
    for row in lanes {
        grouped.entry(row.role).or_default().push(row);
    }
    grouped
        .into_iter()
        .map(|(role, rows)| (role, LaneSpread::from_rows(&rows)))
        .collect()
}

fn row_power(row: &LaneMetaChampion, spread: LaneSpread) -> f32 {
    let shrunk = empirical_bayes_rate(row.wins, row.play, spread.mean_wr, RATE_PRIOR_GAMES);
    let (power, _) = compute_meta_tier(
        shrunk,
        unit_rate(row.pick_rate),
        unit_rate(row.ban_rate),
        row.play,
        spread.mean_wr,
        spread.std_wr,
        spread.mean_pr,
        spread.std_pr,
    );
    power
}

/// `Z` only promotes OP.GG tier 1. RIP and tier 5+ stay `D` even with a high score.
fn classify_grade(row: &LaneMetaChampion, power_score: f32) -> TierGrade {
    let top_cut = row.rank <= Z_TOP_RANK && row.win_rate >= Z_WIN_RATE;
    if row.is_rip || row.tier >= 5 {
        TierGrade::D
    } else if row.tier == 1 && (top_cut || power_score >= Z_POWER) {
        TierGrade::Z
    } else if row.tier == 1 {
        TierGrade::S
    } else if row.tier == 2 {
        TierGrade::A
    } else if row.tier == 3 {
        TierGrade::B
    } else if row.tier == 4 {
        TierGrade::C
    } else {
        TierGrade::D
    }
}

fn row_is_off_meta(row: &LaneMetaChampion) -> bool {
    row.is_rip
        || (row.role_rate > 0.0 && row.role_rate < OFF_META_ROLE_RATE)
        || row.pick_rate < OFF_META_PICK_RATE
}

fn role_included(filter_role: Role, row_role: Role) -> bool {
    if filter_role == Role::All {
        Role::LANES.contains(&row_role)
    } else {
        row_role == filter_role
    }
}

fn trend_window<'a>(
    current: &'a DraftMetaTable,
    history: &'a [DraftMetaTable],
) -> Vec<&'a DraftMetaTable> {
    let mut tables: Vec<&DraftMetaTable> = history
        .iter()
        .filter(|table| table.patch != current.patch)
        .collect();
    tables.push(current);
    let start = tables.len().saturating_sub(TREND_PATCHES);
    tables.split_off(start)
}

fn trend_points(
    row: &LaneMetaChampion,
    current_patch: &str,
    window: &[&DraftMetaTable],
) -> (Vec<PatchTrendPoint>, Option<f32>) {
    let mut trend = Vec::new();
    for table in window {
        let source = if table.patch == current_patch {
            Some(row)
        } else {
            table.lookup(row.champion_id, row.role)
        };
        if let Some(source) = source {
            let (win_rate, pick_rate, ban_rate) = rates_of(source);
            trend.push(PatchTrendPoint {
                patch: table.patch.clone(),
                win_rate,
                pick_rate,
                ban_rate,
                games: source.play,
            });
        }
    }
    let win_rate_delta_pp = if trend.len() >= 2 {
        let latest = trend[trend.len() - 1].win_rate;
        let previous = trend[trend.len() - 2].win_rate;
        Some((latest - previous) * 100.0)
    } else {
        None
    };
    (trend, win_rate_delta_pp)
}

fn sort_entries(entries: &mut [TierListEntry], sort: TierListSort, sort_asc: bool) {
    entries.sort_by(|left, right| {
        let ordering = match sort {
            TierListSort::Tier => left
                .grade
                .rank_order()
                .cmp(&right.grade.rank_order())
                .then(right.power_score.total_cmp(&left.power_score)),
            TierListSort::Champion => cmp_name(left, right),
            TierListSort::WinRate => right.win_rate.total_cmp(&left.win_rate),
            TierListSort::PickRate => right.pick_rate.total_cmp(&left.pick_rate),
            TierListSort::BanRate => right.ban_rate.total_cmp(&left.ban_rate),
            TierListSort::Presence => right.presence.total_cmp(&left.presence),
            TierListSort::Kda => right.kda.total_cmp(&left.kda),
            TierListSort::Games => right.play.cmp(&left.play),
            TierListSort::Trend => trend_key(right).total_cmp(&trend_key(left)),
        };
        let ordering = ordering
            .then_with(|| cmp_name(left, right))
            .then(left.champion_id.cmp(&right.champion_id))
            .then(left.role.ugg_int().cmp(&right.role.ugg_int()));
        if sort_asc {
            ordering.reverse()
        } else {
            ordering
        }
    });
}

fn trend_key(entry: &TierListEntry) -> f32 {
    entry.win_rate_delta_pp.unwrap_or(0.0)
}

fn cmp_name(left: &TierListEntry, right: &TierListEntry) -> Ordering {
    left.champion_name
        .to_lowercase()
        .cmp(&right.champion_name.to_lowercase())
}

fn rates_of(row: &LaneMetaChampion) -> (f32, f32, f32) {
    (
        unit_rate(row.win_rate),
        unit_rate(row.pick_rate),
        unit_rate(row.ban_rate),
    )
}

fn unit_rate(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn mean_std(values: &[f32]) -> (f32, f32) {
    if values.is_empty() {
        return (0.5, 0.0);
    }
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    if values.len() < 2 {
        return (mean, 0.0);
    }
    let variance = values
        .iter()
        .map(|value| {
            let delta = value - mean;
            delta * delta
        })
        .sum::<f32>()
        / values.len() as f32;
    (mean, variance.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1.0e-3, "{actual} != {expected}");
    }

    fn row(id: u32, name: &str, role: Role) -> LaneMetaChampion {
        LaneMetaChampion {
            champion_id: id,
            champion_name: name.into(),
            role,
            win_rate: 0.51,
            pick_rate: 0.08,
            ban_rate: 0.06,
            role_rate: 0.9,
            kda: 2.5,
            play: 2_000,
            wins: 1_020,
            tier: 3,
            rank: 10,
            is_rip: false,
        }
    }

    fn with_win_rate(mut champion: LaneMetaChampion, win_rate: f32, play: u32) -> LaneMetaChampion {
        champion.win_rate = win_rate;
        champion.play = play;
        champion.wins = (win_rate * play as f32).round() as u32;
        champion
    }

    fn table(patch: &str, lanes: Vec<LaneMetaChampion>) -> DraftMetaTable {
        DraftMetaTable {
            patch: patch.into(),
            updated_at_epoch: 0,
            lanes,
        }
    }

    fn names(entries: &[TierListEntry]) -> Vec<&str> {
        entries
            .iter()
            .map(|entry| entry.champion_name.as_str())
            .collect()
    }

    fn roster() -> DraftMetaTable {
        let mut ahri = with_win_rate(row(103, "Ahri", Role::Mid), 0.55, 4_000);
        ahri.tier = 1;
        ahri.rank = 1;
        ahri.pick_rate = 0.12;
        ahri.ban_rate = 0.08;
        ahri.kda = 3.2;

        let mut camille = with_win_rate(row(164, "Camille", Role::Mid), 0.48, 2_000);
        camille.tier = 1;
        camille.rank = 10;
        camille.pick_rate = 0.04;
        camille.ban_rate = 0.03;
        camille.kda = 2.5;

        let mut zed = with_win_rate(row(238, "Zed", Role::Mid), 0.51, 1_500);
        zed.tier = 2;
        zed.rank = 5;
        zed.pick_rate = 0.06;
        zed.ban_rate = 0.04;
        zed.kda = 3.0;

        let mut bard = with_win_rate(row(432, "Bard", Role::Mid), 0.60, 800);
        bard.tier = 4;
        bard.rank = 20;
        bard.pick_rate = 0.02;
        bard.ban_rate = 0.01;
        bard.kda = 1.5;

        let mut brand = with_win_rate(row(63, "Brand", Role::Jungle), 0.505, 2_000);
        brand.tier = 1;
        brand.rank = 10;
        brand.pick_rate = 0.08;
        brand.ban_rate = 0.06;
        brand.kda = 4.5;

        let mut annie = with_win_rate(row(1, "Annie", Role::Jungle), 0.50, 2_000);
        annie.tier = 1;
        annie.rank = 10;
        annie.pick_rate = 0.08;
        annie.ban_rate = 0.06;
        annie.kda = 2.0;

        let mut yuumi = with_win_rate(row(350, "Yuumi", Role::Support), 0.47, 400);
        yuumi.tier = 5;
        yuumi.rank = 40;
        yuumi.pick_rate = 0.04;
        yuumi.ban_rate = 0.02;
        yuumi.kda = 5.0;

        let mut practice = row(999, "Practice", Role::None);
        practice.tier = 1;
        practice.rank = 1;
        practice.win_rate = 0.80;

        table(
            "15.4",
            vec![ahri, camille, zed, bard, brand, annie, yuumi, practice],
        )
    }

    #[test]
    fn grades_labels_and_rank_order_put_z_first() {
        assert_eq!(
            TierGrade::ALL.map(TierGrade::label),
            ["S+", "S", "A", "B", "C", "D"]
        );
        for (index, grade) in TierGrade::ALL.into_iter().enumerate() {
            assert_eq!(grade.rank_order(), index as u8);
        }
        assert!(TierGrade::Z < TierGrade::S);
        assert!(TierGrade::S < TierGrade::D);
        let json = serde_json::to_string(&TierGrade::Z).unwrap();
        assert_eq!(json, "\"Z\"");
        assert_eq!(
            serde_json::from_str::<TierGrade>(&json).unwrap(),
            TierGrade::Z
        );

        assert_eq!(TierListRegion::default(), TierListRegion::World);
        assert_eq!(
            TierListRegion::ALL.map(TierListRegion::short_label),
            ["World", "KR", "EUW", "NA", "EUNE", "BR", "JP", "OCE"]
        );
        assert_eq!(TierListRegion::Kr.label(), "Korea");
        assert_eq!(TierListRegion::Euw.label(), "Europe West");
        assert_eq!(TierListRegion::Na.label(), "North America");
        assert_eq!(TierListRegion::Eune.label(), "Europe Nordic & East");
        assert_eq!(TierListRegion::Br.label(), "Brazil");
        assert_eq!(TierListRegion::Jp.label(), "Japan");
        assert_eq!(TierListRegion::Oce.label(), "Oceania");
        assert_eq!(
            TierListRegion::ALL.map(TierListRegion::api_slug),
            ["world", "kr", "euw", "na", "eune", "br", "jp", "oce"]
        );
        assert_eq!(
            TierListRegion::ALL.map(TierListRegion::opgg_region),
            [
                None,
                Some("kr"),
                Some("euw"),
                Some("na"),
                Some("eune"),
                Some("br"),
                Some("jp"),
                Some("oce"),
            ]
        );
        assert_eq!(TierListSort::default(), TierListSort::Tier);
        assert_eq!(
            serde_json::to_string(&TierListSort::WinRate).unwrap(),
            "\"win_rate\""
        );

        let filter = TierListFilter::default();
        assert_eq!(filter.role, Role::All);
        assert_eq!(filter.rank_bucket, RankBucket::EmeraldPlus);
        assert_eq!(filter.region, TierListRegion::World);
        assert_eq!(filter.queue, QueueType::RankedSolo);
        assert_eq!(filter.tier, None);
        assert!(!filter.off_meta);
        assert!(filter.search.is_empty());
        assert_eq!(filter.sort, TierListSort::Tier);
        assert!(!filter.sort_asc);
    }

    #[test]
    fn classification_promotes_only_tier_one_and_hides_none() {
        let entries = build_tier_list(&roster(), &[], &TierListFilter::default());
        assert!(
            entries.iter().all(|entry| entry.role != Role::None),
            "Role::All keeps the five lanes"
        );
        let grade = |name: &str| {
            entries
                .iter()
                .find(|entry| entry.champion_name == name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .grade
        };
        assert_eq!(grade("Ahri"), TierGrade::Z);
        assert_eq!(grade("Brand"), TierGrade::S);
        assert_eq!(grade("Annie"), TierGrade::S);
        assert_eq!(grade("Camille"), TierGrade::S);
        assert_eq!(grade("Zed"), TierGrade::A);
        assert_eq!(grade("Bard"), TierGrade::C);
        assert_eq!(grade("Yuumi"), TierGrade::D);

        let brand = entries
            .iter()
            .find(|entry| entry.champion_name == "Brand")
            .unwrap();
        let annie = entries
            .iter()
            .find(|entry| entry.champion_name == "Annie")
            .unwrap();
        assert!(brand.power_score < Z_POWER);
        assert!(annie.power_score < Z_POWER);
        assert!(brand.power_score > annie.power_score);
        assert!(
            entries
                .iter()
                .any(|entry| entry.champion_name == "Ahri" && entry.rank_in_list == 1)
        );
        assert_eq!(entries.last().unwrap().champion_name, "Yuumi");
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.rank_in_list)
                .collect::<Vec<_>>(),
            (1..=entries.len()).collect::<Vec<_>>()
        );

        let brand_index = entries
            .iter()
            .position(|entry| entry.champion_name == "Brand")
            .unwrap();
        let annie_index = entries
            .iter()
            .position(|entry| entry.champion_name == "Annie")
            .unwrap();
        assert!(brand_index < annie_index);
    }

    #[test]
    fn power_score_promotes_a_dominant_tier_one_that_is_outside_the_top_three() {
        let mut syndra = with_win_rate(row(134, "Syndra", Role::Mid), 0.505, 8_000);
        syndra.tier = 1;
        syndra.rank = 10;
        syndra.pick_rate = 0.22;
        syndra.ban_rate = 0.28;
        let mut lanes = vec![syndra];
        for index in 0..5 {
            let mut fodder = with_win_rate(
                row(500 + index, &format!("Fodder{index}"), Role::Mid),
                0.42,
                500,
            );
            fodder.tier = 4;
            fodder.rank = 30;
            fodder.pick_rate = 0.02;
            fodder.ban_rate = 0.01;
            lanes.push(fodder);
        }
        let entries = build_tier_list(&table("15.4", lanes), &[], &TierListFilter::default());
        let syndra = entries
            .iter()
            .find(|entry| entry.champion_name == "Syndra")
            .unwrap();
        assert!(syndra.win_rate < Z_WIN_RATE);
        assert!(syndra.power_score >= Z_POWER, "{}", syndra.power_score);
        assert_eq!(syndra.grade, TierGrade::Z);
        assert!(
            entries
                .iter()
                .filter(|entry| entry.grade == TierGrade::Z)
                .count()
                == 1
        );
        assert!(entries.iter().any(|entry| entry.grade == TierGrade::C));
    }

    #[test]
    fn rip_tier_and_thin_presence_are_off_meta_and_grade_d() {
        let mut rip = with_win_rate(row(10, "Rip", Role::Top), 0.60, 3_000);
        rip.tier = 1;
        rip.rank = 1;
        rip.is_rip = true;
        rip.pick_rate = 0.20;

        let mut flex = row(11, "Flex", Role::Top);
        flex.role_rate = 0.07;
        flex.pick_rate = 0.05;
        flex.tier = 2;

        let mut rare = row(12, "Rare", Role::Jungle);
        rare.pick_rate = 0.011;
        rare.role_rate = 0.9;
        rare.tier = 2;

        let mut idle = row(13, "Idle", Role::Mid);
        idle.role_rate = 0.0;
        idle.pick_rate = 0.05;
        idle.tier = 3;

        let mut edge = row(14, "Edge", Role::Adc);
        edge.role_rate = 0.08;
        edge.pick_rate = 0.012;
        edge.tier = 3;

        let current = table("15.4", vec![rip, flex, rare, idle, edge]);
        let hidden = build_tier_list(&current, &[], &TierListFilter::default());
        assert_eq!(names(&hidden), vec!["Edge", "Idle"]);

        let showing = TierListFilter {
            off_meta: true,
            ..TierListFilter::default()
        };
        let shown = build_tier_list(&current, &[], &showing);
        let by_name = |name: &str| {
            shown
                .iter()
                .find(|entry| entry.champion_name == name)
                .unwrap()
        };
        assert!(by_name("Rip").is_off_meta);
        assert_eq!(by_name("Rip").grade, TierGrade::D);
        assert!(by_name("Flex").is_off_meta);
        assert_eq!(by_name("Flex").grade, TierGrade::A);
        assert!(by_name("Rare").is_off_meta);
        assert!(!by_name("Idle").is_off_meta);
        assert_eq!(by_name("Idle").grade, TierGrade::B);
        assert!(!by_name("Edge").is_off_meta);

        let mut only_d = showing.clone();
        only_d.tier = Some(TierGrade::D);
        assert_eq!(names(&build_tier_list(&current, &[], &only_d)), vec!["Rip"]);

        let tops = TierListFilter {
            role: Role::Top,
            off_meta: true,
            ..TierListFilter::default()
        };
        let top_rows = build_tier_list(&current, &[], &tops);
        let top_names = names(&top_rows);
        assert!(top_names.contains(&"Rip") && top_names.contains(&"Flex"));
        assert!(!top_names.contains(&"Rare"));
    }

    #[test]
    fn search_filters_and_sorts_cover_each_column() {
        let current = roster();
        let search = TierListFilter {
            search: "yUu".into(),
            ..TierListFilter::default()
        };
        assert_eq!(
            names(&build_tier_list(&current, &[], &search)),
            vec!["Yuumi"]
        );

        let mut champs = TierListFilter {
            sort: TierListSort::Champion,
            ..TierListFilter::default()
        };
        assert_eq!(
            names(&build_tier_list(&current, &[], &champs)),
            vec!["Ahri", "Annie", "Bard", "Brand", "Camille", "Yuumi", "Zed"]
        );
        champs.sort_asc = true;
        assert_eq!(
            names(&build_tier_list(&current, &[], &champs)),
            vec!["Zed", "Yuumi", "Camille", "Brand", "Bard", "Annie", "Ahri"]
        );

        let mut win_rate = TierListFilter {
            sort: TierListSort::WinRate,
            ..TierListFilter::default()
        };
        assert_eq!(names(&build_tier_list(&current, &[], &win_rate))[0], "Bard");
        win_rate.sort_asc = true;
        assert_eq!(
            names(&build_tier_list(&current, &[], &win_rate))[0],
            "Yuumi"
        );

        let games = TierListFilter {
            sort: TierListSort::Games,
            ..TierListFilter::default()
        };
        let game_rows = build_tier_list(&current, &[], &games);
        let game_order = names(&game_rows);
        assert_eq!(game_order[0], "Ahri");
        assert_eq!(&game_order[1..4], ["Annie", "Brand", "Camille"]);

        let kda = TierListFilter {
            sort: TierListSort::Kda,
            ..TierListFilter::default()
        };
        assert_eq!(names(&build_tier_list(&current, &[], &kda))[0], "Yuumi");

        let tier_asc = TierListFilter {
            sort_asc: true,
            ..TierListFilter::default()
        };
        assert_eq!(
            names(&build_tier_list(&current, &[], &tier_asc))[0],
            "Yuumi"
        );

        let only_c = TierListFilter {
            tier: Some(TierGrade::C),
            ..TierListFilter::default()
        };
        assert_eq!(
            names(&build_tier_list(&current, &[], &only_c)),
            vec!["Bard"]
        );

        let jungle = build_tier_list(
            &current,
            &[],
            &TierListFilter {
                role: Role::Jungle,
                ..TierListFilter::default()
            },
        );
        assert_eq!(names(&jungle), vec!["Brand", "Annie"]);
    }

    #[test]
    fn trend_keeps_three_patches_and_skips_the_duplicate_current_patch() {
        let mut live = with_win_rate(row(103, "Ahri", Role::Mid), 0.514, 4_000);
        live.tier = 1;
        live.rank = 1;
        let mut only_now = row(238, "Zed", Role::Mid);
        only_now.tier = 2;
        only_now.win_rate = 0.50;
        let current = table("15.4", vec![live, only_now]);

        let older = |patch: &str, win_rate: f32| {
            let mut ahri = with_win_rate(row(103, "Ahri", Role::Mid), win_rate, 1_000);
            ahri.pick_rate = 0.10;
            ahri.ban_rate = 0.05;
            table(patch, vec![ahri])
        };
        let history = vec![
            older("15.0", 0.40),
            older("15.1", 0.50),
            older("15.2", 0.51),
            older("15.4", 0.99),
            older("15.3", 0.49),
        ];
        let entries = build_tier_list(&current, &history, &TierListFilter::default());
        let ahri = entries
            .iter()
            .find(|entry| entry.champion_name == "Ahri")
            .unwrap();
        assert_eq!(
            ahri.trend
                .iter()
                .map(|point| point.patch.as_str())
                .collect::<Vec<_>>(),
            vec!["15.2", "15.3", "15.4"]
        );
        close(ahri.trend[2].win_rate, 0.514);
        assert_eq!(ahri.trend[2].games, 4_000);
        close(ahri.win_rate_delta_pp.unwrap(), 2.4);
        close(ahri.presence, 0.08 + 0.06);

        let zed = entries
            .iter()
            .find(|entry| entry.champion_name == "Zed")
            .unwrap();
        assert_eq!(zed.trend.len(), 1);
        assert_eq!(zed.win_rate_delta_pp, None);

        let mut heavy = row(50, "Heavy", Role::Top);
        heavy.pick_rate = 0.80;
        heavy.ban_rate = 0.50;
        heavy.tier = 3;
        let clamped = build_tier_list(&table("15.4", vec![heavy]), &[], &TierListFilter::default());
        close(clamped[0].presence, 1.0);
    }

    #[test]
    fn lane_averages_and_champion_roles_follow_play() {
        let mut low = with_win_rate(row(1, "Low", Role::Mid), 0.40, 100);
        low.pick_rate = 0.10;
        low.ban_rate = 0.02;
        low.kda = 2.0;
        let mut high = with_win_rate(row(2, "High", Role::Mid), 0.60, 300);
        high.pick_rate = 0.20;
        high.ban_rate = 0.04;
        high.kda = 4.0;
        let mut top = row(1, "Low", Role::Top);
        top.win_rate = 0.90;
        top.play = 9_000;
        let top_role_rate = top.role_rate;
        let mut support = row(1, "Low", Role::Support);
        support.role_rate = 0.05;
        support.play = 50;
        let current = table("15.4", vec![low, high, top, support]);

        let mid = lane_averages(&current, Role::Mid);
        close(mid.win_rate, 0.50);
        close(mid.pick_rate, 0.15);
        close(mid.ban_rate, 0.03);
        close(mid.kda, 3.0);
        close(mid.avg_games, 200.0);
        assert_eq!(mid.champion_count, 2);
        assert_eq!(lane_averages(&current, Role::Jungle).champion_count, 0);
        assert_eq!(lane_averages(&current, Role::All).champion_count, 4);

        let roles = champion_roles_in_meta(&current, 1);
        assert_eq!(
            roles,
            vec![
                (Role::Top, top_role_rate, 9_000),
                (Role::Mid, 0.9, 100),
                (Role::Support, 0.05, 50),
            ]
        );
        assert!(champion_roles_in_meta(&current, 2).len() == 1);
        assert!(champion_roles_in_meta(&current, 404).is_empty());
        assert!(
            build_tier_list(&table("15.4", vec![]), &[], &TierListFilter::default()).is_empty()
        );
    }

    #[test]
    fn from_draft_label_maps_op_to_z_and_ignores_unknown() {
        assert_eq!(TierGrade::from_draft_label("OP"), Some(TierGrade::Z));
        assert_eq!(TierGrade::from_draft_label("S+"), Some(TierGrade::Z));
        assert_eq!(TierGrade::from_draft_label("Z"), Some(TierGrade::Z));
        assert_eq!(TierGrade::from_draft_label("S"), Some(TierGrade::S));
        assert_eq!(TierGrade::from_draft_label("a"), Some(TierGrade::A));
        assert_eq!(TierGrade::from_draft_label("B"), Some(TierGrade::B));
        assert_eq!(TierGrade::from_draft_label("C"), Some(TierGrade::C));
        assert_eq!(TierGrade::from_draft_label("D"), Some(TierGrade::D));
        assert_eq!(TierGrade::from_draft_label(""), None);
        assert_eq!(TierGrade::from_draft_label("Unknown"), None);
    }
}
