use crate::{GameId, Region};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OverlayDisplayMode {
    #[default]
    Always,
    Hold,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    #[default]
    NeonPink,
    Emerald,
    ObsidianGold,
    HextechBlue,
    CrimsonEmber,
}

impl ThemeId {
    pub const ALL: &'static [Self] = &[
        Self::NeonPink,
        Self::Emerald,
        Self::ObsidianGold,
        Self::HextechBlue,
        Self::CrimsonEmber,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::NeonPink => "Neon Pink",
            Self::Emerald => "Emerald",
            Self::ObsidianGold => "Obsidian Gold",
            Self::HextechBlue => "Hextech Blue",
            Self::CrimsonEmber => "Crimson",
        }
    }

    pub const fn swatch_hex(self) -> u32 {
        match self {
            Self::NeonPink => 0xFF2E93,
            Self::Emerald => 0x10B981,
            Self::ObsidianGold => 0xE8B84A,
            Self::HextechBlue => 0x3B82F6,
            Self::CrimsonEmber => 0xF43F5E,
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::NeonPink => 0,
            Self::Emerald => 1,
            Self::ObsidianGold => 2,
            Self::HextechBlue => 3,
            Self::CrimsonEmber => 4,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Emerald,
            2 => Self::ObsidianGold,
            3 => Self::HextechBlue,
            4 => Self::CrimsonEmber,
            _ => Self::NeonPink,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DataSourceMode {
    #[default]
    Hybrid,
    RiotOfficialOnly,
    /// Official OP.GG MCP (`https://mcp-api.op.gg/mcp`).
    ///
    /// `ugg_public_only` is accepted so configs already stored in `yumyum.db`
    /// deserialize after the U.GG provider was removed.
    #[serde(alias = "ugg_public_only")]
    OpggMcpOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub active_game: GameId,
    pub default_region: Region,
    pub theme: ThemeId,
    pub data_source_mode: DataSourceMode,
    /// Optional user-supplied Riot Games Developer API key (used by Hybrid / RiotOfficialOnly).
    pub riot_api_key: Option<String>,
    /// Last detected or searched player Riot ID.
    pub last_riot_name: Option<String>,
    pub last_riot_tag: Option<String>,

    // Performance & Game Mode
    /// Drop main desktop window GPU surface during InProgress matches to minimize RAM & VRAM.
    pub hibernate_main_window_in_game: bool,
    /// LCD polling interval in milliseconds (default 250ms; higher = even lower CPU).
    pub lcd_poll_interval_ms: u64,

    // In-Game Overlays
    pub overlays_enabled: bool,
    pub gold_diff_enabled: bool,
    pub gold_diff_mode: OverlayDisplayMode,
    pub build_overlay_enabled: bool,
    pub build_overlay_mode: OverlayDisplayMode,
    pub overlay_opacity: f32,
    /// Scoreboard alignment calibration (reference 1080p coordinates scaled by game height).
    pub scoreboard_scale: f32,
    pub scoreboard_offset_x: i32,
    pub scoreboard_offset_y: i32,
    pub scoreboard_first_row_y: f32,
    pub scoreboard_row_step: f32,
    pub scoreboard_left_col_x: f32,
    pub scoreboard_right_col_x: f32,

    // LCU auto-import. Flash D/F follows the player's key preference.
    pub auto_import_runes: bool,
    pub auto_import_items: bool,
    pub auto_import_spells: bool,
    pub flash_on_f: bool,
    pub swap_other_spells: bool,
    /// OP.GG rank bucket for default builds (17 = emerald_plus, 8 = all tiers).
    pub build_rank_bucket: u8,

    /// Switch to the Draft tab when champ select starts on League.
    pub draft_auto_switch: bool,
    /// Show hovered champions on draft seats, not only locked picks.
    pub draft_show_hover_picks: bool,
    /// Mastery floor for pick suggestions. `0` shows every champion.
    pub draft_min_mastery: u8,
    /// Champion ids that bypass the mastery floor and the off-meta filter.
    pub draft_champion_pool: Vec<u32>,
    /// Champion ids used when the ban list filter is on.
    pub draft_ban_list: Vec<u32>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_game: GameId::Lol,
            default_region: Region::Euw1,
            theme: ThemeId::NeonPink,
            data_source_mode: DataSourceMode::Hybrid,
            riot_api_key: None,
            last_riot_name: None,
            last_riot_tag: None,
            hibernate_main_window_in_game: true,
            lcd_poll_interval_ms: 250,
            overlays_enabled: true,
            gold_diff_enabled: true,
            gold_diff_mode: OverlayDisplayMode::Hold,
            build_overlay_enabled: true,
            build_overlay_mode: OverlayDisplayMode::Hold,
            overlay_opacity: 0.92,
            scoreboard_scale: 1.0,
            scoreboard_offset_x: 0,
            scoreboard_offset_y: 0,
            scoreboard_first_row_y: 46.0,
            scoreboard_row_step: 74.0,
            scoreboard_left_col_x: 86.0,
            scoreboard_right_col_x: 598.0,
            auto_import_runes: false,
            auto_import_items: false,
            auto_import_spells: false,
            flash_on_f: false,
            swap_other_spells: false,
            build_rank_bucket: 17, // emerald_plus
            draft_auto_switch: true,
            draft_show_hover_picks: true,
            draft_min_mastery: 0,
            draft_champion_pool: Vec::new(),
            draft_ban_list: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, DataSourceMode};

    #[test]
    fn opgg_mode_accepts_the_legacy_ugg_config_name() {
        let legacy: AppConfig =
            serde_json::from_str(r#"{"data_source_mode":"ugg_public_only"}"#).unwrap();
        assert_eq!(legacy.data_source_mode, DataSourceMode::OpggMcpOnly);

        let current: AppConfig =
            serde_json::from_str(r#"{"data_source_mode":"opgg_mcp_only"}"#).unwrap();
        assert_eq!(current.data_source_mode, DataSourceMode::OpggMcpOnly);

        let json = serde_json::to_value(DataSourceMode::OpggMcpOnly).unwrap();
        assert_eq!(json, serde_json::json!("opgg_mcp_only"));
    }
}
