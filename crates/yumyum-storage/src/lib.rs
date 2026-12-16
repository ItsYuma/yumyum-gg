//! Ultra-low-RAM embedded SQLite storage for YumYum.gg.
//!
//! Every player-scoped table is partitioned by [`GameId`] (`lol` / `tft`) so League
//! and Teamfight Tactics never share profiles, LP history, or recent searches.
//! The SQLite page cache is capped at about 2 MB and memory mapping is off, so the
//! database does not inflate the app's RSS.

#![forbid(unsafe_code)]

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use yumyum_core::{
    AppConfig, ChampionBuild, ChampionMatchupIntel, DraftMetaTable, GameId, LpSnapshot,
    PlayerProfile, Region, RiotId, compute_lp_delta,
};

const SCHEMA_VERSION: i64 = 6;
const MAX_CACHED_MATCHES: i64 = 2_500;
const MAX_RECENT_SEARCHES_PER_GAME: i64 = 8;

/// Shared, cloneable handle to the YumYum.gg database.
///
/// Clones share one connection behind a mutex, so async tasks and GPUI can use
/// the same [`Storage`] without opening extra SQLite connections.
#[derive(Clone)]
pub struct Storage {
    conn: Arc<Mutex<Connection>>,
}

impl Storage {
    /// Opens `yumyum.db` in the per-user local data directory.
    ///
    /// Resolves the directory with `ProjectDirs::from("gg", "yumyum", "YumYumGG")`
    /// and creates it when missing.
    pub fn open_default() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("gg", "yumyum", "YumYumGG")
            .context("unable to resolve the YumYum.gg data directory")?;
        let dir = dirs.data_local_dir();
        std::fs::create_dir_all(dir)
            .with_context(|| format!("create data directory {}", dir.display()))?;
        let path = dir.join("yumyum.db");
        tracing::info!(path = %path.display(), "opening default yumyum-storage database");
        Self::open_path(path)
    }

    /// Opens (and creates) a database file at `path`, including parent directories.
    pub fn open_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create directory {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("open sqlite database {}", path.display()))?;
        tracing::debug!(path = %path.display(), "opened yumyum-storage database");
        Self::from_connection(conn)
    }

    /// Opens a private in-memory database. Used by unit tests and throwaway sessions.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("open in-memory sqlite database")?;
        Self::from_connection(conn)
    }

    fn from_connection(mut conn: Connection) -> Result<Self> {
        apply_pragmas(&conn)?;
        apply_migrations(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|err| anyhow::anyhow!("storage mutex poisoned: {err}"))
    }

    /// Loads the singleton app config, or [`AppConfig::default`] when none is stored.
    pub fn load_config(&self) -> Result<AppConfig> {
        let json = {
            let conn = self.lock()?;
            conn.query_row("SELECT json FROM app_config WHERE id = 1", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .context("read app config")?
        };
        match json {
            Some(json) => serde_json::from_str(&json).context("decode app config"),
            None => Ok(AppConfig::default()),
        }
    }

    /// Inserts or replaces the singleton app config.
    pub fn save_config(&self, cfg: &AppConfig) -> Result<()> {
        let json = serde_json::to_string(cfg).context("encode app config")?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO app_config (id, json, updated_at) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                json = excluded.json,
                updated_at = excluded.updated_at",
            params![json, unix_secs()],
        )
        .context("save app config")?;
        Ok(())
    }

    /// Returns a cached profile when it is younger than `max_age_secs`.
    ///
    /// Freshness is measured from [`PlayerProfile::updated_at_epoch`] (unix seconds).
    /// `riot_key` is the lowercased `name#tag`. An unknown player, a different
    /// [`GameId`], or a stale row yields `Ok(None)`.
    pub fn get_cached_profile(
        &self,
        game: GameId,
        riot_id: &RiotId,
        max_age_secs: i64,
    ) -> Result<Option<PlayerProfile>> {
        let Some((json, updated_at)) = self.read_profile_row(game, riot_id)? else {
            return Ok(None);
        };
        if cache_is_stale(updated_at, unix_secs(), max_age_secs) {
            return Ok(None);
        }
        decode_profile(&json).map(Some)
    }

    /// Returns a cached profile regardless of age.
    ///
    /// Used when OP.GG or Riot is rate-limited or unavailable and a previous
    /// snapshot is better than an empty profile.
    pub fn get_cached_profile_stale(
        &self,
        game: GameId,
        riot_id: &RiotId,
    ) -> Result<Option<PlayerProfile>> {
        let Some((json, _)) = self.read_profile_row(game, riot_id)? else {
            return Ok(None);
        };
        decode_profile(&json).map(Some)
    }

    fn read_profile_row(&self, game: GameId, riot_id: &RiotId) -> Result<Option<(String, i64)>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT json, updated_at
             FROM cached_profiles
             WHERE game_id = ?1 AND region = ?2 AND riot_key = ?3",
            params![
                game.as_str(),
                riot_id.region.platform_id(),
                riot_cache_key(riot_id)
            ],
            |row| {
                let json: String = row.get(0)?;
                let updated_at: i64 = row.get(1)?;
                Ok((json, updated_at))
            },
        )
        .optional()
        .context("read cached profile")
    }

    /// Inserts or replaces a profile, keyed by game, region, and lowercased Riot ID.
    pub fn upsert_profile(&self, profile: &PlayerProfile) -> Result<()> {
        let json = serde_json::to_string(profile).context("encode player profile")?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO cached_profiles (game_id, region, riot_key, json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(game_id, region, riot_key) DO UPDATE SET
                json = excluded.json,
                updated_at = excluded.updated_at",
            params![
                profile.game_id.as_str(),
                profile.riot_id.region.platform_id(),
                riot_cache_key(&profile.riot_id),
                json,
                profile.updated_at_epoch,
            ],
        )
        .context("upsert cached profile")?;
        Ok(())
    }

    /// Returns cached builds when the patch matches and the row is younger than `max_age_secs`.
    ///
    /// A different Data Dragon patch is a miss so a new patch refetches from OP.GG.
    /// An unknown key yields `Ok(None)`.
    pub fn get_cached_builds(
        &self,
        cache_key: &str,
        expected_patch: Option<&str>,
        max_age_secs: i64,
    ) -> Result<Option<Vec<ChampionBuild>>> {
        let Some((patch, json, updated_at)) = self.read_build_row(cache_key)? else {
            return Ok(None);
        };
        if expected_patch.is_some_and(|expected| expected != patch) {
            return Ok(None);
        }
        if cache_is_stale(updated_at, unix_secs(), max_age_secs) {
            return Ok(None);
        }
        decode_builds(&json).map(Some)
    }

    /// Returns cached builds regardless of age or patch.
    ///
    /// Used when OP.GG answers 429 or 5xx and the last good build is still useful.
    pub fn get_cached_builds_stale(&self, cache_key: &str) -> Result<Option<Vec<ChampionBuild>>> {
        let Some((_, json, _)) = self.read_build_row(cache_key)? else {
            return Ok(None);
        };
        decode_builds(&json).map(Some)
    }

    /// Inserts or replaces the build list for `cache_key`.
    pub fn upsert_builds(
        &self,
        cache_key: &str,
        patch: &str,
        builds: &[ChampionBuild],
    ) -> Result<()> {
        let json = serde_json::to_string(builds).context("encode cached builds")?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO cached_builds (cache_key, patch, json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(cache_key) DO UPDATE SET
                patch = excluded.patch,
                json = excluded.json,
                updated_at = excluded.updated_at",
            params![cache_key, patch, json, unix_secs()],
        )
        .context("upsert cached builds")?;
        Ok(())
    }

    /// Fresh OP.GG lane meta for `patch`, younger than `max_age_secs`.
    pub fn get_draft_meta(&self, patch: &str, max_age_secs: i64) -> Result<Option<DraftMetaTable>> {
        let Some((json, updated_at)) = self.read_draft_meta_row(patch)? else {
            return Ok(None);
        };
        if cache_is_stale(updated_at, unix_secs(), max_age_secs) {
            return Ok(None);
        }
        decode_draft_meta(&json).map(Some)
    }

    /// Last stored lane meta for `patch`, including expired rows.
    pub fn get_draft_meta_stale(&self, patch: &str) -> Result<Option<DraftMetaTable>> {
        let Some((json, _)) = self.read_draft_meta_row(patch)? else {
            return Ok(None);
        };
        decode_draft_meta(&json).map(Some)
    }

    /// Newest lane meta of any patch. Used when the live patch is offline.
    pub fn get_latest_draft_meta(&self) -> Result<Option<DraftMetaTable>> {
        let conn = self.lock()?;
        let json = conn
            .query_row(
                "SELECT json FROM draft_meta_cache ORDER BY updated_at DESC LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .context("read latest draft meta")?;
        match json {
            Some(json) => decode_draft_meta(&json).map(Some),
            None => Ok(None),
        }
    }

    /// Up to `limit` cached lane tables, oldest patch first.
    ///
    /// The query reads the newest rows. Each stored JSON value is decoded, then
    /// the `Vec` is reversed so index 0 is the oldest table in the window.
    pub fn list_recent_draft_meta(&self, limit: usize) -> Result<Vec<DraftMetaTable>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT json FROM draft_meta_cache ORDER BY updated_at DESC LIMIT ?1")
            .context("prepare recent draft meta query")?;
        let rows = stmt
            .query_map(params![i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                row.get::<_, String>(0)
            })
            .context("read recent draft meta")?;
        let mut newest_first = Vec::new();
        for row in rows {
            let json = row.context("read draft meta json")?;
            newest_first.push(decode_draft_meta(&json)?);
        }
        newest_first.reverse();
        Ok(newest_first)
    }

    /// Inserts or replaces the lane meta table for its patch.
    pub fn upsert_draft_meta(&self, table: &DraftMetaTable) -> Result<()> {
        let json = serde_json::to_string(table).context("encode draft meta")?;
        let updated_at = if table.updated_at_epoch > 0 {
            table.updated_at_epoch
        } else {
            unix_secs()
        };
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO draft_meta_cache (patch, json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(patch) DO UPDATE SET
                json = excluded.json,
                updated_at = excluded.updated_at",
            params![table.patch, json, updated_at],
        )
        .context("upsert draft meta")?;
        Ok(())
    }

    /// Fresh counter and synergy intel for one champion, younger than `max_age_secs`.
    ///
    /// The row is keyed by `(cache_key, patch)`. A different patch is a miss so a
    /// new Data Dragon patch refetches instead of reusing the previous table.
    pub fn get_draft_matchup(
        &self,
        cache_key: &str,
        patch: &str,
        max_age_secs: i64,
    ) -> Result<Option<ChampionMatchupIntel>> {
        let Some((json, updated_at)) = self.read_draft_matchup_row(cache_key, patch)? else {
            return Ok(None);
        };
        if cache_is_stale(updated_at, unix_secs(), max_age_secs) {
            return Ok(None);
        }
        decode_draft_matchup(&json).map(Some)
    }

    /// Last stored matchup intel for this key and patch, including expired rows.
    pub fn get_draft_matchup_stale(
        &self,
        cache_key: &str,
        patch: &str,
    ) -> Result<Option<ChampionMatchupIntel>> {
        let Some((json, _)) = self.read_draft_matchup_row(cache_key, patch)? else {
            return Ok(None);
        };
        decode_draft_matchup(&json).map(Some)
    }

    fn read_draft_matchup_row(
        &self,
        cache_key: &str,
        patch: &str,
    ) -> Result<Option<(String, i64)>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT json, updated_at
             FROM draft_matchup_cache
             WHERE cache_key = ?1 AND patch = ?2",
            params![cache_key, patch],
            |row| {
                let json: String = row.get(0)?;
                let updated_at: i64 = row.get(1)?;
                Ok((json, updated_at))
            },
        )
        .optional()
        .context("read cached draft matchup")
    }

    /// Inserts or replaces matchup intel for one cache key and patch.
    pub fn upsert_draft_matchup(
        &self,
        cache_key: &str,
        patch: &str,
        intel: &ChampionMatchupIntel,
    ) -> Result<()> {
        let json = serde_json::to_string(intel).context("encode draft matchup")?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO draft_matchup_cache (cache_key, patch, json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(cache_key, patch) DO UPDATE SET
                json = excluded.json,
                updated_at = excluded.updated_at",
            params![cache_key, patch, json, unix_secs()],
        )
        .context("upsert draft matchup")?;
        Ok(())
    }

    /// Loads the singleton cached draft matrix, gzip or plain JSON bytes included.
    pub fn load_draft_matrix(&self) -> Result<Option<StoredDraftMatrix>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT patch, fetched_at_epoch, source, payload
             FROM draft_matrix_cache
             WHERE id = 1",
            [],
            |row| {
                Ok(StoredDraftMatrix {
                    patch: row.get(0)?,
                    fetched_at_epoch: row.get(1)?,
                    source: row.get(2)?,
                    payload: row.get(3)?,
                })
            },
        )
        .optional()
        .context("read draft matrix cache")
    }

    /// Replaces the cached matrix. `payload` is the original file bytes.
    pub fn save_draft_matrix(&self, patch: &str, source: &str, payload: &[u8]) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO draft_matrix_cache (id, patch, fetched_at_epoch, source, payload)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                patch = excluded.patch,
                fetched_at_epoch = excluded.fetched_at_epoch,
                source = excluded.source,
                payload = excluded.payload",
            params![patch, unix_secs(), source, payload],
        )
        .context("save draft matrix cache")?;
        Ok(())
    }

    /// Drops the cached matrix so draft scoring uses OP.GG only.
    pub fn clear_draft_matrix(&self) -> Result<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM draft_matrix_cache WHERE id = 1", [])
            .context("clear draft matrix cache")?;
        Ok(())
    }

    fn read_draft_meta_row(&self, patch: &str) -> Result<Option<(String, i64)>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT json, updated_at FROM draft_meta_cache WHERE patch = ?1",
            params![patch],
            |row| {
                let json: String = row.get(0)?;
                let updated_at: i64 = row.get(1)?;
                Ok((json, updated_at))
            },
        )
        .optional()
        .context("read draft meta")
    }

    fn read_build_row(&self, cache_key: &str) -> Result<Option<(String, String, i64)>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT patch, json, updated_at FROM cached_builds WHERE cache_key = ?1",
            params![cache_key],
            |row| {
                let patch: String = row.get(0)?;
                let json: String = row.get(1)?;
                let updated_at: i64 = row.get(2)?;
                Ok((patch, json, updated_at))
            },
        )
        .optional()
        .context("read cached builds")
    }

    /// Records an LP snapshot when rank or W-L changed since the latest row.
    ///
    /// Returns `Ok(None)` when `(tier, division, lp, wins, losses)` matches the
    /// latest snapshot for the same game, player, and queue (tier and division
    /// are compared case-insensitively) and nothing is written.
    ///
    /// Returns `Ok(Some(delta))` after an insert. `delta` is [`compute_lp_delta`]
    /// against the previous snapshot. The first snapshot for a key returns `Some(0)`.
    /// A win is inferred when the win count rose by more than the loss count, which
    /// is what the promotion / demotion adjustment in `compute_lp_delta` needs.
    pub fn record_lp_snapshot(&self, snap: &LpSnapshot) -> Result<Option<i32>> {
        let mut conn = self.lock()?;
        let tx = conn
            .transaction()
            .context("begin lp snapshot transaction")?;

        let latest = tx
            .query_row(
                "SELECT tier, division, lp, wins, losses, recorded_at
                 FROM lp_snapshots
                 WHERE game_id = ?1 AND player_key = ?2 AND queue_id = ?3
                 ORDER BY recorded_at DESC, id DESC
                 LIMIT 1",
                params![snap.game_id.as_str(), snap.puuid_or_key, snap.queue_id],
                |row| {
                    Ok(LatestLp {
                        tier: row.get(0)?,
                        division: row.get(1)?,
                        lp: row.get(2)?,
                        wins: row.get(3)?,
                        losses: row.get(4)?,
                        recorded_at: row.get(5)?,
                    })
                },
            )
            .optional()
            .context("read latest lp snapshot")?;

        if let Some(prev) = &latest
            && prev.same_state(snap)
        {
            return Ok(None);
        }

        tx.execute(
            "INSERT INTO lp_snapshots (
                game_id, player_key, queue_id, tier, division, lp, wins, losses, recorded_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                snap.game_id.as_str(),
                snap.puuid_or_key,
                snap.queue_id,
                snap.tier,
                snap.division,
                snap.lp,
                snap.wins,
                snap.losses,
                snap.recorded_at_epoch,
            ],
        )
        .context("insert lp snapshot")?;

        let delta = match &latest {
            Some(prev) => {
                let won = infer_win(prev.wins, prev.losses, snap.wins, snap.losses);
                compute_lp_delta(&prev.to_snapshot(snap), snap, won)
            }
            None => 0,
        };
        tx.commit().context("commit lp snapshot")?;
        Ok(Some(delta))
    }

    /// LP history for one game, player, and queue, newest first.
    pub fn get_lp_history(
        &self,
        game: GameId,
        player_key: &str,
        queue_id: u32,
        limit: usize,
    ) -> Result<Vec<LpSnapshot>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT tier, division, lp, wins, losses, recorded_at
                 FROM lp_snapshots
                 WHERE game_id = ?1 AND player_key = ?2 AND queue_id = ?3
                 ORDER BY recorded_at DESC, id DESC
                 LIMIT ?4",
            )
            .context("prepare lp history query")?;
        let rows = stmt
            .query_map(
                params![
                    game.as_str(),
                    player_key,
                    queue_id,
                    i64::try_from(limit).unwrap_or(i64::MAX)
                ],
                |row| {
                    Ok(LpSnapshot {
                        puuid_or_key: player_key.to_string(),
                        game_id: game,
                        queue_id,
                        tier: row.get(0)?,
                        division: row.get(1)?,
                        lp: row.get(2)?,
                        wins: row.get(3)?,
                        losses: row.get(4)?,
                        recorded_at_epoch: row.get(5)?,
                    })
                },
            )
            .context("query lp history")?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.context("read lp history row")?);
        }
        Ok(out)
    }

    /// Returns `(patch, json)` for `key`.
    ///
    /// When `expected_patch` is set, a row from any other patch is treated as a miss.
    pub fn get_ddragon_cache(
        &self,
        key: &str,
        expected_patch: Option<&str>,
    ) -> Result<Option<(String, String)>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT patch, json FROM ddragon_cache WHERE cache_key = ?1",
                params![key],
                |row| {
                    let patch: String = row.get(0)?;
                    let json: String = row.get(1)?;
                    Ok((patch, json))
                },
            )
            .optional()
            .context("read data dragon cache")?;
        Ok(row.filter(|(patch, _)| expected_patch.is_none_or(|expected| expected == patch)))
    }

    /// Inserts or replaces a Data Dragon payload for `key`.
    pub fn set_ddragon_cache(&self, key: &str, patch: &str, json: &str) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO ddragon_cache (cache_key, patch, json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(cache_key) DO UPDATE SET
                patch = excluded.patch,
                json = excluded.json,
                updated_at = excluded.updated_at",
            params![key, patch, json, unix_secs()],
        )
        .context("write data dragon cache")?;
        Ok(())
    }

    /// Records a search and keeps the latest 8 searches for `game`.
    ///
    /// Re-searching an existing Riot ID refreshes its position. League and TFT
    /// each have their own cap.
    pub fn add_recent_search(&self, game: GameId, riot_id: &RiotId) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn
            .transaction()
            .context("begin recent search transaction")?;
        let searched_at = next_searched_at(&tx, game)?;
        tx.execute(
            "INSERT INTO recent_searches (game_id, region, game_name, tag_line, searched_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(game_id, region, game_name, tag_line)
             DO UPDATE SET searched_at = excluded.searched_at",
            params![
                game.as_str(),
                riot_id.region.platform_id(),
                riot_id.game_name,
                riot_id.tag_line,
                searched_at,
            ],
        )
        .context("upsert recent search")?;

        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM recent_searches WHERE game_id = ?1",
                params![game.as_str()],
                |row| row.get(0),
            )
            .context("count recent searches")?;
        if count > MAX_RECENT_SEARCHES_PER_GAME {
            tx.execute(
                "DELETE FROM recent_searches
                 WHERE game_id = ?1
                   AND rowid IN (
                       SELECT rowid FROM recent_searches
                       WHERE game_id = ?1
                       ORDER BY searched_at ASC, rowid ASC
                       LIMIT ?2
                   )",
                params![game.as_str(), count - MAX_RECENT_SEARCHES_PER_GAME],
            )
            .context("trim recent searches")?;
        }
        tx.commit().context("commit recent search")?;
        Ok(())
    }

    /// Recent searches for `game`, newest first.
    pub fn get_recent_searches(&self, game: GameId, limit: usize) -> Result<Vec<RiotId>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT region, game_name, tag_line
                 FROM recent_searches
                 WHERE game_id = ?1
                 ORDER BY searched_at DESC, rowid DESC
                 LIMIT ?2",
            )
            .context("prepare recent search query")?;
        let rows = stmt
            .query_map(
                params![game.as_str(), i64::try_from(limit).unwrap_or(i64::MAX)],
                |row| {
                    let region: String = row.get(0)?;
                    Ok(RiotId {
                        game_name: row.get(1)?,
                        tag_line: row.get(2)?,
                        region: Region::normalize(&region),
                    })
                },
            )
            .context("query recent searches")?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.context("read recent search row")?);
        }
        Ok(out)
    }

    /// Raw Match-V5 JSON cached by match id. Match payloads are immutable.
    pub fn get_cached_match(&self, match_id: &str) -> Result<Option<String>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT json FROM cached_matches WHERE match_id = ?1",
            params![match_id],
            |row| row.get(0),
        )
        .optional()
        .context("read cached match")
    }

    /// Looks up many match ids in one query. Missing ids are omitted.
    pub fn get_cached_matches_batch(
        &self,
        match_ids: &[String],
    ) -> Result<std::collections::HashMap<String, String>> {
        let mut found = std::collections::HashMap::new();
        if match_ids.is_empty() {
            return Ok(found);
        }
        let conn = self.lock()?;
        for id in match_ids {
            if let Some(json) = conn
                .query_row(
                    "SELECT json FROM cached_matches WHERE match_id = ?1",
                    params![id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .context("read cached match batch")?
            {
                found.insert(id.clone(), json);
            }
        }
        Ok(found)
    }

    /// Inserts a match payload and drops the oldest rows past [`MAX_CACHED_MATCHES`].
    pub fn upsert_cached_match(
        &self,
        match_id: &str,
        region: Region,
        raw_json: &str,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO cached_matches (match_id, region, json, fetched_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(match_id) DO UPDATE SET
                region = excluded.region,
                json = excluded.json,
                fetched_at = excluded.fetched_at",
            params![match_id, region.platform_id(), raw_json, unix_secs()],
        )
        .context("upsert cached match")?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM cached_matches", [], |row| row.get(0))
            .context("count cached matches")?;
        let extra = count - MAX_CACHED_MATCHES;
        if extra > 0 {
            conn.execute(
                "DELETE FROM cached_matches WHERE match_id IN (
                    SELECT match_id FROM cached_matches
                    ORDER BY fetched_at ASC, match_id ASC
                    LIMIT ?1
                )",
                params![extra],
            )
            .context("prune cached matches")?;
        }
        Ok(())
    }
}

