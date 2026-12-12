//! Chronological match-v5 timeline extraction.
//!
//! Item undos rewind the matching buy or sell so an accidental purchase never
//! becomes a starting item or a core item. Skill ranks ignore evolve events.
//! Lane deltas use the frame nearest 15:00.

use yumyum_core::{QueueType, Role};

use crate::items::ItemClassifier;
use crate::parse::RichMatch;

const START_WINDOW_MS: u64 = 90_000;
const LANE_TARGET_MS: u64 = 900_000;
const LANE_NEAR_MS: u64 = 870_000;
const LANE_MIN_MS: u64 = 600_000;
const SKILL_CAP: usize = 18;

#[derive(Debug, Clone)]
struct Purchase {
    item_id: u32,
    timestamp_ms: u64,
    undone: bool,
    sold: bool,
    sold_at_ms: u64,
}

struct SkillSlot {
    letter: char,
    rank: u8,
    reached_five_at: Option<usize>,
    reached_rank_at: [Option<usize>; 6],
}

pub fn timeline_selected(match_id: &str, rate: f32) -> bool {
    if !rate.is_finite() || rate <= 0.0 {
        return false;
    }
    if rate >= 1.0 {
        return true;
    }
    let bucket = stable_hash(match_id) % 10_000;
    (bucket as f32) < rate * 10_000.0
}

pub fn apply_timeline(
    game: &mut RichMatch,
    body: &str,
    items: &ItemClassifier,
) -> Result<(), String> {
    let root: serde_json::Value =
        serde_json::from_str(body).map_err(|err| format!("timeline json: {err}"))?;
    let info = root
        .get("info")
        .ok_or_else(|| "timeline json: missing info".to_string())?;
    let frames = info
        .get("frames")
        .and_then(|value| value.as_array())
        .ok_or_else(|| "timeline json: missing frames".to_string())?;

    let mut events = Vec::new();
    for frame in frames {
        let Some(frame_events) = frame.get("events").and_then(|value| value.as_array()) else {
            continue;
        };
        events.extend(frame_events);
    }
    events.sort_by_key(|event| json_u64(event, "timestamp"));

    let mut purchases: Vec<Vec<Purchase>> = vec![Vec::new(); 11];
    let mut skills: Vec<String> = vec![String::new(); 11];
    let mut solo_kills = vec![0i32; 11];
    let mut solo_deaths = vec![0i32; 11];

    for event in &events {
        let kind = event
            .get("type")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let timestamp = json_u64(event, "timestamp");
        let participant = json_u64(event, "participantId") as usize;
        match kind {
            "ITEM_PURCHASED" => {
                let item_id = json_u32(event, "itemId");
                if (1..=10).contains(&participant) && item_id != 0 {
                    purchases[participant].push(Purchase {
                        item_id,
                        timestamp_ms: timestamp,
                        undone: false,
                        sold: false,
                        sold_at_ms: 0,
                    });
                }
            }
            "ITEM_SOLD" => {
                let item_id = json_u32(event, "itemId");
                if let Some(purchase) = latest_purchase(&mut purchases, participant, |purchase| {
                    !purchase.undone && !purchase.sold && purchase.item_id == item_id
                }) {
                    purchase.sold = true;
                    purchase.sold_at_ms = timestamp;
                }
            }
            "ITEM_UNDO" => apply_undo(&mut purchases, participant, event),
            "SKILL_LEVEL_UP" => {
                if !normal_level_up(event) || !(1..=10).contains(&participant) {
                    continue;
                }
                let Some(letter) = skill_letter(json_u32(event, "skillSlot")) else {
                    continue;
                };
                let order = &mut skills[participant];
                if order.chars().count() < SKILL_CAP {
                    order.push(letter);
                }
            }
            "CHAMPION_KILL" if timestamp < LANE_TARGET_MS => {
                record_solo_kill(game, event, &mut solo_kills, &mut solo_deaths);
            }
            _ => {}
        }
    }

    let lane_frame = select_lane_frame(frames);
    let lanes = !QueueType::from_queue_id(game.queue_id).is_aram();
    let lane_deltas: Vec<Option<(i32, i32, i32)>> = if lanes {
        game.participants
            .iter()
            .map(|player| lane_frame.and_then(|frame| lane_delta(frame, player, game)))
            .collect()
    } else {
        vec![None; game.participants.len()]
    };

    for (player, delta) in game.participants.iter_mut().zip(lane_deltas) {
        let index = usize::from(player.participant_id);
        if !(1..=10).contains(&index) {
            continue;
        }
        let log = &purchases[index];
        player.starting_items = starting_items(log, items);
        let (boots_id, boots_secs) = boots_from(log, items);
        player.boots_item_id = boots_id;
        player.boots_secs = boots_secs;
        player.completed_items = completed_from(log, items);
        player.skill_order = skills[index].clone();
        player.skill_priority = skill_priority(&player.skill_order);
        if let Some((gold, cs, xp)) = delta {
            player.gd15 = Some(gold);
            player.csd15 = Some(cs);
            player.xpd15 = Some(xp);
        }
        if lanes {
            player.solo_kill_diff15 = Some(solo_kills[index] - solo_deaths[index]);
        }
    }
    game.has_timeline = true;
    Ok(())
}

