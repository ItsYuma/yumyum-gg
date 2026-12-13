//! Automatic post-game review (Wave 2 v2). Opens from the League end-of-game block,
//! then fills the LP change when the ranked notification arrives.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{AnyElement, Context, CursorStyle, FontWeight, ObjectFit, Window, div, img, prelude::*, px};
use yumyum_core::{
    GameflowPhase, PostGameBadge, PostGamePlayer, PostGameSummary, PostGameTeam,
    compute_cs_per_min, compute_kda_ratio,
};

use crate::icons::{IconKey, resolve_champion_key};
use crate::state::AppState;
use crate::theme::{self, Objective, TagTone};
use crate::ui::charts::{score_ring, win_probability_track_h};
use crate::ui::format::{format_duration, format_gold};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn::{self, ButtonVariant, SB_COLS};
use crate::ui::t;

pub fn post_game_view(
    view: &MainWindowView,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        PostGameModel::from_state(state)
    };
    let content_w = (f32::from(window.viewport_size().width) - 236.0).max(320.0);

    div()
        .id("post-game-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .w_full()
                .max_w(px(1124.))
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(match &model.summary {
                    Some(summary) => div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(hero(&model, summary, content_w, cx))
                        .child(comparison(summary, content_w))
                        .child(scoreboard(&model, summary, cx))
                        .into_any_element(),
                    None if model.waiting_for_stats => loading_state(),
                    None => empty_state(cx),
                }),
        )
        .into_any_element()
}

struct PostGameModel {
    summary: Option<PostGameSummary>,
    sandbox: bool,
    waiting_for_stats: bool,
    champions: HashMap<u32, PathBuf>,
    items: HashMap<u32, PathBuf>,
    rank_icon: Option<PathBuf>,
}

impl PostGameModel {
    fn from_state(state: &AppState) -> Self {
        let waiting_for_stats =
            state.gameflow_phase == GameflowPhase::WaitingForStats && state.post_game.is_none();
        let Some(summary) = state.post_game.clone() else {
            return Self {
                summary: None,
                sandbox: false,
                waiting_for_stats,
                champions: HashMap::new(),
                items: HashMap::new(),
                rank_icon: None,
            };
        };
        let catalog = state
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        let mut champions = HashMap::new();
        let mut items = HashMap::new();
        for team in &summary.teams {
            for player in &team.players {
                if let Some(key) =
                    resolve_champion_key(&catalog, player.champion_id, &player.champion_name)
                    && let Some(path) = state.icons.path(&IconKey::Champion(key))
                {
                    champions.insert(player.champion_id, path);
                }
                for item_id in player
                    .items
                    .into_iter()
                    .chain(std::iter::once(player.trinket))
                {
                    if item_id > 0
                        && let Some(path) = state.icons.path(&IconKey::Item(item_id))
                    {
                        items.insert(item_id, path);
                    }
                }
            }
        }
        let rank_icon = summary
            .local_rank
            .as_ref()
            .and_then(|rank| state.icons.path(&IconKey::rank(&rank.tier)));
        drop(catalog);
        Self {
            summary: Some(summary),
            sandbox: state.post_game_sandbox,
            waiting_for_stats,
            champions,
            items,
            rank_icon,
        }
    }

    fn champion(&self, id: u32) -> Option<&PathBuf> {
        self.champions.get(&id)
    }

    fn item(&self, id: u32) -> Option<&PathBuf> {
        self.items.get(&id)
    }
}

fn empty_state(cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_h(px(320.))
        .flex()
        .items_center()
        .justify_center()
        .child(shadcn::empty_state(
            "No match to review",
            "Your last game appears here when it ends.",
            Some(shadcn::button(
                "post-game-sample",
                "Preview Sample Post-Game",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.open_post_game_sample(cx));
                }),
            )),
        ))
        .into_any_element()
}

