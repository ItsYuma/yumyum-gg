//! Turn stored match rows into a compact [`yumyum_core::DraftMatrix`] and the
//! richer meta, build, and matchup snapshots.

use std::collections::HashMap;

use yumyum_core::{
    ANALYTICS_SCHEMA_VERSION, BuildDamageStyle, BuildEntry, BuildQualityMeta, BuildsSnapshot,
    ChampionBuild, ChampionCatalog, DRAFT_MATRIX_SCHEMA_VERSION, DamageType, DraftMatrix,
    ItemOption, MATCHUP_BUILD_MIN_GAMES, MatchupsSnapshot, MatrixChampionRole, MatrixPair,
    MetaBucketSlice, MetaSnapshot, QueueType, RankBucket, RichCounterEntry, RichLaneMetaChampion,
    RichMatchupEntry, RichSynergyEntry, Role, compute_meta_tier, counter_delta_eb,
    empirical_bayes_rate, item_delta_score, synergy_delta_eb, wilson_interval,
};

use crate::items::ItemClassifier;
use crate::parse::{DraftRow, RichMatch, RichParticipant};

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

const RATE_PRIOR: f32 = 40.0;
const SECONDARY_STYLE_SHARE: f32 = 0.10;
const LIST_LIMIT: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SliceKey {
    queue: QueueType,
    bucket: RankBucket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ChampKey {
    queue: QueueType,
    bucket: RankBucket,
    champion_id: u32,
    role: Role,
}

#[derive(Clone)]
struct GameRecord {
    queue: QueueType,
    tier: String,
    duration_secs: u32,
    has_timeline: bool,
    bans: Vec<u32>,
    players: Vec<PlayerRecord>,
}

#[derive(Clone)]
struct PlayerRecord {
    champion_id: u32,
    champion_name: String,
    role: Role,
    team_id: u32,
    win: bool,
    kills: u32,
    deaths: u32,
    assists: u32,
    physical: u32,
    magic: u32,
    true_damage: u32,
    gd15: Option<i32>,
    csd15: Option<i32>,
    xpd15: Option<i32>,
    solo_kill_diff15: Option<i32>,
    opponent_id: u32,
    starting_items: Vec<u32>,
    boots: Option<(u32, u32)>,
    completed: Vec<(u32, u32)>,
    final_items: [u32; 6],
    primary_style_id: u32,
    sub_style_id: u32,
    perk_ids: Vec<u32>,
    stat_shards: Vec<u32>,
    spells: [u32; 2],
    skill_order: String,
    skill_priority: String,
}

#[derive(Clone, Copy)]
struct PlayerRef {
    game: usize,
    player: usize,
}

pub struct AnalyticsBundle {
    pub meta: MetaSnapshot,
    pub builds: BuildsSnapshot,
    pub matchups: MatchupsSnapshot,
}

pub struct AnalyticsAggregator {
    games: Vec<GameRecord>,
    min_build_games: u32,
    min_matchup_games: u32,
}

impl AnalyticsAggregator {
    pub fn new(min_build_games: u32, min_matchup_games: u32) -> Self {
        Self {
            games: Vec::new(),
            min_build_games: min_build_games.max(1),
            min_matchup_games: min_matchup_games.max(1),
        }
    }

    pub fn push(&mut self, game: &RichMatch) {
        let queue = QueueType::from_queue_id(game.queue_id);
        let players = game
            .participants
            .iter()
            .map(|player| player_record(player, game, queue))
            .collect();
        self.games.push(GameRecord {
            queue,
            tier: game.avg_tier.clone(),
            duration_secs: game.duration_secs,
            has_timeline: game.has_timeline,
            bans: game.bans.clone(),
            players,
        });
    }

    pub fn finish(
        &self,
        patch: &str,
        regions: &[String],
        generated_at_epoch: i64,
        champions: &ChampionCatalog,
        items: &ItemClassifier,
    ) -> AnalyticsBundle {
        let matches_analyzed = u32::try_from(self.games.len()).unwrap_or(u32::MAX);
        let timeline_matches_analyzed =
            self.games.iter().filter(|game| game.has_timeline).count() as u32;
        AnalyticsBundle {
            meta: self.meta_snapshot(
                patch,
                regions,
                generated_at_epoch,
                matches_analyzed,
                champions,
            ),
            builds: self.builds_snapshot(
                patch,
                generated_at_epoch,
                matches_analyzed,
                timeline_matches_analyzed,
                champions,
                items,
            ),
            matchups: self.matchups_snapshot(
                patch,
                generated_at_epoch,
                matches_analyzed,
                champions,
                items,
            ),
        }
    }

    fn meta_snapshot(
        &self,
        patch: &str,
        regions: &[String],
        generated_at_epoch: i64,
        matches_analyzed: u32,
        champions: &ChampionCatalog,
    ) -> MetaSnapshot {
        #[derive(Default)]
        struct ChampStat {
            name: String,
            wins: u32,
            games: u32,
            kills: u64,
            deaths: u64,
            assists: u64,
            physical: u64,
            magic: u64,
            true_damage: u64,
            gd_sum: i64,
            gd_n: u32,
            cs_sum: i64,
            cs_n: u32,
        }
        let mut stats: HashMap<ChampKey, ChampStat> = HashMap::new();
        let mut match_counts: HashMap<SliceKey, u32> = HashMap::new();
        let mut ban_counts: HashMap<(SliceKey, u32), u32> = HashMap::new();
        let mut role_slots: HashMap<(SliceKey, Role), u32> = HashMap::new();
        let mut champ_games: HashMap<(SliceKey, u32), u32> = HashMap::new();

        for game in &self.games {
            for bucket in buckets_for(&game.tier) {
                let slice = SliceKey {
                    queue: game.queue,
                    bucket,
                };
                *match_counts.entry(slice).or_default() += 1;
                for ban in &game.bans {
                    *ban_counts.entry((slice, *ban)).or_default() += 1;
                }
                for player in &game.players {
                    if player.champion_id == 0 {
                        continue;
                    }
                    *role_slots.entry((slice, player.role)).or_default() += 1;
                    *champ_games.entry((slice, player.champion_id)).or_default() += 1;
                    let stat = stats
                        .entry(ChampKey {
                            queue: game.queue,
                            bucket,
                            champion_id: player.champion_id,
                            role: player.role,
                        })
                        .or_default();
                    if stat.name.is_empty() {
                        stat.name = player.champion_name.clone();
                    }
                    stat.games = stat.games.saturating_add(1);
                    if player.win {
                        stat.wins = stat.wins.saturating_add(1);
                    }
                    stat.kills = stat.kills.saturating_add(u64::from(player.kills));
                    stat.deaths = stat.deaths.saturating_add(u64::from(player.deaths));
                    stat.assists = stat.assists.saturating_add(u64::from(player.assists));
                    stat.physical = stat.physical.saturating_add(u64::from(player.physical));
                    stat.magic = stat.magic.saturating_add(u64::from(player.magic));
                    stat.true_damage = stat
                        .true_damage
                        .saturating_add(u64::from(player.true_damage));
                    if let Some(gd15) = player.gd15 {
                        stat.gd_sum += i64::from(gd15);
                        stat.gd_n = stat.gd_n.saturating_add(1);
                    }
                    if let Some(csd15) = player.csd15 {
                        stat.cs_sum += i64::from(csd15);
                        stat.cs_n = stat.cs_n.saturating_add(1);
                    }
                }
            }
        }

        let mut grouped: HashMap<SliceKey, Vec<ChampKey>> = HashMap::new();
        for key in stats.keys() {
            grouped
                .entry(SliceKey {
                    queue: key.queue,
                    bucket: key.bucket,
                })
                .or_default()
                .push(*key);
        }
        let mut buckets = Vec::new();
        for (slice, keys) in grouped {
            let matches = match_counts.get(&slice).copied().unwrap_or(0);
            let mut by_role: HashMap<Role, Vec<RichLaneMetaChampion>> = HashMap::new();
            let mut raw_by_role: HashMap<Role, Vec<(f32, f32)>> = HashMap::new();
            let mut prepared = Vec::new();
            for key in keys {
                let Some(stat) = stats.get(&key) else {
                    continue;
                };
                let slots = role_slots.get(&(slice, key.role)).copied().unwrap_or(0);
                let pick_rate = rate(stat.games, slots);
                let ban_rate = rate(
                    ban_counts
                        .get(&(slice, key.champion_id))
                        .copied()
                        .unwrap_or(0),
                    matches,
                );
                let win_rate = rate(stat.wins, stat.games);
                prepared.push((key, pick_rate, ban_rate, win_rate));
                raw_by_role
                    .entry(key.role)
                    .or_default()
                    .push((win_rate, pick_rate));
            }
            let mut lane_stats: HashMap<Role, (f32, f32, f32, f32)> = HashMap::new();
            for (role, rows) in raw_by_role {
                let (mean_wr, std_wr) =
                    mean_std(&rows.iter().map(|(wr, _)| *wr).collect::<Vec<_>>());
                let (mean_pr, std_pr) =
                    mean_std(&rows.iter().map(|(_, pr)| *pr).collect::<Vec<_>>());
                lane_stats.insert(role, (mean_wr, std_wr, mean_pr, std_pr));
            }
            for (key, pick_rate, ban_rate, win_rate) in prepared {
                let Some(stat) = stats.get(&key) else {
                    continue;
                };
                let (mean_wr, std_wr, mean_pr, std_pr) = lane_stats
                    .get(&key.role)
                    .copied()
                    .unwrap_or((0.5, 0.0, 0.0, 0.0));
                let shrunk = empirical_bayes_rate(stat.wins, stat.games, mean_wr, RATE_PRIOR);
                let (low, high) = wilson_interval(stat.wins, stat.games, 1.96);
                let (power, tier) = compute_meta_tier(
                    shrunk, pick_rate, ban_rate, stat.games, mean_wr, std_wr, mean_pr, std_pr,
                );
                let (damage_type, physical_share, magic_share, true_share) =
                    damage_split(stat.physical, stat.magic, stat.true_damage);
                let role_games = champ_games
                    .get(&(slice, key.champion_id))
                    .copied()
                    .unwrap_or(stat.games);
                let lane = RichLaneMetaChampion {
                    champion_id: key.champion_id,
                    champion_name: display_name(champions, key.champion_id, &stat.name),
                    role: key.role,
                    win_rate,
                    pick_rate,
                    ban_rate,
                    role_rate: rate(stat.games, role_games),
                    kda: kda(stat.kills, stat.deaths, stat.assists),
                    play: stat.games,
                    wins: stat.wins,
                    tier,
                    rank: 0,
                    is_rip: tier == 5 && stat.games >= 40,
                    shrunk_win_rate: shrunk,
                    wr_ci_low: low,
                    wr_ci_high: high,
                    presence: pick_rate + ban_rate,
                    power_score: power,
                    damage_type,
                    physical_dmg_share: physical_share,
                    magic_dmg_share: magic_share,
                    true_dmg_share: true_share,
                    avg_gd15: mean_i64(stat.gd_sum, stat.gd_n),
                    avg_csd15: mean_i64(stat.cs_sum, stat.cs_n),
                };
                by_role.entry(key.role).or_default().push(lane);
            }
            let mut lanes = Vec::new();
            let mut roles: Vec<Role> = by_role.keys().copied().collect();
            roles.sort_by_key(|role| role.ugg_int());
            for role in roles {
                let Some(mut rows) = by_role.remove(&role) else {
                    continue;
                };
                rows.sort_by(|left, right| {
                    right
                        .power_score
                        .total_cmp(&left.power_score)
                        .then(right.shrunk_win_rate.total_cmp(&left.shrunk_win_rate))
                        .then(right.play.cmp(&left.play))
                        .then(left.champion_id.cmp(&right.champion_id))
                });
                for (index, row) in rows.iter_mut().enumerate() {
                    row.rank = index as u32 + 1;
                }
                lanes.extend(rows);
            }
            if lanes.is_empty() {
                continue;
            }
            buckets.push(MetaBucketSlice {
                queue: slice.queue,
                rank_bucket: slice.bucket,
                matches_analyzed: matches,
                lanes,
            });
        }
        buckets.sort_by_key(|slice| (slice.queue.queue_id(), slice.rank_bucket.to_u8()));
        MetaSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: patch.to_string(),
            generated_at_epoch,
            matches_analyzed,
            regions: regions.to_vec(),
            buckets,
        }
    }

    fn builds_snapshot(
        &self,
        patch: &str,
        generated_at_epoch: i64,
        matches_analyzed: u32,
        timeline_matches_analyzed: u32,
        champions: &ChampionCatalog,
        items: &ItemClassifier,
    ) -> BuildsSnapshot {
        let mut groups: HashMap<(ChampKey, u32), Vec<PlayerRef>> = HashMap::new();
        for (game_index, game) in self.games.iter().enumerate() {
            for bucket in buckets_for(&game.tier) {
                for (player_index, player) in game.players.iter().enumerate() {
                    if player.champion_id == 0 {
                        continue;
                    }
                    let key = ChampKey {
                        queue: game.queue,
                        bucket,
                        champion_id: player.champion_id,
                        role: player.role,
                    };
                    let reference = PlayerRef {
                        game: game_index,
                        player: player_index,
                    };
                    groups.entry((key, 0)).or_default().push(reference);
                    if player.opponent_id != 0 {
                        groups
                            .entry((key, player.opponent_id))
                            .or_default()
                            .push(reference);
                    }
                }
            }
        }
        let mut entries = Vec::new();
        for ((key, opponent), refs) in groups {
            let needed = if opponent == 0 {
                self.min_build_games
            } else {
                self.min_build_games.max(MATCHUP_BUILD_MIN_GAMES)
            };
            if refs.len() < needed as usize {
                continue;
            }
            if let Some(entry) = self.build_entry(patch, key, opponent, &refs, champions, items) {
                entries.push(entry);
            }
        }
        entries.sort_by_key(|entry| {
            (
                entry.champion_id,
                entry.role.ugg_int(),
                entry.queue.queue_id(),
                entry.rank_bucket.to_u8(),
                entry.opponent_champion_id.unwrap_or(0),
            )
        });
        BuildsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: patch.to_string(),
            generated_at_epoch,
            matches_analyzed,
            timeline_matches_analyzed,
            entries,
        }
    }

    fn build_entry(
        &self,
        patch: &str,
        key: ChampKey,
        opponent: u32,
        refs: &[PlayerRef],
        champions: &ChampionCatalog,
        items: &ItemClassifier,
    ) -> Option<BuildEntry> {
        let players = self.player_slice(refs);
        if players.is_empty() {
            return None;
        }
        let mut styles = style_groups(&players, items);
        if styles.is_empty() {
            return None;
        }
        let (dominant_style, dominant_players) = styles.remove(0);
        let _ = dominant_style;
        let mut builds = vec![champion_build(
            patch,
            key,
            opponent,
            &dominant_players,
            BuildDamageStyle::Recommended,
            champions,
            items,
        )];
        let total = players.len();
        for (style, group) in styles {
            let share = group.len() as f32 / total as f32;
            if share + f32::EPSILON >= SECONDARY_STYLE_SHARE
                && group.len() as u32 >= self.min_build_games
            {
                builds.push(champion_build(
                    patch, key, opponent, &group, style, champions, items,
                ));
            }
        }
        let wins = players.iter().filter(|player| player.win).count() as u32;
        let games = players.len() as u32;
        let (low, high) = wilson_interval(wins, games, 1.96);
        let core_secs = builds
            .first()
            .map(|build| core_seconds(&players, &build.core_items))
            .unwrap_or_default();
        let timeline_matches = refs
            .iter()
            .filter(|reference| self.games[reference.game].has_timeline)
            .count() as u32;
        let duration_sum: u64 = refs
            .iter()
            .map(|reference| u64::from(self.games[reference.game].duration_secs))
            .sum();
        let avg_duration = u32::try_from(duration_sum / u64::from(games.max(1))).unwrap_or(0);
        let name_fallback = players
            .first()
            .map(|player| player.champion_name.as_str())
            .unwrap_or("");
        let _ = display_name(champions, key.champion_id, name_fallback);
        Some(BuildEntry {
            champion_id: key.champion_id,
            role: key.role,
            queue: key.queue,
            rank_bucket: key.bucket,
            opponent_champion_id: (opponent != 0).then_some(opponent),
            builds,
            metadata: BuildQualityMeta {
                sample_matches: games,
                timeline_matches,
                shrunk_win_rate: empirical_bayes_rate(wins, games, 0.5, RATE_PRIOR),
                wr_ci_low: low,
                wr_ci_high: high,
                avg_core_completion_secs: core_secs,
                avg_game_duration_secs: avg_duration,
                fallback_used: None,
            },
        })
    }

    fn player_slice(&self, refs: &[PlayerRef]) -> Vec<&PlayerRecord> {
        refs.iter()
            .map(|reference| &self.games[reference.game].players[reference.player])
            .collect()
    }

    fn matchups_snapshot(
        &self,
        patch: &str,
        generated_at_epoch: i64,
        matches_analyzed: u32,
        champions: &ChampionCatalog,
        items: &ItemClassifier,
    ) -> MatchupsSnapshot {
        #[derive(Default)]
        struct Overall {
            name: String,
            wins: u32,
            games: u32,
            physical: u64,
            magic: u64,
            true_damage: u64,
        }
        #[derive(Default)]
        struct CounterAcc {
            name: String,
            wins: u32,
            games: u32,
            gd_sum: i64,
            gd_n: u32,
            cs_sum: i64,
            cs_n: u32,
            xp_sum: i64,
            xp_n: u32,
            solo_sum: i64,
            solo_n: u32,
        }
        #[derive(Default)]
        struct SynAcc {
            name: String,
            wins: u32,
            games: u32,
        }
        let mut overall: HashMap<ChampKey, Overall> = HashMap::new();
        let mut counters: HashMap<(ChampKey, u32), CounterAcc> = HashMap::new();
        let mut synergies: HashMap<(ChampKey, u32, Role), SynAcc> = HashMap::new();
        for game in &self.games {
            for bucket in buckets_for(&game.tier) {
                for player in &game.players {
                    if player.champion_id == 0 {
                        continue;
                    }
                    let key = ChampKey {
                        queue: game.queue,
                        bucket,
                        champion_id: player.champion_id,
                        role: player.role,
                    };
                    let row = overall.entry(key).or_default();
                    if row.name.is_empty() {
                        row.name = player.champion_name.clone();
                    }
                    row.games = row.games.saturating_add(1);
                    if player.win {
                        row.wins = row.wins.saturating_add(1);
                    }
                    row.physical = row.physical.saturating_add(u64::from(player.physical));
                    row.magic = row.magic.saturating_add(u64::from(player.magic));
                    row.true_damage = row
                        .true_damage
                        .saturating_add(u64::from(player.true_damage));
                    if player.opponent_id != 0 && is_lane(player.role) {
                        let enemy_name = game
                            .players
                            .iter()
                            .find(|other| {
                                other.champion_id == player.opponent_id && other.role == player.role
                            })
                            .map(|other| other.champion_name.as_str())
                            .unwrap_or("");
                        let counter = counters.entry((key, player.opponent_id)).or_default();
                        if counter.name.is_empty() {
                            counter.name = enemy_name.to_string();
                        }
                        counter.games = counter.games.saturating_add(1);
                        if player.win {
                            counter.wins = counter.wins.saturating_add(1);
                        }
                        if let Some(value) = player.gd15 {
                            counter.gd_sum += i64::from(value);
                            counter.gd_n = counter.gd_n.saturating_add(1);
                        }
                        if let Some(value) = player.csd15 {
                            counter.cs_sum += i64::from(value);
                            counter.cs_n = counter.cs_n.saturating_add(1);
                        }
                        if let Some(value) = player.xpd15 {
                            counter.xp_sum += i64::from(value);
                            counter.xp_n = counter.xp_n.saturating_add(1);
                        }
                        if let Some(value) = player.solo_kill_diff15 {
                            counter.solo_sum += i64::from(value);
                            counter.solo_n = counter.solo_n.saturating_add(1);
                        }
                    }
                    if !is_lane(player.role) {
                        continue;
                    }
                    for ally in &game.players {
                        if ally.team_id != player.team_id
                            || ally.champion_id == 0
                            || ally.champion_id == player.champion_id
                            || ally.role == player.role
                            || !is_lane(ally.role)
                        {
                            continue;
                        }
                        let synergy = synergies
                            .entry((key, ally.champion_id, ally.role))
                            .or_default();
                        if synergy.name.is_empty() {
                            synergy.name = ally.champion_name.clone();
                        }
                        synergy.games = synergy.games.saturating_add(1);
                        if player.win {
                            synergy.wins = synergy.wins.saturating_add(1);
                        }
                    }
                }
            }
        }

        let mut by_owner: HashMap<ChampKey, (Vec<RichCounterEntry>, Vec<RichSynergyEntry>)> =
            HashMap::new();
        for ((owner, enemy_id), counter) in counters {
            if counter.games < self.min_matchup_games
                || enemy_id == 0
                || enemy_id == owner.champion_id
            {
                continue;
            }
            let my = overall.get(&owner);
            let enemy_key = ChampKey {
                champion_id: enemy_id,
                ..owner
            };
            let enemy = overall.get(&enemy_key);
            let my_wr = my.map(|row| rate(row.wins, row.games)).unwrap_or(0.5);
            let enemy_wr = enemy.map(|row| rate(row.wins, row.games)).unwrap_or(0.5);
            let (low, high) = wilson_interval(counter.wins, counter.games, 1.96);
            let delta = counter_delta_eb(counter.wins, counter.games, my_wr, enemy_wr, RATE_PRIOR);
            let entry = RichCounterEntry {
                champion_id: enemy_id,
                champion_name: display_name(champions, enemy_id, &counter.name),
                my_win_rate: rate(counter.wins, counter.games),
                counter_win_rate: rate(counter.games.saturating_sub(counter.wins), counter.games),
                delta_win_rate: delta,
                wr_ci_low: low,
                wr_ci_high: high,
                play: counter.games,
                gd15: optional_mean(counter.gd_sum, counter.gd_n),
                csd15: optional_mean(counter.cs_sum, counter.cs_n),
                xpd15: optional_mean(counter.xp_sum, counter.xp_n),
                solo_kill_diff15: optional_mean(counter.solo_sum, counter.solo_n),
            };
            by_owner.entry(owner).or_default().0.push(entry);
        }
        for ((owner, ally_id, ally_role), synergy) in synergies {
            if synergy.games < self.min_matchup_games {
                continue;
            }
            let my = overall.get(&owner);
            let ally_key = ChampKey {
                champion_id: ally_id,
                role: ally_role,
                ..owner
            };
            let ally = overall.get(&ally_key);
            let my_wr = my.map(|row| rate(row.wins, row.games)).unwrap_or(0.5);
            let ally_wr = ally.map(|row| rate(row.wins, row.games)).unwrap_or(0.5);
            let delta = synergy_delta_eb(synergy.wins, synergy.games, my_wr, ally_wr, RATE_PRIOR);
            let entry = RichSynergyEntry {
                champion_id: ally_id,
                champion_name: display_name(champions, ally_id, &synergy.name),
                position: ally_role,
                win_rate: rate(synergy.wins, synergy.games),
                delta_win_rate: delta,
                score: delta,
                play: synergy.games,
            };
            by_owner.entry(owner).or_default().1.push(entry);
        }

        let mut entries = Vec::new();
        for (owner, (mut weak_pool, mut synergy_rows)) in by_owner {
            let Some(row) = overall.get(&owner) else {
                continue;
            };
            weak_pool.sort_by(|left, right| {
                left.delta_win_rate
                    .total_cmp(&right.delta_win_rate)
                    .then(right.play.cmp(&left.play))
                    .then(left.champion_id.cmp(&right.champion_id))
            });
            let mut strong = weak_pool.clone();
            strong.sort_by(|left, right| {
                right
                    .delta_win_rate
                    .total_cmp(&left.delta_win_rate)
                    .then(right.play.cmp(&left.play))
                    .then(left.champion_id.cmp(&right.champion_id))
            });
            let weak_counters: Vec<_> = weak_pool
                .into_iter()
                .filter(|entry| entry.delta_win_rate < 0.0)
                .take(LIST_LIMIT)
                .collect();
            let strong_counters: Vec<_> = strong
                .into_iter()
                .filter(|entry| entry.delta_win_rate > 0.0)
                .take(LIST_LIMIT)
                .collect();
            synergy_rows.sort_by(|left, right| {
                right
                    .delta_win_rate
                    .total_cmp(&left.delta_win_rate)
                    .then(right.play.cmp(&left.play))
                    .then(left.champion_id.cmp(&right.champion_id))
            });
            synergy_rows.truncate(LIST_LIMIT);
            if weak_counters.is_empty() && strong_counters.is_empty() && synergy_rows.is_empty() {
                continue;
            }
            let (damage_type, physical, magic, true_share) =
                damage_split(row.physical, row.magic, row.true_damage);
            let _ = items;
            entries.push(RichMatchupEntry {
                champion_id: owner.champion_id,
                role: owner.role,
                queue: owner.queue,
                rank_bucket: owner.bucket,
                damage_type,
                physical_dmg_share: physical,
                magic_dmg_share: magic,
                true_dmg_share: true_share,
                weak_counters,
                strong_counters,
                synergies: synergy_rows,
            });
        }
        entries.sort_by_key(|entry| {
            (
                entry.champion_id,
                entry.role.ugg_int(),
                entry.queue.queue_id(),
                entry.rank_bucket.to_u8(),
            )
        });
        MatchupsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: patch.to_string(),
            generated_at_epoch,
            matches_analyzed,
            entries,
        }
    }
}