pub fn skill_priority(order: &str) -> String {
    let mut slots = [
        SkillSlot::new('Q'),
        SkillSlot::new('W'),
        SkillSlot::new('E'),
    ];
    for (index, letter) in order.chars().enumerate() {
        let Some(slot) = slots.iter_mut().find(|slot| slot.letter == letter) else {
            continue;
        };
        if slot.rank >= 5 {
            continue;
        }
        slot.rank += 1;
        slot.reached_rank_at[usize::from(slot.rank)] = Some(index);
        if slot.rank == 5 {
            slot.reached_five_at = Some(index);
        }
    }
    let any_five = slots.iter().any(|slot| slot.reached_five_at.is_some());
    if any_five {
        let mut reached: Vec<&SkillSlot> = slots
            .iter()
            .filter(|slot| slot.reached_five_at.is_some())
            .collect();
        reached.sort_by_key(|slot| slot.reached_five_at.unwrap_or(usize::MAX));
        let mut rest: Vec<&SkillSlot> = slots
            .iter()
            .filter(|slot| slot.reached_five_at.is_none())
            .collect();
        rest.sort_by(|left, right| slot_rank_order(left, right));
        return reached
            .into_iter()
            .chain(rest)
            .map(|slot| slot.letter)
            .collect();
    }
    slots.sort_by(|left, right| slot_rank_order(left, right));
    slots.iter().map(|slot| slot.letter).collect()
}

impl SkillSlot {
    fn new(letter: char) -> Self {
        Self {
            letter,
            rank: 0,
            reached_five_at: None,
            reached_rank_at: [None; 6],
        }
    }

    fn reached_current(&self) -> Option<usize> {
        self.reached_rank_at[usize::from(self.rank)]
    }
}

fn slot_rank_order(left: &SkillSlot, right: &SkillSlot) -> std::cmp::Ordering {
    right.rank.cmp(&left.rank).then_with(|| {
        left.reached_current()
            .unwrap_or(usize::MAX)
            .cmp(&right.reached_current().unwrap_or(usize::MAX))
    })
}

fn apply_undo(purchases: &mut [Vec<Purchase>], participant: usize, event: &serde_json::Value) {
    let before_id = json_u32(event, "beforeId");
    let after_id = json_u32(event, "afterId");
    if before_id != 0 {
        if let Some(purchase) = latest_purchase(purchases, participant, |purchase| {
            !purchase.undone && purchase.item_id == before_id
        }) {
            purchase.undone = true;
        }
        return;
    }
    if after_id != 0
        && let Some(purchase) = latest_purchase(purchases, participant, |purchase| {
            purchase.sold && !purchase.undone && purchase.item_id == after_id
        })
    {
        purchase.sold = false;
        purchase.sold_at_ms = 0;
    }
}

