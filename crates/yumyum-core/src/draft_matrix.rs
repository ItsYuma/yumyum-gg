//! Compact per-patch pairwise draft matrix.
//!
//! A matrix is JSON, optionally gzip-compressed. The collector writes it and the
//! desktop app loads it from a GitHub release or a local file. No server is involved.

use std::io::{Read, Write};

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::Role;

/// Schema this build reads and writes.
pub const DRAFT_MATRIX_SCHEMA_VERSION: u32 = 1;

/// Games of prior mass pulling a pairwise delta toward zero.
const MATRIX_PRIOR_GAMES: f32 = 60.0;

const GZIP_MAGIC_0: u8 = 0x1f;
const GZIP_MAGIC_1: u8 = 0x8b;

/// One champion in one role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixChampionRole {
    pub champion_id: u32,
    pub role: Role,
    pub wins: u32,
    pub games: u32,
}

/// A sampled pair. Ally rows are canonical `a < b`. Enemy rows are `a` versus `b`,
/// and `wins` counts `a`'s wins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixPair {
    pub a: u32,
    pub b: u32,
    pub wins: u32,
    pub games: u32,
}

/// Wins and games for one indexed key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PairStat {
    pub wins: u32,
    pub games: u32,
}

/// Serializable matrix. Lookup goes through [`DraftMatrixIndex`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftMatrix {
    pub schema_version: u32,
    pub patch: String,
    pub generated_at_epoch: i64,
    pub matches_analyzed: u32,
    pub regions: Vec<String>,
    pub champions: Vec<MatrixChampionRole>,
    pub ally_pairs: Vec<MatrixPair>,
    pub enemy_pairs: Vec<MatrixPair>,
}

/// Patch, sample size, and how many pairs survived indexing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftMatrixSummary {
    pub patch: String,
    pub matches_analyzed: u32,
    pub pair_count: u32,
}

/// O(1) tables built from a [`DraftMatrix`].
#[derive(Debug, Clone)]
pub struct DraftMatrixIndex {
    patch: String,
    matches_analyzed: u32,
    roles: FxHashMap<(u32, Role), PairStat>,
    champions: FxHashMap<u32, PairStat>,
    allies: FxHashMap<(u32, u32), PairStat>,
    enemies: FxHashMap<(u32, u32), PairStat>,
}

impl DraftMatrix {
    /// Gzip when the payload starts with the gzip magic bytes, otherwise plain JSON.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() {
            bail!("draft matrix payload is empty");
        }
        let json = if bytes.len() >= 2 && bytes[0] == GZIP_MAGIC_0 && bytes[1] == GZIP_MAGIC_1 {
            let mut decoder = GzDecoder::new(bytes);
            let mut text = String::new();
            decoder
                .read_to_string(&mut text)
                .context("decompress draft matrix gzip")?;
            text
        } else {
            String::from_utf8(bytes.to_vec()).context("draft matrix is not utf-8 json")?
        };
        let matrix: Self = serde_json::from_str(&json).context("decode draft matrix json")?;
        if matrix.schema_version != DRAFT_MATRIX_SCHEMA_VERSION {
            bail!(
                "draft matrix schema {} is not supported (this build reads schema {DRAFT_MATRIX_SCHEMA_VERSION})",
                matrix.schema_version
            );
        }
        Ok(matrix)
    }

    /// Gzip-compressed JSON, suitable for a GitHub release asset.
    pub fn to_gzip_bytes(&self) -> Result<Vec<u8>> {
        let json = serde_json::to_vec(self).context("encode draft matrix json")?;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&json).context("compress draft matrix")?;
        encoder.finish().context("finish draft matrix gzip")
    }

    pub fn index(&self) -> DraftMatrixIndex {
        DraftMatrixIndex::build(self)
    }
}

impl DraftMatrixIndex {
    pub fn build(matrix: &DraftMatrix) -> Self {
        let mut roles: FxHashMap<(u32, Role), PairStat> = FxHashMap::default();
        let mut champions: FxHashMap<u32, PairStat> = FxHashMap::default();
        for row in &matrix.champions {
            if row.champion_id == 0 || row.games == 0 {
                continue;
            }
            add_stat(
                roles.entry((row.champion_id, row.role)).or_default(),
                row.wins,
                row.games,
            );
            add_stat(
                champions.entry(row.champion_id).or_default(),
                row.wins,
                row.games,
            );
        }

        let mut allies: FxHashMap<(u32, u32), PairStat> = FxHashMap::default();
        for pair in &matrix.ally_pairs {
            let Some((a, b)) = canonical_ally(pair.a, pair.b) else {
                continue;
            };
            if pair.games == 0 {
                continue;
            }
            add_stat(allies.entry((a, b)).or_default(), pair.wins, pair.games);
        }

        let mut enemies: FxHashMap<(u32, u32), PairStat> = FxHashMap::default();
        for pair in &matrix.enemy_pairs {
            if pair.a == 0 || pair.b == 0 || pair.a == pair.b || pair.games == 0 {
                continue;
            }
            add_stat(
                enemies.entry((pair.a, pair.b)).or_default(),
                pair.wins,
                pair.games,
            );
        }

        Self {
            patch: matrix.patch.clone(),
            matches_analyzed: matrix.matches_analyzed,
            roles,
            champions,
            allies,
            enemies,
        }
    }

