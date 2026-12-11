//! Crisp dark esports palette for the desktop shell and in-game HUDs.
//!
//! KDA and win-rate colors follow the same bands U.GG uses on profile rows:
//! gold for standout stats, green for clearly positive, blue for playable, red below water.

use gpui::{Rgba, rgb};

pub const BG_CANVAS: u32 = 0x0B0E14;
pub const BG_SURFACE: u32 = 0x121722;
pub const BG_ELEVATED: u32 = 0x1A2130;
pub const BORDER: u32 = 0x2A3346;
pub const TEXT_PRIMARY: u32 = 0xE8EEF9;
pub const TEXT_MUTED: u32 = 0x8B97AD;
pub const BLUE_ORDER: u32 = 0x4C9DFF;
pub const RED_CHAOS: u32 = 0xFF5D6C;
pub const GOLD_ACCENT: u32 = 0xE8B84A;
pub const GREEN_WIN: u32 = 0x3DDC97;
pub const AMBER_WARN: u32 = 0xF5A524;

pub fn canvas() -> Rgba {
    rgb(BG_CANVAS)
}

pub fn surface() -> Rgba {
    rgb(BG_SURFACE)
}

pub fn elevated() -> Rgba {
    rgb(BG_ELEVATED)
}

pub fn border() -> Rgba {
    rgb(BORDER)
}

pub fn text_primary() -> Rgba {
    rgb(TEXT_PRIMARY)
}

pub fn text_muted() -> Rgba {
    rgb(TEXT_MUTED)
}

pub fn blue_order() -> Rgba {
    rgb(BLUE_ORDER)
}

pub fn red_chaos() -> Rgba {
    rgb(RED_CHAOS)
}

pub fn gold_accent() -> Rgba {
    rgb(GOLD_ACCENT)
}

pub fn green_win() -> Rgba {
    rgb(GREEN_WIN)
}

pub fn amber_warn() -> Rgba {
    rgb(AMBER_WARN)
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
    let mut color = rgb(0x10151F);
    color.a = opacity.clamp(0.0, 1.0);
    color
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
}
