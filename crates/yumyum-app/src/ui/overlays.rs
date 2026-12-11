//! Transparent click-through HUD strips. They repaint only when `AppState` notifies.

use gpui::{Context, Entity, Render, Rgba, Subscription, Window, div, prelude::*, px, rgb};
use yumyum_core::{AppConfig, BuildRowHighlight, GoldDiffSnapshot, TeamSide};

use crate::state::AppState;
use crate::theme;
use crate::ui::format::format_signed;
use crate::ui::widgets::t;

pub const GOLD_BASE_WIDTH: f32 = 1040.0;
pub const GOLD_BASE_HEIGHT: f32 = 500.0;
pub const BUILD_OVERLAY_WIDTH: f32 = 640.0;
pub const BUILD_OVERLAY_HEIGHT: f32 = 150.0;

const UGG_COIN_GOLD: u32 = 0xF4C874;
const UGG_BLUE_ARROW: u32 = 0x3273FA;
const UGG_RED_ARROW: u32 = 0xFF4655;

pub struct GoldDiffOverlayView {
    state: Entity<AppState>,
    #[allow(dead_code)]
    subscription: Subscription,
}

impl GoldDiffOverlayView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            subscription,
        }
    }
}

impl Render for GoldDiffOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (cfg, preview, snapshot) = {
            let state = self.state.read(cx);
            (
                state.config.clone(),
                state.preview_overlay_mode,
                state.gold_diff.clone(),
            )
        };

        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width).max(320.0);
        let s = vw / GOLD_BASE_WIDTH;

        // Root must remain 100% transparent so League's Tab scoreboard underneath stays unobstructed.
        let root = div().size_full().relative().text_color(theme::text_primary());

        match snapshot {
            Some(snapshot) => render_scoreboard_gold(root, &snapshot, &cfg, vw, s, preview),
            None => {
                let bar_w = 240.0 * s;
                let bar_x = (vw - bar_w) * 0.5;
                let bar_y =
                    (cfg.scoreboard_first_row_y + 5.0 * cfg.scoreboard_row_step + 12.0) * s;
                root.child(
                    div()
                        .absolute()
                        .left(px(bar_x))
                        .top(px(bar_y))
                        .w(px(bar_w))
                        .h(px(28.0 * s))
                        .px(px(10.0 * s))
                        .rounded(px(6.0 * s))
                        .bg(alpha_hex(0x0B0E14, cfg.overlay_opacity))
                        .border_1()
                        .border_color(theme::border())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0 * s))
                        .text_color(theme::text_muted())
                        .child(t("Waiting for Live Client Data...")),
                )
                .into_any_element()
            }
        }
    }
}

pub struct BuildOverlayView {
    state: Entity<AppState>,
    #[allow(dead_code)]
    subscription: Subscription,
}

impl BuildOverlayView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            subscription,
        }
    }
}

impl Render for BuildOverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (opacity, preview, detail, progress) = {
            let state = self.state.read(cx);
            let opacity = state.config.overlay_opacity;
            let preview = state.preview_overlay_mode;
            let detail = state
                .available_builds
                .get(state.selected_build_idx)
                .map(|build| {
                    let owned = state
                        .build_progress
                        .as_ref()
                        .map(|progress| progress.owned_item_ids.clone())
                        .unwrap_or_default();
                    let mark = |id: u32| (state.item_label(id), owned.contains(&id));
                    (
                        build.champion_name.clone(),
                        build.label.clone(),
                        build
                            .starting_items
                            .iter()
                            .copied()
                            .map(&mark)
                            .collect::<Vec<_>>(),
                        build
                            .core_items
                            .iter()
                            .copied()
                            .map(&mark)
                            .collect::<Vec<_>>(),
                    )
                });
            let progress = state.build_progress.clone();
            (opacity, preview, detail, progress)
        };

        div().size_full().p(px(6.)).child(match detail {
            Some((champion, label, starting, core)) => {
                build_card(champion, label, starting, core, progress, opacity, preview)
            }
            None => hud_shell(opacity)
                .justify_center()
                .child(t("Build advisor appears with a selected build"))
                .into_any_element(),
        })
    }
}

