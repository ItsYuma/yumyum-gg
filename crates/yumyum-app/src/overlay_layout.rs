//! Screen-pixel frames for the click-through HUD windows.
//!
//! Every frame is derived from the League client rect. 1080p is the reference:
//! sizes scale with `height / 1080`, then clamp inside the client so a nudge
//! cannot park a window on the desktop.

use yumyum_core::LeagueWindowRect;

/// Gold diff canvas. The view scales its badges by `viewport / GOLD_BASE_WIDTH`.
pub const GOLD_BASE_WIDTH: f32 = 1040.0;
pub const GOLD_BASE_HEIGHT: f32 = 500.0;

/// Compact item card to the left of the Tab scoreboard.
pub const BUILD_OVERLAY_WIDTH: f32 = 232.0;
pub const BUILD_OVERLAY_HEIGHT: f32 = 248.0;

/// QWER highlight. The window is the four slots plus the badge row above them.
pub const SKILL_SLOT: f32 = 48.0;
pub const SKILL_GAP: f32 = 16.0;
pub const SKILL_BADGE: f32 = 22.0;
pub const SKILL_PAD_X: f32 = 6.0;
pub const SKILL_PAD_BOTTOM: f32 = 2.0;
pub const SKILL_OVERLAY_WIDTH: f32 = SKILL_PAD_X * 2.0 + SKILL_SLOT * 4.0 + SKILL_GAP * 3.0;
pub const SKILL_OVERLAY_HEIGHT: f32 = SKILL_BADGE + SKILL_SLOT + SKILL_PAD_BOTTOM;
/// Top of the ability icons, measured up from the bottom of a 1080p client.
pub const SKILL_ICON_TOP_FROM_BOTTOM: f32 = 108.0;

/// Right-edge trinket card, above the minimap.
pub const TRINKET_OVERLAY_WIDTH: f32 = 248.0;
pub const TRINKET_OVERLAY_HEIGHT: f32 = 68.0;

/// Top-right pace strip, just under League's KDA / CS / clock.
pub const BENCHMARK_OVERLAY_WIDTH: f32 = 372.0;
pub const BENCHMARK_OVERLAY_HEIGHT: f32 = 76.0;

/// Live roster card. 760×318 at 1080p, then `live_overlay_scale`.
pub const LIVE_OVERLAY_WIDTH: f32 = 760.0;
pub const LIVE_OVERLAY_HEIGHT: f32 = 318.0;
/// Top of the live roster, measured down from the top of a 1080p client.
pub const LIVE_OVERLAY_TOP: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OverlayCalibration {
    pub scoreboard_scale: f32,
    pub scoreboard_offset_x: i32,
    pub scoreboard_offset_y: i32,
    pub skill_bar_offset_x: i32,
    pub skill_bar_offset_y: i32,
    pub skill_bar_scale: f32,
    pub live_overlay_scale: f32,
}

