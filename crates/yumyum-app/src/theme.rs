//! shadcn/ui semantic color tokens with five material themes.
//!
//! Graphite (default) is a neutral architectural dark. Atelier is warm espresso
//! and terracotta. Nordic is foggy slate and glacier blue. Matcha is deep moss
//! and sage. Paper is a warm alabaster light theme. Chroma stays in the primary
//! accent, status colors, and focus ring. KDA and win-rate colors keep U.GG's
//! readability bands. Order and Chaos inks darken on Paper so they stay legible
//! on light surfaces.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{Rgba, rgb};
use yumyum_core::{ProfileLossColor, ProfileWinColor, ThemeId, TierGrade};

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);
static PROFILE_WIN_COLOR: AtomicU8 = AtomicU8::new(0);
static PROFILE_LOSS_COLOR: AtomicU8 = AtomicU8::new(0);
static MONO_FONT: OnceLock<&'static str> = OnceLock::new();

pub const BLUE_ORDER: u32 = 0x4C9DFF;
pub const RED_CHAOS: u32 = 0xFF5D6C;
/// Same azure as [`BLUE_ORDER`], darkened so it clears body text on Paper.
const BLUE_ORDER_INK: u32 = 0x29568C;
/// Same coral as [`RED_CHAOS`], darkened so it clears body text on Paper.
const RED_CHAOS_INK: u32 = 0x993740;
/// Fixed gold for high-tier win rates and S+ accents.
const GOLD_DARK: u32 = 0xF5C542;
const GOLD_PAPER: u32 = 0x8A5A00;
/// Near-black ink on [`GOLD_DARK`]. White on that gold misses 4.5:1.
const GOLD_FG_DARK: u32 = 0x0E1014;
/// White ink on [`GOLD_PAPER`]. The dark ink misses 4.5:1 on that gold.
const GOLD_FG_PAPER: u32 = 0xFFFFFF;
/// Shared caption-button hover. Not a theme palette field.
const WINDOW_CLOSE_HOVER_BG: u32 = 0xC42B1C;
const WINDOW_CLOSE_HOVER_FG: u32 = 0xFFFFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub id: ThemeId,
    pub background: u32,
    pub foreground: u32,
    pub card: u32,
    pub card_foreground: u32,
    pub secondary: u32,
    pub secondary_foreground: u32,
    pub muted: u32,
    pub muted_foreground: u32,
    pub subtle_foreground: u32,
    pub accent: u32,
    pub accent_foreground: u32,
    pub primary: u32,
    pub primary_solid: u32,
    pub primary_foreground: u32,
    pub destructive: u32,
    pub destructive_foreground: u32,
    pub positive: u32,
    pub warning: u32,
    pub border: u32,
    pub input: u32,
    pub ring: u32,
}

impl ThemePalette {
    pub const fn for_theme(id: ThemeId) -> Self {
        match id {
            ThemeId::Graphite => Self {
                id,
                background: 0x0E1014,
                foreground: 0xF2F4F8,
                card: 0x15181F,
                card_foreground: 0xF2F4F8,
                secondary: 0x1B1F28,
                secondary_foreground: 0xE1E5EC,
                muted: 0x11141A,
                muted_foreground: 0x9AA1B0,
                subtle_foreground: 0x6B7282,
                accent: 0x232833,
                accent_foreground: 0xF2F4F8,
                primary: 0x3B82F6,
                primary_solid: 0x2563EB,
                primary_foreground: 0xFFFFFF,
                destructive: 0xE5484D,
                destructive_foreground: 0x09090B,
                positive: 0x34D399,
                warning: 0xEAB308,
                border: 0x2A2F3A,
                input: 0x2A2F3A,
                ring: 0x3B82F6,
            },
            ThemeId::Atelier => Self {
                id,
                background: 0x131110,
                foreground: 0xF5F1EB,
                card: 0x1A1715,
                card_foreground: 0xF5F1EB,
                secondary: 0x231F1C,
                secondary_foreground: 0xE6DDD2,
                muted: 0x1E1A18,
                muted_foreground: 0x9C9288,
                subtle_foreground: 0x6E655D,
                accent: 0x2D2723,
                accent_foreground: 0xF5F1EB,
                primary: 0xD97742,
                primary_solid: 0xD97742,
                primary_foreground: 0x140E0A,
                destructive: 0xDC5A5A,
                destructive_foreground: 0x140E0A,
                positive: 0x52B788,
                warning: 0xE0A458,
                border: 0x302A25,
                input: 0x302A25,
                ring: 0xD97742,
            },
            ThemeId::Nordic => Self {
                id,
                background: 0x0E1217,
                foreground: 0xECF1F7,
                card: 0x141A21,
                card_foreground: 0xECF1F7,
                secondary: 0x1C242E,
                secondary_foreground: 0xD5DEE9,
                muted: 0x171E27,
                muted_foreground: 0x8998AB,
                subtle_foreground: 0x5E6B7B,
                accent: 0x232E3B,
                accent_foreground: 0xECF1F7,
                primary: 0x6CB2EB,
                primary_solid: 0x6CB2EB,
                primary_foreground: 0x0A131C,
                destructive: 0xE06C75,
                destructive_foreground: 0x0A131C,
                positive: 0x4EC99B,
                warning: 0xE5B567,
                border: 0x25303D,
                input: 0x25303D,
                ring: 0x6CB2EB,
            },
            ThemeId::Matcha => Self {
                id,
                background: 0x0D110F,
                foreground: 0xEEF3EF,
                card: 0x131916,
                card_foreground: 0xEEF3EF,
                secondary: 0x1B231F,
                secondary_foreground: 0xD7E3DB,
                muted: 0x161D19,
                muted_foreground: 0x8A9B90,
                subtle_foreground: 0x5F6E64,
                accent: 0x232D28,
                accent_foreground: 0xEEF3EF,
                primary: 0x7FB08C,
                primary_solid: 0x7FB08C,
                primary_foreground: 0x0A120D,
                destructive: 0xDF6368,
                destructive_foreground: 0x0A120D,
                positive: 0x57C48B,
                warning: 0xDFB15B,
                border: 0x25312A,
                input: 0x25312A,
                ring: 0x7FB08C,
            },
            ThemeId::Paper => Self {
                id,
                background: 0xF4F3EF,
                foreground: 0x18181B,
                card: 0xFFFFFF,
                card_foreground: 0x18181B,
                secondary: 0xEBE9E3,
                secondary_foreground: 0x27272A,
                muted: 0xEFECE6,
                muted_foreground: 0x68665E,
                subtle_foreground: 0x8A877E,
                accent: 0xE2DFD7,
                accent_foreground: 0x18181B,
                primary: 0x18181B,
                primary_solid: 0x18181B,
                primary_foreground: 0xFAFAFA,
                destructive: 0xDC2626,
                destructive_foreground: 0xFFFFFF,
                positive: 0x15803D,
                warning: 0xB45309,
                border: 0xDDDAD2,
                input: 0xD4D0C7,
                ring: 0x52525B,
            },
        }
    }
}