fn render_scoreboard_gold(
    mut root: gpui::Div,
    snapshot: &GoldDiffSnapshot,
    cfg: &AppConfig,
    vw: f32,
    s: f32,
    preview: bool,
) -> gpui::AnyElement {
    let opacity = cfg.overlay_opacity.clamp(0.35, 1.0);
    let badge_w = 90.0 * s;
    let badge_h = 22.0 * s;

    for (idx, lane) in snapshot.lanes.iter().take(5).enumerate() {
        let row_y = (cfg.scoreboard_first_row_y + idx as f32 * cfg.scoreboard_row_step) * s;

        if preview {
            // Ghost scoreboard slot silhouettes visible ONLY in Preview Overlays mode.
            let ghost_w = 468.0 * s;
            let ghost_h = 62.0 * s;
            root = root
                .child(ghost_slot(
                    24.0 * s,
                    row_y - 10.0 * s,
                    ghost_w,
                    ghost_h,
                    s,
                    format!("{} · {}", lane.order_champion, lane.order_player),
                    true,
                ))
                .child(ghost_slot(
                    548.0 * s,
                    row_y - 10.0 * s,
                    ghost_w,
                    ghost_h,
                    s,
                    format!("{} · {}", lane.chaos_champion, lane.chaos_player),
                    false,
                ));
        }

        let order_local = lane.is_local_lane && snapshot.local_team == TeamSide::Order;
        let chaos_local = lane.is_local_lane && snapshot.local_team == TeamSide::Chaos;

        // Left column: ORDER champion vs direct opposite.
        root = root.child(lane_diff_badge(
            cfg.scoreboard_left_col_x * s,
            row_y,
            badge_w,
            badge_h,
            s,
            lane.order_diff,
            order_local,
            opacity,
        ));

        // Right column: CHAOS champion vs direct opposite.
        root = root.child(lane_diff_badge(
            cfg.scoreboard_right_col_x * s,
            row_y,
            badge_w,
            badge_h,
            s,
            -lane.order_diff,
            chaos_local,
            opacity,
        ));
    }

    // Global Team Gold Diff Bar centered below the 5 scoreboard rows (U.GG .team-gold-diff-container).
    let bar_w = 304.0 * s;
    let bar_h = 28.0 * s;
    let bar_x = (vw - bar_w) * 0.5;
    let bar_y = (cfg.scoreboard_first_row_y + 5.0 * cfg.scoreboard_row_step + 12.0) * s;

    let order_gold = snapshot.order_total_gold;
    let chaos_gold = snapshot.chaos_total_gold;
    let order_diff = order_gold as i32 - chaos_gold as i32;
    let abs_diff = order_diff.unsigned_abs();

    let order_winning = order_gold >= chaos_gold;
    let chaos_winning = chaos_gold >= order_gold;

    let order_bg = if order_winning {
        alpha_hex(0x162238, opacity)
    } else {
        alpha_hex(0x0B0E14, opacity)
    };
    let chaos_bg = if chaos_winning {
        alpha_hex(0x2D161E, opacity)
    } else {
        alpha_hex(0x0B0E14, opacity)
    };
    let center_bg = if order_diff > 0 {
        alpha_hex(UGG_BLUE_ARROW, opacity.max(0.88))
    } else if order_diff < 0 {
        alpha_hex(UGG_RED_ARROW, opacity.max(0.88))
    } else {
        alpha_hex(0x1A2130, opacity)
    };
    let center_label = if order_diff > 0 {
        format!("◀ {abs_diff}")
    } else if order_diff < 0 {
        format!("{abs_diff} ▶")
    } else {
        "0".to_string()
    };

    root = root.child(
        div()
            .absolute()
            .left(px(bar_x))
            .top(px(bar_y))
            .w(px(bar_w))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0 * s))
            .child(
                div()
                    .w_full()
                    .h(px(bar_h))
                    .rounded(px(4.0 * s))
                    .overflow_hidden()
                    .border_1()
                    .border_color(alpha_hex(0x2A3346, 0.85))
                    .flex()
                    .items_center()
                    .text_size(px(12.0 * s))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .bg(order_bg)
                            .border_b_2()
                            .border_color(rgb(UGG_BLUE_ARROW))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.0 * s))
                            .child(coin_dot(s))
                            .child(t(order_gold.to_string())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .bg(center_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(0xFFFFFF))
                            .child(t(center_label)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .bg(chaos_bg)
                            .border_b_2()
                            .border_color(rgb(UGG_RED_ARROW))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.0 * s))
                            .child(coin_dot(s))
                            .child(t(chaos_gold.to_string())),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.0 * s))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(alpha_hex(0xE8EEF9, 0.72))
                    .child(t(if preview {
                        "YumYum.gg · PREVIEW"
                    } else {
                        "YumYum.gg"
                    })),
            ),
    );

    root.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn lane_diff_badge(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    s: f32,
    diff: i32,
    is_local: bool,
    opacity: f32,
) -> gpui::Div {
    let arrow = if diff > 0 {
        Some(("▲", rgb(UGG_BLUE_ARROW)))
    } else if diff < 0 {
        Some(("▼", rgb(UGG_RED_ARROW)))
    } else {
        None
    };

    let border = if is_local {
        theme::gold_accent()
    } else {
        alpha_hex(0x2A3346, 0.90)
    };

    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .px(px(6.0 * s))
        .rounded(px(4.0 * s))
        .bg(alpha_hex(0x0B0E14, opacity.max(0.82)))
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(4.0 * s))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0 * s))
                .child(coin_dot(s))
                .child(
                    div()
                        .text_size(px(11.5 * s))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(rgb(0xFFFFFF))
                        .child(t(format_signed(diff))),
                ),
        )
        .when_some(arrow, |el, (glyph, color)| {
            el.child(
                div()
                    .text_size(px(10.0 * s))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(color)
                    .child(t(glyph)),
            )
        })
}

