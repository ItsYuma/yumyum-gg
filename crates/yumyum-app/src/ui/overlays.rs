//! Transparent click-through HUD strips. They repaint only when `AppState` notifies.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Entity, FontWeight, ObjectFit, Render, Rgba, Subscription, Window, div,
    img, prelude::*, px, rgb,
};
use yumyum_core::{
    AppConfig, BuildRowHighlight, GoldDiffSnapshot, LiveBenchmark, LiveWinProbability,
};

use crate::icons::IconKey;
use crate::state::AppState;
use crate::theme;
use crate::ui::format::{format_one_decimal, format_percent, format_signed, format_signed_one};
use crate::ui::t;

pub use crate::overlay_layout::{
    BENCHMARK_OVERLAY_HEIGHT, BENCHMARK_OVERLAY_WIDTH, BUILD_OVERLAY_HEIGHT, BUILD_OVERLAY_WIDTH,
    GOLD_BASE_HEIGHT, GOLD_BASE_WIDTH, LIVE_OVERLAY_HEIGHT, LIVE_OVERLAY_WIDTH, SKILL_BADGE,
    SKILL_GAP, SKILL_OVERLAY_HEIGHT, SKILL_OVERLAY_WIDTH, SKILL_PAD_BOTTOM, SKILL_PAD_X,
    SKILL_SLOT, TRINKET_OVERLAY_HEIGHT, TRINKET_OVERLAY_WIDTH,
};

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
                state.live.win_prob().cloned()
            } else {
                None
            };
            (
                state.config.clone(),
                state.live.preview_overlay(),
                state.live.gold_diff().cloned(),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = {
            let state = self.state.read(cx);
            let owned = state
                .build_progress
                .as_ref()
                .map(|progress| progress.owned_item_ids.clone())
                .unwrap_or_default();
            let glyph = |id: u32| ItemGlyph {
                name: state.item_label(id),
                owned: owned.contains(&id),
                icon: state.icons.path(&IconKey::Item(id)),
            };
            let detail = state
                .builds
                .builds()
                .get(state.builds.selected_index())
                .map(|build| {
                    let situational = build
                        .fourth_options
                        .first()
                        .map(|option| option.item_id)
                        .into_iter()
                        .chain(build.fifth_options.first().map(|option| option.item_id))
                        .chain(build.sixth_options.first().map(|option| option.item_id))
                        .filter(|id| *id > 0)
                        .map(glyph)
                        .collect::<Vec<_>>();
                    BuildModel {
                        champion: build.champion_name.clone(),
                        label: build.label.clone(),
                        starting: build
                            .starting_items
                            .iter()
                            .copied()
                            .filter(|id| *id > 0)
                            .map(glyph)
                            .collect(),
                        core: build
                            .core_items
                            .iter()
                            .copied()
                            .filter(|id| *id > 0)
                            .map(glyph)
                            .collect(),
                        situational,
                    }
                });
            let next_id = state
                .build_progress
                .as_ref()
                .and_then(|progress| progress.next_buy.as_ref().map(|advice| advice.item_id));
            let next_icon = next_id.and_then(|id| state.icons.path(&IconKey::Item(id)));
            BuildRender {
                opacity: state.config.overlay_opacity,
                preview: state.live.preview_overlay(),
                detail,
                progress: state.build_progress.clone(),
                next_icon,
            }
        };
        let s = viewport_scale(window, BUILD_OVERLAY_WIDTH);
        div().size_full().child(match model.detail {
            Some(detail) => build_card(
                detail,
                model.progress,
                model.next_icon,
                model.opacity,
                model.preview,
                s,
            ),
            None => hud_card(model.opacity, s)
                .justify_center()
                .child(
                    div()
                        .text_size(px(12. * s))
                        .text_color(theme::text_muted())
                        .child(t("Build advisor appears with a selected build")),
                )
                .into_any_element(),
        })
    }
}

pub struct SkillUpOverlayView {
    state: Entity<AppState>,
    #[allow(dead_code)]
    subscription: Subscription,
}

impl SkillUpOverlayView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            subscription,
        }
    }
}

