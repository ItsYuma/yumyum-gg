//! Role-calibrated YumYum Score.
//!
//! Each player gets five pillar scores in `0..=100` and a total in `0..=100`.
//! Rank is `1..=n` across the whole game. MVP is the best player on a winning
//! team and ACE is the best player on a losing team. Remakes award neither.
//! The timeline curve is `0.0..=10.0`, with `5.0` an even lane.

use std::cmp::Ordering;

use rustc_hash::FxHashMap;

use crate::{PostGameBadge, Role};

/// Per-minute lane and fight snapshot used by [`compute_score_timeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimelinePlayerFrame {
    pub second: u32,
    pub gold_diff_vs_lane: i32,
    pub cs_diff_vs_lane: i32,
    pub xp_diff_vs_lane: i32,
    pub kills_so_far: u32,
    pub deaths_so_far: u32,
    pub assists_so_far: u32,
}

/// One participant in [`score_match_players`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct YumyumPlayerScoreInput {
    pub role: Role,
    pub team_id: u32,
    pub win: bool,
    pub is_remake: bool,
    pub duration_secs: u32,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub cs: u32,
    pub jungle_cs: u32,
    pub gold: u32,
    pub damage_to_champions: u32,
    pub damage_taken: u32,
    pub damage_mitigated: u32,
    pub total_heal: u32,
    pub total_shield_on_teammates: u32,
    pub vision_score: u32,
    pub control_wards: u32,
    pub wards_killed: u32,
    pub cc_time: u32,
    pub turret_damage: u32,
    pub objective_damage: u32,
    pub solo_kills: u32,
    pub gd15: Option<i32>,
    pub csd15: Option<i32>,
    pub xpd15: Option<i32>,
}

/// Transparent pillar breakdown. `rank` is 1-based across every player passed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct YumyumScoreBreakdown {
    pub total: u32,
    pub rank: u8,
    pub badge: Option<PostGameBadge>,
    pub combat: u8,
    pub economy: u8,
    pub objectives: u8,
    pub vision: u8,
    pub clutch: u8,
}

#[derive(Debug, Clone, Copy, Default)]
struct TeamTotals {
    kills: u32,
    damage: u32,
    gold: u32,
    objective_damage: u32,
    turret_damage: u32,
    heal_shield: u32,
    cc_time: u32,
}

impl TeamTotals {
    fn add(&mut self, player: &YumyumPlayerScoreInput) {
        self.kills = self.kills.saturating_add(player.kills);
        self.damage = self.damage.saturating_add(player.damage_to_champions);
        self.gold = self.gold.saturating_add(player.gold);
        self.objective_damage = self
            .objective_damage
            .saturating_add(player.objective_damage);
        self.turret_damage = self.turret_damage.saturating_add(player.turret_damage);
        self.heal_shield = self.heal_shield.saturating_add(
            player
                .total_heal
                .saturating_add(player.total_shield_on_teammates),
        );
        self.cc_time = self.cc_time.saturating_add(player.cc_time);
    }
}

struct RoleWeights {
    combat: f32,
    economy: f32,
    objectives: f32,
    vision: f32,
    clutch: f32,
}

fn role_weights(role: Role) -> RoleWeights {
    match role {
        Role::Support => RoleWeights {
            combat: 0.22,
            economy: 0.08,
            objectives: 0.16,
            vision: 0.34,
            clutch: 0.20,
        },
        Role::Jungle => RoleWeights {
            combat: 0.24,
            economy: 0.14,
            objectives: 0.28,
            vision: 0.16,
            clutch: 0.18,
        },
        Role::Adc => RoleWeights {
            combat: 0.34,
            economy: 0.28,
            objectives: 0.12,
            vision: 0.06,
            clutch: 0.20,
        },
        Role::Top => RoleWeights {
            combat: 0.24,
            economy: 0.18,
            objectives: 0.22,
            vision: 0.08,
            clutch: 0.28,
        },
        Role::Mid => RoleWeights {
            combat: 0.30,
            economy: 0.16,
            objectives: 0.14,
            vision: 0.10,
            clutch: 0.30,
        },
        Role::None | Role::All => RoleWeights {
            combat: 0.28,
            economy: 0.20,
            objectives: 0.18,
            vision: 0.14,
            clutch: 0.20,
        },
    }
}

