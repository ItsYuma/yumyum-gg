use gpui::{AnyElement, Context, CursorStyle, div, prelude::*, px};
use yumyum_core::{
    GoldDiffSnapshot, LiveGameScouting, LivePlayer, LiveScoutingPlayer, RankedEntry, Role,
    compute_head_to_head_score, strip_riot_tag, tier_elo_score,
};

use crate::theme;
use crate::ui::format::{format_gold, format_one_decimal, format_percent, format_signed};
use crate::ui::main_window::MainWindowView;
use crate::ui::widgets::{card, muted, pill_button, section_label, sentiment_color, t};

pub fn live_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        LiveModel {
            phase: crate::ui::format::phase_label(state.gameflow_phase).to_string(),
            in_game: state.gameflow_phase.is_in_game() || state.live_state.is_some(),
            loading: state.scouting_loading,
            error: state.scouting_error.clone(),
            gold: state.gold_diff.clone(),
            players: state
                .live_state
                .as_ref()
                .map(|live| live.players.clone())
                .unwrap_or_default(),
            scouting: state.live_scouting.clone(),
            preview: state.preview_overlay_mode,
        }
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .gap(px(12.))
        .child(header(&model, cx))
        .child(match model.gold.clone() {
            Some(snapshot) => gold_panel(snapshot, &model.players, cx),
            None => card()
                .child(section_label("TEAM GOLD"))
                .child(muted(
                    "No live match. Start a game, or turn on Preview Overlays to inspect the HUD with sample data.",
                ))
                .into_any_element(),
        })
        .child(scouting_panel(&model, cx))
        .into_any_element()
}

struct LiveModel {
    phase: String,
    in_game: bool,
    loading: bool,
    error: Option<String>,
    gold: Option<GoldDiffSnapshot>,
    players: Vec<LivePlayer>,
    scouting: Option<LiveGameScouting>,
    preview: bool,
}

fn header(model: &LiveModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .child(section_label("LIVE GAME"))
                .child(t(if model.preview {
                    "Preview sample".to_string()
                } else {
                    model.phase.clone()
                })),
        )
        .child(pill_button(
            "fetch-scouting",
            if model.loading {
                "Scouting..."
            } else {
                "Fetch Live Scouting"
            },
            true,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.fetch_live_scouting(cx));
            }),
        ))
        .into_any_element()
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
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("TEAM GOLD"))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_color(theme::blue_order()).child(t(format!(
                    "ORDER {}",
                    format_gold(snapshot.order_total_gold)
                ))))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::signed_delta_color(snapshot.team_gold_diff))
                        .child(t(format!(
                            "Ally {}",
                            format_signed(snapshot.team_gold_diff)
                        ))),
                )
                .child(div().text_color(theme::red_chaos()).child(t(format!(
                    "CHAOS {}",
                    format_gold(snapshot.chaos_total_gold)
                )))),
        )
        .child(t(personal))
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
                    theme::elevated()
                } else {
                    theme::canvas()
                })
                .border_1()
                .border_color(if local {
                    theme::with_alpha(0xFFFFFF, 0.28)
                } else {
                    theme::border()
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
                        .font_weight(gpui::FontWeight::SEMIBOLD)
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
                .child(pill_button(
                    ("swap-lane", index),
                    "Swap Lane",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.toggle_lane_swap(index, cx));
                    }),
                ))
        }))
        .into_any_element()
}

fn scouting_panel(model: &LiveModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .flex_1()
        .min_h(px(0.))
        .child(section_label("5V5 SCOUTING"))
        .child(if let Some(error) = &model.error {
            div()
                .text_sm()
                .text_color(theme::amber_warn())
                .child(t(error.clone()))
                .into_any_element()
        } else if !model.in_game && model.scouting.is_none() {
            muted(
                "Not in a live game. Connect to League, start a match, then Fetch Live Scouting. Rank, champion W/L, main vs off-role, tags, and head-to-head lane advantage show up here.",
            )
        } else if let Some(scouting) = &model.scouting {
            roster(scouting, cx)
        } else {
            muted(if model.loading {
                "Fetching scouting..."
            } else {
                "Scouting hasn't been fetched for this game yet."
            })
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
        .child(muted("Click a player to open their profile dashboard."))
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
        return div().flex_1().child(muted("—")).into_any_element();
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
                    .text_color(sentiment_color(&tag.sentiment))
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