pub fn set_active_theme(id: ThemeId) {
    ACTIVE_THEME.store(id.to_u8(), Ordering::Release);
}

pub fn active_theme() -> ThemeId {
    ThemeId::from_u8(ACTIVE_THEME.load(Ordering::Acquire))
}

pub fn set_profile_win_color(color: ProfileWinColor) {
    PROFILE_WIN_COLOR.store(color.to_u8(), Ordering::Release);
}

pub fn profile_win_color() -> ProfileWinColor {
    ProfileWinColor::from_u8(PROFILE_WIN_COLOR.load(Ordering::Acquire))
}

pub fn profile_win_hex() -> u32 {
    profile_win_color().swatch_hex()
}

pub fn profile_win() -> Rgba {
    rgb(profile_win_hex())
}

pub fn set_profile_loss_color(color: ProfileLossColor) {
    PROFILE_LOSS_COLOR.store(color.to_u8(), Ordering::Release);
}

pub fn profile_loss_color() -> ProfileLossColor {
    ProfileLossColor::from_u8(PROFILE_LOSS_COLOR.load(Ordering::Acquire))
}

pub fn profile_loss_hex() -> u32 {
    profile_loss_color().swatch_hex()
}

pub fn profile_loss() -> Rgba {
    rgb(profile_loss_hex())
}

pub fn palette() -> ThemePalette {
    ThemePalette::for_theme(active_theme())
}

#[allow(dead_code)]
pub fn palette_for(id: ThemeId) -> ThemePalette {
    ThemePalette::for_theme(id)
}

// shadcn/ui semantic color accessors
pub fn background() -> Rgba {
    rgb(palette().background)
}

pub fn foreground() -> Rgba {
    rgb(palette().foreground)
}

pub fn card_bg() -> Rgba {
    rgb(palette().card)
}

pub fn card_fg() -> Rgba {
    rgb(palette().card_foreground)
}

pub fn secondary() -> Rgba {
    rgb(palette().secondary)
}

#[allow(dead_code)]
pub fn secondary_fg() -> Rgba {
    rgb(palette().secondary_foreground)
}

pub fn muted_bg() -> Rgba {
    rgb(palette().muted)
}

pub fn muted_fg() -> Rgba {
    rgb(palette().muted_foreground)
}

pub fn subtle_fg() -> Rgba {
    rgb(palette().subtle_foreground)
}

pub fn accent() -> Rgba {
    rgb(palette().accent)
}

#[allow(dead_code)]
pub fn accent_fg() -> Rgba {
    rgb(palette().accent_foreground)
}

pub fn primary() -> Rgba {
    rgb(palette().primary)
}

pub fn primary_solid() -> Rgba {
    rgb(palette().primary_solid)
}

pub fn set_mono_font(family: &'static str) {
    let _ = MONO_FONT.set(family);
}

pub fn mono() -> &'static str {
    MONO_FONT.get().copied().unwrap_or("Consolas")
}

#[allow(dead_code)]
pub fn primary_fg() -> Rgba {
    rgb(palette().primary_foreground)
}

#[allow(dead_code)]
pub fn destructive() -> Rgba {
    rgb(palette().destructive)
}

#[allow(dead_code)]
pub fn destructive_fg() -> Rgba {
    rgb(palette().destructive_foreground)
}

/// Label ink on a destructive fill.
///
/// Each theme's `destructive_foreground` clears 4.5:1. White misses the bright
/// reds, and a single dark ink (`0x09090B`) misses Paper.
pub fn on_destructive() -> Rgba {
    rgb(on_destructive_hex_for(active_theme()))
}

fn on_destructive_hex_for(id: ThemeId) -> u32 {
    ThemePalette::for_theme(id).destructive_foreground
}

