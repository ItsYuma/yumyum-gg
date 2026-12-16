//! Mirrored Live roster. Layout math lives in `yumyum_core::live_column_layout`.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, CursorStyle, FontWeight, MouseButton, MouseDownEvent, ObjectFit, Window,
    div, img, prelude::*, px,
};
use yumyum_core::{
    FetchCellStatus, HankoTone, LiveLayoutTier, LiveParticipant, LiveRoster, LiveScreen, Role,
    TeamSide, compute_team_avg_rank, compute_team_season_wr, format_compact_rank,
    format_game_clock, format_mastery_points, lane_label, live_column_layout, live_content_width,
    queue_live_label, role_readout, team_damage_for,
};

use crate::state::AppTab;

use crate::icons::{IconKey, resolve_champion_key};
use crate::live_demo::LiveDemoKind;
use crate::state::AppState;
use crate::theme::{self, TagTone};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::main_window::MainWindowView;
use crate::ui::role_icon::{RoleIconSize, RoleTone, role_icon, role_name_tooltip};
use crate::ui::shadcn::{self, ButtonVariant};
use crate::ui::t;

const LIVE_TOP_BAR_H: f32 = 44.0;
const SWAP_GHOST_H: f32 = 48.0;
const SWAP_GHOST_INSET: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct LiveVerticalDensity {
    viewport_h: f32,
    compact: bool,
    page_gap: f32,
    header_h: f32,
    banner_h: f32,
    strip_h: f32,
    labels_h: f32,
    row_h: f32,
    drop_h: f32,
    legend_gap: f32,
    legend_min: f32,
    /// Reserved legend block in the vertical budget. Compact stacks two
    /// ~15px lines with a 2px gap (32px of text) and reserves 34px so those
    /// lines cannot push the footer past the window.
    legend_slot: f32,
    tab_pad_y: f32,
}

pub(crate) fn live_tab_padding_y(viewport_h: f32) -> f32 {
    live_vertical_density(viewport_h).tab_pad_y
}

fn live_vertical_density(viewport_h: f32) -> LiveVerticalDensity {
    if viewport_h <= 680.0 {
        LiveVerticalDensity {
            viewport_h,
            compact: true,
            page_gap: 6.0,
            header_h: 34.0,
            banner_h: 28.0,
            strip_h: 54.0,
            labels_h: 22.0,
            row_h: 76.0,
            drop_h: 20.0,
            legend_gap: 4.0,
            legend_min: 32.0,
            legend_slot: 34.0,
            tab_pad_y: 10.0,
        }
    } else {
        LiveVerticalDensity {
            viewport_h,
            compact: false,
            page_gap: 8.0,
            header_h: 44.0,
            banner_h: 32.0,
            strip_h: 68.0,
            labels_h: 26.0,
            row_h: 84.0,
            drop_h: 22.0,
            legend_gap: 6.0,
            legend_min: 30.0,
            legend_slot: 30.0,
            tab_pad_y: 16.0,
        }
    }
}

fn content_above_rows(density: LiveVerticalDensity, banner: bool) -> f32 {
    let mut height = density.header_h + density.page_gap;
    if banner {
        height += density.banner_h + density.page_gap;
    }
    height + density.strip_h + density.labels_h
}

#[cfg(test)]
fn page_block_height(density: LiveVerticalDensity, banner: bool, drop: bool) -> f32 {
    content_above_rows(density, banner)
        + roster_block_height(5, density.row_h, drop, density.drop_h)
        + density.legend_gap
        + density.legend_slot
}

fn roster_block_height(row_count: usize, row_h: f32, drop: bool, drop_h: f32) -> f32 {
    row_count as f32 * row_h + if drop { drop_h } else { 0.0 }
}

fn lane_row_height(row_h: f32, drop_h: f32, target: bool) -> f32 {
    row_h + if target { drop_h } else { 0.0 }
}

fn visible_rows_height(density: LiveVerticalDensity, banner: bool) -> f32 {
    let available = (density.viewport_h - LIVE_TOP_BAR_H - density.tab_pad_y * 2.0).max(0.0);
    let below = density.legend_gap + density.legend_slot;
    (available - content_above_rows(density, banner) - below).max(0.0)
}

#[cfg(test)]
fn stacked_lane_bounds(row_h: f32, drop_h: f32, drop_index: usize) -> [(f32, f32); 5] {
    let mut top = 0.0;
    let mut bounds = [(0.0, 0.0); 5];
    for (index, slot) in bounds.iter_mut().enumerate() {
        let height = lane_row_height(row_h, drop_h, index == drop_index);
        *slot = (top, top + height);
        top += height;
    }
    bounds
}

/// Clamps `desired_top` so a 48px ghost stays inside both the roster and the
/// visible rows, with 4px of inset at the bottom.
fn clamp_swap_ghost_top(desired_top: f32, roster_height: f32, visible_roster_height: f32) -> f32 {
    let max_top =
        (roster_height.min(visible_roster_height) - SWAP_GHOST_H - SWAP_GHOST_INSET).max(0.0);
    desired_top.clamp(0.0, max_top)
}

fn ghost_desired_top(source_idx: f32, row_h: f32, cursor_y: f32, origin_y: f32) -> f32 {
    source_idx * row_h + (cursor_y - origin_y) + (row_h - SWAP_GHOST_H) * 0.5
}

fn placed_ghost_top(
    desired_top: f32,
    density: LiveVerticalDensity,
    banner: bool,
    drop: bool,
    row_count: usize,
) -> f32 {
    let roster_height = roster_block_height(row_count, density.row_h, drop, density.drop_h);
    clamp_swap_ghost_top(
        desired_top,
        roster_height,
        visible_rows_height(density, banner),
    )
}

pub fn page(
    view: &MainWindowView,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let width = f32::from(window.viewport_size().width);
    let density = live_vertical_density(f32::from(window.viewport_size().height));
    let layout = live_column_layout(live_content_width(width));
    let model = {
        let state = view.state.read(cx);
        PageModel::from_state(state)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(density.page_gap))
        .w_full()
        .min_w(px(0.))
        .child(header(&model, density, cx))
        .children(
            model
                .banner
                .clone()
                .map(|banner| banner_view(banner, density.banner_h, cx)),
        )
        .child(body(&model, layout, density, view, cx))
        .into_any_element()
}

struct PageModel {
    screen: LiveScreen,
    live_dot: bool,
    queue_clock: String,
    hotkey: String,
    loading_label: Option<String>,
    loading_ratio: f32,
    roster: Option<LiveRoster>,
    banner: Option<Banner>,
    demo_swap: bool,
    drawer: Option<Role>,
    ad_ally: f32,
    ap_ally: f32,
    ad_enemy: f32,
    ap_enemy: f32,
    ally_rank: String,
    enemy_rank: String,
    ally_scope: Option<String>,
    enemy_scope: Option<String>,
    ally_tier: Option<String>,
    enemy_tier: Option<String>,
    ally_wr: Option<f32>,
    enemy_wr: Option<f32>,
    ally_side: &'static str,
    enemy_side: &'static str,
    last_game: Option<(u32, String, bool, String)>,
    notice: Option<String>,
}

#[derive(Clone)]
struct Banner {
    message: String,
}

impl PageModel {
    fn from_state(state: &AppState) -> Self {
        let session = &state.live_board;
        let roster = session.roster.clone();
        let (ad_ally, ap_ally, ally_rank, ally_tier, ally_wr, ally_scope) = team_bits(
            roster
                .as_ref()
                .map(|roster| roster.allies.as_slice())
                .unwrap_or(&[]),
            state,
        );
        let (ad_enemy, ap_enemy, enemy_rank, enemy_tier, enemy_wr, enemy_scope) = team_bits(
            roster
                .as_ref()
                .map(|roster| roster.enemies.as_slice())
                .unwrap_or(&[]),
            state,
        );
        let ally_side = roster
            .as_ref()
            .and_then(|roster| roster.allies.first())
            .map(|player| side_name(player.team))
            .unwrap_or("Blue side");
        let enemy_side = roster
            .as_ref()
            .and_then(|roster| roster.enemies.first())
            .map(|player| side_name(player.team))
            .unwrap_or("Red side");
        let queue_clock = roster
            .as_ref()
            .map(|roster| {
                format!(
                    "{} · {} · {}",
                    queue_live_label(roster.queue),
                    roster.region.short_label(),
                    match session.screen {
                        LiveScreen::Loading => "Loading screen".into(),
                        _ => format_game_clock(roster.game_length_secs),
                    }
                )
            })
            .unwrap_or_else(|| match session.screen {
                LiveScreen::ChampSelect => "Champ select".into(),
                LiveScreen::Empty => "No game in progress".into(),
                LiveScreen::Error => "Couldn't load the live game".into(),
                LiveScreen::Unavailable => "Live data isn't available for this game mode.".into(),
                _ => "No game in progress".into(),
            });
        let loading_label = roster.as_ref().and_then(|roster| {
            if session.screen == LiveScreen::Loading {
                Some(format!(
                    "Loading players · {} of {}",
                    roster.loaded,
                    roster.expected.max(1)
                ))
            } else {
                None
            }
        });
        let loading_ratio = roster
            .as_ref()
            .map(|roster| {
                if roster.expected == 0 {
                    0.0
                } else {
                    roster.loaded as f32 / roster.expected as f32
                }
            })
            .unwrap_or(0.0);
        let rate_secs = roster
            .as_ref()
            .and_then(|roster| roster.rate_limit_secs)
            .or(session.rate_limit_secs);
        let incomplete = roster.as_ref().map(|roster| roster.incomplete).unwrap_or(0);
        let banner = rate_secs.map(|secs| Banner {
            message: rate_limit_message(incomplete, secs),
        });
        Self {
            screen: session.screen,
            live_dot: matches!(
                session.screen,
                LiveScreen::Loading | LiveScreen::Loaded | LiveScreen::Partial
            ),
            queue_clock,
            hotkey: state.config.live_overlay_hotkey.display(),
            loading_label,
            loading_ratio,
            roster,
            banner,
            demo_swap: session.demo == Some(LiveDemoKind::Swap),
            drawer: session.open_lane,
            ad_ally,
            ap_ally,
            ad_enemy,
            ap_enemy,
            ally_rank,
            enemy_rank,
            ally_scope,
            enemy_scope,
            ally_tier,
            enemy_tier,
            ally_wr,
            enemy_wr,
            ally_side,
            enemy_side,
            last_game: session.last_game.as_ref().map(|game| {
                (
                    game.champion_id,
                    game.champion_name.clone(),
                    game.victory,
                    game.detail.clone(),
                )
            }),
            notice: session.notice.clone(),
        }
    }
}