struct LatestLp {
    tier: String,
    division: String,
    lp: i32,
    wins: u32,
    losses: u32,
    recorded_at: i64,
}

impl LatestLp {
    fn same_state(&self, snap: &LpSnapshot) -> bool {
        self.tier.eq_ignore_ascii_case(&snap.tier)
            && self.division.eq_ignore_ascii_case(&snap.division)
            && self.lp == snap.lp
            && self.wins == snap.wins
            && self.losses == snap.losses
    }

    fn to_snapshot(&self, current: &LpSnapshot) -> LpSnapshot {
        LpSnapshot {
            puuid_or_key: current.puuid_or_key.clone(),
            game_id: current.game_id,
            queue_id: current.queue_id,
            tier: self.tier.clone(),
            division: self.division.clone(),
            lp: self.lp,
            wins: self.wins,
            losses: self.losses,
            recorded_at_epoch: self.recorded_at,
        }
    }
}

/// `true` when the snapshot is older than `max_age_secs`.
///
/// A timestamp equal to the limit is still fresh. A timestamp in the future is fresh.
fn cache_is_stale(updated_at: i64, now: i64, max_age_secs: i64) -> bool {
    now.saturating_sub(updated_at) > max_age_secs
}

/// Lowercased `name#tag`, matching the `cached_profiles.riot_key` column.
fn riot_cache_key(riot_id: &RiotId) -> String {
    format!("{}#{}", riot_id.game_name.trim(), riot_id.tag_line.trim()).to_lowercase()
}

