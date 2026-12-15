#![allow(dead_code)]

use gpui::{AnyElement, Context, CursorStyle, FontWeight, Rgba, div, prelude::*, px};
use yumyum_core::{
    DraftEdge, GoldDiffSnapshot, LiveBenchmark, LiveGameScouting, LivePlayer, LiveScoutingPlayer,
    LiveWinProbability, RankedEntry, Role, SkillAndTrinketAdvice, compute_head_to_head_score,
    strip_riot_tag, tier_elo_score,
};

use crate::theme::{self, TagTone};
use crate::ui::charts::win_probability_track;
use crate::ui::format::{
    format_gold, format_one_decimal, format_percent, format_signed, format_signed_one,
    skill_priority,
};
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
            phase: crate::ui::format::phase_label(state.gameflow_phase).to_string(),
            in_game: state.gameflow_phase.is_in_game() || state.live_state.is_some(),
            loading: state.scouting_loading,
            error: state.scouting_error.clone(),
            gold: state.gold_diff.clone(),
            benchmark: state.live_benchmark.clone(),
            skill: state.live_skill_trinket.clone(),
            win: state.live_win_prob.clone(),
            players: state
                .live_state
                .as_ref()
                .map(|live| live.players.clone())
                .unwrap_or_default(),
            scouting: state.live_scouting.clone(),
            preview: state.preview_overlay_mode,
            read_open: state.live.read_expanded,
        }
    };

    let show_telemetry = model.in_game || model.win.is_some() || model.gold.is_some();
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
                if this.live_drag_active
                    && let (Some(source), Some(target)) =
                        (this.live_drag_lane, this.live_drag_hover)
                    && source != target
                {
                    this.state.update(cx, |state, cx| {
                        state.swap_live_lanes(source, target, cx);
                    });
                }
                this.live_drag_lane = None;
                this.live_drag_hover = None;
                this.live_drag_active = false;
                cx.notify();
            }),
        )
        .child(crate::ui::live_roster::page(view, window, cx))
        .when(show_telemetry, |column| {
            column
                .child(live_read(&model, cx))
                .child(match model.gold.clone() {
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
                .justify_between()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.toggle_live_read(cx));
                    }),
                )
                .child(section_title("Live read"))
                .child(shadcn::tag_pill("Statistical estimate", TagTone::Neutral))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme::muted_fg())
                        .child(t(summary)),
                ),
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
    phase: String,
    in_game: bool,
    loading: bool,
    error: Option<String>,
    gold: Option<GoldDiffSnapshot>,
    benchmark: Option<LiveBenchmark>,
    skill: Option<SkillAndTrinketAdvice>,
    win: Option<LiveWinProbability>,
    players: Vec<LivePlayer>,
    scouting: Option<LiveGameScouting>,
    preview: bool,
    read_open: bool,
}

fn section_title(text: &'static str) -> AnyElement {
    div()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::foreground())
        .child(t(text))
        .into_any_element()
}

fn header(model: &LiveModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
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
                                .child(t("Live Game")),
                        )
                        .when(model.preview, |row| {
                            row.child(shadcn::tag_pill("Preview sample", TagTone::Neutral))
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::muted_fg())
                        .child(t(model.phase.clone())),
                ),
        )
        .child(shadcn::button_sm_opts(
            "fetch-scouting",
            if model.loading {
                "Scouting…"
            } else {
                "Fetch Live Scouting"
            },
            None,
            ButtonVariant::Primary,
            model.loading,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.fetch_live_scouting(cx));
            }),
        ))
        .into_any_element()
}

fn intel_card(model: &LiveModel) -> AnyElement {
    let summary = model
        .win
        .as_ref()
        .map(|prob| prob.summary.clone())
        .or_else(|| {
            model
                .benchmark
                .as_ref()
                .map(|bench| bench.pace_label.clone())
        });
    shadcn::card()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child(
            shadcn::card_header()
                .child(shadcn::card_title("Live read"))
                .when_some(summary, |header, summary| {
                    header.child(shadcn::card_description(summary))
                }),
        )
        .child(
            shadcn::card_content()
                .when_some(model.win.as_ref(), |content, prob| {
                    content.child(win_block(prob))
                })
                .when_some(model.benchmark.as_ref(), |content, bench| {
                    content.child(benchmark_block(bench))
                })
                .when_some(model.skill.as_ref(), |content, advice| {
                    content.child(skill_block(advice))
                })
                .when(
                    model.win.is_none() && model.benchmark.is_none() && model.skill.is_none(),
                    |content| {
                        content.child(shadcn::card_description(
                            "The live read appears once the match client sends a scoreboard.",
                        ))
                    },
                ),
        )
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

fn skill_block(advice: &SkillAndTrinketAdvice) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(desktop_skill_pill(advice))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(t(format!(
                            "{} · {}",
                            ranks_label(advice.current_ranks),
                            skill_priority(&advice.priority)
                        ))),
                ),
        )
        .when_some(advice.trinket.as_ref(), |column, hint| {
            column.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(desktop_trinket_pill(hint))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(t(hint.reason.clone())),
                    ),
            )
        })
        .into_any_element()
}

