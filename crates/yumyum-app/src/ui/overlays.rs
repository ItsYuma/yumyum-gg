//! Transparent click-through HUD strips. They repaint only when `AppState` notifies.

use gpui::{Context, Entity, Render, Rgba, Subscription, Window, div, prelude::*, px, rgb};
use yumyum_core::{
    AppConfig, BuildRowHighlight, GoldDiffSnapshot, LiveBenchmark, LiveWinProbability,
    SkillAndTrinketAdvice, TrinketSwapHint,
};

use crate::state::AppState;
use crate::theme;
use crate::ui::format::{format_one_decimal, format_percent, format_signed, format_signed_one};
use crate::ui::t;

pub const GOLD_BASE_WIDTH: f32 = 1040.0;
pub const GOLD_BASE_HEIGHT: f32 = 500.0;
pub const BUILD_OVERLAY_WIDTH: f32 = 640.0;
pub const BUILD_OVERLAY_HEIGHT: f32 = 204.0;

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
        let (cfg, preview, snapshot, win) = {
            let state = self.state.read(cx);
            let win = if state.config.show_live_win_prob_overlay {
                state.live_win_prob.clone()
            } else {
                None
            };
            (
                state.config.clone(),
                state.preview_overlay_mode,
                state.gold_diff.clone(),
                win,
            )
        };

        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width).max(320.0);
        let s = vw / GOLD_BASE_WIDTH;

        // Root must remain 100% transparent so League's Tab scoreboard underneath stays unobstructed.
        let root = div()
            .size_full()
            .relative()
            .text_color(theme::text_primary());

        match snapshot {
            Some(snapshot) => {
                render_scoreboard_gold(root, &snapshot, &cfg, vw, s, preview, win.as_ref())
            }
            None => {
                let bar_w = 240.0 * s;
                let bar_x = (vw - bar_w) * 0.5;
                let bar_y = (cfg.scoreboard_first_row_y + 5.0 * cfg.scoreboard_row_step + 12.0) * s;
                root.child(
                    div()
                        .absolute()
                        .left(px(bar_x))
                        .top(px(bar_y))
                        .w(px(bar_w))
                        .h(px(28.0 * s))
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
        let (opacity, preview, detail, progress, skill, benchmark) = {
            let state = self.state.read(cx);
            let opacity = state.config.overlay_opacity;
            let preview = state.preview_overlay_mode;
            let skill = if state.config.show_skill_trinket_overlay {
                state.live_skill_trinket.clone()
            } else {
                None
            };
            let benchmark = if state.config.show_live_benchmark_overlay {
                state.live_benchmark.clone()
            } else {
                None
            };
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
            (opacity, preview, detail, progress, skill, benchmark)
        };

        div().size_full().p(px(6.)).child(match detail {
            Some((champion, label, starting, core)) => build_card(
                champion,
                label,
                starting,
                core,
                BuildCardExtras {
                    progress,
                    skill,
                    benchmark,
                },
                opacity,
                preview,
            ),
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
    win: Option<&LiveWinProbability>,
) -> gpui::AnyElement {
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

        // Left column: ORDER champion vs direct opposite.
        root = root.child(lane_diff_badge(
            cfg.scoreboard_left_col_x * s,
            row_y,
            badge_h,
            s,
            lane.order_diff,
        ));

        // Right column: CHAOS champion vs direct opposite.
        root = root.child(lane_diff_badge(
            cfg.scoreboard_right_col_x * s,
            row_y,
            badge_h,
            s,
            -lane.order_diff,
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

    let center_color = if order_diff > 0 {
        rgb(UGG_BLUE_ARROW)
    } else if order_diff < 0 {
        rgb(UGG_RED_ARROW)
    } else {
        rgb(0xFFFFFF)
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
                    .flex()
                    .items_center()
                    .text_size(px(12.0 * s))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(team_gold_readout(s, order_gold))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(center_color)
                            .child(t(center_label)),
                    )
                    .child(team_gold_readout(s, chaos_gold)),
            )
            .when_some(win, |column, prob| {
                column.child(win_prob_pill(s, cfg.overlay_opacity, prob))
            })
            .child(
                div()
                    .text_size(px(10.0 * s))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(alpha_hex(0xE8EEF9, 0.72))
                    .child(t(if preview { "YumBao preview" } else { "YumBao" })),
            ),
    );

    root.into_any_element()
}

fn lane_diff_badge(x: f32, y: f32, h: f32, s: f32, diff: i32) -> gpui::Div {
    let arrow = if diff > 0 {
        Some(("▲", rgb(UGG_BLUE_ARROW)))
    } else if diff < 0 {
        Some(("▼", rgb(UGG_RED_ARROW)))
    } else {
        None
    };

    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .h(px(h))
        .flex()
        .items_center()
        .gap(px(4.0 * s))
        .child(
            div()
                .text_size(px(11.5 * s))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(UGG_COIN_GOLD))
                .child(t(format_signed(diff))),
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

fn team_gold_readout(s: f32, gold: u32) -> gpui::Div {
    div()
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.0 * s))
        .text_color(rgb(0xFFFFFF))
        .child(coin_dot(s))
        .child(t(gold.to_string()))
}

fn ghost_slot(x: f32, y: f32, w: f32, h: f32, s: f32, label: String, is_order: bool) -> gpui::Div {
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
        .w_full()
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

struct BuildCardExtras {
    progress: Option<yumyum_core::BuildProgress>,
    skill: Option<SkillAndTrinketAdvice>,
    benchmark: Option<LiveBenchmark>,
}

fn build_card(
    champion: String,
    label: String,
    starting: Vec<(String, bool)>,
    core: Vec<(String, bool)>,
    extras: BuildCardExtras,
    opacity: f32,
    preview: bool,
) -> gpui::AnyElement {
    let BuildCardExtras {
        progress,
        skill,
        benchmark,
    } = extras;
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
        .when(skill.is_some() || benchmark.is_some(), |shell| {
            shell.child(advisor_pills(skill.as_ref(), benchmark.as_ref()))
        })
        .into_any_element()
}

fn win_prob_pill(s: f32, opacity: f32, prob: &LiveWinProbability) -> gpui::Div {
    let share = prob.ally_share.clamp(0.0, 1.0);
    let blue = (share * 100.0).round() as i32;
    let red = 100 - blue;
    div()
        .w_full()
        .px(px(8.0 * s))
        .py(px(4.0 * s))
        .rounded(px(999.))
        .bg(theme::overlay_fill(opacity))
        .border_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(3.0 * s))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0 * s))
                .text_size(px(11.0 * s))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(
                    div()
                        .text_color(theme::blue_order())
                        .child(t(format!("{blue}% Blue"))),
                )
                .child(div().text_color(theme::text_muted()).child(t("·")))
                .child(
                    div()
                        .text_color(theme::red_chaos())
                        .child(t(format!("{red}% Red"))),
                ),
        )
        .child(tiny_share_bar(s, share))
}