fn player_record(player: &RichParticipant, game: &RichMatch, queue: QueueType) -> PlayerRecord {
    let opponent_id = if queue.is_aram() || !is_lane(player.role) {
        0
    } else {
        game.participants
            .iter()
            .find(|other| {
                other.team_id != player.team_id
                    && other.role == player.role
                    && other.champion_id != 0
            })
            .map(|other| other.champion_id)
            .unwrap_or(0)
    };
    let boots = match (player.boots_item_id, player.boots_secs) {
        (Some(id), Some(secs)) if id != 0 => Some((id, secs)),
        (Some(id), None) if id != 0 => Some((id, 0)),
        _ => None,
    };
    PlayerRecord {
        champion_id: player.champion_id,
        champion_name: player.champion_name.clone(),
        role: player.role,
        team_id: player.team_id,
        win: player.win,
        kills: player.kills,
        deaths: player.deaths,
        assists: player.assists,
        physical: player.physical_damage,
        magic: player.magic_damage,
        true_damage: player.true_damage,
        gd15: player.gd15,
        csd15: player.csd15,
        xpd15: player.xpd15,
        solo_kill_diff15: player.solo_kill_diff15,
        opponent_id,
        starting_items: player.starting_items.clone(),
        boots,
        completed: player.completed_items.clone(),
        final_items: player.items,
        primary_style_id: player.primary_style_id,
        sub_style_id: player.sub_style_id,
        perk_ids: player.perk_ids.clone(),
        stat_shards: player.stat_shards.clone(),
        spells: player.summoner_spells,
        skill_order: player.skill_order.clone(),
        skill_priority: player.skill_priority.clone(),
    }
}

