use crate::{ItemCatalog, QueueType, Role, TeamSide};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveItem {
    pub item_id: u32,
    pub count: u32,
    pub slot: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LivePlayer {
    pub riot_id: String,
    pub display_name: String,
    pub champion_name: String,
    pub team: TeamSide,
    pub position: Role,
    pub level: u32,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub creep_score: u32,
    pub ward_score: f32,
    pub is_dead: bool,
    pub items: Vec<LiveItem>,
}

/// Ranks of the local player's basic abilities and ultimate.
///
/// Missing `abilities` on the Live Client payload stay at zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LiveAbilityLevels {
    pub q: u32,
    pub w: u32,
    pub e: u32,
    pub r: u32,
}

impl LiveAbilityLevels {
    pub fn points_spent(self) -> u32 {
        self.q
            .saturating_add(self.w)
            .saturating_add(self.e)
            .saturating_add(self.r)
    }
}

/// Objectives already taken by each side.
///
/// Counts come from completed Live Client events. Respawn clocks are not derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LiveObjectiveSummary {
    pub order_turrets: u32,
    pub chaos_turrets: u32,
    pub order_inhibs: u32,
    pub chaos_inhibs: u32,
    pub order_dragons: u32,
    pub chaos_dragons: u32,
    pub order_barons: u32,
    pub chaos_barons: u32,
    pub order_heralds: u32,
    pub chaos_heralds: u32,
    pub order_grubs: u32,
    pub chaos_grubs: u32,
}