fn side_name(team: TeamSide) -> &'static str {
    match team {
        TeamSide::Order => "Blue side",
        TeamSide::Chaos => "Red side",
    }
}

fn team_bits(
    players: &[LiveParticipant],
    state: &AppState,
) -> (
    f32,
    f32,
    String,
    Option<String>,
    Option<f32>,
    Option<String>,
) {
    let catalog = state
        .champ_catalog
        .read()
        .unwrap_or_else(|error| error.into_inner());
    let (ad, ap) = team_damage_for(players, &catalog);
    let ranks: Vec<_> = players
        .iter()
        .filter_map(|player| player.rank.clone())
        .collect();
    let summary = compute_team_avg_rank(&ranks);
    let scope = rank_exclusion_label(
        players.iter().any(|player| player.is_hidden),
        ranks.len(),
        players.len(),
        summary.is_some(),
    );
    let tier = summary.as_ref().map(|summary| summary.tier.clone());
    let rank = summary
        .map(|summary| format!("Avg {}", summary.label))
        .unwrap_or_else(|| "—".into());
    let wr = compute_team_season_wr(&ranks);
    (ad, ap, rank, tier, wr, scope)
}

fn rank_exclusion_label(
    hidden: bool,
    known: usize,
    total: usize,
    averaged: bool,
) -> Option<String> {
    (averaged && hidden && known < total).then(|| format!("({known} of {total})"))
}

fn rate_limit_message(incomplete: u32, secs: u64) -> String {
    let retry = format!("retrying in {secs}s");
    match incomplete {
        0 => format!("Rate limited · {retry}"),
        1 => format!("Rate limited · 1 player incomplete · {retry}"),
        count => format!("Rate limited · {count} players incomplete · {retry}"),
    }
}

fn header(
    model: &PageModel,
    density: LiveVerticalDensity,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .h(px(density.header_h))
        .when(density.compact, |header| header.overflow_hidden())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .min_w(px(0.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(if density.compact { 1. } else { 2. }))
                .min_w(px(0.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(if density.compact { 15. } else { 18. }))
                                .when(density.compact, |title| title.line_height(px(16.)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("Live")),
                        )
                        .when(model.live_dot, |row| {
                            row.child(
                                div()
                                    .w(px(7.))
                                    .h(px(7.))
                                    .rounded(px(99.))
                                    .bg(theme::green_win())
                                    .flex_shrink_0(),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(if density.compact { 11. } else { 12.5 }))
                        .when(density.compact, |clock| clock.line_height(px(13.)))
                        .text_color(theme::muted_fg())
                        .truncate()
                        .child(t(model.queue_clock.clone())),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .flex_shrink_0()
                .when_some(model.loading_label.clone(), |row, label| {
                    row.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::muted_fg())
                                    .child(t(label)),
                            )
                            .child(
                                div()
                                    .w(px(120.))
                                    .h(px(4.))
                                    .rounded(px(99.))
                                    .bg(theme::accent())
                                    .child(
                                        div()
                                            .h(px(4.))
                                            .w(px(120.0 * model.loading_ratio.clamp(0.0, 1.0)))
                                            .rounded(px(99.))
                                            .bg(theme::green_win()),
                                    ),
                            ),
                    )
                })
                .child(shadcn::button_sm_opts(
                    "live-refresh",
                    "Refresh",
                    Some(Glyph::Refresh),
                    ButtonVariant::Secondary,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.refresh_live(cx));
                    }),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::muted_fg())
                                .child(t("Overlay")),
                        )
                        .child(shadcn::keycap(model.hotkey.clone())),
                ),
        )
        .into_any_element()
}

fn banner_view(banner: Banner, height: f32, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .h(px(height))
        .flex_shrink_0()
        .px(px(12.))
        .rounded(px(8.))
        .bg(theme::with_alpha(theme::palette().warning, 0.10))
        .border_1()
        .border_color(theme::with_alpha(theme::palette().warning, 0.25))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .overflow_hidden()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(12.5))
                .text_color(theme::amber_warn())
                .child(t(banner.message)),
        )
        .child(shadcn::button_sm_opts(
            "live-retry",
            "Retry",
            None,
            ButtonVariant::Ghost,
            false,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| state.refresh_live(cx));
            }),
        ))
        .into_any_element()
}

fn body(
    model: &PageModel,
    layout: yumyum_core::LiveColumnLayout,
    density: LiveVerticalDensity,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    match model.screen {
        LiveScreen::Empty => empty_state(model, view, cx),
        LiveScreen::ChampSelect => champ_select(cx),
        LiveScreen::Error => shadcn::error_state(
            "Couldn't load the live game",
            model
                .notice
                .clone()
                .unwrap_or_else(|| "Spectator-V5 did not return a game.".into()),
            shadcn::button_sm_opts(
                "live-error-retry",
                "Retry",
                None,
                ButtonVariant::Secondary,
                false,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.refresh_live(cx));
                }),
            ),
        ),
        LiveScreen::Unavailable => shadcn::empty_state(
            "Live data isn't available for this game mode.",
            "Custom games and replays are not scouted.",
            None,
        ),
        LiveScreen::Partial if model.roster.is_none() => shadcn::empty_state(
            "History unavailable",
            "Riot rate-limited this request before a roster arrived.",
            Some(shadcn::button_sm_opts(
                "live-partial-retry",
                "Retry",
                None,
                ButtonVariant::Secondary,
                false,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.refresh_live(cx));
                }),
            )),
        ),
        LiveScreen::Loading | LiveScreen::Loaded | LiveScreen::Partial | LiveScreen::Ended => {
            if let Some(roster) = model.roster.as_ref() {
                roster_column(model, roster, layout, density, view, cx)
            } else {
                empty_state(model, view, cx)
            }
        }
    }
}

fn empty_state(
    model: &PageModel,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(16.))
        .py(px(28.))
        .child(shadcn::hanko_mark("休"))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t("No game in progress")),
        )
        .child(
            div()
                .max_w(px(420.))
                .text_center()
                .text_size(px(12.5))
                .text_color(theme::muted_fg())
                .child(t(
                    "The Live tab fills in once a game reaches the loading screen. It stays empty during champ select.",
                )),
        )
        .when_some(model.last_game.clone(), |column, (id, name, victory, detail)| {
            column.child(last_game_row(view, id, &name, victory, &detail, cx))
        })
        .into_any_element()
}

fn champ_select(cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .py(px(28.))
        .child(shadcn::hanko_mark("待"))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t("Waiting for the loading screen")),
        )
        .child(
            div()
                .max_w(px(440.))
                .text_center()
                .text_size(px(12.5))
                .text_color(theme::muted_fg())
                .child(t(
                    "Players appear here when the game loads. Nothing is shown during champ select.",
                )),
        )
        .child(shadcn::button_sm_opts(
            "live-go-draft",
            "Go to Draft",
            None,
            ButtonVariant::Secondary,
            false,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.set_tab(AppTab::Draft, cx);
                });
            }),
        ))
        .into_any_element()
}