impl Render for SkillUpOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (preview, advice) = {
            let state = self.state.read(cx);
            (
                state.live.preview_overlay(),
                state.live.skill_trinket().cloned(),
            )
        };
        let s = viewport_scale(window, SKILL_OVERLAY_WIDTH);
        let active = advice.as_ref().and_then(|advice| advice.next_skill);
        let slots = ['Q', 'W', 'E', 'R'];
        div()
            .size_full()
            .px(px(SKILL_PAD_X * s))
            .pb(px(SKILL_PAD_BOTTOM * s))
            .flex()
            .items_end()
            .gap(px(SKILL_GAP * s))
            .children(
                slots
                    .into_iter()
                    .map(|slot| skill_column(s, slot, active == Some(slot), preview)),
            )
    }
}

pub struct TrinketOverlayView {
    state: Entity<AppState>,
    #[allow(dead_code)]
    subscription: Subscription,
}

impl TrinketOverlayView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            subscription,
        }
    }
}

impl Render for TrinketOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (opacity, preview, hint, icon) = {
            let state = self.state.read(cx);
            let preview = state.live.preview_overlay();
            let hint = state
                .live
                .skill_trinket()
                .and_then(|advice| advice.trinket.clone());
            let icon = hint
                .as_ref()
                .map(|hint| hint.suggested_trinket_id)
                .or(preview.then_some(3364))
                .and_then(|id| state.icons.path(&IconKey::Item(id)));
            (state.config.overlay_opacity, preview, hint, icon)
        };
        let s = viewport_scale(window, TRINKET_OVERLAY_WIDTH);
        if hint.is_none() && !preview {
            return div().size_full().into_any_element();
        }
        let (headline, reason) = match hint.as_ref() {
            Some(hint) => (
                trinket_headline(&hint.suggested_name),
                trinket_reason_line(&hint.reason).to_string(),
            ),
            None => (
                "Swap to Oracle Lens".to_string(),
                "Lv 9+ vision".to_string(),
            ),
        };
        hud_card(opacity, s)
            .flex_row()
            .items_center()
            .gap(px(8. * s))
            .child(item_glyph(
                &ItemGlyph {
                    name: headline.clone(),
                    owned: false,
                    icon,
                },
                36. * s,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(2. * s))
                    .child(
                        div()
                            .text_size(px(13. * s))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(t(headline)),
                    )
                    .child(
                        div()
                            .text_size(px(11. * s))
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(t(reason)),
                    ),
            )
            .into_any_element()
    }
}

pub struct BenchmarkOverlayView {
    state: Entity<AppState>,
    #[allow(dead_code)]
    subscription: Subscription,
}

impl BenchmarkOverlayView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            subscription,
        }
    }
}

impl Render for BenchmarkOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (opacity, bench, portrait) = {
            let state = self.state.read(cx);
            let opponent = state
                .live
                .benchmark()
                .and_then(|bench| bench.opponent_champion.clone());
            let portrait = opponent.and_then(|name| {
                let key = {
                    let catalog = state
                        .champ_catalog
                        .read()
                        .unwrap_or_else(|err| err.into_inner());
                    crate::icons::resolve_champion_key(&catalog, 0, &name)
                };
                key.and_then(|key| state.icons.path(&IconKey::Champion(key)))
            });
            (
                state.config.overlay_opacity,
                state.live.benchmark().cloned(),
                portrait,
            )
        };
        let s = viewport_scale(window, BENCHMARK_OVERLAY_WIDTH);
        let card = hud_card(opacity, s);
        match bench {
            Some(bench) => card.child(benchmark_body(&bench, portrait, s)),
            None => card.justify_center().child(
                div()
                    .text_size(px(12. * s))
                    .text_color(theme::text_muted())
                    .child(t("Waiting for the match")),
            ),
        }
        .into_any_element()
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
        theme::on_scrim()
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
        .text_color(theme::on_scrim())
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

struct BuildRender {
    opacity: f32,
    preview: bool,
    detail: Option<BuildModel>,
    progress: Option<yumyum_core::BuildProgress>,
    next_icon: Option<PathBuf>,
}

