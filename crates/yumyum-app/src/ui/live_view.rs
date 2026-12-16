use gpui::{AnyElement, Context, CursorStyle, FontWeight, Rgba, div, prelude::*, px};
use yumyum_core::{
    DraftEdge, GoldDiffSnapshot, LiveBenchmark, LivePlayer, LiveScreen, LiveWinProbability,
    strip_riot_tag,
};

use crate::theme::{self, TagTone};
use crate::ui::charts::win_probability_track;
use crate::ui::format::{
    format_gold, format_one_decimal, format_percent, format_signed, format_signed_one,
};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn::{self, ButtonVariant};
use crate::ui::t;

pub fn live_view(
    view: &mut MainWindowView,
    window: &gpui::Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        LiveModel {
            in_game: state.gameflow_phase.is_in_game() || state.live_state.is_some(),
            gold: state.gold_diff.clone(),
            benchmark: state.live_benchmark.clone(),
            win: state.live_win_prob.clone(),
            players: state
                .live_state
                .as_ref()
                .map(|live| live.players.clone())
                .unwrap_or_default(),
            read_open: state.live.read_expanded,
            has_roster: state.live.roster.is_some()
                && matches!(
                    state.live.screen,
                    LiveScreen::Loading
                        | LiveScreen::Loaded
                        | LiveScreen::Partial
                        | LiveScreen::Ended
                ),
        }
    };

    let show_gold = model.in_game || model.gold.is_some();
    let show_read = model.has_roster || show_gold || model.win.is_some() || model.read_open;
    div()
        .id("live-scroll")
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .size_full()
        .gap(px(12.))
        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            let Some(lane) = this.live_drag_lane else {
                return;
            };
            let dx = f32::from(event.position.x) - this.live_drag_origin.0;
            let dy = f32::from(event.position.y) - this.live_drag_origin.1;
            if dx * dx + dy * dy >= 16.0 {
                this.live_drag_active = true;
            }
            let _ = lane;
            cx.notify();
        }))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.live_drag_active {
                    if let (Some(source), Some(target)) =
                        (this.live_drag_lane, this.live_drag_hover)
                        && source != target
                    {
                        this.state.update(cx, |state, cx| {
                            state.swap_live_lanes(source, target, cx);
                        });
                    }
                } else if let Some(lane) = this.live_drag_lane {
                    this.state
                        .update(cx, |state, cx| state.toggle_live_drawer(lane, cx));
                }
                this.live_drag_lane = None;
                this.live_drag_hover = None;
                this.live_drag_active = false;
                cx.notify();
            }),
        )
        .child(crate::ui::live_roster::page(view, window, cx))
        .when(show_read, |column| column.child(live_read(&model, cx)))
        .when(show_gold, |column| {
            column.child(match model.gold.clone() {
                Some(snapshot) => gold_panel(snapshot, &model.players, cx),
                None => shadcn::card()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(section_title("Team gold"))
                    .child(shadcn::empty_state(
                        "No live match",
                        "Team gold appears once the live client reports a scoreboard.",
                        None,
                    ))
                    .into_any_element(),
            })
        })
        .into_any_element()
}

fn live_read(model: &LiveModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let summary = model
        .win
        .as_ref()
        .map(|prob| prob.summary.clone())
        .unwrap_or_else(|| "Statistical estimate".into());
    shadcn::card()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child(
            div()
                .id("live-read-toggle")
                .px(px(16.))
                .h(px(40.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.toggle_live_read(cx));
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(section_title("Live read"))
                        .child(shadcn::tag_pill("Statistical estimate", TagTone::Neutral)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme::muted_fg())
                        .child(t(summary)),
                )
                .child(glyph(
                    if model.read_open {
                        Glyph::ChevronUp
                    } else {
                        Glyph::ChevronDown
                    },
                    14.0,
                    theme::muted_fg(),
                )),
        )
        .when(model.read_open && model.win.is_some(), |card| {
            card.child(
                shadcn::card_content().when_some(model.win.as_ref(), |content, prob| {
                    content.child(win_block(prob))
                }),
            )
        })
        .when(model.read_open, |card| {
            card.when_some(model.benchmark.clone(), |card, bench| {
                card.child(shadcn::card_content().child(benchmark_block(&bench)))
            })
        })
        .into_any_element()
}