fn last_game_row(
    view: &MainWindowView,
    champion_id: u32,
    name: &str,
    victory: bool,
    detail: &str,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let art = champion_art(view, cx, champion_id, name);
    div()
        .w_full()
        .max_w(px(560.))
        .h(px(64.))
        .px(px(12.))
        .rounded(px(10.))
        .bg(theme::card_bg())
        .flex()
        .items_center()
        .gap(px(12.))
        .child(square(art, 40.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if victory {
                            theme::green_win()
                        } else {
                            theme::red_chaos()
                        })
                        .child(t(if victory {
                            "Last game · Victory"
                        } else {
                            "Last game · Defeat"
                        })),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::secondary_fg())
                        .truncate()
                        .child(t(detail.to_string())),
                ),
        )
        .child(
            div()
                .id("live-open-last")
                .cursor(CursorStyle::PointingHand)
                .text_size(px(12.5))
                .text_color(theme::primary())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.set_tab(AppTab::PostGame, cx);
                        });
                    }),
                )
                .child(t("Open ›")),
        )
        .into_any_element()
}

fn roster_column(
    model: &PageModel,
    roster: &LiveRoster,
    layout: yumyum_core::LiveColumnLayout,
    density: LiveVerticalDensity,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let ended = model.screen == LiveScreen::Ended;
    div()
        .flex()
        .flex_col()
        .gap(px(density.legend_gap))
        .w_full()
        .min_w(px(0.))
        .when(ended, |column| column.child(ended_banner(cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .min_w(px(0.))
                .when(ended, |column| column.opacity(0.70))
                .child(team_strip(model, layout, density.strip_h, view, cx))
                .child(column_labels(layout, density.labels_h))
                .child(rows(model, roster, layout, density, view, cx)),
        )
        .child(legend(density))
        .into_any_element()
}

fn ended_banner(cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_subtle())
        .rounded(px(8.))
        .px(px(12.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t("Game ended ·")),
        )
        .child(
            div()
                .id("live-ended-link")
                .cursor(CursorStyle::PointingHand)
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::primary())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.set_tab(AppTab::PostGame, cx);
                        });
                    }),
                )
                .child(t("See Post-Game ›")),
        )
        .into_any_element()
}

fn team_strip(
    model: &PageModel,
    layout: yumyum_core::LiveColumnLayout,
    strip_h: f32,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let noted = model.ally_scope.is_some() || model.enemy_scope.is_some();
    let bar_w = damage_bar_width(layout, noted);
    let ally_seal = model
        .ally_tier
        .as_deref()
        .and_then(|tier| rank_path(view, cx, tier));
    let enemy_seal = model
        .enemy_tier
        .as_deref()
        .and_then(|tier| rank_path(view, cx, tier));
    shadcn::card()
        .h(px(strip_h))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_hidden()
        .child(team_block(
            true,
            model.ally_side,
            "Your team",
            &model.ally_rank,
            model.ally_scope.as_deref(),
            season_wr_label(model.ally_wr, layout.short_rank),
            ally_seal,
        ))
        .child(damage_block(
            "AD",
            model.ad_ally,
            "AP",
            model.ap_ally,
            bar_w,
        ))
        .child(
            div()
                .w(px(36.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::cjk())
                .text_size(px(20.))
                .text_color(theme::subtle_fg())
                .child(t("対")),
        )
        .child(damage_block(
            "AP",
            model.ap_enemy,
            "AD",
            model.ad_enemy,
            bar_w,
        ))
        .child(team_block(
            false,
            model.enemy_side,
            "Enemy team",
            &model.enemy_rank,
            model.enemy_scope.as_deref(),
            season_wr_label(model.enemy_wr, layout.short_rank),
            enemy_seal,
        ))
        .into_any_element()
}

fn damage_bar_width(layout: yumyum_core::LiveColumnLayout, noted: bool) -> f32 {
    if !layout.short_rank {
        return 150.0;
    }
    // The exclusion note shares the compact strip with the seal and win rate.
    // 102px still holds "AD 100%" / "100% AP" and gives that note a full line.
    if noted && layout.tier == LiveLayoutTier::Compact {
        102.0
    } else {
        110.0
    }
}

fn season_wr_label(rate: Option<f32>, short: bool) -> String {
    match rate {
        Some(rate) if short => format!("{:.0}% WR", rate * 100.0),
        Some(rate) => format!("{:.0}% season WR", rate * 100.0),
        None => "—".into(),
    }
}

fn team_block(
    blue: bool,
    side: &str,
    who: &str,
    rank: &str,
    scope: Option<&str>,
    wr: String,
    seal: Option<PathBuf>,
) -> AnyElement {
    let ink = if blue {
        theme::blue_order()
    } else {
        theme::red_chaos()
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_hidden()
        .child(
            div()
                .w(px(3.))
                .h(px(40.))
                .flex_shrink_0()
                .rounded(px(2.))
                .bg(ink),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink)
                                .child(t(side.to_string())),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme::subtle_fg())
                                .child(t(who.to_string())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .min_w(px(0.))
                        .overflow_hidden()
                        .when_some(seal, |row, path| row.child(rank_seal(Some(path), 20.0)))
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex_shrink_1()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::secondary_fg())
                                .child(t(rank.to_string())),
                        )
                        .when_some(scope, |row, scope| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .text_color(theme::subtle_fg())
                                    .child(t(scope.to_string())),
                            )
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::secondary_fg())
                                .child(t(format!("· {wr}"))),
                        ),
                ),
        )
        .into_any_element()
}

fn damage_block(
    left: &str,
    left_share: f32,
    right: &str,
    right_share: f32,
    width: f32,
) -> AnyElement {
    let left_pct = (left_share * 100.0).round() as i32;
    let right_pct = (right_share * 100.0).round() as i32;
    div()
        .w(px(width))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::subtle_fg())
                .whitespace_nowrap()
                .child(t("Damage split")),
        )
        .child(
            div()
                .h(px(6.))
                .w_full()
                .rounded(px(99.))
                .overflow_hidden()
                .flex()
                .child(
                    div()
                        .h(px(6.))
                        .w(px(width * left_share.clamp(0.0, 1.0)))
                        .bg(if left == "AD" {
                            theme::damage_ad()
                        } else {
                            theme::damage_ap()
                        }),
                )
                .child(div().h(px(6.)).flex_1().bg(if right == "AD" {
                    theme::damage_ad()
                } else {
                    theme::damage_ap()
                })),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::secondary_fg())
                .child(t(format!("{left} {left_pct}%")))
                .child(t(format!("{right_pct}% {right}"))),
        )
        .into_any_element()
}

fn column_labels(layout: yumyum_core::LiveColumnLayout, labels_h: f32) -> AnyElement {
    div()
        .h(px(labels_h))
        .flex()
        .items_center()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::subtle_fg())
        .child(half_labels(false, layout))
        .child(
            div()
                .w(px(layout.spine_w))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .whitespace_nowrap()
                .child(t("Lane")),
        )
        .child(half_labels(true, layout))
        .into_any_element()
}

