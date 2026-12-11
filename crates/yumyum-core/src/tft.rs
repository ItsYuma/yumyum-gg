use serde::{Deserialize, Serialize};

/// Future-proof Teamfight Tactics domain structures.
/// Kept ultra-lightweight now so TFT comps, augment/item overlays, and TFT profiles
/// plug straight into YumYum.gg's storage, providers, and GPUI shell later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TftTraitSummary {
    pub name: String,
    pub num_units: u8,
    pub style: u8, // 0=none, 1=bronze, 2=silver, 3=gold, 4=chromatic
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TftUnit {
    pub character_id: String,
    pub tier: u8, // 1..3 star
    pub item_ids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TftComp {
    pub id: String,
    pub name: String,
    pub set_number: u32,
    pub avg_placement: f32,
    pub top4_rate: f32,
    pub win_rate: f32,
    pub units: Vec<TftUnit>,
    pub traits: Vec<TftTraitSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TftMatchSummary {
    pub match_id: String,
    pub placement: u8,
    pub level: u8,
    pub last_round: u8,
    pub gold_left: u32,
    pub duration_secs: u32,
    pub creation_epoch_ms: i64,
    pub units: Vec<TftUnit>,
    pub traits: Vec<TftTraitSummary>,
}
