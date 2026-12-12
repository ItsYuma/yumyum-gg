-- Production PostgreSQL schema matching yumyum-server's ServerStore.
-- The process itself uses SQLite. This database is the shared archive for a
-- multi-instance deployment: gzipped match bodies, profile documents, the
-- player directory, and the rank cache that enriches live games.

CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE TABLE IF NOT EXISTS match_archive (
    match_id TEXT PRIMARY KEY,
    region TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_gzip BYTEA NOT NULL,
    context_json TEXT NOT NULL,
    etag TEXT NOT NULL,
    stored_at BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS cached_profiles (
    cache_key TEXT PRIMARY KEY,
    payload_gzip BYTEA NOT NULL,
    etag TEXT NOT NULL,
    cache_control TEXT NOT NULL,
    status INTEGER NOT NULL,
    stored_at_ms BIGINT NOT NULL,
    fresh_ms BIGINT NOT NULL,
    swr_ms BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS player_directory (
    region TEXT NOT NULL,
    game_name TEXT NOT NULL,
    tag_line TEXT NOT NULL,
    puuid TEXT NOT NULL,
    game_name_lower TEXT NOT NULL,
    tag_line_lower TEXT NOT NULL,
    search_key TEXT NOT NULL,
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (region, game_name_lower, tag_line_lower)
);

-- Prefix autocomplete (`LIKE 'hide%'`) stays on a btree. pg_trgm covers the
-- contains-style queries a 1M-player directory otherwise table-scans.
CREATE INDEX IF NOT EXISTS player_directory_prefix
    ON player_directory (region, game_name_lower text_pattern_ops);
CREATE INDEX IF NOT EXISTS player_directory_search_trgm
    ON player_directory USING gin (search_key gin_trgm_ops);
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
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (puuid, queue_id)
);

CREATE INDEX IF NOT EXISTS player_ranks_region
    ON player_ranks (region, puuid);