fn half_labels(enemy: bool, layout: yumyum_core::LiveColumnLayout) -> AnyElement {
    let champ = if layout.compact_champ {
        "Champ"
    } else {
        "This champion"
    };
    let mut row = div()
        .w_full()
        .min_w(px(0.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_hidden();
    if enemy {
        row = row.flex_row_reverse();
    }
    if enemy {
        row = row.child(div().w(px(layout.grip_w)).flex_shrink_0());
    }
    row = row.child(div().w(px(44.)).flex_shrink_0());
    row = row.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .whitespace_nowrap()
            .when(enemy, |label| label.text_right())
            .child(t("Player")),
    );
    row = row.child(label_slot(layout.champ_col, champ));
    row = row.child(label_slot(layout.role_col, "Role"));
    if layout.show_last10 {
        row = row.child(label_slot(layout.last10_col, "Last 10"));
    }
    // Padding stays on the inner row. Horizontal padding on this flex item
    // is floored into the flex base and shifts the spine.
    div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .child(row)
        .into_any_element()
}

fn label_slot(width: f32, text: &'static str) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(t(text))
        .into_any_element()
}

fn swap_target_strip(role: Role, layout: yumyum_core::LiveColumnLayout, drop_h: f32) -> AnyElement {
    let lane_name = lane_label(role);
    div()
        .w_full()
        .h(px(drop_h))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(8.0 + layout.grip_w + 12.0))
        .child(
            div()
                .w(px(6.))
                .h(px(6.))
                .flex_shrink_0()
                .rounded(px(99.))
                .bg(theme::primary()),
        )
        .child(div().flex_1().min_w(px(0.)).h(px(2.5)).bg(theme::primary()))
        .child(
            div()
                .flex_shrink_0()
                .h(px(16.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(99.))
                .bg(theme::primary_solid())
                .text_size(px(10.5))
                .line_height(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::primary_fg())
                .whitespace_nowrap()
                .child(t(format!("Swap with {lane_name}"))),
        )
        .into_any_element()
}

fn rows(
    model: &PageModel,
    roster: &LiveRoster,
    layout: yumyum_core::LiveColumnLayout,
    density: LiveVerticalDensity,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let lane_rows = roster.rows();
    let drag_source = if model.demo_swap {
        Some(Role::Mid)
    } else {
        view.live_drag_lane.filter(|_| view.live_drag_active)
    };
    let drag_hover = if model.demo_swap {
        Some(Role::Adc)
    } else {
        view.live_drag_hover
    };
    let drop = match (drag_source, drag_hover) {
        (Some(source), Some(hover)) => source != hover,
        _ => false,
    };
    let mut column = div().relative().flex().flex_col().w_full().min_w(px(0.));
    for row in &lane_rows {
        let open = model.drawer == Some(row.role);
        column = column.child(lane_row(
            roster,
            row,
            layout,
            RowState {
                open,
                drag_source,
                drag_hover,
                loading: model.screen == LiveScreen::Loading,
            },
            density,
            view,
            cx,
        ));
        if open {
            column = column.child(drawer(roster, row, !layout.show_last10, view, cx));
        }
    }
    if model.demo_swap {
        let desired = ghost_desired_top(2.0, density.row_h, 0.0, 0.0);
        let top = placed_ghost_top(
            desired,
            density,
            model.banner.is_some(),
            drop,
            lane_rows.len(),
        );
        column = column.child(swap_ghost(layout, demo_swap_ghost(view, cx), top));
    } else if view.live_drag_active
        && let Some(source) = view.live_drag_lane
    {
        let source_idx = lane_rows
            .iter()
            .position(|row| row.role == source)
            .unwrap_or(0) as f32;
        let desired = ghost_desired_top(
            source_idx,
            density.row_h,
            view.live_drag_cursor.1,
            view.live_drag_origin.1,
        );
        let top = placed_ghost_top(
            desired,
            density,
            model.banner.is_some(),
            drop,
            lane_rows.len(),
        );
        column = column.child(swap_ghost(
            layout,
            drag_swap_ghost(roster, &lane_rows, source, view, cx),
            top,
        ));
    } else if let Some(lane) = view.live_menu_lane {
        column = column.child(action_menu(lane, cx));
    }
    column.into_any_element()
}

struct RowState {
    open: bool,
    drag_source: Option<Role>,
    drag_hover: Option<Role>,
    loading: bool,
}

struct HalfState {
    loading: bool,
    drag_source: bool,
    drop_target: bool,
    row_h: f32,
    drop_h: f32,
}

fn lane_row(
    roster: &LiveRoster,
    row: &yumyum_core::LiveLaneRow,
    layout: yumyum_core::LiveColumnLayout,
    flags: RowState,
    density: LiveVerticalDensity,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let RowState {
        open,
        drag_source,
        drag_hover,
        loading,
    } = flags;
    let ally = roster.allies.get(row.ally_index);
    let enemy = roster.enemies.get(row.enemy_index);
    let source = drag_source == Some(row.role);
    let target = drag_hover == Some(row.role) && drag_source.is_some() && !source;
    let role = row.role;
    let row_h = lane_row_height(density.row_h, density.drop_h, target);
    div()
        .id(("live-lane", role_key(role)))
        .min_h(px(row_h))
        .flex_shrink_0()
        .w_full()
        .flex()
        .items_center()
        .overflow_hidden()
        .border_b_1()
        .border_color(theme::border_subtle())
        .when(open, |row_el| row_el.bg(theme::drawer_active_row_bg()))
        .child(player_half(
            ally,
            role,
            false,
            layout,
            HalfState {
                loading,
                drag_source: false,
                drop_target: false,
                row_h: density.row_h,
                drop_h: density.drop_h,
            },
            view,
            cx,
        ))
        .child(spine(row, density.row_h))
        .child(player_half(
            enemy,
            role,
            true,
            layout,
            HalfState {
                loading,
                drag_source: source,
                drop_target: target,
                row_h: density.row_h,
                drop_h: density.drop_h,
            },
            view,
            cx,
        ))
        .into_any_element()
}

fn player_half(
    player: Option<&LiveParticipant>,
    role: Role,
    enemy: bool,
    layout: yumyum_core::LiveColumnLayout,
    state: HalfState,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let HalfState {
        loading,
        drag_source,
        drop_target,
        row_h,
        drop_h,
    } = state;
    let Some(player) = player else {
        return div()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .into_any_element();
    };
    let path = champion_art(view, cx, player.champion_id, &player.champion_name);
    let focused = enemy && view.live_focused_lane == Some(role) && !drop_target;
    let enemy_drop = enemy && drop_target;
    // Outer flex item never carries horizontal padding or a border. Taffy
    // floors flex-basis by padding+border, so 16px of padding on one half
    // makes that half 16px wider and shifts the spine by 8px.
    let mut half = div()
        .w_full()
        .min_w(px(0.))
        .h(px(row_h))
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .when(enemy, |half| half.flex_row_reverse())
        .when(enemy_drop, |half| half.flex_shrink_0())
        .when(!enemy_drop, |half| {
            half.when(drag_source, |half| half.opacity(0.38))
                .hover(|style| style.bg(theme::row_hover_bg()))
                .cursor(if enemy {
                    CursorStyle::OpenHand
                } else {
                    CursorStyle::PointingHand
                })
        });
    if focused {
        half = half.relative().child(
            div()
                .absolute()
                .inset_0()
                .border_1()
                .border_color(theme::primary()),
        );
    }
    if enemy && !enemy_drop {
        half = wire_enemy_drag(half, role, cx);
    }
    if enemy {
        half = half.child(
            div()
                .id(("live-grip", role_key(role)))
                .w(px(layout.grip_w))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .child(glyph(Glyph::GripVertical, 16.0, theme::subtle_fg())),
        );
    }
    let key = slot_key(role, enemy);
    half = half.child(square(path, 44.0));
    if player.champion_id == 0 && loading {
        half = half.child(skeleton_lines(key));
    } else if player.is_hidden {
        half = half.child(hidden_block(&player.champion_name, enemy));
    } else {
        half = half.child(identity(
            player,
            key,
            layout,
            enemy,
            row_h <= 76.0,
            view,
            cx,
        ));
        if player.history_status == FetchCellStatus::Unavailable {
            let span_w = layout.champ_col
                + layout.role_col
                + if layout.show_last10 {
                    layout.last10_col + 16.0
                } else {
                    8.0
                };
            half = half.child(history_unavailable(span_w, layout.tier));
        } else {
            half = half.child(champ_stats(player, layout, key));
            half = half.child(role_stats(player, role, layout));
            if layout.show_last10 {
                half = half.child(form_stats(player, layout));
            }
        }
    }
    let lane = role;
    if enemy_drop {
        return wire_enemy_drag(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(row_h + drop_h))
                .overflow_hidden()
                .cursor(CursorStyle::OpenHand)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(theme::drop_target_bg())
                        .border_1()
                        .border_dashed()
                        .border_color(theme::primary()),
                )
                .child(swap_target_strip(lane, layout, drop_h))
                .child(half),
            lane,
            cx,
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                this.live_focused_lane = Some(lane);
                this.live_menu_lane = Some(lane);
                this.live_menu_swap = false;
                cx.notify();
            }),
        )
        .into_any_element();
    }
    if !enemy && !player.is_hidden {
        half = half.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.toggle_live_drawer(lane, cx));
            }),
        );
    }
    div()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .child(half.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                if enemy {
                    this.live_focused_lane = Some(lane);
                    this.live_menu_lane = Some(lane);
                    this.live_menu_swap = false;
                    cx.notify();
                }
            }),
        ))
        .into_any_element()
}

fn wire_enemy_drag(el: gpui::Div, lane: Role, cx: &mut Context<MainWindowView>) -> gpui::Div {
    el.on_mouse_move(cx.listener(move |this, _, _, cx| {
        if this.live_drag_active && this.live_drag_hover != Some(lane) {
            this.live_drag_hover = Some(lane);
            cx.notify();
        }
    }))
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            this.live_drag_lane = Some(lane);
            this.live_focused_lane = Some(lane);
            this.live_drag_hover = None;
            this.live_drag_active = false;
            this.live_drag_origin = (f32::from(event.position.x), f32::from(event.position.y));
            this.live_drag_cursor = this.live_drag_origin;
            cx.notify();
        }),
    )
}