fn loading_state() -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            shadcn::card()
                .h(px(88.))
                .px(px(20.))
                .flex()
                .items_center()
                .gap(px(24.))
                .child(shadcn::skeleton("pg-skel-avatar", 52., 52., 999.))
                .child(shadcn::skeleton("pg-skel-id", 180., 36., 6.))
                .child(shadcn::skeleton("pg-skel-lp", 110., 36., 6.))
                .child(shadcn::skeleton("pg-skel-ring", 64., 64., 999.))
                .child(shadcn::skeleton("pg-skel-stats", 240., 36., 6.)),
        )
        .child(
            shadcn::card()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .children((0..6usize).map(|i| {
                    shadcn::skeleton(("pg-skel-row", i), 900., 36., 4.)
                })),
        )
        .into_any_element()
}

fn hero(
    model: &PostGameModel,
    summary: &PostGameSummary,
    content_w: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let player = summary
        .local_player()
        .or_else(|| summary.teams[0].players.first());
    let outcome = summary.outcome_label();
    let outcome_color = theme::outcome_ink(summary.win, summary.is_remake);
    let tint = if summary.is_remake {
        theme::remake_tint()
    } else if summary.win {
        theme::win_tint()
    } else {
        theme::loss_tint()
    };
    let show_lp = summary.queue.is_ranked() && !summary.is_remake;
    let narrow = content_w < 980.0;

    let action_btn = {
        let riot_id = summary
            .local_riot_id
            .clone()
            .or_else(|| player.map(|p| p.riot_id.clone()))
            .unwrap_or_default();
        if model.sandbox {
            shadcn::button_sm(
                "post-game-exit-sample",
                "Exit sample",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.clear_post_game(cx));
                }),
            )
        } else {
            shadcn::button_sm(
                "post-game-open-profile",
                "Open profile",
                ButtonVariant::Primary,
                cx.listener(move |this, _, _, cx| {
                    let riot_id = riot_id.clone();
                    this.state
                        .update(cx, |state, cx| state.open_post_game_profile(&riot_id, cx));
                }),
            )
        }
    };

    let ring_el = player.map(|p| {
        let ring_color = if summary.is_remake {
            theme::muted_fg()
        } else {
            outcome_color
        };
        div()
            .w(px(76.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(score_ring(p.carry_score, 64., ring_color))
    });

    shadcn::card()
        .w_full()
        .min_w(px(0.))
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .bg(tint)
                .px(px(20.))
                .when(!narrow, |row| {
                    row.min_h(px(88.)).py(px(12.)).flex().items_center()
                })
                .when(narrow, |row| {
                    row.py(px(14.)).flex().flex_wrap().items_center().gap(px(16.))
                })
                // Zone 1: Identity
                .child(hero_identity(
                    model,
                    summary,
                    player,
                    outcome,
                    outcome_color,
                ))
                // Zone 2: LP (only for ranked non-remake)
                .when(show_lp, |row| {
                    row.when(!narrow, |r| r.child(hero_divider()))
                        .child(lp_zone(model, summary))
                })
                // Zone 3: Score ring
                .when_some(ring_el, |row, ring| {
                    row.when(!narrow, |r| r.child(hero_divider())).child(ring)
                })
                // Zone 4: Stats + action button
                .when(!narrow, |r| r.child(hero_divider()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .when_some(player, |row, p| {
                            row.child(stat_strip(p, summary.duration_secs))
                        })
                        .child(action_btn),
                ),
        )
        .into_any_element()
}

fn hero_divider() -> AnyElement {
    div()
        .mx(px(14.))
        .w(px(1.))
        .h(px(48.))
        .bg(theme::border_subtle())
        .flex_shrink_0()
        .into_any_element()
}

fn hero_identity(
    model: &PostGameModel,
    summary: &PostGameSummary,
    player: Option<&PostGamePlayer>,
    outcome: &'static str,
    outcome_color: gpui::Rgba,
) -> AnyElement {
    let champion = player
        .map(|p| p.champion_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Champion".to_string());
    let champion_id = player.map(|p| p.champion_id).unwrap_or(0);
    let level = player.map(|p| p.level).unwrap_or(0);
    let badge = player.and_then(|p| p.badge);

    div()
        .w(px(230.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .relative()
                .w(px(52.))
                .h(px(52.))
                .flex_shrink_0()
                .child(
                    div()
                        .size_full()
                        .rounded(px(999.))
                        .overflow_hidden()
                        .border(px(2.))
                        .border_color(outcome_color)
                        .bg(theme::muted_bg())
                        .when_some(model.champion(champion_id), |box_el, path| {
                            box_el.child(
                                img(path.clone()).size_full().object_fit(ObjectFit::Cover),
                            )
                        }),
                )
                .when(level > 0, |wrap| {
                    wrap.child(
                        div()
                            .absolute()
                            .right(px(-2.))
                            .bottom(px(-2.))
                            .w(px(18.))
                            .h(px(18.))
                            .rounded(px(999.))
                            .bg(theme::secondary())
                            .border_1()
                            .border_color(theme::card_bg())
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(theme::mono())
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::foreground())
                            .child(t(level.to_string())),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .min_w(px(0.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(22.))
                                .line_height(px(24.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(outcome_color)
                                .child(t(outcome)),
                        )
                        .when_some(badge, |row, b| row.child(award_pill(b)))
                        .when(model.sandbox, |row| {
                            row.child(shadcn::tag_pill("Sample", TagTone::Neutral))
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::muted_fg())
                        .truncate()
                        .child(t(format!(
                            "{champion} · {} · {}",
                            summary.queue.label(),
                            format_duration(summary.duration_secs)
                        ))),
                ),
        )
        .into_any_element()
}

fn lp_zone(model: &PostGameModel, summary: &PostGameSummary) -> AnyElement {
    if summary.lp_delta.is_none() && summary.lp_pending {
        return div()
            .w(px(148.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(shadcn::skeleton("pg-lp-skel", 88., 22., 5.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::muted_fg())
                    .child(t("Fetching LP…")),
            )
            .into_any_element();
    }

    let (text, color, trend_glyph) = match summary.lp_delta {
        Some(delta) if delta > 0 => (
            format!("+{delta} LP"),
            theme::profile_win(),
            Some(Glyph::TrendUp),
        ),
        Some(delta) if delta < 0 => (
            format!("{delta} LP"),
            theme::profile_loss(),
            Some(Glyph::TrendDown),
        ),
        _ => ("0 LP".to_string(), theme::muted_fg(), None),
    };

    div()
        .w(px(148.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(22.))
                        .line_height(px(24.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color)
                        .child(t(text)),
                )
                .when_some(trend_glyph, |row, g| row.child(glyph(g, 16., color))),
        )
        .when_some(summary.local_rank.as_ref(), |col, rank| {
            col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when_some(model.rank_icon.as_ref(), |row, path| {
                        row.child(
                            div().w(px(16.)).h(px(16.)).flex_shrink_0().child(
                                img(path.clone()).size_full().object_fit(ObjectFit::Contain),
                            ),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::muted_fg())
                            .truncate()
                            .child(t(rank.display_rank())),
                    ),
            )
        })
        .into_any_element()
}

fn stat_strip(player: &PostGamePlayer, duration_secs: u32) -> AnyElement {
    let cs_per_min = compute_cs_per_min(player.cs, duration_secs);
    let kda_ratio = compute_kda_ratio(
        player.kills as f32,
        player.deaths as f32,
        player.assists as f32,
    );
    div()
        .flex()
        .items_start()
        .flex_wrap()
        .gap(px(16.))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(stat_label("KDA"))
                .child(stat_value(format!(
                    "{} / {} / {}",
                    player.kills, player.deaths, player.assists
                )))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .whitespace_nowrap()
                        .child(t(format!("{kda_ratio:.2} KDA"))),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(stat_label("CS"))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.))
                        .child(stat_value(player.cs.to_string()))
                        .child(
                            div()
                                .font_family(theme::mono())
                                .text_size(px(12.))
                                .text_color(theme::muted_fg())
                                .whitespace_nowrap()
                                .child(t(format!("({cs_per_min:.1}/m)"))),
                        ),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(stat_label("DMG"))
                .child(stat_value(format_gold(player.damage_dealt))),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(stat_label("Vision"))
                .child(stat_value(player.vision_score.to_string())),
        )
        .into_any_element()
}

fn stat_label(label: &'static str) -> AnyElement {
    div()
        .text_size(px(11.))
        .text_color(theme::muted_fg())
        .child(t(label))
        .into_any_element()
}

fn stat_value(value: String) -> AnyElement {
    div()
        .font_family(theme::mono())
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::foreground())
        .whitespace_nowrap()
        .child(t(value))
        .into_any_element()
}

fn comparison(summary: &PostGameSummary, content_w: f32) -> AnyElement {
    let order = &summary.teams[0];
    let chaos = &summary.teams[1];
    let narrow = content_w < 900.0;

    let metrics_grid = div()
        .flex_1()
        .min_w(px(300.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(16.))
                .child(compare_cell("KILLS", order.kills, chaos.kills, false))
                .child(compare_cell("GOLD", order.gold, chaos.gold, true)),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(16.))
                .child(compare_cell(
                    "DAMAGE",
                    order.damage_dealt,
                    chaos.damage_dealt,
                    true,
                ))
                .child(compare_cell(
                    "VISION",
                    order.vision_score,
                    chaos.vision_score,
                    false,
                )),
        );

    let objectives = objectives_row(order, chaos);

    let card = shadcn::card()
        .w_full()
        .min_w(px(0.))
        .min_h(px(104.))
        .p(px(16.));
    if !narrow {
        card.flex()
            .items_center()
            .gap(px(24.))
            .child(metrics_grid)
            .child(
                div()
                    .w(px(1.))
                    .h(px(64.))
                    .bg(theme::border_subtle())
                    .flex_shrink_0(),
            )
            .child(objectives)
            .into_any_element()
    } else {
        card.flex()
            .flex_col()
            .gap(px(16.))
            .child(metrics_grid)
            .child(shadcn::separator())
            .child(objectives)
            .into_any_element()
    }
}

fn compare_cell(label: &'static str, order: u32, chaos: u32, compact: bool) -> AnyElement {
    let total = order.saturating_add(chaos);
    let share = if total == 0 {
        0.5
    } else {
        order as f32 / total as f32
    };
    let left_txt = if compact {
        format_gold(order)
    } else {
        order.to_string()
    };
    let right_txt = if compact {
        format_gold(chaos)
    } else {
        chaos.to_string()
    };

    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::subtle_fg())
                .child(t(label)),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(left_txt)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(40.))
                        .mx(px(10.))
                        .child(win_probability_track_h(share, 6.0)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(right_txt)),
                ),
        )
        .into_any_element()
}

