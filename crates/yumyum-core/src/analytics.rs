//! Statistical quality math and versioned analytics snapshots.
//!
//! Rates are fractions in `[0, 1]`. Intervals, empirical-Bayes rates, and
//! shrunk edges stay finite when a sample is empty or a caller passes NaN.
//! Snapshots are JSON, optionally gzip-compressed, using the same magic-byte
//! detection as [`crate::DraftMatrix`].

use std::io::{Read, Write};

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::{
    ChampionBuild, ChampionMatchupIntel, DamageType, DraftCounterEntry, DraftMetaTable,
    DraftSynergyEntry, LaneMetaChampion, QueueType, Role,
};

/// Schema this build reads and writes for meta, build, and matchup snapshots.
pub const ANALYTICS_SCHEMA_VERSION: u32 = 1;

/// Matchup-specific builds below this many games fall through to a broader pool.
/// A 40-game prior is enough that a short streak cannot outrank a real sample.
pub const MATCHUP_BUILD_MIN_GAMES: u32 = 40;

/// A rank slice thinner than this is too noisy to stand in for its own tier.
pub const META_BUCKET_MIN_MATCHES: u32 = 250;

/// Games of prior mass pulling a meta power score toward the lane average.
const META_TIER_PRIOR_GAMES: f32 = 80.0;

const GZIP_MAGIC_0: u8 = 0x1f;
const GZIP_MAGIC_1: u8 = 0x8b;

const MASTER_CHAIN: &[RankBucket] = &[
    RankBucket::MasterPlus,
    RankBucket::DiamondPlus,
    RankBucket::EmeraldPlus,
    RankBucket::PlatinumPlus,
    RankBucket::GoldPlus,
    RankBucket::All,
];
const DIAMOND_CHAIN: &[RankBucket] = &[
    RankBucket::DiamondPlus,
    RankBucket::EmeraldPlus,
    RankBucket::PlatinumPlus,
    RankBucket::GoldPlus,
    RankBucket::All,
];
const EMERALD_CHAIN: &[RankBucket] = &[
    RankBucket::EmeraldPlus,
    RankBucket::PlatinumPlus,
    RankBucket::GoldPlus,
    RankBucket::All,
];
const PLATINUM_CHAIN: &[RankBucket] = &[
    RankBucket::PlatinumPlus,
    RankBucket::GoldPlus,
    RankBucket::All,
];
const GOLD_CHAIN: &[RankBucket] = &[RankBucket::GoldPlus, RankBucket::All];
const ALL_CHAIN: &[RankBucket] = &[RankBucket::All];

/// Rank pool used by builds, meta, and matchups.
///
/// Numeric codes match the desktop `build_rank_bucket` convention: `8` is every
/// tier and `17` is emerald plus. Unknown codes resolve to emerald plus, which
/// is also the stored default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RankBucket {
    All,
    GoldPlus,
    PlatinumPlus,
    #[default]
    EmeraldPlus,
    DiamondPlus,
    MasterPlus,
}

impl RankBucket {
    pub const fn from_u8(value: u8) -> Self {
        match value {
            8 => Self::All,
            14 => Self::GoldPlus,
            15 => Self::PlatinumPlus,
            17 => Self::EmeraldPlus,
            18 => Self::DiamondPlus,
            20 => Self::MasterPlus,
            _ => Self::EmeraldPlus,
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::All => 8,
            Self::GoldPlus => 14,
            Self::PlatinumPlus => 15,
            Self::EmeraldPlus => 17,
            Self::DiamondPlus => 18,
            Self::MasterPlus => 20,
        }
    }

    pub const fn as_slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::GoldPlus => "gold_plus",
            Self::PlatinumPlus => "platinum_plus",
            Self::EmeraldPlus => "emerald_plus",
            Self::DiamondPlus => "diamond_plus",
            Self::MasterPlus => "master_plus",
        }
    }

    pub fn parse_slug(slug: &str) -> Option<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "gold_plus" => Some(Self::GoldPlus),
            "platinum_plus" => Some(Self::PlatinumPlus),
            "emerald_plus" => Some(Self::EmeraldPlus),
            "diamond_plus" => Some(Self::DiamondPlus),
            "master_plus" => Some(Self::MasterPlus),
            _ => None,
        }
    }

    /// Broader pools to try when this bucket is missing or too thin.
    /// Master plus walks all the way to every tier. All has nowhere to go.
    pub const fn fallback_chain(self) -> &'static [RankBucket] {
        match self {
            Self::MasterPlus => MASTER_CHAIN,
            Self::DiamondPlus => DIAMOND_CHAIN,
            Self::EmeraldPlus => EMERALD_CHAIN,
            Self::PlatinumPlus => PLATINUM_CHAIN,
            Self::GoldPlus => GOLD_CHAIN,
            Self::All => ALL_CHAIN,
        }
    }

    /// Whether a Riot tier (`IRON` through `CHALLENGER`) belongs in this pool.
    /// Division suffixes are ignored. Unranked and unknown strings do not match.
    pub fn includes_tier(self, tier: &str) -> bool {
        let upper = tier.trim().to_ascii_uppercase();
        let token = upper.split_whitespace().next().unwrap_or("");
        let Some(index) = tier_index(token) else {
            return false;
        };
        index >= self.minimum_tier_index()
    }

    const fn minimum_tier_index(self) -> u8 {
        match self {
            Self::All => 0,
            Self::GoldPlus => 3,
            Self::PlatinumPlus => 4,
            Self::EmeraldPlus => 5,
            Self::DiamondPlus => 6,
            Self::MasterPlus => 7,
        }
    }
}

fn tier_index(token: &str) -> Option<u8> {
    Some(match token {
        "IRON" => 0,
        "BRONZE" => 1,
        "SILVER" => 2,
        "GOLD" => 3,
        "PLATINUM" => 4,
        "EMERALD" => 5,
        "DIAMOND" => 6,
        "MASTER" => 7,
        "GRANDMASTER" => 8,
        "CHALLENGER" => 9,
        _ => return None,
    })
}