/// The last result was a win when wins increased by more than losses.
fn infer_win(prev_wins: u32, prev_losses: u32, curr_wins: u32, curr_losses: u32) -> bool {
    let wins = curr_wins.saturating_sub(prev_wins);
    let losses = curr_losses.saturating_sub(prev_losses);
    wins > losses
}

fn unix_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Busts same-second ties so a burst of searches still has a total order.
fn next_searched_at(conn: &Connection, game: GameId) -> Result<i64> {
    let now = unix_secs();
    let max_existing: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(searched_at), 0) FROM recent_searches WHERE game_id = ?1",
            params![game.as_str()],
            |row| row.get(0),
        )
        .context("read latest search timestamp")?;
    Ok(if now > max_existing {
        now
    } else {
        max_existing + 1
    })
}

fn apply_pragmas(conn: &Connection) -> Result<()> {
    // `journal_mode=WAL` returns a row; `execute_batch` drains it.
    // In-memory databases stay on the memory journal, which is expected.
    // cache_size is kibibytes when negative: -2000 ≈ 2 MB of page cache.
    // mmap_size = 0 keeps SQLite from mapping the file into the process RSS.
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA cache_size = -2000;
        PRAGMA temp_store = MEMORY;
        PRAGMA mmap_size = 0;
        PRAGMA busy_timeout = 3000;
        ",
    )
    .context("apply sqlite pragmas")?;
    Ok(())
}