fn objectives_row(order: &PostGameTeam, chaos: &PostGameTeam) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(260.))
        .flex()
        .items_center()
        .justify_between()
        .child(objective_cell(
            Glyph::Castle,
            Objective::Turret,
            order.objectives.turrets,
            chaos.objectives.turrets,
        ))
        .child(objective_cell(
            Glyph::Flame,
            Objective::Dragon,
            order.objectives.dragons,
            chaos.objectives.dragons,
        ))
        .child(objective_cell(
            Glyph::Crown,
            Objective::Baron,
            order.objectives.barons,
            chaos.objectives.barons,
        ))
        .child(objective_cell(
            Glyph::Eye,
            Objective::Herald,
            order.objectives.heralds,
            chaos.objectives.heralds,
        ))
        .child(objective_cell(
            Glyph::Gem,
            Objective::Inhibitor,
            order.objectives.inhibitors,
            chaos.objectives.inhibitors,
        ))
        .into_any_element()
}

fn objective_cell(g: Glyph, objective: Objective, order: u32, chaos: u32) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(glyph(g, 20., theme::objective_ink(objective)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .font_family(theme::mono())
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    div()
                        .text_color(theme::blue_order())
                        .child(t(order.to_string())),
                )
                .child(div().text_color(theme::subtle_fg()).child(t("-")))
                .child(
                    div()
                        .text_color(theme::red_chaos())
                        .child(t(chaos.to_string())),
                ),
        )
        .into_any_element()
}

