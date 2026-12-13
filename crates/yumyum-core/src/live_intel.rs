//! Live in-game reads from official Live Client Data and Data Dragon.
//!
//! Every figure is a completed fact already present on `allgamedata`: gold,
//! scoreboard lines, ability ranks, and objective events that have already
//! happened. Nothing here estimates a cooldown or a respawn clock.

use crate::builds::ChampionBuild;
use crate::draft::{DraftEdge, draft_edge};
use crate::game::{QueueType, Role, TeamSide};
use crate::gold::{LiveAbilityLevels, LiveGameState, LiveItem, LivePlayer, find_local_player};

const STEALTH_WARD: u32 = 3340;
const FARSIGHT: u32 = 3363;
const ORACLE: u32 = 3364;
const SHARE_MIN: f32 = 0.03;
const SHARE_MAX: f32 = 0.97;
const GOLD_SCALE: f32 = 3.5;

/// Completed support-quest ward items.
///
/// World Atlas is the starter. Runic Compass and Bounty of Worlds are its
/// upgrades. The older quest finals are included so a previous item set still
/// reminds the support to leave the warding trinket.
const SUPPORT_QUEST_ITEMS: [u32; 6] = [
    3866, // Runic Compass
    3867, // Bounty of Worlds
    3853, // Shard of True Ice
    3857, // Pauldrons of Whiterock
    3860, // Bulwark of the Mountain
    3864, // Black Mist Scythe
];

/// Local pace against the lane opponent, or against a role baseline when no
/// lane pair exists.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveBenchmark {
    pub cs_per_min: f32,
    pub gold_per_min: f32,
    pub kill_participation: f32,
    pub vision_per_min: f32,
    pub opponent_cs_per_min: Option<f32>,
    pub cs_per_min_delta: f32,
    pub opponent_champion: Option<String>,
    pub comparing_opponent: bool,
    pub gpm_delta: f32,
    pub vision_delta: f32,
    pub pace_label: String,
}

/// Next skill point, plus a trinket swap when the local role still holds a ward.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillAndTrinketAdvice {
    pub points_spent: u32,
    pub unspent_points: u32,
    pub level_up_now: bool,
    pub next_skill: Option<char>,
    pub current_ranks: LiveAbilityLevels,
    pub priority: String,
    pub trinket: Option<TrinketSwapHint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrinketSwapHint {
    pub current_trinket_id: u32,
    pub suggested_trinket_id: u32,
    pub suggested_name: String,
    pub reason: String,
}

/// Realized facts that move the in-game win share. Gold is ally minus enemy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveWinInput {
    pub ally_gold_diff: i32,
    pub ally_kill_diff: i32,
    pub ally_turret_diff: i32,
    pub ally_dragon_diff: i32,
    pub ally_baron_diff: i32,
    pub ally_grub_diff: i32,
    pub game_time_secs: f64,
    pub draft_win_prob: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveWinProbability {
    pub ally_share: f32,
    pub enemy_share: f32,
    pub edge: DraftEdge,
    pub summary: String,
}

pub fn role_cs_baseline(role: Role) -> f32 {
    match role {
        Role::Top | Role::Mid | Role::Adc => 7.0,
        Role::Jungle => 6.0,
        Role::Support => 1.2,
        Role::None | Role::All => 7.0,
    }
}

pub fn role_gpm_baseline(role: Role) -> f32 {
    match role {
        Role::Top => 370.0,
        Role::Jungle => 340.0,
        Role::Mid => 380.0,
        Role::Adc => 390.0,
        Role::Support => 250.0,
        Role::None | Role::All => 360.0,
    }
}

pub fn role_vision_baseline(role: Role) -> f32 {
    match role {
        Role::Support => 1.8,
        Role::Jungle => 1.1,
        Role::Mid => 0.7,
        Role::Top => 0.55,
        Role::Adc => 0.5,
        Role::None | Role::All => 0.7,
    }
}

pub fn live_benchmark(
    state: &LiveGameState,
    lane_swaps: &[(usize, usize)],
    local_inventory_gold: u32,
) -> LiveBenchmark {
    let Some(local) = find_local_player(state) else {
        return even_benchmark();
    };
    let minutes = stat_minutes(state.game_time_secs);
    let role = local.position;
    let cs_per_min = local.creep_score as f32 / minutes;
    let (opponent_cs_per_min, opponent_champion, comparing_opponent, cs_per_min_delta) =
        match lane_opponent(state, local, lane_swaps) {
            Some(opponent) => {
                let opp_cs = opponent.creep_score as f32 / minutes;
                (
                    Some(opp_cs),
                    Some(opponent.champion_name.clone()),
                    true,
                    cs_per_min - opp_cs,
                )
            }
            None => (None, None, false, cs_per_min - role_cs_baseline(role)),
        };
    let gold_per_min = gold_per_min(state, local_inventory_gold, minutes);
    let gpm_delta = gold_per_min - role_gpm_baseline(role);
    let vision_per_min = local.ward_score / minutes;
    let vision_delta = vision_per_min - role_vision_baseline(role);
    let ally_kills: u32 = state
        .players
        .iter()
        .filter(|player| player.team == local.team)
        .map(|player| player.kills)
        .sum();
    let kill_participation = if ally_kills > 0 {
        100.0 * (local.kills + local.assists) as f32 / ally_kills as f32
    } else {
        0.0
    };
    let pace_label = pace_label(role, cs_per_min_delta, gpm_delta, vision_delta).to_string();
    LiveBenchmark {
        cs_per_min,
        gold_per_min,
        kill_participation,
        vision_per_min,
        opponent_cs_per_min,
        cs_per_min_delta,
        opponent_champion,
        comparing_opponent,
        gpm_delta,
        vision_delta,
        pace_label,
    }
}