/// Scores every player. Output order matches `players`.
///
/// Team shares use that player's team only. A zero team total contributes
/// nothing instead of dividing by zero. Support economy ignores CS, so a
/// warding support is not punished for a low farm line. A win adds three
/// points. A remake adds none and clears MVP and ACE.
pub fn score_match_players(players: &[YumyumPlayerScoreInput]) -> Vec<YumyumScoreBreakdown> {
    if players.is_empty() {
        return Vec::new();
    }
    let mut teams: FxHashMap<u32, TeamTotals> = FxHashMap::default();
    for player in players {
        teams.entry(player.team_id).or_default().add(player);
    }
    let mut breakdowns: Vec<YumyumScoreBreakdown> = players
        .iter()
        .map(|player| {
            let totals = teams.get(&player.team_id).copied().unwrap_or_default();
            score_one(player, &totals)
        })
        .collect();

    let mut order: Vec<usize> = (0..breakdowns.len()).collect();
    order.sort_by(|&left, &right| {
        compare_rank(&breakdowns[left], &breakdowns[right]).then(left.cmp(&right))
    });
    for (place, index) in order.into_iter().enumerate() {
        breakdowns[index].rank = u8::try_from(place + 1).unwrap_or(u8::MAX);
    }
    if !players.iter().any(|player| player.is_remake) {
        award_badges(players, &mut breakdowns);
    }
    breakdowns
}

/// Smooth `0.0..=10.0` score at each frame's `second`.
///
/// The first point is the raw role score. Later points move part of the way
/// toward the new raw value so a one-minute spike cannot jump the whole scale.
/// An even lane with no kills sits at `5.0`. Support CS deficits barely move
/// the curve; ADC CS deficits do.
pub fn compute_score_timeline(frames: &[TimelinePlayerFrame], role: Role) -> Vec<(u32, f32)> {
    const SMOOTHING: f32 = 0.45;
    let mut out = Vec::with_capacity(frames.len());
    let mut previous: Option<f32> = None;
    for frame in frames {
        let raw = raw_timeline_score(frame, role);
        let score = match previous {
            None => raw,
            Some(held) => finite_unit(held + SMOOTHING * (raw - held), 0.0, 10.0),
        };
        previous = Some(score);
        out.push((frame.second, score));
    }
    out
}

fn score_one(player: &YumyumPlayerScoreInput, team: &TeamTotals) -> YumyumScoreBreakdown {
    let weights = role_weights(player.role);
    let combat = 100.0 * combat_score(player, team);
    let economy = 100.0 * economy_score(player, team);
    let objectives = 100.0 * objectives_score(player, team);
    let vision = 100.0 * vision_score(player);
    let clutch = 100.0 * clutch_score(player, team);
    let mut total = weights.combat * combat
        + weights.economy * economy
        + weights.objectives * objectives
        + weights.vision * vision
        + weights.clutch * clutch;
    if player.win && !player.is_remake {
        total += 3.0;
    }
    YumyumScoreBreakdown {
        total: round_u32(total),
        rank: 1,
        badge: None,
        combat: round_u8(combat),
        economy: round_u8(economy),
        objectives: round_u8(objectives),
        vision: round_u8(vision),
        clutch: round_u8(clutch),
    }
}

fn combat_score(player: &YumyumPlayerScoreInput, team: &TeamTotals) -> f32 {
    let takedowns = player.kills.saturating_add(player.assists);
    let kda = takedowns as f32 / (player.deaths as f32 + 1.0);
    let kda_s = unit_cap(kda, 4.5);
    let kp_s = unit_cap(share(takedowns, team.kills), 0.70);
    let damage = share(player.damage_to_champions, team.damage);
    let solo = unit_cap(player.solo_kills as f32, 3.0);
    match player.role {
        Role::Support => 0.60 * kp_s + 0.25 * kda_s + 0.15 * unit_cap(damage, 0.16),
        Role::Jungle => 0.42 * kp_s + 0.28 * kda_s + 0.30 * unit_cap(damage, 0.22),
        Role::Adc => 0.55 * unit_cap(damage, 0.30) + 0.25 * kda_s + 0.20 * kp_s,
        Role::Top => 0.38 * unit_cap(damage, 0.24) + 0.22 * kda_s + 0.18 * kp_s + 0.22 * solo,
        Role::Mid => 0.36 * kp_s + 0.34 * unit_cap(damage, 0.26) + 0.18 * kda_s + 0.12 * solo,
        Role::None | Role::All => 0.34 * kda_s + 0.33 * kp_s + 0.33 * unit_cap(damage, 0.24),
    }
}