/// Black dimmer. `opacity` is clamped to `0.0..=1.0`.
pub fn scrim_bg(opacity: f32) -> Rgba {
    with_alpha(0x000000, opacity)
}

/// Ink and glyphs drawn on [`scrim_bg`].
pub fn on_scrim() -> Rgba {
    rgb(0xFFFFFF)
}

pub fn window_close_hover_bg() -> Rgba {
    rgb(WINDOW_CLOSE_HOVER_BG)
}

pub fn window_close_hover_fg() -> Rgba {
    rgb(WINDOW_CLOSE_HOVER_FG)
}

/// Thumb on a switch track.
pub fn switch_thumb() -> Rgba {
    rgb(0xFFFFFF)
}

#[allow(dead_code)]
pub fn input_border() -> Rgba {
    rgb(palette().input)
}

pub fn ring() -> Rgba {
    rgb(palette().ring)
}

pub fn with_alpha(hex: u32, opacity: f32) -> Rgba {
    let mut color = rgb(hex);
    color.a = opacity.clamp(0.0, 1.0);
    color
}

// Existing semantic helpers routed dynamically through active theme palette
pub fn canvas() -> Rgba {
    background()
}

#[allow(dead_code)]
pub fn surface() -> Rgba {
    card_bg()
}

pub fn elevated() -> Rgba {
    secondary()
}

pub fn border() -> Rgba {
    rgb(palette().border)
}

fn light_surface(id: ThemeId) -> bool {
    matches!(id, ThemeId::Paper)
}

/// Quiet hairline for separators. Paper uses black at 8%; dark themes use white at 8%.
pub fn border_subtle() -> Rgba {
    border_subtle_for(active_theme())
}

fn border_subtle_for(id: ThemeId) -> Rgba {
    if light_surface(id) {
        with_alpha(0x000000, 0.08)
    } else {
        with_alpha(0xFFFFFF, 0.08)
    }
}

/// Neutral 1px edge for avatars and images. Paper uses black at 10%; dark themes use white at 12%.
pub fn image_outline() -> Rgba {
    image_outline_for(active_theme())
}

fn image_outline_for(id: ThemeId) -> Rgba {
    if light_surface(id) {
        with_alpha(0x000000, 0.10)
    } else {
        with_alpha(0xFFFFFF, 0.12)
    }
}

pub fn text_primary() -> Rgba {
    foreground()
}

pub fn text_muted() -> Rgba {
    muted_fg()
}

pub fn blue_order_hex() -> u32 {
    blue_order_hex_for(active_theme())
}

fn blue_order_hex_for(id: ThemeId) -> u32 {
    if light_surface(id) {
        BLUE_ORDER_INK
    } else {
        BLUE_ORDER
    }
}

pub fn red_chaos_hex() -> u32 {
    red_chaos_hex_for(active_theme())
}

fn red_chaos_hex_for(id: ThemeId) -> u32 {
    if light_surface(id) {
        RED_CHAOS_INK
    } else {
        RED_CHAOS
    }
}

pub fn blue_order() -> Rgba {
    rgb(blue_order_hex())
}

pub fn red_chaos() -> Rgba {
    rgb(red_chaos_hex())
}

pub fn gold() -> Rgba {
    rgb(gold_hex())
}

pub fn gold_hex() -> u32 {
    gold_hex_for(active_theme())
}

fn gold_hex_for(id: ThemeId) -> u32 {
    if light_surface(id) {
        GOLD_PAPER
    } else {
        GOLD_DARK
    }
}

/// Ink for labels and icons placed on [`gold`].
///
/// Dark themes use near-black. Paper uses white. Either ink fails 4.5:1 on the
/// other gold.
pub fn gold_fg() -> Rgba {
    rgb(gold_fg_hex_for(active_theme()))
}

fn gold_fg_hex_for(id: ThemeId) -> u32 {
    if light_surface(id) {
        GOLD_FG_PAPER
    } else {
        GOLD_FG_DARK
    }
}

pub fn gold_accent() -> Rgba {
    gold()
}

pub fn positive() -> Rgba {
    rgb(palette().positive)
}

pub fn green_win() -> Rgba {
    positive()
}

pub fn amber_warn() -> Rgba {
    rgb(palette().warning)
}

pub fn win_tint() -> Rgba {
    with_alpha(profile_win_hex(), 0.12)
}

pub fn win_tint_hover() -> Rgba {
    with_alpha(profile_win_hex(), 0.16)
}

pub fn loss_tint() -> Rgba {
    with_alpha(profile_loss_hex(), 0.12)
}

pub fn loss_tint_hover() -> Rgba {
    with_alpha(profile_loss_hex(), 0.16)
}

pub fn remake_tint() -> Rgba {
    with_alpha(palette().warning, 0.10)
}

pub fn remake_tint_hover() -> Rgba {
    with_alpha(palette().warning, 0.14)
}

