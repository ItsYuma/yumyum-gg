use crate::{GameId, QueueType, Region, Role};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RiotId {
    pub game_name: String,
    pub tag_line: String,
    pub region: Region,
}

impl RiotId {
    pub fn new(game_name: impl Into<String>, tag_line: impl Into<String>, region: Region) -> Self {
        Self {
            game_name: game_name.into().trim().to_string(),
            tag_line: tag_line.into().trim().to_string(),
            region,
        }
    }

    /// Parses `"Name#TAG"` into `(name, tag)`.
    pub fn parse(raw: &str, region: Region) -> Option<Self> {
        let (name, tag) = raw.split_once('#')?;
        let name = name.trim();
        let tag = tag.trim();
        if name.is_empty() || tag.is_empty() {
            return None;
        }
        Some(Self::new(name, tag, region))
    }

    pub fn display(&self) -> String {
        format!("{}#{}", self.game_name, self.tag_line)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RankedEntry {
    pub queue: QueueType,
    pub tier: String,     // e.g. "EMERALD", "DIAMOND", "UNRANKED"
    pub division: String, // "I", "II", "III", "IV", ""
    pub lp: i32,
    pub wins: u32,
    pub losses: u32,
}

impl RankedEntry {
    pub fn total_games(&self) -> u32 {
        self.wins + self.losses
    }

    pub fn win_rate(&self) -> f32 {
        let g = self.total_games();
        if g == 0 {
            0.0
        } else {
            100.0 * self.wins as f32 / g as f32
        }
    }

    pub fn display_rank(&self) -> String {
        if self.tier.is_empty() || self.tier.eq_ignore_ascii_case("UNRANKED") {
            "Unranked".to_string()
        } else if matches!(
            self.tier.to_ascii_uppercase().as_str(),
            "MASTER" | "GRANDMASTER" | "CHALLENGER"
        ) {
            format!("{} {} LP", capitalize(&self.tier), self.lp)
        } else {
            format!(
                "{} {} · {} LP",
                capitalize(&self.tier),
                self.division,
                self.lp
            )
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TagSentiment {
    Positive,
    Neutral,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerTag {
    pub label: String,
    pub tooltip: String,
    pub sentiment: TagSentiment,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChampionPoolEntry {
    pub champion_id: u32,
    pub champion_name: String,
    pub games: u32,
    pub wins: u32,
    pub avg_kills: f32,
    pub avg_deaths: f32,
    pub avg_assists: f32,
    pub avg_cs: f32,
    pub avg_gold: f32,
    pub avg_damage: f32,
}

impl ChampionPoolEntry {
    pub fn win_rate(&self) -> f32 {
        if self.games == 0 {
            0.0
        } else {
            100.0 * self.wins as f32 / self.games as f32
        }
    }

    pub fn kda(&self) -> f32 {
        compute_kda_ratio(self.avg_kills, self.avg_deaths, self.avg_assists)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchParticipant {
    pub riot_name: String,
    pub tag_line: String,
    pub champion_id: u32,
    pub champion_name: String,
    pub team_id: u32,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchSummary {
    pub match_id: String,
    pub game_id: GameId,
    pub queue: QueueType,
    pub champion_id: u32,
    pub champion_name: String,
    pub role: Role,
    pub win: bool,
    pub is_remake: bool,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub cs: u32,
    pub jungle_cs: u32,
    pub gold: u32,
    pub damage: u32,
    pub vision_score: u32,
    pub kill_participation: f32,
    pub level: u32,
    pub duration_secs: u32,
    pub creation_epoch_ms: i64,
    pub items: Vec<u32>,
    #[serde(default)]
    pub trinket_id: u32,
    #[serde(default)]
    pub summoner_spells: [u32; 2],
    #[serde(default)]
    pub keystone_id: u32,
    #[serde(default)]
    pub sub_style_id: u32,
    #[serde(default)]
    pub max_multikill: u32,
    #[serde(default)]
    pub version: String,
    pub lp_delta: Option<i32>,
    pub carry_score: Option<u32>,
    pub participants: Vec<MatchParticipant>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamObjectives {
    pub kills: u32,
    pub gold: u32,
    pub barons: u32,
    pub dragons: u32,
    pub heralds: u32,
    pub towers: u32,
    pub inhibitors: u32,
    #[serde(default)]
    pub hordes: u32,
    #[serde(default)]
    pub atakhan: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchPlayerDetail {
    pub riot_name: String,
    pub tag_line: String,
    pub champion_id: u32,
    pub champion_name: String,
    pub team_id: u32,
    pub role: Role,
    pub level: u32,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub cs: u32,
    pub jungle_cs: u32,
    pub gold: u32,
    pub damage: u32,
    pub damage_taken: u32,
    pub wards_placed: u32,
    #[serde(default)]
    pub control_wards: u32,
    #[serde(default)]
    pub total_heal: u32,
    #[serde(default)]
    pub cc_time: u32,
    pub items: Vec<u32>,
    pub trinket_id: u32,
    pub role_bound_item: u32,
    pub summoner_spells: [u32; 2],
    pub keystone_id: u32,
    pub sub_style_id: u32,
    pub rank_tier: Option<String>,
    pub rank_division: Option<String>,
    pub carry_score: Option<u32>,
    #[serde(default)]
    pub op_score_rank: Option<u32>,
    pub damage_share: Option<f32>,
    pub gold_share: Option<f32>,
    pub kill_participation: Option<f32>,
}

impl MatchPlayerDetail {
    pub fn total_cs(&self) -> u32 {
        self.cs + self.jungle_cs
    }

    pub fn kda_ratio(&self) -> f32 {
        compute_kda_ratio(self.kills as f32, self.deaths as f32, self.assists as f32)
    }

    pub fn rank_short(&self) -> Option<String> {
        let tier = self.rank_tier.as_deref()?.trim();
        if tier.is_empty() || tier.eq_ignore_ascii_case("UNRANKED") {
            return None;
        }
        let upper = tier.to_ascii_uppercase();
        let short = match upper.as_str() {
            "IRON" => "Iron",
            "BRONZE" => "Bronze",
            "SILVER" => "Silver",
            "GOLD" => "Gold",
            "PLATINUM" => "Plat",
            "EMERALD" => "Emerald",
            "DIAMOND" => "Diamond",
            "MASTER" => "Master",
            "GRANDMASTER" => "GM",
            "CHALLENGER" => "Chall",
            _ => return None,
        };
        if matches!(upper.as_str(), "MASTER" | "GRANDMASTER" | "CHALLENGER") {
            Some(short.to_string())
        } else if let Some(div) = self.rank_division.as_deref().filter(|d| !d.is_empty()) {
            Some(format!("{short} {div}"))
        } else {
            Some(short.to_string())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GoldDiffPoint {
    pub minute: f32,
    pub diff: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchDetail {
    pub match_id: String,
    pub winning_team: u32,
    pub team_blue: TeamObjectives,
    pub team_red: TeamObjectives,
    pub players: Vec<MatchPlayerDetail>,
    pub primary_style: u32,
    pub sub_style: u32,
    pub runes: Vec<u32>,
    pub stat_shards: Vec<u32>,
    pub skill_path: Vec<String>,
    pub gold_diff_frames: Vec<GoldDiffPoint>,
    #[serde(default)]
    pub average_tier: Option<String>,
    #[serde(default)]
    pub bans_blue: Vec<u32>,
    #[serde(default)]
    pub bans_red: Vec<u32>,
    #[serde(default)]
    pub op_score_timeline: Vec<(f32, f32)>,
}

impl MatchSummary {
    pub fn cs_per_min(&self) -> f32 {
        compute_cs_per_min(self.cs + self.jungle_cs, self.duration_secs)
    }

    pub fn kda_label(&self) -> String {
        format_kda(self.kills, self.deaths, self.assists)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerProfile {
    pub game_id: GameId,
    pub riot_id: RiotId,
    pub puuid: Option<String>,
    pub summoner_level: u32,
    pub profile_icon_id: u32,
    pub ranks: Vec<RankedEntry>,
    pub recent_matches: Vec<MatchSummary>,
    pub champion_pool: Vec<ChampionPoolEntry>,
    pub tags: Vec<PlayerTag>,
    pub source_label: String,
    pub updated_at_epoch: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveScoutingPlayer {
    pub riot_id: RiotId,
    pub champion_id: u32,
    pub champion_name: String,
    pub role: Role,
    pub on_role: bool,
    pub rank: Option<RankedEntry>,
    pub champ_wins: u32,
    pub champ_losses: u32,
    pub tags: Vec<PlayerTag>,
    pub is_anonymous: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveGameScouting {
    pub queue: QueueType,
    pub game_length_secs: u32,
    pub team_order: Vec<LiveScoutingPlayer>,
    pub team_chaos: Vec<LiveScoutingPlayer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LpSnapshot {
    pub puuid_or_key: String,
    pub game_id: GameId,
    pub queue_id: u32,
    pub tier: String,
    pub division: String,
    pub lp: i32,
    pub wins: u32,
    pub losses: u32,
    pub recorded_at_epoch: i64,
}

#[inline]
pub fn compute_kda_ratio(kills: f32, deaths: f32, assists: f32) -> f32 {
    if deaths <= 0.0 {
        kills + assists
    } else {
        (kills + assists) / deaths
    }
}

pub fn format_kda(kills: u32, deaths: u32, assists: u32) -> String {
    if deaths == 0 && (kills + assists) > 0 {
        "Perfect".to_string()
    } else if deaths == 0 {
        "0.00".to_string()
    } else {
        format!("{:.2}", (kills + assists) as f32 / deaths as f32)
    }
}

/// Exact U.GG CS/min formula: `round((totalCs / (duration / 60)) * 10) / 10`.
#[inline]
pub fn compute_cs_per_min(total_cs: u32, duration_secs: u32) -> f32 {
    if duration_secs == 0 {
        return 0.0;
    }
    let raw = total_cs as f32 / (duration_secs as f32 / 60.0);
    (raw * 10.0).round() / 10.0
}

/// Exact U.GG numeric Elo mapping used in Head-to-Head lane advantage.
pub fn tier_elo_score(tier: &str, division: &str, lp: i32) -> i32 {
    let base = match tier.to_ascii_uppercase().as_str() {
        "IRON" => 0,
        "BRONZE" => 400,
        "SILVER" => 800,
        "GOLD" => 1200,
        "PLATINUM" => 1600,
        "EMERALD" => 1800,
        "DIAMOND" => 2000,
        "MASTER" | "GRANDMASTER" | "CHALLENGER" => 2400,
        _ => return 800, // Unranked baseline
    };
    let div = match division.to_ascii_uppercase().as_str() {
        "I" => 300,
        "II" => 200,
        "III" => 100,
        _ => 0,
    };
    base + div + lp.max(0)
}

/// U.GG client-side Head-to-Head lane advantage score (`seasonScore + championScore + eloBonus`).
pub fn compute_head_to_head_score(
    season_wr: f64,
    season_games: u32,
    champ_wr: f64,
    champ_games: u32,
    elo: i32,
    opp_elo: i32,
    opp_unranked: bool,
) -> f64 {
    let s_score = if season_games > 1 {
        season_wr * (season_games as f64).ln()
    } else {
        0.0
    };
    let mut c_score = if champ_games > 1 {
        champ_wr * (champ_games as f64).ln()
    } else {
        0.0
    };
    if champ_wr >= 0.7 && champ_games >= 5 {
        c_score += (champ_wr - season_wr) * (champ_games as f64).ln();
    }
    let elo_bonus = if opp_unranked && elo <= 800 {
        0.0
    } else {
        ((elo - opp_elo).max(0) as f64) / 250.0
    };
    s_score + c_score + elo_bonus
}

/// Reconstructs LP delta between two consecutive rank snapshots (mirrors U.GG `iw()`).
pub fn compute_lp_delta(prev: &LpSnapshot, curr: &LpSnapshot, won: bool) -> i32 {
    if prev.tier.eq_ignore_ascii_case(&curr.tier)
        && prev.division.eq_ignore_ascii_case(&curr.division)
    {
        return curr.lp - prev.lp;
    }
    let diff = curr.lp - prev.lp;
    if won && curr.lp < prev.lp {
        diff + 100
    } else if !won && curr.lp > prev.lp {
        diff - 100
    } else {
        diff
    }
}

/// Deterministic local player tags (used when Riot Official API is active without U.GG tags).
pub fn derive_local_player_tags(
    matches: &[MatchSummary],
    pool: &[ChampionPoolEntry],
) -> Vec<PlayerTag> {
    let mut tags = Vec::new();
    let non_remake: Vec<&MatchSummary> = matches.iter().filter(|m| !m.is_remake).collect();
    if non_remake.is_empty() {
        return tags;
    }

    // Win/Loss Streak
    let first_win = non_remake[0].win;
    let streak = non_remake.iter().take_while(|m| m.win == first_win).count();
    if streak >= 3 {
        if first_win {
            tags.push(PlayerTag {
                label: format!("Hot Streak ({streak}W)"),
                tooltip: format!("Won the last {streak} games in a row"),
                sentiment: TagSentiment::Positive,
            });
        } else {
            tags.push(PlayerTag {
                label: format!("Cold Streak ({streak}L)"),
                tooltip: format!("Lost the last {streak} games in a row"),
                sentiment: TagSentiment::Warning,
            });
        }
    }

    // OTP detection (>60% of recent games on one champion with >=5 games)
    if let Some(top) = pool.first() {
        let total_pool: u32 = pool.iter().map(|c| c.games).sum();
        if top.games >= 5 && total_pool > 0 && (top.games as f32 / total_pool as f32) >= 0.60 {
            tags.push(PlayerTag {
                label: format!("{} OTP", top.champion_name),
                tooltip: format!(
                    "{} games ({:.0}% WR) on {}",
                    top.games,
                    top.win_rate(),
                    top.champion_name
                ),
                sentiment: TagSentiment::Positive,
            });
        }
    }

    // Average CS/min
    let sr_matches: Vec<&&MatchSummary> = non_remake
        .iter()
        .filter(|m| !m.queue.is_aram() && m.role != Role::Support)
        .collect();
    if sr_matches.len() >= 3 {
        let avg_cs =
            sr_matches.iter().map(|m| m.cs_per_min()).sum::<f32>() / sr_matches.len() as f32;
        if avg_cs >= 7.5 {
            tags.push(PlayerTag {
                label: "High CS".into(),
                tooltip: format!("Averages {avg_cs:.1} CS/min in recent games"),
                sentiment: TagSentiment::Positive,
            });
        }
    }

    tags
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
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

    #[test]
    fn legacy_match_summary_deserializes_with_zero_defaults() {
        let legacy = serde_json::json!({
            "match_id": "EUW1_12345",
            "game_id": "lol",
            "queue": "RankedSolo",
            "champion_id": 103,
            "champion_name": "Ahri",
            "role": "mid",
            "win": true,
            "is_remake": false,
            "kills": 8,
            "deaths": 2,
            "assists": 7,
            "cs": 200,
            "jungle_cs": 10,
            "gold": 14000,
            "damage": 28000,
            "vision_score": 25,
            "kill_participation": 65.0,
            "level": 16,
            "duration_secs": 1800,
            "creation_epoch_ms": 1765400000000i64,
            "items": [6655, 3089, 3020],
            "lp_delta": 22,
            "carry_score": 89,
            "participants": []
        });

        let summary: MatchSummary = serde_json::from_value(legacy).expect("legacy match summary");
        assert_eq!(summary.match_id, "EUW1_12345");
        assert_eq!(summary.items, vec![6655, 3089, 3020]);
        assert_eq!(summary.trinket_id, 0);
        assert_eq!(summary.summoner_spells, [0, 0]);
        assert_eq!(summary.keystone_id, 0);
        assert_eq!(summary.sub_style_id, 0);
        assert_eq!(summary.max_multikill, 0);
        assert_eq!(summary.lp_delta, Some(22));
    }
}