fn tiny_share_bar(s: f32, share: f32) -> gpui::Div {
    let share = share.clamp(0.0, 1.0);
    div()
        .h(px((4.0 * s).max(3.0)))
        .w_full()
        .rounded(px(999.))
        .overflow_hidden()
        .flex()
        .bg(theme::red_chaos())
        .child(
            div()
                .h_full()
                .flex_grow((share * 100.0).max(0.01))
                .bg(theme::blue_order()),
        )
        .child(div().h_full().flex_grow(((1.0 - share) * 100.0).max(0.01)))
}

fn advisor_pills(
    skill: Option<&SkillAndTrinketAdvice>,
    benchmark: Option<&LiveBenchmark>,
) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .when_some(skill, |column, advice| column.child(skill_row(advice)))
        .when_some(benchmark, |column, bench| {
            column.child(benchmark_strip(bench))
        })
        .into_any_element()
}

fn skill_row(advice: &SkillAndTrinketAdvice) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(skill_pill(advice))
        .when_some(advice.trinket.as_ref(), |row, hint| {
            row.child(trinket_pill(hint))
        })
}

fn skill_pill(advice: &SkillAndTrinketAdvice) -> gpui::AnyElement {
    match advice.next_skill {
        Some(skill) if advice.level_up_now => div()
            .px(px(8.))
            .py(px(2.))
            .rounded(px(999.))
            .bg(theme::primary())
            .text_color(theme::primary_fg())
            .text_xs()
            .font_weight(gpui::FontWeight::BOLD)
            .child(t(format!("LEVEL UP {skill}")))
            .into_any_element(),
        Some(skill) => div()
            .text_xs()
            .text_color(theme::text_muted())
            .child(t(format!("Next: {skill}")))
            .into_any_element(),
        None => div()
            .text_xs()
            .text_color(theme::text_muted())
            .child(t("Skills maxed"))
            .into_any_element(),
    }
}