struct BuildModel {
    champion: String,
    label: String,
    starting: Vec<ItemGlyph>,
    core: Vec<ItemGlyph>,
    situational: Vec<ItemGlyph>,
}

struct ItemGlyph {
    name: String,
    owned: bool,
    icon: Option<PathBuf>,
}

fn build_card(
    model: BuildModel,
    progress: Option<yumyum_core::BuildProgress>,
    next_icon: Option<PathBuf>,
    opacity: f32,
    preview: bool,
    s: f32,
) -> gpui::AnyElement {
    let highlight = progress
        .as_ref()
        .map(|progress| progress.highlight)
        .unwrap_or(BuildRowHighlight::Starting);
    let next = progress.and_then(|progress| progress.next_buy);
    let next_glyph = next.as_ref().map(|advice| ItemGlyph {
        name: advice.item_name.clone(),
        owned: false,
        icon: next_icon,
    });

    hud_card(opacity, s)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6. * s))
                .child(
                    div()
                        .min_w(px(0.))
                        .flex_1()
                        .text_size(px(12. * s))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(t(format!("{} · {}", model.champion, model.label))),
                )
                .child(
                    div()
                        .text_size(px(10. * s))
                        .text_color(theme::text_muted())
                        .child(t(highlight_label(highlight))),
                )
                .when(preview, |row| {
                    row.child(
                        div()
                            .text_size(px(10. * s))
                            .text_color(theme::text_muted())
                            .child(t("Preview")),
                    )
                }),
        )
        .child(icon_block(
            "Starting",
            &model.starting,
            highlight == BuildRowHighlight::Starting,
            false,
            s,
        ))
        .child(icon_block(
            "Core",
            &model.core,
            highlight != BuildRowHighlight::Starting,
            true,
            s,
        ))
        .child(icon_block(
            "Situational",
            &model.situational,
            matches!(
                highlight,
                BuildRowHighlight::FourthAndFifth | BuildRowHighlight::FifthAndSixth
            ),
            false,
            s,
        ))
        .child(next_buy_row(next.as_ref(), next_glyph, s))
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

fn hud_card(opacity: f32, s: f32) -> gpui::Div {
    div()
        .size_full()
        .px(px(10. * s))
        .py(px(8. * s))
        .flex()
        .flex_col()
        .gap(px(6. * s))
        .rounded(px((10. * s).max(8.)))
        .bg(theme::overlay_fill(opacity))
        .border_1()
        .border_color(theme::border())
        .text_color(theme::text_primary())
}

fn viewport_scale(window: &Window, base: f32) -> f32 {
    let width = f32::from(window.viewport_size().width).max(1.0);
    (width / base).clamp(0.5, 3.0)
}

fn icon_block(title: &str, items: &[ItemGlyph], active: bool, chevrons: bool, s: f32) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3. * s))
        .child(
            div()
                .text_size(px(10. * s))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .child(t(title)),
        )
        .child(icon_sequence(items, chevrons, s))
}

fn icon_sequence(items: &[ItemGlyph], chevrons: bool, s: f32) -> gpui::Div {
    let mut row = div().flex().items_center().gap(px(4. * s));
    if items.is_empty() {
        return row.child(
            div()
                .text_size(px(11. * s))
                .text_color(theme::text_muted())
                .child(t("—")),
        );
    }
    for (index, item) in items.iter().enumerate() {
        if chevrons && index > 0 {
            row = row.child(
                div()
                    .text_size(px(14. * s))
                    .text_color(theme::text_muted())
                    .child(t("›")),
            );
        }
        row = row.child(item_glyph(item, 26. * s));
    }
    row
}

fn item_glyph(item: &ItemGlyph, size: f32) -> gpui::Div {
    let radius = (size * 0.18).max(3.0);
    let mut tile = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::secondary())
        .border_1()
        .border_color(if item.owned {
            theme::green_win()
        } else {
            theme::image_outline()
        })
        .flex()
        .items_center()
        .justify_center()
        .when(item.owned, |tile| tile.opacity(0.48));
    if let Some(path) = &item.icon {
        tile = tile.child(img(path.clone()).size_full().object_fit(ObjectFit::Cover));
    } else {
        let mark = item
            .name
            .chars()
            .find(|ch| ch.is_ascii_alphanumeric())
            .unwrap_or('?')
            .to_ascii_uppercase();
        tile = tile.child(
            div()
                .text_size(px((size * 0.42).clamp(9., 16.)))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::text_muted())
                .child(t(mark.to_string())),
        );
    }
    tile
}

