//! SQLite checkpoint for a resumable collection run.
//!
//! Version 1 databases keep `seen_matches`, `seeded_puuids`, `match_rows`, and
//! `collector_meta`. Opening one adds the tier column and the rich-match tables
//! without deleting those rows.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::types::ToSql;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use yumyum_core::Role;

use crate::parse::{DraftRow, RichMatch, RichParticipant};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS seen_matches (
    match_id TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS seeded_puuids (
    puuid TEXT PRIMARY KEY,
    region TEXT NOT NULL,
    expanded INTEGER NOT NULL DEFAULT 0,
    tier TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_seeded_puuids_region_expanded ON seeded_puuids(region, expanded);
CREATE TABLE IF NOT EXISTS match_rows (
    match_id TEXT NOT NULL,
    champion_id INTEGER NOT NULL,
    role TEXT NOT NULL,
    win INTEGER NOT NULL,
    team_id INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_match_rows_match ON match_rows(match_id);
CREATE TABLE IF NOT EXISTS collector_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rich_matches (
    match_id TEXT PRIMARY KEY,
    queue_id INTEGER NOT NULL,
    patch TEXT NOT NULL,
    duration_secs INTEGER NOT NULL,
    avg_tier TEXT NOT NULL,
    has_timeline INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS match_bans (
    match_id TEXT NOT NULL,
    champion_id INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_match_bans_match ON match_bans(match_id);
CREATE TABLE IF NOT EXISTS rich_participants (
    match_id TEXT NOT NULL,
    participant_id INTEGER NOT NULL,
    puuid TEXT NOT NULL,
    champion_id INTEGER NOT NULL,
    champion_name TEXT NOT NULL,
    role TEXT NOT NULL,
    team_id INTEGER NOT NULL,
    win INTEGER NOT NULL,
    kills INTEGER NOT NULL,
    deaths INTEGER NOT NULL,
    assists INTEGER NOT NULL,
    cs INTEGER NOT NULL,
    jungle_cs INTEGER NOT NULL,
    gold_earned INTEGER NOT NULL,
    champ_level INTEGER NOT NULL,
    physical_damage INTEGER NOT NULL,
    magic_damage INTEGER NOT NULL,
    true_damage INTEGER NOT NULL,
    total_damage INTEGER NOT NULL,
    items_json TEXT NOT NULL,
    summoner_spells_json TEXT NOT NULL,
    primary_style_id INTEGER NOT NULL,
    sub_style_id INTEGER NOT NULL,
    perk_ids_json TEXT NOT NULL,
    stat_shards_json TEXT NOT NULL,
    starting_items_json TEXT NOT NULL,
    boots_id INTEGER,
    boots_secs INTEGER,
    completed_items_json TEXT NOT NULL,
    skill_order TEXT NOT NULL,
    skill_priority TEXT NOT NULL,
    gd15 INTEGER,
    csd15 INTEGER,
    xpd15 INTEGER,
    solo_kill_diff15 INTEGER,
    PRIMARY KEY (match_id, participant_id)
);
CREATE INDEX IF NOT EXISTS idx_rich_participants_match ON rich_participants(match_id);
";

pub struct Checkpoint {
    conn: Connection,
}

impl Checkpoint {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            ",
        )
        .context("apply collector pragmas")?;
        conn.execute_batch(SCHEMA)
            .context("create collector tables")?;
        ensure_tier_column(&conn)?;
        Ok(Self { conn })
    }

    pub fn collected_matches(&self) -> Result<u32> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM (
                    SELECT match_id FROM match_rows
                    UNION
                    SELECT match_id FROM rich_matches
                )",
                [],
                |row| row.get(0),
            )
            .context("count collected matches")?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    pub fn has_seen(&self, match_id: &str) -> Result<bool> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM seen_matches WHERE match_id = ?1",
                params![match_id],
                |row| row.get(0),
            )
            .optional()
            .context("read seen match")?;
        Ok(found.is_some())
    }

    pub fn remember_skipped(&self, match_id: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO seen_matches (match_id) VALUES (?1)",
                params![match_id],
            )
            .context("remember skipped match")?;
        Ok(())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn store_match(&self, match_id: &str, rows: &[DraftRow], region: &str) -> Result<()> {
        let tx = self
            .conn
            .unchecked_transaction()
            .context("begin match write")?;
        tx.execute(
            "INSERT OR IGNORE INTO seen_matches (match_id) VALUES (?1)",
            params![match_id],
        )
        .context("insert seen match")?;
        for row in rows {
            tx.execute(
                "INSERT INTO match_rows (match_id, champion_id, role, win, team_id)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    match_id,
                    row.champion_id,
                    row.role.as_ugg_str(),
                    i64::from(row.win),
                    row.team_id
                ],
            )
            .context("insert match row")?;
            if !row.puuid.is_empty() {
                tx.execute(
                    "INSERT OR IGNORE INTO seeded_puuids (puuid, region, expanded)
                     VALUES (?1, ?2, 0)",
                    params![row.puuid, region],
                )
                .context("enqueue discovered puuid")?;
            }
        }
        tx.commit().context("commit match write")?;
        Ok(())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn enqueue_puuid(&self, puuid: &str, region: &str) -> Result<()> {
        self.enqueue_puuid_with_tier(puuid, region, "")
    }

    pub fn enqueue_puuid_with_tier(&self, puuid: &str, region: &str, tier: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO seeded_puuids (puuid, region, expanded, tier)
                 VALUES (?1, ?2, 0, ?3)
                 ON CONFLICT(puuid) DO UPDATE SET
                    tier = CASE
                        WHEN seeded_puuids.tier = '' AND excluded.tier != '' THEN excluded.tier
                        ELSE seeded_puuids.tier
                    END",
                params![puuid, region, tier.trim().to_ascii_uppercase()],
            )
            .context("enqueue puuid")?;
        Ok(())
    }

    pub fn puuid_tier(&self, puuid: &str) -> Result<Option<String>> {
        let tier: Option<String> = self
            .conn
            .query_row(
                "SELECT tier FROM seeded_puuids WHERE puuid = ?1",
                params![puuid],
                |row| row.get(0),
            )
            .optional()
            .context("read puuid tier")?;
        Ok(tier.filter(|tier| !tier.is_empty()))
    }

    #[allow(dead_code)]
    pub fn next_puuid(&self) -> Result<Option<(String, String)>> {
        self.conn
            .query_row(
                "SELECT puuid, region FROM seeded_puuids
                 WHERE expanded = 0
                 ORDER BY rowid
                 LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .context("read next puuid")
    }

    pub fn unexpanded_puuids_for_region(&self, region: &str) -> Result<u32> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM seeded_puuids
                 WHERE region = ?1 AND expanded = 0",
                params![region],
                |row| row.get(0),
            )
            .context("count unexpanded puuids for region")?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    pub fn next_puuid_for_regions(&self, regions: &[String]) -> Result<Option<(String, String)>> {
        if regions.is_empty() {
            return Ok(None);
        }
        let placeholders = vec!["?"; regions.len()].join(", ");
        let sql = format!(
            "SELECT puuid, region FROM seeded_puuids
             WHERE expanded = 0 AND region IN ({placeholders})
             ORDER BY rowid
             LIMIT 1"
        );
        let values: Vec<&dyn ToSql> = regions.iter().map(|region| region as &dyn ToSql).collect();
        self.conn
            .query_row(&sql, params_from_iter(values), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
            .context("read next puuid for regions")
    }

    pub fn mark_expanded(&self, puuid: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE seeded_puuids SET expanded = 1 WHERE puuid = ?1",
                params![puuid],
            )
            .context("mark puuid expanded")?;
        Ok(())
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO collector_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .context("write collector meta")?;
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM collector_meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .context("read collector meta")
    }

    pub fn load_totals(&self) -> Result<crate::aggregate::PairTotals> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT match_id, champion_id, role, win, team_id
                 FROM match_rows
                 ORDER BY match_id",
            )
            .context("prepare match rows")?;
        let mut rows = statement.query([]).context("read match rows")?;
        let mut totals = crate::aggregate::PairTotals::default();
        let mut current_id = String::new();
        let mut batch = Vec::new();
        while let Some(row) = rows.next().context("step match row")? {
            let match_id: String = row.get(0)?;
            let draft = DraftRow {
                champion_id: row.get(1)?,
                role: Role::from_riot_str(&row.get::<_, String>(2)?),
                win: row.get::<_, i64>(3)? != 0,
                team_id: row.get(4)?,
                puuid: String::new(),
            };
            if !current_id.is_empty() && current_id != match_id {
                totals.add_match(&batch);
                batch.clear();
            }
            current_id = match_id;
            batch.push(draft);
        }
        if !batch.is_empty() {
            totals.add_match(&batch);
        }
        Ok(totals)
    }

    pub fn store_rich_match(&self, match_id: &str, game: &RichMatch, region: &str) -> Result<()> {
        let avg_tier = if game.avg_tier.is_empty() {
            self.average_tier(&game.participants)?
        } else {
            game.avg_tier.clone()
        };
        let tx = self
            .conn
            .unchecked_transaction()
            .context("begin rich match write")?;
        tx.execute(
            "INSERT OR IGNORE INTO seen_matches (match_id) VALUES (?1)",
            params![match_id],
        )
        .context("insert seen match")?;
        tx.execute(
            "DELETE FROM match_rows WHERE match_id = ?1",
            params![match_id],
        )
        .context("clear draft rows")?;
        tx.execute(
            "DELETE FROM match_bans WHERE match_id = ?1",
            params![match_id],
        )
        .context("clear bans")?;
        tx.execute(
            "DELETE FROM rich_participants WHERE match_id = ?1",
            params![match_id],
        )
        .context("clear rich participants")?;
        if game.queue_id == 420 {
            for row in game.draft_rows() {
                tx.execute(
                    "INSERT INTO match_rows (match_id, champion_id, role, win, team_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        match_id,
                        row.champion_id,
                        row.role.as_ugg_str(),
                        i64::from(row.win),
                        row.team_id
                    ],
                )
                .context("insert draft row")?;
            }
        }
        for player in &game.participants {
            if player.puuid.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT INTO seeded_puuids (puuid, region, expanded, tier)
                 VALUES (?1, ?2, 0, '')
                 ON CONFLICT(puuid) DO NOTHING",
                params![player.puuid, region],
            )
            .context("enqueue rich puuid")?;
        }
        tx.execute(
            "INSERT INTO rich_matches (match_id, queue_id, patch, duration_secs, avg_tier, has_timeline)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(match_id) DO UPDATE SET
                queue_id = excluded.queue_id,
                patch = excluded.patch,
                duration_secs = excluded.duration_secs,
                avg_tier = excluded.avg_tier,
                has_timeline = excluded.has_timeline",
            params![
                match_id,
                game.queue_id,
                game.patch,
                game.duration_secs,
                avg_tier,
                i64::from(game.has_timeline)
            ],
        )
        .context("insert rich match")?;
        for champion_id in &game.bans {
            tx.execute(
                "INSERT INTO match_bans (match_id, champion_id) VALUES (?1, ?2)",
                params![match_id, champion_id],
            )
            .context("insert ban")?;
        }
        for player in &game.participants {
            insert_participant(&tx, match_id, player)?;
        }
        tx.commit().context("commit rich match")?;
        Ok(())
    }

    pub fn load_rich_matches(&self) -> Result<Vec<RichMatch>> {
        let mut matches = self
            .conn
            .prepare(
                "SELECT match_id, queue_id, patch, duration_secs, avg_tier, has_timeline
                 FROM rich_matches
                 ORDER BY rowid",
            )
            .context("prepare rich matches")?;
        let mut rows = matches.query([]).context("read rich matches")?;
        let mut games: Vec<(String, RichMatch)> = Vec::new();
        let mut index_of: HashMap<String, usize> = HashMap::new();
        while let Some(row) = rows.next().context("step rich match")? {
            let match_id: String = row.get(0)?;
            let game = RichMatch {
                queue_id: row.get::<_, i64>(1)? as u32,
                duration_secs: row.get::<_, i64>(3)? as u32,
                game_version: String::new(),
                patch: row.get(2)?,
                bans: Vec::new(),
                participants: Vec::new(),
                avg_tier: row.get(4)?,
                has_timeline: row.get::<_, i64>(5)? != 0,
            };
            index_of.insert(match_id.clone(), games.len());
            games.push((match_id, game));
        }
        drop(rows);
        drop(matches);

        let mut bans = self
            .conn
            .prepare("SELECT match_id, champion_id FROM match_bans ORDER BY rowid")
            .context("prepare bans")?;
        let mut ban_rows = bans.query([]).context("read bans")?;
        while let Some(row) = ban_rows.next().context("step ban")? {
            let match_id: String = row.get(0)?;
            if let Some(index) = index_of.get(&match_id) {
                games[*index].1.bans.push(row.get::<_, i64>(1)? as u32);
            }
        }
        drop(ban_rows);
        drop(bans);

        let mut players = self
            .conn
            .prepare(
                "SELECT match_id, participant_id, puuid, champion_id, champion_name, role, team_id, win,
                        kills, deaths, assists, cs, jungle_cs, gold_earned, champ_level,
                        physical_damage, magic_damage, true_damage, total_damage,
                        items_json, summoner_spells_json, primary_style_id, sub_style_id,
                        perk_ids_json, stat_shards_json, starting_items_json, boots_id, boots_secs,
                        completed_items_json, skill_order, skill_priority, gd15, csd15, xpd15, solo_kill_diff15
                 FROM rich_participants
                 ORDER BY match_id, participant_id",
            )
            .context("prepare rich participants")?;
        let mut player_rows = players.query([]).context("read rich participants")?;
        while let Some(row) = player_rows.next().context("step rich participant")? {
            let match_id: String = row.get(0)?;
            let Some(index) = index_of.get(&match_id) else {
                continue;
            };
            games[*index].1.participants.push(read_participant(&row)?);
        }
        Ok(games.into_iter().map(|(_, game)| game).collect())
    }

    fn average_tier(&self, players: &[RichParticipant]) -> Result<String> {
        let mut scores = Vec::new();
        for player in players {
            if player.puuid.is_empty() {
                continue;
            }
            let Some(tier) = self.puuid_tier(&player.puuid)? else {
                continue;
            };
            if let Some(score) = tier_score(&tier) {
                scores.push(score);
            }
        }
        if scores.is_empty() {
            return Ok(String::new());
        }
        let mean = scores.iter().map(|score| f32::from(*score)).sum::<f32>() / scores.len() as f32;
        let rounded = mean.round().clamp(0.0, 9.0) as u8;
        Ok(tier_name(rounded).to_string())
    }
}

