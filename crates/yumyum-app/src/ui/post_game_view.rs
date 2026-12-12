//! Automatic post-game review. Opens from the League end-of-game block,
//! then fills the LP change when the ranked notification arrives.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{AnyElement, Context, ObjectFit, div, img, prelude::*, px};
use yumyum_core::{
    PostGameBadge, PostGamePlayer, PostGameSummary, PostGameTeam, compute_cs_per_min,
};

use crate::icons::{IconKey, resolve_champion_key};
use crate::state::AppState;
use crate::theme;
use crate::ui::charts::{score_ring_badge, win_probability_track};
use crate::ui::format::{format_duration, format_gold};
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::widgets::t;

pub fn post_game_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        PostGameModel::from_state(state)
    };
    div()
        .id("post-game-scroll")
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .gap(px(12.))
        .overflow_y_scroll()
        .child(match &model.summary {
            Some(summary) => hero(&model, summary, cx),
            None => empty_state(cx),
        })
        .when_some(model.summary.as_ref(), |page, summary| {
            page.child(comparison(summary))
                .child(scoreboards(&model, summary, cx))
        })
        .into_any_element()
}

struct PostGameModel {
    summary: Option<PostGameSummary>,
    sandbox: bool,
    champions: HashMap<u32, PathBuf>,
    items: HashMap<u32, PathBuf>,
    rank_icon: Option<PathBuf>,
}

impl PostGameModel {
    fn from_state(state: &AppState) -> Self {
        let Some(summary) = state.post_game.clone() else {
            return Self {
                summary: None,
                sandbox: false,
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
        .flex_1()
        .w_full()
        .min_h(px(280.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            shadcn::card()
                .w(px(460.))
                .max_w_full()
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(shadcn::card_title("No match to review"))
                .child(shadcn::card_description(
                    "After a League game this screen opens on its own, with the scoreboard and the ranked LP change.",
                ))
                .child(shadcn::button(
                    "post-game-sample",
                    "Preview Sample Post-Game",
                    ButtonVariant::Primary,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.open_post_game_sample(cx));
                    }),
                )),
        )
        .into_any_element()
}

fn hero(
    model: &PostGameModel,
    summary: &PostGameSummary,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let player = summary
        .local_player()
        .or_else(|| summary.teams[0].players.first());
    let outcome = summary.outcome_label();
    let outcome_color = if summary.is_remake {
        theme::text_muted()
    } else if summary.win {
        theme::profile_win()
    } else {
        theme::profile_loss()
    };
    shadcn::card()
        .p(px(16.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .child(hero_identity(
            model,
            summary,
            player,
            outcome,
            outcome_color,
        ))
        .when(summary.queue.is_ranked() && !summary.is_remake, |card| {
            card.child(lp_readout(model, summary))
        })
        .child(hero_score(model, summary, player, cx))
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
        .map(|player| player.champion_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Champion".to_string());
    let champion_id = player.map(|player| player.champion_id).unwrap_or(0);
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_w(px(220.))
        .flex_1()
        .child(portrait(model.champion(champion_id), 56., 8.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(22.))
                        .line_height(px(26.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(outcome_color)
                        .child(t(outcome)),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .truncate()
                        .child(t(champion)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .flex_wrap()
                        .child(shadcn::badge(
                            summary.queue.label(),
                            BadgeVariant::Secondary,
                        ))
                        .child(shadcn::badge(
                            format_duration(summary.duration_secs),
                            BadgeVariant::Outline,
                        ))
                        .when(model.sandbox, |row| {
                            row.child(shadcn::badge("Sample", BadgeVariant::Outline))
                        }),
                ),
        )
        .into_any_element()
}

fn lp_readout(model: &PostGameModel, summary: &PostGameSummary) -> AnyElement {
    let (text, color) = match summary.lp_delta {
        Some(delta) if delta > 0 => (format!("+{delta} LP"), theme::profile_win()),
        Some(delta) if delta < 0 => (format!("{delta} LP"), theme::profile_loss()),
        Some(_) => ("0 LP".to_string(), theme::text_muted()),
        None if summary.lp_pending => ("Fetching LP...".to_string(), theme::text_muted()),
        None => ("0 LP".to_string(), theme::text_muted()),
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .min_w(px(160.))
        .flex_1()
        .child(
            div()
                .text_size(px(28.))
                .line_height(px(32.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(color)
                .child(t(text)),
        )
        .when_some(summary.local_rank.as_ref(), |col, rank| {
            col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(model.rank_icon.is_some(), |row| {
                        row.child(portrait(model.rank_icon.as_ref(), 18., 4.))
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(t(rank.display_rank())),
                    ),
            )
        })
        .into_any_element()
}

fn hero_score(
    model: &PostGameModel,
    summary: &PostGameSummary,
    player: Option<&PostGamePlayer>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let sandbox = model.sandbox;
    let riot_id = summary
        .local_riot_id
        .clone()
        .or_else(|| player.map(|player| player.riot_id.clone()))
        .unwrap_or_default();
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(8.))
        .min_w(px(240.))
        .flex_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .when_some(player, |row, player| {
                    row.child(score_ring_badge(
                        player.carry_score,
                        summary.win && !summary.is_remake,
                    ))
                    .when_some(player.badge, |row, badge| row.child(award_badge(badge)))
                }),
        )
        .when_some(player, |col, player| {
            col.child(stat_strip(player, summary.duration_secs))
        })
        .child(if sandbox {
            shadcn::button(
                "post-game-exit-sample",
                "Exit sample",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.clear_post_game(cx));
                }),
            )
        } else {
            shadcn::button(
                "post-game-open-profile",
                "Open profile",
                ButtonVariant::Primary,
                cx.listener(move |this, _, _, cx| {
                    let riot_id = riot_id.clone();
                    this.state
                        .update(cx, |state, cx| state.open_post_game_profile(&riot_id, cx));
                }),
            )
        })
        .into_any_element()
}

fn stat_strip(player: &PostGamePlayer, duration_secs: u32) -> AnyElement {
    let cs_per_min = compute_cs_per_min(player.cs, duration_secs);
    div()
        .flex()
        .gap(px(14.))
        .child(stat_cell(
            "KDA",
            format!("{} / {} / {}", player.kills, player.deaths, player.assists),
        ))
        .child(stat_cell(
            "CS",
            format!("{cs} ({cs_per_min:.1}/min)", cs = player.cs),
        ))
        .child(stat_cell("Damage", format_gold(player.damage_dealt)))
        .child(stat_cell("Vision", player.vision_score.to_string()))
        .into_any_element()
}

fn stat_cell(label: &str, value: String) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .child(t(label.to_string())),
        )
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_primary())
                .child(t(value)),
        )
        .into_any_element()
}