struct LiveModel {
    in_game: bool,
    gold: Option<GoldDiffSnapshot>,
    benchmark: Option<LiveBenchmark>,
    win: Option<LiveWinProbability>,
    players: Vec<LivePlayer>,
    read_open: bool,
    has_roster: bool,
}

fn section_title(text: &'static str) -> AnyElement {
    div()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::foreground())
        .child(t(text))
        .into_any_element()
}

fn win_block(prob: &LiveWinProbability) -> AnyElement {
    let share = prob.ally_share.clamp(0.0, 1.0);
    let blue = (share * 100.0).round() as i32;
    let red = 100 - blue;
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .min_w(px(0.))
                .child(side_percent(blue, "Blue", theme::blue_order()))
                .child(edge_word(prob.edge))
                .child(side_percent(red, "Red", theme::red_chaos())),
        )
        .child(win_probability_track(share))
        .into_any_element()
}

fn side_percent(percent: i32, side: &str, color: Rgba) -> AnyElement {
    div()
        .font_family(theme::mono())
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(t(format!("{percent}% {side}")))
        .into_any_element()
}

fn edge_word(edge: DraftEdge) -> AnyElement {
    let color = match edge {
        DraftEdge::Blue => theme::blue_order(),
        DraftEdge::Red => theme::red_chaos(),
        DraftEdge::Even => theme::text_muted(),
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .text_center()
        .text_xs()
        .text_color(color)
        .child(t(edge.label()))
        .into_any_element()
}

fn benchmark_block(bench: &LiveBenchmark) -> AnyElement {
    let vs = if bench.comparing_opponent {
        bench
            .opponent_champion
            .as_deref()
            .unwrap_or("lane")
            .to_string()
    } else {
        "role".to_string()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title("Pace"))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pace_color(&bench.pace_label))
                        .child(t(bench.pace_label.clone())),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .w_full()
                .min_w(px(0.))
                .child(stat_cell(
                    "CS/min",
                    format_one_decimal(bench.cs_per_min),
                    format!("{} vs {vs}", format_signed_one(bench.cs_per_min_delta)),
                    delta_color(bench.cs_per_min_delta),
                ))
                .child(stat_cell(
                    "GPM",
                    format!("{:.0}", bench.gold_per_min),
                    format!("{} vs role", format_signed_gpm(bench.gpm_delta)),
                    delta_color(bench.gpm_delta),
                ))
                .child(stat_cell(
                    "KP",
                    format_percent(bench.kill_participation),
                    "of team".to_string(),
                    theme::text_muted(),
                ))
                .child(stat_cell(
                    "Vision",
                    format!("{}/m", format_one_decimal(bench.vision_per_min)),
                    format!("{} vs role", format_signed_one(bench.vision_delta)),
                    delta_color(bench.vision_delta),
                )),
        )
        .into_any_element()
}

fn stat_cell(label: &str, value: String, detail: String, detail_color: Rgba) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(t(label.to_string())),
        )
        .child(
            div()
                .font_family(theme::mono())
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_primary())
                .child(t(value)),
        )
        .child(
            div()
                .text_xs()
                .text_color(detail_color)
                .truncate()
                .child(t(detail)),
        )
        .into_any_element()
}

fn pace_color(label: &str) -> Rgba {
    match label {
        "Ahead" => theme::green_win(),
        "Behind" => theme::red_chaos(),
        _ => theme::text_muted(),
    }
}

fn delta_color(value: f32) -> Rgba {
    if value > 0.05 {
        theme::green_win()
    } else if value < -0.05 {
        theme::red_chaos()
    } else {
        theme::text_muted()
    }
}