fn economy_score(player: &YumyumPlayerScoreInput, team: &TeamTotals) -> f32 {
    let gold_target = match player.role {
        Role::Support => 0.16,
        Role::Adc => 0.26,
        Role::Jungle => 0.20,
        Role::Top | Role::Mid | Role::None | Role::All => 0.22,
    };
    let gold_s = unit_cap(share(player.gold, team.gold), gold_target);
    if player.role == Role::Support {
        return gold_s;
    }
    let cs_target = match player.role {
        Role::Jungle => 6.5,
        Role::Adc => 8.2,
        Role::Top => 7.2,
        Role::Mid => 7.4,
        Role::Support | Role::None | Role::All => 7.0,
    };
    let cs_weight = match player.role {
        Role::Jungle => 0.45,
        Role::Adc => 0.58,
        Role::Top => 0.50,
        Role::Mid => 0.48,
        Role::Support | Role::None | Role::All => 0.50,
    };
    cs_weight * unit_cap(cs_per_min(player), cs_target) + (1.0 - cs_weight) * gold_s
}

fn objectives_score(player: &YumyumPlayerScoreInput, team: &TeamTotals) -> f32 {
    let objective = share(player.objective_damage, team.objective_damage);
    let turret = share(player.turret_damage, team.turret_damage);
    match player.role {
        Role::Jungle => 0.70 * unit_cap(objective, 0.35) + 0.30 * unit_cap(turret, 0.20),
        Role::Top => 0.35 * unit_cap(objective, 0.25) + 0.65 * unit_cap(turret, 0.35),
        Role::Adc => 0.35 * unit_cap(objective, 0.22) + 0.65 * unit_cap(turret, 0.40),
        Role::Support => 0.55 * unit_cap(objective, 0.18) + 0.45 * unit_cap(turret, 0.15),
        Role::Mid => 0.50 * unit_cap(objective, 0.22) + 0.50 * unit_cap(turret, 0.22),
        Role::None | Role::All => 0.50 * unit_cap(objective, 0.25) + 0.50 * unit_cap(turret, 0.25),
    }
}

fn vision_score(player: &YumyumPlayerScoreInput) -> f32 {
    let mins = minutes(player.duration_secs);
    if mins == 0.0 {
        return 0.0;
    }
    let vs_min = player.vision_score as f32 / mins;
    let per_ten = (mins / 10.0).max(0.1);
    let wards = player.control_wards as f32 / per_ten;
    let cleared = player.wards_killed as f32 / per_ten;
    match player.role {
        Role::Support => {
            0.55 * unit_cap(vs_min, 2.2)
                + 0.30 * unit_cap(wards, 2.5)
                + 0.15 * unit_cap(cleared, 1.5)
        }
        Role::Jungle => {
            0.60 * unit_cap(vs_min, 1.15)
                + 0.25 * unit_cap(wards, 1.2)
                + 0.15 * unit_cap(cleared, 1.2)
        }
        Role::Mid => {
            0.70 * unit_cap(vs_min, 0.85)
                + 0.15 * unit_cap(wards, 0.8)
                + 0.15 * unit_cap(cleared, 0.8)
        }
        Role::Adc => 0.80 * unit_cap(vs_min, 0.65) + 0.20 * unit_cap(cleared, 0.6),
        Role::Top => 0.75 * unit_cap(vs_min, 0.60) + 0.25 * unit_cap(wards, 0.5),
        Role::None | Role::All => 0.70 * unit_cap(vs_min, 1.0) + 0.30 * unit_cap(wards, 1.0),
    }
}

fn clutch_score(player: &YumyumPlayerScoreInput, team: &TeamTotals) -> f32 {
    let lane = lane_component(player);
    let deaths = death_discipline(player);
    let takedowns = player.kills.saturating_add(player.assists);
    match player.role {
        Role::Support => 0.50 * utility(player, team) + 0.30 * deaths + 0.20 * lane,
        Role::Top => 0.40 * lane + 0.35 * mitigation(player) + 0.25 * deaths,
        Role::Adc => 0.65 * deaths + 0.35 * lane,
        Role::Jungle => {
            0.40 * deaths + 0.35 * lane + 0.25 * unit_cap(share(takedowns, team.kills), 0.70)
        }
        Role::Mid => {
            0.45 * lane + 0.30 * deaths + 0.25 * unit_cap(share(takedowns, team.kills), 0.65)
        }
        Role::None | Role::All => 0.40 * lane + 0.35 * deaths + 0.25 * mitigation(player),
    }
}