pub fn skill_and_trinket_advice(
    state: &LiveGameState,
    build: Option<&ChampionBuild>,
) -> SkillAndTrinketAdvice {
    let level = state.active_player_level;
    let ranks = state.abilities;
    let points_spent = ranks.points_spent();
    let unspent_points = level.min(18).saturating_sub(points_spent);
    let priority = priority_label(build);
    let order = skill_chars(build.map(|build| build.skill_order.as_str()).unwrap_or(""));
    let next_skill = if followed(&order, ranks) {
        next_from_order(&order, ranks, level)
            .or_else(|| next_from_priority(&priority, ranks, level))
    } else {
        next_from_priority(&priority, ranks, level)
    };
    let role = resolved_role(state, build);
    SkillAndTrinketAdvice {
        points_spent,
        unspent_points,
        level_up_now: unspent_points > 0,
        next_skill,
        current_ranks: ranks,
        priority,
        trinket: trinket_hint(state, role),
    }
}

pub fn live_win_input(
    state: &LiveGameState,
    ally_gold_diff: i32,
    draft_win_prob: Option<f32>,
) -> LiveWinInput {
    let team = find_local_player(state)
        .map(|player| player.team)
        .unwrap_or(TeamSide::Order);
    let objectives = state.objectives;
    LiveWinInput {
        ally_gold_diff,
        ally_kill_diff: kill_diff(state, team),
        ally_turret_diff: side_diff(objectives.order_turrets, objectives.chaos_turrets, team),
        ally_dragon_diff: side_diff(objectives.order_dragons, objectives.chaos_dragons, team),
        ally_baron_diff: side_diff(objectives.order_barons, objectives.chaos_barons, team),
        ally_grub_diff: side_diff(objectives.order_grubs, objectives.chaos_grubs, team),
        game_time_secs: state.game_time_secs,
        draft_win_prob,
    }
}

pub fn live_win_probability(input: LiveWinInput) -> LiveWinProbability {
    let minutes = elapsed_minutes(input.game_time_secs);
    let weight = draft_weight(minutes);
    let draft_logit = input
        .draft_win_prob
        .filter(|prob| prob.is_finite())
        .map(logit)
        .unwrap_or(0.0);
    let gold_signal =
        ((input.ally_gold_diff as f32) / expected_team_gold(minutes)).clamp(-1.5, 1.5);
    let kill_signal = (input.ally_kill_diff as f32 * 0.06).clamp(-0.9, 0.9);
    let turret_signal = (input.ally_turret_diff as f32 * 0.22).clamp(-1.3, 1.3);
    let dragon_signal = (input.ally_dragon_diff as f32 * 0.28).clamp(-1.4, 1.4);
    let baron_signal = (input.ally_baron_diff as f32 * 0.45).clamp(-1.4, 1.4);
    let grub_signal = (input.ally_grub_diff as f32 * 0.07).clamp(-0.5, 0.5);
    let logit_sum = weight * draft_logit
        + GOLD_SCALE * gold_signal
        + kill_signal
        + turret_signal
        + dragon_signal
        + baron_signal
        + grub_signal;
    let raw = if logit_sum.is_finite() {
        1.0 / (1.0 + (-logit_sum).exp())
    } else {
        0.5
    };
    let ally_share = if raw.is_finite() {
        raw.clamp(SHARE_MIN, SHARE_MAX)
    } else {
        0.5
    };
    LiveWinProbability {
        ally_share,
        enemy_share: 1.0 - ally_share,
        edge: draft_edge(ally_share),
        summary: win_summary(&input, weight),
    }
}

fn even_benchmark() -> LiveBenchmark {
    LiveBenchmark {
        cs_per_min: 0.0,
        gold_per_min: 0.0,
        kill_participation: 0.0,
        vision_per_min: 0.0,
        opponent_cs_per_min: None,
        cs_per_min_delta: 0.0,
        opponent_champion: None,
        comparing_opponent: false,
        gpm_delta: 0.0,
        vision_delta: 0.0,
        pace_label: "Even".to_string(),
    }
}

fn stat_minutes(game_time_secs: f64) -> f32 {
    (elapsed_minutes(game_time_secs) as f64).max(1.0) as f32
}

fn elapsed_minutes(game_time_secs: f64) -> f32 {
    if game_time_secs.is_finite() && game_time_secs > 0.0 {
        (game_time_secs / 60.0) as f32
    } else {
        0.0
    }
}