/// Wilson score interval for a binomial win rate. Returns `(low, high)` in `[0, 1]`.
///
/// `z = 1.96` is the usual 95% interval. An empty sample returns `(0, 1)` because
/// the data has not ruled anything out. Non-finite `z` uses `1.96`.
pub fn wilson_interval(wins: u32, games: u32, z: f32) -> (f32, f32) {
    if games == 0 {
        return (0.0, 1.0);
    }
    let z = if z.is_finite() {
        f64::from(z.abs())
    } else {
        1.96
    };
    let n = f64::from(games);
    let phat = f64::from(wins.min(games)) / n;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let center = (phat + z2 / (2.0 * n)) / denom;
    let margin = (z / denom) * ((phat * (1.0 - phat) / n) + z2 / (4.0 * n * n)).sqrt();
    let low = (center - margin).clamp(0.0, 1.0);
    let high = (center + margin).clamp(0.0, 1.0);
    if low <= high {
        (low as f32, high as f32)
    } else {
        (high as f32, low as f32)
    }
}

/// `(wins + prior_mean * prior_strength) / (games + prior_strength)`.
///
/// A non-positive or non-finite prior strength adds no games. An empty sample
/// with no prior returns `prior_mean` (or `0.5` when that mean is not finite).
pub fn empirical_bayes_rate(wins: u32, games: u32, prior_mean: f32, prior_strength: f32) -> f32 {
    let prior_mean = if prior_mean.is_finite() {
        prior_mean.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let strength = if prior_strength.is_finite() && prior_strength > 0.0 {
        prior_strength
    } else {
        0.0
    };
    let games_f = games as f32;
    let denom = games_f + strength;
    if denom <= 0.0 {
        return prior_mean;
    }
    let wins_f = wins.min(games) as f32;
    let rate = (wins_f + prior_mean * strength) / denom;
    if rate.is_finite() {
        rate.clamp(0.0, 1.0)
    } else {
        prior_mean
    }
}

/// Pulls a small specific sample toward the parent tier or champion rate.
///
/// This is empirical Bayes with `parent_rate` as the prior mean, so a 2–0
/// high-elo streak cannot outrank the broader pool it was drawn from.
pub fn hierarchical_blend(
    specific_wins: u32,
    specific_games: u32,
    parent_rate: f32,
    prior_strength: f32,
) -> f32 {
    empirical_bayes_rate(specific_wins, specific_games, parent_rate, prior_strength)
}

/// Shrunk counterfactual edge of A versus B.
///
/// `expected = (wr_a - wr_b + 0.5)` clamped to `[0.05, 0.95]`. The result is
/// `(games / (games + prior_games)) * (observed - expected)`.
pub fn counter_delta_eb(
    a_wins_vs_b: u32,
    games: u32,
    wr_a: f32,
    wr_b: f32,
    prior_games: f32,
) -> f32 {
    let expected = rate_or(wr_a) - rate_or(wr_b) + 0.5;
    shrunk_rate_edge(a_wins_vs_b, games, expected, prior_games)
}

/// Shrunk duo excess over `(wr_a + wr_b - 0.5)`, clamped to `[0.05, 0.95]`.
pub fn synergy_delta_eb(pair_wins: u32, games: u32, wr_a: f32, wr_b: f32, prior_games: f32) -> f32 {
    let expected = rate_or(wr_a) + rate_or(wr_b) - 0.5;
    shrunk_rate_edge(pair_wins, games, expected, prior_games)
}

/// Item win-rate edge over champions who reached that exact slot, shrunk by sample size.
///
/// The baseline is the slot, not every game on the champion, so completed-item
/// win rates are not credited for simply surviving long enough to buy them.
pub fn item_delta_score(
    item_wins: u32,
    item_games: u32,
    baseline_wr_at_slot: f32,
    prior_games: f32,
) -> f32 {
    shrunk_rate_edge(item_wins, item_games, baseline_wr_at_slot, prior_games)
}

/// Composite lane power and an OP.GG-compatible tier in `1..=5`.
///
/// `1` is S+/S, then A, B, C, and D. Win rate carries most of the z-score,
/// pick rate and a fixed ban prior add presence, and a small sample is pulled
/// back to the lane average so five games cannot print an S tier.
#[allow(clippy::too_many_arguments)]
pub fn compute_meta_tier(
    shrunk_wr: f32,
    pick_rate: f32,
    ban_rate: f32,
    games: u32,
    lane_mean_wr: f32,
    lane_std_wr: f32,
    lane_mean_pr: f32,
    lane_std_pr: f32,
) -> (f32, u8) {
    let wr_z = safe_z(shrunk_wr, lane_mean_wr, lane_std_wr);
    let pr_z = safe_z(pick_rate, lane_mean_pr, lane_std_pr);
    let ban = if ban_rate.is_finite() { ban_rate } else { 0.06 };
    let ban_z = ((ban - 0.06) / 0.07).clamp(-2.0, 2.5);
    let confidence = if games == 0 {
        0.0
    } else {
        let games = games as f32;
        (games / (games + META_TIER_PRIOR_GAMES)).clamp(0.0, 1.0)
    };
    let mut power = confidence * (0.70 * wr_z + 0.18 * pr_z + 0.12 * ban_z);
    if !power.is_finite() {
        power = 0.0;
    }
    power = power.clamp(-4.0, 4.0);
    (power, tier_from_power(power))
}

fn tier_from_power(power: f32) -> u8 {
    if power >= 1.00 {
        1
    } else if power >= 0.35 {
        2
    } else if power >= -0.30 {
        3
    } else if power >= -0.90 {
        4
    } else {
        5
    }
}

fn safe_z(value: f32, mean: f32, std: f32) -> f32 {
    if !value.is_finite() || !mean.is_finite() || !std.is_finite() || std.abs() < 1.0e-4 {
        return 0.0;
    }
    ((value - mean) / std).clamp(-3.5, 3.5)
}

fn rate_or(rate: f32) -> f32 {
    if rate.is_finite() { rate } else { 0.5 }
}

fn shrunk_rate_edge(wins: u32, games: u32, expected: f32, prior_games: f32) -> f32 {
    if games == 0 {
        return 0.0;
    }
    let observed = (wins.min(games) as f32) / (games as f32);
    let expected = if expected.is_finite() {
        expected.clamp(0.05, 0.95)
    } else {
        0.5
    };
    let prior = if prior_games.is_finite() && prior_games > 0.0 {
        prior_games
    } else {
        0.0
    };
    let weight = (games as f32) / ((games as f32) + prior);
    let edge = weight * (observed - expected);
    if edge.is_finite() { edge } else { 0.0 }
}

/// Lane meta for one patch, split by queue and rank pool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaSnapshot {
    pub schema_version: u32,
    pub patch: String,
    pub generated_at_epoch: i64,
    pub matches_analyzed: u32,
    pub regions: Vec<String>,
    pub buckets: Vec<MetaBucketSlice>,
}