fn latest_purchase(
    purchases: &mut [Vec<Purchase>],
    participant: usize,
    predicate: impl Fn(&Purchase) -> bool,
) -> Option<&mut Purchase> {
    purchases
        .get_mut(participant)?
        .iter_mut()
        .rev()
        .find(|purchase| predicate(purchase))
}

fn starting_items(log: &[Purchase], items: &ItemClassifier) -> Vec<u32> {
    let mut kept = Vec::new();
    for purchase in log {
        if purchase.undone || purchase.timestamp_ms > START_WINDOW_MS {
            continue;
        }
        if purchase.sold && purchase.sold_at_ms <= START_WINDOW_MS {
            continue;
        }
        if items.is_boot(purchase.item_id) || !items.counts_as_starting(purchase.item_id) {
            continue;
        }
        if items.is_potion(purchase.item_id) || !kept.contains(&purchase.item_id) {
            kept.push(purchase.item_id);
        }
    }
    kept
}

fn boots_from(log: &[Purchase], items: &ItemClassifier) -> (Option<u32>, Option<u32>) {
    let mut basic: Option<(u32, u32)> = None;
    let mut completed: Option<(u32, u32)> = None;
    for purchase in log
        .iter()
        .filter(|purchase| !purchase.undone && items.is_boot(purchase.item_id))
    {
        let secs = seconds(purchase.timestamp_ms);
        if items.is_completed_boot(purchase.item_id) {
            completed = Some((purchase.item_id, secs));
        } else if completed.is_none() {
            basic = Some((purchase.item_id, secs));
        }
    }
    let chosen = completed.or(basic);
    (chosen.map(|(id, _)| id), chosen.map(|(_, secs)| secs))
}

fn completed_from(log: &[Purchase], items: &ItemClassifier) -> Vec<(u32, u32)> {
    log.iter()
        .filter(|purchase| !purchase.undone && items.is_legendary(purchase.item_id))
        .map(|purchase| (purchase.item_id, seconds(purchase.timestamp_ms)))
        .collect()
}

fn seconds(timestamp_ms: u64) -> u32 {
    u32::try_from(timestamp_ms / 1000).unwrap_or(u32::MAX)
}

fn select_lane_frame(frames: &[serde_json::Value]) -> Option<&serde_json::Value> {
    let mut nearest: Option<&serde_json::Value> = None;
    let mut nearest_distance = u64::MAX;
    let mut last_after_ten: Option<&serde_json::Value> = None;
    for frame in frames {
        let timestamp = json_u64(frame, "timestamp");
        if timestamp >= LANE_MIN_MS {
            last_after_ten = Some(frame);
        }
        if timestamp >= LANE_NEAR_MS {
            let distance = timestamp.abs_diff(LANE_TARGET_MS);
            let replace = match nearest {
                None => true,
                Some(current) => {
                    distance < nearest_distance
                        || (distance == nearest_distance
                            && timestamp < json_u64(current, "timestamp"))
                }
            };
            if replace {
                nearest = Some(frame);
                nearest_distance = distance;
            }
        }
    }
    nearest.or(last_after_ten)
}

fn lane_delta(
    frame: &serde_json::Value,
    player: &crate::parse::RichParticipant,
    game: &RichMatch,
) -> Option<(i32, i32, i32)> {
    if !matches!(
        player.role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    ) {
        return None;
    }
    let opponent = game.participants.iter().find(|other| {
        other.participant_id != player.participant_id
            && other.team_id != player.team_id
            && other.role == player.role
    })?;
    let mine = frame_stats(frame, player.participant_id)?;
    let theirs = frame_stats(frame, opponent.participant_id)?;
    Some((
        mine.gold - theirs.gold,
        mine.cs - theirs.cs,
        mine.xp - theirs.xp,
    ))
}

