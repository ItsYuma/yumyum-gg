//! Mirrored Live roster. Layout math lives in `yumyum_core::live_column_layout`.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, CursorStyle, FontWeight, MouseButton, MouseDownEvent, ObjectFit, Window,
    div, img, prelude::*, px,
};
use yumyum_core::{
    FetchCellStatus, HankoTone, LiveParticipant, LiveRoster, LiveScreen, Role, TeamSide,
    compute_team_avg_rank, compute_team_season_wr, format_game_clock, format_mastery_points,
    lane_glyph, lane_label, live_column_layout, live_content_width, queue_live_label, role_readout,
    team_damage_for,
};

use crate::state::AppTab;

use crate::icons::{IconKey, resolve_champion_key};
use crate::live_demo::LiveDemoKind;
use crate::state::AppState;
use crate::theme::{self, TagTone};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn::{self, ButtonVariant};
use crate::ui::t;

pub fn page(
    view: &MainWindowView,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let width = f32::from(window.viewport_size().width);
    let layout = live_column_layout(live_content_width(width));
    let model = {
        let state = view.state.read(cx);
        PageModel::from_state(state)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(header(&model, cx))
        .children(model.banner.clone().map(|banner| banner_view(banner, cx)))
        .child(body(&model, layout, view, cx))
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
    ally_wr: String,
    enemy_wr: String,
    ally_side: &'static str,
    enemy_side: &'static str,
    last_game: Option<(u32, String, bool, String)>,
    notice: Option<String>,
}

#[derive(Clone)]
struct Banner {
    title: String,
    message: String,
}

impl PageModel {
    fn from_state(state: &AppState) -> Self {
        let session = &state.live;
        let roster = session.roster.clone();
        let (ad_ally, ap_ally, ally_rank, ally_wr) = team_bits(
            roster
                .as_ref()
                .map(|roster| roster.allies.as_slice())
                .unwrap_or(&[]),
            state,
        );
        let (ad_enemy, ap_enemy, enemy_rank, enemy_wr) = team_bits(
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
        let incomplete = roster
            .as_ref()
            .map(|roster| roster.incomplete.max(1))
            .unwrap_or(1);
        let banner = rate_secs.map(|secs| Banner {
            title: "Riot API rate limit reached".into(),
            message: format!("{incomplete} players incomplete · retrying in {secs} s"),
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

fn team_bits(players: &[LiveParticipant], state: &AppState) -> (f32, f32, String, String) {
    let catalog = state
        .champ_catalog
        .read()
        .unwrap_or_else(|error| error.into_inner());
    let (ad, ap) = team_damage_for(players, &catalog);
    let ranks: Vec<_> = players
        .iter()
        .filter_map(|player| player.rank.clone())
        .collect();
    let rank = compute_team_avg_rank(&ranks)
        .map(|summary| format!("Avg {}", summary.label))
        .unwrap_or_else(|| "—".into());
    let wr = compute_team_season_wr(&ranks)
        .map(|rate| format!("{:.0}% season WR", rate * 100.0))
        .unwrap_or_else(|| "—".into());
    (ad, ap, rank, wr)
}

fn header(model: &PageModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .h(px(44.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .min_w(px(0.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w(px(0.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(18.))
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
                        .text_size(px(12.5))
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

fn banner_view(banner: Banner, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::alert_warning(
        banner.title,
        banner.message,
        Some(shadcn::button_sm_opts(
            "live-retry",
            "Retry",
            None,
            ButtonVariant::Secondary,
            false,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| state.refresh_live(cx));
            }),
        )),
    )
}

fn body(
    model: &PageModel,
    layout: yumyum_core::LiveColumnLayout,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    match model.screen {
        LiveScreen::Empty => empty_state(model, cx),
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
                roster_column(model, roster, layout, view, cx)
            } else {
                empty_state(model, cx)
            }
        }
    }
}

fn empty_state(model: &PageModel, cx: &mut Context<MainWindowView>) -> AnyElement {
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
            column.child(last_game_row(id, &name, victory, &detail, cx))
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
    champion_id: u32,
    name: &str,
    victory: bool,
    detail: &str,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let _ = (champion_id, name);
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
        .child(square(None, 40.0))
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
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let ended = model.screen == LiveScreen::Ended;
    let mut column = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.))
        .when(ended, |column| column.opacity(0.70))
        .child(team_strip(model))
        .child(column_labels(layout))
        .child(rows(model, roster, layout, view, cx))
        .child(legend());
    if ended {
        column = column.child(
            div()
                .id("live-ended-link")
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
                .child(t("Game ended · see Post-Game ›")),
        );
    }
    column.into_any_element()
}

fn team_strip(model: &PageModel) -> AnyElement {
    shadcn::card()
        .h(px(68.))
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
            &model.ally_wr,
        ))
        .child(damage_block("AD", model.ad_ally, "AP", model.ap_ally))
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
        .child(damage_block("AP", model.ap_enemy, "AD", model.ad_enemy))
        .child(team_block(
            false,
            model.enemy_side,
            "Enemy team",
            &model.enemy_rank,
            &model.enemy_wr,
        ))
        .into_any_element()
}

fn team_block(blue: bool, side: &str, who: &str, rank: &str, wr: &str) -> AnyElement {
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
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::secondary_fg())
                        .truncate()
                        .child(t(format!("{rank} · {wr}"))),
                ),
        )
        .into_any_element()
}

