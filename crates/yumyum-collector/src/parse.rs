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
    Afk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeagueIdentity {
    Puuid(String),
    SummonerId(String),
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(test), allow(dead_code))]
struct MatchFile {
    info: MatchInfo,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(test), allow(dead_code))]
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
#[cfg_attr(not(test), allow(dead_code))]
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

#[cfg_attr(not(test), allow(dead_code))]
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

#[cfg_attr(not(test), allow(dead_code))]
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

#[cfg_attr(not(test), allow(dead_code))]
fn duration_secs(info: &MatchInfo) -> u64 {
    let raw = if info.game_duration == 0 && info.game_end > info.game_start {
        info.game_end.saturating_sub(info.game_start)
    } else {
        info.game_duration
    };
    if raw > 100_000 { raw / 1000 } else { raw }
}

#[cfg_attr(not(test), allow(dead_code))]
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

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RichParticipant {
    pub participant_id: u8,
    pub puuid: String,
    pub champion_id: u32,
    pub champion_name: String,
    pub role: Role,
    pub team_id: u32,
    pub win: bool,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub cs: u32,
    pub jungle_cs: u32,
    pub gold_earned: u32,
    pub champ_level: u32,
    pub physical_damage: u32,
    pub magic_damage: u32,
    pub true_damage: u32,
    pub total_damage: u32,
    pub items: [u32; 6],
    pub summoner_spells: [u32; 2],
    pub primary_style_id: u32,
    pub sub_style_id: u32,
    pub perk_ids: Vec<u32>,
    pub stat_shards: Vec<u32>,
    pub starting_items: Vec<u32>,
    pub boots_item_id: Option<u32>,
    pub boots_secs: Option<u32>,
    pub completed_items: Vec<(u32, u32)>,
    pub skill_order: String,
    pub skill_priority: String,
    pub gd15: Option<i32>,
    pub csd15: Option<i32>,
    pub xpd15: Option<i32>,
    pub solo_kill_diff15: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RichMatch {
    pub queue_id: u32,
    pub duration_secs: u32,
    pub game_version: String,
    pub patch: String,
    pub bans: Vec<u32>,
    pub participants: Vec<RichParticipant>,
    pub avg_tier: String,
    pub has_timeline: bool,
}

impl RichMatch {
    pub fn draft_rows(&self) -> Vec<DraftRow> {
        self.participants
            .iter()
            .map(|player| DraftRow {
                champion_id: player.champion_id,
                role: player.role,
                win: player.win,
                team_id: player.team_id,
                puuid: player.puuid.clone(),
            })
            .collect()
    }
}

pub fn parse_rich_match(
    body: &str,
    target_patch: &str,
    allowed_queues: &[u32],
) -> Result<RichMatch, ClassifyError> {
    let root: Value =
        serde_json::from_str(body).map_err(|err| ClassifyError::Parse(err.to_string()))?;
    let info = root
        .get("info")
        .ok_or_else(|| ClassifyError::Parse("missing info".to_string()))?;
    let queue_id = json_u32(info, "queueId");
    if !allowed_queues.contains(&queue_id) {
        return Err(ClassifyError::Skip(SkipReason::Queue));
    }
    let version = info
        .get("gameVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !same_patch(version, target_patch) {
        return Err(ClassifyError::Skip(SkipReason::Patch));
    }
    let duration = match_duration_secs(info);
    let early_surrender = info
        .get("gameEndedInEarlySurrender")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if duration < 300 || early_surrender {
        return Err(ClassifyError::Skip(SkipReason::Remake));
    }
    let raw_players = info
        .get("participants")
        .and_then(Value::as_array)
        .ok_or_else(|| ClassifyError::Parse("missing participants".to_string()))?;
    let mut participants = Vec::with_capacity(raw_players.len());
    for (index, player) in raw_players.iter().enumerate() {
        if !player.is_object() {
            return Err(ClassifyError::Parse(
                "participant is not an object".to_string(),
            ));
        }
        participants.push(parse_participant(player, index));
    }
    if is_aram_queue(queue_id) {
        if participants.len() != 10 {
            return Err(ClassifyError::Skip(SkipReason::Roster));
        }
    } else if !standard_roster(&participants) {
        return Err(ClassifyError::Skip(SkipReason::Roster));
    }
    if duration >= 600
        && participants
            .iter()
            .any(|player| player.total_damage == 0 && player.champ_level <= 3)
    {
        return Err(ClassifyError::Skip(SkipReason::Afk));
    }
    Ok(RichMatch {
        queue_id,
        duration_secs: u32::try_from(duration).unwrap_or(u32::MAX),
        game_version: version.to_string(),
        patch: yumyum_core::patch_family(version),
        bans: parse_bans(info),
        participants,
        avg_tier: String::new(),
        has_timeline: false,
    })
}

fn parse_participant(player: &Value, index: usize) -> RichParticipant {
    let raw_id = json_u32(player, "participantId");
    let participant_id = if raw_id == 0 {
        u8::try_from(index + 1).unwrap_or(u8::MAX)
    } else {
        u8::try_from(raw_id).unwrap_or(u8::MAX)
    };
    let (primary_style_id, sub_style_id, perk_ids, stat_shards) = parse_perks(player);
    let mut items = [0; 6];
    for (slot, item) in items.iter_mut().enumerate() {
        *item = json_u32(player, &format!("item{slot}"));
    }
    RichParticipant {
        participant_id,
        puuid: player
            .get("puuid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        champion_id: json_u32(player, "championId"),
        champion_name: player
            .get("championName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        role: participant_role(player),
        team_id: json_u32(player, "teamId"),
        win: player.get("win").and_then(Value::as_bool).unwrap_or(false),
        kills: json_u32(player, "kills"),
        deaths: json_u32(player, "deaths"),
        assists: json_u32(player, "assists"),
        cs: json_u32(player, "totalMinionsKilled"),
        jungle_cs: json_u32(player, "neutralMinionsKilled"),
        gold_earned: json_u32(player, "goldEarned"),
        champ_level: json_u32(player, "champLevel"),
        physical_damage: json_u32(player, "physicalDamageDealtToChampions"),
        magic_damage: json_u32(player, "magicDamageDealtToChampions"),
        true_damage: json_u32(player, "trueDamageDealtToChampions"),
        total_damage: json_u32(player, "totalDamageDealtToChampions"),
        items,
        summoner_spells: [
            json_u32(player, "summoner1Id"),
            json_u32(player, "summoner2Id"),
        ],
        primary_style_id,
        sub_style_id,
        perk_ids,
        stat_shards,
        ..RichParticipant::default()
    }
}

fn parse_perks(player: &Value) -> (u32, u32, Vec<u32>, Vec<u32>) {
    let Some(perks) = player.get("perks") else {
        return (0, 0, Vec::new(), Vec::new());
    };
    let mut stat_shards = Vec::new();
    if let Some(stats) = perks.get("statPerks") {
        for key in ["offense", "flex", "defense"] {
            let id = json_u32(stats, key);
            if id > 0 {
                stat_shards.push(id);
            }
        }
    }
    let mut primary_style_id = 0;
    let mut sub_style_id = 0;
    let mut perk_ids = Vec::new();
    if let Some(styles) = perks.get("styles").and_then(Value::as_array) {
        for (index, style) in styles.iter().enumerate() {
            let style_id = json_u32(style, "style");
            if index == 0 {
                primary_style_id = style_id;
            } else if index == 1 {
                sub_style_id = style_id;
            }
            let Some(selections) = style.get("selections").and_then(Value::as_array) else {
                continue;
            };
            for selection in selections {
                let perk = json_u32(selection, "perk");
                if perk > 0 {
                    perk_ids.push(perk);
                }
            }
        }
    }
    (primary_style_id, sub_style_id, perk_ids, stat_shards)
}

fn parse_bans(info: &Value) -> Vec<u32> {
    let Some(teams) = info.get("teams").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut bans = Vec::new();
    for team in teams {
        let Some(list) = team.get("bans").and_then(Value::as_array) else {
            continue;
        };
        let mut ordered: Vec<(u32, u32)> = list
            .iter()
            .filter_map(|ban| {
                let champion_id = json_u32(ban, "championId");
                if champion_id == 0 {
                    None
                } else {
                    Some((json_u32(ban, "pickTurn"), champion_id))
                }
            })
            .collect();
        ordered.sort_by_key(|(turn, champion_id)| (*turn, *champion_id));
        bans.extend(ordered.into_iter().map(|(_, champion_id)| champion_id));
    }
    bans
}

fn participant_role(player: &Value) -> Role {
    let team_position = player
        .get("teamPosition")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let individual = player
        .get("individualPosition")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let raw = if team_position.is_empty() {
        individual
    } else {
        team_position
    };
    match Role::from_riot_str(raw) {
        Role::All => Role::None,
        role => role,
    }
}

fn standard_roster(participants: &[RichParticipant]) -> bool {
    if participants.len() != 10 {
        return false;
    }
    let mut teams: std::collections::HashMap<u32, Vec<Role>> = std::collections::HashMap::new();
    for player in participants {
        teams.entry(player.team_id).or_default().push(player.role);
    }
    if teams.len() != 2 {
        return false;
    }
    teams.values().all(|roles| {
        if roles.len() != 5 {
            return false;
        }
        let mut seen = [false; 5];
        for role in roles {
            let index = match role {
                Role::Top => 0,
                Role::Jungle => 1,
                Role::Mid => 2,
                Role::Adc => 3,
                Role::Support => 4,
                Role::None | Role::All => return false,
            };
            if seen[index] {
                return false;
            }
            seen[index] = true;
        }
        seen.iter().all(|flag| *flag)
    })
}

fn is_aram_queue(queue_id: u32) -> bool {
    matches!(queue_id, 450 | 2400 | 2450)
}

fn match_duration_secs(info: &Value) -> u64 {
    let game_duration = json_u64(info, "gameDuration");
    let game_start = json_u64(info, "gameStartTimestamp");
    let game_end = json_u64(info, "gameEndTimestamp");
    let raw = if game_duration == 0 && game_end > game_start {
        game_end.saturating_sub(game_start)
    } else {
        game_duration
    };
    if raw > 100_000 { raw / 1000 } else { raw }
}

fn json_u64(value: &Value, key: &str) -> u64 {
    value
        .get(key)
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
                .or_else(|| value.as_f64().map(|number| number as u64))
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
        .unwrap_or(0)
}

fn json_u32(value: &Value, key: &str) -> u32 {
    u32::try_from(json_u64(value, key)).unwrap_or(u32::MAX)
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

    fn rich_player(
        id: u32,
        team: u32,
        win: bool,
        position: &str,
        damage: u32,
        level: u32,
    ) -> serde_json::Value {
        json!({
            "participantId": id,
            "puuid": format!("player-{id}"),
            "championId": 100 + id,
            "championName": format!("Champ{id}"),
            "teamId": team,
            "win": win,
            "teamPosition": position,
            "kills": 4,
            "deaths": 2,
            "assists": 6,
            "totalMinionsKilled": 180,
            "neutralMinionsKilled": 12,
            "goldEarned": 12000,
            "champLevel": level,
            "physicalDamageDealtToChampions": damage / 4,
            "magicDamageDealtToChampions": damage / 2,
            "trueDamageDealtToChampions": damage / 4,
            "totalDamageDealtToChampions": damage,
            "item0": 1055,
            "item1": 3031,
            "item2": 0,
            "item3": 0,
            "item4": 0,
            "item5": 0,
            "summoner1Id": 4,
            "summoner2Id": 12,
            "perks": {
                "statPerks": {"defense": 5001, "flex": 5008, "offense": 5005},
                "styles": [
                    {
                        "style": 8000,
                        "selections": [
                            {"perk": 8010},
                            {"perk": 9111},
                            {"perk": 9104},
                            {"perk": 8014}
                        ]
                    },
                    {
                        "style": 8100,
                        "selections": [
                            {"perk": 8143},
                            {"perk": 8139}
                        ]
                    }
                ]
            }
        })
    }

    fn rich_document(duration: u64, queue: u32, early: bool, afk: bool, duplicate: bool) -> String {
        let mut blue = ["TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY"];
        if duplicate {
            blue[1] = "MIDDLE";
        }
        let positions = if queue == 450 {
            ["", "", "", "", ""]
        } else {
            blue
        };
        let mut participants = Vec::new();
        for (index, position) in positions.iter().enumerate() {
            let afk_player = afk && index == 0;
            participants.push(rich_player(
                index as u32 + 1,
                100,
                true,
                position,
                if afk_player { 0 } else { 8_000 },
                if afk_player { 2 } else { 16 },
            ));
        }
        for (index, position) in positions.iter().enumerate() {
            participants.push(rich_player(
                index as u32 + 6,
                200,
                false,
                position,
                8_000,
                15,
            ));
        }
        json!({
            "info": {
                "gameDuration": duration,
                "gameVersion": "15.24.711.1234",
                "queueId": queue,
                "gameEndedInEarlySurrender": early,
                "participants": participants,
                "teams": [
                    {"teamId": 100, "bans": [
                        {"championId": 0, "pickTurn": 1},
                        {"championId": 122, "pickTurn": 3},
                        {"championId": 64, "pickTurn": 2}
                    ]},
                    {"teamId": 200, "bans": [
                        {"championId": 103, "pickTurn": 1}
                    ]}
                ]
            }
        })
        .to_string()
    }

    #[test]
    fn rich_parser_rejects_remakes_afks_and_duplicate_roles() {
        let allowed = [420, 440, 450];
        let remake = parse_rich_match(
            &rich_document(180, 420, false, false, false),
            "15.24",
            &allowed,
        )
        .unwrap_err();
        assert!(matches!(remake, ClassifyError::Skip(SkipReason::Remake)));
        let surrendered = parse_rich_match(
            &rich_document(1_600, 420, true, false, false),
            "15.24",
            &allowed,
        )
        .unwrap_err();
        assert!(matches!(
            surrendered,
            ClassifyError::Skip(SkipReason::Remake)
        ));
        let afk = parse_rich_match(
            &rich_document(1_200, 420, false, true, false),
            "15.24",
            &allowed,
        )
        .unwrap_err();
        assert!(matches!(afk, ClassifyError::Skip(SkipReason::Afk)));
        let duplicate = parse_rich_match(
            &rich_document(1_600, 420, false, false, true),
            "15.24",
            &allowed,
        )
        .unwrap_err();
        assert!(matches!(duplicate, ClassifyError::Skip(SkipReason::Roster)));
    }

    #[test]
    fn rich_parser_keeps_aram_and_reads_bans_perks_and_damage() {
        let allowed = [420, 440, 450];
        let aram = parse_rich_match(
            &rich_document(1_200, 450, false, false, false),
            "15.24",
            &allowed,
        )
        .unwrap();
        assert_eq!(aram.participants.len(), 10);
        assert!(
            aram.participants
                .iter()
                .all(|player| player.role == Role::None)
        );
        assert_eq!(aram.queue_id, 450);

        let ranked = parse_rich_match(
            &rich_document(1_812, 420, false, false, false),
            "15.24",
            &allowed,
        )
        .unwrap();
        assert_eq!(ranked.bans, vec![64, 122, 103]);
        assert_eq!(ranked.patch, "15.24");
        let top = &ranked.participants[0];
        assert_eq!(top.role, Role::Top);
        assert_eq!(top.physical_damage, 2_000);
        assert_eq!(top.magic_damage, 4_000);
        assert_eq!(top.true_damage, 2_000);
        assert_eq!(top.total_damage, 8_000);
        assert_eq!(top.primary_style_id, 8000);
        assert_eq!(top.sub_style_id, 8100);
        assert_eq!(top.perk_ids, vec![8010, 9111, 9104, 8014, 8143, 8139]);
        assert_eq!(top.stat_shards, vec![5005, 5008, 5001]);
        assert_eq!(top.summoner_spells, [4, 12]);
        assert_eq!(top.items[0], 1055);
        assert_eq!(top.cs, 180);
        assert_eq!(top.jungle_cs, 12);
        assert_eq!(ranked.draft_rows().len(), 10);

        let flex_only = parse_rich_match(
            &rich_document(1_600, 440, false, false, false),
            "15.24",
            &[420],
        )
        .unwrap_err();
        assert!(matches!(flex_only, ClassifyError::Skip(SkipReason::Queue)));
    }
}
