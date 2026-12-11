//! Hybrid pluggable data providers for YumYum.gg.
//!
//! [`UggProvider`] reads public U.GG build JSON and GraphQL profiles.
//! [`RiotApiProvider`] reads the official Riot Games API when a developer key is set.
//! [`HybridProvider`] routes between them and keeps a small in-memory TTL cache.
//! [`StubTftProvider`] keeps the TFT trait wired before comp data exists.

mod hybrid;
mod riot_api;
mod tft;
mod ugg;
mod util;

pub use hybrid::{
    BuildRoute, CACHE_TTL, HybridProvider, LiveRoute, MAX_CACHED_BUILDS, MAX_CACHED_PROFILES,
    ProfileRoute, route_builds, route_live, route_profile,
};
pub use riot_api::RiotApiProvider;
pub use tft::StubTftProvider;
pub use ugg::{
    UggBuildCandidate, UggProvider, UggTupleSamples, decode_ugg_overview_tuple, is_boot_item,
    is_insufficient_ugg_sample, select_ugg_builds, ugg_tuple_samples,
};