fn damage_block(left: &str, left_share: f32, right: &str, right_share: f32) -> AnyElement {
    let left_pct = (left_share * 100.0).round() as i32;
    let right_pct = (right_share * 100.0).round() as i32;
    div()
        .w(px(150.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::subtle_fg())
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
                        .w(px(150.0 * left_share.clamp(0.0, 1.0)))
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

fn column_labels(layout: yumyum_core::LiveColumnLayout) -> AnyElement {
    div()
        .h(px(26.))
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
                .child(t("Lane")),
        )
        .child(half_labels(true, layout))
        .into_any_element()
}

fn half_labels(enemy: bool, layout: yumyum_core::LiveColumnLayout) -> AnyElement {
    let labels = ["Player", "This champion", "Role", "Last 10"];
    let mut row = div()
        .flex_1()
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
    row = row.child(div().flex_1().min_w(px(0.)).child(t(labels[0])));
    row = row.child(label_slot(layout.champ_col, labels[1]));
    row = row.child(label_slot(layout.role_col, labels[2]));
    if layout.show_last10 {
        row = row.child(label_slot(layout.last10_col, labels[3]));
    }
    row.into_any_element()
}

fn label_slot(width: f32, text: &'static str) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .overflow_hidden()
        .child(t(text))
        .into_any_element()
}

fn rows(
    model: &PageModel,
    roster: &LiveRoster,
    layout: yumyum_core::LiveColumnLayout,
    view: &MainWindowView,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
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
    let mut column = div().flex().flex_col().w_full().min_w(px(0.));
    for row in roster.rows() {
        let open = model.drawer == Some(row.role);
        column = column.child(lane_row(
            roster,
            &row,
            layout,
            RowState {
                open,
                drag_source,
                drag_hover,
                loading: model.screen == LiveScreen::Loading,
            },
            view,
            cx,
        ));
        if open {
            column = column.child(drawer(roster, &row, !layout.show_last10, cx));
        }
    }
    if model.demo_swap {
        column = column.child(swap_chrome());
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
}

fn lane_row(
    roster: &LiveRoster,
    row: &yumyum_core::LiveLaneRow,
    layout: yumyum_core::LiveColumnLayout,
    flags: RowState,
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
    div()
        .id(("live-lane", role_key(role)))
        .min_h(px(84.))
        .w_full()
        .flex()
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
            },
            view,
            cx,
        ))
        .child(spine(row, target))
        .child(player_half(
            enemy,
            role,
            true,
            layout,
            HalfState {
                loading,
                drag_source: source,
                drop_target: target,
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
    } = state;
    let Some(player) = player else {
        return div().flex_1().min_w(px(0.)).into_any_element();
    };
    let path = champion_art(view, cx, player.champion_id, &player.champion_name);
    let focused = enemy && view.live_focused_lane == Some(role) && !drop_target;
    let mut half = div()
        .flex_1()
        .min_w(px(0.))
        .h(px(84.))
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .when(drag_source, |half| half.opacity(0.38))
        .when(drop_target, |half| {
            half.bg(theme::drop_target_bg())
                .border_1()
                .border_dashed()
                .border_color(theme::primary())
        })
        .when(focused, |half| {
            half.border_1().border_color(theme::primary())
        })
        .hover(|style| style.bg(theme::row_hover_bg()))
        .cursor(if enemy {
            CursorStyle::OpenHand
        } else {
            CursorStyle::PointingHand
        });
    if enemy {
        half = half.flex_row_reverse();
    }
    if enemy {
        let lane = role;
        half = half
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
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
                    this.live_drag_origin =
                        (f32::from(event.position.x), f32::from(event.position.y));
                    cx.notify();
                }),
            );
        half = half.child(
            div()
                .id(("live-grip", role_key(lane)))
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
        half = half.child(hidden_block(&player.champion_name));
    } else {
        half = half.child(identity(player, key, layout.show_mastery_chip, cx));
        half = half.child(champ_stats(player, layout, key));
        half = half.child(role_stats(player, role, layout));
        if layout.show_last10 {
            half = half.child(form_stats(player, layout));
        }
    }
    let lane = role;
    if !enemy && !player.is_hidden {
        half = half.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.toggle_live_drawer(lane, cx));
            }),
        );
    }
    half.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, _, _, cx| {
            if enemy {
                this.live_focused_lane = Some(lane);
                this.live_menu_lane = Some(lane);
                this.live_menu_swap = false;
                cx.notify();
            }
        }),
    )
    .into_any_element()
}