fn buckets_for(tier: &str) -> Vec<RankBucket> {
    const ORDER: [RankBucket; 6] = [
        RankBucket::All,
        RankBucket::GoldPlus,
        RankBucket::PlatinumPlus,
        RankBucket::EmeraldPlus,
        RankBucket::DiamondPlus,
        RankBucket::MasterPlus,
    ];
    if tier.trim().is_empty() || ORDER.iter().all(|bucket| !bucket.includes_tier(tier)) {
        return vec![RankBucket::All];
    }
    ORDER
        .into_iter()
        .filter(|bucket| bucket.includes_tier(tier))
        .collect()
}

fn is_lane(role: Role) -> bool {
    matches!(
        role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    )
}

fn rate(part: u32, total: u32) -> f32 {
    if total == 0 {
        0.0
    } else {
        part as f32 / total as f32
    }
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

fn mean_i64(sum: i64, count: u32) -> f32 {
    if count == 0 {
        0.0
    } else {
        sum as f32 / count as f32
    }
}

fn optional_mean(sum: i64, count: u32) -> Option<f32> {
    (count > 0).then(|| mean_i64(sum, count))
}

fn kda(kills: u64, deaths: u64, assists: u64) -> f32 {
    (kills.saturating_add(assists) as f32) / (deaths.max(1) as f32)
}

fn damage_split(physical: u64, magic: u64, true_damage: u64) -> (DamageType, f32, f32, f32) {
    let total = physical.saturating_add(magic).saturating_add(true_damage);
    if total == 0 {
        return (DamageType::Unknown, 0.0, 0.0, 0.0);
    }
    let physical_share = physical as f32 / total as f32;
    let magic_share = magic as f32 / total as f32;
    let true_share = true_damage as f32 / total as f32;
    let kind = if physical_share >= 0.55 && physical_share > magic_share {
        DamageType::Ad
    } else if magic_share >= 0.55 && magic_share > physical_share {
        DamageType::Ap
    } else if physical_share >= 0.25 && magic_share >= 0.25 {
        DamageType::Mixed
    } else if physical_share >= magic_share {
        DamageType::Ad
    } else {
        DamageType::Ap
    };
    (kind, physical_share, magic_share, true_share)
}

fn display_name(champions: &ChampionCatalog, champion_id: u32, fallback: &str) -> String {
    let named = champions.name(champion_id);
    if named != "Unknown" {
        named.to_string()
    } else if !fallback.is_empty() {
        fallback.to_string()
    } else {
        format!("Champion {champion_id}")
    }
}

fn style_groups<'a>(
    players: &[&'a PlayerRecord],
    items: &ItemClassifier,
) -> Vec<(BuildDamageStyle, Vec<&'a PlayerRecord>)> {
    let mut groups: HashMap<BuildDamageStyle, Vec<&PlayerRecord>> = HashMap::new();
    for player in players {
        groups
            .entry(playstyle(player, items))
            .or_default()
            .push(*player);
    }
    let mut rows: Vec<_> = groups.into_iter().collect();
    rows.sort_by(|left, right| {
        right
            .1
            .len()
            .cmp(&left.1.len())
            .then(win_count(&right.1).cmp(&win_count(&left.1)))
            .then(style_order(left.0).cmp(&style_order(right.0)))
    });
    rows
}

fn playstyle(player: &PlayerRecord, items: &ItemClassifier) -> BuildDamageStyle {
    let ids = item_source(player, items);
    let mut ap = 0;
    let mut ad = 0;
    let mut crit = 0;
    let mut lethality = 0;
    let mut onhit = 0;
    let mut tank = 0;
    for id in ids.iter().take(3) {
        let lean = items.lean(*id);
        ap += u32::from(lean.ap);
        ad += u32::from(lean.ad);
        crit += u32::from(lean.crit);
        lethality += u32::from(lean.lethality);
        onhit += u32::from(lean.onhit);
        tank += u32::from(lean.tank);
    }
    let total = player
        .physical
        .saturating_add(player.magic)
        .saturating_add(player.true_damage);
    let magic_share = if total == 0 {
        0.0
    } else {
        player.magic as f32 / total as f32
    };
    let physical_share = if total == 0 {
        0.0
    } else {
        player.physical as f32 / total as f32
    };
    if onhit > 0 && onhit >= crit && onhit >= lethality {
        return BuildDamageStyle::Onhit;
    }
    if lethality > 0 && lethality > crit {
        return BuildDamageStyle::Lethality;
    }
    if crit > 0 && physical_share + 0.05 >= magic_share {
        return BuildDamageStyle::Crit;
    }
    if tank >= 2 && tank >= ap {
        return BuildDamageStyle::Tank;
    }
    if ap > ad || magic_share >= 0.55 {
        return BuildDamageStyle::Ap;
    }
    if tank >= 2 {
        return BuildDamageStyle::Tank;
    }
    if ad > 0 || physical_share >= 0.45 {
        return BuildDamageStyle::Ad;
    }
    if tank > 0 {
        return BuildDamageStyle::Tank;
    }
    if magic_share > physical_share {
        BuildDamageStyle::Ap
    } else {
        BuildDamageStyle::Ad
    }
}

fn item_source(player: &PlayerRecord, items: &ItemClassifier) -> Vec<u32> {
    if !player.completed.is_empty() {
        return player.completed.iter().map(|(id, _)| *id).collect();
    }
    player
        .final_items
        .into_iter()
        .filter(|id| items.is_legendary(*id))
        .collect()
}

fn champion_build(
    patch: &str,
    key: ChampKey,
    opponent: u32,
    players: &[&PlayerRecord],
    style: BuildDamageStyle,
    champions: &ChampionCatalog,
    items: &ItemClassifier,
) -> ChampionBuild {
    let (core_items, _) = modal_cores(players, items);
    let (primary, sub, perks, shards) = best_page(players);
    let fallback_name = players
        .first()
        .map(|player| player.champion_name.as_str())
        .unwrap_or("");
    ChampionBuild {
        champion_id: key.champion_id,
        champion_name: display_name(champions, key.champion_id, fallback_name),
        role: key.role,
        queue: key.queue,
        opponent_champion_id: (opponent != 0).then_some(opponent),
        style,
        label: if style == BuildDamageStyle::Recommended {
            "Recommended".to_string()
        } else {
            style.label().to_string()
        },
        patch: patch.to_string(),
        wins: win_count(players),
        matches: players.len() as u32,
        primary_style_id: primary,
        sub_style_id: sub,
        perk_ids: perks,
        stat_shards: shards,
        summoner_spells: best_spells(players),
        skill_order: best_text(
            players
                .iter()
                .map(|player| (player.skill_order.clone(), player.win)),
        ),
        skill_priority: best_text(
            players
                .iter()
                .map(|player| (player.skill_priority.clone(), player.win)),
        ),
        starting_items: modal_start(players, items),
        core_items,
        fourth_options: slot_options(players, 3),
        fifth_options: slot_options(players, 4),
        sixth_options: slot_options(players, 5),
    }
}

fn core_seconds(players: &[&PlayerRecord], core_items: &[u32]) -> Vec<u32> {
    core_items
        .iter()
        .map(|item_id| {
            let mut sum = 0u64;
            let mut count = 0u32;
            for player in players {
                if let Some((_, secs)) = player.boots.filter(|(id, _)| id == item_id) {
                    sum += u64::from(secs);
                    count += 1;
                    continue;
                }
                if let Some((_, secs)) = player.completed.iter().find(|(id, _)| id == item_id) {
                    sum += u64::from(*secs);
                    count += 1;
                }
            }
            if count == 0 {
                0
            } else {
                (sum / u64::from(count)) as u32
            }
        })
        .collect()
}

fn modal_cores(players: &[&PlayerRecord], items: &ItemClassifier) -> (Vec<u32>, Vec<u32>) {
    let timed: Vec<&PlayerRecord> = players
        .iter()
        .copied()
        .filter(|player| !player.completed.is_empty())
        .collect();
    let enough = timed.len() >= 5 && timed.len() * 5 >= players.len();
    if enough {
        let mut ids = Vec::new();
        let mut secs = Vec::new();
        for position in 0..3 {
            let Some((id, average)) = modal_position(&timed, position, &ids) else {
                break;
            };
            ids.push(id);
            secs.push(average);
        }
        if let Some((boot, boot_secs)) = modal_boot(&timed)
            && !ids.contains(&boot)
        {
            let mut pairs: Vec<(u32, u32)> = ids.into_iter().zip(secs).collect();
            pairs.push((boot, boot_secs));
            pairs.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));
            ids = pairs.iter().map(|(id, _)| *id).collect();
            secs = pairs.iter().map(|(_, sec)| *sec).collect();
        }
        return (ids, secs);
    }
    let mut freq: HashMap<u32, (u32, u32)> = HashMap::new();
    for player in players {
        for (slot, id) in player.final_items.into_iter().enumerate() {
            if !items.is_legendary(id) {
                continue;
            }
            let entry = freq.entry(id).or_default();
            entry.0 += 1;
            entry.1 += slot as u32;
        }
    }
    let mut ranked: Vec<(u32, u32, u32)> = freq
        .into_iter()
        .map(|(id, (count, slots))| (id, count, slots))
        .collect();
    ranked.sort_by(|left, right| {
        right
            .1
            .cmp(&left.1)
            .then(left.2.cmp(&right.2))
            .then(left.0.cmp(&right.0))
    });
    (
        ranked.into_iter().take(3).map(|(id, _, _)| id).collect(),
        Vec::new(),
    )
}