fn scoreboard(
    model: &PostGameModel,
    summary: &PostGameSummary,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let max_damage = summary
        .teams
        .iter()
        .flat_map(|team| team.players.iter())
        .map(|player| player.damage_dealt)
        .max()
        .unwrap_or(1)
        .max(1);

    let local_team_idx = summary
        .teams
        .iter()
        .position(|team| team.players.iter().any(|p| p.is_local))
        .unwrap_or(0);
    let team_order = if local_team_idx == 1 { [1, 0] } else { [0, 1] };

    let mut rows = Vec::with_capacity(14);
    rows.push(table_head());

    for (t_pos, team_index) in team_order.into_iter().enumerate() {
        let team = &summary.teams[team_index];
        rows.push(team_band(team_index == 0, team.win, summary.is_remake));
        let count = team.players.len();
        for (idx, player) in team.players.iter().enumerate() {
            let is_last = t_pos == 1 && idx + 1 == count;
            rows.push(player_row(
                model,
                summary,
                team_index,
                idx,
                player,
                max_damage,
                is_last,
                cx,
            ));
        }
    }

    shadcn::card()
        .w_full()
        .min_w(px(0.))
        .overflow_hidden()
        .child(
            div()
                .id("post-game-scoreboard-scroll")
                .w_full()
                .overflow_x_scroll()
                .child(
                    div()
                        .w_full()
                        .min_w(px(940.))
                        .flex()
                        .flex_col()
                        .children(rows),
                ),
        )
        .into_any_element()
}