fn next_buy_row(
    advice: Option<&yumyum_core::NextBuyAdvice>,
    glyph: Option<ItemGlyph>,
    s: f32,
) -> gpui::Div {
    let row = div().flex().items_center().gap(px(8. * s));
    match (advice, glyph) {
        (Some(advice), Some(glyph)) if advice.affordable_now => {
            row.child(item_glyph(&glyph, 28. * s)).child(
                div()
                    .px(px(8. * s))
                    .py(px(3. * s))
                    .rounded(px(999.))
                    .bg(theme::green_win())
                    .text_color(theme::canvas())
                    .text_size(px(11. * s))
                    .font_weight(FontWeight::BOLD)
                    .child(t("Buy now")),
            )
        }
        (Some(advice), Some(glyph)) => row.child(item_glyph(&glyph, 28. * s)).child(
            div()
                .text_size(px(12. * s))
                .font_family(theme::mono())
                .child(t(format!("{}g left", advice.gold_needed_from_pocket))),
        ),
        _ => row.child(
            div()
                .text_size(px(11. * s))
                .text_color(theme::text_muted())
                .child(t("Build complete")),
        ),
    }
}

fn skill_column(s: f32, slot: char, active: bool, preview: bool) -> gpui::Div {
    let show_frame = active || preview;
    div()
        .w(px(SKILL_SLOT * s))
        .h_full()
        .flex()
        .flex_col()
        .justify_end()
        .gap(px(2. * s))
        .child(if active {
            div()
                .h(px((SKILL_BADGE * s - 2. * s).max(12.)))
                .px(px(4. * s))
                .rounded(px(999.))
                .bg(theme::primary())
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11. * s))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::primary_fg())
                .child(t(format!("▲ {slot}")))
        } else {
            div().h(px((SKILL_BADGE * s - 2. * s).max(12.)))
        })
        .child(
            div()
                .w_full()
                .h(px(SKILL_SLOT * s))
                .rounded(px(6. * s))
                .when(active, |frame| frame.border_2().border_color(theme::ring()))
                .when(!active && show_frame, |frame| {
                    frame
                        .border_1()
                        .border_color(theme::with_alpha(theme::palette().ring, 0.55))
                }),
        )
}

fn benchmark_body(bench: &LiveBenchmark, portrait: Option<PathBuf>, s: f32) -> gpui::Div {
    let (pace_bg, pace_ink) = pace_style(&bench.pace_label);
    div()
        .flex()
        .flex_col()
        .gap(px(6. * s))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6. * s))
                .child(metric_badge("CS", s))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(13. * s))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(format!("{}/m", format_one_decimal(bench.cs_per_min)))),
                )
                .when_some(portrait, |row, path| {
                    row.child(round_portrait(path, 18. * s))
                })
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(12. * s))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(delta_ink(bench.cs_per_min_delta))
                        .child(t(format_signed_one(bench.cs_per_min_delta))),
                )
                .child(
                    div()
                        .ml_auto()
                        .px(px(7. * s))
                        .py(px(2. * s))
                        .rounded(px(999.))
                        .bg(pace_bg)
                        .text_size(px(11. * s))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pace_ink)
                        .child(t(bench.pace_label.clone())),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14. * s))
                .child(metric_cell("GPM", format!("{:.0}", bench.gold_per_min), s))
                .child(metric_cell(
                    "KP",
                    format_percent(bench.kill_participation),
                    s,
                ))
                .child(metric_cell(
                    "Vis",
                    format!("{}/m", format_one_decimal(bench.vision_per_min)),
                    s,
                )),
        )
}

fn metric_badge(label: &str, s: f32) -> gpui::Div {
    div()
        .px(px(5. * s))
        .py(px(2. * s))
        .rounded(px(4. * s))
        .bg(theme::secondary())
        .text_size(px(10. * s))
        .font_weight(FontWeight::BOLD)
        .text_color(theme::text_primary())
        .child(t(label.to_string()))
}