fn gold_per_min(state: &LiveGameState, local_inventory_gold: u32, minutes: f32) -> f32 {
    let starting = if state.queue_type.is_aram() || state.game_mode.eq_ignore_ascii_case("ARAM") {
        1400.0
    } else {
        500.0
    };
    let earned =
        (state.active_player_current_gold + local_inventory_gold as f64 - starting).max(0.0);
    earned as f32 / minutes.max(1.0)
}

fn pace_label(role: Role, cs_delta: f32, gpm_delta: f32, vision_delta: f32) -> &'static str {
    let cs = cs_delta / role_cs_baseline(role).max(1.0);
    let gpm = gpm_delta / role_gpm_baseline(role).max(1.0);
    let vision = vision_delta / role_vision_baseline(role).max(0.25);
    let score = 0.55 * cs + 0.30 * gpm + 0.15 * vision;
    if !score.is_finite() {
        return "Even";
    }
    if score >= 0.06 {
        "Ahead"
    } else if score <= -0.06 {
        "Behind"
    } else {
        "Even"
    }
}

fn is_lane(role: Role) -> bool {
    matches!(
        role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    )
}

fn lanes_comparable(state: &LiveGameState) -> bool {
    if state.queue_type.is_aram() || state.game_mode.eq_ignore_ascii_case("ARAM") {
        return false;
    }
    if matches!(state.queue_type, QueueType::Arena) {
        return false;
    }
    state.players.iter().any(|player| is_lane(player.position))
}

fn lane_rank(role: Role) -> u8 {
    match role {
        Role::Top => 0,
        Role::Jungle => 1,
        Role::Mid => 2,
        Role::Adc => 3,
        Role::Support => 4,
        Role::None | Role::All => 5,
    }
}

fn lane_opponent<'a>(
    state: &'a LiveGameState,
    local: &'a LivePlayer,
    lane_swaps: &[(usize, usize)],
) -> Option<&'a LivePlayer> {
    if !lanes_comparable(state) || !is_lane(local.position) {
        return None;
    }
    let mut order: Vec<&LivePlayer> = state
        .players
        .iter()
        .filter(|player| player.team == TeamSide::Order)
        .collect();
    let mut chaos: Vec<&LivePlayer> = state
        .players
        .iter()
        .filter(|player| player.team == TeamSide::Chaos)
        .collect();
    order.sort_by_key(|player| lane_rank(player.position));
    chaos.sort_by_key(|player| lane_rank(player.position));
    for &(left, right) in lane_swaps {
        if left < chaos.len() && right < chaos.len() {
            chaos.swap(left, right);
        }
    }
    let index = match local.team {
        TeamSide::Order => index_of(&order, local)?,
        TeamSide::Chaos => index_of(&chaos, local)?,
    };
    match local.team {
        TeamSide::Order => chaos.get(index).copied(),
        TeamSide::Chaos => order.get(index).copied(),
    }
}

fn index_of(players: &[&LivePlayer], local: &LivePlayer) -> Option<usize> {
    players
        .iter()
        .position(|player| std::ptr::eq(*player, local))
}

fn priority_label(build: Option<&ChampionBuild>) -> String {
    build
        .map(|build| build.skill_priority.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "QWE".to_string())
}

fn skill_chars(order: &str) -> Vec<char> {
    order
        .chars()
        .filter_map(|ch| {
            let skill = ch.to_ascii_uppercase();
            matches!(skill, 'Q' | 'W' | 'E' | 'R').then_some(skill)
        })
        .collect()
}

fn ranks_from(skills: &[char]) -> LiveAbilityLevels {
    let mut ranks = LiveAbilityLevels::default();
    for skill in skills {
        match skill {
            'Q' => ranks.q += 1,
            'W' => ranks.w += 1,
            'E' => ranks.e += 1,
            'R' => ranks.r += 1,
            _ => {}
        }
    }
    ranks
}

fn followed(order: &[char], ranks: LiveAbilityLevels) -> bool {
    let spent = ranks.points_spent() as usize;
    spent <= order.len() && ranks_from(&order[..spent]) == ranks
}

fn next_from_order(order: &[char], ranks: LiveAbilityLevels, level: u32) -> Option<char> {
    let start = ranks.points_spent() as usize;
    order
        .get(start..)?
        .iter()
        .copied()
        .find(|skill| can_add(ranks, *skill, level))
}

fn next_from_priority(priority: &str, ranks: LiveAbilityLevels, level: u32) -> Option<char> {
    let prefs = skill_chars(priority);
    if let Some(skill) = prefs
        .into_iter()
        .find(|skill| can_add(ranks, *skill, level))
    {
        return Some(skill);
    }
    ['R', 'Q', 'W', 'E']
        .into_iter()
        .find(|skill| can_add(ranks, *skill, level))
}

fn can_add(ranks: LiveAbilityLevels, skill: char, level: u32) -> bool {
    let (current, cap) = match skill {
        'Q' => (ranks.q, basic_cap(level)),
        'W' => (ranks.w, basic_cap(level)),
        'E' => (ranks.e, basic_cap(level)),
        'R' => (ranks.r, ult_cap(level)),
        _ => return false,
    };
    current < cap
}