fn apply_migrations(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            version INTEGER NOT NULL
        );",
    )
    .context("create schema_meta")?;

    let version: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_meta",
            [],
            |row| row.get(0),
        )
        .context("read schema version")?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }

    let tx = conn.transaction().context("begin schema migration")?;
    if version < 1 {
        tx.execute_batch(SCHEMA_V1).context("apply schema v1")?;
    }
    if version < 2 {
        tx.execute_batch(SCHEMA_V2).context("apply schema v2")?;
    }
    if version < 3 {
        tx.execute_batch(SCHEMA_V3).context("apply schema v3")?;
    }
    if version < 4 {
        tx.execute_batch(SCHEMA_V4).context("apply schema v4")?;
    }
    if version < 5 {
        tx.execute_batch(SCHEMA_V5).context("apply schema v5")?;
    }
    if version < 6 {
        tx.execute_batch(SCHEMA_V6).context("apply schema v6")?;
    }
    tx.execute(
        "INSERT INTO schema_meta (id, version) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET version = excluded.version",
        params![SCHEMA_VERSION],
    )
    .context("record schema version")?;
    tx.commit().context("commit schema migration")?;
    tracing::debug!(
        from = version,
        version = SCHEMA_VERSION,
        "applied yumyum-storage schema"
    );
    Ok(())
}

fn decode_profile(json: &str) -> Result<PlayerProfile> {
    serde_json::from_str(json).context("decode cached player profile")
}

fn decode_builds(json: &str) -> Result<Vec<ChampionBuild>> {
    serde_json::from_str(json).context("decode cached builds")
}

fn decode_draft_meta(json: &str) -> Result<DraftMetaTable> {
    serde_json::from_str(json).context("decode cached draft meta")
}

fn decode_draft_matchup(json: &str) -> Result<ChampionMatchupIntel> {
    serde_json::from_str(json).context("decode cached draft matchup")
}

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS app_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS cached_profiles (
    game_id TEXT NOT NULL,
    region TEXT NOT NULL,
    riot_key TEXT NOT NULL,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (game_id, region, riot_key)
);