fn format_signed_gpm(value: f32) -> String {
    let rounded = value.round() as i32;
    if rounded > 0 {
        format!("+{rounded}")
    } else {
        rounded.to_string()
    }
}

fn gold_panel(
    snapshot: GoldDiffSnapshot,
    players: &[LivePlayer],
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let personal = format!(
        "You  ·  Lv {}  ·  {} GPM  ·  {} CS/m  ·  {} KP  ·  {} vis/m",
        snapshot.local_level,
        format_one_decimal(snapshot.local_gold_per_min),
        format_one_decimal(snapshot.local_cs_per_min),
        format_percent(snapshot.local_kill_participation),
        format_one_decimal(snapshot.local_vision_per_min),
    );
    shadcn::card()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(section_title("Team gold"))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_color(theme::blue_order())
                        .child(t(format!(
                            "ORDER {}",
                            format_gold(snapshot.order_total_gold)
                        ))),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::signed_delta_color(snapshot.team_gold_diff))
                        .child(t(format!(
                            "Ally {}",
                            format_signed(snapshot.team_gold_diff)
                        ))),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_color(theme::red_chaos())
                        .child(t(format!(
                            "CHAOS {}",
                            format_gold(snapshot.chaos_total_gold)
                        ))),
                ),
        )
        .child(shadcn::card_description(personal))
        .children(snapshot.lanes.into_iter().enumerate().map(|(index, lane)| {
            let local = lane.is_local_lane;
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(if local {
                    theme::with_alpha(theme::palette().primary, 0.10)
                } else {
                    theme::muted_bg()
                })
                .child(
                    div()
                        .w(px(42.))
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(t(lane.role.short_label())),
                )
                .child(lane_identity(
                    ("lane-order", index),
                    &lane.order_player,
                    &lane.order_champion,
                    lane.order_gold,
                    local,
                    riot_raw_for_label(players, &lane.order_player),
                    cx,
                ))
                .child(
                    div()
                        .w(px(72.))
                        .font_family(theme::mono())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::signed_delta_color(lane.ally_diff))
                        .child(t(format_signed(lane.ally_diff))),
                )
                .child(lane_identity(
                    ("lane-chaos", index),
                    &lane.chaos_player,
                    &lane.chaos_champion,
                    lane.chaos_gold,
                    false,
                    riot_raw_for_label(players, &lane.chaos_player),
                    cx,
                ))
                .child(shadcn::button_sm(
                    ("swap-lane", index),
                    "Swap Lane",
                    ButtonVariant::Secondary,
                    cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.toggle_lane_swap(index, cx));
                    }),
                ))
        }))
        .into_any_element()
}
fn lane_identity(
    id: (&'static str, usize),
    player: &str,
    champion: &str,
    gold: u32,
    you: bool,
    riot_raw: Option<String>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let line = format!(
        "{player} · {champion} {}{}",
        format_gold(gold),
        if you { " · you" } else { "" }
    );
    let mut node = div().flex_1().min_w(px(0.)).text_sm().id(id);
    if let Some(riot_raw) = riot_raw {
        node = node
            .cursor(CursorStyle::PointingHand)
            .rounded(px(6.))
            .px(px(4.))
            .hover(|style| style.bg(theme::canvas()))
            .on_click(cx.listener(move |this, _, _, cx| {
                let riot_raw = riot_raw.clone();
                this.state
                    .update(cx, |state, cx| state.open_live_player(&riot_raw, cx));
            }));
    }
    node.child(t(line)).into_any_element()
}

fn riot_raw_for_label(players: &[LivePlayer], label: &str) -> Option<String> {
    let label = label.trim();
    if label.is_empty() {
        return None;
    }
    players.iter().find_map(|player| {
        let matches = player.display_name.eq_ignore_ascii_case(label)
            || player.riot_id.eq_ignore_ascii_case(label)
            || strip_riot_tag(&player.riot_id).eq_ignore_ascii_case(label);
        if matches && player.riot_id.contains('#') {
            Some(player.riot_id.clone())
        } else {
            None
        }
    })
}
