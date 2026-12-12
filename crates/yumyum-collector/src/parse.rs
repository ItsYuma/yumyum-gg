//! Riot match-v5 documents, filtered down to ten draft rows.

use serde::Deserialize;
use serde_json::Value;
use yumyum_core::{Role, same_patch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRow {
    pub champion_id: u32,
    pub role: Role,
    pub win: bool,
    pub team_id: u32,
    pub puuid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Remake,
    Patch,
    Queue,
    Roster,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeagueIdentity {
    Puuid(String),
    SummonerId(String),
}

#[derive(Debug, Deserialize)]
struct MatchFile {
    info: MatchInfo,
}

#[derive(Debug, Deserialize)]
struct MatchInfo {
    #[serde(default, rename = "gameDuration")]
    game_duration: u64,
    #[serde(default, rename = "gameStartTimestamp")]
    game_start: u64,
    #[serde(default, rename = "gameEndTimestamp")]
    game_end: u64,
    #[serde(default, rename = "gameVersion")]
    game_version: String,
    #[serde(default, rename = "queueId")]
    queue_id: u32,
    #[serde(default)]
    participants: Vec<Participant>,
}

#[derive(Debug, Deserialize)]
struct Participant {
    #[serde(default)]
    puuid: String,
    #[serde(default, rename = "championId")]
    champion_id: u32,
    #[serde(default, rename = "teamId")]
    team_id: u32,
    #[serde(default)]
    win: bool,
    #[serde(default, rename = "teamPosition")]
    team_position: String,
    #[serde(default, rename = "individualPosition")]
    individual_position: String,
}

pub fn classify_match(body: &str, target_patch: &str) -> Result<Vec<DraftRow>, ClassifyError> {
    let file: MatchFile =
        serde_json::from_str(body).map_err(|err| ClassifyError::Parse(err.to_string()))?;
    keep_match(&file.info, target_patch).map_err(ClassifyError::Skip)
}

#[derive(Debug)]
pub enum ClassifyError {
    Parse(String),
    Skip(SkipReason),
}

impl std::fmt::Display for ClassifyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(message) => write!(formatter, "match json: {message}"),
            Self::Skip(reason) => write!(formatter, "skipped {reason:?}"),
        }
    }
}

fn keep_match(info: &MatchInfo, target_patch: &str) -> Result<Vec<DraftRow>, SkipReason> {
    if info.queue_id != 420 {
        return Err(SkipReason::Queue);
    }
    if duration_secs(info) < 300 {
        return Err(SkipReason::Remake);
    }
    if !same_patch(&info.game_version, target_patch) {
        return Err(SkipReason::Patch);
    }
    if info.participants.len() != 10 {
        return Err(SkipReason::Roster);
    }
    let rows = info
        .participants
        .iter()
        .map(|player| DraftRow {
            champion_id: player.champion_id,
            role: player_role(player),
            win: player.win,
            team_id: player.team_id,
            puuid: player.puuid.clone(),
        })
        .collect();
    Ok(rows)
}

fn duration_secs(info: &MatchInfo) -> u64 {
    let raw = if info.game_duration == 0 && info.game_end > info.game_start {
        info.game_end.saturating_sub(info.game_start)
    } else {
        info.game_duration
    };
    if raw > 100_000 { raw / 1000 } else { raw }
}

fn player_role(player: &Participant) -> Role {
    let raw = if player.team_position.trim().is_empty() {
        player.individual_position.as_str()
    } else {
        player.team_position.as_str()
    };
    match Role::from_riot_str(raw) {
        Role::All => Role::None,
        role => role,
    }
}

/// League-v4 entries include `puuid`. Older payloads only have `summonerId`.
pub fn league_identity(entry: &Value) -> Option<LeagueIdentity> {
    let puuid = entry
        .get("puuid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(puuid) = puuid {
        return Some(LeagueIdentity::Puuid(puuid.to_string()));
    }
    let summoner = entry
        .get("summonerId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    Some(LeagueIdentity::SummonerId(summoner.to_string()))
}

pub fn entry_list(value: &Value) -> Vec<&Value> {
    if let Some(entries) = value.as_array() {
        return entries.iter().collect();
    }
    value
        .get("entries")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn player(id: u32, team: u32, win: bool, position: &str) -> serde_json::Value {
        json!({
            "puuid": format!("player-{id}"),
            "championId": id,
            "teamId": team,
            "win": win,
            "teamPosition": position
        })
    }

    fn document(duration: u64, version: &str, queue: u32) -> String {
        let blue = ["TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY"];
        let mut participants = Vec::new();
        for (index, position) in blue.iter().enumerate() {
            participants.push(player(10 + index as u32, 100, true, position));
        }
        for (index, position) in blue.iter().enumerate() {
            participants.push(player(20 + index as u32, 200, false, position));
        }
        json!({
            "info": {
                "gameDuration": duration,
                "gameVersion": version,
                "queueId": queue,
                "participants": participants
            }
        })
        .to_string()
    }

    #[test]
    fn ranked_match_on_the_target_patch_keeps_ten_rows() {
        let rows = classify_match(&document(1_812, "15.24.711.1234", 420), "15.24").unwrap();
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0].role, Role::Top);
        assert_eq!(rows[1].role, Role::Jungle);
        assert_eq!(rows[2].role, Role::Mid);
        assert_eq!(rows[3].role, Role::Adc);
        assert_eq!(rows[4].role, Role::Support);
        assert!(rows[0].win);
        assert!(!rows[5].win);
        assert_eq!(rows[0].puuid, "player-10");
    }

    #[test]
    fn remakes_and_other_patches_are_skipped() {
        let remake = classify_match(&document(180, "15.24.1", 420), "15.24").unwrap_err();
        assert!(matches!(remake, ClassifyError::Skip(SkipReason::Remake)));
        let other = classify_match(&document(1_600, "15.23.1", 420), "15.24").unwrap_err();
        assert!(matches!(other, ClassifyError::Skip(SkipReason::Patch)));
        let flex = classify_match(&document(1_600, "15.24.1", 440), "15.24").unwrap_err();
        assert!(matches!(flex, ClassifyError::Skip(SkipReason::Queue)));
    }

    #[test]
    fn league_entries_prefer_puuid_and_fall_back_to_summoner_id() {
        let direct = json!({"puuid": "abc", "summonerId": "old"});
        assert_eq!(
            league_identity(&direct),
            Some(LeagueIdentity::Puuid("abc".into()))
        );
        let legacy = json!({"summonerId": "sum-1", "puuid": ""});
        assert_eq!(
            league_identity(&legacy),
            Some(LeagueIdentity::SummonerId("sum-1".into()))
        );
        let wrapped = json!({"entries": [{"puuid": "from-league"}]});
        assert_eq!(entry_list(&wrapped).len(), 1);
    }
}