    pub fn summary(&self) -> DraftMatrixSummary {
        DraftMatrixSummary {
            patch: self.patch.clone(),
            matches_analyzed: self.matches_analyzed,
            pair_count: (self.allies.len() + self.enemies.len()) as u32,
        }
    }

    /// Empirical win rate and games for a champion in a role.
    /// `Role::All` and `Role::None` use the champion's games across roles.
    pub fn champion_role_win_rate(&self, id: u32, role: Role) -> Option<(f32, u32)> {
        let stat = if matches!(role, Role::All | Role::None) {
            self.champions.get(&id)
        } else {
            self.roles.get(&(id, role))
        }?;
        win_rate(stat)
    }

    /// Shrunk excess win rate of an ally pair over `wr_a + wr_b - 0.5`.
    /// The prior is about 60 games, so a short streak cannot outrank a large sample.
    pub fn ally_synergy_delta(&self, a: u32, b: u32) -> Option<(f32, u32)> {
        let (a, b) = canonical_ally(a, b)?;
        let stat = self.allies.get(&(a, b))?;
        let (observed, games) = win_rate(stat)?;
        let expected = (self.champion_wr(a) + self.champion_wr(b) - 0.5).clamp(0.0, 1.0);
        Some((shrink_toward_zero(observed - expected, games), games))
    }

    /// Empirical win rate and games of `a` versus `b` from the pairwise enemy matrix.
    pub fn enemy_win_rate(&self, a: u32, b: u32) -> Option<(f32, u32)> {
        if a == 0 || b == 0 || a == b {
            return None;
        }
        if let Some(stat) = self.enemies.get(&(a, b)) {
            return win_rate(stat);
        }
        if let Some(stat) = self.enemies.get(&(b, a)) {
            let (observed_b, games) = win_rate(stat)?;
            return Some((1.0 - observed_b, games));
        }
        None
    }

    /// Shrunk, anti-symmetric edge of `a` beating `b`. Positive favors `a`.
    pub fn enemy_counter_delta(&self, a: u32, b: u32) -> Option<(f32, u32)> {
        if a == 0 || b == 0 || a == b {
            return None;
        }
        if let Some(stat) = self.enemies.get(&(a, b)) {
            let (observed, games) = win_rate(stat)?;
            let expected = self.counter_expected(a, b);
            return Some((shrink_toward_zero(observed - expected, games), games));
        }
        if let Some(stat) = self.enemies.get(&(b, a)) {
            let (observed_b, games) = win_rate(stat)?;
            let observed_a = 1.0 - observed_b;
            let expected = self.counter_expected(a, b);
            return Some((shrink_toward_zero(observed_a - expected, games), games));
        }
        None
    }

    fn champion_wr(&self, id: u32) -> f32 {
        self.champions
            .get(&id)
            .and_then(win_rate)
            .map(|(rate, _)| rate)
            .unwrap_or(0.5)
    }

    fn counter_expected(&self, a: u32, b: u32) -> f32 {
        (self.champion_wr(a) - self.champion_wr(b) + 0.5).clamp(0.05, 0.95)
    }
}

/// `15.24.1` and `15.24.711.1234` both become `15.24`.
pub fn patch_family(patch: &str) -> String {
    let mut parts = patch
        .trim()
        .split(|c: char| c == '.' || c.is_whitespace())
        .filter(|part| !part.is_empty());
    let Some(major) = parts.next() else {
        return String::new();
    };
    match parts.next() {
        Some(minor) => format!("{major}.{minor}"),
        None => major.to_string(),
    }
}

pub fn same_patch(left: &str, right: &str) -> bool {
    let left = patch_family(left);
    let right = patch_family(right);
    !left.is_empty() && left == right
}

fn canonical_ally(a: u32, b: u32) -> Option<(u32, u32)> {
    if a == 0 || b == 0 || a == b {
        None
    } else if a < b {
        Some((a, b))
    } else {
        Some((b, a))
    }
}

fn add_stat(stat: &mut PairStat, wins: u32, games: u32) {
    stat.wins = stat.wins.saturating_add(wins);
    stat.games = stat.games.saturating_add(games);
}

fn win_rate(stat: &PairStat) -> Option<(f32, u32)> {
    if stat.games == 0 {
        None
    } else {
        Some((stat.wins as f32 / stat.games as f32, stat.games))
    }
}