fn lane_component(player: &YumyumPlayerScoreInput) -> f32 {
    let mut sum = 0.0;
    let mut count = 0.0;
    for (diff, scale) in [
        (player.gd15, 1_000),
        (player.csd15, 25),
        (player.xpd15, 500),
    ] {
        let Some(diff) = diff else {
            continue;
        };
        sum += diff_score(diff, scale);
        count += 1.0;
    }
    if count == 0.0 { 0.5 } else { sum / count }
}

fn utility(player: &YumyumPlayerScoreInput, team: &TeamTotals) -> f32 {
    let provided = player
        .total_heal
        .saturating_add(player.total_shield_on_teammates);
    0.60 * unit_cap(share(provided, team.heal_shield), 0.35)
        + 0.40 * unit_cap(share(player.cc_time, team.cc_time), 0.35)
}

fn mitigation(player: &YumyumPlayerScoreInput) -> f32 {
    let denom = player.damage_taken.saturating_add(player.damage_mitigated);
    share(player.damage_mitigated, denom)
}

fn death_discipline(player: &YumyumPlayerScoreInput) -> f32 {
    let mins = minutes(player.duration_secs);
    if mins == 0.0 {
        return 0.0;
    }
    let rate = player.deaths as f32 / mins;
    (1.0 - rate / 0.40).clamp(0.0, 1.0)
}

fn raw_timeline_score(frame: &TimelinePlayerFrame, role: Role) -> f32 {
    let lane_scale = match role {
        Role::Support => 1.15,
        Role::Adc | Role::Top => 2.15,
        Role::Jungle | Role::Mid => 1.75,
        Role::None | Role::All => 1.70,
    };
    finite_unit(
        5.0 + lane_scale * lane_pull(frame, role) + 1.5 * fight_pull(frame, role),
        0.0,
        10.0,
    )
}

fn lane_pull(frame: &TimelinePlayerFrame, role: Role) -> f32 {
    let (gold_w, cs_w, xp_w) = match role {
        Role::Support => (0.20, 0.05, 0.15),
        Role::Jungle => (0.35, 0.20, 0.25),
        Role::Adc => (0.35, 0.40, 0.15),
        Role::Top => (0.40, 0.30, 0.30),
        Role::Mid => (0.35, 0.20, 0.35),
        Role::None | Role::All => (0.34, 0.33, 0.33),
    };
    let pull = gold_w * signed_diff(frame.gold_diff_vs_lane, 1_000.0)
        + cs_w * signed_diff(frame.cs_diff_vs_lane, 30.0)
        + xp_w * signed_diff(frame.xp_diff_vs_lane, 600.0);
    if pull.is_finite() { pull } else { 0.0 }
}

fn fight_pull(frame: &TimelinePlayerFrame, role: Role) -> f32 {
    let minutes = (frame.second as f32 / 60.0).max(0.5);
    if !minutes.is_finite() {
        return 0.0;
    }
    let kills = frame.kills_so_far as f32 / minutes;
    let deaths = frame.deaths_so_far as f32 / minutes;
    let takedowns = (frame.kills_so_far.saturating_add(frame.assists_so_far) as f32) / minutes;
    let raw = match role {
        Role::Support => 0.65 * positive_unit(takedowns, 1.1) - 0.70 * positive_unit(deaths, 0.35),
        Role::Jungle => 0.55 * positive_unit(takedowns, 0.9) - 0.45 * positive_unit(deaths, 0.35),
        Role::Adc => 0.30 * positive_unit(kills, 0.45) - 0.85 * positive_unit(deaths, 0.28),
        Role::Top => 0.45 * positive_unit(kills, 0.40) - 0.40 * positive_unit(deaths, 0.35),
        Role::Mid => 0.50 * positive_unit(takedowns, 0.95) - 0.45 * positive_unit(deaths, 0.32),
        Role::None | Role::All => {
            0.45 * positive_unit(takedowns, 1.0) - 0.45 * positive_unit(deaths, 0.35)
        }
    };
    if raw.is_finite() {
        raw.clamp(-1.5, 1.5)
    } else {
        0.0
    }
}

