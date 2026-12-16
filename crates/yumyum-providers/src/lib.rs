//! Hybrid pluggable data providers for YumYum.gg.
//!
//! [`OpggMcpProvider`] reads the official OP.GG MCP server.
//! [`RiotApiProvider`] reads the official Riot Games API when a developer key is set.
//! [`HybridProvider`] routes between them, the YumYum API, and RAM plus SQLite caches.
//! [`YumyumApiProvider`] reads `yumyum-server` and static analytics snapshots.
//! [`StubTftProvider`] keeps the TFT trait wired before comp data exists.

mod hybrid;
mod live_scheduler;
mod opgg_mcp;
mod riot_api;
mod tft;
mod util;
mod yumyum_api;

pub use hybrid::{
    BUILD_DISK_CACHE_TTL, BUILD_RAM_CACHE_TTL, BuildRoute, HybridProvider, LIVE_CACHE_TTL,
    LiveRoute, MAX_CACHED_BUILDS, MAX_CACHED_LIVE, MAX_CACHED_PROFILES, PROFILE_DISK_CACHE_TTL,
    PROFILE_RAM_CACHE_TTL, ProfileRoute, route_builds, route_live, route_profile,
};
pub use live_scheduler::{LiveDataSource, LiveFetchPlan, LiveFetchUpdate, run_live_fetch};
pub use opgg_mcp::{OpggMcpProvider, opgg_champion_slug, parse_opgg_compact_text};
pub use riot_api::{RiotApiError, RiotApiProvider};
pub use tft::StubTftProvider;
pub use yumyum_api::YumyumApiProvider;