fn identity(
    player: &LiveParticipant,
    key: usize,
    layout: yumyum_core::LiveColumnLayout,
    enemy: bool,
    tight: bool,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let name = player.riot_id.game_name.clone();
    let tag = player.riot_id.tag_line.clone();
    let show_tag = layout.show_tag && !tag.is_empty();
    let riot_id = player.riot_id.clone();
    let pending_rank = player.rank_status == FetchCellStatus::Pending;
    let (rank_text, wr, seal) = match player.rank.as_ref() {
        Some(rank) => {
            let text = if layout.short_rank {
                format_compact_rank(&rank.tier, &rank.division, rank.lp)
            } else {
                rank.display_rank()
            };
            let wr = if layout.short_rank || rank.total_games() == 0 {
                None
            } else {
                Some(format!("{:.0}% WR", rank.win_rate()))
            };
            let seal = rank_path(view, cx, &rank.tier);
            (text, wr, seal)
        }
        None => {
            let text = match player.rank_status {
                FetchCellStatus::Unavailable => "Rank unavailable · retry".into(),
                FetchCellStatus::Pending => String::new(),
                _ => "—".into(),
            };
            (text, None, None)
        }
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(2.))
        .when(enemy, |column| column.items_end())
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(5.))
                .min_w(px(0.))
                .overflow_hidden()
                .when(tight, |row| row.h(px(16.)))
                .when(enemy, |row| row.flex_row_reverse())
                .when(player.is_local, |row| {
                    row.child(
                        div()
                            .px(px(4.))
                            .h(px(16.))
                            .rounded(px(4.))
                            .bg(theme::with_alpha(theme::palette().primary, 0.16))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::primary())
                            .child(t("You")),
                    )
                })
                .child(
                    div()
                        .id(("live-name", key))
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(13.5))
                        .when(tight, |name| name.line_height(px(16.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                let riot_id = riot_id.clone();
                                this.state.update(cx, |state, cx| {
                                    state.open_profile_dashboard(riot_id, cx);
                                });
                                cx.stop_propagation();
                            }),
                        )
                        .child(t(name)),
                )
                .when(show_tag, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(px(12.))
                            .when(tight, |tag| tag.line_height(px(16.)))
                            .text_color(theme::subtle_fg())
                            .child(t(format!("#{tag}"))),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .overflow_hidden()
                .when(tight, |row| row.h(px(18.)))
                .when(enemy, |row| row.flex_row_reverse())
                .when(pending_rank, |row| {
                    row.child(shadcn::skeleton(("rank", key), 120.0, 12.0, 4.0))
                })
                .when(!pending_rank, |row| {
                    row.when_some(seal, |row, path| row.child(rank_seal(Some(path), 18.0)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_size(px(12.))
                                .when(tight, |rank| rank.line_height(px(16.)))
                                .text_color(theme::secondary_fg())
                                .child(t(rank_text)),
                        )
                })
                .when_some(wr, |row, wr| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(px(12.))
                            .text_color(theme::muted_fg())
                            .child(t(wr)),
                    )
                }),
        )
        .child(stamp_row(player, layout, enemy, key))
        .into_any_element()
}

fn stamp_row(
    player: &LiveParticipant,
    layout: yumyum_core::LiveColumnLayout,
    enemy: bool,
    key: usize,
) -> AnyElement {
    let shown_stamps = player.stamps.len().min(layout.max_stamps);
    let mut row = div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(20.))
        .overflow_hidden()
        .when(enemy, |row| row.flex_row_reverse());
    if player.history_status == FetchCellStatus::Pending {
        row = row.child(shadcn::skeleton(("stamp", key), 72.0, 14.0, 4.0));
    } else {
        for stamp in player.stamps.iter().take(layout.max_stamps) {
            row = row.child(shadcn::hanko_stamp(
                stamp.kanji,
                stamp.label.clone(),
                tone_of(stamp.tone),
                false,
            ));
        }
        if layout.show_mastery_chip
            && shown_stamps < 2
            && player.stamps.iter().all(|stamp| stamp.kanji != "熟")
            && let Some(level) = player.mastery_level.filter(|level| *level >= 6)
        {
            row = row.child(shadcn::mastery_chip(level));
        }
    }
    row.into_any_element()
}

fn history_unavailable(width: f32, tier: LiveLayoutTier) -> AnyElement {
    let label = if tier == LiveLayoutTier::Compact {
        "History unavailable"
    } else {
        "Match history unavailable"
    };
    div()
        .w(px(width))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(11.5))
        .text_color(theme::subtle_fg())
        .child(t(label))
        .into_any_element()
}

fn champ_stats(
    player: &LiveParticipant,
    layout: yumyum_core::LiveColumnLayout,
    key: usize,
) -> AnyElement {
    if player.history_status == FetchCellStatus::Pending {
        return div()
            .w(px(layout.champ_col))
            .flex_shrink_0()
            .child(shadcn::skeleton(
                ("champ", key),
                layout.champ_col - 8.0,
                28.0,
                4.0,
            ))
            .into_any_element();
    }
    let games = if layout.compact_champ {
        format!("{}g", player.champ_games)
    } else {
        format!("{} games", player.champ_games)
    };
    let detail = match player.champ_win_rate() {
        Some(rate) if layout.compact_champ => {
            format!("{:.0}% · {:.1}", rate * 100.0, player.kda())
        }
        Some(rate) => format!("{:.0}% WR · {:.1} KDA", rate * 100.0, player.kda()),
        None => "—".into(),
    };
    let wr_color = player
        .champ_win_rate()
        .map(|rate| theme::winrate_color(rate * 100.0))
        .unwrap_or_else(theme::muted_fg);
    stat_col(layout.champ_col, &games, &detail, wr_color)
}

fn role_stats(
    player: &LiveParticipant,
    lane: Role,
    layout: yumyum_core::LiveColumnLayout,
) -> AnyElement {
    if player.history_status != FetchCellStatus::Ready {
        return div()
            .w(px(layout.role_col))
            .flex_shrink_0()
            .into_any_element();
    }
    let Some(readout) = role_readout(player, lane) else {
        return div()
            .w(px(layout.role_col))
            .flex_shrink_0()
            .into_any_element();
    };
    let color = if readout.off_role {
        theme::amber_warn()
    } else {
        theme::secondary_fg()
    };
    let detail = if !layout.short_role {
        readout.detail
    } else if readout.off_role {
        dominant_share(player)
            .map(|(role, share)| format!("{:.0}% {}", share * 100.0, lane_label(role)))
            .unwrap_or(readout.detail)
    } else {
        format!("{:.0}%", lane_share(player, lane) * 100.0)
    };
    stat_col(layout.role_col, &readout.headline, &detail, color)
}

fn dominant_share(player: &LiveParticipant) -> Option<(Role, f32)> {
    let mut best_role = Role::None;
    let mut best_share = -1.0f32;
    for share in &player.role_shares {
        if share.share > best_share {
            best_share = share.share;
            best_role = share.role;
        }
    }
    (best_share >= 0.0).then_some((best_role, best_share))
}

fn lane_share(player: &LiveParticipant, lane: Role) -> f32 {
    player
        .role_shares
        .iter()
        .find(|share| share.role == lane)
        .map(|share| share.share)
        .unwrap_or(0.0)
}

fn form_stats(player: &LiveParticipant, layout: yumyum_core::LiveColumnLayout) -> AnyElement {
    div()
        .w(px(layout.last10_col))
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(2.))
        .when(player.history_status == FetchCellStatus::Ready, |col| {
            col.child(shadcn::last_10_ticks(&player.last_10)).child(
                div()
                    .font_family(theme::mono())
                    .text_size(px(10.5))
                    .text_color(theme::subtle_fg())
                    .child(t(LiveRoster::record_label(&player.last_10))),
            )
        })
        .into_any_element()
}

fn stat_col(width: f32, title: &str, detail: &str, detail_color: gpui::Rgba) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .truncate()
                .child(t(title.to_string())),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(detail_color)
                .truncate()
                .child(t(detail.to_string())),
        )
        .into_any_element()
}

fn hidden_block(champion: &str, enemy: bool) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .when(enemy, |column| column.items_end())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .when(enemy, |row| row.flex_row_reverse())
                .child(
                    div()
                        .min_w(px(0.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .truncate()
                        .child(t(champion.to_string())),
                )
                .child(glyph(Glyph::Lock, 13.0, theme::subtle_fg())),
        )
        .child(
            div()
                .min_w(px(0.))
                .text_size(px(11.5))
                .text_color(theme::subtle_fg())
                .truncate()
                .when(enemy, |line| line.text_right())
                .child(t("Hidden by streamer mode")),
        )
        .into_any_element()
}

fn skeleton_lines(key: usize) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(shadcn::skeleton(("sk-a", key), 140.0, 12.0, 4.0))
        .child(shadcn::skeleton(("sk-b", key + 100), 96.0, 10.0, 4.0))
        .into_any_element()
}

