//! End-of-game scoreboard built from the League client's stats block.
//!
//! Carry scores are a fixed weighted sum of KDA, kill participation, CS per
//! minute, damage share, vision, and objective share. Nothing in here is random.

use crate::{QueueType, RankedEntry};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PostGameBadge {
    Mvp,
    Ace,
}

impl PostGameBadge {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mvp => "MVP",
            Self::Ace => "ACE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PostGameObjectives {
    pub turrets: u32,
    pub inhibitors: u32,
    pub dragons: u32,
    pub barons: u32,
    pub heralds: u32,
}

impl PostGameObjectives {
    pub fn points(self) -> u32 {
        self.turrets
            .saturating_add(self.inhibitors.saturating_mul(2))
            .saturating_add(self.dragons)
            .saturating_add(self.barons.saturating_mul(2))
            .saturating_add(self.heralds)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostGamePlayer {
    pub champion_id: u32,
    pub champion_name: String,
    pub summoner_name: String,
    pub riot_id: String,
    pub puuid: String,
    pub level: u32,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub cs: u32,
    pub gold: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
    pub vision_score: u32,
    pub items: [u32; 6],
    pub trinket: u32,
    pub spell1_id: u32,
    pub spell2_id: u32,
    pub is_local: bool,
    pub carry_score: u32,
    pub badge: Option<PostGameBadge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostGameTeam {
    pub team_id: u32,
    pub win: bool,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub gold: u32,
    pub damage_dealt: u32,
    pub vision_score: u32,
    pub objectives: PostGameObjectives,
    pub players: Vec<PostGamePlayer>,
}

/// Ranked LP for one finished game. Remakes and non-ranked queues are not applicable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PostGameLpState {
    #[default]
    NotApplicable,
    Pending,
    Settled(i32),
}

impl PostGameLpState {
    /// Ranked non-remakes settle when a delta is already known, otherwise they stay pending.
    pub fn for_match(is_ranked: bool, is_remake: bool, known_delta: Option<i32>) -> Self {
        if is_ranked && !is_remake {
            match known_delta {
                Some(delta) => Self::Settled(delta),
                None => Self::Pending,
            }
        } else {
            Self::NotApplicable
        }
    }

    pub const fn delta(self) -> Option<i32> {
        match self {
            Self::Settled(delta) => Some(delta),
            Self::NotApplicable | Self::Pending => None,
        }
    }

    pub const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }

    pub fn settle(&mut self, delta: i32) {
        *self = Self::Settled(delta);
    }

    /// Keeps a previously settled delta, otherwise the previous pending bit, when this
    /// refresh has not learned a delta yet. Matches same-game preservation in the app.
    pub fn preserve_from(self, previous: Self) -> Self {
        if self.delta().is_some() {
            return self;
        }
        if previous.delta().is_some() {
            return previous;
        }
        if previous.is_pending() {
            Self::Pending
        } else {
            Self::NotApplicable
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostGameSummary {
    pub game_id: u64,
    pub queue: QueueType,
    pub duration_secs: u32,
    pub win: bool,
    pub is_remake: bool,
    pub local_puuid: Option<String>,
    pub local_summoner_id: Option<u64>,
    pub local_riot_id: Option<String>,
    pub lp: PostGameLpState,
    pub local_rank: Option<RankedEntry>,
    pub teams: [PostGameTeam; 2],
    pub local_team_index: usize,
    pub local_player_index: usize,
}

/// Inputs for [`compute_carry_score`]. Team totals are the player's own team.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CarryScoreInput {
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub cs: u32,
    pub damage_dealt: u32,
    pub vision_score: u32,
    pub objective_points: u32,
    pub team_kills: u32,
    pub team_damage: u32,
    pub team_objective_points: u32,
    pub duration_secs: u32,
    pub win: bool,
    pub is_remake: bool,
}

impl PostGameSummary {
    pub fn local_player(&self) -> Option<&PostGamePlayer> {
        self.teams
            .get(self.local_team_index)?
            .players
            .get(self.local_player_index)
    }

    pub fn outcome_label(&self) -> &'static str {
        if self.is_remake {
            "Remake"
        } else if self.win {
            "Victory"
        } else {
            "Defeat"
        }
    }
}

/// Deterministic 0–100 carry score.
///
/// KDA uses `(kills + assists) / (deaths + 1)`, so a deathless line scores
/// higher than the same takedowns with a death, and a 0-second game never
/// divides by zero. A win adds four points. Remakes do not.
pub fn compute_carry_score(input: &CarryScoreInput) -> u32 {
    let kills = input.kills as f32;
    let assists = input.assists as f32;
    let takedowns = kills + assists;
    let kda = (takedowns / (input.deaths as f32 + 1.0) / 5.0).clamp(0.0, 1.0);
    let kill_share = if input.team_kills == 0 {
        0.0
    } else {
        (takedowns / input.team_kills as f32).clamp(0.0, 1.0)
    };
    let minutes = input.duration_secs as f32 / 60.0;
    let cs = if input.duration_secs == 0 || minutes <= 0.0 {
        0.0
    } else {
        ((input.cs as f32 / minutes) / 9.0).clamp(0.0, 1.0)
    };
    let damage = if input.team_damage == 0 {
        0.0
    } else {
        ((input.damage_dealt as f32 / input.team_damage as f32) / 0.30).clamp(0.0, 1.0)
    };
    let vision = if input.duration_secs == 0 || minutes <= 0.0 {
        0.0
    } else {
        ((input.vision_score as f32 / minutes) / 1.6).clamp(0.0, 1.0)
    };
    let objectives = if input.team_objective_points == 0 {
        0.0
    } else {
        ((input.objective_points as f32 / input.team_objective_points as f32) / 0.40)
            .clamp(0.0, 1.0)
    };
    let mut score = 100.0
        * (0.26 * kda
            + 0.18 * kill_share
            + 0.16 * cs
            + 0.22 * damage
            + 0.08 * vision
            + 0.10 * objectives);
    if !score.is_finite() {
        return 0;
    }
    if input.win && !input.is_remake {
        score += 4.0;
    }
    score.round().clamp(0.0, 100.0) as u32
}

/// MVP is the highest carry score on a winning team. ACE is the highest on a
/// losing team. Ties break to damage, then kills, then the earlier row.
/// Remakes clear every badge.
pub fn award_badges(teams: &mut [PostGameTeam; 2], is_remake: bool) {
    for team in teams.iter_mut() {
        for player in &mut team.players {
            player.badge = None;
        }
    }
    if is_remake {
        return;
    }
    for team in teams.iter_mut() {
        let Some(index) = best_carry_index(&team.players) else {
            continue;
        };
        team.players[index].badge = Some(if team.win {
            PostGameBadge::Mvp
        } else {
            PostGameBadge::Ace
        });
    }
}

fn best_carry_index(players: &[PostGamePlayer]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, player) in players.iter().enumerate() {
        let replace = match best {
            None => true,
            Some(current) => {
                let held = &players[current];
                player.carry_score > held.carry_score
                    || (player.carry_score == held.carry_score
                        && player.damage_dealt > held.damage_dealt)
                    || (player.carry_score == held.carry_score
                        && player.damage_dealt == held.damage_dealt
                        && player.kills > held.kills)
            }
        };
        if replace {
            best = Some(index);
        }
    }
    best
}

/// A finished ranked game used by the Post-Game preview. Scores and badges
/// come from [`compute_carry_score`] and [`award_badges`].
pub fn sample_post_game_summary() -> PostGameSummary {
    let duration = 1_842;
    let order_objectives = PostGameObjectives {
        turrets: 7,
        inhibitors: 1,
        dragons: 3,
        barons: 1,
        heralds: 1,
    };
    let chaos_objectives = PostGameObjectives {
        turrets: 2,
        inhibitors: 0,
        dragons: 1,
        barons: 0,
        heralds: 0,
    };
    let order_players = vec![
        seed_player(Seed {
            champion_id: 103,
            champion_name: "Ahri",
            summoner_name: "Yuma",
            riot_id: "Yuma#EUW",
            puuid: "sample-local",
            level: 16,
            kills: 8,
            deaths: 2,
            assists: 10,
            cs: 214,
            gold: 13_800,
            damage_dealt: 26_400,
            damage_taken: 18_200,
            vision_score: 28,
            items: [3089, 3020, 3135, 3157, 3102, 0],
            trinket: 3340,
            spell1_id: 4,
            spell2_id: 14,
            is_local: true,
            objective_points: 3,
        }),
        seed_player(Seed {
            champion_id: 64,
            champion_name: "Lee Sin",
            summoner_name: "Mina",
            riot_id: "Mina#EUW",
            puuid: "sample-mina",
            level: 15,
            kills: 6,
            deaths: 4,
            assists: 9,
            cs: 168,
            gold: 12_100,
            damage_dealt: 15_200,
            damage_taken: 24_000,
            vision_score: 34,
            items: [6692, 3071, 3053, 3111, 6333, 0],
            trinket: 3340,
            spell1_id: 11,
            spell2_id: 4,
            is_local: false,
            objective_points: 4,
        }),
        seed_player(Seed {
            champion_id: 222,
            champion_name: "Jinx",
            summoner_name: "Jules",
            riot_id: "Jules#EUW",
            puuid: "sample-jules",
            level: 17,
            kills: 12,
            deaths: 3,
            assists: 7,
            cs: 248,
            gold: 16_400,
            damage_dealt: 33_800,
            damage_taken: 16_100,
            vision_score: 18,
            items: [3031, 3006, 3094, 3036, 3072, 0],
            trinket: 3340,
            spell1_id: 7,
            spell2_id: 4,
            is_local: false,
            objective_points: 2,
        }),
        seed_player(Seed {
            champion_id: 412,
            champion_name: "Thresh",
            summoner_name: "Noa",
            riot_id: "Noa#EUW",
            puuid: "sample-noa",
            level: 13,
            kills: 1,
            deaths: 6,
            assists: 18,
            cs: 36,
            gold: 8_400,
            damage_dealt: 7_200,
            damage_taken: 22_500,
            vision_score: 74,
            items: [3860, 3190, 3107, 3109, 0, 0],
            trinket: 3364,
            spell1_id: 4,
            spell2_id: 3,
            is_local: false,
            objective_points: 1,
        }),
        seed_player(Seed {
            champion_id: 122,
            champion_name: "Darius",
            summoner_name: "Ivo",
            riot_id: "Ivo#EUW",
            puuid: "sample-ivo",
            level: 16,
            kills: 7,
            deaths: 5,
            assists: 4,
            cs: 196,
            gold: 12_600,
            damage_dealt: 18_900,
            damage_taken: 31_000,
            vision_score: 16,
            items: [3078, 3071, 3053, 3111, 3065, 0],
            trinket: 3340,
            spell1_id: 12,
            spell2_id: 4,
            is_local: false,
            objective_points: 5,
        }),
    ];
    let chaos_players = vec![
        seed_player(Seed {
            champion_id: 238,
            champion_name: "Zed",
            summoner_name: "Ren",
            riot_id: "Ren#EUW",
            puuid: "sample-ren",
            level: 16,
            kills: 10,
            deaths: 7,
            assists: 3,
            cs: 208,
            gold: 14_200,
            damage_dealt: 27_600,
            damage_taken: 21_400,
            vision_score: 14,
            items: [6693, 3814, 3142, 3156, 3134, 0],
            trinket: 3340,
            spell1_id: 4,
            spell2_id: 14,
            is_local: false,
            objective_points: 1,
        }),
        seed_player(Seed {
            champion_id: 134,
            champion_name: "Syndra",
            summoner_name: "Aya",
            riot_id: "Aya#EUW",
            puuid: "sample-aya",
            level: 15,
            kills: 5,
            deaths: 8,
            assists: 6,
            cs: 188,
            gold: 11_400,
            damage_dealt: 19_800,
            damage_taken: 20_200,
            vision_score: 22,
            items: [6655, 3020, 3135, 3089, 0, 0],
            trinket: 3340,
            spell1_id: 4,
            spell2_id: 14,
            is_local: false,
            objective_points: 1,
        }),
        seed_player(Seed {
            champion_id: 51,
            champion_name: "Caitlyn",
            summoner_name: "Bea",
            riot_id: "Bea#EUW",
            puuid: "sample-bea",
            level: 15,
            kills: 6,
            deaths: 6,
            assists: 5,
            cs: 232,
            gold: 13_100,
            damage_dealt: 22_400,
            damage_taken: 15_600,
            vision_score: 17,
            items: [3031, 3094, 3006, 3036, 0, 0],
            trinket: 3340,
            spell1_id: 7,
            spell2_id: 4,
            is_local: false,
            objective_points: 1,
        }),
        seed_player(Seed {
            champion_id: 99,
            champion_name: "Lux",
            summoner_name: "Sol",
            riot_id: "Sol#EUW",
            puuid: "sample-sol",
            level: 13,
            kills: 2,
            deaths: 7,
            assists: 12,
            cs: 42,
            gold: 8_100,
            damage_dealt: 13_600,
            damage_taken: 18_800,
            vision_score: 48,
            items: [3853, 2065, 3157, 0, 0, 0],
            trinket: 3364,
            spell1_id: 4,
            spell2_id: 3,
            is_local: false,
            objective_points: 0,
        }),
        seed_player(Seed {
            champion_id: 201,
            champion_name: "Braum",
            summoner_name: "Teo",
            riot_id: "Teo#EUW",
            puuid: "sample-teo",
            level: 14,
            kills: 1,
            deaths: 9,
            assists: 14,
            cs: 38,
            gold: 7_600,
            damage_dealt: 6_400,
            damage_taken: 34_200,
            vision_score: 61,
            items: [3860, 3190, 3068, 0, 0, 0],
            trinket: 3364,
            spell1_id: 4,
            spell2_id: 14,
            is_local: false,
            objective_points: 0,
        }),
    ];
    let mut teams = [
        finish_team(100, true, order_objectives, &order_players, duration, false),
        finish_team(
            200,
            false,
            chaos_objectives,
            &chaos_players,
            duration,
            false,
        ),
    ];
    award_badges(&mut teams, false);
    PostGameSummary {
        game_id: 7_788_123_456,
        queue: QueueType::RankedSolo,
        duration_secs: duration,
        win: true,
        is_remake: false,
        local_puuid: Some("sample-local".to_string()),
        local_summoner_id: Some(1),
        local_riot_id: Some("Yuma#EUW".to_string()),
        lp: PostGameLpState::Settled(21),
        local_rank: Some(RankedEntry {
            queue: QueueType::RankedSolo,
            tier: "EMERALD".to_string(),
            division: "II".to_string(),
            lp: 64,
            wins: 48,
            losses: 41,
        }),
        teams,
        local_team_index: 0,
        local_player_index: 0,
    }
}

struct Seed {
    champion_id: u32,
    champion_name: &'static str,
    summoner_name: &'static str,
    riot_id: &'static str,
    puuid: &'static str,
    level: u32,
    kills: u32,
    deaths: u32,
    assists: u32,
    cs: u32,
    gold: u32,
    damage_dealt: u32,
    damage_taken: u32,
    vision_score: u32,
    items: [u32; 6],
    trinket: u32,
    spell1_id: u32,
    spell2_id: u32,
    is_local: bool,
    objective_points: u32,
}

fn seed_player(seed: Seed) -> (PostGamePlayer, u32) {
    let player = PostGamePlayer {
        champion_id: seed.champion_id,
        champion_name: seed.champion_name.to_string(),
        summoner_name: seed.summoner_name.to_string(),
        riot_id: seed.riot_id.to_string(),
        puuid: seed.puuid.to_string(),
        level: seed.level,
        kills: seed.kills,
        deaths: seed.deaths,
        assists: seed.assists,
        cs: seed.cs,
        gold: seed.gold,
        damage_dealt: seed.damage_dealt,
        damage_taken: seed.damage_taken,
        vision_score: seed.vision_score,
        items: seed.items,
        trinket: seed.trinket,
        spell1_id: seed.spell1_id,
        spell2_id: seed.spell2_id,
        is_local: seed.is_local,
        carry_score: 0,
        badge: None,
    };
    (player, seed.objective_points)
}

fn finish_team(
    team_id: u32,
    win: bool,
    objectives: PostGameObjectives,
    seeded: &[(PostGamePlayer, u32)],
    duration_secs: u32,
    is_remake: bool,
) -> PostGameTeam {
    let kills = seeded.iter().map(|(player, _)| player.kills).sum();
    let deaths = seeded.iter().map(|(player, _)| player.deaths).sum();
    let assists = seeded.iter().map(|(player, _)| player.assists).sum();
    let gold = seeded.iter().map(|(player, _)| player.gold).sum();
    let damage_dealt = seeded.iter().map(|(player, _)| player.damage_dealt).sum();
    let vision_score = seeded.iter().map(|(player, _)| player.vision_score).sum();
    let team_objective_points = seeded.iter().map(|(_, points)| *points).sum();
    let players = seeded
        .iter()
        .map(|(player, objective_points)| {
            let mut player = player.clone();
            player.carry_score = compute_carry_score(&CarryScoreInput {
                kills: player.kills,
                deaths: player.deaths,
                assists: player.assists,
                cs: player.cs,
                damage_dealt: player.damage_dealt,
                vision_score: player.vision_score,
                objective_points: *objective_points,
                team_kills: kills,
                team_damage: damage_dealt,
                team_objective_points,
                duration_secs,
                win,
                is_remake,
            });
            player
        })
        .collect();
    PostGameTeam {
        team_id,
        win,
        kills,
        deaths,
        assists,
        gold,
        damage_dealt,
        vision_score,
        objectives,
        players,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(deaths: u32, duration_secs: u32, win: bool, is_remake: bool) -> CarryScoreInput {
        CarryScoreInput {
            kills: 3,
            deaths,
            assists: 1,
            cs: 80,
            damage_dealt: 8_000,
            vision_score: 12,
            objective_points: 1,
            team_kills: 10,
            team_damage: 30_000,
            team_objective_points: 4,
            duration_secs,
            win,
            is_remake,
        }
    }

    fn bare_player(score: u32, damage: u32, kills: u32) -> PostGamePlayer {
        PostGamePlayer {
            champion_id: 1,
            champion_name: "Test".into(),
            summoner_name: "Test".into(),
            riot_id: "Test#EUW".into(),
            puuid: String::new(),
            level: 1,
            kills,
            deaths: 1,
            assists: 0,
            cs: 0,
            gold: 0,
            damage_dealt: damage,
            damage_taken: 0,
            vision_score: 0,
            items: [0; 6],
            trinket: 0,
            spell1_id: 0,
            spell2_id: 0,
            is_local: false,
            carry_score: score,
            badge: None,
        }
    }

    #[test]
    fn deathless_line_outranks_the_same_takedowns_with_a_death() {
        let perfect = compute_carry_score(&input(0, 1_200, true, false));
        let traded = compute_carry_score(&input(1, 1_200, true, false));
        assert!(perfect > traded, "{perfect} should beat {traded}");
        assert!(perfect <= 100);
        assert!(traded <= 100);
    }

    #[test]
    fn zero_duration_does_not_divide_and_stays_in_range() {
        let score = compute_carry_score(&input(0, 0, false, false));
        assert!(score <= 100);
        let quiet = compute_carry_score(&CarryScoreInput {
            kills: 0,
            deaths: 0,
            assists: 0,
            cs: 100,
            damage_dealt: 0,
            vision_score: 40,
            objective_points: 0,
            team_kills: 0,
            team_damage: 0,
            team_objective_points: 0,
            duration_secs: 0,
            win: false,
            is_remake: true,
        });
        assert_eq!(quiet, 0);
    }

    #[test]
    fn a_win_adds_points_and_a_remake_does_not() {
        let won = compute_carry_score(&input(4, 900, true, false));
        let remake = compute_carry_score(&input(4, 900, true, true));
        let lost = compute_carry_score(&input(4, 900, false, false));
        assert!(won > remake, "{won} vs remake {remake}");
        assert!(won > lost, "{won} vs loss {lost}");
    }

    #[test]
    fn mvp_and_ace_follow_the_winning_and_losing_teams() {
        let mut teams = [
            PostGameTeam {
                team_id: 100,
                win: true,
                kills: 0,
                deaths: 0,
                assists: 0,
                gold: 0,
                damage_dealt: 0,
                vision_score: 0,
                objectives: PostGameObjectives::default(),
                players: vec![
                    bare_player(40, 1, 1),
                    bare_player(70, 1, 1),
                    bare_player(70, 5, 1),
                ],
            },
            PostGameTeam {
                team_id: 200,
                win: false,
                kills: 0,
                deaths: 0,
                assists: 0,
                gold: 0,
                damage_dealt: 0,
                vision_score: 0,
                objectives: PostGameObjectives::default(),
                players: vec![bare_player(90, 9, 9), bare_player(55, 1, 1)],
            },
        ];
        award_badges(&mut teams, false);
        assert_eq!(teams[0].players[2].badge, Some(PostGameBadge::Mvp));
        assert!(teams[0].players[0].badge.is_none());
        assert!(teams[0].players[1].badge.is_none());
        assert_eq!(teams[1].players[0].badge, Some(PostGameBadge::Ace));
        assert!(teams[1].players[1].badge.is_none());

        let mut tied = teams.clone();
        tied[0].players[0].carry_score = 80;
        tied[0].players[1].carry_score = 80;
        tied[0].players[2].carry_score = 80;
        tied[0].players[0].damage_dealt = 10;
        tied[0].players[1].damage_dealt = 10;
        tied[0].players[2].damage_dealt = 10;
        tied[0].players[0].kills = 3;
        tied[0].players[1].kills = 3;
        tied[0].players[2].kills = 3;
        award_badges(&mut tied, false);
        assert_eq!(tied[0].players[0].badge, Some(PostGameBadge::Mvp));

        award_badges(&mut teams, true);
        assert!(
            teams
                .iter()
                .flat_map(|team| team.players.iter())
                .all(|player| player.badge.is_none())
        );
    }

    #[test]
    fn sample_summary_is_a_ranked_win_with_one_local_player() {
        let summary = sample_post_game_summary();
        assert_eq!(summary.queue, QueueType::RankedSolo);
        assert!(summary.queue.is_ranked());
        assert!(summary.win);
        assert!(!summary.is_remake);
        assert_eq!(summary.lp.delta(), Some(21));
        assert!(!summary.lp.is_pending());
        assert_eq!(summary.outcome_label(), "Victory");
        assert_eq!(summary.teams[0].team_id, 100);
        assert_eq!(summary.teams[1].team_id, 200);
        assert!(summary.teams[0].win);
        assert!(!summary.teams[1].win);
        assert_eq!(summary.teams[0].players.len(), 5);
        assert_eq!(summary.teams[1].players.len(), 5);
        let local: Vec<_> = summary
            .teams
            .iter()
            .flat_map(|team| team.players.iter())
            .filter(|player| player.is_local)
            .collect();
        assert_eq!(local.len(), 1);
        assert_eq!(
            summary.local_player().map(|player| player.riot_id.as_str()),
            Some("Yuma#EUW")
        );
        assert!(
            summary
                .teams
                .iter()
                .all(|team| { team.players.iter().all(|player| player.carry_score <= 100) })
        );
        let mvp: Vec<_> = summary.teams[0]
            .players
            .iter()
            .filter(|player| player.badge == Some(PostGameBadge::Mvp))
            .collect();
        let ace: Vec<_> = summary.teams[1]
            .players
            .iter()
            .filter(|player| player.badge == Some(PostGameBadge::Ace))
            .collect();
        assert_eq!(mvp.len(), 1);
        assert_eq!(ace.len(), 1);
        let best_win = summary.teams[0]
            .players
            .iter()
            .map(|player| player.carry_score)
            .max()
            .unwrap();
        let best_loss = summary.teams[1]
            .players
            .iter()
            .map(|player| player.carry_score)
            .max()
            .unwrap();
        assert_eq!(mvp[0].carry_score, best_win);
        assert_eq!(ace[0].carry_score, best_loss);
        assert!(summary.teams[0].objectives.barons >= 1);
        assert!(summary.duration_secs > 0);
    }

    #[test]
    fn lp_state_follows_ranked_remake_and_known_delta() {
        assert_eq!(
            PostGameLpState::for_match(false, false, None),
            PostGameLpState::NotApplicable
        );
        assert_eq!(
            PostGameLpState::for_match(true, true, Some(12)),
            PostGameLpState::NotApplicable
        );
        assert_eq!(
            PostGameLpState::for_match(true, false, None),
            PostGameLpState::Pending
        );
        assert_eq!(
            PostGameLpState::for_match(true, false, Some(-18)),
            PostGameLpState::Settled(-18)
        );
        assert!(PostGameLpState::Pending.is_pending());
        assert!(!PostGameLpState::Settled(0).is_pending());
        assert_eq!(PostGameLpState::Settled(4).delta(), Some(4));
        assert_eq!(PostGameLpState::Pending.delta(), None);
    }

    #[test]
    fn lp_preserve_keeps_a_settled_delta_and_otherwise_the_pending_bit() {
        let pending = PostGameLpState::Pending;
        let settled = PostGameLpState::Settled(21);
        let none = PostGameLpState::NotApplicable;
        assert_eq!(pending.preserve_from(settled), settled);
        assert_eq!(none.preserve_from(settled), settled);
        assert_eq!(settled.preserve_from(pending), settled);
        assert_eq!(pending.preserve_from(none), none);
        assert_eq!(none.preserve_from(pending), pending);
        assert_eq!(
            PostGameLpState::Settled(9).preserve_from(PostGameLpState::Settled(3)),
            PostGameLpState::Settled(9)
        );
        let mut fresh = PostGameLpState::Pending;
        fresh.settle(-15);
        assert_eq!(fresh, PostGameLpState::Settled(-15));
    }
}