/// One queue and rank pool inside a [`MetaSnapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaBucketSlice {
    pub queue: QueueType,
    pub rank_bucket: RankBucket,
    pub matches_analyzed: u32,
    pub lanes: Vec<RichLaneMetaChampion>,
}

/// [`LaneMetaChampion`] plus the quality fields the draft table does not store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichLaneMetaChampion {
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
    pub tier: u8,
    pub rank: u32,
    pub is_rip: bool,
    pub shrunk_win_rate: f32,
    pub wr_ci_low: f32,
    pub wr_ci_high: f32,
    pub presence: f32,
    pub power_score: f32,
    pub damage_type: DamageType,
    pub physical_dmg_share: f32,
    pub magic_dmg_share: f32,
    pub true_dmg_share: f32,
    pub avg_gd15: f32,
    pub avg_csd15: f32,
}

impl RichLaneMetaChampion {
    pub fn to_lane_meta_champion(&self) -> LaneMetaChampion {
        LaneMetaChampion {
            champion_id: self.champion_id,
            champion_name: self.champion_name.clone(),
            role: self.role,
            win_rate: self.win_rate,
            pick_rate: self.pick_rate,
            ban_rate: self.ban_rate,
            role_rate: self.role_rate,
            kda: self.kda,
            play: self.play,
            wins: self.wins,
            tier: self.tier,
            rank: self.rank,
            is_rip: self.is_rip,
        }
    }
}

impl MetaSnapshot {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        decode_snapshot(bytes, "meta snapshot")
    }

    pub fn to_gzip_bytes(&self) -> Result<Vec<u8>> {
        encode_gzip(self, "meta snapshot")
    }

    /// Draft table for `queue` and `bucket`.
    ///
    /// A missing slice, or one with fewer than [`META_BUCKET_MIN_MATCHES`],
    /// walks [`RankBucket::fallback_chain`]. If every pool is thin, the most
    /// specific slice that still has lanes is used. A different queue is never
    /// borrowed.
    pub fn to_draft_meta_table(
        &self,
        queue: QueueType,
        bucket: RankBucket,
    ) -> Option<DraftMetaTable> {
        let chain = bucket.fallback_chain();
        let adequate = chain.iter().find_map(|candidate| {
            self.best_slice(queue, *candidate).filter(|slice| {
                slice.matches_analyzed >= META_BUCKET_MIN_MATCHES && !slice.lanes.is_empty()
            })
        });
        let slice = adequate.or_else(|| {
            chain.iter().find_map(|candidate| {
                self.best_slice(queue, *candidate)
                    .filter(|slice| !slice.lanes.is_empty())
            })
        })?;
        Some(DraftMetaTable {
            patch: self.patch.clone(),
            updated_at_epoch: self.generated_at_epoch,
            lanes: slice
                .lanes
                .iter()
                .map(RichLaneMetaChampion::to_lane_meta_champion)
                .collect(),
        })
    }

    fn best_slice(&self, queue: QueueType, bucket: RankBucket) -> Option<&MetaBucketSlice> {
        self.buckets
            .iter()
            .filter(|slice| slice.queue == queue && slice.rank_bucket == bucket)
            .max_by_key(|slice| slice.matches_analyzed)
    }
}

/// Champion builds for one patch, including matchup rows and timeline coverage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildsSnapshot {
    pub schema_version: u32,
    pub patch: String,
    pub generated_at_epoch: i64,
    pub matches_analyzed: u32,
    pub timeline_matches_analyzed: u32,
    pub entries: Vec<BuildEntry>,
}

/// One champion, role, queue, rank pool, and optional lane opponent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildEntry {
    pub champion_id: u32,
    pub role: Role,
    pub queue: QueueType,
    pub rank_bucket: RankBucket,
    pub opponent_champion_id: Option<u32>,
    pub builds: Vec<ChampionBuild>,
    pub metadata: BuildQualityMeta,
}

/// Sample size, interval, and whether the row itself was pooled upward.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildQualityMeta {
    pub sample_matches: u32,
    pub timeline_matches: u32,
    pub shrunk_win_rate: f32,
    pub wr_ci_low: f32,
    pub wr_ci_high: f32,
    pub avg_core_completion_secs: Vec<u32>,
    pub avg_game_duration_secs: u32,
    pub fallback_used: Option<RankBucket>,
}

/// Resolved build row. `fallback_bucket` is set when a broader pool was used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuildLookup<'a> {
    pub entry: &'a BuildEntry,
    pub fallback_bucket: Option<RankBucket>,
    pub matchup_specific: bool,
}

/// O(1) build lookup with rank-pool and matchup fallback.
#[derive(Debug, Clone)]
pub struct BuildsSnapshotIndex<'a> {
    entries: &'a [BuildEntry],
    by_key: FxHashMap<(u32, Role, QueueType, RankBucket, u32), usize>,
}

impl BuildsSnapshot {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        decode_snapshot(bytes, "builds snapshot")
    }

    pub fn to_gzip_bytes(&self) -> Result<Vec<u8>> {
        encode_gzip(self, "builds snapshot")
    }

    pub fn index(&self) -> BuildsSnapshotIndex<'_> {
        BuildsSnapshotIndex::build(self)
    }
}