struct FrameStats {
    gold: i32,
    cs: i32,
    xp: i32,
}

fn frame_stats(frame: &serde_json::Value, participant_id: u8) -> Option<FrameStats> {
    let frames = frame.get("participantFrames")?;
    let key = participant_id.to_string();
    let stats = frames
        .get(&key)
        .or_else(|| frames.get(participant_id.to_string()))?;
    let gold = json_i32(stats, "totalGold");
    let cs =
        json_i32(stats, "minionsKilled").saturating_add(json_i32(stats, "jungleMinionsKilled"));
    let xp = json_i32(stats, "xp");
    Some(FrameStats { gold, cs, xp })
}

fn record_solo_kill(
    game: &RichMatch,
    event: &serde_json::Value,
    solo_kills: &mut [i32],
    solo_deaths: &mut [i32],
) {
    if !assists_empty(event) {
        return;
    }
    let killer = json_u32(event, "killerId");
    let victim = json_u32(event, "victimId");
    if !(1..=10).contains(&killer) || !(1..=10).contains(&victim) || killer == victim {
        return;
    }
    let Some(killer_player) = find_player(game, killer) else {
        return;
    };
    let Some(victim_player) = find_player(game, victim) else {
        return;
    };
    if killer_player.team_id == victim_player.team_id || killer_player.role != victim_player.role {
        return;
    }
    if !matches!(
        killer_player.role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    ) {
        return;
    }
    solo_kills[killer as usize] += 1;
    solo_deaths[victim as usize] += 1;
}

fn find_player(game: &RichMatch, participant_id: u32) -> Option<&crate::parse::RichParticipant> {
    let id = u8::try_from(participant_id).ok()?;
    game.participants
        .iter()
        .find(|player| player.participant_id == id)
}

fn assists_empty(event: &serde_json::Value) -> bool {
    match event.get("assistingParticipantIds") {
        None => true,
        Some(value) => value.as_array().is_none_or(|ids| ids.is_empty()),
    }
}

fn normal_level_up(event: &serde_json::Value) -> bool {
    match event.get("levelUpType").and_then(|value| value.as_str()) {
        None => true,
        Some(kind) => kind.eq_ignore_ascii_case("NORMAL"),
    }
}

fn skill_letter(slot: u32) -> Option<char> {
    Some(match slot {
        1 => 'Q',
        2 => 'W',
        3 => 'E',
        4 => 'R',
        _ => return None,
    })
}

fn stable_hash(text: &str) -> u32 {
    let mut hash = 2_166_136_261u32;
    for byte in text.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash
}

fn json_u64(value: &serde_json::Value, key: &str) -> u64 {
    value
        .get(key)
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_f64().map(|number| number as u64))
        })
        .unwrap_or(0)
}

fn json_u32(value: &serde_json::Value, key: &str) -> u32 {
    u32::try_from(json_u64(value, key)).unwrap_or(u32::MAX)
}