fn ghost_slot(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    s: f32,
    label: String,
    is_order: bool,
) -> gpui::Div {
    let border = if is_order {
        alpha_hex(UGG_BLUE_ARROW, 0.35)
    } else {
        alpha_hex(UGG_RED_ARROW, 0.35)
    };
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .px(px(10.0 * s))
        .py(px(6.0 * s))
        .rounded(px(6.0 * s))
        .bg(alpha_hex(0x0B0E14, 0.42))
        .border_1()
        .border_color(border)
        .flex()
        .items_end()
        .text_size(px(10.0 * s))
        .text_color(alpha_hex(0x8B97AD, 0.85))
        .child(t(label))
}

fn coin_dot(s: f32) -> gpui::Div {
    let d = (8.0 * s).max(5.0);
    div()
        .w(px(d))
        .h(px(d))
        .rounded(px(999.))
        .bg(rgb(UGG_COIN_GOLD))
}

fn alpha_hex(hex: u32, opacity: f32) -> Rgba {
    let mut color = rgb(hex);
    color.a = opacity.clamp(0.0, 1.0);
    color
}

fn hud_shell(opacity: f32) -> gpui::Div {
    div()
        .size_full()
        .px(px(12.))
        .py(px(8.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .rounded(px(12.))
        .bg(theme::overlay_fill(opacity))
        .border_1()
        .border_color(theme::border())
        .text_color(theme::text_primary())
}

fn build_card(
    champion: String,
    label: String,
    starting: Vec<(String, bool)>,
    core: Vec<(String, bool)>,
    progress: Option<yumyum_core::BuildProgress>,
    opacity: f32,
    preview: bool,
) -> gpui::AnyElement {
    let highlight = progress
        .as_ref()
        .map(|progress| progress.highlight)
        .unwrap_or(BuildRowHighlight::Starting);
    let next = progress.and_then(|progress| progress.next_buy);

    hud_shell(opacity)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t(format!("{champion} · {label}"))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::gold_accent())
                        .child(t(highlight_label(highlight))),
                )
                .when(preview, |row| {
                    row.child(div().text_xs().child(t("PREVIEW")))
                }),
        )
        .child(item_strip(
            "Starting",
            &starting,
            highlight == BuildRowHighlight::Starting,
        ))
        .child(item_strip(
            "Core",
            &core,
            highlight != BuildRowHighlight::Starting,
        ))
        .child(match next {
            Some(advice) if advice.affordable_now => div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(999.))
                .bg(theme::green_win())
                .text_color(theme::canvas())
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .child(t(format!("BUY NOW  {}", advice.item_name))),
            Some(advice) => div()
                .text_xs()
                .text_color(theme::text_primary())
                .child(t(format!(
                    "Next Buy  {} · {}g left",
                    advice.item_name, advice.gold_needed_from_pocket
                ))),
            None => div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(t("Build complete")),
        })
        .into_any_element()
}

fn item_strip(title: &str, items: &[(String, bool)], active: bool) -> gpui::Div {
    let line = if items.is_empty() {
        "—".to_string()
    } else {
        items
            .iter()
            .map(|(name, owned)| {
                if *owned {
                    format!("✓ {name}")
                } else {
                    name.clone()
                }
            })
            .collect::<Vec<_>>()
            .join("  ·  ")
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_xs()
        .text_color(if active {
            theme::text_primary()
        } else {
            theme::text_muted()
        })
        .child(
            div()
                .w(px(64.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(t(title)),
        )
        .child(
            div()
                .text_color(if items.iter().any(|(_, owned)| *owned) {
                    theme::green_win()
                } else if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .child(t(line)),
        )
}

fn highlight_label(highlight: BuildRowHighlight) -> &'static str {
    match highlight {
        BuildRowHighlight::Starting => "Starting",
        BuildRowHighlight::CoreAndFourth => "Core + 4th",
        BuildRowHighlight::FourthAndFifth => "4th + 5th",
        BuildRowHighlight::FifthAndSixth => "5th + 6th",
    }
}
