//! shadcn/ui semantic color token system with 5 switchable dark themes.
//!
//! Includes Neon Pink (default), Emerald Green, Obsidian Gold, Hextech Blue, and Crimson Ember.
//! KDA and win-rate colors keep U.GG's readability bands alongside shadcn semantic status tokens.

use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{Rgba, rgb};
use yumyum_core::{ProfileLossColor, ProfileWinColor, ThemeId};

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);
static PROFILE_WIN_COLOR: AtomicU8 = AtomicU8::new(0);
static PROFILE_LOSS_COLOR: AtomicU8 = AtomicU8::new(0);

pub const BLUE_ORDER: u32 = 0x4C9DFF;
pub const RED_CHAOS: u32 = 0xFF5D6C;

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
    pub accent: u32,
    pub accent_foreground: u32,
    pub primary: u32,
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
            ThemeId::NeonPink => Self {
                id,
                background: 0x0A070D,
                foreground: 0xFAF5FF,
                card: 0x130D1A,
                card_foreground: 0xFAF5FF,
                secondary: 0x1D1426,
                secondary_foreground: 0xF3E8FF,
                muted: 0x1A1224,
                muted_foreground: 0xA98EC2,
                accent: 0x2A1838,
                accent_foreground: 0xFAF5FF,
                primary: 0xFF2E93,
                primary_foreground: 0xFFFFFF,
                destructive: 0xFF4D6D,
                destructive_foreground: 0xFFFFFF,
                positive: 0x34D399,
                warning: 0xFBBF24,
                border: 0x342147,
                input: 0x2A1B3A,
                ring: 0xFF2E93,
            },
            ThemeId::Emerald => Self {
                id,
                background: 0x060D0A,
                foreground: 0xECFDF5,
                card: 0x0B1611,
                card_foreground: 0xECFDF5,
                secondary: 0x12241C,
                secondary_foreground: 0xD1FAE5,
                muted: 0x102019,
                muted_foreground: 0x81A896,
                accent: 0x163024,
                accent_foreground: 0xECFDF5,
                primary: 0x10B981,
                primary_foreground: 0x04120C,
                destructive: 0xF87171,
                destructive_foreground: 0xFFFFFF,
                positive: 0x34D399,
                warning: 0xFBBF24,
                border: 0x1E3D2F,
                input: 0x183226,
                ring: 0x34D399,
            },
            ThemeId::ObsidianGold => Self {
                id,
                background: 0x09090B,
                foreground: 0xFAFAFA,
                card: 0x111114,
                card_foreground: 0xFAFAFA,
                secondary: 0x1B1B20,
                secondary_foreground: 0xF4F4F5,
                muted: 0x18181B,
                muted_foreground: 0xA1A1AA,
                accent: 0x242429,
                accent_foreground: 0xFAFAFA,
                primary: 0xE8B84A,
                primary_foreground: 0x09090B,
                destructive: 0xEF4444,
                destructive_foreground: 0xFFFFFF,
                positive: 0x3DDC97,
                warning: 0xF5A524,
                border: 0x27272A,
                input: 0x27272A,
                ring: 0xE8B84A,
            },
            ThemeId::HextechBlue => Self {
                id,
                background: 0x070B14,
                foreground: 0xF0F7FF,
                card: 0x0E1525,
                card_foreground: 0xF0F7FF,
                secondary: 0x162138,
                secondary_foreground: 0xE0F2FE,
                muted: 0x131D31,
                muted_foreground: 0x8DA4C9,
                accent: 0x1C2B4A,
                accent_foreground: 0xF0F7FF,
                primary: 0x3B82F6,
                primary_foreground: 0xFFFFFF,
                destructive: 0xF43F5E,
                destructive_foreground: 0xFFFFFF,
                positive: 0x34D399,
                warning: 0xFBBF24,
                border: 0x243659,
                input: 0x1D2D4D,
                ring: 0x38BDF8,
            },
            ThemeId::CrimsonEmber => Self {
                id,
                background: 0x0D0809,
                foreground: 0xFFF1F2,
                card: 0x170E10,
                card_foreground: 0xFFF1F2,
                secondary: 0x251619,
                secondary_foreground: 0xFFE4E6,
                muted: 0x201316,
                muted_foreground: 0xBA8E96,
                accent: 0x331B20,
                accent_foreground: 0xFFF1F2,
                primary: 0xF43F5E,
                primary_foreground: 0xFFFFFF,
                destructive: 0xFF4655,
                destructive_foreground: 0xFFFFFF,
                positive: 0x34D399,
                warning: 0xF59E0B,
                border: 0x42232A,
                input: 0x351B21,
                ring: 0xFB7185,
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

#[allow(dead_code)]
pub fn input_border() -> Rgba {
    rgb(palette().input)
}

#[allow(dead_code)]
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

pub fn surface() -> Rgba {
    card_bg()
}

pub fn elevated() -> Rgba {
    secondary()
}

pub fn border() -> Rgba {
    rgb(palette().border)
}

pub fn text_primary() -> Rgba {
    foreground()
}

pub fn text_muted() -> Rgba {
    muted_fg()
}

pub fn blue_order() -> Rgba {
    rgb(BLUE_ORDER)
}

pub fn red_chaos() -> Rgba {
    rgb(RED_CHAOS)
}

pub fn gold_accent() -> Rgba {
    primary()
}

pub fn green_win() -> Rgba {
    rgb(palette().positive)
}

pub fn amber_warn() -> Rgba {
    rgb(palette().warning)
}

/// U.GG KDA bands: primary accent ≥ 5, green ≥ 3, blue ≥ 2, red below.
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

/// U.GG win-rate bands, in percent: primary accent ≥ 60, green ≥ 53, neutral ≥ 49, red below.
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

pub fn signed_delta_color(value: i32) -> Rgba {
    if value > 0 {
        green_win()
    } else if value < 0 {
        red_chaos()
    } else {
        text_muted()
    }
}

pub fn overlay_fill(opacity: f32) -> Rgba {
    with_alpha(palette().card, opacity)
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
    }

    #[test]
    fn overlay_fill_uses_the_requested_opacity() {
        let fill = overlay_fill(0.75);
        assert!((fill.a - 0.75).abs() < f32::EPSILON);
        assert!(overlay_fill(2.0).a <= 1.0);
    }

    #[test]
    fn all_five_themes_have_distinct_palettes() {
        let palettes: Vec<ThemePalette> = ThemeId::ALL.iter().copied().map(palette_for).collect();
        assert_eq!(palettes.len(), 5);
        assert_eq!(palette_for(ThemeId::NeonPink).primary, 0xFF2E93);
        assert_eq!(palette_for(ThemeId::Emerald).primary, 0x10B981);
        for (i, left) in palettes.iter().enumerate() {
            assert_ne!(left.background, left.primary);
            assert_ne!(left.card, left.foreground);
            for right in palettes.iter().skip(i + 1) {
                assert_ne!(left.primary, right.primary);
            }
        }
    }
}