impl Default for OverlayCalibration {
    fn default() -> Self {
        Self {
            scoreboard_scale: 1.0,
            scoreboard_offset_x: 0,
            scoreboard_offset_y: 0,
            skill_bar_offset_x: 0,
            skill_bar_offset_y: 0,
            skill_bar_scale: 1.0,
            live_overlay_scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverlayFrame {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverlayFrames {
    pub gold: OverlayFrame,
    pub build: OverlayFrame,
    pub skill: OverlayFrame,
    pub trinket: OverlayFrame,
    pub benchmark: OverlayFrame,
    pub live: OverlayFrame,
}

pub(crate) fn overlay_frames(window: LeagueWindowRect, cal: &OverlayCalibration) -> OverlayFrames {
    let gold = gold_frame(window, cal);
    OverlayFrames {
        gold,
        build: build_frame(window, gold, cal),
        skill: skill_frame(window, cal),
        trinket: trinket_frame(window),
        benchmark: benchmark_frame(window),
        live: live_frame(window, cal),
    }
}

fn live_frame(window: LeagueWindowRect, cal: &OverlayCalibration) -> OverlayFrame {
    let scale = resolution_scale(window) * live_overlay_factor(cal.live_overlay_scale);
    let width = (LIVE_OVERLAY_WIDTH * scale).round() as i32;
    let height = (LIVE_OVERLAY_HEIGHT * scale).round() as i32;
    OverlayFrame {
        x: window.left + (window.width - width) / 2,
        y: window.top + (LIVE_OVERLAY_TOP * scale).round() as i32,
        width,
        height,
    }
}

fn live_overlay_factor(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value.max(0.5)
    } else {
        1.0
    }
}

fn gold_frame(window: LeagueWindowRect, cal: &OverlayCalibration) -> OverlayFrame {
    let res_scale = resolution_scale(window) * finite_scale(cal.scoreboard_scale, 0.5, 2.0);
    let width = (GOLD_BASE_WIDTH * res_scale).round().max(320.0) as i32;
    let height = (GOLD_BASE_HEIGHT * res_scale).round().max(200.0) as i32;
    OverlayFrame {
        x: window.left + (window.width - width) / 2 + cal.scoreboard_offset_x,
        y: window.top + (window.height as f32 * 0.245).round() as i32 + cal.scoreboard_offset_y,
        width,
        height,
    }
}

/// Item card immediately left of the scoreboard overlay, outside that window
/// so the two layered surfaces never stack.
fn build_frame(
    window: LeagueWindowRect,
    gold: OverlayFrame,
    _cal: &OverlayCalibration,
) -> OverlayFrame {
    let s = resolution_scale(window);
    let width = (BUILD_OVERLAY_WIDTH * s).round().max(140.0) as i32;
    let height = (BUILD_OVERLAY_HEIGHT * s).round().max(120.0) as i32;
    let gap = (8.0 * s).round().max(4.0) as i32;
    clamp_frame(window, gold.x - gap - width, gold.y, width, height)
}

fn skill_frame(window: LeagueWindowRect, cal: &OverlayCalibration) -> OverlayFrame {
    let s = resolution_scale(window) * finite_scale(cal.skill_bar_scale, 0.5, 2.0);
    let width = (SKILL_OVERLAY_WIDTH * s).round().max(80.0) as i32;
    let height = (SKILL_OVERLAY_HEIGHT * s).round().max(36.0) as i32;
    let icon_top = window.top + window.height - (SKILL_ICON_TOP_FROM_BOTTOM * s).round() as i32;
    let y = icon_top - (SKILL_BADGE * s).round() as i32 + cal.skill_bar_offset_y;
    let x = window.left + (window.width - width) / 2 + cal.skill_bar_offset_x;
    clamp_frame(window, x, y, width, height)
}

fn trinket_frame(window: LeagueWindowRect) -> OverlayFrame {
    let s = resolution_scale(window);
    let width = (TRINKET_OVERLAY_WIDTH * s).round().max(160.0) as i32;
    let height = (TRINKET_OVERLAY_HEIGHT * s).round().max(48.0) as i32;
    let margin = (14.0 * s).round().max(8.0) as i32;
    // Card bottom sits just above a 1080p minimap (~280px) plus a small gap.
    let above_minimap = (300.0 * s).round() as i32;
    clamp_frame(
        window,
        window.left + window.width - margin - width,
        window.top + window.height - above_minimap - height,
        width,
        height,
    )
}

fn benchmark_frame(window: LeagueWindowRect) -> OverlayFrame {
    let s = resolution_scale(window);
    let width = (BENCHMARK_OVERLAY_WIDTH * s).round().max(200.0) as i32;
    let height = (BENCHMARK_OVERLAY_HEIGHT * s).round().max(48.0) as i32;
    let margin = (16.0 * s).round().max(8.0) as i32;
    let top = (40.0 * s).round() as i32;
    clamp_frame(
        window,
        window.left + window.width - margin - width,
        window.top + top,
        width,
        height,
    )
}

fn resolution_scale(window: LeagueWindowRect) -> f32 {
    (window.height as f32 / 1080.0).max(0.5)
}

fn finite_scale(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value.clamp(min, max)
    } else {
        1.0
    }
}

fn clamp_frame(window: LeagueWindowRect, x: i32, y: i32, width: i32, height: i32) -> OverlayFrame {
    let width = width.max(1).min(window.width.max(1));
    let height = height.max(1).min(window.height.max(1));
    let max_x = window.left + window.width - width;
    let max_y = window.top + window.height - height;
    OverlayFrame {
        x: x.clamp(window.left, max_x.max(window.left)),
        y: y.clamp(window.top, max_y.max(window.top)),
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> LeagueWindowRect {
        LeagueWindowRect {
            left: 80,
            top: 40,
            width: 1920,
            height: 1080,
            is_foreground: true,
        }
    }

    #[test]
    fn frames_follow_the_scoreboard_edges_and_stay_inside_the_client() {
        let window = client();
        let frames = overlay_frames(window, &OverlayCalibration::default());
        assert_eq!(frames.gold.width, 1040);
        assert_eq!(frames.gold.height, 500);
        assert_eq!(frames.gold.x, 80 + (1920 - 1040) / 2);
        assert_eq!(frames.gold.y, 40 + (1080.0_f32 * 0.245).round() as i32);
        assert!(frames.build.x + frames.build.width <= frames.gold.x);
        assert!(frames.build.x >= window.left);
        assert_eq!(frames.build.y, frames.gold.y);
        assert_eq!(frames.skill.width, SKILL_OVERLAY_WIDTH.round() as i32);
        assert_eq!(frames.skill.height, SKILL_OVERLAY_HEIGHT.round() as i32);
        assert!(frames.skill.y > window.top + window.height / 2);
        let skill_mid = frames.skill.x + frames.skill.width / 2;
        let window_mid = window.left + window.width / 2;
        assert!((skill_mid - window_mid).abs() < 8);
        assert!(frames.benchmark.x + frames.benchmark.width <= window.left + window.width);
        assert!(frames.benchmark.y < window.top + 120);
        assert!(frames.benchmark.x > window.left + window.width / 2);
        assert!(frames.trinket.x > window.left + window.width / 2);
        assert!(frames.trinket.y + frames.trinket.height <= window.top + window.height - 280);
        for frame in [frames.build, frames.skill, frames.trinket, frames.benchmark] {
            assert!(frame.x >= window.left);
            assert!(frame.y >= window.top);
            assert!(frame.x + frame.width <= window.left + window.width);
            assert!(frame.y + frame.height <= window.top + window.height);
        }
    }

    #[test]
    fn skill_nudges_move_the_bar_and_clamp_inside_the_client() {
        let window = client();
        let base = overlay_frames(window, &OverlayCalibration::default());
        let nudged = overlay_frames(
            window,
            &OverlayCalibration {
                skill_bar_offset_x: 30,
                skill_bar_offset_y: -15,
                ..OverlayCalibration::default()
            },
        );
        assert_eq!(nudged.skill.x, base.skill.x + 30);
        assert_eq!(nudged.skill.y, base.skill.y - 15);
        let scaled = overlay_frames(
            window,
            &OverlayCalibration {
                skill_bar_scale: 2.0,
                ..OverlayCalibration::default()
            },
        );
        assert_eq!(scaled.skill.width, base.skill.width * 2);
        assert_eq!(scaled.skill.height, base.skill.height * 2);

        let shifted = overlay_frames(
            window,
            &OverlayCalibration {
                scoreboard_offset_x: 20,
                scoreboard_offset_y: 12,
                ..OverlayCalibration::default()
            },
        );
        assert_eq!(shifted.gold.x, base.gold.x + 20);
        assert_eq!(shifted.gold.y, base.gold.y + 12);
        assert_eq!(shifted.build.x, base.build.x + 20);
        assert_eq!(shifted.build.y, base.build.y + 12);

        let clamped = overlay_frames(
            window,
            &OverlayCalibration {
                skill_bar_offset_x: -10_000,
                skill_bar_offset_y: 10_000,
                ..OverlayCalibration::default()
            },
        );
        assert_eq!(clamped.skill.x, window.left);
        assert_eq!(
            clamped.skill.y + clamped.skill.height,
            window.top + window.height
        );
    }

    #[test]
    fn live_roster_is_760_by_318_at_1080p_and_follows_live_overlay_scale() {
        let window = client();
        let frames = overlay_frames(window, &OverlayCalibration::default());
        assert_eq!(frames.live.width, 760);
        assert_eq!(frames.live.height, 318);
        assert_eq!(frames.live.x, window.left + (window.width - 760) / 2);
        assert_eq!(frames.live.y, window.top + 120);

        let scaled = overlay_frames(
            window,
            &OverlayCalibration {
                live_overlay_scale: 1.5,
                ..OverlayCalibration::default()
            },
        );
        assert_eq!(scaled.live.width, (760.0_f32 * 1.5).round() as i32);
        assert_eq!(scaled.live.height, (318.0_f32 * 1.5).round() as i32);
        assert_eq!(scaled.live.y, window.top + (120.0_f32 * 1.5).round() as i32);
        assert_eq!(
            scaled.live.x,
            window.left + (window.width - scaled.live.width) / 2
        );

        let taller = LeagueWindowRect {
            height: 1440,
            ..window
        };
        let res = overlay_frames(taller, &OverlayCalibration::default());
        let factor = 1440.0_f32 / 1080.0;
        assert_eq!(res.live.width, (760.0_f32 * factor).round() as i32);
        assert_eq!(res.live.height, (318.0_f32 * factor).round() as i32);
    }
}