fn shrink_toward_zero(delta: f32, games: u32) -> f32 {
    if !delta.is_finite() || games == 0 {
        return 0.0;
    }
    let games = games as f32;
    (games / (games + MATRIX_PRIOR_GAMES)) * delta
}

#[cfg(test)]
mod tests {
    use super::*;

    fn champ(id: u32, role: Role, wins: u32, games: u32) -> MatrixChampionRole {
        MatrixChampionRole {
            champion_id: id,
            role,
            wins,
            games,
        }
    }

    fn pair(a: u32, b: u32, wins: u32, games: u32) -> MatrixPair {
        MatrixPair { a, b, wins, games }
    }

    fn balanced_matrix() -> DraftMatrix {
        DraftMatrix {
            schema_version: DRAFT_MATRIX_SCHEMA_VERSION,
            patch: "15.24.1".into(),
            generated_at_epoch: 1_700_000_000,
            matches_analyzed: 8_000,
            regions: vec!["euw1".into(), "kr".into()],
            champions: vec![
                champ(10, Role::Mid, 500, 1000),
                champ(20, Role::Top, 500, 1000),
                champ(30, Role::Adc, 500, 1000),
            ],
            ally_pairs: vec![pair(30, 10, 2, 2), pair(10, 30, 2650, 5000)],
            enemy_pairs: vec![pair(10, 20, 700, 1000)],
        }
    }

    #[test]
    fn gzip_and_plain_json_round_trip() {
        let matrix = balanced_matrix();
        let gzip = matrix.to_gzip_bytes().unwrap();
        assert_eq!(gzip[0], GZIP_MAGIC_0);
        assert_eq!(gzip[1], GZIP_MAGIC_1);
        let decoded = DraftMatrix::from_bytes(&gzip).unwrap();
        assert_eq!(decoded, matrix);

        let plain = serde_json::to_vec(&matrix).unwrap();
        assert_ne!(plain[0], GZIP_MAGIC_0);
        assert_eq!(DraftMatrix::from_bytes(&plain).unwrap(), matrix);
    }

    #[test]
    fn unsupported_schema_is_rejected() {
        let mut matrix = balanced_matrix();
        matrix.schema_version = 99;
        let bytes = serde_json::to_vec(&matrix).unwrap();
        let error = DraftMatrix::from_bytes(&bytes).unwrap_err();
        assert!(error.to_string().contains("schema 99"), "{error}");
    }

    #[test]
    fn shrinkage_keeps_a_two_game_streak_under_a_large_sample() {
        let tiny_only = DraftMatrix {
            ally_pairs: vec![pair(10, 30, 2, 2)],
            ..balanced_matrix()
        }
        .index();
        let large_only = DraftMatrix {
            ally_pairs: vec![pair(10, 30, 2650, 5000)],
            ..balanced_matrix()
        }
        .index();
        let (small, small_games) = tiny_only.ally_synergy_delta(30, 10).unwrap();
        let (large, large_games) = large_only.ally_synergy_delta(10, 30).unwrap();
        assert_eq!(small_games, 2);
        assert_eq!(large_games, 5000);
        assert!(small < 0.02, "tiny streak {small} should shrink toward 0");
        assert!(large > small, "large {large} vs tiny {small}");
        assert!((large - (5000.0 / 5060.0) * 0.03).abs() < 1e-3, "{large}");
    }

    #[test]
    fn enemy_delta_is_anti_symmetric_and_role_rates_resolve() {
        let index = balanced_matrix().index();
        let (forward, games) = index.enemy_counter_delta(10, 20).unwrap();
        let (reverse, reverse_games) = index.enemy_counter_delta(20, 10).unwrap();
        assert_eq!(games, 1000);
        assert_eq!(reverse_games, 1000);
        assert!(forward > 0.1, "{forward}");
        assert!((forward + reverse).abs() < 1e-4, "{forward} vs {reverse}");
        assert!(index.enemy_counter_delta(10, 10).is_none());

        let (rate, role_games) = index.champion_role_win_rate(10, Role::Mid).unwrap();
        assert!((rate - 0.5).abs() < 1e-6);
        assert_eq!(role_games, 1000);
        assert!(index.champion_role_win_rate(10, Role::Jungle).is_none());
        let (overall, overall_games) = index.champion_role_win_rate(10, Role::All).unwrap();
        assert!((overall - 0.5).abs() < 1e-6);
        assert_eq!(overall_games, 1000);

        let summary = index.summary();
        assert_eq!(summary.patch, "15.24.1");
        assert_eq!(summary.matches_analyzed, 8_000);
        assert_eq!(summary.pair_count, 2);
    }

    #[test]
    fn patch_family_keeps_major_minor() {
        assert_eq!(patch_family("15.24.711.1234"), "15.24");
        assert_eq!(patch_family("15.24"), "15.24");
        assert!(same_patch("15.24.1", "15.24.711.1234"));
        assert!(!same_patch("15.23.1", "15.24.1"));
        assert!(!same_patch("", "15.24"));
    }
}
