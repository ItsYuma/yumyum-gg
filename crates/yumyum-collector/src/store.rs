//! SQLite checkpoint for a resumable collection run.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use yumyum_core::Role;

use crate::parse::DraftRow;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS seen_matches (
    match_id TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS seeded_puuids (
    puuid TEXT PRIMARY KEY,
    region TEXT NOT NULL,
    expanded INTEGER NOT NULL DEFAULT 0
);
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
        Ok(Self { conn })
    }

    pub fn collected_matches(&self) -> Result<u32> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(DISTINCT match_id) FROM match_rows",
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

    pub fn enqueue_puuid(&self, puuid: &str, region: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO seeded_puuids (puuid, region, expanded)
                 VALUES (?1, ?2, 0)",
                params![puuid, region],
            )
            .context("enqueue puuid")?;
        Ok(())
    }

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
}