fn basic_cap(level: u32) -> u32 {
    (level.saturating_add(1) / 2).min(5)
}

fn ult_cap(level: u32) -> u32 {
    match level {
        16.. => 3,
        11.. => 2,
        6.. => 1,
        _ => 0,
    }
}

fn resolved_role(state: &LiveGameState, build: Option<&ChampionBuild>) -> Role {
    if let Some(player) = find_local_player(state)
        && is_lane(player.position)
    {
        return player.position;
    }
    build
        .map(|build| build.role)
        .filter(|role| is_lane(*role))
        .unwrap_or(Role::None)
}

fn local_items(state: &LiveGameState) -> &[LiveItem] {
    find_local_player(state)
        .map(|player| player.items.as_slice())
        .unwrap_or(&[])
}

fn current_trinket(items: &[LiveItem]) -> Option<u32> {
    items.iter().find_map(|item| {
        matches!(item.item_id, STEALTH_WARD | FARSIGHT | ORACLE).then_some(item.item_id)
    })
}

fn owns_support_quest(items: &[LiveItem]) -> bool {
    items
        .iter()
        .any(|item| SUPPORT_QUEST_ITEMS.contains(&item.item_id))
}

fn trinket_name(id: u32) -> &'static str {
    match id {
        ORACLE => "Oracle Lens",
        FARSIGHT => "Farsight Alteration",
        STEALTH_WARD => "Stealth Ward",
        _ => "Trinket",
    }
}

fn trinket_hint(state: &LiveGameState, role: Role) -> Option<TrinketSwapHint> {
    if state.queue_type.is_aram() || state.game_mode.eq_ignore_ascii_case("ARAM") {
        return None;
    }
    let items = local_items(state);
    if current_trinket(items) != Some(STEALTH_WARD) {
        return None;
    }
    let level = state.active_player_level;
    let time = if state.game_time_secs.is_finite() {
        state.game_time_secs
    } else {
        0.0
    };
    let (suggested, reason) = match role {
        Role::Support if owns_support_quest(items) => {
            (ORACLE, "Support quest is done. Swap to Oracle Lens.")
        }
        Role::Support if time >= 600.0 => (ORACLE, "Support past 10:00. Swap to Oracle Lens."),
        Role::Jungle if level >= 6 => (ORACLE, "Jungle at level 6. Swap to Oracle Lens."),
        Role::Jungle if time >= 480.0 => (ORACLE, "Jungle past 8:00. Swap to Oracle Lens."),
        Role::Adc | Role::Mid if level >= 9 => (FARSIGHT, "Level 9. Swap to Farsight Alteration."),
        _ => return None,
    };
    Some(TrinketSwapHint {
        current_trinket_id: STEALTH_WARD,
        suggested_trinket_id: suggested,
        suggested_name: trinket_name(suggested).to_string(),
        reason: reason.to_string(),
    })
}

fn side_diff(order: u32, chaos: u32, team: TeamSide) -> i32 {
    let (ally, enemy) = match team {
        TeamSide::Order => (order, chaos),
        TeamSide::Chaos => (chaos, order),
    };
    ally as i32 - enemy as i32
}

fn kill_diff(state: &LiveGameState, team: TeamSide) -> i32 {
    let mut ally = 0i32;
    let mut enemy = 0i32;
    for player in &state.players {
        let kills = i32::try_from(player.kills).unwrap_or(i32::MAX);
        if player.team == team {
            ally += kills;
        } else {
            enemy += kills;
        }
    }
    ally - enemy
}

fn draft_weight(minutes: f32) -> f32 {
    let x = (minutes / 25.0).clamp(0.0, 1.0);
    let smooth = x * x * (3.0 - 2.0 * x);
    1.0 - smooth
}

fn expected_team_gold(minutes: f32) -> f32 {
    (5.0 * (500.0 + 340.0 * minutes.max(0.0))).max(2500.0)
}

fn logit(prob: f32) -> f32 {
    let prob = prob.clamp(SHARE_MIN, SHARE_MAX);
    (prob / (1.0 - prob)).ln()
}

fn win_summary(input: &LiveWinInput, draft_weight: f32) -> String {
    let mut parts = Vec::new();
    if !gold_is_even(input.ally_gold_diff) {
        parts.push(gold_phrase(input.ally_gold_diff));
    }
    push_count(&mut parts, input.ally_dragon_diff, "Dragon", "Dragons");
    push_count(&mut parts, input.ally_baron_diff, "Baron", "Barons");
    push_count(&mut parts, input.ally_turret_diff, "Turret", "Turrets");
    push_count(&mut parts, input.ally_grub_diff, "Grub", "Grubs");
    if input.ally_kill_diff.abs() >= 3 {
        push_count(&mut parts, input.ally_kill_diff, "Kill", "Kills");
    }
    if parts.is_empty() {
        let draft_still_matters = input
            .draft_win_prob
            .filter(|prob| prob.is_finite())
            .is_some_and(|prob| {
                draft_weight >= 0.25 && draft_edge(prob.clamp(0.0, 1.0)) != DraftEdge::Even
            });
        if draft_still_matters && gold_is_even(input.ally_gold_diff) {
            return "Draft edge · Even gold".to_string();
        }
        return "Even gold".to_string();
    }
    parts.into_iter().take(2).collect::<Vec<_>>().join(" · ")
}