fn trinket_pill(hint: &TrinketSwapHint) -> gpui::AnyElement {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(999.))
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::border())
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme::text_primary())
        .child(t(format!("Swap to {}", hint.suggested_name)))
        .into_any_element()
}

fn benchmark_strip(bench: &LiveBenchmark) -> gpui::AnyElement {
    let vs = if bench.comparing_opponent {
        bench.opponent_champion.as_deref().unwrap_or("lane")
    } else {
        "role"
    };
    let line = format!(
        "CS/m {} ({} vs {vs}) · GPM {:.0} · KP {} · Vis {}/m",
        format_one_decimal(bench.cs_per_min),
        format_signed_one(bench.cs_per_min_delta),
        bench.gold_per_min,
        format_percent(bench.kill_participation),
        format_one_decimal(bench.vision_per_min),
    );
    div()
        .text_xs()
        .text_color(theme::text_primary())
        .truncate()
        .child(t(line))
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

pub const LIVE_OVERLAY_WIDTH: f32 = 760.0;
pub const LIVE_OVERLAY_HEIGHT: f32 = 318.0;

pub struct LiveOverlayView {
    state: Entity<AppState>,
    #[allow(dead_code)]
    subscription: Subscription,
}

impl LiveOverlayView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            subscription,
        }
    }
}

impl Render for LiveOverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (hotkey, rows) = {
            let state = self.state.read(cx);
            let hotkey = state.config.live_overlay_hotkey.display();
            let rows = state.live.roster.as_ref().map(|roster| {
                roster
                    .rows()
                    .into_iter()
                    .filter_map(|row| {
                        let ally = roster.allies.get(row.ally_index)?;
                        let enemy = roster.enemies.get(row.enemy_index)?;
                        Some((
                            yumyum_core::lane_label(row.role).to_string(),
                            ally.riot_id.game_name.clone(),
                            ally.champion_name.clone(),
                            enemy.champion_name.clone(),
                            enemy.is_hidden,
                            row.fixed,
                        ))
                    })
                    .collect::<Vec<_>>()
            });
            (hotkey, rows.unwrap_or_default())
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(LIVE_OVERLAY_WIDTH))
                    .h(px(LIVE_OVERLAY_HEIGHT))
                    .rounded(px(12.))
                    .bg(theme::live_overlay_card())
                    .border_1()
                    .border_color(theme::live_overlay_border())
                    .flex()
                    .flex_col()
                    .text_color(theme::live_overlay_fg())
                    .child(
                        div()
                            .h(px(38.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(t("Live")),
                            )
                            .child(crate::ui::shadcn::keycap(hotkey)),
                    )
                    .children(rows.into_iter().map(|row| {
                        div()
                            .h(px(50.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(theme::live_overlay_border())
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .child(t(format!("{}  {}", row.1, row.2))),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(t(row.0)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .child(t(if row.4 {
                                        format!("{}  Hidden", row.3)
                                    } else {
                                        row.3
                                    })),
                            )
                    }))
                    .child(
                        div()
                            .h(px(28.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.))
                            .text_color(theme::live_overlay_muted())
                            .child(t(
                                "推定  Enemy lanes inferred · dots = confidence · fix pairings in the Live tab",
                            ))
                            .child(t("Click-through")),
                    ),
            )
    }
}