#[derive(Clone, Copy)]
struct BuildProbe<'a> {
    champion_id: u32,
    role: Role,
    queue: QueueType,
    chain: &'a [RankBucket],
    opponent: Option<u32>,
    requested: RankBucket,
    matchup_specific: bool,
}

impl<'a> BuildsSnapshotIndex<'a> {
    pub fn build(snapshot: &'a BuildsSnapshot) -> Self {
        let mut by_key: FxHashMap<(u32, Role, QueueType, RankBucket, u32), usize> =
            FxHashMap::default();
        for (index, entry) in snapshot.entries.iter().enumerate() {
            if entry.champion_id == 0 {
                continue;
            }
            let key = (
                entry.champion_id,
                entry.role,
                entry.queue,
                entry.rank_bucket,
                entry
                    .opponent_champion_id
                    .filter(|id| *id != 0)
                    .unwrap_or(0),
            );
            match by_key.entry(key) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(index);
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let current = *slot.get();
                    if entry.metadata.sample_matches
                        >= snapshot.entries[current].metadata.sample_matches
                    {
                        slot.insert(index);
                    }
                }
            }
        }
        Self {
            entries: &snapshot.entries,
            by_key,
        }
    }

    /// Exact matchup when its sample clears [`MATCHUP_BUILD_MIN_GAMES`], then the
    /// same opponent down the rank chain, then the general build down that chain.
    /// A thin matchup is used only when no general row exists at all.
    pub fn lookup(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: RankBucket,
        opponent_champion_id: Option<u32>,
    ) -> Option<BuildLookup<'a>> {
        if champion_id == 0 {
            return None;
        }
        let chain = rank_bucket.fallback_chain();
        let opponent = opponent_champion_id.filter(|id| *id != 0);
        let probe = BuildProbe {
            champion_id,
            role,
            queue,
            chain,
            opponent: None,
            requested: rank_bucket,
            matchup_specific: false,
        };
        if let Some(opponent) = opponent
            && let Some(found) = self.find(
                BuildProbe {
                    opponent: Some(opponent),
                    matchup_specific: true,
                    ..probe
                },
                |entry| entry.metadata.sample_matches >= MATCHUP_BUILD_MIN_GAMES,
            )
        {
            return Some(found);
        }
        if let Some(found) = self.find(probe, |entry| entry.metadata.sample_matches > 0) {
            return Some(found);
        }
        if let Some(opponent) = opponent
            && let Some(found) = self.find(
                BuildProbe {
                    opponent: Some(opponent),
                    matchup_specific: true,
                    ..probe
                },
                |_| true,
            )
        {
            return Some(found);
        }
        self.find(probe, |_| true)
    }

    fn find(
        &self,
        probe: BuildProbe<'_>,
        accept: impl Fn(&BuildEntry) -> bool,
    ) -> Option<BuildLookup<'a>> {
        let BuildProbe {
            champion_id,
            role,
            queue,
            chain,
            opponent,
            requested,
            matchup_specific,
        } = probe;
        let opponent_id = opponent.unwrap_or(0);
        for candidate in chain {
            let Some(&index) =
                self.by_key
                    .get(&(champion_id, role, queue, *candidate, opponent_id))
            else {
                continue;
            };
            let entry = &self.entries[index];
            if !accept(entry) {
                continue;
            }
            return Some(BuildLookup {
                entry,
                fallback_bucket: (*candidate != requested).then_some(*candidate),
                matchup_specific,
            });
        }
        None
    }
}

/// Counters and synergies for one patch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchupsSnapshot {
    pub schema_version: u32,
    pub patch: String,
    pub generated_at_epoch: i64,
    pub matches_analyzed: u32,
    pub entries: Vec<RichMatchupEntry>,
}

/// One champion's matchup card, with damage split and early-game deltas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichMatchupEntry {
    pub champion_id: u32,
    pub role: Role,
    pub queue: QueueType,
    pub rank_bucket: RankBucket,
    pub damage_type: DamageType,
    pub physical_dmg_share: f32,
    pub magic_dmg_share: f32,
    pub true_dmg_share: f32,
    pub weak_counters: Vec<RichCounterEntry>,
    pub strong_counters: Vec<RichCounterEntry>,
    pub synergies: Vec<RichSynergyEntry>,
}

/// A counter row with a shrunk edge, a Wilson interval, and optional lane deltas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichCounterEntry {
    pub champion_id: u32,
    pub champion_name: String,
    pub my_win_rate: f32,
    pub counter_win_rate: f32,
    pub delta_win_rate: f32,
    pub wr_ci_low: f32,
    pub wr_ci_high: f32,
    pub play: u32,
    pub gd15: Option<f32>,
    pub csd15: Option<f32>,
    pub xpd15: Option<f32>,
    pub solo_kill_diff15: Option<f32>,
}

/// A duo row with the excess win rate kept separate from the stored score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichSynergyEntry {
    pub champion_id: u32,
    pub champion_name: String,
    pub position: Role,
    pub win_rate: f32,
    pub delta_win_rate: f32,
    pub score: f32,
    pub play: u32,
}

/// Resolved matchup card. `fallback_bucket` is set when a broader pool was used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatchupLookup<'a> {
    pub entry: &'a RichMatchupEntry,
    pub fallback_bucket: Option<RankBucket>,
}

/// O(1) matchup lookup with [`RankBucket::fallback_chain`] when a pool is missing.
#[derive(Debug, Clone)]
pub struct MatchupsSnapshotIndex<'a> {
    entries: &'a [RichMatchupEntry],
    by_key: FxHashMap<(u32, Role, QueueType, RankBucket), usize>,
}

impl RichCounterEntry {
    fn to_draft(&self) -> DraftCounterEntry {
        DraftCounterEntry {
            champion_id: self.champion_id,
            champion_name: self.champion_name.clone(),
            my_win_rate: self.my_win_rate,
            counter_win_rate: self.counter_win_rate,
            play: self.play,
        }
    }
}