fn json_i32(value: &serde_json::Value, key: &str) -> i32 {
    value
        .get(key)
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
                .or_else(|| value.as_f64().map(|number| number as i64))
        })
        .and_then(|number| i32::try_from(number).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{RichMatch, RichParticipant};
    use serde_json::json;
    use yumyum_core::Role;

    fn player(id: u8, champion: u32, role: Role, team: u32) -> RichParticipant {
        RichParticipant {
            participant_id: id,
            puuid: format!("p{id}"),
            champion_id: champion,
            champion_name: format!("c{champion}"),
            role,
            team_id: team,
            win: team == 100,
            ..RichParticipant::default()
        }
    }

    fn sample_game() -> RichMatch {
        let roles = [Role::Top, Role::Jungle, Role::Mid, Role::Adc, Role::Support];
        let mut participants = Vec::new();
        for (index, role) in roles.iter().enumerate() {
            participants.push(player(index as u8 + 1, 10 + index as u32, *role, 100));
            participants.push(player(index as u8 + 6, 20 + index as u32, *role, 200));
        }
        RichMatch {
            queue_id: 420,
            duration_secs: 1_800,
            game_version: "15.24.1".into(),
            patch: "15.24".into(),
            bans: Vec::new(),
            participants,
            avg_tier: String::new(),
            has_timeline: false,
        }
    }

    fn skill_events() -> Vec<serde_json::Value> {
        let order = "QWEQQRQWQWRWWEEERE";
        order
            .chars()
            .enumerate()
            .map(|(index, letter)| {
                let slot = match letter {
                    'Q' => 1,
                    'W' => 2,
                    'E' => 3,
                    _ => 4,
                };
                json!({
                    "type": "SKILL_LEVEL_UP",
                    "timestamp": 20_000 + index as u64 * 30_000,
                    "participantId": 1,
                    "skillSlot": slot,
                    "levelUpType": "NORMAL"
                })
            })
            .chain(std::iter::once(json!({
                "type": "SKILL_LEVEL_UP",
                "timestamp": 25_000,
                "participantId": 1,
                "skillSlot": 1,
                "levelUpType": "EVOLVE"
            })))
            .collect()
    }

    fn timeline_body(frame_ts: u64, gold: i32) -> String {
        let mut events = vec![
            json!({"type": "ITEM_PURCHASED", "timestamp": 1_000, "participantId": 1, "itemId": 1055}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 2_000, "participantId": 1, "itemId": 2003}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 3_000, "participantId": 1, "itemId": 1036}),
            json!({"type": "ITEM_UNDO", "timestamp": 4_000, "participantId": 1, "beforeId": 1036, "afterId": 0, "goldGain": 350}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 5_000, "participantId": 1, "itemId": 2003}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 10_000, "participantId": 1, "itemId": 3340}),
            json!({"type": "ITEM_SOLD", "timestamp": 20_000, "participantId": 1, "itemId": 2003}),
            json!({"type": "ITEM_UNDO", "timestamp": 25_000, "participantId": 1, "beforeId": 0, "afterId": 2003, "goldGain": -20}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 30_000, "participantId": 1, "itemId": 1001}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 400_000, "participantId": 1, "itemId": 3006}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 500_000, "participantId": 1, "itemId": 3072}),
            json!({"type": "ITEM_UNDO", "timestamp": 510_000, "participantId": 1, "beforeId": 3072, "afterId": 0, "goldGain": 3400}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 600_000, "participantId": 1, "itemId": 3031}),
            json!({"type": "ITEM_DESTROYED", "timestamp": 600_100, "participantId": 1, "itemId": 1038}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 800_000, "participantId": 1, "itemId": 3036}),
            json!({"type": "ITEM_PURCHASED", "timestamp": 1_000_000, "participantId": 1, "itemId": 3094}),
            json!({"type": "CHAMPION_KILL", "timestamp": 100_000, "killerId": 1, "victimId": 6, "assistingParticipantIds": [2]}),
            json!({"type": "CHAMPION_KILL", "timestamp": 800_000, "killerId": 1, "victimId": 6, "assistingParticipantIds": []}),
            json!({"type": "CHAMPION_KILL", "timestamp": 950_000, "killerId": 1, "victimId": 6, "assistingParticipantIds": []}),
        ];
        events.extend(skill_events());
        json!({
            "info": {
                "frames": [
                    {"timestamp": 0, "participantFrames": {}, "events": events},
                    {
                        "timestamp": frame_ts,
                        "participantFrames": {
                            "1": {"totalGold": gold, "minionsKilled": 90, "jungleMinionsKilled": 0, "xp": 6000},
                            "6": {"totalGold": gold - 800, "minionsKilled": 70, "jungleMinionsKilled": 0, "xp": 5400}
                        },
                        "events": []
                    },
                    {
                        "timestamp": 960_000,
                        "participantFrames": {
                            "1": {"totalGold": 99_999, "minionsKilled": 1, "jungleMinionsKilled": 0, "xp": 1},
                            "6": {"totalGold": 1, "minionsKilled": 1, "jungleMinionsKilled": 0, "xp": 1}
                        },
                        "events": []
                    }
                ]
            }
        })
        .to_string()
    }

    #[test]
    fn undo_unwinds_buys_and_sells_before_cores_are_recorded() {
        let items = ItemClassifier::fallback();
        let mut game = sample_game();
        apply_timeline(&mut game, &timeline_body(900_000, 5_000), &items).unwrap();
        let mid = game
            .participants
            .iter()
            .find(|player| player.participant_id == 1)
            .unwrap();
        assert_eq!(mid.starting_items, vec![1055, 2003, 2003]);
        assert!(!mid.starting_items.contains(&1036));
        assert!(!mid.starting_items.contains(&3340));
        assert_eq!(mid.boots_item_id, Some(3006));
        assert_eq!(mid.boots_secs, Some(400));
        assert_eq!(
            mid.completed_items,
            vec![(3031, 600), (3036, 800), (3094, 1_000)]
        );
        assert!(mid.completed_items.iter().all(|(id, _)| *id != 3072));
        assert_eq!(mid.skill_order, "QWEQQRQWQWRWWEEERE");
        assert_eq!(mid.skill_order.chars().count(), 18);
        assert_eq!(mid.skill_priority, "QWE");
        assert_eq!(mid.gd15, Some(800));
        assert_eq!(mid.csd15, Some(20));
        assert_eq!(mid.xpd15, Some(600));
        assert_eq!(mid.solo_kill_diff15, Some(1));
        let enemy = game
            .participants
            .iter()
            .find(|player| player.participant_id == 6)
            .unwrap();
        assert_eq!(enemy.gd15, Some(-800));
        assert_eq!(enemy.csd15, Some(-20));
        assert_eq!(enemy.xpd15, Some(-600));
        assert_eq!(enemy.solo_kill_diff15, Some(-1));
        assert!(game.has_timeline);
    }

    #[test]
    fn a_game_that_ends_before_fifteen_uses_the_last_lane_frame() {
        let items = ItemClassifier::fallback();
        let mut game = sample_game();
        let body = json!({
            "info": {
                "frames": [
                    {"timestamp": 600_000, "participantFrames": {
                        "1": {"totalGold": 1000, "minionsKilled": 40, "jungleMinionsKilled": 0, "xp": 3000},
                        "6": {"totalGold": 1000, "minionsKilled": 40, "jungleMinionsKilled": 0, "xp": 3000}
                    }, "events": []},
                    {"timestamp": 720_000, "participantFrames": {
                        "1": {"totalGold": 3000, "minionsKilled": 80, "jungleMinionsKilled": 5, "xp": 5000},
                        "6": {"totalGold": 2500, "minionsKilled": 70, "jungleMinionsKilled": 0, "xp": 4500}
                    }, "events": []}
                ]
            }
        })
        .to_string();
        apply_timeline(&mut game, &body, &items).unwrap();
        let mid = game
            .participants
            .iter()
            .find(|player| player.participant_id == 1)
            .unwrap();
        assert_eq!(mid.gd15, Some(500));
        assert_eq!(mid.csd15, Some(15));
        assert_eq!(mid.xpd15, Some(500));
    }

    #[test]
    fn partial_skill_order_sorts_by_rank_reached() {
        assert_eq!(skill_priority("QWEQW"), "QWE");
        assert_eq!(skill_priority(""), "QWE");
    }

    #[test]
    fn timeline_sampling_is_deterministic_and_monotonic() {
        assert!(!timeline_selected("EUW1_1", 0.0));
        assert!(timeline_selected("EUW1_1", 1.0));
        assert_eq!(
            timeline_selected("EUW1_99", 0.35),
            timeline_selected("EUW1_99", 0.35)
        );
        let low = timeline_selected("EUW1_42", 0.1);
        let high = timeline_selected("EUW1_42", 0.9);
        assert!(high || !low);
    }
}