fn modal_position(players: &[&PlayerRecord], position: usize, used: &[u32]) -> Option<(u32, u32)> {
    let mut counts: HashMap<u32, (u32, u32, u64)> = HashMap::new();
    for player in players {
        let Some((id, secs)) = player.completed.get(position) else {
            continue;
        };
        if *id == 0 || used.contains(id) {
            continue;
        }
        let entry = counts.entry(*id).or_default();
        entry.0 += 1;
        if player.win {
            entry.1 += 1;
        }
        entry.2 += u64::from(*secs);
    }
    let (id, (games, _, secs_sum)) = counts.into_iter().max_by(|left, right| {
        left.1
            .0
            .cmp(&right.1.0)
            .then(left.1.1.cmp(&right.1.1))
            .then(right.0.cmp(&left.0))
    })?;
    let average = if games == 0 {
        0
    } else {
        (secs_sum / u64::from(games)) as u32
    };
    Some((id, average))
}

fn modal_boot(players: &[&PlayerRecord]) -> Option<(u32, u32)> {
    let mut counts: HashMap<u32, (u32, u64)> = HashMap::new();
    for player in players {
        let Some((id, secs)) = player.boots else {
            continue;
        };
        let entry = counts.entry(id).or_default();
        entry.0 += 1;
        entry.1 += u64::from(secs);
    }
    let (id, (games, secs_sum)) = counts
        .into_iter()
        .max_by(|left, right| left.1.0.cmp(&right.1.0).then(right.0.cmp(&left.0)))?;
    Some((
        id,
        if games == 0 {
            0
        } else {
            (secs_sum / u64::from(games)) as u32
        },
    ))
}