fn metric_cell(label: &str, value: String, s: f32) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4. * s))
        .child(
            div()
                .text_size(px(10. * s))
                .text_color(theme::text_muted())
                .child(t(label.to_string())),
        )
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(12. * s))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t(value)),
        )
}

fn round_portrait(path: PathBuf, size: f32) -> gpui::Div {
    div()
        .w(px(size))
        .h(px(size))
        .rounded(px(999.))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::image_outline())
        .child(img(path).size_full().object_fit(ObjectFit::Cover))
}

fn pace_style(label: &str) -> (Rgba, Rgba) {
    match label {
        "Ahead" => (
            theme::with_alpha(theme::palette().positive, 0.18),
            theme::green_win(),
        ),
        "Behind" => (
            theme::with_alpha(theme::palette().destructive, 0.16),
            theme::red_chaos(),
        ),
        _ => (theme::secondary(), theme::text_muted()),
    }
}

fn delta_ink(value: f32) -> Rgba {
    let sign = if !value.is_finite() || value.abs() < 0.05 {
        0
    } else if value > 0.0 {
        1
    } else {
        -1
    };
    theme::signed_delta_color(sign)
}

pub(crate) fn trinket_headline(name: &str) -> String {
    let short = if name.contains("Farsight") {
        "Farsight"
    } else if name.trim().is_empty() {
        "trinket"
    } else {
        name
    };
    format!("Swap to {short}")
}

pub(crate) fn trinket_reason_line(reason: &str) -> &'static str {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("quest") {
        "Quest done"
    } else if lower.contains("level 9") {
        "Lv 9+ vision"
    } else if lower.contains("level 6") {
        "Lv 6+ vision"
    } else if lower.contains("10:00") || lower.contains("past 10") {
        "Past 10:00"
    } else if lower.contains("8:00") || lower.contains("past 8") {
        "Past 8:00"
    } else {
        "Vision"
    }
}

fn highlight_label(highlight: BuildRowHighlight) -> &'static str {
    match highlight {
        BuildRowHighlight::Starting => "Starting",
        BuildRowHighlight::CoreAndFourth => "Core",
        BuildRowHighlight::FourthAndFifth => "Situational",
        BuildRowHighlight::FifthAndSixth => "Situational",
    }
}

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
        let model = {
            let state = self.state.read(cx);
            live_overlay_model(state)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::live_overlay_card())
            .border_1()
            .border_color(theme::live_overlay_border())
            .text_color(theme::live_overlay_fg())
            .overflow_hidden()
            .child(overlay_header(&model))
            .children(model.rows.into_iter().map(overlay_row))
            .child(overlay_footer())
    }
}

struct LiveOverlayModel {
    hotkey: String,
    queue_clock: Option<String>,
    ally_avg: Option<String>,
    enemy_avg: Option<String>,
    rows: Vec<OverlayLane>,
}

fn live_overlay_model(state: &AppState) -> LiveOverlayModel {
    let hotkey = state.config.live_overlay_hotkey.display();
    let Some(roster) = state.live_board.roster.as_ref() else {
        return LiveOverlayModel {
            hotkey,
            queue_clock: None,
            ally_avg: None,
            enemy_avg: None,
            rows: Vec::new(),
        };
    };
    let rows = roster
        .rows()
        .into_iter()
        .filter_map(|row| {
            let ally = roster.allies.get(row.ally_index)?;
            let enemy = roster.enemies.get(row.enemy_index)?;
            Some(OverlayLane {
                lane: yumyum_core::lane_label(row.role).to_string(),
                fixed: row.fixed,
                dots: row.confidence.dots(),
                ally: overlay_seat(state, ally),
                enemy: overlay_seat(state, enemy),
            })
        })
        .collect();
    LiveOverlayModel {
        hotkey,
        queue_clock: Some(format!(
            "{} · {}",
            yumyum_core::queue_live_label(roster.queue),
            yumyum_core::format_game_clock(roster.game_length_secs),
        )),
        ally_avg: team_avg_label(&roster.allies),
        enemy_avg: team_avg_label(&roster.enemies),
        rows,
    }
}