fn desktop_skill_pill(advice: &SkillAndTrinketAdvice) -> AnyElement {
    match advice.next_skill {
        Some(skill) if advice.level_up_now => {
            shadcn::tag_pill(format!("LEVEL UP {skill}"), TagTone::Primary)
        }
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

fn desktop_trinket_pill(hint: &yumyum_core::TrinketSwapHint) -> AnyElement {
    shadcn::tag_pill(format!("Swap to {}", hint.suggested_name), TagTone::Neutral)
}

fn ranks_label(ranks: yumyum_core::LiveAbilityLevels) -> String {
    format!("Q{} W{} E{} R{}", ranks.q, ranks.w, ranks.e, ranks.r)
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

fn scouting_panel(model: &LiveModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .flex_1()
        .min_h(px(0.))
        .child(section_title("5v5 scouting"))
        .child(if let Some(error) = &model.error {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(shadcn::alert("Scouting failed", error.clone(), true))
                .child(
                    div().flex().child(shadcn::button_sm(
                        "retry-scouting",
                        "Retry",
                        ButtonVariant::Secondary,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.fetch_live_scouting(cx));
                        }),
                    )),
                )
                .into_any_element()
        } else if model.loading && model.scouting.is_none() {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children((0..10usize).map(|idx| {
                    div()
                        .w_full()
                        .child(shadcn::skeleton(("scouting-skel", idx), 640., 28., 6.))
                }))
                .into_any_element()
        } else if !model.in_game && model.scouting.is_none() {
            shadcn::card_description(
                "Not in a live game. Connect to League, start a match, then Fetch Live Scouting. Rank, champion W/L, main vs off-role, tags, and head-to-head lane advantage show up here.",
            )
        } else if let Some(scouting) = &model.scouting {
            roster(scouting, cx)
        } else {
            shadcn::card_description("Scouting hasn't been fetched for this game yet.")
        })
        .into_any_element()
}

fn roster(scouting: &LiveGameScouting, cx: &mut Context<MainWindowView>) -> AnyElement {
    let pairs = pair_roles(&scouting.team_order, &scouting.team_chaos);
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .id("scouting-scroll")
        .overflow_y_scroll()
        .child(
            div()
                .text_sm()
                .text_color(theme::text_muted())
                .child(t(format!(
                    "{}  ·  {}:{:02}",
                    scouting.queue.label(),
                    scouting.game_length_secs / 60,
                    scouting.game_length_secs % 60
                ))),
        )
        .child(shadcn::card_description(
            "Click a player to open their profile dashboard.",
        ))
        .children(
            pairs
                .into_iter()
                .enumerate()
                .map(|(index, (order, chaos))| {
                    let (badge, color) = match (order, chaos) {
                        (Some(order), Some(chaos)) => head_to_head_badge(order, chaos),
                        _ => ("Open lane".to_string(), theme::text_muted()),
                    };
                    div()
                        .flex()
                        .gap(px(8.))
                        .items_start()
                        .child(player_cell(index * 2, order, true, cx))
                        .child(
                            div()
                                .w(px(110.))
                                .text_xs()
                                .text_color(color)
                                .child(t(badge)),
                        )
                        .child(player_cell(index * 2 + 1, chaos, false, cx))
                }),
        )
        .into_any_element()
}