fn comparison(summary: &PostGameSummary) -> AnyElement {
    let order = &summary.teams[0];
    let chaos = &summary.teams[1];
    shadcn::card()
        .p(px(16.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(side_label("Order", true, order.win, summary.is_remake))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(t("Team comparison")),
                )
                .child(side_label("Chaos", false, chaos.win, summary.is_remake)),
        )
        .child(compare_row("Kills", order.kills, chaos.kills, false))
        .child(compare_row("Gold", order.gold, chaos.gold, true))
        .child(compare_row(
            "Damage",
            order.damage_dealt,
            chaos.damage_dealt,
            true,
        ))
        .child(compare_row(
            "Vision",
            order.vision_score,
            chaos.vision_score,
            false,
        ))
        .child(shadcn::separator())
        .child(objectives_row(order, chaos))
        .into_any_element()
}

fn side_label(name: &'static str, order: bool, win: bool, remake: bool) -> AnyElement {
    let result = if remake {
        "Remake"
    } else if win {
        "Victory"
    } else {
        "Defeat"
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if order {
                    theme::blue_order()
                } else {
                    theme::red_chaos()
                })
                .child(t(name)),
        )
        .child(
            div()
                .text_xs()
                .text_color(if remake {
                    theme::text_muted()
                } else if win {
                    theme::profile_win()
                } else {
                    theme::profile_loss()
                })
                .child(t(result)),
        )
        .into_any_element()
}

fn compare_row(label: &str, order: u32, chaos: u32, compact: bool) -> AnyElement {
    let total = order.saturating_add(chaos);
    let share = if total == 0 {
        0.5
    } else {
        order as f32 / total as f32
    };
    let order_text = if compact {
        format_gold(order)
    } else {
        order.to_string()
    };
    let chaos_text = if compact {
        format_gold(chaos)
    } else {
        chaos.to_string()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(metric_value(order_text, theme::blue_order()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(t(label.to_string())),
                )
                .child(metric_value(chaos_text, theme::red_chaos())),
        )
        .child(win_probability_track(share))
        .into_any_element()
}

fn metric_value(text: String, color: gpui::Rgba) -> AnyElement {
    div()
        .min_w(px(48.))
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(color)
        .child(t(text))
        .into_any_element()
}

fn objectives_row(order: &PostGameTeam, chaos: &PostGameTeam) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap(px(16.))
        .child(objective_cell(
            "Turrets",
            order.objectives.turrets,
            chaos.objectives.turrets,
        ))
        .child(objective_cell(
            "Dragons",
            order.objectives.dragons,
            chaos.objectives.dragons,
        ))
        .child(objective_cell(
            "Barons",
            order.objectives.barons,
            chaos.objectives.barons,
        ))
        .child(objective_cell(
            "Heralds",
            order.objectives.heralds,
            chaos.objectives.heralds,
        ))
        .child(objective_cell(
            "Inhibitors",
            order.objectives.inhibitors,
            chaos.objectives.inhibitors,
        ))
        .into_any_element()
}

fn objective_cell(label: &str, order: u32, chaos: u32) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .child(t(label.to_string())),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(
                    div()
                        .text_color(theme::blue_order())
                        .child(t(order.to_string())),
                )
                .child(
                    div()
                        .text_color(theme::red_chaos())
                        .child(t(chaos.to_string())),
                ),
        )
        .into_any_element()
}