fn spine(row: &yumyum_core::LiveLaneRow, row_h: f32) -> AnyElement {
    div()
        .relative()
        .w(px(92.))
        .h(px(row_h))
        .flex_shrink_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id(("live-lane-role", usize::from(row.role.ugg_int())))
                        .w(px(60.))
                        .h(px(38.))
                        .min_w(px(0.))
                        .flex_shrink_0()
                        .rounded(px(8.))
                        .bg(theme::secondary())
                        .border_1()
                        .border_color(theme::border_subtle())
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .tooltip(role_name_tooltip(row.role))
                        .child(role_icon(row.role, RoleIconSize::Md, RoleTone::Muted))
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::BOLD)
                                .whitespace_nowrap()
                                .text_color(theme::foreground())
                                .child(t(lane_label(row.role))),
                        ),
                ),
        )
        .when(row.fixed, |col| {
            col.child(spine_footer(
                div()
                    .px(px(6.))
                    .h(px(16.))
                    .rounded(px(4.))
                    .bg(theme::with_alpha(theme::palette().primary, 0.16))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::primary())
                    .child(t("Fixed")),
            ))
        })
        .when(row.inferred && !row.fixed, |col| {
            col.child(spine_footer(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .px(px(3.))
                            .h(px(15.))
                            .rounded(px(3.))
                            .border_1()
                            .border_dashed()
                            .border_color(theme::subtle_fg())
                            .font_family(theme::cjk())
                            .text_size(px(9.5))
                            .text_color(theme::muted_fg())
                            .flex()
                            .items_center()
                            .child(t("推定")),
                    )
                    .child(confidence_dots(row.confidence.dots())),
            ))
        })
        .into_any_element()
}

fn spine_footer(mark: impl IntoElement) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(mark)
        .into_any_element()
}

fn confidence_dots(filled: u8) -> AnyElement {
    let mut row = div().flex().items_center().gap(px(2.));
    for index in 0..3 {
        let on = index < filled;
        row = row.child(div().w(px(4.)).h(px(4.)).rounded(px(99.)).bg(if on {
            theme::muted_fg()
        } else {
            theme::accent()
        }));
    }
    row.into_any_element()
}

fn drawer(
    roster: &LiveRoster,
    row: &yumyum_core::LiveLaneRow,
    move_last10: bool,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let ally = roster.allies.get(row.ally_index);
    let enemy = roster.enemies.get(row.enemy_index);
    div()
        .w_full()
        .min_h(px(172.))
        .px(px(12.))
        .py(px(8.))
        .bg(theme::muted_bg())
        .flex()
        .gap(px(8.))
        .overflow_hidden()
        .child(drawer_side(ally, row.role, false, move_last10, view, cx))
        .child(drawer_center(row))
        .child(drawer_side(enemy, row.role, true, move_last10, view, cx))
        .into_any_element()
}

fn drawer_side(
    player: Option<&LiveParticipant>,
    lane: Role,
    enemy: bool,
    move_last10: bool,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let Some(player) = player else {
        return div().flex_1().into_any_element();
    };
    if player.is_hidden {
        return div()
            .flex_1()
            .min_w(px(0.))
            .child(t(format!("{} · Hidden", player.champion_name)))
            .into_any_element();
    }
    let mastery = match (player.mastery_level, player.mastery_points) {
        (Some(level), Some(points)) => {
            format!("Mastery {level} · {} pts", format_mastery_points(points))
        }
        _ => "Mastery unavailable".into(),
    };
    let roles = player
        .role_shares
        .iter()
        .map(|share| format!("{} {:.0}%", lane_label(share.role), share.share * 100.0))
        .collect::<Vec<_>>()
        .join("  ");
    let art = champion_art(view, cx, player.champion_id, &player.champion_name);
    let (spell_icons, keystone_icon) = {
        let state = view.state.read(cx);
        (
            [
                state.icons.path(&IconKey::Spell(player.spells[0])),
                state.icons.path(&IconKey::Spell(player.spells[1])),
            ],
            state.icons.path(&IconKey::Rune(player.keystone_id)),
        )
    };
    let spell_names = [
        crate::ui::names::summoner_spell_name(player.spells[0]),
        crate::ui::names::summoner_spell_name(player.spells[1]),
    ];
    let keystone = crate::ui::names::rune_name(player.keystone_id);
    let form = format!(
        "avg {:.1} CS/m · {:.0}% KP",
        player.avg_cs_per_min.unwrap_or(0.0),
        player.avg_kp.unwrap_or(0.0)
    );
    let riot_id = player.riot_id.clone();
    let mut side = div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(6.));
    if enemy {
        side = side.items_end();
    }
    side.child(drawer_header(
        art,
        &format!(
            "{} #{} · {} {}",
            player.riot_id.game_name,
            player.riot_id.tag_line,
            player.champion_name,
            lane_label(lane)
        ),
        lane,
        enemy,
        cx,
    ))
    .child(drawer_line("Mastery", &mastery))
    .child(drawer_line(
        "Roles, last 20",
        if roles.is_empty() { "—" } else { &roles },
    ))
    .child(spell_keystone_row(
        &spell_icons,
        &spell_names,
        keystone_icon,
        &keystone,
    ))
    .child(drawer_line("Last 10, all roles", &form))
    .when(move_last10, |side| {
        side.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w(px(0.))
                .child(
                    div()
                        .w(px(110.))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(theme::subtle_fg())
                        .child(t("Last 10")),
                )
                .child(shadcn::last_10_ticks(&player.last_10)),
        )
    })
    .child(
        div()
            .id(("live-profile", slot_key(lane, enemy)))
            .cursor(CursorStyle::PointingHand)
            .text_size(px(12.))
            .text_color(theme::primary())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    let riot_id = riot_id.clone();
                    this.state
                        .update(cx, |state, cx| state.open_profile_dashboard(riot_id, cx));
                }),
            )
            .child(t("Open profile ›")),
    )
    .into_any_element()
}

fn drawer_header(
    art: Option<PathBuf>,
    title: &str,
    lane: Role,
    enemy: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(square(art, 36.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .when(enemy, |title| title.text_right())
                .child(t(title.to_string())),
        )
        .child(
            div()
                .id(("live-drawer-close", slot_key(lane, enemy)))
                .flex_shrink_0()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.clear_live_drawer(cx));
                        cx.stop_propagation();
                    }),
                )
                .child(glyph(Glyph::ChevronUp, 14.0, theme::subtle_fg())),
        )
        .into_any_element()
}

fn spell_keystone_row(
    spell_icons: &[Option<PathBuf>; 2],
    spell_names: &[&str; 2],
    keystone_icon: Option<PathBuf>,
    keystone: &str,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w(px(0.))
        .overflow_hidden()
        .child(
            div()
                .w(px(110.))
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme::subtle_fg())
                .child(t("Spells · keystone")),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(4.))
                .overflow_hidden()
                .child(mini_icon(spell_icons[0].clone(), 18.0))
                .child(spell_name(spell_names[0]))
                .child(mini_icon(spell_icons[1].clone(), 18.0))
                .child(spell_name(spell_names[1]))
                .child(mini_icon(keystone_icon, 18.0))
                .child(spell_name(keystone)),
        )
        .into_any_element()
}

fn spell_name(name: &str) -> AnyElement {
    div()
        .whitespace_nowrap()
        .text_size(px(12.))
        .text_color(theme::secondary_fg())
        .child(t(name.to_string()))
        .into_any_element()
}

fn mini_icon(path: Option<PathBuf>, size: f32) -> AnyElement {
    let tile = div()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .rounded(px(3.))
        .overflow_hidden()
        .bg(theme::accent());
    if let Some(path) = path {
        tile.child(img(path).size_full().object_fit(ObjectFit::Cover))
            .into_any_element()
    } else {
        tile.into_any_element()
    }
}

fn drawer_line(label: &str, value: &str) -> AnyElement {
    div()
        .flex()
        .gap(px(8.))
        .min_w(px(0.))
        .overflow_hidden()
        .child(
            div()
                .w(px(110.))
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme::subtle_fg())
                .child(t(label.to_string())),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(12.))
                .text_color(theme::secondary_fg())
                .child(t(value.to_string())),
        )
        .into_any_element()
}

fn drawer_center(row: &yumyum_core::LiveLaneRow) -> AnyElement {
    div()
        .w(px(92.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .child(
            div()
                .font_family(theme::cjk())
                .text_size(px(12.))
                .text_color(theme::muted_fg())
                .child(t(if row.fixed { "Fixed" } else { "推定" })),
        )
        .when(!row.fixed, |col| {
            col.child(confidence_dots(row.confidence.dots()))
        })
        .child(
            div()
                .text_size(px(11.))
                .text_center()
                .text_color(theme::subtle_fg())
                .child(t(if row.fixed {
                    "Manually fixed".into()
                } else {
                    format!("Enemy lane inferred · {}", row.confidence.word())
                })),
        )
        .into_any_element()
}

fn legend_mark() -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(4.))
        .h(px(16.))
        .rounded(px(3.))
        .border_1()
        .border_dashed()
        .border_color(theme::subtle_fg())
        .font_family(theme::cjk())
        .text_size(px(10.))
        .flex()
        .items_center()
        .child(t("推定"))
        .into_any_element()
}