fn team_avg_label(players: &[yumyum_core::LiveParticipant]) -> Option<String> {
    let ranks: Vec<_> = players
        .iter()
        .filter_map(|player| player.rank.clone())
        .collect();
    yumyum_core::compute_team_avg_rank(&ranks).map(|summary| summary.label)
}

fn overlay_header(model: &LiveOverlayModel) -> AnyElement {
    div()
        .h(px(38.))
        .px(px(12.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(overlay_header_lead(model))
        .child(overlay_header_matchup(model))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .justify_end()
                .child(overlay_keycap(model.hotkey.clone())),
        )
        .into_any_element()
}

fn overlay_header_lead(model: &LiveOverlayModel) -> AnyElement {
    let mut lead = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_hidden()
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("Live")),
        );
    if model.queue_clock.is_some() {
        lead = lead.child(
            div()
                .w(px(7.))
                .h(px(7.))
                .flex_shrink_0()
                .rounded(px(4.))
                .bg(theme::live_overlay_positive()),
        );
    }
    if let Some(clock) = &model.queue_clock {
        lead = lead.child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_size(px(11.))
                .text_color(theme::live_overlay_muted())
                .child(t(clock.clone())),
        );
    }
    lead.into_any_element()
}

fn overlay_header_matchup(model: &LiveOverlayModel) -> AnyElement {
    if model.ally_avg.is_none() && model.enemy_avg.is_none() {
        return div().flex_shrink_0().into_any_element();
    }
    let ally = model.ally_avg.clone().unwrap_or_else(|| "—".into());
    let enemy = model.enemy_avg.clone().unwrap_or_else(|| "—".into());
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .text_size(px(12.))
        .text_color(theme::live_overlay_fg())
        .child(t(format!("Blue · {ally} ")))
        .child(div().font_family(theme::cjk()).child(t("対")))
        .child(t(format!(" {enemy} · Red")))
        .into_any_element()
}