fn scoreboards(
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
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(team_table(model, summary, 0, max_damage, cx))
        .child(team_table(model, summary, 1, max_damage, cx))
        .into_any_element()
}

fn team_table(
    model: &PostGameModel,
    summary: &PostGameSummary,
    team_index: usize,
    max_damage: u32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let team = &summary.teams[team_index];
    let order = team_index == 0;
    shadcn::card()
        .p(px(12.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(side_label(
            if order { "Order" } else { "Chaos" },
            order,
            team.win,
            summary.is_remake,
        ))
        .child(
            div()
                .id(("post-game-team", team_index))
                .w_full()
                .overflow_x_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w(px(940.))
                        .child(table_head())
                        .children(team.players.iter().enumerate().map(|(index, player)| {
                            player_row(model, summary, team_index, index, player, max_damage, cx)
                        })),
                ),
        )
        .into_any_element()
}

fn table_head() -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(22.))
        .text_size(px(10.))
        .line_height(px(12.))
        .text_color(theme::text_muted())
        .child(head_cell("Player", 196.))
        .child(head_cell("Level", 36.))
        .child(head_cell("KDA", 84.))
        .child(head_cell("CS", 72.))
        .child(head_cell("Damage", 108.))
        .child(head_cell("Vision", 48.))
        .child(head_cell("Gold", 48.))
        .child(head_cell("Items", 176.))
        .child(head_cell("Score", 96.))
        .into_any_element()
}

fn head_cell(label: &str, width: f32) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .child(t(label.to_string()))
        .into_any_element()
}

fn player_row(
    model: &PostGameModel,
    summary: &PostGameSummary,
    team_index: usize,
    index: usize,
    player: &PostGamePlayer,
    max_damage: u32,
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
    let damage_pct = player.damage_dealt as f32 / max_damage as f32 * 100.0;
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(44.))
        .py(px(4.))
        .px(px(4.))
        .rounded(px(6.))
        .when(local, |row| row.bg(theme::elevated()))
        .child(
            div()
                .w(px(196.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w(px(0.))
                .child(portrait(model.champion(player.champion_id), 28., 4.))
                .child(
                    div()
                        .id(("post-game-player", team_index * 8 + index))
                        .min_w(px(0.))
                        .flex_1()
                        .overflow_hidden()
                        .cursor(gpui::CursorStyle::PointingHand)
                        .hover(|style| style.text_color(theme::text_primary()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let riot_id = riot_id.clone();
                            this.state
                                .update(cx, |state, cx| state.open_post_game_profile(&riot_id, cx));
                        }))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if local {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::NORMAL
                                })
                                .text_color(theme::text_primary())
                                .truncate()
                                .child(t(name)),
                        ),
                ),
        )
        .child(fixed_text(36., player.level.to_string()))
        .child(fixed_text(
            84.,
            format!("{} / {} / {}", player.kills, player.deaths, player.assists),
        ))
        .child(
            div()
                .w(px(72.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child(t(player.cs.to_string())),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .text_color(theme::text_muted())
                        .child(t(format!("{cs_per_min:.1}/min"))),
                ),
        )
        .child(
            div()
                .w(px(108.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child(t(format_gold(player.damage_dealt))),
                )
                .child(shadcn::progress_bar(
                    damage_pct,
                    if team_index == 0 {
                        theme::blue_order()
                    } else {
                        theme::red_chaos()
                    },
                )),
        )
        .child(fixed_text(48., player.vision_score.to_string()))
        .child(fixed_text(48., format_gold(player.gold)))
        .child(item_row(model, player))
        .child(
            div()
                .w(px(96.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(t(player.carry_score.to_string())),
                )
                .when_some(player.badge, |row, badge| row.child(award_badge(badge))),
        )
        .into_any_element()
}

fn fixed_text(width: f32, text: String) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .text_xs()
        .text_color(theme::text_primary())
        .child(t(text))
        .into_any_element()
}

fn item_row(model: &PostGameModel, player: &PostGamePlayer) -> AnyElement {
    div()
        .w(px(176.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(3.))
        .children(player.items.iter().copied().map(|id| item_slot(model, id)))
        .child(item_slot(model, player.trinket))
        .into_any_element()
}

fn item_slot(model: &PostGameModel, id: u32) -> AnyElement {
    portrait((id > 0).then(|| model.item(id)).flatten(), 20., 3.)
}

fn award_badge(badge: PostGameBadge) -> AnyElement {
    shadcn::badge(
        badge.label(),
        match badge {
            PostGameBadge::Mvp => BadgeVariant::Warning,
            PostGameBadge::Ace => BadgeVariant::Secondary,
        },
    )
}

fn portrait(path: Option<&PathBuf>, size: f32, radius: f32) -> AnyElement {
    let mut tile = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::canvas())
        .border_1()
        .border_color(if path.is_some() {
            theme::image_outline()
        } else {
            theme::border()
        });
    if let Some(path) = path {
        tile = tile.child(img(path.clone()).size_full().object_fit(ObjectFit::Cover));
    }
    tile.into_any_element()
}