fn table_head() -> AnyElement {
    div()
        .w_full()
        .h(px(36.))
        .px(px(16.))
        .bg(theme::with_alpha(theme::palette().secondary, 0.55))
        .border_b_1()
        .border_color(theme::border_subtle())
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::muted_fg())
        .child(div().flex_1().min_w(px(160.)).child(t("Player")))
        .child(head_cell("Level", SB_COLS.level))
        .child(head_cell("KDA", SB_COLS.kda))
        .child(head_cell("CS", SB_COLS.cs))
        .child(head_cell("Damage", SB_COLS.damage))
        .child(head_cell("Vision", SB_COLS.vision))
        .child(head_cell("Gold", SB_COLS.gold))
        .child(head_cell("Items", SB_COLS.items))
        .child(head_cell("Score", SB_COLS.score))
        .into_any_element()
}

fn head_cell(label: &'static str, width: f32) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .child(t(label))
        .into_any_element()
}

fn team_band(order: bool, win: bool, remake: bool) -> AnyElement {
    let side = if order { "Order" } else { "Chaos" };
    let result = if remake {
        "Remake"
    } else if win {
        "Victory"
    } else {
        "Defeat"
    };
    let dot_col = if order {
        theme::blue_order()
    } else {
        theme::red_chaos()
    };
    let text_col = if remake {
        theme::muted_fg()
    } else {
        theme::outcome_ink(win, false)
    };

    div()
        .w_full()
        .h(px(32.))
        .px(px(16.))
        .bg(theme::with_alpha(theme::palette().background, 0.35))
        .border_b_1()
        .border_color(theme::border_subtle())
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .w(px(7.))
                .h(px(7.))
                .rounded(px(999.))
                .bg(dot_col)
                .flex_shrink_0(),
        )
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(text_col)
                .child(t(format!("{side} · {result}"))),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn player_row(
    model: &PostGameModel,
    summary: &PostGameSummary,
    team_index: usize,
    index: usize,
    player: &PostGamePlayer,
    max_damage: u32,
    last: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let local = player.is_local;
    let name = if !player.summoner_name.is_empty() {
        player.summoner_name.clone()
    } else if !player.riot_id.is_empty() {
        player.riot_id.clone()
    } else {
        player.champion_name.clone()
    };
    let riot_id = player.riot_id.clone();
    let cs_per_min = compute_cs_per_min(player.cs, summary.duration_secs);
    let damage_frac = (player.damage_dealt as f32 / max_damage as f32).clamp(0.0, 1.0);
    let team_ink = if team_index == 0 {
        theme::blue_order()
    } else {
        theme::red_chaos()
    };
    let hover_bg = theme::with_alpha(theme::palette().accent, 0.55);

    div()
        .relative()
        .w_full()
        .h(px(40.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(8.))
        .when(!last, |row| {
            row.border_b_1().border_color(theme::border_subtle())
        })
        .when(local, |row| {
            row.bg(theme::with_alpha(theme::palette().primary, 0.10))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.))
                        .bg(theme::primary()),
                )
        })
        .hover(move |style| style.bg(hover_bg))
        // Player
        .child(
            div()
                .flex_1()
                .min_w(px(160.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(portrait(model.champion(player.champion_id), 24., 999.))
                .child(
                    div()
                        .id(("post-game-player", team_index * 8 + index))
                        .min_w(px(0.))
                        .flex_1()
                        .overflow_hidden()
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.underline())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let riot_id = riot_id.clone();
                            this.state
                                .update(cx, |state, cx| state.open_post_game_profile(&riot_id, cx));
                        }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .truncate()
                                .child(t(name)),
                        ),
                ),
        )
        // Level
        .child(
            div()
                .w(px(SB_COLS.level))
                .flex_shrink_0()
                .font_family(theme::mono())
                .text_size(px(12.))
                .text_color(theme::muted_fg())
                .child(t(player.level.to_string())),
        )
        // KDA
        .child(
            div()
                .w(px(SB_COLS.kda))
                .flex_shrink_0()
                .font_family(theme::mono())
                .text_size(px(12.))
                .text_color(theme::foreground())
                .child(t(format!(
                    "{} / {} / {}",
                    player.kills, player.deaths, player.assists
                ))),
        )
        // CS
        .child(
            div()
                .w(px(SB_COLS.cs))
                .flex_shrink_0()
                .flex()
                .items_baseline()
                .gap(px(4.))
                .font_family(theme::mono())
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::foreground())
                        .child(t(player.cs.to_string())),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(format!("({cs_per_min:.1}/m)"))),
                ),
        )
        // Damage + micro_bar
        .child(
            div()
                .w(px(SB_COLS.damage))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(format_gold(player.damage_dealt))),
                )
                .child(shadcn::micro_bar(damage_frac, team_ink, 96.)),
        )
        // Vision
        .child(
            div()
                .w(px(SB_COLS.vision))
                .flex_shrink_0()
                .font_family(theme::mono())
                .text_size(px(12.))
                .text_color(theme::foreground())
                .child(t(player.vision_score.to_string())),
        )
        // Gold
        .child(
            div()
                .w(px(SB_COLS.gold))
                .flex_shrink_0()
                .font_family(theme::mono())
                .text_size(px(12.))
                .text_color(theme::foreground())
                .child(t(format_gold(player.gold))),
        )
        // Items (6 + 6px gap + trinket at 22px)
        .child(item_row(model, player))
        // Score + badge
        .child(
            div()
                .w(px(SB_COLS.score))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(player.carry_score.to_string())),
                )
                .when_some(player.badge, |row, badge| row.child(award_pill(badge))),
        )
        .into_any_element()
}