fn ensure_tier_column(conn: &Connection) -> Result<()> {
    let mut statement = conn
        .prepare("PRAGMA table_info(seeded_puuids)")
        .context("inspect seeded_puuids")?;
    let mut rows = statement.query([]).context("read seeded_puuids columns")?;
    let mut found = false;
    while let Some(row) = rows.next().context("step seeded_puuids column")? {
        let name: String = row.get(1)?;
        if name == "tier" {
            found = true;
            break;
        }
    }
    if !found {
        conn.execute(
            "ALTER TABLE seeded_puuids ADD COLUMN tier TEXT NOT NULL DEFAULT ''",
            [],
        )
        .context("add seeded_puuids.tier")?;
    }
    Ok(())
}

fn insert_participant(
    tx: &Transaction<'_>,
    match_id: &str,
    player: &RichParticipant,
) -> Result<()> {
    let participant_id = i64::from(player.participant_id);
    let champion_id = i64::from(player.champion_id);
    let team_id = i64::from(player.team_id);
    let win = i64::from(player.win);
    let kills = i64::from(player.kills);
    let deaths = i64::from(player.deaths);
    let assists = i64::from(player.assists);
    let cs = i64::from(player.cs);
    let jungle_cs = i64::from(player.jungle_cs);
    let gold_earned = i64::from(player.gold_earned);
    let champ_level = i64::from(player.champ_level);
    let physical = i64::from(player.physical_damage);
    let magic = i64::from(player.magic_damage);
    let true_damage = i64::from(player.true_damage);
    let total_damage = i64::from(player.total_damage);
    let primary = i64::from(player.primary_style_id);
    let sub = i64::from(player.sub_style_id);
    let items_json = serde_json::to_string(&player.items).context("encode items")?;
    let spells_json = serde_json::to_string(&player.summoner_spells).context("encode spells")?;
    let perks_json = serde_json::to_string(&player.perk_ids).context("encode perks")?;
    let shards_json = serde_json::to_string(&player.stat_shards).context("encode shards")?;
    let starting_json = serde_json::to_string(&player.starting_items).context("encode starters")?;
    let completed_json =
        serde_json::to_string(&player.completed_items).context("encode completed items")?;
    let boots_id = player.boots_item_id.map(i64::from);
    let boots_secs = player.boots_secs.map(i64::from);
    let gd15 = player.gd15.map(i64::from);
    let csd15 = player.csd15.map(i64::from);
    let xpd15 = player.xpd15.map(i64::from);
    let solo = player.solo_kill_diff15.map(i64::from);
    let role = player.role.as_ugg_str();
    let params: [&dyn ToSql; 35] = [
        &match_id,
        &participant_id,
        &player.puuid,
        &champion_id,
        &player.champion_name,
        &role,
        &team_id,
        &win,
        &kills,
        &deaths,
        &assists,
        &cs,
        &jungle_cs,
        &gold_earned,
        &champ_level,
        &physical,
        &magic,
        &true_damage,
        &total_damage,
        &items_json,
        &spells_json,
        &primary,
        &sub,
        &perks_json,
        &shards_json,
        &starting_json,
        &boots_id,
        &boots_secs,
        &completed_json,
        &player.skill_order,
        &player.skill_priority,
        &gd15,
        &csd15,
        &xpd15,
        &solo,
    ];
    tx.execute(
        "INSERT INTO rich_participants (
            match_id, participant_id, puuid, champion_id, champion_name, role, team_id, win,
            kills, deaths, assists, cs, jungle_cs, gold_earned, champ_level,
            physical_damage, magic_damage, true_damage, total_damage,
            items_json, summoner_spells_json, primary_style_id, sub_style_id,
            perk_ids_json, stat_shards_json, starting_items_json, boots_id, boots_secs,
            completed_items_json, skill_order, skill_priority, gd15, csd15, xpd15, solo_kill_diff15
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
            ?9, ?10, ?11, ?12, ?13, ?14, ?15,
            ?16, ?17, ?18, ?19,
            ?20, ?21, ?22, ?23,
            ?24, ?25, ?26, ?27, ?28,
            ?29, ?30, ?31, ?32, ?33, ?34, ?35
        )",
        params_from_iter(params),
    )
    .context("insert rich participant")?;
    Ok(())
}

