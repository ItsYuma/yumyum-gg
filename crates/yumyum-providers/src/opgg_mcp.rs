//! Official OP.GG Streamable HTTP MCP client (`https://mcp-api.op.gg/mcp`).
//!
//! Tool results use OP.GG's compact class-schema text. Requests are spaced and
//! capped so a session cannot burst the public endpoint. HTTP 429 and 5xx open
//! a cooldown so callers can serve cached data instead of retrying.

use crate::util::{
    build_http_client, json_f64, json_i32, json_str, json_u32, normalize_duration_secs,
    now_epoch_secs,
};
use anyhow::{Context, Result};
use async_trait::async_trait;
use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use yumyum_core::{
    BuildDamageStyle, BuildProvider, ChampionBuild, ChampionCatalog, ChampionMatchupIntel,
    ChampionPoolEntry, DamageType, DraftCounterEntry, DraftMetaTable, DraftSynergyEntry, GameId,
    ItemOption, LaneMetaChampion, LiveGameScouting, MatchDetail, MatchParticipant,
    MatchPlayerDetail, MatchSummary, PlayerProfile, ProfileProvider, QueueType, RankedEntry,
    Region, RiotId, Role, TeamObjectives, derive_local_player_tags, normalize_rate,
};

const OPGG_MCP_URL: &str = "https://mcp-api.op.gg/mcp";
const CLIENT_APP: &str = "YumYumGG/0.1";
const USER_AGENT: &str = "YumYumGG/0.1";

const BUILD_FIELDS: &[&str] = &[
    "champion",
    "position",
    "data.boots.{ids[],play,win}",
    "data.core_items.{ids[],play,win}",
    "data.fourth_items[].{ids[],play,win}",
    "data.last_items[].{ids[],play,win}",
    "data.starter_items.{ids[],play,win}",
    "data.summoner_spells.{ids[],play,win}",
    "data.runes.{primary_page_id,primary_rune_ids[],secondary_page_id,secondary_rune_ids[],stat_mod_ids[],play,win}",
    "data.skill_masteries.{ids[],play,win}",
    "data.skills.{order[],play,win}",
    "data.summary.average_stats.{play,win_rate}",
];

const LANE_META_FIELDS: &[&str] = &[
    "data.positions.top[].{ban_rate,champion,is_rip,kda,pick_rate,play,rank,role_rate,tier,win,win_rate}",
    "data.positions.jungle[].{ban_rate,champion,is_rip,kda,pick_rate,play,rank,role_rate,tier,win,win_rate}",
    "data.positions.mid[].{ban_rate,champion,is_rip,kda,pick_rate,play,rank,role_rate,tier,win,win_rate}",
    "data.positions.adc[].{ban_rate,champion,is_rip,kda,pick_rate,play,rank,role_rate,tier,win,win_rate}",
    "data.positions.support[].{ban_rate,champion,is_rip,kda,pick_rate,play,rank,role_rate,tier,win,win_rate}",
];

const MATCHUP_EXTRA_FIELDS: &[&str] = &[
    "data.damage_type",
    "data.weak_counters[].{champion_id,champion_name,counter_win_rate,my_win_rate,play,win,win_rate}",
    "data.strong_counters[].{champion_id,champion_name,counter_win_rate,my_win_rate,play,win,win_rate}",
    "data.synergies.adc[].{champion_id,champion_name,play,position,score,score_rank,synergy_champion_id,synergy_champion_name,synergy_position,win,win_rate}",
    "data.synergies.jungle[].{champion_id,champion_name,play,position,score,score_rank,synergy_champion_id,synergy_champion_name,synergy_position,win,win_rate}",
    "data.synergies.mid[].{champion_id,champion_name,play,position,score,score_rank,synergy_champion_id,synergy_champion_name,synergy_position,win,win_rate}",
    "data.synergies.support[].{champion_id,champion_name,play,position,score,score_rank,synergy_champion_id,synergy_champion_name,synergy_position,win,win_rate}",
    "data.summary.average_stats.{ban_rate,kda,pick_rate,play,rank,tier,win_rate}",
];

/// OP.GG analysis plus the counters and synergies parsed from the same payload.
pub struct ChampionMatchupBundle {
    pub intel: ChampionMatchupIntel,
    pub builds: Vec<ChampionBuild>,
}

const PROFILE_FIELDS: &[&str] = &[
    "data.summoner.{game_name,tagline,level,profile_image_url,puuid}",
    "data.summoner.league_stats[].{game_type,win,lose}",
    "data.summoner.league_stats[].tier_info.{tier,division,lp}",
    "data.summoner.most_champions.champion_stats[].{id,champion_name,play,win,lose,kill,death,assist,minion_kill,neutral_minion_kill,gold_earned,damage_dealt_to_champions}",
];

const MATCH_FIELDS: &[&str] = &[
    "data.game_history[].{id,created_at,game_length_second,game_type}",
    "data.game_history[].participants[].{champion_id,champion_name,position,team_key,items[],spells[]}",
    "data.game_history[].participants[].summoner.{game_name,tagline,puuid}",
    "data.game_history[].participants[].rune.{primary_page_id,primary_rune_id,secondary_page_id}",
    "data.game_history[].participants[].stats.{result,kill,death,assist,minion_kill,neutral_minion_kill,gold_earned,total_damage_dealt_to_champions,champion_level,largest_multi_kill,op_score,ward_place,vision_wards_bought_in_game}",
];

const MATCH_DETAIL_FIELDS: &[&str] = &[
    "data.game_detail.average_tier_info.{division,tier}",
    "data.game_detail.teams[].{key,banned_champions[]}",
    "data.game_detail.teams[].game_stat.{atakhan_kill,baron_kill,champion_kill,dragon_kill,gold_earned,horde_kill,inhibitor_kill,is_win,rift_herald_kill,tower_kill}",
    "data.game_detail.teams[].participants[].{champion_id,champion_name,is_target,items[],position,role_bound_item,spells[],team_key}",
    "data.game_detail.teams[].participants[].summoner.{game_name,tagline,puuid}",
    "data.game_detail.teams[].participants[].rune.{primary_page_id,primary_rune_id,secondary_page_id}",
    "data.game_detail.teams[].participants[].stats.{assist,champion_level,death,gold_earned,kill,largest_multi_kill,minion_kill,neutral_minion_kill,op_score,op_score_rank,result,time_ccing_others,total_damage_dealt_to_champions,total_damage_taken,total_heal,vision_wards_bought_in_game,ward_place}",
    "data.game_detail.teams[].participants[].stats.op_score_timeline[].{score,second}",
];

/// Blank, missing, or not-yet-synced patch labels become the OP.GG "latest" bucket.
pub(crate) fn effective_patch(patch: &str) -> &str {
    let trimmed = patch.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("syncing") {
        "latest"
    } else {
        trimmed
    }
}

/// Data Dragon champion key to the OP.GG `UPPER_SNAKE_CASE` slug.
pub fn opgg_champion_slug(id: u32, catalog: &ChampionCatalog) -> String {
    catalog.key(id).map(slug_from_key).unwrap_or_default()
}

fn slug_from_key(key: &str) -> String {
    let normalized: String = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    if let Some(special) = special_slug(&normalized) {
        return special.to_string();
    }
    upper_snake(key)
}

fn special_slug(normalized: &str) -> Option<&'static str> {
    Some(match normalized {
        "monkeyking" | "wukong" => "WUKONG",
        "kaisa" => "KAI_SA",
        "belveth" => "BEL_VETH",
        "chogath" => "CHO_GATH",
        "khazix" => "KHA_ZIX",
        "velkoz" => "VEL_KOZ",
        "ksante" => "KSANTE",
        "nunu" | "nunuwillump" => "NUNU",
        "renata" | "renataglasc" => "RENATA",
        _ => return None,
    })
}

fn upper_snake(key: &str) -> String {
    let chars: Vec<char> = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    let mut out = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        let prev = index.checked_sub(1).map(|slot| chars[slot]);
        let next = chars.get(index + 1).copied();
        let boundary = index > 0
            && (ch.is_ascii_uppercase() || ch.is_ascii_digit())
            && prev.is_some_and(|prev| {
                prev.is_ascii_lowercase()
                    || (prev.is_ascii_uppercase()
                        && next.is_some_and(|next| next.is_ascii_lowercase()))
            })
            && !prev.is_some_and(|prev| prev.is_ascii_digit() && ch.is_ascii_digit());
        if boundary {
            out.push('_');
        }
        out.push(ch.to_ascii_uppercase());
    }
    out
}

/// Parses OP.GG compact class text, or plain JSON when the text starts with `{` or `[`.
pub fn parse_opgg_compact_text(text: &str) -> Result<Value> {
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        anyhow::bail!("OP.GG response text was empty");
    }
    if text.starts_with('{') || text.starts_with('[') {
        return serde_json::from_str(text).context("parse OP.GG JSON text");
    }
    CompactParser::new(text).parse_document()
}

struct CompactParser<'a> {
    src: &'a str,
    pos: usize,
    classes: FxHashMap<String, Vec<String>>,
}

impl<'a> CompactParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            classes: FxHashMap::default(),
        }
    }

    fn parse_document(&mut self) -> Result<Value> {
        loop {
            self.skip_ws();
            if self.at_class_keyword() {
                self.parse_class_def()?;
                continue;
            }
            break;
        }
        self.skip_ws();
        if self.peek().is_none() {
            anyhow::bail!("OP.GG compact text did not include a value");
        }
        let value = self.parse_value()?;
        self.skip_ws();
        if self.peek().is_some() {
            anyhow::bail!("trailing OP.GG compact data at byte {}", self.pos);
        }
        Ok(value)
    }

    fn parse_class_def(&mut self) -> Result<()> {
        let keyword = self.parse_ident()?;
        if keyword != "class" {
            anyhow::bail!("expected class keyword at byte {}", self.pos);
        }
        self.skip_ws();
        let name = self.parse_ident()?;
        self.expect(':')?;
        let mut fields = Vec::new();
        loop {
            self.skip_ws();
            if self.at_class_keyword() || self.next_is_constructor() {
                break;
            }
            if !self
                .peek()
                .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
            {
                break;
            }
            fields.push(self.parse_ident()?);
            self.skip_ws();
            if self.peek() == Some(',') {
                self.bump();
                continue;
            }
            break;
        }
        self.classes.insert(name, fields);
        Ok(())
    }

    fn parse_value(&mut self) -> Result<Value> {
        self.skip_ws();
        match self.peek() {
            Some('"') => Ok(Value::String(self.parse_string()?)),
            Some('[') => self.parse_array(),
            Some('-') | Some('0'..='9') => self.parse_number(),
            Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => {
                let ident = self.parse_ident()?;
                self.skip_ws();
                if self.peek() == Some('(') {
                    return self.parse_constructor(ident);
                }
                match ident.as_str() {
                    "null" => Ok(Value::Null),
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    other => anyhow::bail!("unexpected token {other} at byte {}", self.pos),
                }
            }
            Some(ch) => anyhow::bail!("unexpected character '{ch}' at byte {}", self.pos),
            None => anyhow::bail!("unexpected end of OP.GG compact text"),
        }
    }

    fn parse_array(&mut self) -> Result<Value> {
        self.bump();
        Ok(Value::Array(self.parse_list(']')?))
    }

    fn parse_constructor(&mut self, name: String) -> Result<Value> {
        self.bump();
        let args = self.parse_list(')')?;
        Ok(self.instantiate(name, args))
    }

    fn parse_list(&mut self, end: char) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(end) {
                self.bump();
                break;
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            if self.peek() == Some(',') {
                self.bump();
                continue;
            }
            if self.peek() == Some(end) {
                self.bump();
                break;
            }
            anyhow::bail!("expected ',' or '{end}' at byte {}", self.pos);
        }
        Ok(items)
    }

    fn parse_string(&mut self) -> Result<String> {
        self.bump();
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                anyhow::bail!("unterminated OP.GG string at byte {}", self.pos);
            };
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let Some(escaped) = self.bump() else {
                        anyhow::bail!("unterminated OP.GG string escape");
                    };
                    match escaped {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000c}'),
                        'u' => {
                            let mut hex = String::new();
                            for _ in 0..4 {
                                let Some(digit) = self.bump() else {
                                    anyhow::bail!("short unicode escape in OP.GG string");
                                };
                                hex.push(digit);
                            }
                            let code = u32::from_str_radix(&hex, 16)
                                .with_context(|| format!("bad unicode escape \\u{hex}"))?;
                            let decoded = char::from_u32(code)
                                .with_context(|| format!("invalid unicode escape \\u{hex}"))?;
                            out.push(decoded);
                        }
                        other => anyhow::bail!("unknown OP.GG string escape \\{other}"),
                    }
                }
                other => out.push(other),
            }
        }
    }

    fn parse_number(&mut self) -> Result<Value> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.bump();
        }
        if !self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            anyhow::bail!("expected a number at byte {}", self.pos);
        }
        while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            self.bump();
        }
        let mut is_float = false;
        if self.peek() == Some('.') {
            is_float = true;
            self.bump();
            if !self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                anyhow::bail!("OP.GG number is missing a fraction at byte {}", self.pos);
            }
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek(), Some('+' | '-')) {
                self.bump();
            }
            if !self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                anyhow::bail!("OP.GG number is missing an exponent at byte {}", self.pos);
            }
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.bump();
            }
        }
        let literal = &self.src[start..self.pos];
        if !is_float {
            if let Ok(value) = literal.parse::<i64>() {
                return Ok(Value::Number(value.into()));
            }
            if let Ok(value) = literal.parse::<u64>() {
                return Ok(Value::Number(value.into()));
            }
        }
        let value: f64 = literal
            .parse()
            .with_context(|| format!("invalid OP.GG number {literal}"))?;
        let number = serde_json::Number::from_f64(value)
            .with_context(|| format!("OP.GG number {literal} is out of range"))?;
        Ok(Value::Number(number))
    }

    fn parse_ident(&mut self) -> Result<String> {
        let start = self.pos;
        let Some(first) = self.peek() else {
            anyhow::bail!("expected an identifier at byte {}", self.pos);
        };
        if !(first.is_ascii_alphabetic() || first == '_') {
            anyhow::bail!("expected an identifier at byte {}", self.pos);
        }
        self.bump();
        while self
            .peek()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            self.bump();
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn instantiate(&self, name: String, args: Vec<Value>) -> Value {
        let Some(fields) = self.classes.get(&name) else {
            let mut map = Map::new();
            map.insert("_type".into(), Value::String(name));
            map.insert("args".into(), Value::Array(args));
            return Value::Object(map);
        };
        let mut map = Map::new();
        for (index, field) in fields.iter().enumerate() {
            map.insert(
                field.clone(),
                args.get(index).cloned().unwrap_or(Value::Null),
            );
        }
        if args.len() > fields.len() {
            map.insert("_extra".into(), Value::Array(args[fields.len()..].to_vec()));
        }
        Value::Object(map)
    }

    fn expect(&mut self, expected: char) -> Result<()> {
        self.skip_ws();
        match self.bump() {
            Some(ch) if ch == expected => Ok(()),
            Some(ch) => anyhow::bail!("expected '{expected}' but found '{ch}'"),
            None => anyhow::bail!("expected '{expected}' but found the end of the text"),
        }
    }

    fn at_class_keyword(&self) -> bool {
        let Some(after) = self.rest().strip_prefix("class") else {
            return false;
        };
        after.chars().next().is_some_and(|ch| ch.is_whitespace())
    }

    fn next_is_constructor(&self) -> bool {
        let rest = self.rest();
        let mut chars = rest.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || first == '_') {
            return false;
        }
        let mut end = first.len_utf8();
        for ch in chars {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                end += ch.len_utf8();
            } else {
                break;
            }
        }
        rest[end..].trim_start().starts_with('(')
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(|ch| ch.is_whitespace()) {
            self.bump();
        }
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }
}