fn legend(density: LiveVerticalDensity) -> AnyElement {
    const INFERENCE: &str = "Enemy lane is inferred from Smite and recent role share. Dots show confidence: 3 high · 2 medium · 1 low.";
    const DRAG: &str = "Drag an enemy row by its grip to fix a pairing, or right-click it.";

    if density.compact {
        // Two full lines at 10.5px (~15px each) plus a 2px gap. Each sentence
        // fits on its own line at the 1020px content width, so nothing is
        // ellipsized or clipped.
        return div()
            .min_h(px(density.legend_min))
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(2.))
            .whitespace_normal()
            .text_size(px(10.5))
            .line_height(px(15.))
            .text_color(theme::subtle_fg())
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .child(legend_mark())
                    .child(div().min_w(px(0.)).flex_1().child(t(INFERENCE))),
            )
            .child(div().w_full().min_w(px(0.)).flex_shrink_0().child(t(DRAG)))
            .into_any_element();
    }

    div()
        .min_h(px(density.legend_min))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .overflow_hidden()
        .flex_wrap()
        .gap(px(12.))
        .text_size(px(11.5))
        .text_color(theme::subtle_fg())
        .child(
            div()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(6.))
                .overflow_hidden()
                .flex_wrap()
                .child(legend_mark())
                .child(div().min_w(px(0.)).overflow_hidden().child(t(INFERENCE))),
        )
        .child(div().min_w(px(0.)).overflow_hidden().child(t(DRAG)))
        .into_any_element()
}

fn action_menu(lane: Role, cx: &mut Context<MainWindowView>) -> AnyElement {
    let up = match lane {
        Role::Jungle => Some(Role::Top),
        Role::Mid => Some(Role::Jungle),
        Role::Adc => Some(Role::Mid),
        Role::Support => Some(Role::Adc),
        _ => None,
    };
    let down = match lane {
        Role::Top => Some(Role::Jungle),
        Role::Jungle => Some(Role::Mid),
        Role::Mid => Some(Role::Adc),
        Role::Adc => Some(Role::Support),
        _ => None,
    };
    div()
        .mt(px(8.))
        .flex()
        .justify_end()
        .child(
            div()
                .w(px(240.))
                .rounded(px(8.))
                .bg(theme::secondary())
                .border_1()
                .border_color(theme::border_subtle())
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(menu_action(
                    "live-menu-up",
                    &format!("Move up to {}", up.map(lane_label).unwrap_or("—")),
                    up.is_some(),
                    cx.listener(move |this, _, _, cx| {
                        if up.is_some() {
                            this.state
                                .update(cx, |state, cx| state.nudge_live_lane(lane, -1, cx));
                        }
                        this.live_menu_lane = None;
                    }),
                ))
                .child(menu_action(
                    "live-menu-down",
                    &format!("Move down to {}", down.map(lane_label).unwrap_or("—")),
                    down.is_some(),
                    cx.listener(move |this, _, _, cx| {
                        if down.is_some() {
                            this.state
                                .update(cx, |state, cx| state.nudge_live_lane(lane, 1, cx));
                        }
                        this.live_menu_lane = None;
                    }),
                ))
                .child(menu_action(
                    "live-menu-reset",
                    "Reset inferred lanes",
                    true,
                    cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.reset_live_lanes(cx));
                        this.live_menu_lane = None;
                    }),
                )),
        )
        .into_any_element()
}

fn menu_action(
    id: &'static str,
    label: &str,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    shadcn::button_sm_opts(id, label, None, ButtonVariant::Ghost, !enabled, on_click)
}

fn swap_ghost_frame(layout: &yumyum_core::LiveColumnLayout) -> (f32, f32) {
    let width = (layout.half_w - layout.grip_w - 28.0).clamp(0.0, 300.0);
    let right = 8.0 + layout.grip_w + 12.0;
    (width, right)
}

struct SwapGhost {
    art: Option<PathBuf>,
    title: String,
    detail: String,
}