fn read_participant(row: &rusqlite::Row<'_>) -> Result<RichParticipant> {
    let spells = decode_vec_u32(row.get(20)?)?;
    let mut summoner_spells = [0; 2];
    for (index, spell) in spells.into_iter().take(2).enumerate() {
        summoner_spells[index] = spell;
    }
    Ok(RichParticipant {
        participant_id: row.get::<_, i64>(1)? as u8,
        puuid: row.get(2)?,
        champion_id: row.get::<_, i64>(3)? as u32,
        champion_name: row.get(4)?,
        role: Role::from_riot_str(&row.get::<_, String>(5)?),
        team_id: row.get::<_, i64>(6)? as u32,
        win: row.get::<_, i64>(7)? != 0,
        kills: row.get::<_, i64>(8)? as u32,
        deaths: row.get::<_, i64>(9)? as u32,
        assists: row.get::<_, i64>(10)? as u32,
        cs: row.get::<_, i64>(11)? as u32,
        jungle_cs: row.get::<_, i64>(12)? as u32,
        gold_earned: row.get::<_, i64>(13)? as u32,
        champ_level: row.get::<_, i64>(14)? as u32,
        physical_damage: row.get::<_, i64>(15)? as u32,
        magic_damage: row.get::<_, i64>(16)? as u32,
        true_damage: row.get::<_, i64>(17)? as u32,
        total_damage: row.get::<_, i64>(18)? as u32,
        items: decode_items(row.get(19)?)?,
        summoner_spells,
        primary_style_id: row.get::<_, i64>(21)? as u32,
        sub_style_id: row.get::<_, i64>(22)? as u32,
        perk_ids: decode_vec_u32(row.get(23)?)?,
        stat_shards: decode_vec_u32(row.get(24)?)?,
        starting_items: decode_vec_u32(row.get(25)?)?,
        boots_item_id: row.get::<_, Option<i64>>(26)?.map(|value| value as u32),
        boots_secs: row.get::<_, Option<i64>>(27)?.map(|value| value as u32),
        completed_items: decode_completed(row.get(28)?)?,
        skill_order: row.get(29)?,
        skill_priority: row.get(30)?,
        gd15: row.get::<_, Option<i64>>(31)?.map(|value| value as i32),
        csd15: row.get::<_, Option<i64>>(32)?.map(|value| value as i32),
        xpd15: row.get::<_, Option<i64>>(33)?.map(|value| value as i32),
        solo_kill_diff15: row.get::<_, Option<i64>>(34)?.map(|value| value as i32),
    })
}