fn decode_mcp_payload(body: &str, content_type: Option<&str>) -> Result<Value> {
    let body = body.trim().trim_start_matches('\u{feff}');
    let json_text = if is_sse(body, content_type) {
        extract_sse_json(body)?
    } else {
        body.to_string()
    };
    let envelope: Value = serde_json::from_str(&json_text).context("parse OP.GG MCP envelope")?;
    if let Some(error) = envelope.get("error").filter(|value| !value.is_null()) {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("OP.GG MCP request failed");
        anyhow::bail!("OP.GG MCP error: {message}");
    }
    let result = envelope
        .get("result")
        .context("OP.GG MCP response has no result")?;
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        anyhow::bail!("OP.GG MCP tool error: {}", content_text(result));
    }
    let text = content_text(result);
    if text.trim().is_empty() {
        anyhow::bail!("OP.GG MCP response did not include text content");
    }
    parse_opgg_compact_text(&text)
}

fn is_sse(body: &str, content_type: Option<&str>) -> bool {
    content_type.is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"))
        || body.starts_with("event:")
        || body.starts_with("data:")
}

fn extract_sse_json(body: &str) -> Result<String> {
    let mut blocks = Vec::new();
    let mut data_lines = Vec::new();
    for line in body.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            flush_sse(&mut blocks, &mut data_lines);
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.trim_start().to_string());
        }
    }
    flush_sse(&mut blocks, &mut data_lines);
    blocks
        .into_iter()
        .rev()
        .find(|block| {
            let trimmed = block.trim_start();
            trimmed.starts_with('{') || trimmed.starts_with('[')
        })
        .context("OP.GG event stream did not include a JSON payload")
}

fn flush_sse(blocks: &mut Vec<String>, data_lines: &mut Vec<String>) {
    if data_lines.is_empty() {
        return;
    }
    blocks.push(std::mem::take(data_lines).join("\n"));
}

fn content_text(result: &Value) -> String {
    let Some(blocks) = result.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    let mut text = String::new();
    for block in blocks {
        if let Some(part) = block.get("text").and_then(Value::as_str) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(part);
        }
    }
    text
}

#[derive(Clone, Copy, Debug)]
struct RatePolicy {
    min_spacing: Duration,
    window: Duration,
    max_in_window: usize,
    cooldown: Duration,
    max_in_flight: usize,
}

impl Default for RatePolicy {
    fn default() -> Self {
        Self {
            min_spacing: Duration::from_millis(1200),
            window: Duration::from_secs(60),
            max_in_window: 12,
            cooldown: Duration::from_secs(60),
            max_in_flight: 2,
        }
    }
}

/// Cooldown and the active spacing window are mutually exclusive. Leaving a
/// cooldown starts a fresh window instead of keeping the starts that tripped it.
#[derive(Debug)]
enum RateState {
    Active {
        last_start: Option<Instant>,
        starts: VecDeque<Instant>,
    },
    Cooldown {
        until: Instant,
    },
}

impl Default for RateState {
    fn default() -> Self {
        Self::Active {
            last_start: None,
            starts: VecDeque::new(),
        }
    }
}

impl RateState {
    fn decide(&mut self, policy: &RatePolicy, now: Instant) -> RateDecision {
        let cooling = match self {
            Self::Cooldown { until } => Some(*until),
            Self::Active { .. } => None,
        };
        if let Some(until) = cooling.filter(|until| *until > now) {
            return RateDecision::Cooldown(until.saturating_duration_since(now));
        }
        if cooling.is_some() {
            *self = Self::Active {
                last_start: None,
                starts: VecDeque::new(),
            };
        }
        match self {
            Self::Active { last_start, starts } => {
                while starts
                    .front()
                    .is_some_and(|started| now.saturating_duration_since(*started) >= policy.window)
                {
                    starts.pop_front();
                }
                if starts.len() >= policy.max_in_window {
                    let oldest = starts.front().copied().unwrap_or(now);
                    let wait = policy
                        .window
                        .saturating_sub(now.saturating_duration_since(oldest))
                        .max(Duration::from_millis(1));
                    return RateDecision::Wait(wait);
                }
                if let Some(last) = *last_start {
                    let elapsed = now.saturating_duration_since(last);
                    if elapsed < policy.min_spacing {
                        return RateDecision::Wait(policy.min_spacing - elapsed);
                    }
                }
                *last_start = Some(now);
                starts.push_back(now);
                RateDecision::Ready
            }
            Self::Cooldown { until } => {
                RateDecision::Cooldown(until.saturating_duration_since(now))
            }
        }
    }

    fn trip(&mut self, now: Instant, duration: Duration) {
        let until = now + duration;
        match self {
            Self::Cooldown { until: current } if *current >= until => {}
            _ => *self = Self::Cooldown { until },
        }
    }

    fn cooldown_remaining(&self, now: Instant) -> Option<Duration> {
        match self {
            Self::Cooldown { until } if *until > now => Some(until.saturating_duration_since(now)),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum RateDecision {
    Ready,
    Wait(Duration),
    Cooldown(Duration),
}

struct RateLimiter {
    policy: RatePolicy,
    semaphore: tokio::sync::Semaphore,
    state: Mutex<RateState>,
}

impl RateLimiter {
    fn new(policy: RatePolicy) -> Self {
        Self {
            semaphore: tokio::sync::Semaphore::new(policy.max_in_flight.max(1)),
            policy,
            state: Mutex::new(RateState::default()),
        }
    }

    async fn acquire(&self) -> Result<tokio::sync::SemaphorePermit<'_>> {
        loop {
            self.bail_if_cooling()?;
            let permit = self
                .semaphore
                .acquire()
                .await
                .context("OP.GG rate limiter closed")?;
            if let Err(err) = self.bail_if_cooling() {
                drop(permit);
                return Err(err);
            }
            let decision = {
                let mut state = lock_state(&self.state);
                state.decide(&self.policy, Instant::now())
            };
            match decision {
                RateDecision::Ready => return Ok(permit),
                RateDecision::Cooldown(_) => {
                    drop(permit);
                    self.bail_if_cooling()?;
                }
                RateDecision::Wait(delay) => {
                    drop(permit);
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }

    fn trip(&self, retry_after: Option<Duration>) {
        let requested = retry_after.unwrap_or(self.policy.cooldown);
        let duration = requested.max(self.policy.cooldown);
        lock_state(&self.state).trip(Instant::now(), duration);
    }

    fn bail_if_cooling(&self) -> Result<()> {
        let state = lock_state(&self.state);
        if let Some(remaining) = state.cooldown_remaining(Instant::now()) {
            let secs = remaining.as_secs().max(1);
            anyhow::bail!("OP.GG rate limit cooldown active for {secs}s");
        }
        Ok(())
    }
}

fn lock_state(mutex: &Mutex<RateState>) -> std::sync::MutexGuard<'_, RateState> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn should_open_cooldown(status: u16) -> bool {
    status == 429 || (500..600).contains(&status)
}

fn parse_retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let wait = date
        .timestamp()
        .saturating_sub(chrono::Utc::now().timestamp());
    if wait > 0 {
        Some(Duration::from_secs(wait as u64))
    } else {
        None
    }
}

fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after)
}

/// Official OP.GG MCP provider for builds and public summoner profiles.
pub struct OpggMcpProvider {
    client: reqwest::Client,
    champions: Arc<RwLock<ChampionCatalog>>,
    endpoint: String,
    patch: RwLock<String>,
    limiter: RateLimiter,
    rpc_id: AtomicU64,
}

impl OpggMcpProvider {
    pub fn new(champions: Arc<RwLock<ChampionCatalog>>) -> Self {
        Self::with_client(build_http_client(), champions)
    }

    pub fn with_client(client: reqwest::Client, champions: Arc<RwLock<ChampionCatalog>>) -> Self {
        Self::assemble(
            client,
            champions,
            OPGG_MCP_URL.to_string(),
            RatePolicy::default(),
            String::new(),
        )
    }

    pub fn set_patch(&self, patch: String) {
        *self.patch.write().unwrap_or_else(|err| err.into_inner()) = patch.trim().to_string();
    }

    #[cfg(test)]
    pub(crate) fn for_tests(champions: Arc<RwLock<ChampionCatalog>>, endpoint: String) -> Self {
        Self::assemble(
            test_client(),
            champions,
            endpoint,
            RatePolicy {
                min_spacing: Duration::ZERO,
                window: Duration::from_secs(60),
                max_in_window: 100,
                cooldown: Duration::from_secs(60),
                max_in_flight: 2,
            },
            "15.24.1".into(),
        )
    }

    fn assemble(
        client: reqwest::Client,
        champions: Arc<RwLock<ChampionCatalog>>,
        endpoint: String,
        policy: RatePolicy,
        patch: String,
    ) -> Self {
        Self {
            client,
            champions,
            endpoint,
            patch: RwLock::new(patch),
            limiter: RateLimiter::new(policy),
            rpc_id: AtomicU64::new(0),
        }
    }

    fn patch_label(&self) -> String {
        let patch = self.patch.read().unwrap_or_else(|err| err.into_inner());
        effective_patch(&patch).to_string()
    }

    /// One OP.GG call for every lane's meta champions at emerald+, worldwide.
    pub async fn fetch_lane_meta_table(&self) -> Result<DraftMetaTable> {
        self.fetch_lane_meta_table_for(17, None).await
    }

    /// Lane meta for one rank bucket and OP.GG region.
    ///
    /// `region` is a slug such as `kr`. Blank and [`None`] stay worldwide.
    /// A rejected tier or region retries the global table so the page still loads.
    pub async fn fetch_lane_meta_table_for(
        &self,
        rank_bucket: u8,
        region: Option<&str>,
    ) -> Result<DraftMetaTable> {
        let region = region.map(str::trim).filter(|value| !value.is_empty());
        let scoped = opgg_tier(rank_bucket).is_some() || region.is_some();
        let parsed = match self
            .tools_call(
                "lol_list_lane_meta_champions",
                lane_meta_arguments_for(rank_bucket, region),
            )
            .await
        {
            Ok(parsed) => parsed,
            Err(err) if scoped => {
                tracing::warn!(
                    error = %err,
                    rank_bucket,
                    region = region.unwrap_or(""),
                    "OP.GG lane meta rejected region or tier; retrying the global table"
                );
                self.tools_call("lol_list_lane_meta_champions", lane_meta_arguments())
                    .await?
            }
            Err(err) => return Err(err),
        };
        let catalog = self.champions.read().unwrap_or_else(|err| err.into_inner());
        map_lane_meta(&parsed, &catalog, &self.patch_label())
    }

    /// Counters, synergies, and damage type for one champion. Also parses a build
    /// when the same payload includes the usual analysis fields.
    pub async fn fetch_champion_matchup_intel(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        rank_bucket: u8,
    ) -> Result<ChampionMatchupBundle> {
        let (arguments, champion_name) = {
            let catalog = self.champions.read().unwrap_or_else(|err| err.into_inner());
            let arguments = matchup_arguments(champion_id, role, queue, rank_bucket, &catalog)?;
            let champion_name = catalog.name(champion_id).to_string();
            (arguments, champion_name)
        };
        let parsed = self
            .tools_call("lol_get_champion_analysis", arguments)
            .await?;
        let catalog = self.champions.read().unwrap_or_else(|err| err.into_inner());
        let intel = map_matchup_intel(&parsed, champion_id, role, &catalog)?;
        let builds = map_champion_analysis(
            &parsed,
            champion_id,
            &champion_name,
            role,
            queue,
            &self.patch_label(),
        )
        .unwrap_or_default();
        Ok(ChampionMatchupBundle { intel, builds })
    }

