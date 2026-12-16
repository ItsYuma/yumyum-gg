//! Loopback Riot integration for YumYum.gg.
//!
//! LCU (lockfile, REST, websocket), the Live Client Data API, and Data Dragon.
//! Writes are limited to item sets, one rune page, champ-select spells, hover or
//! lock on the local action, and an ARAM bench swap.

mod ddragon;
mod lcd;
mod lcu;
mod runtime;

pub use ddragon::{DataDragonClient, parse_champion_catalog_json, parse_item_catalog_json};
pub use lcd::{LcdPoller, fingerprint_bytes, parse_allgamedata_bytes};
pub use lcu::{
    LcuClient, LcuCredentials, build_item_set_document, connect_lcu_ws, discover_lcu_credentials,
    discover_league_install_roots, league_install_roots_from_json, parse_lockfile,
    parse_ux_log_credentials, plan_summoner_spells, read_league_window_mode,
    read_league_window_mode_from_roots,
};
pub use runtime::spawn_riot_supervisor;