fn award_badges(players: &[YumyumPlayerScoreInput], scores: &mut [YumyumScoreBreakdown]) {
    let mut teams = Vec::new();
    for player in players {
        if !teams.contains(&player.team_id) {
            teams.push(player.team_id);
        }
    }
    for team_id in teams {
        if let Some(index) = best_on_team(players, scores, team_id, true) {
            scores[index].badge = Some(PostGameBadge::Mvp);
        }
        if let Some(index) = best_on_team(players, scores, team_id, false) {
            scores[index].badge = Some(PostGameBadge::Ace);
        }
    }
}

fn best_on_team(
    players: &[YumyumPlayerScoreInput],
    scores: &[YumyumScoreBreakdown],
    team_id: u32,
    win: bool,
) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, player) in players.iter().enumerate() {
        if player.team_id != team_id || player.win != win {
            continue;
        }
        let replace = match best {
            None => true,
            Some(current) => better_player(&scores[index], index, &scores[current], current),
        };
        if replace {
            best = Some(index);
        }
    }
    best
}

fn better_player(
    left: &YumyumScoreBreakdown,
    left_index: usize,
    right: &YumyumScoreBreakdown,
    right_index: usize,
) -> bool {
    compare_rank(left, right)
        .then(left_index.cmp(&right_index))
        .is_lt()
}

fn compare_rank(left: &YumyumScoreBreakdown, right: &YumyumScoreBreakdown) -> Ordering {
    right
        .total
        .cmp(&left.total)
        .then(right.combat.cmp(&left.combat))
        .then(right.economy.cmp(&left.economy))
        .then(right.objectives.cmp(&left.objectives))
        .then(right.vision.cmp(&left.vision))
        .then(right.clutch.cmp(&left.clutch))
}

fn share(part: u32, total: u32) -> f32 {
    if total == 0 {
        0.0
    } else {
        (part as f32 / total as f32).clamp(0.0, 1.0)
    }
}

fn minutes(duration_secs: u32) -> f32 {
    let mins = duration_secs as f32 / 60.0;
    if mins.is_finite() && mins > 0.0 {
        mins
    } else {
        0.0
    }
}

fn cs_per_min(player: &YumyumPlayerScoreInput) -> f32 {
    let mins = minutes(player.duration_secs);
    if mins == 0.0 {
        0.0
    } else {
        player.cs.saturating_add(player.jungle_cs) as f32 / mins
    }
}

fn unit_cap(value: f32, target: f32) -> f32 {
    if !value.is_finite() || !target.is_finite() || target <= 0.0 {
        0.0
    } else {
        (value / target).clamp(0.0, 1.0)
    }
}

fn diff_score(diff: i32, scale: i32) -> f32 {
    if scale <= 0 {
        return 0.5;
    }
    (0.5 + 0.5 * (diff as f32 / scale as f32)).clamp(0.0, 1.0)
}

fn signed_diff(diff: i32, scale: f32) -> f32 {
    if !scale.is_finite() || scale <= 0.0 {
        0.0
    } else {
        (diff as f32 / scale).clamp(-1.5, 1.5)
    }
}

fn positive_unit(value: f32, scale: f32) -> f32 {
    if !value.is_finite() || !scale.is_finite() || scale <= 0.0 {
        0.0
    } else {
        (value / scale).clamp(0.0, 1.5)
    }
}

fn finite_unit(value: f32, low: f32, high: f32) -> f32 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        5.0_f32.clamp(low, high)
    }
}

fn round_u8(value: f32) -> u8 {
    if !value.is_finite() {
        return 0;
    }
    value.clamp(0.0, 100.0).round() as u8
}