    async fn tools_call(&self, name: &str, arguments: Value) -> Result<Value> {
        let _permit = self.limiter.acquire().await?;
        let id = self.rpc_id.fetch_add(1, Ordering::Relaxed) + 1;
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
            }
        });
        tracing::debug!(tool = name, "calling OP.GG MCP");
        let response = self
            .client
            .post(&self.endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("OP.GG MCP {name} request failed"))?;
        let status = response.status();
        if should_open_cooldown(status.as_u16()) {
            let retry_after = retry_after_header(response.headers());
            self.limiter.trip(retry_after);
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!(
                "OP.GG rate limit or server error (HTTP {}): {}",
                status.as_u16(),
                truncate(&text)
            );
        }
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!("OP.GG MCP HTTP {}: {}", status.as_u16(), truncate(&text));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string();
        let payload = response.text().await.context("read OP.GG MCP response")?;
        decode_mcp_payload(&payload, Some(content_type.as_str()))
    }
    pub async fn fetch_match_detail(
        &self,
        riot_id: &RiotId,
        match_id: &str,
        created_at: &str,
    ) -> Result<MatchDetail> {
        let created_at = normalize_opgg_created_at(created_at)?;
        let arguments = serde_json::json!({
            "region": riot_id.region.short_label(),
            "game_id": match_id,
            "created_at": created_at,
            "game_name": riot_id.game_name,
            "tag_line": riot_id.tag_line,
            "focus_riot_id": riot_id.display(),
            "lang": "en_US",
            "client_app": CLIENT_APP,
            "desired_output_fields": field_list(MATCH_DETAIL_FIELDS),
        });
        let parsed = self
            .tools_call("lol_get_summoner_game_detail", arguments)
            .await?;
        let catalog = self.champions.read().unwrap_or_else(|err| err.into_inner());
        map_match_detail(&parsed, match_id, riot_id, &catalog)
    }
}

fn normalize_opgg_created_at(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!(
            "OP.GG match detail requires the match timestamp (refresh the profile first)."
        );
    }
    if let Ok(ms) = trimmed.parse::<i64>()
        && ms > 0
        && let Some(dt) = chrono::DateTime::from_timestamp_millis(ms)
    {
        return Ok(dt.to_rfc3339());
    }
    Ok(trimmed.to_string())
}

#[async_trait]
impl BuildProvider for OpggMcpProvider {
    fn name(&self) -> &'static str {
        "opgg-mcp"
    }

    async fn fetch_builds(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        _opponent_champion_id: Option<u32>,
        rank_bucket: u8,
    ) -> Result<Vec<ChampionBuild>> {
        let (arguments, champion_name) = {
            let catalog = self.champions.read().unwrap_or_else(|err| err.into_inner());
            let arguments = analysis_arguments(champion_id, role, queue, rank_bucket, &catalog)?;
            let champion_name = catalog.name(champion_id).to_string();
            (arguments, champion_name)
        };
        let parsed = self
            .tools_call("lol_get_champion_analysis", arguments)
            .await?;
        map_champion_analysis(
            &parsed,
            champion_id,
            &champion_name,
            role,
            queue,
            &self.patch_label(),
        )
    }
}

#[async_trait]
impl ProfileProvider for OpggMcpProvider {
    fn name(&self) -> &'static str {
        "opgg-mcp"
    }

    async fn fetch_profile(&self, riot_id: &RiotId, game: GameId) -> Result<PlayerProfile> {
        if game == GameId::Tft {
            anyhow::bail!(
                "OP.GG LoL MCP does not include full TFT profiles. Add a Riot API key in Settings to load Teamfight Tactics."
            );
        }
        let profile_value = self
            .tools_call("lol_get_summoner_profile", profile_arguments(riot_id))
            .await?;
        let matches_value = match self
            .tools_call("lol_list_summoner_matches", match_arguments(riot_id))
            .await
        {
            Ok(value) => Some(value),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "OP.GG match list failed; continuing with the summoner profile"
                );
                None
            }
        };
        let catalog = self.champions.read().unwrap_or_else(|err| err.into_inner());
        map_summoner_profile(&profile_value, matches_value.as_ref(), riot_id, &catalog)
    }

    async fn fetch_live_scouting(&self, _riot_id: &RiotId) -> Result<Option<LiveGameScouting>> {
        Ok(None)
    }

    async fn search_suggestions(&self, query: &str, region: Region) -> Result<Vec<RiotId>> {
        Ok(RiotId::parse(query, region).into_iter().collect())
    }
}

fn analysis_arguments(
    champion_id: u32,
    role: Role,
    queue: QueueType,
    rank_bucket: u8,
    catalog: &ChampionCatalog,
) -> Result<Value> {
    let slug = opgg_champion_slug(champion_id, catalog);
    if slug.is_empty() {
        anyhow::bail!(
            "Data Dragon has no champion {champion_id}. Sync champions before loading an OP.GG build."
        );
    }
    let mut args = Map::new();
    args.insert(
        "game_mode".into(),
        Value::String(opgg_game_mode(queue).into()),
    );
    args.insert("champion".into(), Value::String(slug));
    args.insert("position".into(), Value::String(opgg_position(role).into()));
    args.insert("lang".into(), Value::String("en_US".into()));
    args.insert("client_app".into(), Value::String(CLIENT_APP.into()));
    args.insert("desired_output_fields".into(), field_list(BUILD_FIELDS));
    if let Some(tier) = opgg_tier(rank_bucket) {
        args.insert("tier".into(), Value::String(tier.into()));
    }
    Ok(Value::Object(args))
}

fn profile_arguments(riot_id: &RiotId) -> Value {
    serde_json::json!({
        "game_name": riot_id.game_name,
        "tag_line": riot_id.tag_line,
        "region": riot_id.region.short_label(),
        "lang": "en_US",
        "client_app": CLIENT_APP,
        "desired_output_fields": field_list(PROFILE_FIELDS),
    })
}

fn match_arguments(riot_id: &RiotId) -> Value {
    serde_json::json!({
        "game_name": riot_id.game_name,
        "tag_line": riot_id.tag_line,
        "region": riot_id.region.short_label(),
        "lang": "en_US",
        "limit": 20,
        "client_app": CLIENT_APP,
        "desired_output_fields": field_list(MATCH_FIELDS),
    })
}

fn field_list(fields: &[&str]) -> Value {
    Value::Array(
        fields
            .iter()
            .map(|field| Value::String((*field).to_string()))
            .collect(),
    )
}

fn opgg_game_mode(queue: QueueType) -> &'static str {
    match queue {
        QueueType::RankedFlex => "flex",
        QueueType::Aram => "aram",
        QueueType::Urf => "urf",
        QueueType::NexusBlitz => "nexus_blitz",
        _ => "ranked",
    }
}

fn opgg_position(role: Role) -> &'static str {
    match role {
        Role::Top => "top",
        Role::Jungle => "jungle",
        Role::Mid => "mid",
        Role::Adc => "adc",
        Role::Support => "support",
        Role::None | Role::All => "mid",
    }
}

fn lane_meta_arguments() -> Value {
    serde_json::json!({
        "position": "all",
        "lang": "en_US",
        "client_app": CLIENT_APP,
        "desired_output_fields": field_list(LANE_META_FIELDS),
    })
}

fn lane_meta_arguments_for(rank_bucket: u8, region: Option<&str>) -> Value {
    let mut args = match lane_meta_arguments() {
        Value::Object(map) => map,
        other => return other,
    };
    if let Some(tier) = opgg_tier(rank_bucket) {
        args.insert("tier".into(), Value::String(tier.into()));
    }
    if let Some(region) = region.map(str::trim).filter(|region| !region.is_empty()) {
        args.insert("region".into(), Value::String(region.into()));
    }
    Value::Object(args)
}

fn matchup_arguments(
    champion_id: u32,
    role: Role,
    queue: QueueType,
    rank_bucket: u8,
    catalog: &ChampionCatalog,
) -> Result<Value> {
    let mut args = match analysis_arguments(champion_id, role, queue, rank_bucket, catalog)? {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    let mut fields = match args.remove("desired_output_fields") {
        Some(Value::Array(fields)) => fields,
        _ => Vec::new(),
    };
    for field in MATCHUP_EXTRA_FIELDS {
        fields.push(Value::String((*field).to_string()));
    }
    args.insert("desired_output_fields".into(), Value::Array(fields));
    Ok(Value::Object(args))
}

fn opgg_tier(rank_bucket: u8) -> Option<&'static str> {
    match rank_bucket {
        8 => None,
        14 => Some("gold_plus"),
        15 => Some("platinum_plus"),
        17 => Some("emerald_plus"),
        18 => Some("diamond_plus"),
        20 => Some("master_plus"),
        _ => None,
    }
}

fn map_champion_analysis(
    parsed: &Value,
    champion_id: u32,
    champion_name: &str,
    role: Role,
    queue: QueueType,
    patch: &str,
) -> Result<Vec<ChampionBuild>> {
    let data = parsed
        .get("data")
        .filter(|value| value.is_object())
        .context("OP.GG champion analysis did not include build data")?;
    let summary = data.pointer("/summary/average_stats");
    let runes = data.get("runes");
    let play = json_u32(summary.and_then(|stats| stats.get("play")));
    let (matches, wins) = if play > 0 {
        (
            play,
            wins_from_summary(
                play,
                json_f64(summary.and_then(|stats| stats.get("win_rate"))),
            ),
        )
    } else {
        (
            json_u32(runes.and_then(|runes| runes.get("play"))),
            json_u32(runes.and_then(|runes| runes.get("win"))),
        )
    };
    let mut core_items = group_item_ids(data.get("core_items"));
    for boot in group_item_ids(data.get("boots")) {
        if !core_items.contains(&boot) {
            core_items.push(boot);
        }
    }
    let role = match role {
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support => role,
        _ => role_from_opgg(json_str(parsed.get("position"))),
    };
    Ok(vec![ChampionBuild {
        champion_id,
        champion_name: champion_name.to_string(),
        role,
        queue,
        opponent_champion_id: None,
        style: BuildDamageStyle::Recommended,
        label: "OP.GG".to_string(),
        patch: patch.to_string(),
        wins,
        matches,
        primary_style_id: json_u32(runes.and_then(|runes| runes.get("primary_page_id"))),
        sub_style_id: json_u32(runes.and_then(|runes| runes.get("secondary_page_id"))),
        perk_ids: rune_perks(runes),
        stat_shards: item_ids(runes.and_then(|runes| runes.get("stat_mod_ids"))),
        summoner_spells: spell_pair(data.get("summoner_spells")),
        skill_order: skill_order(data),
        skill_priority: skill_priority(data),
        starting_items: group_item_ids(data.get("starter_items")),
        core_items,
        fourth_options: item_options(data.get("fourth_items")),
        fifth_options: item_options(data.get("last_items")),
        sixth_options: Vec::new(),
    }])
}

fn map_lane_meta(parsed: &Value, catalog: &ChampionCatalog, patch: &str) -> Result<DraftMetaTable> {
    let mut lanes = Vec::new();
    walk_lane_value(parsed, None, catalog, &mut lanes);
    if lanes.is_empty() {
        anyhow::bail!("OP.GG lane meta did not include any champions");
    }
    lanes.sort_by(|left, right| {
        left.role
            .ugg_int()
            .cmp(&right.role.ugg_int())
            .then(left.champion_id.cmp(&right.champion_id))
            .then(right.play.cmp(&left.play))
    });
    lanes.dedup_by(|later, earlier| {
        later.champion_id == earlier.champion_id && later.role == earlier.role
    });
    Ok(DraftMetaTable {
        patch: patch.to_string(),
        updated_at_epoch: now_epoch_secs(),
        lanes,
    })
}

fn walk_lane_value(
    value: &Value,
    role_hint: Option<Role>,
    catalog: &ChampionCatalog,
    out: &mut Vec<LaneMetaChampion>,
) {
    match value {
        Value::Array(rows) => {
            for row in rows {
                walk_lane_value(row, role_hint, catalog, out);
            }
        }
        Value::Object(map) => {
            if let Some(row) = lane_row_from_object(map, role_hint, catalog) {
                out.push(row);
                return;
            }
            if let Some(args) = map.get("args").and_then(Value::as_array) {
                let role = role_from_label(json_str(map.get("_type"))).or(role_hint);
                if let Some(row) = lane_row_from_args(args, role, catalog) {
                    out.push(row);
                    return;
                }
                for arg in args {
                    walk_lane_value(arg, role, catalog, out);
                }
                return;
            }
            for (key, child) in map {
                if key == "_type" || key == "_extra" {
                    continue;
                }
                let hinted = role_from_label(key).or(role_hint);
                walk_lane_value(child, hinted, catalog, out);
            }
        }
        _ => {}
    }
}