fn modal_start(players: &[&PlayerRecord], items: &ItemClassifier) -> Vec<u32> {
    let timed: Vec<Vec<u32>> = players
        .iter()
        .filter(|player| !player.starting_items.is_empty())
        .map(|player| player.starting_items.clone())
        .collect();
    let use_timeline = !timed.is_empty() && timed.len() * 5 >= players.len();
    let rows = if use_timeline {
        timed
    } else {
        players
            .iter()
            .map(|player| {
                let mut kept = Vec::new();
                for id in player.final_items {
                    if items.counts_as_starting(id) && (items.is_potion(id) || !kept.contains(&id))
                    {
                        kept.push(id);
                    }
                }
                kept
            })
            .filter(|row| !row.is_empty())
            .collect()
    };
    let mut counts: HashMap<Vec<u32>, u32> = HashMap::new();
    for row in rows {
        *counts.entry(row).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|left, right| left.1.cmp(&right.1).then(right.0.cmp(&left.0)))
        .map(|(row, _)| row)
        .unwrap_or_default()
}

fn slot_options(players: &[&PlayerRecord], slot: usize) -> Vec<ItemOption> {
    let mut reached_wins = 0u32;
    let mut reached_games = 0u32;
    let mut tallies: HashMap<u32, (u32, u32)> = HashMap::new();
    for player in players {
        let Some((item_id, _)) = player.completed.get(slot) else {
            continue;
        };
        if *item_id == 0 {
            continue;
        }
        reached_games += 1;
        let win = u32::from(player.win);
        reached_wins += win;
        let entry = tallies.entry(*item_id).or_default();
        entry.1 += 1;
        entry.0 += win;
    }
    if reached_games == 0 {
        return Vec::new();
    }
    let baseline = reached_wins as f32 / reached_games as f32;
    let mut options: Vec<(f32, ItemOption)> = tallies
        .into_iter()
        .map(|(item_id, (wins, games))| {
            (
                item_delta_score(wins, games, baseline, RATE_PRIOR),
                ItemOption {
                    item_id,
                    wins,
                    matches: games,
                },
            )
        })
        .collect();
    options.sort_by(|left, right| {
        right
            .0
            .total_cmp(&left.0)
            .then(right.1.matches.cmp(&left.1.matches))
            .then(left.1.item_id.cmp(&right.1.item_id))
    });
    options
        .into_iter()
        .take(6)
        .map(|(_, option)| option)
        .collect()
}