fn identity(
    player: &LiveParticipant,
    key: usize,
    show_mastery: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let name = player.riot_id.game_name.clone();
    let tag = player.riot_id.tag_line.clone();
    let riot_id = player.riot_id.clone();
    let rank_text = player
        .rank
        .as_ref()
        .map(|rank| rank.display_rank())
        .unwrap_or_else(|| match player.rank_status {
            FetchCellStatus::Unavailable => "Rank unavailable · retry".into(),
            FetchCellStatus::Pending => String::new(),
            _ => "—".into(),
        });
    let wr = player
        .rank
        .as_ref()
        .filter(|rank| rank.total_games() > 0)
        .map(|rank| format!("{:.0}% WR", rank.win_rate()));
    div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .min_w(px(0.))
                .overflow_hidden()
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
                .when(!tag.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(theme::subtle_fg())
                            .child(t(format!("#{tag}"))),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .overflow_hidden()
                .when(player.rank_status == FetchCellStatus::Pending, |row| {
                    row.child(shadcn::skeleton(("rank", key), 120.0, 12.0, 4.0))
                })
                .when(player.rank_status != FetchCellStatus::Pending, |row| {
                    row.child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(theme::secondary_fg())
                            .child(t(rank_text)),
                    )
                })
                .when_some(wr, |row, wr| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(theme::muted_fg())
                            .child(t(wr)),
                    )
                }),
        )
        .child(stamp_row(player, show_mastery, key))
        .into_any_element()
}

fn stamp_row(player: &LiveParticipant, show_mastery: bool, key: usize) -> AnyElement {
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(20.))
        .overflow_hidden();
    if player.history_status == FetchCellStatus::Pending {
        row = row.child(shadcn::skeleton(("stamp", key), 72.0, 14.0, 4.0));
    } else {
        for (index, stamp) in player.stamps.iter().take(2).enumerate() {
            let _ = index;
            row = row.child(shadcn::hanko_stamp(
                stamp.kanji,
                stamp.label.clone(),
                tone_of(stamp.tone),
                false,
            ));
        }
        if show_mastery
            && player.stamps.iter().all(|stamp| stamp.kanji != "熟")
            && let Some(level) = player.mastery_level.filter(|level| *level >= 6)
        {
            row = row.child(shadcn::mastery_chip(level));
        }
    }
    row.into_any_element()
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
    if player.history_status == FetchCellStatus::Unavailable {
        return stat_col(
            layout.champ_col,
            "—",
            "Match history unavailable",
            theme::subtle_fg(),
        );
    }
    let games = format!("{} games", player.champ_games);
    let detail = if layout.compact_champ {
        match player.champ_win_rate() {
            Some(rate) => format!("{:.0}% · {:.1} KDA", rate * 100.0, player.kda()),
            None => "—".into(),
        }
    } else {
        match player.champ_win_rate() {
            Some(rate) => format!("{:.0}% WR · {:.1} KDA", rate * 100.0, player.kda()),
            None => "—".into(),
        }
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
    stat_col(layout.role_col, &readout.headline, &readout.detail, color)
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

fn hidden_block(champion: &str) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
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
                .text_size(px(11.5))
                .text_color(theme::subtle_fg())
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

fn spine(row: &yumyum_core::LiveLaneRow, target: bool) -> AnyElement {
    div()
        .w(px(92.))
        .flex_shrink_0()
        .h(px(84.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .when(target, |col| {
            col.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(2.5))
                    .bg(theme::primary()),
            )
        })
        .child(
            div()
                .w(px(54.))
                .h(px(38.))
                .rounded(px(8.))
                .bg(theme::secondary())
                .border_1()
                .border_color(theme::border_subtle())
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::subtle_fg())
                        .child(t(lane_glyph(row.role))),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::foreground())
                        .child(t(lane_label(row.role))),
                ),
        )
        .when(row.fixed, |col| {
            col.child(
                div()
                    .px(px(6.))
                    .h(px(16.))
                    .rounded(px(4.))
                    .bg(theme::with_alpha(theme::palette().primary, 0.16))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::primary())
                    .child(t("Fixed")),
            )
        })
        .when(row.inferred && !row.fixed, |col| {
            col.child(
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
            )
        })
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
        .child(drawer_side(ally, row.role, false, move_last10, cx))
        .child(drawer_center(row))
        .child(drawer_side(enemy, row.role, true, move_last10, cx))
        .into_any_element()
}