fn overlay_footer() -> AnyElement {
    div()
        .min_h(px(28.))
        .px(px(12.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .flex_shrink_0()
        .text_size(px(11.))
        .text_color(theme::live_overlay_muted())
        .child(
            div()
                .px(px(4.))
                .h(px(16.))
                .rounded(px(3.))
                .border_1()
                .border_dashed()
                .border_color(theme::live_overlay_border())
                .font_family(theme::cjk())
                .text_size(px(10.))
                .flex()
                .items_center()
                .child(t("推定")),
        )
        .child(div().text_color(theme::live_overlay_subtle()).child(t(
            "Enemy lanes inferred · dots = confidence · fix pairings in the Live tab",
        )))
        .child(div().flex_1().min_w(px(0.)))
        .child(t("Click-through"))
        .into_any_element()
}

struct OverlayLane {
    lane: String,
    fixed: bool,
    dots: u8,
    ally: OverlaySeat,
    enemy: OverlaySeat,
}

struct OverlaySeat {
    hidden: bool,
    name: String,
    champion: String,
    rank: String,
    record: String,
    win_rate: Option<f32>,
    icon: Option<PathBuf>,
    kanji: Option<(&'static str, String, crate::theme::TagTone)>,
    rank_icon: Option<PathBuf>,
    ticks: Vec<bool>,
}

fn overlay_seat(state: &AppState, player: &yumyum_core::LiveParticipant) -> OverlaySeat {
    let rank = player
        .rank
        .as_ref()
        .map(|rank| yumyum_core::format_short_rank(&rank.tier, &rank.division, rank.lp))
        .unwrap_or_else(|| "—".into());
    let games = player.champ_games;
    let (record, win_rate) =
        if player.history_status == yumyum_core::FetchCellStatus::Ready && games > 0 {
            let wr = ((player.champ_wins as f32 / games as f32) * 100.0).clamp(0.0, 100.0);
            (format!("{games}g · {wr:.0}%"), Some(wr))
        } else {
            ("—".into(), None)
        };
    OverlaySeat {
        hidden: player.is_hidden,
        name: player.riot_id.game_name.clone(),
        champion: player.champion_name.clone(),
        rank,
        record,
        win_rate,
        icon: champion_icon(state, player.champion_id, &player.champion_name),
        kanji: player.stamps.first().map(|stamp| {
            (
                stamp.kanji,
                stamp.label.clone(),
                match stamp.tone {
                    yumyum_core::HankoTone::Primary => crate::theme::TagTone::Primary,
                    yumyum_core::HankoTone::Warning => crate::theme::TagTone::Warning,
                    yumyum_core::HankoTone::Positive => crate::theme::TagTone::Positive,
                    yumyum_core::HankoTone::Danger => crate::theme::TagTone::Danger,
                    yumyum_core::HankoTone::Gold => crate::theme::TagTone::Gold,
                    yumyum_core::HankoTone::Neutral => crate::theme::TagTone::Neutral,
                },
            )
        }),
        rank_icon: player
            .rank
            .as_ref()
            .and_then(|rank| state.icons.path(&crate::icons::IconKey::rank(&rank.tier))),
        ticks: player.last_10.clone(),
    }
}

fn champion_icon(state: &AppState, id: u32, name: &str) -> Option<PathBuf> {
    if id == 0 {
        return None;
    }
    let catalog = state
        .champ_catalog
        .read()
        .unwrap_or_else(|error| error.into_inner());
    crate::icons::resolve_champion_key(&catalog, id, name)
        .and_then(|key| state.icons.path(&crate::icons::IconKey::Champion(key)))
}

fn overlay_row(row: OverlayLane) -> AnyElement {
    div()
        .flex_1()
        .min_h(px(0.))
        .px(px(8.))
        .flex()
        .items_center()
        .overflow_hidden()
        .border_b_1()
        .border_color(theme::live_overlay_border())
        .child(overlay_half(&row.ally, false))
        .child(overlay_spine(&row))
        .child(overlay_half(&row.enemy, true))
        .into_any_element()
}

fn overlay_spine(row: &OverlayLane) -> AnyElement {
    div()
        .w(px(44.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .child(t(row.lane.clone())),
        )
        .child(if row.fixed {
            div()
                .w(px(5.))
                .h(px(5.))
                .rounded(px(1.))
                .bg(theme::live_overlay_primary())
        } else {
            overlay_dots(row.dots)
        })
        .into_any_element()
}

fn overlay_dots(filled: u8) -> gpui::Div {
    let mut row = div().flex().items_center().gap(px(3.));
    for index in 0..3 {
        let on = index < filled;
        row = row.child(div().w(px(4.)).h(px(4.)).rounded(px(2.)).bg(if on {
            theme::live_overlay_fg()
        } else {
            theme::live_overlay_border()
        }));
    }
    row
}

fn overlay_half(seat: &OverlaySeat, enemy: bool) -> AnyElement {
    let mut half = div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(6.));
    if enemy {
        half = half.flex_row_reverse();
    }
    half = half.child(overlay_icon(seat.icon.clone()));
    if seat.hidden {
        let mut text = div()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(1.));
        if enemy {
            text = text.items_end();
        }
        return half
            .child(
                text.child(overlay_name(&seat.champion))
                    .child(overlay_caption("Hidden", theme::live_overlay_subtle())),
            )
            .into_any_element();
    }
    let label = if seat.name.is_empty() {
        seat.champion.as_str()
    } else {
        seat.name.as_str()
    };
    let mut identity = div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(1.));
    if enemy {
        identity = identity.items_end();
    }
    let mut rank_line = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .min_w(px(0.))
        .overflow_hidden();
    if enemy {
        rank_line = rank_line.flex_row_reverse();
    }
    rank_line = rank_line
        .when_some(seat.rank_icon.clone(), |row, path| {
            row.child(rank_seal(Some(path), 15.0))
        })
        .child(overlay_caption(&seat.rank, theme::live_overlay_muted()));
    identity = identity.child(overlay_name(label)).child(rank_line);
    let mut stats = div().flex_shrink_0().flex().flex_col().gap(px(2.));
    if enemy {
        stats = stats.items_start();
    } else {
        stats = stats.items_end();
    }
    stats = stats.child(overlay_record(seat));
    if let Some((kanji, label, tone)) = seat.kanji.as_ref() {
        stats = stats.child(overlay_mini_stamp(kanji, label, *tone));
    } else if !seat.ticks.is_empty() {
        stats = stats.child(overlay_ticks(&seat.ticks));
    }
    half.child(identity).child(stats).into_any_element()
}

fn overlay_name(text: &str) -> AnyElement {
    div()
        .min_w(px(0.))
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::live_overlay_fg())
        .child(t(text.to_string()))
        .into_any_element()
}