fn item_row(model: &PostGameModel, player: &PostGamePlayer) -> AnyElement {
    div()
        .w(px(SB_COLS.items))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(3.))
        .children(player.items.iter().copied().map(|id| item_slot(model, id)))
        .child(div().w(px(3.)).flex_shrink_0())
        .child(item_slot(model, player.trinket))
        .into_any_element()
}

fn item_slot(model: &PostGameModel, id: u32) -> AnyElement {
    let path = (id > 0).then(|| model.item(id)).flatten();
    div()
        .w(px(22.))
        .h(px(22.))
        .rounded(px(5.))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::muted_bg())
        .when_some(path, |slot, path| {
            slot.border_1()
                .border_color(theme::image_outline())
                .child(img(path.clone()).size_full().object_fit(ObjectFit::Cover))
        })
        .into_any_element()
}

fn award_pill(badge: PostGameBadge) -> AnyElement {
    let tone = match badge {
        PostGameBadge::Mvp => TagTone::Gold,
        PostGameBadge::Ace => TagTone::Primary,
    };
    shadcn::tag_pill(badge.label(), tone)
}

fn portrait(path: Option<&PathBuf>, size: f32, radius: f32) -> AnyElement {
    let mut tile = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::muted_bg())
        .border_1()
        .border_color(theme::image_outline());
    if let Some(path) = path {
        tile = tile.child(img(path.clone()).size_full().object_fit(ObjectFit::Cover));
    }
    tile.into_any_element()
}