pub fn outcome_ink(win: bool, remake: bool) -> Rgba {
    if remake {
        amber_warn()
    } else if win {
        profile_win()
    } else {
        profile_loss()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TagTone {
    Positive,
    Primary,
    Gold,
    Warning,
    Danger,
    Neutral,
}

pub fn tone(tone: TagTone) -> (Rgba, Rgba) {
    let p = palette();
    match tone {
        TagTone::Positive => (with_alpha(p.positive, 0.14), rgb(p.positive)),
        TagTone::Primary => (with_alpha(p.primary, 0.14), rgb(p.primary)),
        TagTone::Gold => (with_alpha(gold_hex(), 0.14), gold()),
        TagTone::Warning => (with_alpha(p.warning, 0.14), rgb(p.warning)),
        TagTone::Danger => (with_alpha(p.destructive, 0.14), rgb(p.destructive)),
        TagTone::Neutral => (rgb(p.accent), rgb(p.muted_foreground)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Objective {
    Turret,
    Dragon,
    Baron,
    Herald,
    Inhibitor,
}

pub fn objective_ink(objective: Objective) -> Rgba {
    objective_ink_for(active_theme(), objective)
}

fn objective_ink_for(id: ThemeId, objective: Objective) -> Rgba {
    let hex = match objective {
        Objective::Turret => 0x60A5FA,
        Objective::Dragon => 0x3B82F6,
        Objective::Baron => 0xA855F7,
        Objective::Herald => 0xA855F7,
        Objective::Inhibitor => 0x3B82F6,
    };
    if light_surface(id) {
        let darken = |c: u32| ((c as f32 * 0.88).round().clamp(0.0, 255.0)) as u32;
        let r = darken((hex >> 16) & 0xFF);
        let g = darken((hex >> 8) & 0xFF);
        let b = darken(hex & 0xFF);
        rgb((r << 16) | (g << 8) | b)
    } else {
        rgb(hex)
    }
}

/// U.GG KDA bands: gold ≥ 5, green ≥ 3, blue ≥ 2, red below.
pub fn kda_color(ratio: f32) -> Rgba {
    if ratio >= 5.0 {
        gold_accent()
    } else if ratio >= 3.0 {
        green_win()
    } else if ratio >= 2.0 {
        blue_order()
    } else {
        red_chaos()
    }
}

/// U.GG win-rate bands, in percent: gold ≥ 60, green ≥ 53, neutral ≥ 49, red below.
pub fn winrate_color(percent: f32) -> Rgba {
    if percent >= 60.0 {
        gold_accent()
    } else if percent >= 53.0 {
        green_win()
    } else if percent >= 49.0 {
        text_primary()
    } else {
        red_chaos()
    }
}

/// Meta table win-rate bands (Tier List, KPI strip, item options):
/// gold ≥ 53.5, green ≥ 51.5, neutral ≥ 48.0, red below.
pub fn meta_winrate_color(percent: f32) -> Rgba {
    if percent >= 53.5 {
        gold()
    } else if percent >= 51.5 {
        green_win()
    } else if percent >= 48.0 {
        text_primary()
    } else {
        red_chaos()
    }
}

pub fn signed_delta_color(value: i32) -> Rgba {
    if value > 0 {
        green_win()
    } else if value < 0 {
        red_chaos()
    } else {
        text_muted()
    }
}

/// Badge fill, ink, and hairline for a tier grade.
///
/// Retuned to match the Direction B tier icons: `Z` (S+) gold, `S` cobalt sky,
/// `A` emerald, `B` slate, `C` stone, `D` muted slate. Paper uses darker inks
/// so each grade clears 4.5:1 on both the alabaster canvas and white cards.
#[allow(dead_code)]
pub fn tier_grade_colors(grade: TierGrade) -> (Rgba, Rgba, Rgba) {
    tier_grade_colors_for(active_theme(), grade)
}

fn tier_grade_colors_for(id: ThemeId, grade: TierGrade) -> (Rgba, Rgba, Rgba) {
    let ink = tier_grade_ink_hex_for(id, grade);
    (with_alpha(ink, 0.12), rgb(ink), with_alpha(ink, 0.38))
}

fn tier_grade_ink_hex_for(id: ThemeId, grade: TierGrade) -> u32 {
    if light_surface(id) {
        match grade {
            TierGrade::Z => 0x8A5A00,
            TierGrade::S => 0x1D4ED8,
            TierGrade::A => 0x047857,
            TierGrade::B => 0x475569,
            TierGrade::C => 0x6B6459,
            TierGrade::D => 0x57606E,
        }
    } else {
        match grade {
            TierGrade::Z => 0xF5C542,
            TierGrade::S => 0x5B9BFF,
            TierGrade::A => 0x34D3A0,
            TierGrade::B => 0xA3B1C6,
            TierGrade::C => 0xB3AC9F,
            TierGrade::D => 0x8A93A3,
        }
    }
}

pub fn overlay_fill(opacity: f32) -> Rgba {
    with_alpha(palette().card, opacity)
}

/// AD share of a live damage-split bar. Dark themes use the spec orange at 85%.
pub fn damage_ad() -> Rgba {
    if light_surface(active_theme()) {
        rgb(0xC2410C)
    } else {
        with_alpha(0xFB923C, 0.85)
    }
}

/// AP share of a live damage-split bar. Dark themes use the spec violet at 55%.
pub fn damage_ap() -> Rgba {
    if light_surface(active_theme()) {
        rgb(0x6D28D9)
    } else {
        with_alpha(0xA78BFA, 0.55)
    }
}

pub fn row_hover_bg() -> Rgba {
    if light_surface(active_theme()) {
        with_alpha(0x18181B, 0.04)
    } else {
        with_alpha(0xFFFFFF, 0.025)
    }
}

pub fn drawer_active_row_bg() -> Rgba {
    if light_surface(active_theme()) {
        with_alpha(0x18181B, 0.035)
    } else {
        with_alpha(0xFFFFFF, 0.018)
    }
}

pub fn drop_target_bg() -> Rgba {
    with_alpha(palette().primary, 0.10)
}

/// Live overlay stays on the Graphite card so it stays readable over the game.
pub fn live_overlay_card() -> Rgba {
    with_alpha(0x15181F, 0.86)
}

pub fn live_overlay_border() -> Rgba {
    with_alpha(0xFFFFFF, 0.08)
}

pub fn live_overlay_fg() -> Rgba {
    rgb(0xF2F4F8)
}

pub fn live_overlay_muted() -> Rgba {
    rgb(0x9AA1B0)
}

pub fn live_overlay_subtle() -> Rgba {
    rgb(0x6B7282)
}

fn graphite_palette() -> ThemePalette {
    palette_for(ThemeId::Graphite)
}

/// Graphite positive. The live overlay never follows Paper's darkened ink.
pub fn live_overlay_positive() -> Rgba {
    rgb(graphite_palette().positive)
}

/// Graphite primary. The live overlay never follows the active theme.
pub fn live_overlay_primary() -> Rgba {
    rgb(graphite_palette().primary)
}

/// Graphite secondary (`#1B1F28`), used as the overlay hotkey chip.
pub fn live_overlay_keycap_bg() -> Rgba {
    rgb(graphite_palette().secondary)
}

/// U.GG win-rate bands locked to Graphite: gold ≥ 60, positive ≥ 53, overlay fg ≥ 49, red below.
pub fn live_overlay_winrate_color(percent: f32) -> Rgba {
    if percent >= 60.0 {
        rgb(gold_hex_for(ThemeId::Graphite))
    } else if percent >= 53.0 {
        live_overlay_positive()
    } else if percent >= 49.0 {
        live_overlay_fg()
    } else {
        rgb(red_chaos_hex_for(ThemeId::Graphite))
    }
}

/// Graphite stamp ink. Danger stays Graphite red chaos, matching the overlay hanko.
pub fn live_overlay_tone_ink(tone: TagTone) -> Rgba {
    let graphite = graphite_palette();
    match tone {
        TagTone::Positive => rgb(graphite.positive),
        TagTone::Primary => rgb(graphite.primary),
        TagTone::Gold => rgb(gold_hex_for(ThemeId::Graphite)),
        TagTone::Warning => rgb(graphite.warning),
        TagTone::Danger => rgb(red_chaos_hex_for(ThemeId::Graphite)),
        TagTone::Neutral => rgb(graphite.muted_foreground),
    }
}

/// Last-10 ticks: Graphite positive at 90% for a win, Graphite red chaos at 75% for a loss.
pub fn live_overlay_tick_colors() -> (Rgba, Rgba) {
    (
        with_alpha(graphite_palette().positive, 0.90),
        with_alpha(red_chaos_hex_for(ThemeId::Graphite), 0.75),
    )
}

/// Windows CJK face for hanko kanji. GPUI falls back when the face is missing.
pub fn cjk() -> &'static str {
    "Yu Gothic UI"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kda_and_winrate_colors_follow_ugg_bands() {
        assert_eq!(kda_color(6.2), gold_accent());
        assert_eq!(kda_color(5.0), gold_accent());
        assert_eq!(kda_color(3.4), green_win());
        assert_eq!(kda_color(2.1), blue_order());
        assert_eq!(kda_color(1.4), red_chaos());

        assert_eq!(winrate_color(62.0), gold_accent());
        assert_eq!(winrate_color(55.0), green_win());
        assert_eq!(winrate_color(50.0), text_primary());
        assert_eq!(winrate_color(44.0), red_chaos());

        assert_eq!(meta_winrate_color(54.0), gold());
        assert_eq!(meta_winrate_color(53.5), gold());
        assert_eq!(meta_winrate_color(52.0), green_win());
        assert_eq!(meta_winrate_color(50.0), text_primary());
        assert_eq!(meta_winrate_color(47.9), red_chaos());
    }

    #[test]
    fn overlay_fill_uses_the_requested_opacity() {
        let fill = overlay_fill(0.75);
        assert!((fill.a - 0.75).abs() < f32::EPSILON);
        assert!(overlay_fill(2.0).a <= 1.0);
    }

    #[test]
    fn live_overlay_colors_match_on_paper_and_graphite() {
        struct Restore(ThemeId);
        impl Drop for Restore {
            fn drop(&mut self) {
                set_active_theme(self.0);
            }
        }
        let _restore = Restore(active_theme());

        #[derive(Debug, PartialEq)]
        struct Sample {
            positive: Rgba,
            primary: Rgba,
            win_high: Rgba,
            win_mid: Rgba,
            win_even: Rgba,
            win_low: Rgba,
            primary_ink: Rgba,
            warning_ink: Rgba,
            positive_ink: Rgba,
            danger_ink: Rgba,
            gold_ink: Rgba,
            neutral_ink: Rgba,
            ticks: (Rgba, Rgba),
        }

        let sample = || Sample {
            positive: live_overlay_positive(),
            primary: live_overlay_primary(),
            win_high: live_overlay_winrate_color(62.0),
            win_mid: live_overlay_winrate_color(55.0),
            win_even: live_overlay_winrate_color(50.0),
            win_low: live_overlay_winrate_color(44.0),
            primary_ink: live_overlay_tone_ink(TagTone::Primary),
            warning_ink: live_overlay_tone_ink(TagTone::Warning),
            positive_ink: live_overlay_tone_ink(TagTone::Positive),
            danger_ink: live_overlay_tone_ink(TagTone::Danger),
            gold_ink: live_overlay_tone_ink(TagTone::Gold),
            neutral_ink: live_overlay_tone_ink(TagTone::Neutral),
            ticks: live_overlay_tick_colors(),
        };

        set_active_theme(ThemeId::Paper);
        let paper = sample();
        set_active_theme(ThemeId::Graphite);
        let graphite = sample();
        assert_eq!(paper, graphite);

        let palette = palette_for(ThemeId::Graphite);
        assert_eq!(graphite.positive, rgb(palette.positive));
        assert_eq!(graphite.primary, rgb(palette.primary));
        assert_eq!(graphite.win_high, rgb(gold_hex_for(ThemeId::Graphite)));
        assert_eq!(graphite.win_mid, rgb(palette.positive));
        assert_eq!(graphite.win_even, live_overlay_fg());
        assert_eq!(graphite.win_low, rgb(red_chaos_hex_for(ThemeId::Graphite)));
        assert!((graphite.ticks.0.a - 0.90).abs() < 1.0e-4);
        assert!((graphite.ticks.1.a - 0.75).abs() < 1.0e-4);
        assert_eq!(graphite.ticks.0.r, rgb(palette.positive).r);
        let chaos = rgb(red_chaos_hex_for(ThemeId::Graphite));
        assert_eq!(
            (graphite.ticks.1.r, graphite.ticks.1.g, graphite.ticks.1.b),
            (chaos.r, chaos.g, chaos.b)
        );
    }

    #[test]
    fn all_five_themes_have_distinct_palettes() {
        let palettes: Vec<ThemePalette> = ThemeId::ALL.iter().copied().map(palette_for).collect();
        assert_eq!(palettes.len(), 5);
        assert_eq!(palette_for(ThemeId::Graphite).primary, 0x3B82F6);
        assert_eq!(palette_for(ThemeId::Graphite).primary_solid, 0x2563EB);
        assert_eq!(palette_for(ThemeId::Atelier).primary, 0xD97742);
        assert_eq!(palette_for(ThemeId::Nordic).primary, 0x6CB2EB);
        assert_eq!(palette_for(ThemeId::Matcha).primary, 0x7FB08C);
        assert_eq!(palette_for(ThemeId::Paper).primary, 0x18181B);
        assert_eq!(palette_for(ThemeId::Paper).background, 0xF4F3EF);
        assert!(palette_for(ThemeId::Paper).background > 0xC0C0C0);
        for (i, left) in palettes.iter().enumerate() {
            assert_ne!(left.background, left.primary);
            assert_ne!(left.background, left.card);
            assert_ne!(left.card, left.foreground);
            assert_ne!(left.border, left.primary);
            assert_ne!(left.border, left.background);
            let light = light_surface(left.id);
            assert_eq!(light, left.id == ThemeId::Paper);
            assert_eq!(border_subtle_for(left.id).a, 0.08);
            assert_eq!(
                image_outline_for(left.id).a,
                if light { 0.10 } else { 0.12 }
            );
            let hairline = if light { 0.0 } else { 1.0 };
            assert_eq!(border_subtle_for(left.id).r, hairline);
            assert_eq!(image_outline_for(left.id).r, hairline);
            for right in palettes.iter().skip(i + 1) {
                assert_ne!(left.primary, right.primary);
                assert_ne!(left.background, right.background);
                assert_ne!(left.card, right.card);
            }
        }
    }

    #[test]
    fn team_colors_stay_readable_on_dark_and_paper() {
        for id in ThemeId::ALL {
            let palette = palette_for(*id);
            for ink in [blue_order_hex_for(*id), red_chaos_hex_for(*id)] {
                assert!(
                    contrast(ink, palette.background) >= 4.5,
                    "{id:?} team ink {ink:#08X} on background is below 4.5:1"
                );
                assert!(
                    contrast(ink, palette.card) >= 4.5,
                    "{id:?} team ink {ink:#08X} on card is below 4.5:1"
                );
            }
            assert!(
                contrast(palette.primary_foreground, palette.primary_solid) >= 4.5,
                "{id:?} primary label is below 4.5:1"
            );
            assert!(
                contrast(palette.foreground, palette.background) >= 4.5,
                "{id:?} body text is below 4.5:1"
            );
            assert!(
                contrast(palette.muted_foreground, palette.background) >= 4.5,
                "{id:?} muted text is below 4.5:1"
            );
        }
        assert_eq!(blue_order_hex_for(ThemeId::Graphite), BLUE_ORDER);
        assert_eq!(red_chaos_hex_for(ThemeId::Atelier), RED_CHAOS);
        assert_eq!(blue_order_hex_for(ThemeId::Paper), BLUE_ORDER_INK);
        assert_eq!(red_chaos_hex_for(ThemeId::Paper), RED_CHAOS_INK);
        assert_ne!(BLUE_ORDER_INK, BLUE_ORDER);
        assert_ne!(RED_CHAOS_INK, RED_CHAOS);
    }

    #[test]
    fn tier_grade_ink_clears_card_and_background_on_every_theme() {
        for id in ThemeId::ALL {
            let palette = palette_for(*id);
            let mut inks = [0u32; yumyum_core::TierGrade::ALL.len()];
            for (index, grade) in yumyum_core::TierGrade::ALL.into_iter().enumerate() {
                let ink = tier_grade_ink_hex_for(*id, grade);
                assert!(
                    contrast(ink, palette.background) >= 4.5,
                    "{id:?} {grade:?} ink {ink:#08X} on background is below 4.5:1"
                );
                assert!(
                    contrast(ink, palette.card) >= 4.5,
                    "{id:?} {grade:?} ink {ink:#08X} on card is below 4.5:1"
                );
                let (bg, fg, border) = tier_grade_colors_for(*id, grade);
                assert_eq!(fg, rgb(ink));
                assert!((bg.a - 0.12).abs() < 1.0e-4);
                assert!((border.a - 0.38).abs() < 1.0e-4);
                inks[index] = ink;
            }
            for left in 0..inks.len() {
                for right in (left + 1)..inks.len() {
                    assert_ne!(inks[left], inks[right], "{id:?} tier inks must be distinct");
                }
            }
        }
        assert_eq!(
            tier_grade_ink_hex_for(ThemeId::Graphite, yumyum_core::TierGrade::Z),
            0xF5C542
        );
        assert_eq!(
            tier_grade_ink_hex_for(ThemeId::Paper, yumyum_core::TierGrade::Z),
            0x8A5A00
        );
        let active = tier_grade_colors(yumyum_core::TierGrade::A);
        assert_eq!(
            active,
            tier_grade_colors_for(active_theme(), yumyum_core::TierGrade::A)
        );
        assert_eq!(
            tier_grade_ink_hex_for(ThemeId::Atelier, yumyum_core::TierGrade::Z),
            tier_grade_ink_hex_for(ThemeId::Nordic, yumyum_core::TierGrade::Z)
        );
        assert_ne!(
            tier_grade_ink_hex_for(ThemeId::Paper, yumyum_core::TierGrade::S),
            tier_grade_ink_hex_for(ThemeId::Graphite, yumyum_core::TierGrade::S)
        );
    }

    #[test]
    fn semantic_tokens_meet_wcag_contrast_on_every_theme() {
        // Tightest measured floors, same formula as `contrast` (f32):
        // Paper positive on background 4.517, Paper warning on background 4.523.
        // Both clear 4.5:1, as does every pair asserted here.
        for id in ThemeId::ALL {
            let palette = palette_for(*id);
            let gold = gold_hex_for(*id);
            let pairs = [
                (
                    "foreground on background",
                    palette.foreground,
                    palette.background,
                ),
                ("foreground on card", palette.foreground, palette.card),
                (
                    "card_foreground on card",
                    palette.card_foreground,
                    palette.card,
                ),
                (
                    "secondary_foreground on secondary",
                    palette.secondary_foreground,
                    palette.secondary,
                ),
                (
                    "accent_foreground on accent",
                    palette.accent_foreground,
                    palette.accent,
                ),
                (
                    "muted_foreground on background",
                    palette.muted_foreground,
                    palette.background,
                ),
                (
                    "muted_foreground on card",
                    palette.muted_foreground,
                    palette.card,
                ),
                (
                    "primary_foreground on primary_solid",
                    palette.primary_foreground,
                    palette.primary_solid,
                ),
                (
                    "on_destructive on destructive",
                    on_destructive_hex_for(*id),
                    palette.destructive,
                ),
                ("gold_fg on gold", gold_fg_hex_for(*id), gold),
                (
                    "window_close_hover_fg on window_close_hover_bg",
                    WINDOW_CLOSE_HOVER_FG,
                    WINDOW_CLOSE_HOVER_BG,
                ),
                (
                    "positive on background",
                    palette.positive,
                    palette.background,
                ),
                ("positive on card", palette.positive, palette.card),
                ("warning on background", palette.warning, palette.background),
                ("warning on card", palette.warning, palette.card),
                ("gold on background", gold, palette.background),
                ("gold on card", gold, palette.card),
            ];
            for (label, fg, bg) in pairs {
                let ratio = contrast(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{id:?} {label} {fg:#08X} on {bg:#08X} is {ratio:.3}:1, below 4.5:1"
                );
            }
            assert_eq!(
                on_destructive_hex_for(*id),
                palette.destructive_foreground,
                "{id:?} on_destructive must use destructive_foreground"
            );
            let gold_ink = if light_surface(*id) {
                GOLD_FG_PAPER
            } else {
                GOLD_FG_DARK
            };
            assert_eq!(gold_fg_hex_for(*id), gold_ink, "{id:?} gold ink");
        }

        assert!(
            contrast(GOLD_FG_DARK, gold_hex_for(ThemeId::Paper)) < 4.5,
            "Paper gold cannot reuse the dark-theme ink"
        );
        assert!(
            contrast(0xFFFFFF, gold_hex_for(ThemeId::Graphite)) < 4.5,
            "dark gold cannot use white ink"
        );
        assert!(
            contrast(0xFFFFFF, palette_for(ThemeId::Graphite).destructive) < 4.5,
            "Graphite destructive cannot use white ink"
        );
        assert!(
            contrast(0x09090B, palette_for(ThemeId::Paper).destructive) < 4.5,
            "Paper destructive cannot use a single dark ink"
        );
    }

    #[test]
    fn fixed_role_tokens_follow_the_active_theme() {
        let scrim = scrim_bg(0.55);
        assert_eq!((scrim.r, scrim.g, scrim.b), (0.0, 0.0, 0.0));
        assert!((scrim.a - 0.55).abs() < f32::EPSILON);
        assert!(scrim_bg(2.0).a <= 1.0);
        assert_eq!(on_scrim(), rgb(0xFFFFFF));
        assert_eq!(switch_thumb(), rgb(0xFFFFFF));
        assert_eq!(window_close_hover_bg(), rgb(WINDOW_CLOSE_HOVER_BG));
        assert_eq!(window_close_hover_fg(), rgb(WINDOW_CLOSE_HOVER_FG));
        assert_eq!(gold_fg(), rgb(gold_fg_hex_for(active_theme())));
        assert_eq!(
            on_destructive(),
            rgb(on_destructive_hex_for(active_theme()))
        );
    }

    #[test]
    fn ui_modules_use_theme_tokens_not_raw_hex_literals() {
        let sample = r#"
fn keep() {
    // rgb(0xFFFFFF)
    let _ = rgb(0x111111);
    let _ = 1; // rgb(0xEEEEEE)
    let _ = "http://example";
}
#[cfg(test)]
mod tests {
    fn ignored() {
        let _ = rgb(0xABCDEF);
    }
}
fn after() {
    let _ = rgb(0x222222);
}
"#;
        let sample_hits: Vec<_> = raw_hex_rgb_lines(sample)
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        assert_eq!(
            sample_hits,
            vec![
                "let _ = rgb(0x111111);".to_string(),
                "let _ = rgb(0x222222);".to_string(),
            ]
        );

        let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(&ui_dir)
            .unwrap_or_else(|err| panic!("read {}: {err}", ui_dir.display()))
        {
            let path = entry
                .unwrap_or_else(|err| panic!("read {}: {err}", ui_dir.display()))
                .path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                paths.push(path);
            }
        }
        paths.sort();

        let mut offenders = Vec::new();
        for path in paths {
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_else(|| {
                    panic!("non-utf8 path {}", path.display());
                });
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
            for (line_no, line) in raw_hex_rgb_lines(&source) {
                offenders.push(format!("{file_name}:{line_no}: {line}"));
            }
        }
        assert!(
            offenders.is_empty(),
            "ui modules must use theme tokens, found rgb(0x literals:\n{}",
            offenders.join("\n")
        );
    }

    fn contrast(a: u32, b: u32) -> f32 {
        fn channel(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        fn luminance(hex: u32) -> f32 {
            let r = channel(((hex >> 16) & 0xFF) as f32 / 255.0);
            let g = channel(((hex >> 8) & 0xFF) as f32 / 255.0);
            let b = channel((hex & 0xFF) as f32 / 255.0);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        let l1 = luminance(a);
        let l2 = luminance(b);
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Lines outside `#[cfg(test)]` blocks whose code (not a `//` comment) contains `rgb(0x`.
    fn raw_hex_rgb_lines(source: &str) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        let mut skipping = false;
        let mut depth = 0i32;
        let mut arm_skip = false;

        for (index, line) in source.lines().enumerate() {
            let structural = structural_line(line);
            if skipping {
                depth += brace_delta(&structural);
                if depth <= 0 {
                    skipping = false;
                    arm_skip = false;
                    depth = 0;
                }
                continue;
            }
            if structural.contains("#[cfg(test)]") {
                arm_skip = true;
            }
            if arm_skip {
                if structural.contains('{') {
                    depth = brace_delta(&structural);
                    skipping = depth > 0;
                    if !skipping {
                        arm_skip = false;
                        depth = 0;
                    }
                }
                continue;
            }
            let visible = code_without_line_comment(line);
            if visible.contains("rgb(0x") {
                found.push((index + 1, visible.trim().to_string()));
            }
        }
        found
    }

    fn brace_delta(line: &str) -> i32 {
        let mut delta = 0i32;
        for c in line.chars() {
            match c {
                '{' => delta += 1,
                '}' => delta -= 1,
                _ => {}
            }
        }
        delta
    }

    /// Code with string and char contents removed, and a trailing `//` comment cut.
    fn structural_line(line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '/' && chars.peek() == Some(&'/') {
                break;
            }
            if c == '"' {
                while let Some(inner) = chars.next() {
                    if inner == '\\' {
                        let _ = chars.next();
                        continue;
                    }
                    if inner == '"' {
                        break;
                    }
                }
                continue;
            }
            if c == '\'' {
                if chars.peek() == Some(&'\\') {
                    let _ = chars.next();
                    let _ = chars.next();
                } else {
                    let _ = chars.next();
                }
                if chars.peek() == Some(&'\'') {
                    let _ = chars.next();
                }
                continue;
            }
            out.push(c);
        }
        out
    }

    /// Code with a trailing `//` comment removed. String and char literals stay intact.
    fn code_without_line_comment(line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '/' && chars.peek() == Some(&'/') {
                break;
            }
            out.push(c);
            if c == '"' {
                while let Some(inner) = chars.next() {
                    out.push(inner);
                    if inner == '\\' {
                        if let Some(escaped) = chars.next() {
                            out.push(escaped);
                        }
                        continue;
                    }
                    if inner == '"' {
                        break;
                    }
                }
            } else if c == '\'' {
                if chars.peek() == Some(&'\\') {
                    if let Some(slash) = chars.next() {
                        out.push(slash);
                    }
                    if let Some(escaped) = chars.next() {
                        out.push(escaped);
                    }
                } else if let Some(ch) = chars.next() {
                    out.push(ch);
                }
                if chars.peek() == Some(&'\'')
                    && let Some(end) = chars.next()
                {
                    out.push(end);
                }
            }
        }
        out
    }
}