/// Normalized snapshot from Riot's official Live Client Data API
/// (`https://127.0.0.1:2999/liveclientdata/allgamedata`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveGameState {
    pub game_time_secs: f64,
    pub game_mode: String,
    pub queue_type: QueueType,
    pub active_player_riot_id: String,
    pub active_player_level: u32,
    pub active_player_current_gold: f64,
    pub players: Vec<LivePlayer>,
    #[serde(default)]
    pub abilities: LiveAbilityLevels,
    #[serde(default)]
    pub objectives: LiveObjectiveSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneGoldDiff {
    pub role: Role,
    pub order_player: String,
    pub order_champion: String,
    pub order_gold: u32,
    pub chaos_player: String,
    pub chaos_champion: String,
    pub chaos_gold: u32,
    /// `ally_gold - enemy_gold` from the local player's perspective.
    pub ally_diff: i32,
    /// `order_gold - chaos_gold`.
    pub order_diff: i32,
    pub is_local_lane: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoldDiffSnapshot {
    pub game_time_secs: f64,
    pub local_team: TeamSide,
    pub order_total_gold: u32,
    pub chaos_total_gold: u32,
    pub ally_total_gold: u32,
    pub enemy_total_gold: u32,
    /// `ally_total_gold - enemy_total_gold`.
    pub team_gold_diff: i32,
    pub lanes: Vec<LaneGoldDiff>,
    /// Estimated local Gold/min using `currentGold + localInventoryGold - startingGold`.
    pub local_gold_per_min: f32,
    pub local_cs_per_min: f32,
    pub local_kill_participation: f32,
    pub local_vision_per_min: f32,
    pub local_level: u32,
}

/// Exact U.GG realized inventory gold formula:
/// `sum((itemDb[itemID]?.gold.total || 0) * (count || 1))`.
#[inline]
pub fn compute_player_inventory_gold(items: &[LiveItem], catalog: &ItemCatalog) -> u32 {
    items
        .iter()
        .map(|it| catalog.total_gold(it.item_id) * it.count.max(1))
        .sum()
}

/// Computes realized Team Gold Diff, Lane-by-Lane Gold Diff, and local live stats
/// strictly from official Live Client Data (`allgamedata`) + Data Dragon `ItemCatalog`.
pub fn compute_gold_diff(
    state: &LiveGameState,
    catalog: &ItemCatalog,
    lane_swaps: &[(usize, usize)],
) -> Option<GoldDiffSnapshot> {
    if state.players.is_empty() {
        return None;
    }

    let local_player = find_local_player(state);
    let local_team = local_player.map_or(TeamSide::Order, |p| p.team);

    let mut order_players: Vec<(&LivePlayer, u32)> = Vec::with_capacity(5);
    let mut chaos_players: Vec<(&LivePlayer, u32)> = Vec::with_capacity(5);
    let mut order_total_gold = 0u32;
    let mut chaos_total_gold = 0u32;
    let mut local_inventory_gold = 0u32;
    let mut ally_team_kills = 0u32;

    for p in &state.players {
        let gold = compute_player_inventory_gold(&p.items, catalog);
        if p.team == local_team {
            ally_team_kills += p.kills;
        }
        if let Some(lp) = local_player
            && std::ptr::eq(lp, p)
        {
            local_inventory_gold = gold;
        }
        match p.team {
            TeamSide::Order => {
                order_total_gold += gold;
                order_players.push((p, gold));
            }
            TeamSide::Chaos => {
                chaos_total_gold += gold;
                chaos_players.push((p, gold));
            }
        }
    }

    // Sort both teams into canonical lane order when Riot fills `position` (TOP..SUP);
    // otherwise preserve array order (ARAM / Arena / custom modes).
    let has_positions = order_players.iter().any(|(p, _)| {
        matches!(
            p.position,
            Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
        )
    });
    if has_positions {
        let lane_rank = |r: Role| match r {
            Role::Top => 0,
            Role::Jungle => 1,
            Role::Mid => 2,
            Role::Adc => 3,
            Role::Support => 4,
            _ => 5,
        };
        order_players.sort_by_key(|(p, _)| lane_rank(p.position));
        chaos_players.sort_by_key(|(p, _)| lane_rank(p.position));
    }

    // Apply any user-requested manual enemy lane swaps.
    for &(a, b) in lane_swaps {
        if a < chaos_players.len() && b < chaos_players.len() {
            chaos_players.swap(a, b);
        }
    }

    let pair_count = order_players.len().min(chaos_players.len());
    let mut lanes = Vec::with_capacity(pair_count);
    for i in 0..pair_count {
        let (op, og) = order_players[i];
        let (cp, cg) = chaos_players[i];
        let order_diff = og as i32 - cg as i32;
        let ally_diff = match local_team {
            TeamSide::Order => order_diff,
            TeamSide::Chaos => -order_diff,
        };
        let is_local_lane =
            local_player.is_some_and(|lp| std::ptr::eq(lp, op) || std::ptr::eq(lp, cp));
        let role = if op.position != Role::None && op.position != Role::All {
            op.position
        } else if cp.position != Role::None && cp.position != Role::All {
            cp.position
        } else {
            Role::LANES.get(i).copied().unwrap_or(Role::None)
        };
        lanes.push(LaneGoldDiff {
            role,
            order_player: op.display_name.clone(),
            order_champion: op.champion_name.clone(),
            order_gold: og,
            chaos_player: cp.display_name.clone(),
            chaos_champion: cp.champion_name.clone(),
            chaos_gold: cg,
            ally_diff,
            order_diff,
            is_local_lane,
        });
    }

    let (ally_total_gold, enemy_total_gold) = match local_team {
        TeamSide::Order => (order_total_gold, chaos_total_gold),
        TeamSide::Chaos => (chaos_total_gold, order_total_gold),
    };
    let team_gold_diff = ally_total_gold as i32 - enemy_total_gold as i32;

    let minutes = (state.game_time_secs / 60.0).max(1.0) as f32;
    let starting_gold =
        if state.queue_type.is_aram() || state.game_mode.eq_ignore_ascii_case("ARAM") {
            1400.0
        } else {
            500.0
        };
    let est_earned =
        (state.active_player_current_gold + local_inventory_gold as f64 - starting_gold).max(0.0);
    let local_gold_per_min = est_earned as f32 / minutes;

    let (local_cs_per_min, local_kp, local_vision_per_min) = if let Some(lp) = local_player {
        let cs_min = lp.creep_score as f32 / minutes;
        let kp = if ally_team_kills > 0 {
            100.0 * (lp.kills + lp.assists) as f32 / ally_team_kills as f32
        } else {
            0.0
        };
        let vis_min = lp.ward_score / minutes;
        (cs_min, kp, vis_min)
    } else {
        (0.0, 0.0, 0.0)
    };

    Some(GoldDiffSnapshot {
        game_time_secs: state.game_time_secs,
        local_team,
        order_total_gold,
        chaos_total_gold,
        ally_total_gold,
        enemy_total_gold,
        team_gold_diff,
        lanes,
        local_gold_per_min,
        local_cs_per_min,
        local_kill_participation: local_kp,
        local_vision_per_min,
        local_level: state.active_player_level.max(1),
    })
}

#[inline]
pub fn strip_riot_tag(name: &str) -> &str {
    name.split('#').next().unwrap_or(name).trim()
}

/// The local player inside an `allgamedata` roster.
///
/// Matches the active Riot ID, the same name without a tag, or the display name.
pub fn find_local_player(state: &LiveGameState) -> Option<&LivePlayer> {
    let active_norm = strip_riot_tag(&state.active_player_riot_id);
    state.players.iter().find(|player| {
        player
            .riot_id
            .eq_ignore_ascii_case(&state.active_player_riot_id)
            || strip_riot_tag(&player.riot_id).eq_ignore_ascii_case(active_norm)
            || player.display_name.eq_ignore_ascii_case(active_norm)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ItemEntry;

    fn sample_catalog() -> ItemCatalog {
        ItemCatalog::from_entries(
            "15.24.1",
            vec![
                ItemEntry {
                    id: 1055,
                    name: "Doran's Blade".into(),
                    total_gold: 450,
                    base_gold: 450,
                    sell_gold: 180,
                    from: vec![],
                    into: vec![],
                    is_boot: false,
                    is_consumable: false,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
                ItemEntry {
                    id: 3031,
                    name: "Infinity Edge".into(),
                    total_gold: 3600,
                    base_gold: 725,
                    sell_gold: 2520,
                    from: vec![1038, 1037, 1018],
                    into: vec![],
                    is_boot: false,
                    is_consumable: false,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
                ItemEntry {
                    id: 2003,
                    name: "Health Potion".into(),
                    total_gold: 50,
                    base_gold: 50,
                    sell_gold: 20,
                    from: vec![],
                    into: vec![],
                    is_boot: false,
                    is_consumable: true,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
            ],
        )
    }

    #[test]
    fn computes_team_and_lane_inventory_gold_diff() {
        let cat = sample_catalog();
        let state = LiveGameState {
            game_time_secs: 600.0,
            game_mode: "CLASSIC".into(),
            queue_type: QueueType::RankedSolo,
            active_player_riot_id: "Faker#KR1".into(),
            active_player_level: 10,
            active_player_current_gold: 950.0,
            players: vec![
                LivePlayer {
                    riot_id: "Faker#KR1".into(),
                    display_name: "Faker".into(),
                    champion_name: "Ahri".into(),
                    team: TeamSide::Order,
                    position: Role::Mid,
                    level: 10,
                    kills: 3,
                    deaths: 1,
                    assists: 2,
                    creep_score: 90,
                    ward_score: 12.0,
                    is_dead: false,
                    items: vec![
                        LiveItem {
                            item_id: 3031,
                            count: 1,
                            slot: 0,
                        },
                        LiveItem {
                            item_id: 2003,
                            count: 2,
                            slot: 1,
                        },
                    ],
                },
                LivePlayer {
                    riot_id: "Chovy#KR1".into(),
                    display_name: "Chovy".into(),
                    champion_name: "Orianna".into(),
                    team: TeamSide::Chaos,
                    position: Role::Mid,
                    level: 10,
                    kills: 1,
                    deaths: 2,
                    assists: 0,
                    creep_score: 88,
                    ward_score: 10.0,
                    is_dead: false,
                    items: vec![LiveItem {
                        item_id: 1055,
                        count: 1,
                        slot: 0,
                    }],
                },
            ],
            abilities: LiveAbilityLevels::default(),
            objectives: LiveObjectiveSummary::default(),
        };

        let snap = compute_gold_diff(&state, &cat, &[]).unwrap();
        assert_eq!(snap.order_total_gold, 3700);
        assert_eq!(snap.chaos_total_gold, 450);
        assert_eq!(snap.team_gold_diff, 3250);
        assert_eq!(snap.lanes.len(), 1);
        assert_eq!(snap.lanes[0].ally_diff, 3250);
        assert!(snap.lanes[0].is_local_lane);
        // Earned approx = 950 + 3700 - 500 = 4150 / 10min = 415.0 gpm
        assert!((snap.local_gold_per_min - 415.0).abs() < 0.1);
    }

    #[test]
    fn omitted_abilities_and_objectives_deserialize_as_zero() {
        let state: LiveGameState = serde_json::from_str(
            r#"{"game_time_secs":12.0,"game_mode":"CLASSIC","queue_type":"RankedSolo","active_player_riot_id":"A#B","active_player_level":4,"active_player_current_gold":100.0,"players":[]}"#,
        )
        .unwrap();
        assert_eq!(state.abilities, LiveAbilityLevels::default());
        assert_eq!(state.objectives, LiveObjectiveSummary::default());
    }
}