fn push_count(parts: &mut Vec<String>, diff: i32, one: &str, many: &str) {
    if diff != 0 {
        parts.push(count_phrase(diff, one, many));
    }
}

fn count_phrase(diff: i32, one: &str, many: &str) -> String {
    let count = diff.unsigned_abs();
    let label = if count == 1 { one } else { many };
    if diff > 0 {
        format!("{count} {label}")
    } else {
        format!("-{count} {label}")
    }
}

fn gold_phrase(diff: i32) -> String {
    let abs = diff.unsigned_abs();
    let sign = if diff > 0 { "+" } else { "-" };
    if abs >= 1000 {
        format!("Gold {sign}{:.1}k", abs as f32 / 1000.0)
    } else {
        format!("Gold {sign}{abs}")
    }
}

fn gold_is_even(diff: i32) -> bool {
    diff.unsigned_abs() < 500
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::BuildDamageStyle;
    use crate::gold::{LiveItem, LiveObjectiveSummary};

    #[allow(clippy::too_many_arguments)]
    fn player(
        riot_id: &str,
        champion: &str,
        team: TeamSide,
        role: Role,
        kills: u32,
        assists: u32,
        cs: u32,
        wards: f32,
        items: &[(u32, u32)],
    ) -> LivePlayer {
        LivePlayer {
            riot_id: riot_id.into(),
            display_name: riot_id.split('#').next().unwrap_or(riot_id).into(),
            champion_name: champion.into(),
            team,
            position: role,
            level: 10,
            kills,
            deaths: 0,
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

    fn state_with(players: Vec<LivePlayer>, queue: QueueType, mode: &str) -> LiveGameState {
        LiveGameState {
            game_time_secs: 600.0,
            game_mode: mode.into(),
            queue_type: queue,
            active_player_riot_id: "Me#NA1".into(),
            active_player_level: 10,
            active_player_current_gold: 1000.0,
            players,
            abilities: LiveAbilityLevels::default(),
            objectives: LiveObjectiveSummary::default(),
        }
    }

    fn guide(order: &str, priority: &str, role: Role) -> ChampionBuild {
        ChampionBuild {
            champion_id: 1,
            champion_name: "Test".into(),
            role,
            queue: QueueType::RankedSolo,
            opponent_champion_id: None,
            style: BuildDamageStyle::Recommended,
            label: "Test".into(),
            patch: "test".into(),
            wins: 1,
            matches: 2,
            primary_style_id: 8000,
            sub_style_id: 8100,
            perk_ids: vec![],
            stat_shards: vec![],
            summoner_spells: [4, 14],
            skill_order: order.into(),
            skill_priority: priority.into(),
            starting_items: vec![],
            core_items: vec![],
            fourth_options: vec![],
            fifth_options: vec![],
            sixth_options: vec![],
        }
    }

    fn solo(role: Role, cs: u32, wards: f32, items: &[(u32, u32)]) -> LiveGameState {
        let mut state = state_with(
            vec![player(
                "Me#NA1",
                "Jinx",
                TeamSide::Order,
                role,
                0,
                0,
                cs,
                wards,
                items,
            )],
            QueueType::RankedSolo,
            "CLASSIC",
        );
        state.active_player_current_gold = 500.0;
        state
    }

    #[test]
    fn benchmark_matches_the_lane_opponent_and_respects_swaps() {
        let state = state_with(
            vec![
                player(
                    "TopA#NA1",
                    "Garen",
                    TeamSide::Order,
                    Role::Top,
                    2,
                    0,
                    70,
                    4.0,
                    &[],
                ),
                player(
                    "Me#NA1",
                    "Ahri",
                    TeamSide::Order,
                    Role::Mid,
                    3,
                    1,
                    80,
                    12.0,
                    &[],
                ),
                player(
                    "Dar#NA1",
                    "Darius",
                    TeamSide::Chaos,
                    Role::Top,
                    1,
                    0,
                    90,
                    3.0,
                    &[],
                ),
                player(
                    "Ori#NA1",
                    "Orianna",
                    TeamSide::Chaos,
                    Role::Mid,
                    0,
                    0,
                    50,
                    8.0,
                    &[],
                ),
            ],
            QueueType::RankedSolo,
            "CLASSIC",
        );
        let paired = live_benchmark(&state, &[], 500);
        assert!(paired.comparing_opponent);
        assert_eq!(paired.opponent_champion.as_deref(), Some("Orianna"));
        assert!((paired.cs_per_min - 8.0).abs() < 0.01);
        assert_eq!(paired.opponent_cs_per_min, Some(5.0));
        assert!((paired.cs_per_min_delta - 3.0).abs() < 0.01);
        assert!((paired.gold_per_min - 100.0).abs() < 0.1);
        assert!((paired.kill_participation - 80.0).abs() < 0.1);
        assert!((paired.vision_per_min - 1.2).abs() < 0.01);

        let swapped = live_benchmark(&state, &[(0, 1)], 500);
        assert_eq!(swapped.opponent_champion.as_deref(), Some("Darius"));
        assert!((swapped.cs_per_min_delta - (8.0 - 9.0)).abs() < 0.01);
    }

    #[test]
    fn benchmark_uses_the_role_baseline_when_the_lane_is_unmatched() {
        let aram = {
            let mut state = solo(Role::Adc, 20, 2.0, &[]);
            state.queue_type = QueueType::Aram;
            state.game_mode = "ARAM".into();
            state.players.push(player(
                "Other#NA1",
                "Lux",
                TeamSide::Chaos,
                Role::Adc,
                1,
                0,
                40,
                1.0,
                &[],
            ));
            state
        };
        let bench = live_benchmark(&aram, &[], 0);
        assert!(!bench.comparing_opponent);
        assert!(bench.opponent_cs_per_min.is_none());
        assert!(bench.opponent_champion.is_none());
        assert!((bench.cs_per_min - 2.0).abs() < 0.01);
        assert!((bench.cs_per_min_delta - (2.0 - 7.0)).abs() < 0.01);

        let support = solo(Role::Support, 6, 18.0, &[]);
        let support_bench = live_benchmark(&support, &[], 0);
        assert!(!support_bench.comparing_opponent);
        assert!((support_bench.cs_per_min - 0.6).abs() < 0.01);
        assert!((support_bench.cs_per_min_delta - (0.6 - 1.2)).abs() < 0.01);
        assert!(
            (support_bench.vision_delta - (1.8 - role_vision_baseline(Role::Support))).abs() < 0.01
        );
    }

    #[test]
    fn benchmark_pace_labels_follow_role_adjusted_deltas() {
        let inventory = role_gpm_baseline(Role::Adc) as u32 * 10;
        let wards = role_vision_baseline(Role::Adc) * 10.0;
        let even = solo(Role::Adc, 70, wards, &[]);
        let even_bench = live_benchmark(&even, &[], inventory);
        assert_eq!(even_bench.pace_label, "Even");
        assert!(even_bench.gpm_delta.abs() < 0.2);
        assert!(even_bench.cs_per_min_delta.abs() < 0.05);

        let ahead = solo(Role::Adc, 140, wards, &[]);
        assert_eq!(live_benchmark(&ahead, &[], inventory).pace_label, "Ahead");

        let behind = solo(Role::Adc, 10, wards, &[]);
        assert_eq!(live_benchmark(&behind, &[], inventory).pace_label, "Behind");
    }

    #[test]
    fn skill_follows_the_order_and_flags_unspent_points() {
        let mut state = solo(Role::Adc, 80, 5.0, &[(STEALTH_WARD, 1)]);
        state.active_player_level = 12;
        state.abilities = LiveAbilityLevels {
            q: 5,
            w: 3,
            e: 1,
            r: 2,
        };
        let advice =
            skill_and_trinket_advice(&state, Some(&guide("QWEQQRQWQWRWEE", "QWE", Role::Adc)));
        assert_eq!(advice.points_spent, 11);
        assert_eq!(advice.unspent_points, 1);
        assert!(advice.level_up_now);
        assert_eq!(advice.next_skill, Some('W'));
        assert_eq!(advice.priority, "QWE");
        assert_eq!(advice.current_ranks, state.abilities);

        state.abilities = LiveAbilityLevels {
            q: 4,
            w: 3,
            e: 1,
            r: 2,
        };
        state.active_player_level = 10;
        let caught_up =
            skill_and_trinket_advice(&state, Some(&guide("QWEQQRQWQWRWEE", "QWE", Role::Adc)));
        assert_eq!(caught_up.points_spent, 10);
        assert_eq!(caught_up.unspent_points, 0);
        assert!(!caught_up.level_up_now);
        assert!(caught_up.next_skill.is_some());
    }

    #[test]
    fn skill_falls_back_to_priority_when_the_player_diverged_or_the_order_is_illegal() {
        let mut state = solo(Role::Mid, 20, 1.0, &[]);
        state.active_player_level = 2;
        state.abilities = LiveAbilityLevels {
            q: 0,
            w: 0,
            e: 1,
            r: 0,
        };
        let diverged = skill_and_trinket_advice(&state, Some(&guide("QWEQQR", "QWE", Role::Mid)));
        assert_eq!(diverged.next_skill, Some('Q'));

        state.active_player_level = 1;
        state.abilities = LiveAbilityLevels {
            q: 1,
            w: 0,
            e: 0,
            r: 0,
        };
        let capped = skill_and_trinket_advice(&state, Some(&guide("QQQQQ", "QWE", Role::Mid)));
        assert_eq!(capped.unspent_points, 0);
        assert!(!capped.level_up_now);
        assert_eq!(capped.next_skill, Some('W'));
    }

    #[test]
    fn ultimate_respects_level_gates() {
        let mut state = solo(Role::Mid, 40, 2.0, &[]);
        state.abilities = LiveAbilityLevels {
            q: 3,
            w: 1,
            e: 1,
            r: 0,
        };
        state.active_player_level = 5;
        let too_early = skill_and_trinket_advice(&state, Some(&guide("QWEQQR", "QWE", Role::Mid)));
        assert_ne!(too_early.next_skill, Some('R'));
        assert_eq!(too_early.next_skill, Some('W'));

        state.active_player_level = 6;
        let ready = skill_and_trinket_advice(&state, Some(&guide("QWEQQR", "QWE", Role::Mid)));
        assert_eq!(ready.next_skill, Some('R'));
        assert!(ready.level_up_now);

        state.active_player_level = 16;
        state.abilities.r = 3;
        state.abilities.q = 5;
        state.abilities.w = 5;
        state.abilities.e = 5;
        let maxed = skill_and_trinket_advice(&state, Some(&guide("QWEQQR", "QWE", Role::Mid)));
        assert_eq!(maxed.points_spent, 18);
        assert_eq!(maxed.unspent_points, 0);
        assert_eq!(maxed.next_skill, None);
    }

    #[test]
    fn trinket_hints_follow_role_level_quest_and_skip_aram() {
        let mut support = solo(Role::Support, 8, 12.0, &[(STEALTH_WARD, 1), (3865, 1)]);
        support.active_player_level = 4;
        support.game_time_secs = 120.0;
        let starter = skill_and_trinket_advice(&support, None).trinket;
        assert!(starter.is_none());

        support.players[0].items.push(LiveItem {
            item_id: 3866,
            count: 1,
            slot: 2,
        });
        let quest = skill_and_trinket_advice(&support, None)
            .trinket
            .expect("quest upgrade");
        assert_eq!(quest.current_trinket_id, STEALTH_WARD);
        assert_eq!(quest.suggested_trinket_id, ORACLE);
        assert_eq!(quest.suggested_name, "Oracle Lens");
        assert!(quest.reason.contains("quest"));

        support.players[0].items.retain(|item| item.item_id != 3866);
        support.game_time_secs = 600.0;
        let late = skill_and_trinket_advice(&support, None)
            .trinket
            .expect("10:00");
        assert_eq!(late.suggested_trinket_id, ORACLE);

        support.queue_type = QueueType::Aram;
        support.game_mode = "ARAM".into();
        assert!(skill_and_trinket_advice(&support, None).trinket.is_none());

        let mut jungle = solo(Role::Jungle, 50, 8.0, &[(STEALTH_WARD, 1)]);
        jungle.active_player_level = 5;
        jungle.game_time_secs = 100.0;
        assert!(skill_and_trinket_advice(&jungle, None).trinket.is_none());
        jungle.game_time_secs = 480.0;
        assert_eq!(
            skill_and_trinket_advice(&jungle, None)
                .trinket
                .expect("8:00")
                .suggested_trinket_id,
            ORACLE
        );
        jungle.active_player_level = 6;
        jungle.game_time_secs = 100.0;
        assert_eq!(
            skill_and_trinket_advice(&jungle, None)
                .trinket
                .expect("level 6")
                .suggested_trinket_id,
            ORACLE
        );

        let mut adc = solo(Role::Adc, 70, 4.0, &[(STEALTH_WARD, 1)]);
        adc.active_player_level = 8;
        assert!(skill_and_trinket_advice(&adc, None).trinket.is_none());
        adc.active_player_level = 9;
        let farsight = skill_and_trinket_advice(&adc, None)
            .trinket
            .expect("level 9");
        assert_eq!(farsight.suggested_trinket_id, FARSIGHT);
        assert_eq!(farsight.suggested_name, "Farsight Alteration");

        adc.players[0].items[0].item_id = FARSIGHT;
        assert!(skill_and_trinket_advice(&adc, None).trinket.is_none());

        let mut mid = solo(Role::Mid, 70, 6.0, &[(STEALTH_WARD, 1)]);
        mid.active_player_level = 9;
        assert_eq!(
            skill_and_trinket_advice(&mid, None)
                .trinket
                .expect("mid")
                .suggested_trinket_id,
            FARSIGHT
        );

        let mut top = solo(Role::Top, 80, 4.0, &[(STEALTH_WARD, 1)]);
        top.active_player_level = 18;
        top.game_time_secs = 2000.0;
        assert!(skill_and_trinket_advice(&top, None).trinket.is_none());
    }

    #[test]
    fn win_probability_is_symmetric_bounded_and_time_scaled() {
        let even = live_win_probability(LiveWinInput {
            ally_gold_diff: 0,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 0,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 600.0,
            draft_win_prob: None,
        });
        assert!((even.ally_share - 0.5).abs() < 1e-4);
        assert!((even.ally_share + even.enemy_share - 1.0).abs() < 1e-5);
        assert_eq!(even.edge, DraftEdge::Even);
        assert_eq!(even.summary, "Even gold");

        let ahead = LiveWinInput {
            ally_gold_diff: 1800,
            ally_kill_diff: 4,
            ally_turret_diff: 2,
            ally_dragon_diff: 1,
            ally_baron_diff: 1,
            ally_grub_diff: 3,
            game_time_secs: 900.0,
            draft_win_prob: Some(0.64),
        };
        let behind = LiveWinInput {
            ally_gold_diff: -ahead.ally_gold_diff,
            ally_kill_diff: -ahead.ally_kill_diff,
            ally_turret_diff: -ahead.ally_turret_diff,
            ally_dragon_diff: -ahead.ally_dragon_diff,
            ally_baron_diff: -ahead.ally_baron_diff,
            ally_grub_diff: -ahead.ally_grub_diff,
            game_time_secs: ahead.game_time_secs,
            draft_win_prob: Some(0.36),
        };
        let left = live_win_probability(ahead);
        let right = live_win_probability(behind);
        assert!((left.ally_share - right.enemy_share).abs() < 1e-4);
        assert!((left.enemy_share - right.ally_share).abs() < 1e-4);
        assert!((0.03..=0.97).contains(&left.ally_share));
        assert!((0.03..=0.97).contains(&right.ally_share));

        let early = live_win_probability(LiveWinInput {
            ally_gold_diff: 2000,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 0,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 8.0 * 60.0,
            draft_win_prob: None,
        });
        let late = live_win_probability(LiveWinInput {
            game_time_secs: 40.0 * 60.0,
            ..early_input()
        });
        assert!(early.ally_share > late.ally_share);
        assert!(early.ally_share > 0.55);
        assert_eq!(early.edge, DraftEdge::Blue);

        let drafted = live_win_probability(LiveWinInput {
            ally_gold_diff: 0,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 0,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 0.0,
            draft_win_prob: Some(0.70),
        });
        let faded = live_win_probability(LiveWinInput {
            game_time_secs: 30.0 * 60.0,
            draft_win_prob: Some(0.70),
            ..drafted_input()
        });
        assert!(drafted.ally_share > 0.65);
        assert!((faded.ally_share - 0.5).abs() < 0.02);

        let blowout = live_win_probability(LiveWinInput {
            ally_gold_diff: 100_000,
            ally_kill_diff: 40,
            ally_turret_diff: 11,
            ally_dragon_diff: 6,
            ally_baron_diff: 4,
            ally_grub_diff: 6,
            game_time_secs: 600.0,
            draft_win_prob: Some(0.9),
        });
        assert!(blowout.ally_share <= 0.97);
        assert!(blowout.ally_share >= 0.03);
        assert!((blowout.enemy_share - (1.0 - blowout.ally_share)).abs() < 1e-5);
    }

    fn early_input() -> LiveWinInput {
        LiveWinInput {
            ally_gold_diff: 2000,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 0,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 8.0 * 60.0,
            draft_win_prob: None,
        }
    }

    fn drafted_input() -> LiveWinInput {
        LiveWinInput {
            ally_gold_diff: 0,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 0,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 0.0,
            draft_win_prob: Some(0.70),
        }
    }

    #[test]
    fn win_probability_summary_names_the_driver() {
        let lead = live_win_probability(LiveWinInput {
            ally_gold_diff: 2400,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 2,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 20.0 * 60.0,
            draft_win_prob: None,
        });
        assert_eq!(lead.summary, "Gold +2.4k · 2 Dragons");

        let draft = live_win_probability(LiveWinInput {
            ally_gold_diff: 0,
            ally_kill_diff: 0,
            ally_turret_diff: 0,
            ally_dragon_diff: 0,
            ally_baron_diff: 0,
            ally_grub_diff: 0,
            game_time_secs: 0.0,
            draft_win_prob: Some(0.62),
        });
        assert_eq!(draft.summary, "Draft edge · Even gold");

        let faded = live_win_probability(LiveWinInput {
            game_time_secs: 30.0 * 60.0,
            ..drafted_input()
        });
        assert_eq!(faded.summary, "Even gold");
    }

    #[test]
    fn objective_diffs_follow_the_local_team() {
        let mut state = state_with(
            vec![player(
                "Me#NA1",
                "Ahri",
                TeamSide::Chaos,
                Role::Mid,
                2,
                1,
                40,
                3.0,
                &[],
            )],
            QueueType::RankedSolo,
            "CLASSIC",
        );
        state.players.push(player(
            "Them#NA1",
            "Orianna",
            TeamSide::Order,
            Role::Mid,
            5,
            0,
            50,
            2.0,
            &[],
        ));
        state.objectives.order_turrets = 1;
        state.objectives.chaos_turrets = 3;
        state.objectives.order_dragons = 2;
        state.objectives.chaos_dragons = 0;
        let input = live_win_input(&state, -400, None);
        assert_eq!(input.ally_turret_diff, 2);
        assert_eq!(input.ally_dragon_diff, -2);
        assert_eq!(input.ally_kill_diff, 2 - 5);
        assert_eq!(input.ally_gold_diff, -400);
    }
}