fn round_u32(value: f32) -> u32 {
    if !value.is_finite() {
        return 0;
    }
    value.clamp(0.0, 100.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(role: Role, team: u32, win: bool) -> YumyumPlayerScoreInput {
        YumyumPlayerScoreInput {
            role,
            team_id: team,
            win,
            is_remake: false,
            duration_secs: 1_200,
            kills: 3,
            deaths: 3,
            assists: 5,
            cs: 160,
            jungle_cs: 0,
            gold: 10_000,
            damage_to_champions: 12_000,
            damage_taken: 15_000,
            damage_mitigated: 8_000,
            total_heal: 1_000,
            total_shield_on_teammates: 500,
            vision_score: 20,
            control_wards: 2,
            wards_killed: 2,
            cc_time: 10,
            turret_damage: 2_000,
            objective_damage: 3_000,
            solo_kills: 1,
            gd15: Some(0),
            csd15: Some(0),
            xpd15: Some(0),
        }
    }

    #[test]
    fn role_weights_sum_to_one() {
        for role in [
            Role::Top,
            Role::Jungle,
            Role::Mid,
            Role::Adc,
            Role::Support,
            Role::All,
            Role::None,
        ] {
            let weights = role_weights(role);
            let sum = weights.combat
                + weights.economy
                + weights.objectives
                + weights.vision
                + weights.clutch;
            assert!((sum - 1.0).abs() < 1.0e-5, "{role:?} {sum}");
        }
    }

    #[test]
    fn support_cs_does_not_change_the_score_and_adc_cs_does() {
        let mut low_farm = player(Role::Support, 100, true);
        low_farm.cs = 12;
        let mut high_farm = low_farm;
        high_farm.cs = 280;
        let supports = score_match_players(&[low_farm, high_farm]);
        assert_eq!(supports[0].total, supports[1].total);
        assert_eq!(supports[0].economy, supports[1].economy);
        assert_eq!(supports[0].combat, supports[1].combat);

        let mut low_adc = player(Role::Adc, 100, true);
        low_adc.cs = 20;
        let mut high_adc = low_adc;
        high_adc.cs = 280;
        let adcs = score_match_players(&[low_adc, high_adc]);
        assert!(adcs[1].economy > adcs[0].economy);
        assert!(adcs[1].total > adcs[0].total);

        let mut quiet_vision = player(Role::Support, 100, false);
        quiet_vision.vision_score = 4;
        quiet_vision.control_wards = 0;
        quiet_vision.wards_killed = 0;
        let mut warding = quiet_vision;
        warding.vision_score = 80;
        warding.control_wards = 10;
        warding.wards_killed = 6;
        let vision = score_match_players(&[quiet_vision, warding]);
        assert!(vision[1].vision > vision[0].vision);
        assert!(vision[1].total > vision[0].total);
    }

    #[test]
    fn jungle_objectives_and_a_win_move_the_total() {
        let mut farming = player(Role::Jungle, 100, true);
        farming.objective_damage = 0;
        farming.turret_damage = 0;
        let mut objective = farming;
        objective.objective_damage = 12_000;
        objective.turret_damage = 4_000;
        let junglers = score_match_players(&[farming, objective]);
        assert!(junglers[1].objectives > junglers[0].objectives);
        assert!(junglers[1].total > junglers[0].total);

        let mut anchor_win = player(Role::Top, 100, true);
        anchor_win.damage_to_champions = 30_000;
        anchor_win.gold = 16_000;
        let mut anchor_loss = anchor_win;
        anchor_loss.team_id = 200;
        anchor_loss.win = false;
        let mut winner = player(Role::Mid, 100, true);
        winner.kills = 1;
        winner.deaths = 5;
        winner.assists = 1;
        winner.cs = 80;
        winner.gold = 6_000;
        winner.damage_to_champions = 4_000;
        let mut loser = winner;
        loser.team_id = 200;
        loser.win = false;
        let scored = score_match_players(&[winner, anchor_win, loser, anchor_loss]);
        assert_eq!(scored[0].combat, scored[2].combat);
        assert_eq!(scored[0].economy, scored[2].economy);
        assert_eq!(scored[0].total, scored[2].total + 3);
        assert!(scored[0].total <= 100);
    }

    #[test]
    fn ranks_badges_and_remakes_cover_both_teams() {
        let mut players = Vec::new();
        for (index, role) in Role::LANES.into_iter().enumerate() {
            let mut winner = player(role, 100, true);
            winner.kills = index as u32 + 1;
            winner.damage_to_champions = 8_000 + index as u32 * 2_000;
            players.push(winner);
            let mut loser = player(role, 200, false);
            loser.kills = index as u32;
            loser.damage_to_champions = 7_000 + index as u32 * 1_500;
            players.push(loser);
        }
        let scores = score_match_players(&players);
        assert_eq!(scores.len(), 10);
        let mut ranks: Vec<u8> = scores.iter().map(|score| score.rank).collect();
        ranks.sort_unstable();
        assert_eq!(ranks, (1..=10).collect::<Vec<_>>());
        assert!(scores.iter().all(|score| {
            score.total <= 100
                && score.combat <= 100
                && score.economy <= 100
                && score.objectives <= 100
                && score.vision <= 100
                && score.clutch <= 100
        }));

        let mvp: Vec<_> = scores
            .iter()
            .enumerate()
            .filter(|(_, score)| score.badge == Some(PostGameBadge::Mvp))
            .map(|(index, _)| index)
            .collect();
        let ace: Vec<_> = scores
            .iter()
            .enumerate()
            .filter(|(_, score)| score.badge == Some(PostGameBadge::Ace))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(mvp.len(), 1);
        assert_eq!(ace.len(), 1);
        assert!(players[mvp[0]].win);
        assert!(!players[ace[0]].win);
        let win_best = (0..players.len())
            .filter(|&index| players[index].win)
            .reduce(|best, index| {
                if better_player(&scores[index], index, &scores[best], best) {
                    index
                } else {
                    best
                }
            })
            .unwrap();
        assert_eq!(mvp[0], win_best);

        for player in &mut players {
            player.is_remake = true;
        }
        let remake = score_match_players(&players);
        assert!(remake.iter().all(|score| score.badge.is_none()));
        let mut remake_ranks: Vec<u8> = remake.iter().map(|score| score.rank).collect();
        remake_ranks.sort_unstable();
        assert_eq!(remake_ranks, (1..=10).collect::<Vec<_>>());
        assert!(score_match_players(&[]).is_empty());
    }

    #[test]
    fn zero_duration_does_not_divide_and_earlier_ties_rank_first() {
        let mut quiet = player(Role::Mid, 100, false);
        quiet.duration_secs = 0;
        quiet.cs = 400;
        quiet.vision_score = 90;
        quiet.kills = 0;
        quiet.deaths = 0;
        quiet.assists = 0;
        quiet.gold = 0;
        quiet.damage_to_champions = 0;
        let scored = score_match_players(&[quiet]);
        assert_eq!(scored[0].vision, 0);
        assert_eq!(scored[0].rank, 1);
        assert!(scored[0].total <= 100);

        let tied =
            score_match_players(&[player(Role::Top, 100, true), player(Role::Top, 100, true)]);
        assert_eq!(tied[0].total, tied[1].total);
        assert_eq!(tied[0].rank, 1);
        assert_eq!(tied[1].rank, 2);
        assert_eq!(tied[0].badge, Some(PostGameBadge::Mvp));
        assert!(tied[1].badge.is_none());
    }

    #[test]
    fn timeline_stays_on_a_ten_point_scale_and_smooths_spikes() {
        assert!(compute_score_timeline(&[], Role::Mid).is_empty());
        let even = TimelinePlayerFrame {
            second: 60,
            ..TimelinePlayerFrame::default()
        };
        let even_score = compute_score_timeline(&[even], Role::Adc);
        assert_eq!(even_score[0].0, 60);
        assert!(
            (even_score[0].1 - 5.0).abs() < 1.0e-3,
            "{}",
            even_score[0].1
        );

        let behind = TimelinePlayerFrame {
            second: 600,
            cs_diff_vs_lane: -50,
            ..TimelinePlayerFrame::default()
        };
        let support = compute_score_timeline(&[behind], Role::Support)[0].1;
        let adc = compute_score_timeline(&[behind], Role::Adc)[0].1;
        assert!(support > adc + 0.4, "support {support} adc {adc}");
        assert!(support > 4.5, "{support}");
        assert!(adc >= 0.0 && support <= 10.0);

        let spike = TimelinePlayerFrame {
            second: 120,
            gold_diff_vs_lane: 4_000,
            cs_diff_vs_lane: 50,
            xp_diff_vs_lane: 1_500,
            kills_so_far: 4,
            deaths_so_far: 0,
            assists_so_far: 2,
        };
        let raw = compute_score_timeline(&[spike], Role::Adc)[0].1;
        let smooth = compute_score_timeline(&[even, spike], Role::Adc);
        assert!((smooth[0].1 - 5.0).abs() < 1.0e-3);
        assert!(smooth[1].1 > 5.0 && smooth[1].1 < raw && smooth[1].1 <= 10.0);
        assert!(raw <= 10.0);
    }
}
