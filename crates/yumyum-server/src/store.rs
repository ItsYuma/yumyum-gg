//! SQLite archive. Workers never run queries on the Tokio reactor.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use async_trait::async_trait;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use yumyum_core::{QueueType, RankedEntry};

use crate::cache::CacheEntry;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS match_archive (
    match_id TEXT PRIMARY KEY,
    region TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_gzip BLOB NOT NULL,
    context_json TEXT NOT NULL,
    etag TEXT NOT NULL,
    stored_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS cached_profiles (
    cache_key TEXT PRIMARY KEY,
    payload_gzip BLOB NOT NULL,
    etag TEXT NOT NULL,
    cache_control TEXT NOT NULL,
    status INTEGER NOT NULL,
    stored_at_ms INTEGER NOT NULL,
    fresh_ms INTEGER NOT NULL,
    swr_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS player_directory (
    region TEXT NOT NULL,
    game_name TEXT NOT NULL,
    tag_line TEXT NOT NULL,
    puuid TEXT NOT NULL,
    game_name_lower TEXT NOT NULL,
    tag_line_lower TEXT NOT NULL,
    search_key TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (region, game_name_lower, tag_line_lower)
);
CREATE INDEX IF NOT EXISTS player_directory_prefix
    ON player_directory (region, game_name_lower);
CREATE INDEX IF NOT EXISTS player_directory_search
    ON player_directory (region, search_key);
CREATE INDEX IF NOT EXISTS player_directory_puuid
    ON player_directory (puuid);
CREATE TABLE IF NOT EXISTS player_ranks (
    puuid TEXT NOT NULL,
    region TEXT NOT NULL,
    queue_id INTEGER NOT NULL,
    tier TEXT NOT NULL,
    division TEXT NOT NULL,
    lp INTEGER NOT NULL,
    wins INTEGER NOT NULL,
    losses INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (puuid, queue_id)
);
";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerContext {
    pub puuid: String,
    pub vision_score: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchContext {
    pub queue: QueueType,
    pub duration_secs: u32,
    pub creation_epoch_ms: i64,
    pub version: String,
    pub is_remake: bool,
    pub players: Vec<PlayerContext>,
}

#[derive(Debug, Clone)]
pub struct ArchivedMatch {
    pub region: String,
    pub kind: String,
    pub body: Vec<u8>,
    pub context_json: String,
    pub etag: String,
}

#[derive(Debug, Clone)]
pub struct NewArchive {
    pub match_id: String,
    pub region: String,
    pub kind: String,
    pub body: Vec<u8>,
    pub context_json: String,
    pub etag: String,
}

#[derive(Debug, Clone)]
pub struct DirectoryPlayer {
    pub region: String,
    pub game_name: String,
    pub tag_line: String,
    pub puuid: String,
}

#[async_trait]
pub trait ServerStore: Send + Sync {
    async fn get_archived_match(&self, match_id: &str) -> Result<Option<ArchivedMatch>>;
    async fn put_archived_match(&self, archived: NewArchive) -> Result<()>;
    async fn get_cached_profile(&self, key: &str) -> Result<Option<Arc<CacheEntry>>>;
    async fn put_cached_profile(&self, key: &str, entry: &CacheEntry) -> Result<()>;
    async fn upsert_directory(&self, players: &[DirectoryPlayer]) -> Result<()>;
    async fn find_directory(
        &self,
        region: &str,
        game_name: &str,
        tag_line: &str,
    ) -> Result<Option<DirectoryPlayer>>;
    async fn search_directory(
        &self,
        region: Option<&str>,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<DirectoryPlayer>>;
    async fn put_ranks(&self, puuid: &str, region: &str, ranks: &[RankedEntry]) -> Result<()>;
    async fn get_ranks(&self, puuid: &str) -> Result<Vec<RankedEntry>>;
}

pub struct SqliteStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Arc<Self>> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        let conn =
            Connection::open(path).with_context(|| format!("open sqlite {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Arc::new(Self {
            conn: Arc::new(Mutex::new(conn)),
        }))
    }

    async fn with_conn<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let guard = conn.lock().unwrap_or_else(|err| err.into_inner());
            job(&guard)
        })
        .await
        .context("sqlite worker stopped")?
    }
}

