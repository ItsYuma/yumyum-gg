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
    #[serde(alias = "neon_pink")]
    Graphite,
    #[serde(alias = "obsidian_gold")]
    Atelier,
    #[serde(alias = "hextech_blue")]
    Nordic,
    #[serde(alias = "emerald")]
    Matcha,
    #[serde(alias = "crimson_ember")]
    Paper,
}

impl ThemeId {
    pub const ALL: &'static [Self] = &[
        Self::Graphite,
        Self::Atelier,
        Self::Nordic,
        Self::Matcha,
        Self::Paper,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Graphite => "Graphite",
            Self::Atelier => "Atelier",
            Self::Nordic => "Nordic",
            Self::Matcha => "Matcha",
            Self::Paper => "Paper",
        }
    }

    pub const fn swatch_hex(self) -> u32 {
        match self {
            Self::Graphite => 0xE4E4E7,
            Self::Atelier => 0xD97742,
            Self::Nordic => 0x6CB2EB,
            Self::Matcha => 0x7FB08C,
            Self::Paper => 0xE7E5E0,
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Graphite => 0,
            Self::Atelier => 1,
            Self::Nordic => 2,
            Self::Matcha => 3,
            Self::Paper => 4,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Atelier,
            2 => Self::Nordic,
            3 => Self::Matcha,
            4 => Self::Paper,
            _ => Self::Graphite,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProfileWinColor {
    #[default]
    ElectricBlue,
    Green,
    Yellow,
}

impl ProfileWinColor {
    pub const ALL: &'static [Self] = &[Self::ElectricBlue, Self::Green, Self::Yellow];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ElectricBlue => "Electric Blue",
            Self::Green => "Green",
            Self::Yellow => "Yellow",
        }
    }

    pub const fn swatch_hex(self) -> u32 {
        match self {
            Self::ElectricBlue => 0x00A8FF,
            Self::Green => 0x34D399,
            Self::Yellow => 0xFACC15,
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::ElectricBlue => 0,
            Self::Green => 1,
            Self::Yellow => 2,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Green,
            2 => Self::Yellow,
            _ => Self::ElectricBlue,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProfileLossColor {
    #[default]
    Red,
    NeonPink,
    Purple,
}

impl ProfileLossColor {
    pub const ALL: &'static [Self] = &[Self::Red, Self::NeonPink, Self::Purple];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::NeonPink => "Neon Pink",
            Self::Purple => "Purple",
        }
    }

    pub const fn swatch_hex(self) -> u32 {
        match self {
            Self::Red => 0xFF5D6C,
            Self::NeonPink => 0xFF2E93,
            Self::Purple => 0xA855F7,
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Red => 0,
            Self::NeonPink => 1,
            Self::Purple => 2,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::NeonPink,
            2 => Self::Purple,
            _ => Self::Red,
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
    /// YumYum's own analytics API. Snapshots are served from `yumyum_api_url`
    /// or from `analytics_base_url` when the desktop app is not talking to the API.
    YumyumApiOnly,
}

/// How the Live roster overlay appears over League.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LiveOverlayMode {
    #[default]
    Hold,
    Toggle,
    Never,
}

/// A global hotkey chord. The default is Ctrl+Shift+L.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyChord {
    #[serde(default = "default_true")]
    pub ctrl: bool,
    #[serde(default = "default_true")]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default = "default_hotkey_key")]
    pub key: char,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyReject {
    AltX,
    Reserved,
    NeedsModifier,
    EmptyKey,
}

fn default_true() -> bool {
    true
}

fn default_hotkey_key() -> char {
    'L'
}

fn default_live_overlay_scale() -> f32 {
    1.0
}

impl Default for HotkeyChord {
    fn default() -> Self {
        Self {
            ctrl: true,
            shift: true,
            alt: false,
            key: 'L',
        }
    }
}

impl HotkeyChord {
    pub fn display(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        parts.push(self.key.to_ascii_uppercase().to_string());
        parts.join("+")
    }

    pub fn validate(self) -> Result<Self, HotkeyReject> {
        let key = self.key.to_ascii_uppercase();
        if !key.is_ascii_alphanumeric() {
            return Err(HotkeyReject::EmptyKey);
        }
        if self.alt && !self.ctrl && !self.shift && key == 'X' {
            return Err(HotkeyReject::AltX);
        }
        if !self.ctrl && !self.shift && !self.alt {
            return Err(HotkeyReject::NeedsModifier);
        }
        let reserved = [
            (true, false, false, 'G'),
            (true, false, false, 'K'),
            (true, true, false, 'Y'),
        ];
        if reserved.contains(&(self.ctrl, self.shift, self.alt, key)) {
            return Err(HotkeyReject::Reserved);
        }
        Ok(Self { key, ..self })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub active_game: GameId,
    pub default_region: Region,
    pub theme: ThemeId,
    pub profile_win_color: ProfileWinColor,
    pub profile_loss_color: ProfileLossColor,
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
    /// Win-probability pill on the gold diff overlay.
    #[serde(default = "default_enabled")]
    pub show_live_win_prob_overlay: bool,
    /// CS, gold, kill participation, and vision strip on the build advisor.
    #[serde(default = "default_enabled")]
    pub show_live_benchmark_overlay: bool,
    /// Skill-up and trinket swap pills on the build advisor.
    #[serde(default = "default_enabled")]
    pub show_skill_trinket_overlay: bool,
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
    /// Switch to the Post-Game tab when a League match ends.
    #[serde(default = "default_enabled")]
    pub post_game_auto_switch: bool,
    /// Show hovered champions on draft seats, not only locked picks.
    pub draft_show_hover_picks: bool,
    /// Mastery floor for pick suggestions. `0` shows every champion.
    pub draft_min_mastery: u8,
    /// Champion ids that bypass the mastery floor and the off-meta filter.
    pub draft_champion_pool: Vec<u32>,
    /// Champion ids used when the ban list filter is on.
    pub draft_ban_list: Vec<u32>,
    /// Gzip JSON draft matrix published with the desktop app, or a custom URL.
    #[serde(default = "default_draft_matrix_url")]
    pub draft_matrix_url: String,
    /// Base URL of the YumYum API. Empty means it is not configured yet.
    #[serde(default)]
    pub yumyum_api_url: String,
    /// Bearer token for the YumYum API, when that deployment requires one.
    #[serde(default)]
    pub yumyum_api_token: Option<String>,
    /// Optional static CDN or GitHub release base for `meta-latest.json.gz`,
    /// `builds-latest.json.gz`, and `matchups-latest.json.gz`.
    #[serde(default)]
    pub analytics_base_url: String,

    /// Live roster overlay. Off only when the player turns it off.
    #[serde(default = "default_enabled")]
    pub live_overlay_enabled: bool,
    #[serde(default)]
    pub live_overlay_mode: LiveOverlayMode,
    #[serde(default)]
    pub live_overlay_hotkey: HotkeyChord,
    #[serde(default = "default_live_overlay_scale")]
    pub live_overlay_scale: f32,
}

pub fn default_draft_matrix_url() -> String {
    "https://github.com/ItsYuma/yumyum-gg/releases/download/draft-matrix/draft-matrix-latest.json.gz"
        .to_string()
}

fn default_enabled() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_game: GameId::Lol,
            default_region: Region::Euw1,
            theme: ThemeId::Graphite,
            profile_win_color: ProfileWinColor::ElectricBlue,
            profile_loss_color: ProfileLossColor::Red,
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
            show_live_win_prob_overlay: true,
            show_live_benchmark_overlay: true,
            show_skill_trinket_overlay: true,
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
            post_game_auto_switch: true,
            draft_show_hover_picks: true,
            draft_min_mastery: 0,
            draft_champion_pool: Vec::new(),
            draft_ban_list: Vec::new(),
            draft_matrix_url: default_draft_matrix_url(),
            yumyum_api_url: String::new(),
            yumyum_api_token: None,
            analytics_base_url: String::new(),
            live_overlay_enabled: true,
            live_overlay_mode: LiveOverlayMode::Hold,
            live_overlay_hotkey: HotkeyChord::default(),
            live_overlay_scale: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, DataSourceMode, ThemeId};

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

    #[test]
    fn profile_win_and_loss_colors_default_and_roundtrip() {
        let cfg: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.profile_win_color, super::ProfileWinColor::ElectricBlue);
        assert_eq!(cfg.profile_loss_color, super::ProfileLossColor::Red);
        assert!(cfg.post_game_auto_switch);
        assert!(cfg.draft_auto_switch);
        assert_eq!(cfg.draft_matrix_url, super::default_draft_matrix_url());

        let disabled: AppConfig =
            serde_json::from_str(r#"{"post_game_auto_switch":false}"#).unwrap();
        assert!(!disabled.post_game_auto_switch);

        for color in super::ProfileWinColor::ALL {
            assert_eq!(super::ProfileWinColor::from_u8(color.to_u8()), *color);
        }
        for color in super::ProfileLossColor::ALL {
            assert_eq!(super::ProfileLossColor::from_u8(color.to_u8()), *color);
        }
    }

    #[test]
    fn theme_ids_roundtrip_and_accept_legacy_names() {
        assert_eq!(ThemeId::default(), ThemeId::Graphite);
        assert_eq!(AppConfig::default().theme, ThemeId::Graphite);

        let expected = [
            (ThemeId::Graphite, "Graphite", 0xE4E4E7_u32, 0_u8),
            (ThemeId::Atelier, "Atelier", 0xD97742, 1),
            (ThemeId::Nordic, "Nordic", 0x6CB2EB, 2),
            (ThemeId::Matcha, "Matcha", 0x7FB08C, 3),
            (ThemeId::Paper, "Paper", 0xE7E5E0, 4),
        ];
        assert_eq!(ThemeId::ALL, &expected.map(|(id, ..)| id));
        for (theme, label, swatch, byte) in expected {
            assert_eq!(theme.label(), label);
            assert_eq!(theme.swatch_hex(), swatch);
            assert_eq!(theme.to_u8(), byte);
            assert_eq!(ThemeId::from_u8(byte), theme);
        }

        let legacy = [
            ("neon_pink", ThemeId::Graphite),
            ("graphite", ThemeId::Graphite),
            ("obsidian_gold", ThemeId::Atelier),
            ("atelier", ThemeId::Atelier),
            ("hextech_blue", ThemeId::Nordic),
            ("nordic", ThemeId::Nordic),
            ("emerald", ThemeId::Matcha),
            ("matcha", ThemeId::Matcha),
            ("crimson_ember", ThemeId::Paper),
            ("paper", ThemeId::Paper),
        ];
        for (name, theme) in legacy {
            let cfg: AppConfig = serde_json::from_str(&format!(r#"{{"theme":"{name}"}}"#)).unwrap();
            assert_eq!(cfg.theme, theme);
        }

        let json = serde_json::to_value(ThemeId::Graphite).unwrap();
        assert_eq!(json, serde_json::json!("graphite"));
    }

    #[test]
    fn yumyum_api_config_defaults_and_legacy_json_still_loads() {
        let legacy: AppConfig = serde_json::from_str(
            r#"{"data_source_mode":"hybrid","build_rank_bucket":8,"draft_matrix_url":"https://example.test/matrix.json.gz"}"#,
        )
        .unwrap();
        assert_eq!(legacy.data_source_mode, DataSourceMode::Hybrid);
        assert_eq!(legacy.build_rank_bucket, 8);
        assert_eq!(
            legacy.draft_matrix_url,
            "https://example.test/matrix.json.gz"
        );
        assert_eq!(legacy.yumyum_api_url, "");
        assert!(legacy.yumyum_api_token.is_none());
        assert_eq!(legacy.analytics_base_url, "");
        assert_eq!(AppConfig::default().yumyum_api_url, "");
        assert!(AppConfig::default().yumyum_api_token.is_none());
        assert_eq!(AppConfig::default().analytics_base_url, "");

        let configured: AppConfig = serde_json::from_str(
            r#"{"data_source_mode":"yumyum_api_only","yumyum_api_url":"http://127.0.0.1:8080","yumyum_api_token":"secret","analytics_base_url":"https://cdn.example/analytics"}"#,
        )
        .unwrap();
        assert_eq!(configured.data_source_mode, DataSourceMode::YumyumApiOnly);
        assert_eq!(configured.yumyum_api_url, "http://127.0.0.1:8080");
        assert_eq!(configured.yumyum_api_token.as_deref(), Some("secret"));
        assert_eq!(
            configured.analytics_base_url,
            "https://cdn.example/analytics"
        );
        let encoded = serde_json::to_value(DataSourceMode::YumyumApiOnly).unwrap();
        assert_eq!(encoded, serde_json::json!("yumyum_api_only"));
    }

    #[test]
    fn live_overlay_toggles_default_on_and_accept_explicit_false() {
        let cfg = AppConfig::default();
        assert!(cfg.show_live_win_prob_overlay);
        assert!(cfg.show_live_benchmark_overlay);
        assert!(cfg.show_skill_trinket_overlay);

        let legacy: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(legacy.show_live_win_prob_overlay);
        assert!(legacy.show_live_benchmark_overlay);
        assert!(legacy.show_skill_trinket_overlay);

        let off: AppConfig = serde_json::from_str(
            r#"{"show_live_win_prob_overlay":false,"show_live_benchmark_overlay":false,"show_skill_trinket_overlay":false}"#,
        )
        .unwrap();
        assert!(!off.show_live_win_prob_overlay);
        assert!(!off.show_live_benchmark_overlay);
        assert!(!off.show_skill_trinket_overlay);
    }

    #[test]
    fn live_overlay_hotkey_defaults_and_rejects_collisions() {
        let cfg: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(cfg.live_overlay_enabled);
        assert_eq!(cfg.live_overlay_mode, super::LiveOverlayMode::Hold);
        assert_eq!(cfg.live_overlay_hotkey.display(), "Ctrl+Shift+L");
        assert!((cfg.live_overlay_scale - 1.0).abs() < f32::EPSILON);
        assert!(cfg.live_overlay_hotkey.validate().is_ok());

        let alt_x = super::HotkeyChord {
            ctrl: false,
            shift: false,
            alt: true,
            key: 'x',
        };
        assert_eq!(alt_x.validate(), Err(super::HotkeyReject::AltX));
        for (ctrl, shift, alt, key) in [
            (true, false, false, 'G'),
            (true, false, false, 'K'),
            (true, true, false, 'Y'),
        ] {
            let chord = super::HotkeyChord {
                ctrl,
                shift,
                alt,
                key,
            };
            assert_eq!(chord.validate(), Err(super::HotkeyReject::Reserved));
        }
    }
}