struct RunePageCount {
    primary_style_id: u32,
    sub_style_id: u32,
    perk_ids: Vec<u32>,
    stat_shards: Vec<u32>,
    wins: u32,
    games: u32,
}

fn best_page(players: &[&PlayerRecord]) -> (u32, u32, Vec<u32>, Vec<u32>) {
    let mut pages: HashMap<String, RunePageCount> = HashMap::new();
    for player in players {
        let key = format!(
            "{}:{}:{:?}:{:?}",
            player.primary_style_id, player.sub_style_id, player.perk_ids, player.stat_shards
        );
        let entry = pages.entry(key).or_insert_with(|| RunePageCount {
            primary_style_id: player.primary_style_id,
            sub_style_id: player.sub_style_id,
            perk_ids: player.perk_ids.clone(),
            stat_shards: player.stat_shards.clone(),
            wins: 0,
            games: 0,
        });
        entry.games += 1;
        if player.win {
            entry.wins += 1;
        }
    }
    pages
        .into_values()
        .max_by(|left, right| {
            wilson_interval(left.wins, left.games, 1.96)
                .0
                .total_cmp(&wilson_interval(right.wins, right.games, 1.96).0)
                .then(left.games.cmp(&right.games))
        })
        .map(|page| {
            (
                page.primary_style_id,
                page.sub_style_id,
                page.perk_ids,
                page.stat_shards,
            )
        })
        .unwrap_or((0, 0, Vec::new(), Vec::new()))
}

fn best_spells(players: &[&PlayerRecord]) -> [u32; 2] {
    let mut pages: HashMap<(u32, u32), (u32, u32)> = HashMap::new();
    for player in players {
        let mut pair = player.spells;
        pair.sort_unstable();
        let entry = pages.entry((pair[0], pair[1])).or_default();
        entry.1 += 1;
        if player.win {
            entry.0 += 1;
        }
    }
    pages
        .into_iter()
        .max_by(|left, right| {
            wilson_interval(left.1.0, left.1.1, 1.96)
                .0
                .total_cmp(&wilson_interval(right.1.0, right.1.1, 1.96).0)
                .then(left.1.1.cmp(&right.1.1))
        })
        .map(|(pair, _)| [pair.0, pair.1])
        .unwrap_or([0, 0])
}

fn best_text(values: impl Iterator<Item = (String, bool)>) -> String {
    let mut counts: HashMap<String, (u32, u32)> = HashMap::new();
    for (text, win) in values {
        if text.is_empty() {
            continue;
        }
        let entry = counts.entry(text).or_default();
        entry.1 += 1;
        if win {
            entry.0 += 1;
        }
    }
    counts
        .into_iter()
        .max_by(|left, right| {
            left.1
                .1
                .cmp(&right.1.1)
                .then(left.1.0.cmp(&right.1.0))
                .then(left.0.cmp(&right.0))
        })
        .map(|(text, _)| text)
        .unwrap_or_default()
}

fn win_count(players: &[&PlayerRecord]) -> u32 {
    players.iter().filter(|player| player.win).count() as u32
}