CREATE TABLE IF NOT EXISTS lp_snapshots (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id TEXT NOT NULL,
    player_key TEXT NOT NULL,
    queue_id INTEGER NOT NULL,
    tier TEXT NOT NULL,
    division TEXT NOT NULL,
    lp INTEGER NOT NULL,
    wins INTEGER NOT NULL,
    losses INTEGER NOT NULL,
    recorded_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_lp_snapshots_lookup
    ON lp_snapshots (game_id, player_key, queue_id, recorded_at DESC);

CREATE TABLE IF NOT EXISTS ddragon_cache (
    cache_key TEXT PRIMARY KEY,
    patch TEXT NOT NULL,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS recent_searches (
    game_id TEXT NOT NULL,
    region TEXT NOT NULL,
    game_name TEXT NOT NULL,
    tag_line TEXT NOT NULL,
    searched_at INTEGER NOT NULL,
    PRIMARY KEY (game_id, region, game_name, tag_line)
);

CREATE TABLE IF NOT EXISTS tft_comps_cache (
    set_number INTEGER NOT NULL,
    comp_id TEXT NOT NULL,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (set_number, comp_id)
);
";

const SCHEMA_V2: &str = "
CREATE TABLE IF NOT EXISTS cached_builds (
    cache_key TEXT PRIMARY KEY,
    patch TEXT NOT NULL,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
";

const SCHEMA_V3: &str = "
CREATE TABLE IF NOT EXISTS draft_meta_cache (
    patch TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
";

const SCHEMA_V4: &str = "
CREATE TABLE IF NOT EXISTS draft_matrix_cache (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    patch TEXT NOT NULL,
    fetched_at_epoch INTEGER NOT NULL,
    source TEXT NOT NULL,
    payload BLOB NOT NULL
);
";

const SCHEMA_V5: &str = "
CREATE TABLE IF NOT EXISTS cached_matches (
    match_id TEXT PRIMARY KEY,
    region TEXT NOT NULL,
    json TEXT NOT NULL,
    fetched_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cached_matches_fetched_at ON cached_matches (fetched_at ASC);
";

const SCHEMA_V6: &str = "
CREATE TABLE IF NOT EXISTS draft_matchup_cache (
    cache_key TEXT NOT NULL,
    patch TEXT NOT NULL,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (cache_key, patch)
);
";

/// One cached pairwise draft matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDraftMatrix {
    pub patch: String,
    pub fetched_at_epoch: i64,
    pub source: String,
    pub payload: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::MutexGuard;

    use rusqlite::params;
    use yumyum_core::{
        AppConfig, BuildDamageStyle, ChampionBuild, ChampionMatchupIntel, DamageType,
        DataSourceMode, GameId, ItemOption, LpSnapshot, OverlayDisplayMode, PlayerProfile,
        PlayerTag, QueueType, RankedEntry, Region, RiotId, Role, TagSentiment,
    };

    use super::{SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5, Storage, cache_is_stale};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path =
                std::env::temp_dir().join(format!("yumyum-storage-{nanos}-{}", std::process::id()));
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn memory() -> Storage {
        Storage::open_in_memory().expect("open in-memory database")
    }

    fn sample_config() -> AppConfig {
        AppConfig {
            active_game: GameId::Tft,
            default_region: Region::Kr,
            data_source_mode: DataSourceMode::RiotOfficialOnly,
            riot_api_key: Some("rgapi-test".to_string()),
            last_riot_name: Some("Hide on bush".to_string()),
            last_riot_tag: Some("KR1".to_string()),
            hibernate_main_window_in_game: false,
            lcd_poll_interval_ms: 400,
            overlays_enabled: true,
            gold_diff_enabled: false,
            gold_diff_mode: OverlayDisplayMode::Hold,
            build_overlay_enabled: true,
            build_overlay_mode: OverlayDisplayMode::Never,
            overlay_opacity: 0.5,
            auto_import_runes: true,
            auto_import_items: true,
            auto_import_spells: false,
            flash_on_f: true,
            swap_other_spells: true,
            build_rank_bucket: 8,
            ..AppConfig::default()
        }
    }

    fn profile(
        game: GameId,
        name: &str,
        tag: &str,
        region: Region,
        updated_at: i64,
    ) -> PlayerProfile {
        PlayerProfile {
            game_id: game,
            riot_id: RiotId::new(name, tag, region),
            puuid: Some(format!("puuid-{name}")),
            summoner_level: 247,
            profile_icon_id: 29,
            ranks: vec![RankedEntry {
                queue: QueueType::RankedSolo,
                tier: "EMERALD".to_string(),
                division: "II".to_string(),
                lp: 55,
                wins: 40,
                losses: 31,
            }],
            recent_matches: vec![],
            champion_pool: vec![],
            tags: vec![PlayerTag {
                label: "Hot Streak (3W)".to_string(),
                tooltip: "Won the last 3 games".to_string(),
                sentiment: TagSentiment::Positive,
            }],
            source_label: "test".to_string(),
            updated_at_epoch: updated_at,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lp(
        game: GameId,
        key: &str,
        queue_id: u32,
        tier: &str,
        division: &str,
        lp_value: i32,
        wins: u32,
        losses: u32,
        recorded_at: i64,
    ) -> LpSnapshot {
        LpSnapshot {
            puuid_or_key: key.to_string(),
            game_id: game,
            queue_id,
            tier: tier.to_string(),
            division: division.to_string(),
            lp: lp_value,
            wins,
            losses,
            recorded_at_epoch: recorded_at,
        }
    }

    fn pragma_i64(storage: &Storage, name: &str) -> i64 {
        match name {
            "synchronous" | "cache_size" | "temp_store" | "busy_timeout" => {}
            other => panic!("pragma {other} is not in the test whitelist"),
        }
        let conn = lock(storage);
        conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
            .unwrap_or_else(|err| panic!("read pragma {name}: {err}"))
    }

    /// File databases report `0` after `PRAGMA mmap_size = 0`.
    /// In-memory databases have no mmap file-control, so the query returns no row.
    fn mmap_size(storage: &Storage) -> Option<i64> {
        use rusqlite::OptionalExtension;
        let conn = lock(storage);
        conn.query_row("PRAGMA mmap_size", [], |row| row.get(0))
            .optional()
            .expect("read pragma mmap_size")
    }

    fn pragma_string(storage: &Storage, name: &str) -> String {
        match name {
            "journal_mode" => {}
            other => panic!("pragma {other} is not in the test whitelist"),
        }
        let conn = lock(storage);
        conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
            .unwrap_or_else(|err| panic!("read pragma {name}: {err}"))
    }

    fn schema_version(storage: &Storage) -> i64 {
        let conn = lock(storage);
        conn.query_row("SELECT version FROM schema_meta WHERE id = 1", [], |row| {
            row.get(0)
        })
        .expect("schema version")
    }

    fn table_exists(storage: &Storage, name: &str) -> bool {
        let conn = lock(storage);
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![name],
            |row| row.get::<_, i64>(0),
        )
        .expect("sqlite_master")
            == 1
    }

    fn lock(storage: &Storage) -> MutexGuard<'_, rusqlite::Connection> {
        storage.conn.lock().expect("storage lock")
    }

    #[test]
    fn cache_freshness_treats_the_limit_as_fresh() {
        assert!(!cache_is_stale(100, 200, 100));
        assert!(cache_is_stale(100, 201, 100));
        assert!(!cache_is_stale(500, 100, 10));
        assert!(cache_is_stale(100, 100, -1));
    }

    #[test]
    fn config_roundtrip_is_shared_by_clones_and_isolated_per_database() {
        let storage = memory();
        assert_eq!(storage.load_config().unwrap(), AppConfig::default());

        let cfg = sample_config();
        let clone = storage.clone();
        clone.save_config(&cfg).unwrap();
        assert_eq!(storage.load_config().unwrap(), cfg);

        let other = memory();
        assert_eq!(other.load_config().unwrap(), AppConfig::default());

        let threaded = storage.clone();
        let handle = std::thread::spawn(move || {
            let mut updated = sample_config();
            updated.lcd_poll_interval_ms = 250;
            threaded.save_config(&updated).unwrap();
        });
        handle.join().expect("storage thread");
        assert_eq!(storage.load_config().unwrap().lcd_poll_interval_ms, 250);
    }

    #[test]
    fn profile_cache_respects_ttl_and_riot_key_case() {
        let storage = memory();
        let now = super::unix_secs();
        let fresh = profile(GameId::Lol, "Hide on bush", "KR1", Region::Kr, now - 30);
        storage.upsert_profile(&fresh).unwrap();

        let loaded = storage
            .get_cached_profile(GameId::Lol, &fresh.riot_id, 3_600)
            .unwrap()
            .expect("fresh profile");
        assert_eq!(loaded, fresh);

        let upper = RiotId::new("HIDE ON BUSH", "kr1", Region::Kr);
        let via_case = storage
            .get_cached_profile(GameId::Lol, &upper, 3_600)
            .unwrap()
            .expect("case-insensitive riot key");
        assert_eq!(via_case.summoner_level, fresh.summoner_level);

        assert!(
            storage
                .get_cached_profile(GameId::Lol, &fresh.riot_id, 10)
                .unwrap()
                .is_none()
        );

        let stale = profile(GameId::Lol, "Old Timer", "EUW", Region::Euw1, now - 10_000);
        storage.upsert_profile(&stale).unwrap();
        assert!(
            storage
                .get_cached_profile(GameId::Lol, &stale.riot_id, 1_000)
                .unwrap()
                .is_none()
        );
        assert!(
            storage
                .get_cached_profile(GameId::Lol, &stale.riot_id, 20_000)
                .unwrap()
                .is_some()
        );

        assert!(
            storage
                .get_cached_profile(
                    GameId::Lol,
                    &RiotId::new("Missing", "NA1", Region::Na1),
                    3_600
                )
                .unwrap()
                .is_none()
        );

        let mut replaced = fresh.clone();
        replaced.summoner_level = 300;
        replaced.updated_at_epoch = now;
        storage.upsert_profile(&replaced).unwrap();
        let loaded = storage
            .get_cached_profile(GameId::Lol, &fresh.riot_id, 3_600)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.summoner_level, 300);
    }

    #[test]
    fn lp_snapshots_dedup_and_compute_deltas() {
        let storage = memory();
        let key = "puuid-hidesonbush";
        let first = lp(GameId::Lol, key, 420, "EMERALD", "II", 50, 10, 8, 1_000);
        assert_eq!(storage.record_lp_snapshot(&first).unwrap(), Some(0));

        let duplicate = lp(GameId::Lol, key, 420, "emerald", "ii", 50, 10, 8, 1_500);
        assert_eq!(storage.record_lp_snapshot(&duplicate).unwrap(), None);
        let history = storage.get_lp_history(GameId::Lol, key, 420, 10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].recorded_at_epoch, 1_000);
        assert_eq!(history[0].tier, "EMERALD");

        // Same division: delta is the raw LP change (+25).
        let climbed = lp(GameId::Lol, key, 420, "EMERALD", "II", 75, 11, 8, 2_000);
        assert_eq!(storage.record_lp_snapshot(&climbed).unwrap(), Some(25));

        // Emerald II 75 -> Emerald I 10 on a win: (10 - 75) + 100 = 35.
        let promoted = lp(GameId::Lol, key, 420, "EMERALD", "I", 10, 12, 8, 3_000);
        assert_eq!(storage.record_lp_snapshot(&promoted).unwrap(), Some(35));

        // Emerald I 10 -> Emerald II 76 on a loss: (76 - 10) - 100 = -34.
        let demoted = lp(GameId::Lol, key, 420, "EMERALD", "II", 76, 12, 9, 4_000);
        assert_eq!(storage.record_lp_snapshot(&demoted).unwrap(), Some(-34));

        let history = storage.get_lp_history(GameId::Lol, key, 420, 10).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|snap| snap.recorded_at_epoch)
                .collect::<Vec<_>>(),
            vec![4_000, 3_000, 2_000, 1_000]
        );
        assert!(
            storage
                .get_lp_history(GameId::Lol, key, 420, 0)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            storage
                .get_lp_history(GameId::Lol, key, 420, 2)
                .unwrap()
                .len(),
            2
        );

        // A different queue does not dedup against solo/duo and starts its own history.
        let flex = lp(GameId::Lol, key, 440, "EMERALD", "II", 76, 12, 9, 4_100);
        assert_eq!(storage.record_lp_snapshot(&flex).unwrap(), Some(0));
        assert_eq!(
            storage
                .get_lp_history(GameId::Lol, key, 420, 10)
                .unwrap()
                .len(),
            4
        );
        assert_eq!(
            storage
                .get_lp_history(GameId::Lol, key, 440, 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn ddragon_cache_is_addressed_by_key_and_patch() {
        let storage = memory();
        assert!(
            storage
                .get_ddragon_cache("item.json", None)
                .unwrap()
                .is_none()
        );

        storage
            .set_ddragon_cache("item.json", "14.24.1", r#"{"data":{}}"#)
            .unwrap();
        let (patch, json) = storage
            .get_ddragon_cache("item.json", Some("14.24.1"))
            .unwrap()
            .unwrap();
        assert_eq!(patch, "14.24.1");
        assert_eq!(json, r#"{"data":{}}"#);

        assert!(
            storage
                .get_ddragon_cache("item.json", Some("14.23.1"))
                .unwrap()
                .is_none()
        );
        assert!(
            storage
                .get_ddragon_cache("item.json", None)
                .unwrap()
                .is_some()
        );

        storage
            .set_ddragon_cache("item.json", "15.1.1", r#"{"data":{"1001":{}}}"#)
            .unwrap();
        let (patch, json) = storage
            .get_ddragon_cache("item.json", None)
            .unwrap()
            .unwrap();
        assert_eq!(patch, "15.1.1");
        assert_eq!(json, r#"{"data":{"1001":{}}}"#);

        storage
            .set_ddragon_cache("champion.json", "15.1.1", r#"{"champions":[]}"#)
            .unwrap();
        assert_eq!(
            storage
                .get_ddragon_cache("champion.json", Some("15.1.1"))
                .unwrap()
                .unwrap()
                .1,
            r#"{"champions":[]}"#
        );
    }

    #[test]
    fn recent_searches_keep_the_latest_eight_per_game() {
        let storage = memory();
        let region = Region::Euw1;

        storage
            .add_recent_search(GameId::Lol, &RiotId::new("Repeat", "EUW", region))
            .unwrap();
        storage
            .add_recent_search(GameId::Lol, &RiotId::new("Repeat", "EUW", region))
            .unwrap();
        assert_eq!(
            storage.get_recent_searches(GameId::Lol, 10).unwrap().len(),
            1
        );

        for index in 0..10 {
            storage
                .add_recent_search(
                    GameId::Lol,
                    &RiotId::new(format!("P{index}"), "EUW", region),
                )
                .unwrap();
        }
        let names = search_names(&storage, GameId::Lol, 20);
        assert_eq!(names, vec!["P9", "P8", "P7", "P6", "P5", "P4", "P3", "P2"]);

        storage
            .add_recent_search(GameId::Lol, &RiotId::new("P2", "EUW", region))
            .unwrap();
        assert_eq!(
            search_names(&storage, GameId::Lol, 20),
            vec!["P2", "P9", "P8", "P7", "P6", "P5", "P4", "P3"]
        );

        storage
            .add_recent_search(GameId::Lol, &RiotId::new("P10", "EUW", region))
            .unwrap();
        let names = search_names(&storage, GameId::Lol, 20);
        assert_eq!(names, vec!["P10", "P2", "P9", "P8", "P7", "P6", "P5", "P4"]);
        assert_eq!(
            storage.get_recent_searches(GameId::Lol, 3).unwrap().len(),
            3
        );

        let newest = storage.get_recent_searches(GameId::Lol, 1).unwrap();
        assert_eq!(newest[0].game_name, "P10");
        assert_eq!(newest[0].tag_line, "EUW");
        assert_eq!(newest[0].region, Region::Euw1);

        storage
            .add_recent_search(GameId::Tft, &RiotId::new("Tactician", "EUW", region))
            .unwrap();
        storage
            .add_recent_search(
                GameId::Tft,
                &RiotId::new("Little Legend", "NA", Region::Na1),
            )
            .unwrap();
        assert_eq!(
            search_names(&storage, GameId::Tft, 10),
            vec!["Little Legend", "Tactician"]
        );
        assert_eq!(search_names(&storage, GameId::Lol, 20).len(), 8);
    }

    #[test]
    fn lol_and_tft_storage_are_partitioned() {
        let storage = memory();
        let now = super::unix_secs();
        let riot_id = RiotId::new("Player", "EUW", Region::Euw1);

        let mut lol = profile(GameId::Lol, "Player", "EUW", Region::Euw1, now);
        lol.summoner_level = 100;
        let mut tft = profile(GameId::Tft, "Player", "EUW", Region::Euw1, now);
        tft.summoner_level = 42;
        storage.upsert_profile(&lol).unwrap();
        storage.upsert_profile(&tft).unwrap();

        let loaded_lol = storage
            .get_cached_profile(GameId::Lol, &riot_id, 3_600)
            .unwrap()
            .unwrap();
        let loaded_tft = storage
            .get_cached_profile(GameId::Tft, &riot_id, 3_600)
            .unwrap()
            .unwrap();
        assert_eq!(loaded_lol.summoner_level, 100);
        assert_eq!(loaded_lol.game_id, GameId::Lol);
        assert_eq!(loaded_tft.summoner_level, 42);
        assert_eq!(loaded_tft.game_id, GameId::Tft);

        let key = "shared-puuid";
        assert_eq!(
            storage
                .record_lp_snapshot(&lp(GameId::Lol, key, 420, "GOLD", "I", 20, 3, 1, 10))
                .unwrap(),
            Some(0)
        );
        assert_eq!(
            storage
                .record_lp_snapshot(&lp(GameId::Tft, key, 1100, "GOLD", "I", 80, 5, 2, 11))
                .unwrap(),
            Some(0)
        );
        assert_eq!(
            storage
                .record_lp_snapshot(&lp(GameId::Lol, key, 420, "GOLD", "I", 45, 4, 1, 12))
                .unwrap(),
            Some(25)
        );
        assert_eq!(
            storage
                .get_lp_history(GameId::Lol, key, 420, 10)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            storage
                .get_lp_history(GameId::Tft, key, 1100, 10)
                .unwrap()
                .len(),
            1
        );
        assert!(
            storage
                .get_lp_history(GameId::Tft, key, 420, 10)
                .unwrap()
                .is_empty()
        );

        storage.add_recent_search(GameId::Lol, &riot_id).unwrap();
        storage
            .add_recent_search(GameId::Tft, &RiotId::new("Player", "EUW", Region::Euw1))
            .unwrap();
        assert_eq!(search_names(&storage, GameId::Lol, 10), vec!["Player"]);
        assert_eq!(search_names(&storage, GameId::Tft, 10), vec!["Player"]);
    }

    #[test]
    fn schema_is_versioned_and_file_pragmas_survive_reopen() {
        let storage = memory();
        assert_eq!(schema_version(&storage), 6);
        for table in [
            "schema_meta",
            "app_config",
            "cached_profiles",
            "cached_builds",
            "lp_snapshots",
            "ddragon_cache",
            "recent_searches",
            "tft_comps_cache",
            "draft_meta_cache",
            "draft_matrix_cache",
            "draft_matchup_cache",
        ] {
            assert!(table_exists(&storage, table), "missing table {table}");
        }
        assert_low_ram_pragmas(&storage);
        assert_eq!(mmap_size(&storage), None);
        assert_eq!(pragma_string(&storage, "journal_mode"), "memory");

        {
            let conn = lock(&storage);
            conn.execute(
                "INSERT INTO tft_comps_cache (set_number, comp_id, json, updated_at)
                 VALUES (12, 'reroll-zeds', '{}', 1)",
                [],
            )
            .unwrap();
            let json: String = conn
                .query_row(
                    "SELECT json FROM tft_comps_cache WHERE set_number = 12 AND comp_id = ?1",
                    params!["reroll-zeds"],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(json, "{}");
            let indexed: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    params!["idx_lp_snapshots_lookup"],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(indexed, 1);
        }

        let dir = TestDir::new();
        let path = dir.0.join("nested").join("yumyum.db");
        let cfg = sample_config();
        {
            let file_db = Storage::open_path(&path).unwrap();
            assert!(path.is_file());
            assert_eq!(pragma_string(&file_db, "journal_mode"), "wal");
            assert_low_ram_pragmas(&file_db);
            assert_eq!(mmap_size(&file_db), Some(0));
            assert_eq!(schema_version(&file_db), 6);
            file_db.save_config(&cfg).unwrap();
        }
        let reopened = Storage::open_path(&path).unwrap();
        assert_eq!(reopened.load_config().unwrap(), cfg);
        assert_eq!(schema_version(&reopened), 6);
        assert_eq!(pragma_string(&reopened, "journal_mode"), "wal");
    }

    #[test]
    fn schema_v1_migrates_to_v2_without_dropping_rows() {
        let dir = TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("v1.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_meta (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    version INTEGER NOT NULL
                );
                INSERT INTO schema_meta (id, version) VALUES (1, 1);",
            )
            .unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute(
                "INSERT INTO app_config (id, json, updated_at) VALUES (1, '{}', 10)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ddragon_cache (cache_key, patch, json, updated_at)
                 VALUES ('items', '14.1.1', '{}', 10)",
                [],
            )
            .unwrap();
        }

        let storage = Storage::open_path(&path).unwrap();
        assert_eq!(schema_version(&storage), 6);
        assert!(table_exists(&storage, "cached_builds"));
        assert!(table_exists(&storage, "draft_meta_cache"));
        assert!(table_exists(&storage, "draft_matrix_cache"));
        assert!(table_exists(&storage, "draft_matchup_cache"));
        assert_eq!(storage.load_config().unwrap(), AppConfig::default());
        let (patch, json) = storage
            .get_ddragon_cache("items", Some("14.1.1"))
            .unwrap()
            .unwrap();
        assert_eq!(patch, "14.1.1");
        assert_eq!(json, "{}");

        let again = Storage::open_path(&path).unwrap();
        assert_eq!(schema_version(&again), 6);
        assert!(table_exists(&again, "cached_matches"));
        assert!(table_exists(&again, "cached_builds"));
        assert!(table_exists(&again, "draft_meta_cache"));
        assert!(table_exists(&again, "draft_matrix_cache"));
        assert!(table_exists(&again, "draft_matchup_cache"));
    }

    #[test]
    fn draft_matrix_cache_round_trips_and_clears() {
        let storage = memory();
        assert!(storage.load_draft_matrix().unwrap().is_none());
        let payload = vec![0x1f, 0x8b, 1, 2, 3, 4];
        storage
            .save_draft_matrix(
                "15.24",
                "https://example.test/draft-matrix.json.gz",
                &payload,
            )
            .unwrap();
        let loaded = storage.load_draft_matrix().unwrap().unwrap();
        assert_eq!(loaded.patch, "15.24");
        assert_eq!(loaded.source, "https://example.test/draft-matrix.json.gz");
        assert_eq!(loaded.payload, payload);
        assert!(loaded.fetched_at_epoch > 0);

        storage.save_draft_matrix("15.25", "file", &[9, 9]).unwrap();
        let replaced = storage.load_draft_matrix().unwrap().unwrap();
        assert_eq!(replaced.patch, "15.25");
        assert_eq!(replaced.payload, vec![9, 9]);

        storage.clear_draft_matrix().unwrap();
        assert!(storage.load_draft_matrix().unwrap().is_none());
    }

    #[test]
    fn build_cache_respects_ttl_patch_and_stale_fallback() {
        let storage = memory();
        let builds = vec![sample_build("Ahri")];
        assert!(
            storage
                .get_cached_builds("ahri-mid", Some("15.1.1"), 86_400)
                .unwrap()
                .is_none()
        );
        assert!(
            storage
                .get_cached_builds_stale("ahri-mid")
                .unwrap()
                .is_none()
        );

        storage
            .upsert_builds("ahri-mid", "15.1.1", &builds)
            .unwrap();
        assert_eq!(
            storage
                .get_cached_builds("ahri-mid", Some("15.1.1"), 86_400)
                .unwrap()
                .unwrap(),
            builds
        );
        assert!(
            storage
                .get_cached_builds("ahri-mid", Some("15.2.1"), 86_400)
                .unwrap()
                .is_none(),
            "a new Data Dragon patch invalidates the fresh cache"
        );
        assert_eq!(
            storage
                .get_cached_builds_stale("ahri-mid")
                .unwrap()
                .unwrap(),
            builds,
            "stale fallback still returns the previous patch"
        );

        {
            let conn = lock(&storage);
            conn.execute(
                "UPDATE cached_builds SET updated_at = ?1 WHERE cache_key = 'ahri-mid'",
                params![super::unix_secs() - 200_000],
            )
            .unwrap();
        }
        assert!(
            storage
                .get_cached_builds("ahri-mid", Some("15.1.1"), 86_400)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            storage
                .get_cached_builds_stale("ahri-mid")
                .unwrap()
                .unwrap(),
            builds
        );

        let replaced = vec![sample_build("Ahri"), sample_build("Syndra")];
        storage
            .upsert_builds("ahri-mid", "15.2.1", &replaced)
            .unwrap();
        assert_eq!(
            storage
                .get_cached_builds("ahri-mid", Some("15.2.1"), 86_400)
                .unwrap()
                .unwrap(),
            replaced
        );
    }

    #[test]
    fn profile_stale_fallback_ignores_ttl() {
        let storage = memory();
        let now = super::unix_secs();
        let stale = profile(GameId::Lol, "Old Timer", "EUW", Region::Euw1, now - 10_000);
        storage.upsert_profile(&stale).unwrap();
        assert!(
            storage
                .get_cached_profile(GameId::Lol, &stale.riot_id, 1_000)
                .unwrap()
                .is_none()
        );
        let loaded = storage
            .get_cached_profile_stale(GameId::Lol, &stale.riot_id)
            .unwrap()
            .expect("stale profile");
        assert_eq!(loaded, stale);
        assert!(
            storage
                .get_cached_profile_stale(GameId::Lol, &RiotId::new("Missing", "NA1", Region::Na1))
                .unwrap()
                .is_none()
        );
    }

    fn sample_build(name: &str) -> ChampionBuild {
        ChampionBuild {
            champion_id: 103,
            champion_name: name.to_string(),
            role: Role::Mid,
            queue: QueueType::RankedSolo,
            opponent_champion_id: None,
            style: BuildDamageStyle::Recommended,
            label: "OP.GG".into(),
            patch: "15.1.1".into(),
            wins: 1346,
            matches: 2692,
            primary_style_id: 8100,
            sub_style_id: 8200,
            perk_ids: vec![8112, 8139],
            stat_shards: vec![5005, 5008, 5001],
            summoner_spells: [4, 14],
            skill_order: "WQEQQR".into(),
            skill_priority: "QWE".into(),
            starting_items: vec![1056, 2003, 2003],
            core_items: vec![3118, 4645, 3157, 3020],
            fourth_options: vec![ItemOption {
                item_id: 3041,
                wins: 1,
                matches: 1,
            }],
            fifth_options: vec![ItemOption {
                item_id: 3118,
                wins: 843,
                matches: 1700,
            }],
            sixth_options: Vec::new(),
        }
    }

    fn assert_low_ram_pragmas(storage: &Storage) {
        assert_eq!(pragma_i64(storage, "synchronous"), 1, "synchronous NORMAL");
        assert_eq!(pragma_i64(storage, "cache_size"), -2000, "2 MB page cache");
        assert_eq!(pragma_i64(storage, "temp_store"), 2, "temp_store MEMORY");
        assert_eq!(pragma_i64(storage, "busy_timeout"), 3000);
    }

    fn search_names(storage: &Storage, game: GameId, limit: usize) -> Vec<String> {
        storage
            .get_recent_searches(game, limit)
            .unwrap()
            .into_iter()
            .map(|riot_id| riot_id.game_name)
            .collect()
    }

    #[test]
    fn draft_meta_cache_respects_ttl_and_keeps_a_stale_row() {
        use yumyum_core::{DraftMetaTable, LaneMetaChampion, Role};

        let storage = memory();
        assert!(storage.get_draft_meta("15.24.1", 86_400).unwrap().is_none());
        let table = DraftMetaTable {
            patch: "15.24.1".into(),
            updated_at_epoch: super::unix_secs(),
            lanes: vec![LaneMetaChampion {
                champion_id: 4,
                champion_name: "Twisted Fate".into(),
                role: Role::Mid,
                win_rate: 0.52,
                pick_rate: 0.1,
                ban_rate: 0.06,
                role_rate: 0.9,
                kda: 2.68,
                play: 2874,
                wins: 1503,
                tier: 1,
                rank: 1,
                is_rip: false,
            }],
        };
        storage.upsert_draft_meta(&table).unwrap();
        let fresh = storage.get_draft_meta("15.24.1", 86_400).unwrap().unwrap();
        assert_eq!(fresh.lanes[0].champion_id, 4);
        assert_eq!(fresh.lanes[0].wins, 1503);
        {
            let conn = lock(&storage);
            conn.execute(
                "UPDATE draft_meta_cache SET updated_at = ?1 WHERE patch = '15.24.1'",
                params![super::unix_secs() - 200_000],
            )
            .unwrap();
        }
        assert!(storage.get_draft_meta("15.24.1", 86_400).unwrap().is_none());
        assert_eq!(
            storage
                .get_draft_meta_stale("15.24.1")
                .unwrap()
                .unwrap()
                .lanes[0]
                .play,
            2874
        );
        assert_eq!(
            storage.get_latest_draft_meta().unwrap().unwrap().patch,
            "15.24.1"
        );
    }

    #[test]
    fn list_recent_draft_meta_returns_up_to_limit_patches_oldest_first() {
        use yumyum_core::{DraftMetaTable, LaneMetaChampion, Role};

        let storage = memory();
        let snapshots = [
            ("15.1", 100, 1u32),
            ("15.3", 300, 3),
            ("15.2", 200, 2),
            ("15.4", 400, 4),
        ];
        for (patch, updated_at_epoch, champion_id) in snapshots {
            storage
                .upsert_draft_meta(&DraftMetaTable {
                    patch: patch.into(),
                    updated_at_epoch,
                    lanes: vec![LaneMetaChampion {
                        champion_id,
                        champion_name: patch.into(),
                        role: Role::Mid,
                        win_rate: 0.5,
                        pick_rate: 0.1,
                        ban_rate: 0.05,
                        role_rate: 0.9,
                        kda: 2.0,
                        play: 100,
                        wins: 50,
                        tier: 3,
                        rank: 1,
                        is_rip: false,
                    }],
                })
                .unwrap();
        }

        let recent = storage.list_recent_draft_meta(3).unwrap();
        let patches: Vec<&str> = recent.iter().map(|table| table.patch.as_str()).collect();
        assert_eq!(patches, vec!["15.2", "15.3", "15.4"]);
        assert_eq!(recent[0].lanes[0].champion_id, 2);
        assert_eq!(recent[2].lanes[0].champion_id, 4);

        let all = storage.list_recent_draft_meta(10).unwrap();
        let all_patches: Vec<&str> = all.iter().map(|table| table.patch.as_str()).collect();
        assert_eq!(all_patches, vec!["15.1", "15.2", "15.3", "15.4"]);
        assert!(storage.list_recent_draft_meta(0).unwrap().is_empty());
    }

    #[test]
    fn cached_matches_round_trip_and_prune_to_the_cap() {
        let storage = memory();
        assert!(storage.get_cached_match("EUW1_1").unwrap().is_none());
        storage
            .upsert_cached_match("EUW1_1", Region::Euw1, "{\"id\":1}")
            .unwrap();
        storage
            .upsert_cached_match("EUW1_2", Region::Euw1, "{\"id\":2}")
            .unwrap();
        let batch = storage
            .get_cached_matches_batch(&[
                "EUW1_1".to_string(),
                "EUW1_2".to_string(),
                "missing".to_string(),
            ])
            .unwrap();
        assert_eq!(batch.get("EUW1_1").map(String::as_str), Some("{\"id\":1}"));
        assert_eq!(batch.get("EUW1_2").map(String::as_str), Some("{\"id\":2}"));
        assert!(!batch.contains_key("missing"));
        assert!(storage.get_cached_matches_batch(&[]).unwrap().is_empty());

        for index in 0..=2_500 {
            storage
                .upsert_cached_match(&format!("M{index:04}"), Region::Na1, "{}")
                .unwrap();
        }
        assert!(storage.get_cached_match("M0000").unwrap().is_none());
        assert_eq!(
            storage.get_cached_match("M0001").unwrap().as_deref(),
            Some("{}")
        );
        assert_eq!(
            storage.get_cached_match("M2500").unwrap().as_deref(),
            Some("{}")
        );
    }

    #[test]
    fn schema_v4_migrates_to_cached_matches() {
        let dir = TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("v4.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_meta (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    version INTEGER NOT NULL
                );
                INSERT INTO schema_meta (id, version) VALUES (1, 4);",
            )
            .unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.execute_batch(SCHEMA_V3).unwrap();
            conn.execute_batch(SCHEMA_V4).unwrap();
            conn.execute(
                "INSERT INTO app_config (id, json, updated_at) VALUES (1, '{}', 10)",
                [],
            )
            .unwrap();
        }
        let storage = Storage::open_path(&path).unwrap();
        assert_eq!(schema_version(&storage), 6);
        assert!(table_exists(&storage, "cached_matches"));
        assert!(table_exists(&storage, "draft_matrix_cache"));
        assert!(table_exists(&storage, "draft_matchup_cache"));
        assert_eq!(storage.load_config().unwrap(), AppConfig::default());
        storage
            .upsert_cached_match("KR_1", Region::Kr, "{\"migrated\":true}")
            .unwrap();
        assert_eq!(
            storage.get_cached_match("KR_1").unwrap().as_deref(),
            Some("{\"migrated\":true}")
        );
    }

    fn sample_matchup(champion_id: u32, role: Role) -> ChampionMatchupIntel {
        ChampionMatchupIntel {
            champion_id,
            role,
            damage_type: DamageType::Ap,
            weak_counters: Vec::new(),
            strong_counters: Vec::new(),
            synergies: Vec::new(),
        }
    }

    #[test]
    fn draft_matchup_cache_round_trips_per_patch_and_serves_stale_rows() {
        let storage = memory();
        let ahri = sample_matchup(103, Role::Mid);
        let syndra = sample_matchup(134, Role::Mid);
        assert!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.24.1", 86_400)
                .unwrap()
                .is_none()
        );
        assert!(
            storage
                .get_draft_matchup_stale("opgg|ahri-mid", "15.24.1")
                .unwrap()
                .is_none()
        );

        storage
            .upsert_draft_matchup("opgg|ahri-mid", "15.24.1", &ahri)
            .unwrap();
        assert_eq!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.24.1", 86_400)
                .unwrap()
                .unwrap(),
            ahri
        );
        assert!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.25.1", 86_400)
                .unwrap()
                .is_none(),
            "a different patch does not reuse this row"
        );
        assert!(
            storage
                .get_draft_matchup_stale("opgg|ahri-mid", "15.25.1")
                .unwrap()
                .is_none(),
            "stale reads stay on the requested patch"
        );
        assert!(
            storage
                .get_draft_matchup("opgg|syndra-mid", "15.24.1", 86_400)
                .unwrap()
                .is_none()
        );

        storage
            .upsert_draft_matchup("opgg|ahri-mid", "15.25.1", &syndra)
            .unwrap();
        assert_eq!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.24.1", 86_400)
                .unwrap()
                .unwrap(),
            ahri
        );
        assert_eq!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.25.1", 86_400)
                .unwrap()
                .unwrap(),
            syndra
        );

        {
            let conn = lock(&storage);
            conn.execute(
                "UPDATE draft_matchup_cache SET updated_at = ?1
                 WHERE cache_key = 'opgg|ahri-mid' AND patch = '15.24.1'",
                params![super::unix_secs() - 200_000],
            )
            .unwrap();
        }
        assert!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.24.1", 86_400)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            storage
                .get_draft_matchup_stale("opgg|ahri-mid", "15.24.1")
                .unwrap()
                .unwrap(),
            ahri
        );
        assert_eq!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.25.1", 86_400)
                .unwrap()
                .unwrap(),
            syndra,
            "expiring one patch leaves the other patch fresh"
        );

        let replaced = sample_matchup(103, Role::Support);
        storage
            .upsert_draft_matchup("opgg|ahri-mid", "15.24.1", &replaced)
            .unwrap();
        assert_eq!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.24.1", 86_400)
                .unwrap()
                .unwrap(),
            replaced
        );
    }

    #[test]
    fn schema_v5_migrates_to_draft_matchup_cache() {
        let dir = TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("v5.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_meta (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    version INTEGER NOT NULL
                );
                INSERT INTO schema_meta (id, version) VALUES (1, 5);",
            )
            .unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.execute_batch(SCHEMA_V3).unwrap();
            conn.execute_batch(SCHEMA_V4).unwrap();
            conn.execute_batch(SCHEMA_V5).unwrap();
            conn.execute(
                "INSERT INTO app_config (id, json, updated_at) VALUES (1, '{}', 10)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cached_matches (match_id, region, json, fetched_at)
                 VALUES ('KR_1', 'KR', '{\"kept\":true}', 10)",
                [],
            )
            .unwrap();
        }

        let storage = Storage::open_path(&path).unwrap();
        assert_eq!(schema_version(&storage), 6);
        assert!(table_exists(&storage, "draft_matchup_cache"));
        assert!(table_exists(&storage, "cached_matches"));
        assert_eq!(storage.load_config().unwrap(), AppConfig::default());
        assert_eq!(
            storage.get_cached_match("KR_1").unwrap().as_deref(),
            Some("{\"kept\":true}")
        );
        let intel = sample_matchup(103, Role::Mid);
        storage
            .upsert_draft_matchup("opgg|ahri-mid", "15.24.1", &intel)
            .unwrap();
        assert_eq!(
            storage
                .get_draft_matchup("opgg|ahri-mid", "15.24.1", 86_400)
                .unwrap()
                .unwrap(),
            intel
        );
    }
}