#[async_trait]
impl ServerStore for SqliteStore {
    async fn get_archived_match(&self, match_id: &str) -> Result<Option<ArchivedMatch>> {
        let match_id = match_id.to_string();
        self.with_conn(move |conn| {
            let row = conn
                .query_row(
                    "SELECT region, kind, payload_gzip, context_json, etag
                     FROM match_archive WHERE match_id = ?1",
                    params![match_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, Vec<u8>>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, String>(4)?,
                        ))
                    },
                )
                .optional()?;
            let Some((region, kind, gzip, context_json, etag)) = row else {
                return Ok(None);
            };
            let body = gzip_decode(&gzip)?;
            Ok(Some(ArchivedMatch {
                region,
                kind,
                body,
                context_json,
                etag,
            }))
        })
        .await
    }

    async fn put_archived_match(&self, archived: NewArchive) -> Result<()> {
        self.with_conn(move |conn| {
            let gzip = gzip_encode(&archived.body)?;
            let stored_at = unix_secs();
            conn.execute(
                "INSERT INTO match_archive
                    (match_id, region, kind, payload_gzip, context_json, etag, stored_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(match_id) DO UPDATE SET
                    region = excluded.region,
                    kind = excluded.kind,
                    payload_gzip = excluded.payload_gzip,
                    context_json = excluded.context_json,
                    etag = excluded.etag,
                    stored_at = excluded.stored_at",
                params![
                    archived.match_id,
                    archived.region,
                    archived.kind,
                    gzip,
                    archived.context_json,
                    archived.etag,
                    stored_at
                ],
            )?;
            Ok(())
        })
        .await
    }

    async fn get_cached_profile(&self, key: &str) -> Result<Option<Arc<CacheEntry>>> {
        let key = key.to_string();
        self.with_conn(move |conn| {
            let row = conn
                .query_row(
                    "SELECT payload_gzip, cache_control, status, stored_at_ms, fresh_ms, swr_ms
                     FROM cached_profiles WHERE cache_key = ?1",
                    params![key],
                    |row| {
                        Ok((
                            row.get::<_, Vec<u8>>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, i64>(4)?,
                            row.get::<_, i64>(5)?,
                        ))
                    },
                )
                .optional()?;
            let Some((gzip, cache_control, status, stored_at_ms, fresh_ms, swr_ms)) = row else {
                return Ok(None);
            };
            let body = gzip_decode(&gzip)?;
            let entry = restore_profile(
                body,
                &cache_control,
                status as u16,
                stored_at_ms,
                fresh_ms,
                swr_ms,
            );
            if entry.freshness() == crate::cache::Freshness::Expired {
                return Ok(None);
            }
            Ok(Some(entry))
        })
        .await
    }

    async fn put_cached_profile(&self, key: &str, entry: &CacheEntry) -> Result<()> {
        let key = key.to_string();
        let body = entry.body.to_vec();
        let cache_control = entry.cache_control.to_string();
        let status = i64::from(entry.status);
        let fresh_ms = duration_ms(entry.fresh);
        let swr_ms = duration_ms(entry.swr);
        let stored_at_ms = unix_ms().saturating_sub(
            i64::try_from(entry.stored_at.elapsed().as_millis()).unwrap_or(i64::MAX),
        );
        self.with_conn(move |conn| {
            let gzip = gzip_encode(&body)?;
            let etag = crate::cache::etag_for(&body);
            conn.execute(
                "INSERT INTO cached_profiles
                    (cache_key, payload_gzip, etag, cache_control, status, stored_at_ms, fresh_ms, swr_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(cache_key) DO UPDATE SET
                    payload_gzip = excluded.payload_gzip,
                    etag = excluded.etag,
                    cache_control = excluded.cache_control,
                    status = excluded.status,
                    stored_at_ms = excluded.stored_at_ms,
                    fresh_ms = excluded.fresh_ms,
                    swr_ms = excluded.swr_ms",
                params![key, gzip, etag, cache_control, status, stored_at_ms, fresh_ms, swr_ms],
            )?;
            Ok(())
        })
        .await
    }

    async fn upsert_directory(&self, players: &[DirectoryPlayer]) -> Result<()> {
        let players: Vec<DirectoryPlayer> = players
            .iter()
            .filter(|player| !player.game_name.trim().is_empty())
            .cloned()
            .collect();
        if players.is_empty() {
            return Ok(());
        }
        self.with_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let now = unix_secs();
            for player in players {
                let game_name_lower = player.game_name.to_ascii_lowercase();
                let tag_line_lower = player.tag_line.to_ascii_lowercase();
                let search_key = format!("{game_name_lower}#{tag_line_lower}");
                tx.execute(
                    "INSERT INTO player_directory
                        (region, game_name, tag_line, puuid, game_name_lower, tag_line_lower, search_key, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(region, game_name_lower, tag_line_lower) DO UPDATE SET
                        game_name = excluded.game_name,
                        tag_line = excluded.tag_line,
                        puuid = CASE
                            WHEN excluded.puuid = '' THEN player_directory.puuid
                            ELSE excluded.puuid
                        END,
                        search_key = excluded.search_key,
                        updated_at = excluded.updated_at",
                    params![
                        player.region,
                        player.game_name,
                        player.tag_line,
                        player.puuid,
                        game_name_lower,
                        tag_line_lower,
                        search_key,
                        now
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    async fn find_directory(
        &self,
        region: &str,
        game_name: &str,
        tag_line: &str,
    ) -> Result<Option<DirectoryPlayer>> {
        let region = region.to_string();
        let game_name = game_name.to_ascii_lowercase();
        let tag_line = tag_line.to_ascii_lowercase();
        self.with_conn(move |conn| {
            let row = conn
                .query_row(
                    "SELECT region, game_name, tag_line, puuid
                     FROM player_directory
                     WHERE region = ?1 AND game_name_lower = ?2 AND tag_line_lower = ?3",
                    params![region, game_name, tag_line],
                    map_player,
                )
                .optional()?;
            Ok(row)
        })
        .await
    }

    async fn search_directory(
        &self,
        region: Option<&str>,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<DirectoryPlayer>> {
        let prefix = prefix.trim().to_ascii_lowercase();
        if prefix.is_empty() {
            return Ok(Vec::new());
        }
        let like = format!("{}%", like_escape(&prefix));
        let region = region.map(str::to_string);
        let limit = limit.clamp(1, 25) as i64;
        self.with_conn(move |conn| {
            let mut statement = if region.is_some() {
                conn.prepare(
                    "SELECT region, game_name, tag_line, puuid
                     FROM player_directory
                     WHERE region = ?1 AND (
                        game_name_lower LIKE ?2 ESCAPE '\\'
                        OR search_key LIKE ?2 ESCAPE '\\'
                     )
                     ORDER BY game_name_lower, tag_line_lower
                     LIMIT ?3",
                )?
            } else {
                conn.prepare(
                    "SELECT region, game_name, tag_line, puuid
                     FROM player_directory
                     WHERE game_name_lower LIKE ?1 ESCAPE '\\'
                        OR search_key LIKE ?1 ESCAPE '\\'
                     ORDER BY game_name_lower, tag_line_lower
                     LIMIT ?2",
                )?
            };
            let rows = if let Some(region) = region {
                statement
                    .query_map(params![region, like, limit], map_player)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            } else {
                statement
                    .query_map(params![like, limit], map_player)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            Ok(rows)
        })
        .await
    }

    async fn put_ranks(&self, puuid: &str, region: &str, ranks: &[RankedEntry]) -> Result<()> {
        let puuid = puuid.to_string();
        let region = region.to_string();
        let ranks = ranks.to_vec();
        if puuid.is_empty() || ranks.is_empty() {
            return Ok(());
        }
        self.with_conn(move |conn| {
            let now = unix_secs();
            for rank in ranks {
                conn.execute(
                    "INSERT INTO player_ranks
                        (puuid, region, queue_id, tier, division, lp, wins, losses, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(puuid, queue_id) DO UPDATE SET
                        region = excluded.region,
                        tier = excluded.tier,
                        division = excluded.division,
                        lp = excluded.lp,
                        wins = excluded.wins,
                        losses = excluded.losses,
                        updated_at = excluded.updated_at",
                    params![
                        puuid,
                        region,
                        i64::from(rank.queue.queue_id()),
                        rank.tier,
                        rank.division,
                        i64::from(rank.lp),
                        i64::from(rank.wins),
                        i64::from(rank.losses),
                        now
                    ],
                )?;
            }
            Ok(())
        })
        .await
    }

    async fn get_ranks(&self, puuid: &str) -> Result<Vec<RankedEntry>> {
        let puuid = puuid.to_string();
        self.with_conn(move |conn| {
            let mut statement = conn.prepare(
                "SELECT queue_id, tier, division, lp, wins, losses
                 FROM player_ranks WHERE puuid = ?1",
            )?;
            let rows = statement
                .query_map(params![puuid], |row| {
                    Ok(RankedEntry {
                        queue: QueueType::from_queue_id(row.get::<_, i64>(0)? as u32),
                        tier: row.get(1)?,
                        division: row.get(2)?,
                        lp: row.get::<_, i64>(3)? as i32,
                        wins: row.get::<_, i64>(4)? as u32,
                        losses: row.get::<_, i64>(5)? as u32,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }
}

fn map_player(row: &rusqlite::Row<'_>) -> rusqlite::Result<DirectoryPlayer> {
    Ok(DirectoryPlayer {
        region: row.get(0)?,
        game_name: row.get(1)?,
        tag_line: row.get(2)?,
        puuid: row.get(3)?,
    })
}

fn restore_profile(
    body: Vec<u8>,
    cache_control: &str,
    status: u16,
    stored_at_ms: i64,
    fresh_ms: i64,
    swr_ms: i64,
) -> Arc<CacheEntry> {
    let age = unix_ms().saturating_sub(stored_at_ms).max(0) as u64;
    let stored_at = Instant::now()
        .checked_sub(Duration::from_millis(age))
        .unwrap_or_else(Instant::now);
    let mut entry = CacheEntry::new(
        body,
        static_cache_control(cache_control),
        Duration::from_millis(fresh_ms.max(0) as u64),
        Duration::from_millis(swr_ms.max(0) as u64),
        status,
    );
    let inner = Arc::make_mut(&mut entry);
    inner.stored_at = stored_at;
    entry
}

fn static_cache_control(value: &str) -> &'static str {
    if value == crate::cache::CACHE_CONTROL_PROFILE {
        crate::cache::CACHE_CONTROL_PROFILE
    } else if value == crate::cache::CACHE_CONTROL_LIVE {
        crate::cache::CACHE_CONTROL_LIVE
    } else if value == crate::cache::CACHE_CONTROL_MATCH {
        crate::cache::CACHE_CONTROL_MATCH
    } else if value == crate::cache::CACHE_CONTROL_SEARCH {
        crate::cache::CACHE_CONTROL_SEARCH
    } else if value == crate::cache::CACHE_CONTROL_ANALYTICS {
        crate::cache::CACHE_CONTROL_ANALYTICS
    } else {
        crate::cache::CACHE_CONTROL_PROFILE
    }
}

fn gzip_encode(bytes: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

fn gzip_decode(bytes: &[u8]) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut decoder = GzDecoder::new(bytes);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out)?;
    Ok(out)
}

fn like_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn duration_ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

// CacheEntry fields are crate-visible to this module through the struct definition.
// `stored_at` is updated after construction so a restarted process keeps the original age.

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn directory_prefix_search_is_case_insensitive() {
        let path = std::env::temp_dir().join(format!(
            "yumyum-store-{}-{}.db",
            std::process::id(),
            unix_ms()
        ));
        let store = SqliteStore::open(&path).unwrap();
        store
            .upsert_directory(&[DirectoryPlayer {
                region: "euw1".to_string(),
                game_name: "Hide on bush".to_string(),
                tag_line: "KR1".to_string(),
                puuid: "puuid-faker".to_string(),
            }])
            .await
            .unwrap();
        let hits = store
            .search_directory(Some("euw1"), "hId", 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].puuid, "puuid-faker");
        let found = store
            .find_directory("euw1", "hide on bush", "kr1")
            .await
            .unwrap();
        assert_eq!(found.unwrap().tag_line, "KR1");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }
}