fn style_order(style: BuildDamageStyle) -> u8 {
    match style {
        BuildDamageStyle::Recommended => 0,
        BuildDamageStyle::Ap => 1,
        BuildDamageStyle::Ad => 2,
        BuildDamageStyle::Crit => 3,
        BuildDamageStyle::Lethality => 4,
        BuildDamageStyle::Onhit => 5,
        BuildDamageStyle::Tank => 6,
        BuildDamageStyle::Pro => 7,
    }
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

    fn catalog() -> yumyum_core::ChampionCatalog {
        yumyum_core::ChampionCatalog::from_entries(vec![
            yumyum_core::ChampionInfo::new(103, "Ahri", "Ahri"),
            yumyum_core::ChampionInfo::new(134, "Syndra", "Syndra"),
            yumyum_core::ChampionInfo::new(61, "Orianna", "Orianna"),
            yumyum_core::ChampionInfo::new(32, "Amumu", "Amumu"),
            yumyum_core::ChampionInfo::new(222, "Jinx", "Jinx"),
        ])
    }

    fn participant(
        id: u8,
        champion: u32,
        name: &str,
        role: Role,
        team: u32,
        win: bool,
    ) -> crate::parse::RichParticipant {
        crate::parse::RichParticipant {
            participant_id: id,
            champion_id: champion,
            champion_name: name.into(),
            role,
            team_id: team,
            win,
            champ_level: 16,
            total_damage: 10_000,
            ..crate::parse::RichParticipant::default()
        }
    }

    fn finish(aggregator: &AnalyticsAggregator) -> AnalyticsBundle {
        aggregator.finish(
            "15.24",
            &["euw1".into()],
            50,
            &catalog(),
            &crate::items::ItemClassifier::fallback(),
        )
    }

    #[test]
    fn meta_snapshot_scores_rank_buckets_damage_and_lane_deltas() {
        let mut aggregator = AnalyticsAggregator::new(20, 15);
        for index in 0..10 {
            let ahri_wins = index < 7;
            let mut ahri = participant(1, 103, "Ahri", Role::Mid, 100, ahri_wins);
            ahri.kills = 5;
            ahri.deaths = 2;
            ahri.assists = 7;
            ahri.magic_damage = 8_000;
            ahri.physical_damage = 2_000;
            ahri.true_damage = 0;
            ahri.total_damage = 10_000;
            ahri.gd15 = Some(150);
            ahri.csd15 = Some(8);
            let mut syndra = participant(2, 134, "Syndra", Role::Mid, 200, !ahri_wins);
            syndra.magic_damage = 7_000;
            syndra.physical_damage = 2_000;
            syndra.total_damage = 9_000;
            syndra.gd15 = Some(-150);
            aggregator.push(&crate::parse::RichMatch {
                queue_id: 420,
                duration_secs: 1_800,
                patch: "15.24".into(),
                bans: if index < 4 { vec![103] } else { Vec::new() },
                participants: vec![ahri, syndra],
                avg_tier: "DIAMOND".into(),
                has_timeline: true,
                ..crate::parse::RichMatch::default()
            });
        }
        let bundle = finish(&aggregator);
        let diamond = bundle
            .meta
            .buckets
            .iter()
            .find(|slice| {
                slice.rank_bucket == RankBucket::DiamondPlus && slice.queue == QueueType::RankedSolo
            })
            .unwrap();
        assert_eq!(diamond.matches_analyzed, 10);
        let ahri = diamond
            .lanes
            .iter()
            .find(|lane| lane.champion_id == 103)
            .unwrap();
        assert_eq!(ahri.role, Role::Mid);
        assert_eq!(ahri.rank, 1);
        assert!((ahri.win_rate - 0.7).abs() < 1.0e-4);
        assert!(ahri.wr_ci_low < ahri.win_rate && ahri.win_rate < ahri.wr_ci_high);
        assert!((ahri.shrunk_win_rate - 0.54).abs() < 0.02);
        assert!((ahri.pick_rate - 0.5).abs() < 1.0e-4);
        assert!((ahri.ban_rate - 0.4).abs() < 1.0e-4);
        assert!((ahri.role_rate - 1.0).abs() < 1.0e-4);
        assert!((ahri.kda - 6.0).abs() < 1.0e-4);
        assert_eq!(ahri.damage_type, DamageType::Ap);
        assert!((ahri.magic_dmg_share - 0.8).abs() < 1.0e-4);
        assert!((ahri.avg_gd15 - 150.0).abs() < 1.0e-3);
        assert!(
            bundle
                .meta
                .buckets
                .iter()
                .any(|slice| slice.rank_bucket == RankBucket::GoldPlus)
        );
        assert!(bundle.meta.buckets.iter().all(|slice| {
            slice.rank_bucket != RankBucket::MasterPlus
                || slice.lanes.iter().all(|lane| lane.champion_id != 103)
        }));
        let gzip = bundle.meta.to_gzip_bytes().unwrap();
        assert_eq!(
            yumyum_core::MetaSnapshot::from_bytes(&gzip).unwrap(),
            bundle.meta
        );
    }

    fn jinx(
        win: bool,
        completed: Vec<(u32, u32)>,
        opponent_team_champ: u32,
    ) -> crate::parse::RichMatch {
        let mut player = participant(1, 222, "Jinx", Role::Adc, 100, win);
        player.physical_damage = 20_000;
        player.magic_damage = 1_000;
        player.total_damage = 21_000;
        player.starting_items = vec![1055, 2003];
        player.completed_items = completed;
        player.primary_style_id = 8000;
        player.sub_style_id = 8100;
        player.perk_ids = vec![8005];
        player.stat_shards = vec![5005];
        player.summoner_spells = [4, 12];
        player.skill_order = "QWEQQRQWQWRWWEEERE".into();
        player.skill_priority = "QWE".into();
        let enemy = participant(2, opponent_team_champ, "Enemy", Role::Adc, 200, !win);
        crate::parse::RichMatch {
            queue_id: 420,
            duration_secs: 1_800,
            patch: "15.24".into(),
            participants: vec![player, enemy],
            avg_tier: "DIAMOND".into(),
            has_timeline: true,
            ..crate::parse::RichMatch::default()
        }
    }

    #[test]
    fn builds_separate_archetypes_score_slot_deltas_and_override_matchups() {
        let items = crate::items::ItemClassifier::fallback();
        let mut situational = AnalyticsAggregator::new(20, 15);
        for index in 0..100 {
            situational.push(&jinx(
                index < 60,
                vec![(3031, 600), (3036, 800), (3094, 1_000), (3026, 1_200)],
                51,
            ));
        }
        for _ in 0..4 {
            situational.push(&jinx(
                true,
                vec![(3031, 600), (3036, 800), (3094, 1_000), (3072, 1_200)],
                51,
            ));
        }
        for index in 0..100 {
            situational.push(&jinx(
                index < 40,
                vec![(3031, 600), (3036, 800), (3094, 1_000), (3065, 1_200)],
                51,
            ));
        }
        for _ in 0..200 {
            situational.push(&jinx(
                true,
                vec![(3031, 600), (3036, 800), (3094, 1_000)],
                51,
            ));
        }
        let bundle = situational.finish("15.24", &["euw1".into()], 50, &catalog(), &items);
        let entry = bundle
            .builds
            .entries
            .iter()
            .find(|entry| {
                entry.champion_id == 222
                    && entry.rank_bucket == RankBucket::All
                    && entry.opponent_champion_id.is_none()
            })
            .unwrap();
        let recommended = entry
            .builds
            .iter()
            .find(|build| build.style == BuildDamageStyle::Recommended)
            .unwrap();
        assert_eq!(recommended.core_items, vec![3031, 3036, 3094]);
        assert_eq!(recommended.starting_items, vec![1055, 2003]);
        assert_eq!(recommended.fourth_options[0].item_id, 3026);
        assert_eq!(recommended.fourth_options[1].item_id, 3072);
        assert!((recommended.fourth_options[1].win_rate() - 100.0).abs() < 1.0e-3);
        assert!((recommended.fourth_options[0].win_rate() - 60.0).abs() < 1.0e-3);
        let baseline = 104.0 / 204.0;
        let overall = 304.0 / 404.0;
        assert!(item_delta_score(60, 100, baseline, 40.0) > item_delta_score(4, 4, baseline, 40.0));
        assert!(item_delta_score(4, 4, overall, 40.0) > item_delta_score(60, 100, overall, 40.0));

        let mut archetypes = AnalyticsAggregator::new(8, 15);
        for _ in 0..30 {
            let mut game = jinx(true, vec![(3089, 700), (3135, 900), (3157, 1_100)], 99);
            game.participants[0].champion_id = 103;
            game.participants[0].champion_name = "Ahri".into();
            game.participants[0].role = Role::Mid;
            game.participants[0].magic_damage = 20_000;
            game.participants[0].physical_damage = 1_000;
            game.participants[1].role = Role::Mid;
            archetypes.push(&game);
        }
        for _ in 0..10 {
            let mut game = jinx(true, vec![(3072, 700), (3026, 900), (3065, 1_100)], 99);
            game.participants[0].champion_id = 103;
            game.participants[0].champion_name = "Ahri".into();
            game.participants[0].role = Role::Mid;
            game.participants[0].physical_damage = 20_000;
            game.participants[0].magic_damage = 1_000;
            game.participants[1].role = Role::Mid;
            archetypes.push(&game);
        }
        let styles = archetypes.finish("15.24", &[], 1, &catalog(), &items);
        let ahri = styles
            .builds
            .entries
            .iter()
            .find(|entry| {
                entry.champion_id == 103
                    && entry.opponent_champion_id.is_none()
                    && entry.rank_bucket == RankBucket::All
            })
            .unwrap();
        assert!(
            ahri.builds
                .iter()
                .any(|build| build.style == BuildDamageStyle::Recommended
                    && build.core_items.contains(&3089))
        );
        assert!(
            ahri.builds.iter().any(
                |build| build.style == BuildDamageStyle::Ad && build.core_items.contains(&3072)
            )
        );

        let mut matchups = AnalyticsAggregator::new(10, 15);
        for _ in 0..50 {
            matchups.push(&jinx(
                true,
                vec![(3031, 600), (3036, 800), (3094, 1_000)],
                22,
            ));
        }
        for _ in 0..40 {
            matchups.push(&jinx(true, vec![(3072, 500), (3031, 700), (3036, 900)], 51));
        }
        let overrides = matchups.finish("15.24", &[], 1, &catalog(), &items);
        let general = overrides
            .builds
            .entries
            .iter()
            .find(|entry| {
                entry.champion_id == 222
                    && entry.opponent_champion_id.is_none()
                    && entry.rank_bucket == RankBucket::All
            })
            .unwrap();
        let specific = overrides
            .builds
            .entries
            .iter()
            .find(|entry| {
                entry.champion_id == 222
                    && entry.opponent_champion_id == Some(51)
                    && entry.rank_bucket == RankBucket::All
            })
            .unwrap();
        assert_eq!(general.builds[0].core_items[0], 3031);
        assert_eq!(specific.builds[0].core_items[0], 3072);
        assert!(specific.metadata.sample_matches >= yumyum_core::MATCHUP_BUILD_MIN_GAMES);
        let gzip = overrides.builds.to_gzip_bytes().unwrap();
        assert_eq!(
            yumyum_core::BuildsSnapshot::from_bytes(&gzip).unwrap(),
            overrides.builds
        );
    }

    #[test]
    fn matchups_rank_counters_and_synergies_by_shrunk_delta() {
        let mut aggregator = AnalyticsAggregator::new(20, 30);
        let push_pair = |aggregator: &mut AnalyticsAggregator,
                         enemy: u32,
                         enemy_name: &str,
                         ahri_wins: bool,
                         gd15: i32,
                         solo: i32,
                         ally: u32,
                         ally_name: &str,
                         ally_role: Role| {
            let mut ahri = participant(1, 103, "Ahri", Role::Mid, 100, ahri_wins);
            ahri.magic_damage = 9_000;
            ahri.physical_damage = 1_000;
            ahri.total_damage = 10_000;
            ahri.gd15 = Some(gd15);
            ahri.csd15 = Some(gd15 / 25);
            ahri.xpd15 = Some(gd15);
            ahri.solo_kill_diff15 = Some(solo);
            let mut foe = participant(2, enemy, enemy_name, Role::Mid, 200, !ahri_wins);
            foe.gd15 = Some(-gd15);
            foe.csd15 = Some(-gd15 / 25);
            foe.xpd15 = Some(-gd15);
            foe.solo_kill_diff15 = Some(-solo);
            let ally_player = participant(3, ally, ally_name, ally_role, 100, ahri_wins);
            aggregator.push(&crate::parse::RichMatch {
                queue_id: 420,
                duration_secs: 1_700,
                patch: "15.24".into(),
                participants: vec![ahri, foe, ally_player],
                avg_tier: "EMERALD".into(),
                has_timeline: true,
                ..crate::parse::RichMatch::default()
            });
        };
        for _ in 0..6 {
            push_pair(
                &mut aggregator,
                134,
                "Syndra",
                true,
                -500,
                -1,
                32,
                "Amumu",
                Role::Jungle,
            );
        }
        for _ in 0..24 {
            push_pair(
                &mut aggregator,
                134,
                "Syndra",
                false,
                -500,
                -1,
                113,
                "Sejuani",
                Role::Jungle,
            );
        }
        for _ in 0..24 {
            push_pair(
                &mut aggregator,
                61,
                "Orianna",
                true,
                400,
                1,
                32,
                "Amumu",
                Role::Jungle,
            );
        }
        for _ in 0..6 {
            push_pair(
                &mut aggregator,
                61,
                "Orianna",
                false,
                400,
                1,
                113,
                "Sejuani",
                Role::Jungle,
            );
        }
        for index in 0..30 {
            let syndra_wins = index < 15;
            let syndra = participant(1, 134, "Syndra", Role::Mid, 100, syndra_wins);
            let fodder = participant(2, 99, "Fodder", Role::Mid, 200, !syndra_wins);
            aggregator.push(&crate::parse::RichMatch {
                queue_id: 420,
                duration_secs: 1_600,
                patch: "15.24".into(),
                participants: vec![syndra, fodder],
                avg_tier: "EMERALD".into(),
                ..crate::parse::RichMatch::default()
            });
        }
        for _ in 0..15 {
            let orianna = participant(1, 61, "Orianna", Role::Mid, 100, true);
            let fodder = participant(2, 99, "Fodder", Role::Mid, 200, false);
            aggregator.push(&crate::parse::RichMatch {
                queue_id: 420,
                duration_secs: 1_600,
                patch: "15.24".into(),
                participants: vec![orianna, fodder],
                avg_tier: "EMERALD".into(),
                ..crate::parse::RichMatch::default()
            });
        }
        for _ in 0..15 {
            let orianna = participant(1, 61, "Orianna", Role::Mid, 100, false);
            let fodder = participant(2, 99, "Fodder", Role::Mid, 200, true);
            aggregator.push(&crate::parse::RichMatch {
                queue_id: 420,
                duration_secs: 1_600,
                patch: "15.24".into(),
                participants: vec![orianna, fodder],
                avg_tier: "EMERALD".into(),
                ..crate::parse::RichMatch::default()
            });
        }
        for _ in 0..30 {
            let amumu = participant(1, 32, "Amumu", Role::Jungle, 100, false);
            let other = participant(2, 99, "Fodder", Role::Mid, 100, false);
            aggregator.push(&crate::parse::RichMatch {
                queue_id: 420,
                duration_secs: 1_600,
                patch: "15.24".into(),
                participants: vec![amumu, other],
                avg_tier: "EMERALD".into(),
                ..crate::parse::RichMatch::default()
            });
        }
        let bundle = finish(&aggregator);
        let ahri = bundle
            .matchups
            .entries
            .iter()
            .find(|entry| entry.champion_id == 103 && entry.rank_bucket == RankBucket::EmeraldPlus)
            .unwrap();
        assert_eq!(ahri.damage_type, DamageType::Ap);
        assert_eq!(ahri.weak_counters[0].champion_id, 134);
        assert!(ahri.weak_counters[0].delta_win_rate < 0.0);
        assert!((ahri.weak_counters[0].gd15.unwrap() - (-500.0)).abs() < 1.0e-3);
        assert!((ahri.weak_counters[0].solo_kill_diff15.unwrap() - (-1.0)).abs() < 1.0e-3);
        assert_eq!(ahri.strong_counters[0].champion_id, 61);
        assert!(ahri.strong_counters[0].delta_win_rate > 0.0);
        assert!(ahri.weak_counters[0].wr_ci_low < ahri.weak_counters[0].my_win_rate);
        assert_eq!(ahri.synergies[0].champion_id, 32);
        assert!(ahri.synergies[0].delta_win_rate > 0.0);
        assert_eq!(ahri.synergies[0].position, Role::Jungle);
        let gzip = bundle.matchups.to_gzip_bytes().unwrap();
        assert_eq!(
            yumyum_core::MatchupsSnapshot::from_bytes(&gzip).unwrap(),
            bundle.matchups
        );
    }
}