fn decode_vec_u32(raw: String) -> Result<Vec<u32>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&raw).context("decode id list")
}

fn decode_items(raw: String) -> Result<[u32; 6]> {
    let values = decode_vec_u32(raw)?;
    let mut items = [0; 6];
    for (index, id) in values.into_iter().take(6).enumerate() {
        items[index] = id;
    }
    Ok(items)
}

fn decode_completed(raw: String) -> Result<Vec<(u32, u32)>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&raw).context("decode completed items")
}

fn tier_score(tier: &str) -> Option<u8> {
    let token = tier.trim().split_whitespace().next()?.to_ascii_uppercase();
    Some(match token.as_str() {
        "IRON" => 0,
        "BRONZE" => 1,
        "SILVER" => 2,
        "GOLD" => 3,
        "PLATINUM" => 4,
        "EMERALD" => 5,
        "DIAMOND" => 6,
        "MASTER" => 7,
        "GRANDMASTER" => 8,
        "CHALLENGER" => 9,
        _ => return None,
    })
}

fn tier_name(score: u8) -> &'static str {
    match score {
        0 => "IRON",
        1 => "BRONZE",
        2 => "SILVER",
        3 => "GOLD",
        4 => "PLATINUM",
        5 => "EMERALD",
        6 => "DIAMOND",
        7 => "MASTER",
        8 => "GRANDMASTER",
        _ => "CHALLENGER",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::RichParticipant;
    use std::path::PathBuf;

    fn temp_db(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yumyum-collector-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("state.db")
    }

    fn sample_player() -> RichParticipant {
        RichParticipant {
            participant_id: 1,
            puuid: "seed-1".into(),
            champion_id: 103,
            champion_name: "Ahri".into(),
            role: Role::Mid,
            team_id: 100,
            win: true,
            kills: 7,
            deaths: 2,
            assists: 5,
            cs: 188,
            jungle_cs: 4,
            gold_earned: 12_400,
            champ_level: 16,
            physical_damage: 2_000,
            magic_damage: 18_000,
            true_damage: 500,
            total_damage: 20_500,
            items: [1056, 3089, 3135, 3157, 3020, 0],
            summoner_spells: [4, 14],
            primary_style_id: 8200,
            sub_style_id: 8300,
            perk_ids: vec![8214, 8226, 8210, 8236, 8345, 8347],
            stat_shards: vec![5008, 5008, 5001],
            starting_items: vec![1056, 2003, 2003],
            boots_item_id: Some(3020),
            boots_secs: Some(420),
            completed_items: vec![(3089, 700), (3135, 980), (3157, 1_200)],
            skill_order: "QWE".into(),
            skill_priority: "QWE".into(),
            gd15: Some(0),
            csd15: Some(-4),
            xpd15: Some(120),
            solo_kill_diff15: Some(1),
        }
    }

    #[test]
    fn v1_checkpoint_migrates_without_dropping_rows() {
        let path = temp_db("migrate");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "
                CREATE TABLE seen_matches (match_id TEXT PRIMARY KEY);
                CREATE TABLE seeded_puuids (
                    puuid TEXT PRIMARY KEY,
                    region TEXT NOT NULL,
                    expanded INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE match_rows (
                    match_id TEXT NOT NULL,
                    champion_id INTEGER NOT NULL,
                    role TEXT NOT NULL,
                    win INTEGER NOT NULL,
                    team_id INTEGER NOT NULL
                );
                CREATE TABLE collector_meta (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );
                INSERT INTO seen_matches (match_id) VALUES ('EUW1_OLD');
                INSERT INTO seeded_puuids (puuid, region, expanded) VALUES ('old-player', 'euw1', 1);
                INSERT INTO match_rows (match_id, champion_id, role, win, team_id) VALUES
                    ('EUW1_OLD', 1, 'top', 1, 100),
                    ('EUW1_OLD', 2, 'jungle', 1, 100),
                    ('EUW1_OLD', 3, 'mid', 1, 100),
                    ('EUW1_OLD', 4, 'adc', 1, 100),
                    ('EUW1_OLD', 5, 'support', 1, 100),
                    ('EUW1_OLD', 6, 'top', 0, 200),
                    ('EUW1_OLD', 7, 'jungle', 0, 200),
                    ('EUW1_OLD', 8, 'mid', 0, 200),
                    ('EUW1_OLD', 9, 'adc', 0, 200),
                    ('EUW1_OLD', 10, 'support', 0, 200);
                INSERT INTO collector_meta (key, value) VALUES ('patch', '15.24');
                ",
            )
            .unwrap();
        }
        let db = Checkpoint::open(&path).unwrap();
        assert!(db.has_seen("EUW1_OLD").unwrap());
        assert_eq!(db.meta("patch").unwrap().as_deref(), Some("15.24"));
        assert_eq!(db.collected_matches().unwrap(), 1);
        let totals = db.load_totals().unwrap();
        assert_eq!(totals.to_matrix("15.24", &[], 1, 1).matches_analyzed, 1);
        db.enqueue_puuid_with_tier("old-player", "euw1", "DIAMOND")
            .unwrap();
        assert_eq!(
            db.puuid_tier("old-player").unwrap().as_deref(),
            Some("DIAMOND")
        );
        db.enqueue_puuid("walk-on", "euw1").unwrap();
        assert!(db.puuid_tier("walk-on").unwrap().is_none());
        db.store_match(
            "EUW1_STORE",
            &[crate::parse::DraftRow {
                champion_id: 42,
                role: Role::Mid,
                win: true,
                team_id: 100,
                puuid: "from-store".into(),
            }],
            "euw1",
        )
        .unwrap();
        assert!(db.has_seen("EUW1_STORE").unwrap());
        assert_eq!(db.collected_matches().unwrap(), 2);
    }

    #[test]
    fn rich_match_round_trips_and_keeps_the_draft_rows() {
        let path = temp_db("rich");
        let db = Checkpoint::open(&path).unwrap();
        db.enqueue_puuid_with_tier("seed-1", "euw1", "DIAMOND")
            .unwrap();
        let mut participants = vec![sample_player()];
        for id in 2..=10 {
            participants.push(RichParticipant {
                participant_id: id,
                champion_id: 200 + u32::from(id),
                role: Role::Top,
                team_id: if id <= 5 { 100 } else { 200 },
                win: id <= 5,
                ..RichParticipant::default()
            });
        }
        let game = RichMatch {
            queue_id: 420,
            duration_secs: 1_812,
            game_version: "15.24.1".into(),
            patch: "15.24".into(),
            bans: vec![122, 64],
            participants,
            avg_tier: String::new(),
            has_timeline: true,
        };
        db.store_rich_match("EUW1_9", &game, "euw1").unwrap();
        let loaded = db.load_rich_matches().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].queue_id, 420);
        assert_eq!(loaded[0].patch, "15.24");
        assert_eq!(loaded[0].bans, vec![122, 64]);
        assert_eq!(loaded[0].avg_tier, "DIAMOND");
        assert!(loaded[0].has_timeline);
        assert_eq!(loaded[0].participants.len(), 10);
        let player = loaded[0]
            .participants
            .iter()
            .find(|player| player.participant_id == 1)
            .unwrap();
        assert_eq!(player.champion_name, "Ahri");
        assert_eq!(player.role, Role::Mid);
        assert_eq!(player.magic_damage, 18_000);
        assert_eq!(player.perk_ids, vec![8214, 8226, 8210, 8236, 8345, 8347]);
        assert_eq!(player.starting_items, vec![1056, 2003, 2003]);
        assert_eq!(player.boots_item_id, Some(3020));
        assert_eq!(
            player.completed_items,
            vec![(3089, 700), (3135, 980), (3157, 1_200)]
        );
        assert_eq!(player.gd15, Some(0));
        assert_eq!(player.csd15, Some(-4));
        assert_eq!(player.solo_kill_diff15, Some(1));
        let matrix = db.load_totals().unwrap().to_matrix("15.24", &[], 1, 1);
        assert_eq!(matrix.matches_analyzed, 1);
        assert!(matrix.champions.iter().any(|row| row.champion_id == 103));
    }
}