fn lane_row_from_object(
    map: &Map<String, Value>,
    role_hint: Option<Role>,
    catalog: &ChampionCatalog,
) -> Option<LaneMetaChampion> {
    let name = json_str(map.get("champion"));
    if name.is_empty() && map.get("win_rate").is_none() && map.get("play").is_none() {
        return None;
    }
    let role = map
        .get("position")
        .and_then(Value::as_str)
        .and_then(role_from_label)
        .or(role_hint)
        .filter(|role| is_draft_lane(*role))?;
    let explicit = json_u32(map.get("champion_id"));
    let champion_id = resolve_champion_id(catalog, name, (explicit != 0).then_some(explicit))?;
    let play = json_u32(map.get("play"));
    let wins = json_u32(map.get("win"));
    Some(LaneMetaChampion {
        champion_id,
        champion_name: if name.is_empty() {
            catalog.name(champion_id).to_string()
        } else {
            name.to_string()
        },
        role,
        win_rate: rate_or_ratio(json_f64(map.get("win_rate")) as f32, wins, play),
        pick_rate: normalize_rate(json_f64(map.get("pick_rate")) as f32),
        ban_rate: normalize_rate(json_f64(map.get("ban_rate")) as f32),
        role_rate: normalize_rate(json_f64(map.get("role_rate")) as f32),
        kda: json_f64(map.get("kda")) as f32,
        play,
        wins,
        tier: json_u32(map.get("tier")).min(255) as u8,
        rank: json_u32(map.get("rank")),
        is_rip: map.get("is_rip").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn lane_row_from_args(
    args: &[Value],
    role: Option<Role>,
    catalog: &ChampionCatalog,
) -> Option<LaneMetaChampion> {
    let role = role.filter(|role| is_draft_lane(*role))?;
    let name = args.first().and_then(Value::as_str)?;
    if !name.chars().any(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    let champion_id = resolve_champion_id(catalog, name, None)?;
    let play = arg_u32(args, 2);
    let wins = arg_u32(args, 3);
    Some(LaneMetaChampion {
        champion_id,
        champion_name: name.to_string(),
        role,
        win_rate: rate_or_ratio(arg_f32(args, 4), wins, play),
        pick_rate: normalize_rate(arg_f32(args, 5)),
        role_rate: normalize_rate(arg_f32(args, 6)),
        ban_rate: normalize_rate(arg_f32(args, 7)),
        kda: arg_f32(args, 8),
        play,
        wins,
        tier: arg_u32(args, 9).min(255) as u8,
        rank: arg_u32(args, 10),
        is_rip: args.get(1).and_then(Value::as_bool).unwrap_or(false),
    })
}

fn map_matchup_intel(
    parsed: &Value,
    champion_id: u32,
    role: Role,
    catalog: &ChampionCatalog,
) -> Result<ChampionMatchupIntel> {
    let data = parsed
        .get("data")
        .filter(|value| value.is_object())
        .context("OP.GG champion analysis did not include matchup data")?;
    let mut synergies = Vec::new();
    if let Some(block) = data.get("synergies") {
        for (key, bucket) in [
            ("adc", Role::Adc),
            ("jungle", Role::Jungle),
            ("mid", Role::Mid),
            ("support", Role::Support),
            ("top", Role::Top),
        ] {
            if let Some(rows) = block.get(key) {
                collect_synergies(rows, bucket, champion_id, catalog, &mut synergies);
            }
        }
        if synergies.is_empty() {
            collect_synergies(block, role, champion_id, catalog, &mut synergies);
        }
    }
    Ok(ChampionMatchupIntel {
        champion_id,
        role,
        damage_type: DamageType::parse(json_str(data.get("damage_type"))),
        weak_counters: collect_counters(data.get("weak_counters"), catalog),
        strong_counters: collect_counters(data.get("strong_counters"), catalog),
        synergies,
    })
}

fn collect_counters(value: Option<&Value>, catalog: &ChampionCatalog) -> Vec<DraftCounterEntry> {
    let mut out = Vec::new();
    if let Some(value) = value {
        walk_counters(value, catalog, &mut out);
    }
    out
}

fn walk_counters(value: &Value, catalog: &ChampionCatalog, out: &mut Vec<DraftCounterEntry>) {
    match value {
        Value::Array(rows) => {
            for row in rows {
                walk_counters(row, catalog, out);
            }
        }
        Value::Object(map) => {
            if let Some(entry) = counter_from_object(map, catalog) {
                out.push(entry);
                return;
            }
            if let Some(args) = map.get("args").and_then(Value::as_array) {
                if let Some(entry) = counter_from_args(args, catalog) {
                    out.push(entry);
                    return;
                }
                for arg in args {
                    walk_counters(arg, catalog, out);
                }
            }
        }
        _ => {}
    }
}

fn counter_from_object(
    map: &Map<String, Value>,
    catalog: &ChampionCatalog,
) -> Option<DraftCounterEntry> {
    let name = json_str(map.get("champion_name"));
    let explicit = json_u32(map.get("champion_id"));
    if name.is_empty() && explicit == 0 && map.get("counter_win_rate").is_none() {
        return None;
    }
    let champion_id = resolve_champion_id(catalog, name, Some(explicit).filter(|id| *id != 0))?;
    let play = json_u32(map.get("play"));
    let counter_win_rate = normalize_rate(json_f64(map.get("counter_win_rate")) as f32);
    let my_win_rate = normalize_rate(json_f64(map.get("my_win_rate")) as f32);
    let win_rate = normalize_rate(json_f64(map.get("win_rate")) as f32);
    Some(DraftCounterEntry {
        champion_id,
        champion_name: display_champion(catalog, champion_id, name),
        my_win_rate,
        counter_win_rate: if counter_win_rate > 0.0 {
            counter_win_rate
        } else {
            win_rate
        },
        play,
    })
}

fn counter_from_args(args: &[Value], catalog: &ChampionCatalog) -> Option<DraftCounterEntry> {
    let champion_id = arg_u32(args, 0);
    let name = args.get(1).and_then(Value::as_str).unwrap_or("");
    if champion_id == 0 && name.is_empty() {
        return None;
    }
    let champion_id = resolve_champion_id(catalog, name, Some(champion_id).filter(|id| *id != 0))?;
    Some(DraftCounterEntry {
        champion_id,
        champion_name: display_champion(catalog, champion_id, name),
        counter_win_rate: normalize_rate(arg_f32(args, 2)),
        my_win_rate: normalize_rate(arg_f32(args, 3)),
        play: arg_u32(args, 4),
    })
}

fn collect_synergies(
    value: &Value,
    bucket: Role,
    queried: u32,
    catalog: &ChampionCatalog,
    out: &mut Vec<DraftSynergyEntry>,
) {
    match value {
        Value::Array(rows) => {
            for row in rows {
                collect_synergies(row, bucket, queried, catalog, out);
            }
        }
        Value::Object(map) => {
            if let Some(entry) = synergy_from_object(map, bucket, queried, catalog) {
                if !out.iter().any(|existing| {
                    existing.champion_id == entry.champion_id && existing.position == entry.position
                }) {
                    out.push(entry);
                }
                return;
            }
            if let Some(args) = map.get("args").and_then(Value::as_array) {
                if let Some(entry) = synergy_from_args(args, bucket, queried, catalog) {
                    out.push(entry);
                    return;
                }
                for arg in args {
                    collect_synergies(arg, bucket, queried, catalog, out);
                }
            }
        }
        _ => {}
    }
}

fn synergy_from_object(
    map: &Map<String, Value>,
    bucket: Role,
    queried: u32,
    catalog: &ChampionCatalog,
) -> Option<DraftSynergyEntry> {
    if map.get("win_rate").is_none() && map.get("synergy_champion_id").is_none() {
        return None;
    }
    let direct_id = json_u32(map.get("champion_id"));
    let partner_id = json_u32(map.get("synergy_champion_id"));
    let direct_name = json_str(map.get("champion_name"));
    let partner_name = json_str(map.get("synergy_champion_name"));
    let (id, name) = if partner_id != 0 && partner_id != queried {
        (partner_id, partner_name)
    } else if direct_id != 0 && direct_id != queried {
        (direct_id, direct_name)
    } else {
        (
            partner_id.max(direct_id),
            if partner_name.is_empty() {
                direct_name
            } else {
                partner_name
            },
        )
    };
    let champion_id = resolve_champion_id(catalog, name, Some(id).filter(|id| *id != 0))?;
    if champion_id == queried {
        return None;
    }
    let position = map
        .get("synergy_position")
        .or_else(|| map.get("position"))
        .and_then(Value::as_str)
        .and_then(role_from_label)
        .unwrap_or(bucket);
    Some(DraftSynergyEntry {
        champion_id,
        champion_name: display_champion(catalog, champion_id, name),
        position,
        win_rate: normalize_rate(json_f64(map.get("win_rate")) as f32),
        score: json_f64(map.get("score")) as f32,
        play: json_u32(map.get("play")),
    })
}

fn synergy_from_args(
    args: &[Value],
    bucket: Role,
    queried: u32,
    catalog: &ChampionCatalog,
) -> Option<DraftSynergyEntry> {
    if args.len() < 8 {
        return None;
    }
    let direct_id = arg_u32(args, 0);
    let direct_name = args.get(1).and_then(Value::as_str).unwrap_or("");
    let partner_id = arg_u32(args, 6);
    let partner_name = args.get(7).and_then(Value::as_str).unwrap_or("");
    let (id, name) = if partner_id != 0 && partner_id != queried {
        (partner_id, partner_name)
    } else {
        (direct_id, direct_name)
    };
    let champion_id = resolve_champion_id(catalog, name, Some(id).filter(|id| *id != 0))?;
    if champion_id == queried {
        return None;
    }
    let position = args
        .get(8)
        .and_then(Value::as_str)
        .and_then(role_from_label)
        .or_else(|| {
            args.get(3)
                .and_then(Value::as_str)
                .and_then(role_from_label)
        })
        .unwrap_or(bucket);
    Some(DraftSynergyEntry {
        champion_id,
        champion_name: display_champion(catalog, champion_id, name),
        position,
        win_rate: normalize_rate(arg_f32(args, 10)),
        score: arg_f32(args, 4),
        play: arg_u32(args, 2),
    })
}

fn resolve_champion_id(
    catalog: &ChampionCatalog,
    name: &str,
    explicit: Option<u32>,
) -> Option<u32> {
    if let Some(id) = explicit.filter(|id| catalog.by_id.contains_key(id)) {
        return Some(id);
    }
    if name.is_empty() {
        return explicit.filter(|id| *id != 0);
    }
    catalog.find_id_loose(name)
}

fn display_champion(catalog: &ChampionCatalog, id: u32, name: &str) -> String {
    if !name.is_empty() {
        name.to_string()
    } else {
        catalog.name(id).to_string()
    }
}

fn role_from_label(raw: &str) -> Option<Role> {
    let role = match raw.trim().to_ascii_lowercase().as_str() {
        "top" => Role::Top,
        "jungle" | "jng" | "jgl" => Role::Jungle,
        "mid" | "middle" => Role::Mid,
        "adc" | "bottom" | "bot" => Role::Adc,
        "support" | "utility" | "sup" => Role::Support,
        _ => return None,
    };
    Some(role)
}

fn is_draft_lane(role: Role) -> bool {
    matches!(
        role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    )
}

fn rate_or_ratio(rate: f32, wins: u32, play: u32) -> f32 {
    let normalized = normalize_rate(rate);
    if normalized > 0.0 {
        normalized
    } else if play > 0 {
        wins as f32 / play as f32
    } else {
        0.0
    }
}

fn arg_u32(args: &[Value], index: usize) -> u32 {
    json_u32(args.get(index))
}

fn arg_f32(args: &[Value], index: usize) -> f32 {
    json_f64(args.get(index)) as f32
}

fn map_summoner_profile(
    profile: &Value,
    matches: Option<&Value>,
    requested: &RiotId,
    catalog: &ChampionCatalog,
) -> Result<PlayerProfile> {
    let summoner = profile
        .pointer("/data/summoner")
        .filter(|value| value.is_object())
        .context("OP.GG did not return a summoner profile")?;
    let puuid = json_str(summoner.get("puuid"));
    let riot_id = RiotId::new(
        fallback_text(json_str(summoner.get("game_name")), &requested.game_name),
        fallback_text(json_str(summoner.get("tagline")), &requested.tag_line),
        requested.region,
    );
    let mut recent_matches = matches
        .map(|matches| map_matches(matches, &riot_id, puuid, catalog))
        .unwrap_or_default();
    recent_matches.sort_by_key(|summary| std::cmp::Reverse(summary.creation_epoch_ms));
    recent_matches.truncate(20);
    let mut champion_pool =
        pool_from_stats(summoner.pointer("/most_champions/champion_stats"), catalog);
    if champion_pool.is_empty() {
        champion_pool = pool_from_matches(&recent_matches, catalog);
    }
    let tags = derive_local_player_tags(&recent_matches, &champion_pool);
    Ok(PlayerProfile {
        game_id: GameId::Lol,
        riot_id,
        puuid: if puuid.is_empty() {
            None
        } else {
            Some(puuid.to_string())
        },
        summoner_level: json_u32(summoner.get("level")),
        profile_icon_id: profile_icon_id(json_str(summoner.get("profile_image_url"))),
        ranks: map_league_stats(summoner.get("league_stats")),
        recent_matches,
        champion_pool,
        tags,
        source_label: "OP.GG".to_string(),
        updated_at_epoch: now_epoch_secs(),
    })
}

fn map_matches(
    parsed: &Value,
    riot_id: &RiotId,
    puuid: &str,
    catalog: &ChampionCatalog,
) -> Vec<MatchSummary> {
    let Some(history) = parsed
        .pointer("/data/game_history")
        .or(parsed.get("game_history"))
    else {
        return Vec::new();
    };
    let rows: Vec<&Value> = match history {
        Value::Array(rows) => rows.iter().collect(),
        Value::Object(_) => vec![history],
        _ => return Vec::new(),
    };
    rows.iter()
        .filter_map(|row| map_match(row, riot_id, puuid, catalog))
        .collect()
}

fn map_match(
    row: &Value,
    riot_id: &RiotId,
    puuid: &str,
    catalog: &ChampionCatalog,
) -> Option<MatchSummary> {
    let participants = row.get("participants")?.as_array()?;
    let self_index = participants
        .iter()
        .position(|participant| participant_is_self(participant, puuid, riot_id))?;
    let participant = &participants[self_index];
    let stats = participant.get("stats")?;
    let result = json_str(stats.get("result"));
    let duration_secs = normalize_duration_secs(json_u32(row.get("game_length_second")));
    let (items, trinket_id) = split_items(&u32s(participant.get("items")));
    let spells = u32s(participant.get("spells"));
    let rune = participant.get("rune");
    Some(MatchSummary {
        match_id: json_str(row.get("id")).to_string(),
        game_id: GameId::Lol,
        queue: queue_from_opgg(json_str(row.get("game_type"))),
        champion_id: json_u32(participant.get("champion_id")),
        champion_name: champion_label(participant, catalog),
        role: role_from_opgg(json_str(participant.get("position"))),
        win: result.eq_ignore_ascii_case("WIN"),
        is_remake: result.eq_ignore_ascii_case("REMAKE") || duration_secs < 180,
        kills: json_u32(stats.get("kill")),
        deaths: json_u32(stats.get("death")),
        assists: json_u32(stats.get("assist")),
        cs: json_u32(stats.get("minion_kill")),
        jungle_cs: json_u32(stats.get("neutral_minion_kill")),
        gold: json_u32(stats.get("gold_earned")),
        damage: json_u32(stats.get("total_damage_dealt_to_champions")),
        vision_score: json_u32(stats.get("ward_place")),
        kill_participation: kill_participation(participants, self_index),
        level: json_u32(stats.get("champion_level")),
        duration_secs,
        creation_epoch_ms: creation_epoch_ms(json_str(row.get("created_at"))),
        items,
        trinket_id,
        summoner_spells: [
            spells.first().copied().unwrap_or(0),
            spells.get(1).copied().unwrap_or(0),
        ],
        keystone_id: json_u32(rune.and_then(|rune| rune.get("primary_rune_id"))),
        sub_style_id: json_u32(rune.and_then(|rune| rune.get("secondary_page_id"))),
        max_multikill: json_u32(stats.get("largest_multi_kill")),
        version: json_str(row.get("created_at")).to_string(),
        lp_delta: None,
        carry_score: carry_score(stats.get("op_score")),
        participants: participants
            .iter()
            .map(|participant| map_participant(participant, catalog))
            .collect(),
    })
}

fn map_match_detail(
    parsed: &Value,
    match_id: &str,
    riot_id: &RiotId,
    catalog: &ChampionCatalog,
) -> Result<MatchDetail> {
    let detail = parsed
        .pointer("/data/game_detail")
        .or_else(|| parsed.get("game_detail"))
        .context("OP.GG match detail response had no game_detail")?;
    let teams = detail
        .get("teams")
        .and_then(Value::as_array)
        .context("OP.GG match detail had no teams")?;

    let average_tier = detail.get("average_tier_info").and_then(|info| {
        let tier = json_str(info.get("tier")).trim();
        if tier.is_empty() {
            return None;
        }
        let div = division_label(info.get("division"));
        if div.is_empty() {
            Some(tier.to_string())
        } else {
            Some(format!("{tier} {div}"))
        }
    });

    let mut winning_team = 0u32;
    let mut team_blue = TeamObjectives::default();
    let mut team_red = TeamObjectives::default();
    let mut bans_blue = Vec::new();
    let mut bans_red = Vec::new();
    let mut players = Vec::new();
    let mut primary_style = 0u32;
    let mut sub_style = 0u32;
    let mut runes = Vec::new();
    let mut op_score_timeline = Vec::new();

    for team in teams {
        let tid = team_id(json_str(team.get("key")));
        let gs = team.get("game_stat");
        let is_win = gs
            .and_then(|g| g.get("is_win"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_win {
            winning_team = tid;
        }

        let objectives = TeamObjectives {
            kills: json_u32(gs.and_then(|g| g.get("champion_kill"))),
            gold: json_u32(gs.and_then(|g| g.get("gold_earned"))),
            barons: json_u32(gs.and_then(|g| g.get("baron_kill"))),
            dragons: json_u32(gs.and_then(|g| g.get("dragon_kill"))),
            heralds: json_u32(gs.and_then(|g| g.get("rift_herald_kill"))),
            towers: json_u32(gs.and_then(|g| g.get("tower_kill"))),
            inhibitors: json_u32(gs.and_then(|g| g.get("inhibitor_kill"))),
            hordes: json_u32(gs.and_then(|g| g.get("horde_kill"))),
            atakhan: json_u32(gs.and_then(|g| g.get("atakhan_kill"))),
        };
        let bans = u32s(team.get("banned_champions"));
        if tid == 100 {
            team_blue = objectives;
            bans_blue = bans;
        } else {
            team_red = objectives;
            bans_red = bans;
        }

        let Some(parts) = team.get("participants").and_then(Value::as_array) else {
            continue;
        };

        let team_kills: u32 = parts
            .iter()
            .map(|p| json_u32(p.pointer("/stats/kill")))
            .sum();
        let team_damage: u32 = parts
            .iter()
            .map(|p| json_u32(p.pointer("/stats/total_damage_dealt_to_champions")))
            .sum();
        let team_gold: u32 = parts
            .iter()
            .map(|p| json_u32(p.pointer("/stats/gold_earned")))
            .sum();

        for part in parts {
            let summoner = part.get("summoner");
            let stats = part.get("stats");
            let rune = part.get("rune");
            let riot_name = json_str(summoner.and_then(|s| s.get("game_name"))).to_string();
            let tag_line = json_str(summoner.and_then(|s| s.get("tagline"))).to_string();
            let champion_id = json_u32(part.get("champion_id"));
            let (items, trinket_id) = split_items(&u32s(part.get("items")));
            let spells = u32s(part.get("spells"));
            let kills = json_u32(stats.and_then(|s| s.get("kill")));
            let deaths = json_u32(stats.and_then(|s| s.get("death")));
            let assists = json_u32(stats.and_then(|s| s.get("assist")));
            let damage = json_u32(stats.and_then(|s| s.get("total_damage_dealt_to_champions")));
            let gold = json_u32(stats.and_then(|s| s.get("gold_earned")));
            let keystone_id = json_u32(rune.and_then(|r| r.get("primary_rune_id")));
            let p_primary_style = json_u32(rune.and_then(|r| r.get("primary_page_id")));
            let sub_style_id = json_u32(rune.and_then(|r| r.get("secondary_page_id")));
            let rank = stats
                .and_then(|s| s.get("op_score_rank"))
                .filter(|v| !v.is_null())
                .map(|v| json_u32(Some(v)))
                .filter(|&r| r > 0);

            let is_target = part
                .get("is_target")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || (riot_name.eq_ignore_ascii_case(&riot_id.game_name)
                    && tag_line.eq_ignore_ascii_case(&riot_id.tag_line));

            if is_target {
                primary_style = p_primary_style;
                sub_style = sub_style_id;
                if keystone_id > 0 {
                    runes = vec![keystone_id];
                }
                if let Some(tl) = stats
                    .and_then(|s| s.get("op_score_timeline"))
                    .and_then(Value::as_array)
                {
                    op_score_timeline = tl
                        .iter()
                        .map(|pt| {
                            let sec = json_f64(pt.get("second")) as f32;
                            let score = (json_f64(pt.get("score")) * 10.0) as f32;
                            (sec / 60.0, score)
                        })
                        .collect();
                }
            }

            players.push(MatchPlayerDetail {
                riot_name,
                tag_line,
                champion_id,
                champion_name: champion_label(part, catalog),
                team_id: tid,
                role: role_from_opgg(json_str(part.get("position"))),
                level: json_u32(stats.and_then(|s| s.get("champion_level"))),
                kills,
                deaths,
                assists,
                cs: json_u32(stats.and_then(|s| s.get("minion_kill"))),
                jungle_cs: json_u32(stats.and_then(|s| s.get("neutral_minion_kill"))),
                gold,
                damage,
                damage_taken: json_u32(stats.and_then(|s| s.get("total_damage_taken"))),
                wards_placed: json_u32(stats.and_then(|s| s.get("ward_place"))),
                control_wards: json_u32(stats.and_then(|s| s.get("vision_wards_bought_in_game"))),
                total_heal: json_u32(stats.and_then(|s| s.get("total_heal"))),
                cc_time: json_u32(stats.and_then(|s| s.get("time_ccing_others"))),
                items,
                trinket_id,
                role_bound_item: json_u32(part.get("role_bound_item")),
                summoner_spells: [
                    spells.first().copied().unwrap_or(0),
                    spells.get(1).copied().unwrap_or(0),
                ],
                keystone_id,
                sub_style_id,
                rank_tier: None,
                rank_division: None,
                carry_score: carry_score(stats.and_then(|s| s.get("op_score"))),
                op_score_rank: rank,
                damage_share: (team_damage > 0).then(|| 100.0 * damage as f32 / team_damage as f32),
                gold_share: (team_gold > 0).then(|| 100.0 * gold as f32 / team_gold as f32),
                kill_participation: (team_kills > 0)
                    .then(|| 100.0 * (kills + assists) as f32 / team_kills as f32),
            });
        }
    }

    if players.is_empty() {
        anyhow::bail!("OP.GG match detail for {match_id} contained no participants");
    }

    Ok(MatchDetail {
        match_id: match_id.to_string(),
        winning_team,
        team_blue,
        team_red,
        players,
        primary_style,
        sub_style,
        runes,
        stat_shards: Vec::new(),
        skill_path: Vec::new(),
        gold_diff_frames: Vec::new(),
        average_tier,
        bans_blue,
        bans_red,
        op_score_timeline,
    })
}

fn participant_is_self(participant: &Value, puuid: &str, riot_id: &RiotId) -> bool {
    let summoner = participant.get("summoner");
    let their_puuid = json_str(summoner.and_then(|summoner| summoner.get("puuid")));
    if !puuid.is_empty() && their_puuid == puuid {
        return true;
    }
    let name = json_str(summoner.and_then(|summoner| summoner.get("game_name")));
    let tag = json_str(summoner.and_then(|summoner| summoner.get("tagline")));
    !name.is_empty()
        && name.eq_ignore_ascii_case(&riot_id.game_name)
        && tag.eq_ignore_ascii_case(&riot_id.tag_line)
}

fn map_participant(value: &Value, catalog: &ChampionCatalog) -> MatchParticipant {
    let summoner = value.get("summoner");
    MatchParticipant {
        riot_name: json_str(summoner.and_then(|summoner| summoner.get("game_name"))).to_string(),
        tag_line: json_str(summoner.and_then(|summoner| summoner.get("tagline"))).to_string(),
        champion_id: json_u32(value.get("champion_id")),
        champion_name: champion_label(value, catalog),
        team_id: team_id(json_str(value.get("team_key"))),
        role: role_from_opgg(json_str(value.get("position"))),
    }
}

fn champion_label(value: &Value, catalog: &ChampionCatalog) -> String {
    let name = json_str(value.get("champion_name"));
    if name.is_empty() {
        catalog.name(json_u32(value.get("champion_id"))).to_string()
    } else {
        name.to_string()
    }
}

fn map_league_stats(value: Option<&Value>) -> Vec<RankedEntry> {
    let Some(value) = value else {
        return Vec::new();
    };
    let rows: Vec<&Value> = match value {
        Value::Array(rows) => rows.iter().collect(),
        Value::Object(_) => vec![value],
        _ => return Vec::new(),
    };
    rows.iter()
        .filter_map(|row| {
            let tier = row.pointer("/tier_info/tier").and_then(Value::as_str)?;
            if tier.trim().is_empty() {
                return None;
            }
            Some(RankedEntry {
                queue: queue_from_opgg(json_str(row.get("game_type"))),
                tier: tier.to_string(),
                division: division_label(row.pointer("/tier_info/division")),
                lp: json_i32(row.pointer("/tier_info/lp")),
                wins: json_u32(row.get("win")),
                losses: json_u32(row.get("lose")),
            })
        })
        .collect()
}

fn pool_from_stats(value: Option<&Value>, catalog: &ChampionCatalog) -> Vec<ChampionPoolEntry> {
    let Some(Value::Array(rows)) = value else {
        return Vec::new();
    };
    let mut pool = Vec::new();
    for row in rows {
        let games = json_u32(row.get("play"));
        if games == 0 {
            continue;
        }
        let champion_id = json_u32(row.get("id"));
        let divisor = games as f32;
        let name = json_str(row.get("champion_name"));
        pool.push(ChampionPoolEntry {
            champion_id,
            champion_name: if name.is_empty() {
                catalog.name(champion_id).to_string()
            } else {
                name.to_string()
            },
            games,
            wins: json_u32(row.get("win")),
            avg_kills: json_f64(row.get("kill")) as f32 / divisor,
            avg_deaths: json_f64(row.get("death")) as f32 / divisor,
            avg_assists: json_f64(row.get("assist")) as f32 / divisor,
            avg_cs: (json_f64(row.get("minion_kill")) + json_f64(row.get("neutral_minion_kill")))
                as f32
                / divisor,
            avg_gold: json_f64(row.get("gold_earned")) as f32 / divisor,
            avg_damage: json_f64(row.get("damage_dealt_to_champions")) as f32 / divisor,
        });
    }
    pool.sort_by(|left, right| {
        right
            .games
            .cmp(&left.games)
            .then(left.champion_id.cmp(&right.champion_id))
    });
    pool
}

#[derive(Default)]
struct PoolTotals {
    games: u32,
    wins: u32,
    kills: f64,
    deaths: f64,
    assists: f64,
    cs: f64,
    gold: f64,
    damage: f64,
}

fn pool_from_matches(
    matches: &[MatchSummary],
    catalog: &ChampionCatalog,
) -> Vec<ChampionPoolEntry> {
    let mut totals: FxHashMap<u32, PoolTotals> = FxHashMap::default();
    for summary in matches.iter().filter(|summary| !summary.is_remake) {
        let entry = totals.entry(summary.champion_id).or_default();
        entry.games += 1;
        entry.wins += u32::from(summary.win);
        entry.kills += f64::from(summary.kills);
        entry.deaths += f64::from(summary.deaths);
        entry.assists += f64::from(summary.assists);
        entry.cs += f64::from(summary.cs + summary.jungle_cs);
        entry.gold += f64::from(summary.gold);
        entry.damage += f64::from(summary.damage);
    }
    let mut pool: Vec<_> = totals
        .into_iter()
        .filter(|(_, totals)| totals.games > 0)
        .map(|(champion_id, totals)| {
            let divisor = totals.games as f32;
            ChampionPoolEntry {
                champion_id,
                champion_name: catalog.name(champion_id).to_string(),
                games: totals.games,
                wins: totals.wins,
                avg_kills: (totals.kills as f32) / divisor,
                avg_deaths: (totals.deaths as f32) / divisor,
                avg_assists: (totals.assists as f32) / divisor,
                avg_cs: (totals.cs as f32) / divisor,
                avg_gold: (totals.gold as f32) / divisor,
                avg_damage: (totals.damage as f32) / divisor,
            }
        })
        .collect();
    pool.sort_by(|left, right| {
        right
            .games
            .cmp(&left.games)
            .then(left.champion_id.cmp(&right.champion_id))
    });
    pool
}

fn queue_from_opgg(game_type: &str) -> QueueType {
    match game_type.trim().to_ascii_uppercase().as_str() {
        "SOLORANKED" | "RANKED_SOLO" | "RANKED" => QueueType::RankedSolo,
        "FLEXRANKED" | "FLEX" | "RANKED_FLEX" => QueueType::RankedFlex,
        "ARAM" => QueueType::Aram,
        "URF" => QueueType::Urf,
        "NEXUSBLITZ" | "NEXUS_BLITZ" => QueueType::NexusBlitz,
        "NORMAL" | "NORMALDRAFT" | "DRAFT" => QueueType::NormalDraft,
        "BLIND" | "NORMALBLIND" => QueueType::NormalBlind,
        "SWIFTPLAY" => QueueType::Swiftplay,
        "QUICKPLAY" => QueueType::Quickplay,
        "ARENA" => QueueType::Arena,
        "CLASH" => QueueType::Clash,
        "ONEFORALL" | "ONE_FOR_ALL" => QueueType::OneForAll,
        _ => QueueType::Other(0),
    }
}

fn role_from_opgg(position: &str) -> Role {
    match position.trim().to_ascii_lowercase().as_str() {
        "top" => Role::Top,
        "jungle" | "jng" => Role::Jungle,
        "mid" | "middle" => Role::Mid,
        "adc" | "bot" | "bottom" => Role::Adc,
        "support" | "supp" | "utility" => Role::Support,
        "" => Role::None,
        _ => Role::from_riot_str(position),
    }
}

fn team_id(team_key: &str) -> u32 {
    match team_key.trim().to_ascii_uppercase().as_str() {
        "RED" | "CHAOS" | "200" => 200,
        _ => 100,
    }
}

fn division_label(value: Option<&Value>) -> String {
    match value {
        Some(Value::Number(number)) => match number.as_i64().unwrap_or(0) {
            1 => "I".to_string(),
            2 => "II".to_string(),
            3 => "III".to_string(),
            4 => "IV".to_string(),
            _ => String::new(),
        },
        Some(Value::String(text)) => match text.trim().to_ascii_uppercase().as_str() {
            "1" | "I" => "I".to_string(),
            "2" | "II" => "II".to_string(),
            "3" | "III" => "III".to_string(),
            "4" | "IV" => "IV".to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn profile_icon_id(url: &str) -> u32 {
    let Some(start) = url.rfind("profileIcon") else {
        return 0;
    };
    url[start + "profileIcon".len()..]
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

fn creation_epoch_ms(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    match chrono::DateTime::parse_from_rfc3339(text.trim()) {
        Ok(time) => time.timestamp_millis(),
        Err(err) => {
            tracing::warn!(
                error = %err,
                created_at = text,
                "OP.GG match timestamp was not RFC3339"
            );
            0
        }
    }
}

fn carry_score(value: Option<&Value>) -> Option<u32> {
    let value = value.filter(|value| !value.is_null())?;
    let score = json_f64(Some(value));
    if !score.is_finite() || score < 0.0 {
        return None;
    }
    Some((score * 10.0).round().clamp(0.0, 10_000.0) as u32)
}

fn kill_participation(participants: &[Value], self_index: usize) -> f32 {
    let team = json_str(participants[self_index].get("team_key"));
    let mut team_kills = 0u32;
    let mut count = 0u32;
    for participant in participants {
        if json_str(participant.get("team_key")).eq_ignore_ascii_case(team) {
            team_kills += json_u32(participant.pointer("/stats/kill"));
            count += 1;
        }
    }
    if count < 2 || team_kills == 0 {
        return 0.0;
    }
    let part = json_u32(participants[self_index].pointer("/stats/kill"))
        + json_u32(participants[self_index].pointer("/stats/assist"));
    100.0 * part as f32 / team_kills as f32
}

fn groups(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(items) => items.iter().filter(|item| item.is_object()).collect(),
        Value::Object(_) => vec![value],
        _ => Vec::new(),
    }
}

fn primary_group(value: Option<&Value>) -> Option<&Value> {
    let value = value?;
    groups(value)
        .into_iter()
        .max_by_key(|group| json_u32(group.get("play")))
}

fn group_item_ids(value: Option<&Value>) -> Vec<u32> {
    item_ids(primary_group(value).and_then(|group| group.get("ids")))
}

fn item_options(value: Option<&Value>) -> Vec<ItemOption> {
    let Some(value) = value else {
        return Vec::new();
    };
    let mut options = Vec::new();
    for group in groups(value) {
        let wins = json_u32(group.get("win"));
        let matches = json_u32(group.get("play"));
        for item_id in item_ids(group.get("ids")) {
            options.push(ItemOption {
                item_id,
                wins,
                matches,
            });
        }
    }
    options
}

fn spell_pair(value: Option<&Value>) -> [u32; 2] {
    let ids = u32s(primary_group(value).and_then(|group| group.get("ids")));
    [
        ids.first().copied().unwrap_or(0),
        ids.get(1).copied().unwrap_or(0),
    ]
}

fn rune_perks(runes: Option<&Value>) -> Vec<u32> {
    let mut perks = item_ids(runes.and_then(|runes| runes.get("primary_rune_ids")));
    perks.extend(item_ids(
        runes.and_then(|runes| runes.get("secondary_rune_ids")),
    ));
    perks
}

fn skill_order(data: &Value) -> String {
    if let Some(order) = data.pointer("/skills/order") {
        let joined = joined_strings(Some(order));
        if !joined.is_empty() {
            return joined;
        }
    }
    joined_strings(primary_group(data.get("skills")).and_then(|group| group.get("order")))
}

fn skill_priority(data: &Value) -> String {
    if let Some(ids) = data.pointer("/skill_masteries/ids") {
        let joined = joined_strings(Some(ids));
        if !joined.is_empty() {
            return joined;
        }
    }
    joined_strings(primary_group(data.get("skill_masteries")).and_then(|group| group.get("ids")))
}

fn joined_strings(value: Option<&Value>) -> String {
    match value {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn item_ids(value: Option<&Value>) -> Vec<u32> {
    u32s(value).into_iter().filter(|id| *id != 0).collect()
}

fn u32s(value: Option<&Value>) -> Vec<u32> {
    match value {
        Some(Value::Array(items)) => items.iter().map(|item| json_u32(Some(item))).collect(),
        Some(other) => vec![json_u32(Some(other))],
        None => Vec::new(),
    }
}

fn split_items(ids: &[u32]) -> (Vec<u32>, u32) {
    let mut items = Vec::new();
    let mut trinket = 0;
    for &id in ids {
        if id == 0 {
            continue;
        }
        if is_trinket(id) {
            trinket = id;
        } else {
            items.push(id);
        }
    }
    (items, trinket)
}

fn is_trinket(item_id: u32) -> bool {
    matches!(item_id, 3330 | 3340 | 3363 | 3364 | 3513)
}

fn wins_from_summary(play: u32, win_rate: f64) -> u32 {
    if play == 0 || !win_rate.is_finite() || win_rate <= 0.0 {
        return 0;
    }
    let fraction = if win_rate > 1.0 {
        win_rate / 100.0
    } else {
        win_rate
    };
    (fraction * f64::from(play))
        .round()
        .clamp(0.0, f64::from(play)) as u32
}

fn fallback_text(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
fn test_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .connect_timeout(Duration::from_secs(2))
        .no_proxy()
        .http1_only()
        .build()
        .expect("test http client")
}

fn truncate(text: &str) -> String {
    let trimmed = text.trim();
    let end = trimmed
        .char_indices()
        .nth(300)
        .map(|(index, _)| index)
        .unwrap_or(trimmed.len());
    if end == trimmed.len() {
        trimmed.to_string()
    } else {
        format!("{}...", &trimmed[..end])
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::decode_mcp_payload;
    use std::future::Future;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub(crate) const ANALYSIS: &str = r#"class LolGetChampionAnalysis: champion,position,data
class Data: summary,core_items,boots,starter_items,last_items,fourth_items,summoner_spells,runes,skills,skill_masteries
class Summary: average_stats
class AverageStats: play,win_rate
class CoreItems: ids,play,win
class Runes: primary_page_id,primary_rune_ids,secondary_page_id,secondary_rune_ids,stat_mod_ids,play,win
class Skills: order,play,win

LolGetChampionAnalysis("AHRI","MID",Data(Summary(AverageStats(2692,0.5)),CoreItems([3118,4645,3157],189,94),CoreItems([3020],1407,719),CoreItems([1056,2003,2003],2538,1260),[CoreItems([3118],1700,843),CoreItems([4645],1076,567),CoreItems([3100],840,448)],[CoreItems([3041],1,1)],CoreItems([4,14],1646,846),Runes(8100,[8112,8139,8140,8106],8200,[8210,8226],[5005,5008,5001],1121,559),Skills(["W","Q","E","Q","Q","R","Q","W","Q","W","R","W","W","E","E"],991,577),CoreItems(["Q","W","E"],1563,908)))"#;

    pub(crate) const PROFILE: &str = r#"class LolGetSummonerProfile: data
class Data: summoner
class Summoner: puuid,game_name,tagline,profile_image_url,level,league_stats,most_champions
class LeagueStat: game_type,tier_info,win,lose
class TierInfo: tier,division,lp
class MostChampions: champion_stats
class ChampionStat: id,play,win,lose,kill,death,assist,gold_earned,minion_kill,neutral_minion_kill,damage_dealt_to_champions,champion_name

LolGetSummonerProfile(Data(Summoner("XbXYoWgmpJEwCvxzt9B5vtVZCf6HyqDKd1vSLULuOzKY22q2NMirjt3u75JjyUZumP7RMXU07pPNGQ","Hide on bush","KR1","https:\/\/opgg-static.akamaized.net\/meta\/images\/profile_icons\/profileIcon6.jpg",946,[LeagueStat("SOLORANKED",TierInfo("DIAMOND",1,75),448,371),LeagueStat("FLEXRANKED",TierInfo(null,null,null),null,null)],MostChampions([ChampionStat(777,63,31,32,304,275,365,731990,14300,531,1524770,"Yone")]))))"#;

    pub(crate) const MATCHES: &str = r#"class LolListSummonerMatches: data
class Data: game_history
class GameHistory: id,created_at,game_type,game_length_second,participants
class Participant: summoner,champion_id,champion_name,team_key,position,items,rune,spells,stats
class Summoner: puuid,game_name,tagline
class Rune: primary_page_id,primary_rune_id,secondary_page_id
class Stats: champion_level,total_damage_dealt_to_champions,vision_wards_bought_in_game,ward_place,kill,death,assist,largest_multi_kill,minion_kill,neutral_minion_kill,gold_earned,result,op_score

LolListSummonerMatches(Data([GameHistory("m_eaDVNbCj-PJl0HG2MskNDjLMeO0tzpeHjxSn4RXwE=","2026-10-17T01:53:14+09:00","SOLORANKED",1011,[Participant(Summoner("XbXY...","Hide on bush","KR1"),3,"Galio","RED","MID",[3152,3173,2055,4005,1056,1082],Rune(8200,8230,8400),[12,4],Stats(12,13660,3,5,7,4,6,2,123,0,8205,"WIN",6.93))])]))"#;

    pub(crate) fn analysis_sample() -> &'static str {
        ANALYSIS
    }

    pub(crate) fn profile_sample() -> &'static str {
        PROFILE
    }

    pub(crate) fn matches_sample() -> &'static str {
        MATCHES
    }

    pub(crate) fn mcp_result_json(text: &str) -> String {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{ "type": "text", "text": text }],
                "isError": false
            }
        })
        .to_string()
    }

    pub(crate) struct TestReply {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    impl TestReply {
        pub(crate) fn json(body: impl Into<String>) -> Self {
            Self {
                status: 200,
                headers: Vec::new(),
                body: body.into(),
            }
        }

        pub(crate) fn status(status: u16, headers: Vec<(String, String)>) -> Self {
            Self {
                status,
                headers,
                body: String::new(),
            }
        }
    }

    pub(crate) struct TestMcp {
        pub url: String,
        pub hits: Arc<AtomicUsize>,
    }

    pub(crate) async fn spawn_test_mcp<F, Fut>(handler: F) -> TestMcp
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = TestReply> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_task = Arc::clone(&hits);
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hits_task = Arc::clone(&hits_task);
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let Ok(request) = read_http_request(&mut socket).await else {
                        return;
                    };
                    hits_task.fetch_add(1, Ordering::SeqCst);
                    let reply = handler(request).await;
                    let _ = socket.write_all(encode_reply(&reply).as_bytes()).await;
                });
            }
        });
        TestMcp {
            url: format!("http://{addr}/mcp"),
            hits,
        }
    }

    pub(crate) fn decoded_text(
        body: &str,
        content_type: Option<&str>,
    ) -> anyhow::Result<serde_json::Value> {
        decode_mcp_payload(body, content_type)
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> Result<String, ()> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        for _ in 0..256 {
            if request_complete(&buf) {
                return Ok(String::from_utf8_lossy(&buf).into_owned());
            }
            let n = socket.read(&mut tmp).await.map_err(|_| ())?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.len() > 1_000_000 {
                return Err(());
            }
        }
        if request_complete(&buf) {
            Ok(String::from_utf8_lossy(&buf).into_owned())
        } else {
            Err(())
        }
    }

    fn request_complete(buf: &[u8]) -> bool {
        let Some(split) = find_subsequence(buf, b"\r\n\r\n") else {
            return false;
        };
        let headers = String::from_utf8_lossy(&buf[..split]);
        let mut length = 0usize;
        for line in headers.split("\r\n") {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        buf.len() >= split + 4 + length
    }

    fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn encode_reply(reply: &TestReply) -> String {
        let reason = match reply.status {
            200 => "OK",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            _ => "Error",
        };
        let mut head = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
            reply.status,
            reply.body.len()
        );
        if !reply
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        {
            head.push_str("Content-Type: application/json\r\n");
        }
        for (name, value) in &reply.headers {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        head.push_str(&reply.body);
        head
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{
        TestReply, analysis_sample, decoded_text, matches_sample, mcp_result_json, profile_sample,
        spawn_test_mcp,
    };
    use super::{
        RateDecision, RatePolicy, RateState, analysis_arguments, lane_meta_arguments,
        lane_meta_arguments_for, map_champion_analysis, map_summoner_profile, opgg_tier,
        parse_retry_after, should_open_cooldown,
    };
    use crate::util::{json_f64, json_str, json_u32};
    use std::sync::{Arc, RwLock};
    use std::time::{Duration, Instant};
    use yumyum_core::{
        BuildProvider, ChampionCatalog, ChampionInfo, GameId, ProfileProvider, QueueType, Region,
        RiotId, Role,
    };

    use super::{OpggMcpProvider, parse_opgg_compact_text};

    fn catalog() -> ChampionCatalog {
        ChampionCatalog::from_entries(vec![
            info(103, "Ahri", "Ahri"),
            info(64, "LeeSin", "Lee Sin"),
            info(145, "Kaisa", "Kai'Sa"),
            info(136, "AurelionSol", "Aurelion Sol"),
            info(59, "JarvanIV", "Jarvan IV"),
            info(36, "DrMundo", "Dr. Mundo"),
            info(421, "RekSai", "Rek'Sai"),
            info(121, "Khazix", "Kha'Zix"),
            info(161, "Velkoz", "Vel'Koz"),
            info(31, "Chogath", "Cho'Gath"),
            info(310, "ChoGath", "Cho'Gath"),
            info(96, "KogMaw", "Kog'Maw"),
            info(200, "Belveth", "Bel'Veth"),
            info(897, "KSante", "K'Sante"),
            info(20, "Nunu", "Nunu & Willump"),
            info(888, "Renata", "Renata Glasc"),
            info(11, "MasterYi", "Master Yi"),
            info(21, "MissFortune", "Miss Fortune"),
            info(223, "TahmKench", "Tahm Kench"),
            info(4, "TwistedFate", "Twisted Fate"),
            info(5, "XinZhao", "Xin Zhao"),
            info(62, "MonkeyKing", "Wukong"),
            info(620, "Wukong", "Wukong"),
        ])
    }

    fn info(id: u32, key: &str, name: &str) -> ChampionInfo {
        ChampionInfo::new(id, key, name)
    }

    fn ahri() -> Arc<RwLock<ChampionCatalog>> {
        Arc::new(RwLock::new(ChampionCatalog::from_entries(vec![info(
            103, "Ahri", "Ahri",
        )])))
    }

    #[test]
    fn champion_slugs_cover_data_dragon_special_cases() {
        let champions = catalog();
        assert_eq!(super::opgg_champion_slug(103, &champions), "AHRI");
        assert_eq!(super::opgg_champion_slug(64, &champions), "LEE_SIN");
        assert_eq!(super::opgg_champion_slug(145, &champions), "KAI_SA");
        assert_eq!(super::opgg_champion_slug(136, &champions), "AURELION_SOL");
        assert_eq!(super::opgg_champion_slug(59, &champions), "JARVAN_IV");
        assert_eq!(super::opgg_champion_slug(36, &champions), "DR_MUNDO");
        assert_eq!(super::opgg_champion_slug(421, &champions), "REK_SAI");
        assert_eq!(super::opgg_champion_slug(121, &champions), "KHA_ZIX");
        assert_eq!(super::opgg_champion_slug(161, &champions), "VEL_KOZ");
        assert_eq!(super::opgg_champion_slug(31, &champions), "CHO_GATH");
        assert_eq!(super::opgg_champion_slug(310, &champions), "CHO_GATH");
        assert_eq!(super::opgg_champion_slug(96, &champions), "KOG_MAW");
        assert_eq!(super::opgg_champion_slug(200, &champions), "BEL_VETH");
        assert_eq!(super::opgg_champion_slug(897, &champions), "KSANTE");
        assert_eq!(super::opgg_champion_slug(20, &champions), "NUNU");
        assert_eq!(super::opgg_champion_slug(888, &champions), "RENATA");
        assert_eq!(super::opgg_champion_slug(11, &champions), "MASTER_YI");
        assert_eq!(super::opgg_champion_slug(21, &champions), "MISS_FORTUNE");
        assert_eq!(super::opgg_champion_slug(223, &champions), "TAHM_KENCH");
        assert_eq!(super::opgg_champion_slug(4, &champions), "TWISTED_FATE");
        assert_eq!(super::opgg_champion_slug(5, &champions), "XIN_ZHAO");
        assert_eq!(super::opgg_champion_slug(62, &champions), "WUKONG");
        assert_eq!(super::opgg_champion_slug(620, &champions), "WUKONG");
        assert_eq!(super::opgg_champion_slug(404, &champions), "");
    }

    #[test]
    fn parses_live_champion_analysis_text() {
        let value = parse_opgg_compact_text(analysis_sample()).unwrap();
        assert_eq!(json_str(value.get("champion")), "AHRI");
        assert_eq!(json_str(value.get("position")), "MID");
        assert_eq!(
            json_u32(value.pointer("/data/summary/average_stats/play")),
            2692
        );
        assert!(
            (json_f64(value.pointer("/data/summary/average_stats/win_rate")) - 0.5).abs() < 1e-9
        );
        assert_eq!(json_u32(value.pointer("/data/core_items/ids/0")), 3118);
        assert_eq!(json_u32(value.pointer("/data/boots/ids/0")), 3020);
        assert_eq!(json_u32(value.pointer("/data/starter_items/ids/2")), 2003);
        assert_eq!(json_u32(value.pointer("/data/last_items/0/play")), 1700);
        assert_eq!(json_u32(value.pointer("/data/fourth_items/0/ids/0")), 3041);
        assert_eq!(json_u32(value.pointer("/data/summoner_spells/ids/1")), 14);
        assert_eq!(json_u32(value.pointer("/data/runes/primary_page_id")), 8100);
        assert_eq!(json_u32(value.pointer("/data/runes/stat_mod_ids/2")), 5001);
        assert_eq!(json_str(value.pointer("/data/skills/order/0")), "W");
        assert_eq!(json_str(value.pointer("/data/skill_masteries/ids/0")), "Q");
    }

    #[test]
    fn parses_live_profile_and_match_text() {
        let profile = parse_opgg_compact_text(profile_sample()).unwrap();
        assert_eq!(
            json_str(profile.pointer("/data/summoner/game_name")),
            "Hide on bush"
        );
        assert_eq!(json_u32(profile.pointer("/data/summoner/level")), 946);
        assert_eq!(
            json_u32(profile.pointer("/data/summoner/league_stats/0/tier_info/division")),
            1
        );
        assert!(
            profile
                .pointer("/data/summoner/league_stats/1/tier_info/tier")
                .unwrap()
                .is_null()
        );
        assert_eq!(
            json_str(
                profile.pointer("/data/summoner/most_champions/champion_stats/0/champion_name")
            ),
            "Yone"
        );
        assert_eq!(
            json_str(profile.pointer("/data/summoner/profile_image_url")),
            "https://opgg-static.akamaized.net/meta/images/profile_icons/profileIcon6.jpg"
        );

        let matches = parse_opgg_compact_text(matches_sample()).unwrap();
        assert_eq!(
            json_str(matches.pointer("/data/game_history/0/game_type")),
            "SOLORANKED"
        );
        let score = json_f64(matches.pointer("/data/game_history/0/participants/0/stats/op_score"));
        assert!((score - 6.93).abs() < 0.001, "{score}");
    }

    #[test]
    fn parses_plain_json_sse_and_rpc_errors() {
        let json = parse_opgg_compact_text(r#"{"champion":"AHRI"}"#).unwrap();
        assert_eq!(json_str(json.get("champion")), "AHRI");

        let envelope = mcp_result_json(r#"{"champion":"AHRI"}"#);
        let sse = format!("event: message\ndata: {envelope}\n\n");
        let decoded = decoded_text(&sse, Some("text/event-stream")).unwrap();
        assert_eq!(json_str(decoded.get("champion")), "AHRI");

        let failed = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"bad"}],"isError":true}}"#;
        assert!(
            decoded_text(failed, None)
                .unwrap_err()
                .to_string()
                .contains("bad")
        );

        let rpc = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"nope"}}"#;
        assert!(
            decoded_text(rpc, None)
                .unwrap_err()
                .to_string()
                .contains("nope")
        );
    }

    #[test]
    fn maps_champion_analysis_into_a_build() {
        let parsed = parse_opgg_compact_text(analysis_sample()).unwrap();
        let builds = map_champion_analysis(
            &parsed,
            103,
            "Ahri",
            Role::Mid,
            QueueType::RankedSolo,
            "15.24.1",
        )
        .unwrap();
        assert_eq!(builds.len(), 1);
        let build = &builds[0];
        assert_eq!(build.champion_id, 103);
        assert_eq!(build.champion_name, "Ahri");
        assert_eq!(build.role, Role::Mid);
        assert_eq!(build.label, "OP.GG");
        assert_eq!(build.patch, "15.24.1");
        assert_eq!(build.matches, 2692);
        assert_eq!(build.wins, 1346);
        assert_eq!(build.primary_style_id, 8100);
        assert_eq!(build.sub_style_id, 8200);
        assert_eq!(build.perk_ids, vec![8112, 8139, 8140, 8106, 8210, 8226]);
        assert_eq!(build.stat_shards, vec![5005, 5008, 5001]);
        assert_eq!(build.summoner_spells, [4, 14]);
        assert_eq!(build.skill_order, "WQEQQRQWQWRWWEE");
        assert_eq!(build.skill_priority, "QWE");
        assert_eq!(build.starting_items, vec![1056, 2003, 2003]);
        assert_eq!(build.core_items, vec![3118, 4645, 3157, 3020]);
        assert_eq!(build.fourth_options[0].item_id, 3041);
        assert_eq!(build.fourth_options[0].matches, 1);
        assert_eq!(build.fifth_options[0].item_id, 3118);
        assert_eq!(build.fifth_options[0].wins, 843);
        assert_eq!(build.fifth_options[0].matches, 1700);
        assert!(build.opponent_champion_id.is_none());
    }

    #[test]
    fn core_item_arrays_use_the_highest_play_group() {
        let text = r#"class Wrap: data
class Data: core_items
class CoreItems: ids,play,win
Wrap(Data([CoreItems([1],10,1),CoreItems([2,3],50,25)]))"#;
        let parsed = parse_opgg_compact_text(text).unwrap();
        let builds = map_champion_analysis(
            &parsed,
            103,
            "Ahri",
            Role::Mid,
            QueueType::RankedSolo,
            "latest",
        )
        .unwrap();
        assert_eq!(builds[0].core_items, vec![2, 3]);
    }

    #[test]
    fn maps_summoner_profile_and_match_history() {
        let profile = parse_opgg_compact_text(profile_sample()).unwrap();
        let matches = parse_opgg_compact_text(matches_sample()).unwrap();
        let riot_id = RiotId::new("Hide on bush", "KR1", Region::Kr);
        let player = map_summoner_profile(
            &profile,
            Some(&matches),
            &riot_id,
            &ChampionCatalog::default(),
        )
        .unwrap();
        assert_eq!(player.source_label, "OP.GG");
        assert_eq!(player.summoner_level, 946);
        assert_eq!(player.profile_icon_id, 6);
        assert_eq!(player.riot_id.game_name, "Hide on bush");
        assert!(player.puuid.unwrap().starts_with("XbXYoW"));
        assert_eq!(player.ranks.len(), 1);
        assert_eq!(player.ranks[0].queue, QueueType::RankedSolo);
        assert_eq!(player.ranks[0].tier, "DIAMOND");
        assert_eq!(player.ranks[0].division, "I");
        assert_eq!(player.ranks[0].lp, 75);
        assert_eq!(player.ranks[0].wins, 448);
        assert_eq!(player.ranks[0].losses, 371);
        assert_eq!(player.champion_pool[0].champion_name, "Yone");
        assert_eq!(player.champion_pool[0].champion_id, 777);
        assert_eq!(player.champion_pool[0].games, 63);
        assert_eq!(player.champion_pool[0].wins, 31);
        assert!((player.champion_pool[0].avg_kills - (304.0 / 63.0)).abs() < 0.01);
        let summary = &player.recent_matches[0];
        assert_eq!(summary.champion_name, "Galio");
        assert_eq!(summary.champion_id, 3);
        assert_eq!(summary.role, Role::Mid);
        assert_eq!(summary.queue, QueueType::RankedSolo);
        assert!(summary.win);
        assert!(!summary.is_remake);
        assert_eq!(summary.cs, 123);
        assert_eq!(summary.jungle_cs, 0);
        assert_eq!(summary.gold, 8205);
        assert_eq!(summary.damage, 13660);
        assert_eq!(summary.level, 12);
        assert_eq!(summary.duration_secs, 1011);
        assert_eq!(summary.items, vec![3152, 3173, 2055, 4005, 1056, 1082]);
        assert_eq!(summary.summoner_spells, [12, 4]);
        assert_eq!(summary.keystone_id, 8230);
        assert_eq!(summary.sub_style_id, 8400);
        assert_eq!(summary.max_multikill, 2);
        assert_eq!(summary.vision_score, 5);
        assert_eq!(summary.carry_score, Some(69));
        assert_eq!(summary.participants[0].team_id, 200);
        let expected = chrono::DateTime::parse_from_rfc3339("2026-10-17T01:53:14+09:00")
            .unwrap()
            .timestamp_millis();
        assert_eq!(summary.creation_epoch_ms, expected);
    }

    #[test]
    fn analysis_arguments_map_queue_role_and_tier() {
        let champions = catalog();
        let emerald = analysis_arguments(103, Role::Adc, QueueType::Aram, 17, &champions).unwrap();
        assert_eq!(json_str(emerald.get("game_mode")), "aram");
        assert_eq!(json_str(emerald.get("position")), "adc");
        assert_eq!(json_str(emerald.get("tier")), "emerald_plus");
        assert_eq!(json_str(emerald.get("champion")), "AHRI");
        assert_eq!(json_str(emerald.get("client_app")), "YumYumGG/0.1");
        assert_eq!(json_str(emerald.get("lang")), "en_US");

        let flex =
            analysis_arguments(103, Role::Top, QueueType::RankedFlex, 17, &champions).unwrap();
        assert_eq!(json_str(flex.get("game_mode")), "flex");
        let urf = analysis_arguments(103, Role::Mid, QueueType::Urf, 17, &champions).unwrap();
        assert_eq!(json_str(urf.get("game_mode")), "urf");
        let blitz =
            analysis_arguments(103, Role::Jungle, QueueType::NexusBlitz, 17, &champions).unwrap();
        assert_eq!(json_str(blitz.get("game_mode")), "nexus_blitz");

        let overall =
            analysis_arguments(103, Role::All, QueueType::RankedSolo, 8, &champions).unwrap();
        assert_eq!(json_str(overall.get("position")), "mid");
        assert_eq!(json_str(overall.get("game_mode")), "ranked");
        assert!(overall.get("tier").is_none());
        assert!(analysis_arguments(404, Role::Mid, QueueType::RankedSolo, 8, &champions).is_err());
    }

    #[test]
    fn opgg_tier_maps_every_bucket_and_lane_meta_arguments_include_scope() {
        assert_eq!(opgg_tier(8), None);
        assert_eq!(opgg_tier(14), Some("gold_plus"));
        assert_eq!(opgg_tier(15), Some("platinum_plus"));
        assert_eq!(opgg_tier(17), Some("emerald_plus"));
        assert_eq!(opgg_tier(18), Some("diamond_plus"));
        assert_eq!(opgg_tier(20), Some("master_plus"));
        assert_eq!(opgg_tier(0), None);
        assert_eq!(opgg_tier(99), None);

        let defaults = lane_meta_arguments();
        assert_eq!(json_str(defaults.get("position")), "all");
        assert_eq!(json_str(defaults.get("lang")), "en_US");
        assert_eq!(json_str(defaults.get("client_app")), "YumYumGG/0.1");
        assert!(defaults.get("tier").is_none());
        assert!(defaults.get("region").is_none());
        assert!(defaults.get("desired_output_fields").is_some());

        let scoped = lane_meta_arguments_for(20, Some("kr"));
        assert_eq!(json_str(scoped.get("position")), "all");
        assert_eq!(json_str(scoped.get("lang")), "en_US");
        assert_eq!(json_str(scoped.get("client_app")), "YumYumGG/0.1");
        assert_eq!(json_str(scoped.get("tier")), "master_plus");
        assert_eq!(json_str(scoped.get("region")), "kr");
        assert_eq!(
            scoped.get("desired_output_fields"),
            defaults.get("desired_output_fields")
        );

        let worldwide = lane_meta_arguments_for(8, None);
        assert!(worldwide.get("tier").is_none());
        assert!(worldwide.get("region").is_none());
        let blank = lane_meta_arguments_for(14, Some("  "));
        assert_eq!(json_str(blank.get("tier")), "gold_plus");
        assert!(blank.get("region").is_none());
        assert_eq!(
            json_str(lane_meta_arguments_for(18, Some("na")).get("tier")),
            "diamond_plus"
        );
        assert_eq!(
            json_str(lane_meta_arguments_for(15, Some("euw")).get("region")),
            "euw"
        );
        assert_eq!(
            json_str(lane_meta_arguments_for(17, Some("eune")).get("tier")),
            "emerald_plus"
        );
    }

    #[test]
    fn cooldown_statuses_and_retry_after() {
        assert!(should_open_cooldown(429));
        assert!(should_open_cooldown(500));
        assert!(should_open_cooldown(503));
        assert!(!should_open_cooldown(404));
        assert!(!should_open_cooldown(400));
        assert!(!should_open_cooldown(200));
        assert_eq!(parse_retry_after("120"), Some(Duration::from_secs(120)));
        assert_eq!(parse_retry_after(" 15 "), Some(Duration::from_secs(15)));
        assert!(parse_retry_after("nope").is_none());
    }

    #[test]
    fn rate_limiter_spaces_requests_and_caps_the_window() {
        let policy = RatePolicy::default();
        let start = Instant::now();
        let mut spacing = RateState::default();
        assert_eq!(spacing.decide(&policy, start), RateDecision::Ready);
        match spacing.decide(&policy, start + Duration::from_millis(100)) {
            RateDecision::Wait(delay) => {
                assert!(
                    delay >= Duration::from_millis(1000) && delay <= Duration::from_millis(1200)
                );
            }
            other => panic!("expected a spacing wait, got {other:?}"),
        }
        assert_eq!(
            spacing.decide(&policy, start + Duration::from_millis(1200)),
            RateDecision::Ready
        );

        let mut window = RateState::default();
        for index in 0..12 {
            let now = start + Duration::from_millis(1200 * index);
            assert_eq!(window.decide(&policy, now), RateDecision::Ready, "{index}");
        }
        match window.decide(&policy, start + Duration::from_millis(1200 * 12)) {
            RateDecision::Wait(delay) => assert!(delay > Duration::from_secs(40), "{delay:?}"),
            other => panic!("expected a window wait, got {other:?}"),
        }
        assert_eq!(
            window.decide(&policy, start + Duration::from_secs(60)),
            RateDecision::Ready
        );

        let mut cooling = RateState::default();
        let now = start;
        cooling.trip(now, Duration::from_secs(60));
        assert!(matches!(
            cooling.decide(&policy, now),
            RateDecision::Cooldown(_)
        ));
        assert!(matches!(cooling, RateState::Cooldown { .. }));
    }

    #[test]
    fn rate_state_cooldown_extends_and_returns_to_a_fresh_window() {
        let policy = RatePolicy::default();
        let now = Instant::now();
        let mut state = RateState::default();
        assert_eq!(state.decide(&policy, now), RateDecision::Ready);
        assert!(matches!(state, RateState::Active { .. }));

        state.trip(now, Duration::from_secs(30));
        assert_eq!(state.cooldown_remaining(now), Some(Duration::from_secs(30)));
        assert!(matches!(
            state.decide(&policy, now + Duration::from_secs(10)),
            RateDecision::Cooldown(remaining) if remaining == Duration::from_secs(20)
        ));

        state.trip(now, Duration::from_secs(10));
        assert_eq!(state.cooldown_remaining(now), Some(Duration::from_secs(30)));
        state.trip(now, Duration::from_secs(45));
        assert_eq!(state.cooldown_remaining(now), Some(Duration::from_secs(45)));

        let resumed = now + Duration::from_secs(45);
        assert_eq!(state.cooldown_remaining(resumed), None);
        assert_eq!(state.decide(&policy, resumed), RateDecision::Ready);
        assert!(matches!(
            state,
            RateState::Active {
                last_start: Some(start),
                starts,
            } if start == resumed && starts.len() == 1
        ));
    }

    #[tokio::test]
    async fn http_429_opens_a_cooldown_and_does_not_retry() {
        let mcp = spawn_test_mcp(|_| async {
            TestReply::status(429, vec![("Retry-After".into(), "120".into())])
        })
        .await;
        let provider = OpggMcpProvider::for_tests(ahri(), mcp.url);
        let error = provider
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 8)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("429"), "{error}");
        let started = Instant::now();
        let again = provider
            .fetch_builds(103, Role::Mid, QueueType::RankedSolo, None, 8)
            .await
            .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "cooldown should fail without another upstream call"
        );
        assert!(
            again.to_string().to_ascii_lowercase().contains("cooldown"),
            "{again}"
        );
        assert_eq!(mcp.hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn tft_and_live_and_search_do_not_hit_opgg() {
        let provider = OpggMcpProvider::for_tests(ahri(), "http://127.0.0.1:9/mcp".into());
        let tft = provider
            .fetch_profile(&RiotId::new("Hide on bush", "KR1", Region::Kr), GameId::Tft)
            .await
            .unwrap_err()
            .to_string();
        assert!(tft.contains("TFT"), "{tft}");
        assert!(tft.to_ascii_lowercase().contains("riot api key"), "{tft}");
        assert!(
            provider
                .fetch_live_scouting(&RiotId::new("Hide on bush", "KR1", Region::Kr))
                .await
                .unwrap()
                .is_none()
        );
        let found = provider
            .search_suggestions("Hide on bush#KR1", Region::Kr)
            .await
            .unwrap();
        assert_eq!(found[0].tag_line, "KR1");
        assert!(
            provider
                .search_suggestions("not a riot id", Region::Kr)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn parses_live_lane_meta_and_named_matchup_intel() {
        let lanes = super::map_lane_meta(
            &parse_opgg_compact_text(
                r#"LolListLaneMetaChampions(Data(Positions([Mid("Twisted Fate",false,2874,1503,0.52,0.1,0.9,0.06,2.68,1,1),Top("Darius",false,1000,520,0.52,0.08,0.7,0.2,2.1,2,4)])))"#,
            )
            .unwrap(),
            &catalog(),
            "15.24.1",
        )
        .unwrap();
        let twisted = lanes.lookup(4, Role::Mid).unwrap();
        assert_eq!(twisted.champion_name, "Twisted Fate");
        assert!((twisted.win_rate - 0.52).abs() < 1e-6);
        assert_eq!(twisted.play, 2874);
        assert_eq!(twisted.wins, 1503);
        assert!((twisted.ban_rate - 0.06).abs() < 1e-6);
        assert_eq!(twisted.tier, 1);
        assert_eq!(twisted.rank, 1);
        assert!(!twisted.is_rip);
        assert!(
            lanes.lookup(122, Role::Top).is_none(),
            "unknown names are skipped"
        );

        let named = super::map_lane_meta(
            &parse_opgg_compact_text(
                r#"class LolListLaneMetaChampions: data
class Data: positions
class Positions: top,jungle,mid,adc,support
class Lane: champion,is_rip,play,win,win_rate,pick_rate,role_rate,ban_rate,kda,tier,rank
LolListLaneMetaChampions(Data(Positions([],[Lane("Lee Sin",false,5000,2500,0.5,0.12,0.95,0.2,3.1,2,1)],[Lane("Ahri",false,4000,2080,0.52,0.09,0.8,0.11,2.9,1,2)],[],[])))"#,
            )
            .unwrap(),
            &catalog(),
            "15.24.1",
        )
        .unwrap();
        assert_eq!(named.lookup(64, Role::Jungle).unwrap().play, 5000);
        assert_eq!(named.lookup(103, Role::Mid).unwrap().champion_name, "Ahri");

        let intel = super::map_matchup_intel(
            &parse_opgg_compact_text(
                r#"class LolGetChampionAnalysis: champion,position,data
class Data: damage_type,weak_counters,strong_counters,synergies
class Counter: champion_id,champion_name,counter_win_rate,my_win_rate,play,win,win_rate
class Synergies: adc,jungle,mid,support
class Synergy: champion_id,champion_name,play,position,score,score_rank,synergy_champion_id,synergy_champion_name,synergy_position,win,win_rate
LolGetChampionAnalysis("AHRI","MID",Data("AP",[Counter(64,"Lee Sin",0.56,0.44,800,448,0.56)],[Counter(21,"Miss Fortune",0.47,0.53,300,141,0.47)],Synergies([Synergy(103,"Ahri",900,"MID",40,1,21,"Miss Fortune","ADC",477,0.53)],[],[],[])))"#,
            )
            .unwrap(),
            103,
            Role::Mid,
            &catalog(),
        )
        .unwrap();
        assert_eq!(intel.damage_type, yumyum_core::DamageType::Ap);
        assert_eq!(intel.weak_counters[0].champion_id, 64);
        assert!((intel.weak_counters[0].counter_win_rate - 0.56).abs() < 1e-6);
        assert_eq!(intel.strong_counters[0].champion_name, "Miss Fortune");
        assert_eq!(intel.synergies[0].champion_id, 21);
        assert_eq!(intel.synergies[0].position, Role::Adc);
        assert!((intel.synergies[0].win_rate - 0.53).abs() < 1e-6);
    }
}
