//! Turn stored match rows into a compact [`yumyum_core::DraftMatrix`].

use std::collections::HashMap;

use yumyum_core::{DRAFT_MATRIX_SCHEMA_VERSION, DraftMatrix, MatrixChampionRole, MatrixPair, Role};

use crate::parse::DraftRow;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Stat {
    wins: u32,
    games: u32,
}

#[derive(Debug, Default)]
pub struct PairTotals {
    champions: HashMap<(u32, Role), Stat>,
    allies: HashMap<(u32, u32), Stat>,
    enemies: HashMap<(u32, u32), Stat>,
    matches: u32,
}

impl PairTotals {
    pub fn add_match(&mut self, rows: &[DraftRow]) {
        if rows.len() != 10 {
            return;
        }
        self.matches = self.matches.saturating_add(1);
        for row in rows {
            if row.champion_id == 0 {
                continue;
            }
            let stat = self
                .champions
                .entry((row.champion_id, row.role))
                .or_default();
            stat.games = stat.games.saturating_add(1);
            if row.win {
                stat.wins = stat.wins.saturating_add(1);
            }
        }

        let mut teams: HashMap<u32, Vec<&DraftRow>> = HashMap::new();
        for row in rows {
            if row.champion_id == 0 {
                continue;
            }
            teams.entry(row.team_id).or_default().push(row);
        }
        for players in teams.values() {
            for left in 0..players.len() {
                for right in (left + 1)..players.len() {
                    let mut a = players[left].champion_id;
                    let mut b = players[right].champion_id;
                    if a == b {
                        continue;
                    }
                    if a > b {
                        std::mem::swap(&mut a, &mut b);
                    }
                    let stat = self.allies.entry((a, b)).or_default();
                    stat.games = stat.games.saturating_add(1);
                    if players[left].win {
                        stat.wins = stat.wins.saturating_add(1);
                    }
                }
            }
        }

        let team_ids: Vec<u32> = teams.keys().copied().collect();
        if team_ids.len() != 2 {
            return;
        }
        let left = &teams[&team_ids[0]];
        let right = &teams[&team_ids[1]];
        for ally in left {
            for enemy in right {
                add_enemy(
                    &mut self.enemies,
                    ally.champion_id,
                    enemy.champion_id,
                    ally.win,
                );
                add_enemy(
                    &mut self.enemies,
                    enemy.champion_id,
                    ally.champion_id,
                    enemy.win,
                );
            }
        }
    }

    pub fn to_matrix(
        &self,
        patch: &str,
        regions: &[String],
        min_pair_games: u32,
        generated_at_epoch: i64,
    ) -> DraftMatrix {
        let mut champions: Vec<MatrixChampionRole> = self
            .champions
            .iter()
            .filter(|(_, stat)| stat.games > 0)
            .map(|((champion_id, role), stat)| MatrixChampionRole {
                champion_id: *champion_id,
                role: *role,
                wins: stat.wins,
                games: stat.games,
            })
            .collect();
        champions.sort_by_key(|row| (row.champion_id, row.role.ugg_int()));
        let ally_pairs = pairs_at_least(&self.allies, min_pair_games);
        let enemy_pairs = pairs_at_least(&self.enemies, min_pair_games);
        DraftMatrix {
            schema_version: DRAFT_MATRIX_SCHEMA_VERSION,
            patch: patch.to_string(),
            generated_at_epoch,
            matches_analyzed: self.matches,
            regions: regions.to_vec(),
            champions,
            ally_pairs,
            enemy_pairs,
        }
    }
}

fn add_enemy(map: &mut HashMap<(u32, u32), Stat>, a: u32, b: u32, win: bool) {
    if a == 0 || b == 0 || a == b {
        return;
    }
    let stat = map.entry((a, b)).or_default();
    stat.games = stat.games.saturating_add(1);
    if win {
        stat.wins = stat.wins.saturating_add(1);
    }
}

fn pairs_at_least(map: &HashMap<(u32, u32), Stat>, min_games: u32) -> Vec<MatrixPair> {
    let mut pairs: Vec<MatrixPair> = map
        .iter()
        .filter(|(_, stat)| stat.games >= min_games)
        .map(|((a, b), stat)| MatrixPair {
            a: *a,
            b: *b,
            wins: stat.wins,
            games: stat.games,
        })
        .collect();
    pairs.sort_by_key(|pair| (pair.a, pair.b));
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u32, role: Role, win: bool, team: u32) -> DraftRow {
        DraftRow {
            champion_id: id,
            role,
            win,
            team_id: team,
            puuid: format!("p{id}"),
        }
    }

    fn sample_match() -> Vec<DraftRow> {
        vec![
            row(30, Role::Top, true, 100),
            row(10, Role::Jungle, true, 100),
            row(11, Role::Mid, true, 100),
            row(12, Role::Adc, true, 100),
            row(13, Role::Support, true, 100),
            row(50, Role::Top, false, 200),
            row(51, Role::Jungle, false, 200),
            row(52, Role::Mid, false, 200),
            row(53, Role::Adc, false, 200),
            row(54, Role::Support, false, 200),
        ]
    }

    #[test]
    fn ally_pairs_are_canonical_and_enemy_wins_follow_the_winner() {
        let mut totals = PairTotals::default();
        totals.add_match(&sample_match());
        let matrix = totals.to_matrix("15.24", &["euw1".into()], 1, 50);
        let ally = matrix
            .ally_pairs
            .iter()
            .find(|pair| pair.a == 10 && pair.b == 30)
            .unwrap();
        assert_eq!(ally.wins, 1);
        assert_eq!(ally.games, 1);
        assert!(matrix.ally_pairs.iter().all(|pair| pair.a < pair.b));
        let favored = matrix
            .enemy_pairs
            .iter()
            .find(|pair| pair.a == 10 && pair.b == 50)
            .unwrap();
        let underdog = matrix
            .enemy_pairs
            .iter()
            .find(|pair| pair.a == 50 && pair.b == 10)
            .unwrap();
        assert_eq!((favored.wins, favored.games), (1, 1));
        assert_eq!((underdog.wins, underdog.games), (0, 1));
    }

    #[test]
    fn min_pair_games_drops_the_noisy_rows() {
        let mut totals = PairTotals::default();
        for _ in 0..14 {
            totals.add_match(&sample_match());
        }
        let noisy = totals.to_matrix("15.24", &[], 15, 1);
        assert!(noisy.ally_pairs.is_empty());
        assert!(noisy.enemy_pairs.is_empty());
        totals.add_match(&sample_match());
        let kept = totals.to_matrix("15.24", &[], 15, 1);
        assert!(kept.ally_pairs.iter().all(|pair| pair.games >= 15));
        assert!(!kept.ally_pairs.is_empty());
        assert_eq!(kept.matches_analyzed, 15);
    }

    #[test]
    fn gzip_export_round_trips_through_core() {
        let mut totals = PairTotals::default();
        totals.add_match(&sample_match());
        let matrix = totals.to_matrix("15.24", &["euw1".into()], 1, 99);
        let bytes = matrix.to_gzip_bytes().unwrap();
        let decoded = yumyum_core::DraftMatrix::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, matrix);
        assert_eq!(decoded.schema_version, DRAFT_MATRIX_SCHEMA_VERSION);
        let index = decoded.index();
        assert!(index.ally_synergy_delta(10, 30).is_some());
        assert!(index.enemy_counter_delta(10, 50).is_some());
    }
}