impl RichSynergyEntry {
    fn to_draft(&self) -> DraftSynergyEntry {
        DraftSynergyEntry {
            champion_id: self.champion_id,
            champion_name: self.champion_name.clone(),
            position: self.position,
            win_rate: self.win_rate,
            score: self.score,
            play: self.play,
        }
    }
}

impl RichMatchupEntry {
    pub fn to_champion_matchup_intel(&self) -> ChampionMatchupIntel {
        ChampionMatchupIntel {
            champion_id: self.champion_id,
            role: self.role,
            damage_type: self.damage_type,
            weak_counters: self
                .weak_counters
                .iter()
                .map(RichCounterEntry::to_draft)
                .collect(),
            strong_counters: self
                .strong_counters
                .iter()
                .map(RichCounterEntry::to_draft)
                .collect(),
            synergies: self
                .synergies
                .iter()
                .map(RichSynergyEntry::to_draft)
                .collect(),
        }
    }
}

impl MatchupsSnapshot {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        decode_snapshot(bytes, "matchups snapshot")
    }

    pub fn to_gzip_bytes(&self) -> Result<Vec<u8>> {
        encode_gzip(self, "matchups snapshot")
    }

    pub fn index(&self) -> MatchupsSnapshotIndex<'_> {
        MatchupsSnapshotIndex::build(self)
    }
}

impl<'a> MatchupsSnapshotIndex<'a> {
    pub fn build(snapshot: &'a MatchupsSnapshot) -> Self {
        let mut by_key: FxHashMap<(u32, Role, QueueType, RankBucket), usize> = FxHashMap::default();
        for (index, entry) in snapshot.entries.iter().enumerate() {
            if entry.champion_id == 0 {
                continue;
            }
            let key = (
                entry.champion_id,
                entry.role,
                entry.queue,
                entry.rank_bucket,
            );
            match by_key.entry(key) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(index);
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let current = *slot.get();
                    if matchup_coverage(entry) >= matchup_coverage(&snapshot.entries[current]) {
                        slot.insert(index);
                    }
                }
            }
        }
        Self {
            entries: &snapshot.entries,
            by_key,
        }
    }

    pub fn lookup(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: RankBucket,
    ) -> Option<MatchupLookup<'a>> {
        if champion_id == 0 {
            return None;
        }
        for candidate in rank_bucket.fallback_chain() {
            let Some(&index) = self.by_key.get(&(champion_id, role, queue, *candidate)) else {
                continue;
            };
            return Some(MatchupLookup {
                entry: &self.entries[index],
                fallback_bucket: (*candidate != rank_bucket).then_some(*candidate),
            });
        }
        None
    }
}

fn matchup_coverage(entry: &RichMatchupEntry) -> u32 {
    entry
        .weak_counters
        .iter()
        .map(|row| row.play)
        .chain(entry.strong_counters.iter().map(|row| row.play))
        .chain(entry.synergies.iter().map(|row| row.play))
        .fold(0, u32::saturating_add)
}

fn decode_snapshot<T>(bytes: &[u8], label: &str) -> Result<T>
where
    T: for<'de> Deserialize<'de> + SchemaVersion,
{
    if bytes.is_empty() {
        bail!("{label} payload is empty");
    }
    let json = if bytes.len() >= 2 && bytes[0] == GZIP_MAGIC_0 && bytes[1] == GZIP_MAGIC_1 {
        let mut decoder = GzDecoder::new(bytes);
        let mut text = String::new();
        decoder
            .read_to_string(&mut text)
            .with_context(|| format!("decompress {label} gzip"))?;
        text
    } else {
        String::from_utf8(bytes.to_vec()).with_context(|| format!("{label} is not utf-8 json"))?
    };
    let snapshot: T =
        serde_json::from_str(&json).with_context(|| format!("decode {label} json"))?;
    let version = snapshot.schema_version();
    if version != ANALYTICS_SCHEMA_VERSION {
        bail!(
            "{label} schema {version} is not supported (this build reads schema {ANALYTICS_SCHEMA_VERSION})"
        );
    }
    Ok(snapshot)
}

fn encode_gzip<T: Serialize>(value: &T, label: &str) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(value).with_context(|| format!("encode {label} json"))?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&json)
        .with_context(|| format!("compress {label}"))?;
    encoder
        .finish()
        .with_context(|| format!("finish {label} gzip"))
}

trait SchemaVersion {
    fn schema_version(&self) -> u32;
}