fn overlay_caption(text: &str, color: Rgba) -> AnyElement {
    div()
        .min_w(px(0.))
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .text_size(px(11.))
        .text_color(color)
        .child(t(text.to_string()))
        .into_any_element()
}

fn overlay_record(seat: &OverlaySeat) -> AnyElement {
    let color = match seat.win_rate {
        Some(wr) => theme::live_overlay_winrate_color(wr),
        None => theme::live_overlay_muted(),
    };
    div()
        .font_family(theme::mono())
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_color(color)
        .child(t(seat.record.clone()))
        .into_any_element()
}

fn rank_seal(path: Option<PathBuf>, size: f32) -> AnyElement {
    let Some(path) = path else {
        return div().into_any_element();
    };
    img(path)
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
        .flex_shrink_0()
        .into_any_element()
}

fn overlay_keycap(label: String) -> AnyElement {
    div()
        .flex_shrink_0()
        .h(px(18.))
        .px(px(5.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme::live_overlay_border())
        .bg(theme::live_overlay_keycap_bg())
        .flex()
        .items_center()
        .font_family(theme::mono())
        .text_size(px(10.5))
        .whitespace_nowrap()
        .text_color(theme::live_overlay_fg())
        .child(t(label))
        .into_any_element()
}

fn overlay_ticks(results: &[bool]) -> AnyElement {
    let (win, loss) = theme::live_overlay_tick_colors();
    let mut row = div().flex().items_end().gap(px(2.)).h(px(12.));
    for won in results.iter().take(10) {
        let height = if *won { 12.0 } else { 7.0 };
        row = row.child(
            div()
                .w(px(5.))
                .h(px(height))
                .flex_shrink_0()
                .rounded(px(1.))
                .bg(if *won { win } else { loss }),
        );
    }
    row.into_any_element()
}

fn overlay_mini_stamp(kanji: &str, label: &str, tone: crate::theme::TagTone) -> AnyElement {
    let ink = theme::live_overlay_tone_ink(tone);
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(3.))
        .child(
            div()
                .w(px(16.))
                .h(px(16.))
                .flex_shrink_0()
                .rounded(px(3.))
                .border_1()
                .border_color(ink)
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::cjk())
                .text_size(px(10.))
                .text_color(ink)
                .child(t(kanji.to_string())),
        )
        .child(
            div()
                .text_size(px(10.))
                .whitespace_nowrap()
                .text_color(ink)
                .child(t(label.to_string())),
        )
        .into_any_element()
}

fn overlay_icon(path: Option<PathBuf>) -> AnyElement {
    let tile = div()
        .w(px(34.))
        .h(px(34.))
        .flex_shrink_0()
        .rounded(px(6.))
        .overflow_hidden()
        .bg(theme::live_overlay_border());
    match path {
        Some(path) => tile
            .child(img(path).size_full().object_fit(ObjectFit::Cover))
            .into_any_element(),
        None => tile.into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::{trinket_headline, trinket_reason_line};

    #[test]
    fn trinket_copy_stays_short() {
        assert_eq!(trinket_headline("Oracle Lens"), "Swap to Oracle Lens");
        assert_eq!(trinket_headline("Farsight Alteration"), "Swap to Farsight");
        assert_eq!(
            trinket_reason_line("Level 9. Swap to Farsight Alteration."),
            "Lv 9+ vision"
        );
        assert_eq!(
            trinket_reason_line("Support quest is done. Swap to Oracle Lens."),
            "Quest done"
        );
        assert_eq!(
            trinket_reason_line("Jungle at level 6. Swap to Oracle Lens."),
            "Lv 6+ vision"
        );
    }
}