fn player_cell(
    slot: usize,
    player: Option<&LiveScoutingPlayer>,
    order: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let Some(player) = player else {
        return div()
            .flex_1()
            .child(shadcn::card_description("—"))
            .into_any_element();
    };
    let games = player.champ_wins + player.champ_losses;
    let wr = if games == 0 {
        0.0
    } else {
        100.0 * player.champ_wins as f32 / games as f32
    };
    let clickable = !player.is_anonymous
        && !player.riot_id.game_name.is_empty()
        && !player.riot_id.tag_line.is_empty();
    let rows = vec![
        div()
            .text_sm()
            .text_color(if order {
                theme::blue_order()
            } else {
                theme::red_chaos()
            })
            .child(t(format!(
                "{}  {}",
                player.champion_name,
                player.role.short_label()
            )))
            .into_any_element(),
        div()
            .text_xs()
            .text_color(theme::text_muted())
            .child(t(format!(
                "{}  ·  {}  ·  {}W {}L",
                player.riot_id.display(),
                rank_line(player.rank.as_ref()),
                player.champ_wins,
                player.champ_losses
            )))
            .into_any_element(),
        div()
            .text_xs()
            .text_color(theme::winrate_color(wr))
            .child(t(format!(
                "{}  ·  {}",
                format_percent(wr),
                if player.on_role { "Main" } else { "Off-Role" }
            )))
            .into_any_element(),
        div()
            .flex()
            .gap(px(4.))
            .flex_wrap()
            .children(player.tags.iter().map(|tag| {
                div()
                    .text_xs()
                    .text_color(theme::sentiment_ink(&tag.sentiment))
                    .child(t(tag.label.clone()))
            }))
            .into_any_element(),
    ];
    let cell = div()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(2.))
        .px(px(6.))
        .py(px(4.))
        .rounded(px(8.));
    if clickable {
        let name = player.riot_id.game_name.clone();
        let tag = player.riot_id.tag_line.clone();
        let region = player.riot_id.region;
        cell.id(("scout-player", slot))
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(theme::elevated()))
            .on_click(cx.listener(move |this, _, _, cx| {
                let name = name.clone();
                let tag = tag.clone();
                this.state.update(cx, |state, cx| {
                    state.open_participant_profile(name, tag, region, cx);
                });
            }))
            .children(rows)
            .into_any_element()
    } else {
        cell.children(rows).into_any_element()
    }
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

fn rank_line(rank: Option<&RankedEntry>) -> String {
    rank.map(|rank| rank.display_rank())
        .unwrap_or_else(|| "Unranked".into())
}

fn pair_roles<'a>(
    order: &'a [LiveScoutingPlayer],
    chaos: &'a [LiveScoutingPlayer],
) -> Vec<(
    Option<&'a LiveScoutingPlayer>,
    Option<&'a LiveScoutingPlayer>,
)> {
    let mut used = vec![false; chaos.len()];
    let mut pairs = Vec::new();
    for player in order {
        let match_index = chaos.iter().enumerate().find_map(|(index, enemy)| {
            if !used[index] && enemy.role == player.role && player.role != Role::All {
                Some(index)
            } else {
                None
            }
        });
        if let Some(index) = match_index {
            used[index] = true;
            pairs.push((Some(player), Some(&chaos[index])));
        } else {
            pairs.push((Some(player), None));
        }
    }
    for (index, enemy) in chaos.iter().enumerate() {
        if !used[index] {
            pairs.push((None, Some(enemy)));
        }
    }
    pairs
}

fn head_to_head_badge(
    order: &LiveScoutingPlayer,
    chaos: &LiveScoutingPlayer,
) -> (String, gpui::Rgba) {
    let diff = player_score(order, chaos) - player_score(chaos, order);
    if diff > 0.35 {
        (format!("Order +{diff:.1}"), theme::blue_order())
    } else if diff < -0.35 {
        (format!("Chaos +{:.1}", -diff), theme::red_chaos())
    } else {
        ("Even".into(), theme::text_muted())
    }
}

fn player_score(player: &LiveScoutingPlayer, opponent: &LiveScoutingPlayer) -> f64 {
    let (season_wr, season_games, elo) = season_parts(player);
    let (opp_elo, opp_unranked) = opponent_parts(opponent);
    let champ_games = player.champ_wins + player.champ_losses;
    let champ_wr = if champ_games == 0 {
        0.0
    } else {
        f64::from(player.champ_wins) / f64::from(champ_games)
    };
    compute_head_to_head_score(
        season_wr,
        season_games,
        champ_wr,
        champ_games,
        elo,
        opp_elo,
        opp_unranked,
    )
}

fn season_parts(player: &LiveScoutingPlayer) -> (f64, u32, i32) {
    match player.rank.as_ref() {
        Some(rank) if !unranked_tier(&rank.tier) => {
            let games = rank.wins + rank.losses;
            let wr = if games == 0 {
                0.0
            } else {
                f64::from(rank.wins) / f64::from(games)
            };
            (
                wr,
                games,
                tier_elo_score(&rank.tier, &rank.division, rank.lp),
            )
        }
        _ => (0.0, 0, 800),
    }
}

fn opponent_parts(player: &LiveScoutingPlayer) -> (i32, bool) {
    match player.rank.as_ref() {
        Some(rank) if !unranked_tier(&rank.tier) => {
            (tier_elo_score(&rank.tier, &rank.division, rank.lp), false)
        }
        _ => (800, true),
    }
}

fn unranked_tier(tier: &str) -> bool {
    tier.is_empty() || tier.eq_ignore_ascii_case("UNRANKED")
}