impl SchemaVersion for MetaSnapshot {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

impl SchemaVersion for BuildsSnapshot {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

impl SchemaVersion for MatchupsSnapshot {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BuildDamageStyle, ChampionBuild, ItemOption};

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1.0e-4, "{actual} vs {expected}");
    }

    #[test]
    fn rank_buckets_keep_the_stored_codes_and_pool_upward() {
        let rows = [
            (RankBucket::All, 8_u8, "all"),
            (RankBucket::GoldPlus, 14, "gold_plus"),
            (RankBucket::PlatinumPlus, 15, "platinum_plus"),
            (RankBucket::EmeraldPlus, 17, "emerald_plus"),
            (RankBucket::DiamondPlus, 18, "diamond_plus"),
            (RankBucket::MasterPlus, 20, "master_plus"),
        ];
        for (bucket, code, slug) in rows {
            assert_eq!(bucket.to_u8(), code);
            assert_eq!(RankBucket::from_u8(code), bucket);
            assert_eq!(bucket.as_slug(), slug);
            assert_eq!(RankBucket::parse_slug(slug), Some(bucket));
            assert_eq!(
                RankBucket::parse_slug(&slug.to_ascii_uppercase()),
                Some(bucket)
            );
            assert_eq!(
                serde_json::to_value(bucket).unwrap(),
                serde_json::json!(slug)
            );
        }
        assert_eq!(RankBucket::from_u8(0), RankBucket::EmeraldPlus);
        assert_eq!(RankBucket::from_u8(99), RankBucket::default());
        assert!(RankBucket::parse_slug("gold").is_none());
        assert_eq!(
            RankBucket::MasterPlus.fallback_chain(),
            &[
                RankBucket::MasterPlus,
                RankBucket::DiamondPlus,
                RankBucket::EmeraldPlus,
                RankBucket::PlatinumPlus,
                RankBucket::GoldPlus,
                RankBucket::All,
            ]
        );
        assert_eq!(RankBucket::All.fallback_chain(), &[RankBucket::All]);
        assert!(
            !RankBucket::GoldPlus
                .fallback_chain()
                .contains(&RankBucket::EmeraldPlus)
        );

        assert!(RankBucket::All.includes_tier("iron"));
        assert!(RankBucket::All.includes_tier("CHALLENGER"));
        assert!(RankBucket::GoldPlus.includes_tier("GOLD II"));
        assert!(!RankBucket::GoldPlus.includes_tier("SILVER"));
        assert!(RankBucket::EmeraldPlus.includes_tier("emerald"));
        assert!(!RankBucket::EmeraldPlus.includes_tier("platinum"));
        assert!(RankBucket::MasterPlus.includes_tier("GRANDMASTER"));
        assert!(RankBucket::MasterPlus.includes_tier("challenger"));
        assert!(!RankBucket::MasterPlus.includes_tier("DIAMOND"));
        assert!(!RankBucket::All.includes_tier("UNRANKED"));
        assert!(!RankBucket::All.includes_tier(""));
    }

    #[test]
    fn wilson_and_bayes_stay_finite_and_shrink_small_samples() {
        let (low, high) = wilson_interval(60, 100, 1.96);
        assert_close(low, 0.5020);
        assert_close(high, 0.6906);
        assert!(low < 0.60 && high > 0.60);
        let wide = high - low;
        let (narrow_low, narrow_high) = wilson_interval(600, 1_000, 1.96);
        assert!(narrow_high - narrow_low < wide);
        assert_eq!(wilson_interval(0, 0, 1.96), (0.0, 1.0));
        assert_eq!(
            wilson_interval(10, 10, f32::NAN),
            wilson_interval(10, 10, 1.96)
        );
        let (zero_low, zero_high) = wilson_interval(0, 20, 1.96);
        assert!(
            zero_low >= 0.0 && zero_high < 0.25,
            "{zero_low} {zero_high}"
        );
        let (full_low, full_high) = wilson_interval(40, 20, 1.96);
        assert!(full_low > 0.8 && full_high <= 1.0, "{full_low} {full_high}");

        assert_close(empirical_bayes_rate(3, 3, 0.5, 40.0), 23.0 / 43.0);
        assert_close(empirical_bayes_rate(0, 0, 0.5, 40.0), 0.5);
        assert_close(empirical_bayes_rate(0, 0, 0.25, 0.0), 0.25);
        assert_close(empirical_bayes_rate(4, 4, 0.5, f32::NAN), 1.0);
        assert_close(empirical_bayes_rate(9, 4, f32::NAN, 0.0), 1.0);
        assert!(empirical_bayes_rate(1, 1, f32::NAN, f32::NAN).is_finite());

        let streak = hierarchical_blend(2, 2, 0.5, 40.0);
        let steady = hierarchical_blend(600, 1_000, 0.5, 40.0);
        assert!(streak < 0.60, "{streak}");
        assert!(steady > 0.58, "{steady}");
        assert_close(streak, empirical_bayes_rate(2, 2, 0.5, 40.0));
    }

    #[test]
    fn shrunk_edges_discount_survivorship_and_short_streaks() {
        let tiny = counter_delta_eb(2, 2, 0.5, 0.5, 40.0);
        let large = counter_delta_eb(700, 1_000, 0.5, 0.5, 40.0);
        assert!(tiny < 0.05, "{tiny}");
        assert_close(large, (1_000.0 / 1_040.0) * 0.2);
        assert_eq!(counter_delta_eb(5, 0, 0.8, 0.4, 40.0), 0.0);
        assert!(counter_delta_eb(100, 1_000, 0.5, 0.5, 0.0) < 0.0);
        assert!(counter_delta_eb(1, 1, f32::NAN, f32::NAN, f32::NAN).is_finite());

        let synergy = synergy_delta_eb(160, 200, 0.6, 0.6, 50.0);
        assert_close(synergy, 0.08);
        let item = item_delta_score(60, 100, 0.5, 40.0);
        assert_close(item, (100.0 / 140.0) * 0.1);
        assert!(item_delta_score(10, 100, 0.5, 0.0) < 0.0);
        assert_eq!(item_delta_score(0, 0, 0.6, 40.0), 0.0);
    }

    #[test]
    fn meta_tier_separates_strength_and_refuses_a_five_game_sample() {
        let (strong, strong_tier) =
            compute_meta_tier(0.54, 0.16, 0.20, 4_000, 0.50, 0.02, 0.08, 0.04);
        assert!(strong > 1.0, "{strong}");
        assert_eq!(strong_tier, 1);

        let (mid, mid_tier) = compute_meta_tier(0.52, 0.10, 0.08, 4_000, 0.50, 0.02, 0.08, 0.04);
        assert!(mid > 0.35 && mid < 1.0, "{mid}");
        assert_eq!(mid_tier, 2);

        let (average, average_tier) =
            compute_meta_tier(0.50, 0.08, 0.06, 4_000, 0.50, 0.02, 0.08, 0.04);
        assert!(average.abs() < 1.0e-3, "{average}");
        assert_eq!(average_tier, 3);

        let (weak, weak_tier) = compute_meta_tier(0.46, 0.02, 0.01, 4_000, 0.50, 0.02, 0.08, 0.04);
        assert!(weak < -1.0, "{weak}");
        assert_eq!(weak_tier, 5);

        let (noisy, noisy_tier) = compute_meta_tier(0.80, 0.30, 0.40, 5, 0.50, 0.02, 0.08, 0.04);
        assert!(noisy.abs() < 0.25, "{noisy}");
        assert_eq!(noisy_tier, 3);

        let (missing, missing_tier) = compute_meta_tier(
            f32::NAN,
            f32::NAN,
            f32::NAN,
            0,
            f32::NAN,
            0.0,
            f32::NAN,
            0.0,
        );
        assert_eq!(missing, 0.0);
        assert_eq!(missing_tier, 3);
    }

    fn lane(id: u32, name: &str) -> RichLaneMetaChampion {
        RichLaneMetaChampion {
            champion_id: id,
            champion_name: name.into(),
            role: Role::Mid,
            win_rate: 0.5,
            pick_rate: 0.25,
            ban_rate: 0.25,
            role_rate: 0.5,
            kda: 2.0,
            play: 800,
            wins: 400,
            tier: 2,
            rank: 1,
            is_rip: false,
            shrunk_win_rate: 0.5,
            wr_ci_low: 0.25,
            wr_ci_high: 0.75,
            presence: 0.5,
            power_score: 1.0,
            damage_type: DamageType::Ap,
            physical_dmg_share: 0.25,
            magic_dmg_share: 0.5,
            true_dmg_share: 0.25,
            avg_gd15: 12.0,
            avg_csd15: -4.0,
        }
    }

    fn meta_with(master_matches: u32, emerald_id: u32) -> MetaSnapshot {
        MetaSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "15.24".into(),
            generated_at_epoch: 1_700_000_000,
            matches_analyzed: 10_000,
            regions: vec!["euw1".into()],
            buckets: vec![
                MetaBucketSlice {
                    queue: QueueType::RankedSolo,
                    rank_bucket: RankBucket::MasterPlus,
                    matches_analyzed: master_matches,
                    lanes: vec![lane(103, "Ahri")],
                },
                MetaBucketSlice {
                    queue: QueueType::RankedSolo,
                    rank_bucket: RankBucket::EmeraldPlus,
                    matches_analyzed: 5_000,
                    lanes: vec![lane(emerald_id, "Orianna")],
                },
                MetaBucketSlice {
                    queue: QueueType::RankedFlex,
                    rank_bucket: RankBucket::EmeraldPlus,
                    matches_analyzed: 9_000,
                    lanes: vec![lane(99, "Lux")],
                },
            ],
        }
    }

    #[test]
    fn meta_snapshot_round_trips_and_falls_back_when_a_bucket_is_thin() {
        let snapshot = meta_with(4_000, 61);
        let gzip = snapshot.to_gzip_bytes().unwrap();
        assert_eq!(gzip[0], GZIP_MAGIC_0);
        assert_eq!(gzip[1], GZIP_MAGIC_1);
        assert_eq!(MetaSnapshot::from_bytes(&gzip).unwrap(), snapshot);
        let plain = serde_json::to_vec(&snapshot).unwrap();
        assert_eq!(MetaSnapshot::from_bytes(&plain).unwrap(), snapshot);

        let mut broken = snapshot.clone();
        broken.schema_version = 99;
        let error = MetaSnapshot::from_bytes(&serde_json::to_vec(&broken).unwrap()).unwrap_err();
        assert!(error.to_string().contains("schema 99"), "{error}");
        assert!(MetaSnapshot::from_bytes(&[]).is_err());

        let fat = snapshot.to_draft_meta_table(QueueType::RankedSolo, RankBucket::MasterPlus);
        assert_eq!(fat.unwrap().lanes[0].champion_id, 103);
        let thin = meta_with(10, 61)
            .to_draft_meta_table(QueueType::RankedSolo, RankBucket::MasterPlus)
            .unwrap();
        assert_eq!(thin.lanes[0].champion_id, 61);
        assert_eq!(thin.patch, "15.24");
        let flex = meta_with(10, 61)
            .to_draft_meta_table(QueueType::RankedFlex, RankBucket::MasterPlus)
            .unwrap();
        assert_eq!(flex.lanes[0].champion_id, 99);
        assert!(
            meta_with(10, 61)
                .to_draft_meta_table(QueueType::Aram, RankBucket::MasterPlus)
                .is_none()
        );
        let converted = lane(103, "Ahri").to_lane_meta_champion();
        assert_eq!(converted.champion_name, "Ahri");
        assert_eq!(converted.play, 800);
        assert!(!converted.is_rip);
    }

    fn champion_build(id: u32, role: Role) -> ChampionBuild {
        ChampionBuild {
            champion_id: id,
            champion_name: "Jinx".into(),
            role,
            queue: QueueType::RankedSolo,
            opponent_champion_id: None,
            style: BuildDamageStyle::Recommended,
            label: "Recommended".into(),
            patch: "15.24".into(),
            wins: 50,
            matches: 100,
            primary_style_id: 8000,
            sub_style_id: 8100,
            perk_ids: vec![8005],
            stat_shards: vec![5005],
            summoner_spells: [4, 12],
            skill_order: "Q".into(),
            skill_priority: "QWE".into(),
            starting_items: vec![1055],
            core_items: vec![3031],
            fourth_options: vec![ItemOption {
                item_id: 3036,
                wins: 10,
                matches: 20,
            }],
            fifth_options: vec![],
            sixth_options: vec![],
        }
    }

    fn build_entry(bucket: RankBucket, opponent: Option<u32>, sample: u32) -> BuildEntry {
        BuildEntry {
            champion_id: 222,
            role: Role::Adc,
            queue: QueueType::RankedSolo,
            rank_bucket: bucket,
            opponent_champion_id: opponent,
            builds: vec![champion_build(222, Role::Adc)],
            metadata: BuildQualityMeta {
                sample_matches: sample,
                timeline_matches: 12,
                shrunk_win_rate: 0.5,
                wr_ci_low: 0.25,
                wr_ci_high: 0.75,
                avg_core_completion_secs: vec![840, 1_200],
                avg_game_duration_secs: 1_800,
                fallback_used: None,
            },
        }
    }

    fn builds_snapshot() -> BuildsSnapshot {
        BuildsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "15.24".into(),
            generated_at_epoch: 1_700_000_000,
            matches_analyzed: 8_000,
            timeline_matches_analyzed: 1_200,
            entries: vec![
                build_entry(RankBucket::MasterPlus, None, 20),
                build_entry(
                    RankBucket::MasterPlus,
                    Some(51),
                    MATCHUP_BUILD_MIN_GAMES - 1,
                ),
                build_entry(
                    RankBucket::DiamondPlus,
                    Some(51),
                    MATCHUP_BUILD_MIN_GAMES + 10,
                ),
                build_entry(RankBucket::EmeraldPlus, None, 500),
            ],
        }
    }

    #[test]
    fn build_index_prefers_a_real_matchup_then_the_general_build() {
        let snapshot = builds_snapshot();
        let gzip = snapshot.to_gzip_bytes().unwrap();
        assert_eq!(BuildsSnapshot::from_bytes(&gzip).unwrap(), snapshot);
        let index = snapshot.index();

        let exact = index
            .lookup(
                222,
                Role::Adc,
                QueueType::RankedSolo,
                RankBucket::DiamondPlus,
                Some(51),
            )
            .unwrap();
        assert!(exact.matchup_specific);
        assert!(exact.fallback_bucket.is_none());
        assert!(exact.entry.metadata.sample_matches >= MATCHUP_BUILD_MIN_GAMES);

        let pooled = index
            .lookup(
                222,
                Role::Adc,
                QueueType::RankedSolo,
                RankBucket::MasterPlus,
                Some(51),
            )
            .unwrap();
        assert!(pooled.matchup_specific);
        assert_eq!(pooled.fallback_bucket, Some(RankBucket::DiamondPlus));

        let general = index
            .lookup(
                222,
                Role::Adc,
                QueueType::RankedSolo,
                RankBucket::MasterPlus,
                None,
            )
            .unwrap();
        assert!(!general.matchup_specific);
        assert!(general.fallback_bucket.is_none());
        assert_eq!(general.entry.metadata.sample_matches, 20);

        let missing_opponent = index
            .lookup(
                222,
                Role::Adc,
                QueueType::RankedSolo,
                RankBucket::MasterPlus,
                Some(222),
            )
            .unwrap();
        assert!(!missing_opponent.matchup_specific);
        assert_eq!(missing_opponent.entry.opponent_champion_id, None);

        assert!(
            index
                .lookup(
                    222,
                    Role::Adc,
                    QueueType::RankedSolo,
                    RankBucket::GoldPlus,
                    None
                )
                .is_none()
        );
        assert!(
            index
                .lookup(0, Role::Adc, QueueType::RankedSolo, RankBucket::All, None)
                .is_none()
        );

        let only_thin = BuildsSnapshot {
            entries: vec![build_entry(RankBucket::MasterPlus, Some(51), 5)],
            ..builds_snapshot()
        };
        let only_thin = only_thin.index();
        let thin = only_thin
            .lookup(
                222,
                Role::Adc,
                QueueType::RankedSolo,
                RankBucket::MasterPlus,
                Some(51),
            )
            .unwrap();
        assert!(thin.matchup_specific);
        assert_eq!(thin.entry.metadata.sample_matches, 5);
    }

    fn counter(id: u32, name: &str) -> RichCounterEntry {
        RichCounterEntry {
            champion_id: id,
            champion_name: name.into(),
            my_win_rate: 0.25,
            counter_win_rate: 0.75,
            delta_win_rate: 0.125,
            wr_ci_low: 0.25,
            wr_ci_high: 0.75,
            play: 400,
            gd15: Some(8.0),
            csd15: Some(-4.0),
            xpd15: None,
            solo_kill_diff15: Some(0.5),
        }
    }

    fn synergy(id: u32) -> RichSynergyEntry {
        RichSynergyEntry {
            champion_id: id,
            champion_name: "Thresh".into(),
            position: Role::Support,
            win_rate: 0.5,
            delta_win_rate: 0.125,
            score: 0.25,
            play: 300,
        }
    }

    fn matchup(bucket: RankBucket, counter_id: u32) -> RichMatchupEntry {
        RichMatchupEntry {
            champion_id: 222,
            role: Role::Adc,
            queue: QueueType::RankedSolo,
            rank_bucket: bucket,
            damage_type: DamageType::Ad,
            physical_dmg_share: 0.75,
            magic_dmg_share: 0.25,
            true_dmg_share: 0.0,
            weak_counters: vec![counter(counter_id, "Caitlyn")],
            strong_counters: vec![],
            synergies: vec![synergy(412)],
        }
    }

    #[test]
    fn matchup_index_falls_back_and_drops_quality_fields_for_draft() {
        let snapshot = MatchupsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "15.24".into(),
            generated_at_epoch: 12,
            matches_analyzed: 2_000,
            entries: vec![matchup(RankBucket::DiamondPlus, 51)],
        };
        assert_eq!(
            MatchupsSnapshot::from_bytes(&snapshot.to_gzip_bytes().unwrap()).unwrap(),
            snapshot
        );
        let mut broken = snapshot.clone();
        broken.schema_version = 99;
        let error =
            MatchupsSnapshot::from_bytes(&serde_json::to_vec(&broken).unwrap()).unwrap_err();
        assert!(error.to_string().contains("schema 99"), "{error}");

        let index = snapshot.index();
        let pooled = index
            .lookup(
                222,
                Role::Adc,
                QueueType::RankedSolo,
                RankBucket::MasterPlus,
            )
            .unwrap();
        assert_eq!(pooled.fallback_bucket, Some(RankBucket::DiamondPlus));
        let intel = pooled.entry.to_champion_matchup_intel();
        assert_eq!(intel.champion_id, 222);
        assert_eq!(intel.damage_type, DamageType::Ad);
        assert_eq!(intel.weak_counters.len(), 1);
        assert_eq!(intel.weak_counters[0].champion_name, "Caitlyn");
        assert_eq!(intel.weak_counters[0].play, 400);
        assert_eq!(intel.synergies[0].position, Role::Support);
        assert_eq!(intel.synergies[0].score, 0.25);
        assert!(
            index
                .lookup(
                    222,
                    Role::Mid,
                    QueueType::RankedSolo,
                    RankBucket::DiamondPlus
                )
                .is_none()
        );
    }
}