fn demo_swap_ghost(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> SwapGhost {
    SwapGhost {
        art: champion_art(view, cx, 103, "Ahri"),
        title: "Silk Comet #MAO".into(),
        detail: "Ahri · was MID".into(),
    }
}

fn drag_swap_ghost(
    roster: &LiveRoster,
    rows: &[yumyum_core::LiveLaneRow],
    lane: Role,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> SwapGhost {
    let Some(player) = rows
        .iter()
        .find(|row| row.role == lane)
        .and_then(|row| roster.enemies.get(row.enemy_index))
    else {
        return SwapGhost {
            art: None,
            title: "Swap".into(),
            detail: format!("was {}", lane_label(lane)),
        };
    };
    let title = if player.riot_id.tag_line.is_empty() {
        player.riot_id.game_name.clone()
    } else {
        format!("{} #{}", player.riot_id.game_name, player.riot_id.tag_line)
    };
    SwapGhost {
        art: champion_art(view, cx, player.champion_id, &player.champion_name),
        title,
        detail: format!("{} · was {}", player.champion_name, lane_label(lane)),
    }
}

fn swap_ghost(layout: yumyum_core::LiveColumnLayout, ghost: SwapGhost, top: f32) -> AnyElement {
    let (width, right) = swap_ghost_frame(&layout);
    div()
        .absolute()
        .top(px(top))
        .right(px(right))
        .w(px(width))
        .h(px(SWAP_GHOST_H))
        .px(px(8.))
        .opacity(0.9)
        .rounded(px(9.))
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::primary())
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(square(ghost.art, 32.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .truncate()
                        .child(t(ghost.title)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .truncate()
                        .child(t(ghost.detail)),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .px(px(6.))
                .h(px(18.))
                .rounded(px(4.))
                .bg(theme::with_alpha(theme::palette().primary, 0.16))
                .text_size(px(11.))
                .text_color(theme::primary())
                .child(t("Swap ↔")),
        )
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

fn rank_path(view: &MainWindowView, cx: &Context<MainWindowView>, tier: &str) -> Option<PathBuf> {
    view.state.read(cx).icons.path(&IconKey::rank(tier))
}

fn square(path: Option<PathBuf>, size: f32) -> AnyElement {
    let frame = div()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .rounded(px(8.))
        .overflow_hidden()
        .bg(theme::accent());
    if let Some(path) = path {
        frame
            .child(img(path).size_full().object_fit(ObjectFit::Cover))
            .into_any_element()
    } else {
        frame.into_any_element()
    }
}

fn champion_art(
    view: &MainWindowView,
    cx: &Context<MainWindowView>,
    id: u32,
    name: &str,
) -> Option<PathBuf> {
    if id == 0 {
        return None;
    }
    let state = view.state.read(cx);
    let catalog = state
        .champ_catalog
        .read()
        .unwrap_or_else(|error| error.into_inner());
    let key = resolve_champion_key(&catalog, id, name)?;
    state.icons.path(&IconKey::Champion(key))
}

fn slot_key(role: Role, enemy: bool) -> usize {
    role_key(role) + if enemy { 16 } else { 0 }
}

fn role_key(role: Role) -> usize {
    match role {
        Role::Top => 0,
        Role::Jungle => 1,
        Role::Mid => 2,
        Role::Adc => 3,
        Role::Support => 4,
        Role::None | Role::All => 5,
    }
}

fn tone_of(tone: HankoTone) -> TagTone {
    match tone {
        HankoTone::Primary => TagTone::Primary,
        HankoTone::Warning => TagTone::Warning,
        HankoTone::Positive => TagTone::Positive,
        HankoTone::Danger => TagTone::Danger,
        HankoTone::Gold => TagTone::Gold,
        HankoTone::Neutral => TagTone::Neutral,
    }
}

#[cfg(test)]
mod tests {
    use super::{damage_bar_width, rank_exclusion_label, rate_limit_message};
    use yumyum_core::{live_column_layout, live_content_width};

    #[test]
    fn rate_limit_banner_names_the_retry_and_the_incomplete_count() {
        assert_eq!(
            rate_limit_message(2, 40),
            "Rate limited · 2 players incomplete · retrying in 40s"
        );
        assert_eq!(
            rate_limit_message(1, 40),
            "Rate limited · 1 player incomplete · retrying in 40s"
        );
        assert_eq!(rate_limit_message(0, 12), "Rate limited · retrying in 12s");
    }

    #[test]
    fn exclusion_note_appears_only_when_hidden_players_miss_the_average() {
        assert_eq!(
            rank_exclusion_label(true, 4, 5, true).as_deref(),
            Some("(4 of 5)")
        );
        assert_eq!(rank_exclusion_label(false, 4, 5, true), None);
        assert_eq!(rank_exclusion_label(true, 5, 5, true), None);
        assert_eq!(rank_exclusion_label(true, 4, 5, false), None);
        assert_eq!(rank_exclusion_label(true, 0, 0, true), None);
    }

    #[test]
    fn exclusion_note_fits_team_strip_at_the_live_window_sizes() {
        // System UI widths: "Avg Emerald IV", "(4 of 5)", "· 55% WR" / "· 55% season WR",
        // plus the 20px seal and three 4px gaps.
        let short = 90.1 + 41.0 + 59.0 + 20.0 + 12.0;
        let season = 90.1 + 41.0 + 105.0 + 20.0 + 12.0;
        for (viewport, wr) in [
            (1020.0, short),
            (1280.0, short),
            (1440.0, season),
            (1920.0, season),
        ] {
            let layout = live_column_layout(live_content_width(viewport));
            let bar = damage_bar_width(layout, true);
            let budget = team_text_budget(viewport, bar);
            assert!(
                budget >= wr + 8.0,
                "{viewport} budget {budget} is tight for {wr} ({:?})",
                layout.tier
            );
        }
    }

    #[test]
    fn swap_ghost_sits_on_mid_and_inside_the_enemy_half_at_1020() {
        let layout = live_column_layout(live_content_width(1020.0));
        let (width, right) = super::swap_ghost_frame(&layout);
        let density = super::live_vertical_density(660.0);
        let desired = super::ghost_desired_top(2.0, density.row_h, 0.0, 0.0);
        assert_eq!(desired, 2.0 * 76.0 + (76.0 - 48.0) * 0.5);
        let roster = super::roster_block_height(5, density.row_h, true, density.drop_h);
        let visible = super::visible_rows_height(density, false);
        let top = super::clamp_swap_ghost_top(desired, roster, visible);
        assert_eq!(top, desired);
        assert_eq!(layout.half_w, 348.0);
        assert!(width <= 300.0, "{width}");
        assert!(
            right + width <= layout.half_w,
            "ghost spans {right}+{width} in half {}",
            layout.half_w
        );
        let lanes_top = super::LIVE_TOP_BAR_H
            + density.tab_pad_y * 2.0
            + super::content_above_rows(density, false);
        assert!(lanes_top + top + 48.0 < 660.0);
    }

    #[test]
    fn partial_and_swap_fit_660_and_720() {
        let compact = super::live_vertical_density(660.0);
        assert!(compact.compact);
        assert_eq!(compact.tab_pad_y, 10.0);
        assert_eq!(compact.page_gap, 6.0);
        assert_eq!(compact.header_h, 34.0);
        assert_eq!(compact.banner_h, 28.0);
        assert_eq!(compact.strip_h, 54.0);
        assert_eq!(compact.labels_h, 22.0);
        assert_eq!(compact.row_h, 76.0);
        assert_eq!(compact.drop_h, 20.0);
        assert_eq!(compact.legend_gap, 4.0);
        // Two wrapped lines (~15px) plus a 2px gap. 32px of text, 34px reserved.
        assert_eq!(compact.legend_min, 32.0);
        assert_eq!(compact.legend_slot, 34.0);
        let available_660 = 660.0 - super::LIVE_TOP_BAR_H - compact.tab_pad_y * 2.0;
        assert_eq!(available_660, 596.0);
        let partial_660 = super::page_block_height(compact, true, false);
        let swap_660 = super::page_block_height(compact, false, true);
        assert_eq!(partial_660, 568.0);
        assert_eq!(swap_660, 554.0);
        assert!(
            partial_660 <= available_660,
            "{partial_660} > {available_660}"
        );
        assert!(swap_660 <= available_660, "{swap_660} > {available_660}");
        assert!(super::LIVE_TOP_BAR_H + compact.tab_pad_y * 2.0 + partial_660 <= 660.0);
        assert!(super::LIVE_TOP_BAR_H + compact.tab_pad_y * 2.0 + swap_660 <= 660.0);

        let regular = super::live_vertical_density(720.0);
        assert!(!regular.compact);
        assert_eq!(regular.header_h, 44.0);
        assert_eq!(regular.banner_h, 32.0);
        assert_eq!(regular.strip_h, 68.0);
        assert_eq!(regular.labels_h, 26.0);
        assert_eq!(regular.row_h, 84.0);
        assert_eq!(regular.drop_h, 22.0);
        assert_eq!(regular.legend_min, 30.0);
        assert_eq!(regular.tab_pad_y, 16.0);
        let partial_720 = super::page_block_height(regular, true, false);
        let swap_720 = super::page_block_height(regular, false, true);
        assert_eq!(partial_720, 642.0);
        let specified = 40.0 + 24.0 + partial_720;
        assert!(specified <= 714.0, "{specified}");
        let fitted = super::LIVE_TOP_BAR_H + regular.tab_pad_y * 2.0 + partial_720;
        assert!(fitted <= 720.0, "{fitted}");
        let swap_fitted = super::LIVE_TOP_BAR_H + regular.tab_pad_y * 2.0 + swap_720;
        assert!(swap_fitted <= 720.0, "{swap_fitted}");
        let available_720 = 720.0 - super::LIVE_TOP_BAR_H - regular.tab_pad_y * 2.0;
        assert!(partial_720 <= available_720, "{partial_720}");
        assert!(swap_720 <= available_720, "{swap_720}");
    }

    #[test]
    fn clamp_swap_ghost_top_stays_inside_roster_and_window() {
        for viewport_h in [660.0_f32, 720.0] {
            let density = super::live_vertical_density(viewport_h);
            let swap_roster = super::roster_block_height(5, density.row_h, true, density.drop_h);
            let partial_roster =
                super::roster_block_height(5, density.row_h, false, density.drop_h);
            let swap_visible = super::visible_rows_height(density, false);
            let partial_visible = super::visible_rows_height(density, true);

            assert_eq!(
                super::clamp_swap_ghost_top(-40.0, swap_roster, swap_visible),
                0.0,
                "negative top at {viewport_h}"
            );
            assert_eq!(
                super::clamp_swap_ghost_top(-0.5, partial_roster, partial_visible),
                0.0,
                "above-top at {viewport_h}"
            );

            let mid = super::ghost_desired_top(2.0, density.row_h, 0.0, 0.0);
            let clamped_mid = super::clamp_swap_ghost_top(mid, swap_roster, swap_visible);
            assert_eq!(clamped_mid, mid, "in-bounds mid ghost at {viewport_h}");
            assert!(clamped_mid >= 0.0);
            assert!(clamped_mid + 48.0 + 4.0 <= swap_roster.min(swap_visible));

            let tall_visible = swap_roster + 80.0;
            let below_roster =
                super::clamp_swap_ghost_top(swap_roster + 20.0, swap_roster, tall_visible);
            let roster_max = (swap_roster - 48.0 - 4.0).max(0.0);
            assert_eq!(below_roster, roster_max, "below-roster at {viewport_h}");
            assert!(below_roster + 48.0 + 4.0 <= swap_roster);

            let short_visible = (swap_roster * 0.55).max(52.0);
            assert!(
                short_visible < swap_roster,
                "window case needs a shorter viewport"
            );
            let below_window = super::clamp_swap_ghost_top(swap_roster, swap_roster, short_visible);
            let window_max = (short_visible - 48.0 - 4.0).max(0.0);
            assert_eq!(below_window, window_max, "below-window at {viewport_h}");
            assert!(below_window + 48.0 + 4.0 <= short_visible);
        }

        let compact = super::live_vertical_density(660.0);
        let compact_roster = super::roster_block_height(5, compact.row_h, true, compact.drop_h);
        let compact_visible = super::visible_rows_height(compact, false);
        assert!(compact_visible > compact_roster);
        assert_eq!(
            super::clamp_swap_ghost_top(10_000.0, compact_roster, compact_visible),
            compact_roster - 48.0 - 4.0
        );

        let regular = super::live_vertical_density(720.0);
        let dropped = super::roster_block_height(5, regular.row_h, true, regular.drop_h);
        let partial_visible = super::visible_rows_height(regular, true);
        assert!(dropped > partial_visible);
        assert_eq!(
            super::clamp_swap_ghost_top(dropped, dropped, partial_visible),
            partial_visible - 48.0 - 4.0
        );
    }

    #[test]
    fn bot_drop_strip_does_not_overlap_adjacent_rows() {
        for (viewport_h, drop_h, row_h) in [
            (660.0_f32, 20.0, 76.0),
            (720.0, 22.0, 84.0),
            (900.0, 22.0, 84.0),
            (1080.0, 22.0, 84.0),
        ] {
            let density = super::live_vertical_density(viewport_h);
            assert_eq!(density.drop_h, drop_h);
            assert_eq!(density.row_h, row_h);
            let bounds = super::stacked_lane_bounds(density.row_h, density.drop_h, 3);
            assert_eq!(bounds[0].0, 0.0);
            for index in 0..4 {
                assert_eq!(
                    bounds[index].1,
                    bounds[index + 1].0,
                    "row {index} overlaps the next row at {viewport_h}"
                );
            }
            assert_eq!(bounds[3].1 - bounds[3].0, row_h + drop_h);
            assert_eq!(bounds[2].1 - bounds[2].0, row_h);
            assert_eq!(bounds[4].1 - bounds[4].0, row_h);
            assert!(bounds[3].1 - bounds[3].0 > drop_h);
            assert_eq!(
                super::lane_row_height(density.row_h, density.drop_h, true),
                row_h + drop_h
            );
        }
    }

    fn team_text_budget(viewport: f32, bar_w: f32) -> f32 {
        let page = (viewport - 188.0 - 48.0).min(1280.0);
        let inner = page - 24.0;
        let blocks = inner - 32.0 - bar_w * 2.0 - 36.0;
        blocks / 2.0 - 11.0
    }
}