fn drawer_side(
    player: Option<&LiveParticipant>,
    lane: Role,
    enemy: bool,
    move_last10: bool,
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
    let spells = format!(
        "{} · {}",
        crate::ui::names::summoner_spell_name(player.spells[0]),
        crate::ui::names::summoner_spell_name(player.spells[1])
    );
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
    side.child(
        div()
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::foreground())
            .truncate()
            .child(t(format!(
                "{} #{} · {} {}",
                player.riot_id.game_name,
                player.riot_id.tag_line,
                player.champion_name,
                lane_label(lane)
            ))),
    )
    .child(drawer_line("Mastery", &mastery))
    .child(drawer_line(
        "Roles, last 20",
        if roles.is_empty() { "—" } else { &roles },
    ))
    .child(drawer_line(
        "Spells · keystone",
        &format!("{spells} · {keystone}"),
    ))
    .child(drawer_line("Last 10, all roles", &form))
    .when(move_last10, |side| {
        side.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(t("Last 10"))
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

fn legend() -> AnyElement {
    div()
        .min_h(px(30.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.))
        .text_size(px(11.5))
        .text_color(theme::subtle_fg())
        .child(
            div()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_wrap()
                .child(
                    div()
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
                        .child(t("推定")),
                )
                .child(t(
                    "Enemy lane is inferred from Smite and recent role share. Dots show confidence: 3 high · 2 medium · 1 low.",
                )),
        )
        .child(
            div()
                .min_w(px(0.))
                .child(t(
                    "Drag an enemy row by its grip to fix a pairing, or right-click it.",
                )),
        )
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

fn swap_chrome() -> AnyElement {
    div()
        .mt(px(8.))
        .flex()
        .justify_end()
        .gap(px(12.))
        .child(
            div()
                .w(px(300.))
                .h(px(48.))
                .px(px(8.))
                .rounded(px(9.))
                .bg(theme::secondary())
                .border_1()
                .border_color(theme::primary())
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("Silk Comet #MAO")),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::muted_fg())
                                .child(t("Ahri · was MID")),
                        ),
                )
                .child(
                    div()
                        .px(px(6.))
                        .h(px(18.))
                        .rounded(px(4.))
                        .bg(theme::with_alpha(theme::palette().primary, 0.16))
                        .text_size(px(11.))
                        .text_color(theme::primary())
                        .child(t("Swap ↔")),
                ),
        )
        .child(
            div()
                .w(px(220.))
                .rounded(px(8.))
                .bg(theme::secondary())
                .border_1()
                .border_color(theme::border_subtle())
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::muted_fg())
                        .child(t("Low Tide · Caitlyn")),
                )
                .child(menu_line("Move up to MID", "Alt+↑"))
                .child(menu_line("Move down to SUP", "Alt+↓"))
                .child(menu_line("Swap with…", "›"))
                .child(div().h(px(1.)).bg(theme::border_subtle()))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::foreground())
                        .child(t("Reset inferred lanes")),
                ),
        )
        .into_any_element()
}

fn menu_line(label: &str, shortcut: &str) -> AnyElement {
    div()
        .flex()
        .justify_between()
        .gap(px(12.))
        .text_size(px(12.))
        .text_color(theme::foreground())
        .child(t(label.to_string()))
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(10.5))
                .text_color(theme::subtle_fg())
                .child(t(shortcut.to_string())),
        )
        .into_any_element()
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
