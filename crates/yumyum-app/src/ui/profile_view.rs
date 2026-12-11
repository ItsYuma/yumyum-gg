use gpui::{AnyElement, Context, div, prelude::*, px};
use yumyum_core::{
    ChampionPoolEntry, LpSnapshot, MatchSummary, PlayerProfile, QueueType, RankedEntry,
    compute_kda_ratio, compute_lp_delta, format_kda,
};

use crate::state::{AppState, AppTab};
use crate::theme;
use crate::ui::format::{format_duration, format_one_decimal, format_percent, format_signed};
use crate::ui::main_window::MainWindowView;
use crate::ui::widgets::{card, muted, section_label, sentiment_color, t};

pub fn profile_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let state = view.state.clone();
    let model = {
        let app = view.state.read(cx);
        ProfileModel::capture(app)
    };

    let body = match model.profile {
        Some(profile) => loaded_profile(&profile, &model.history, state.clone(), cx),
        None => empty_profile(&model, cx),
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .gap(px(12.))
        .child(body)
        .into_any_element()
}

struct ProfileModel {
    loading: bool,
    error: Option<String>,
    profile: Option<PlayerProfile>,
    history: Vec<LpSnapshot>,
}

impl ProfileModel {
    fn capture(state: &AppState) -> Self {
        Self {
            loading: state.profile_loading,
            error: state.profile_error.clone(),
            profile: state.current_profile.clone(),
            history: state.lp_history.clone(),
        }
    }
}

fn empty_profile(model: &ProfileModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("PLAYER PROFILE"))
        .child(t("Search a Riot ID"))
        .child(muted(
            "Use Name#TAG in the top bar. Results are cached in SQLite per game, so League and TFT stay separate.",
        ))
        .when(model.loading, |this| this.child(muted("Looking up summoner...")))
        .when(model.error.is_some(), |this| {
            this.child(
                div()
                    .text_sm()
                    .text_color(theme::red_chaos())
                    .child(t(model.error.clone().unwrap_or_default())),
            )
        })
        .child(refresh_row(cx, false))
        .into_any_element()
}

fn loaded_profile(
    profile: &PlayerProfile,
    history: &[LpSnapshot],
    state: gpui::Entity<AppState>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let solo = profile
        .ranks
        .iter()
        .find(|rank| rank.queue == QueueType::RankedSolo);
    let flex = profile
        .ranks
        .iter()
        .find(|rank| rank.queue == QueueType::RankedFlex);
    let other: Vec<&RankedEntry> = profile
        .ranks
        .iter()
        .filter(|rank| !matches!(rank.queue, QueueType::RankedSolo | QueueType::RankedFlex))
        .collect();

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .gap(px(12.))
        .child(hero(profile, cx))
        .child(
            div()
                .flex()
                .gap(px(12.))
                .child(rank_card("Solo / Duo", solo, history))
                .child(rank_card("Flex", flex, history))
                .children(
                    other
                        .into_iter()
                        .map(|rank| rank_card(rank.queue.label(), Some(rank), history)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .gap(px(12.))
                .child(champion_pool(&profile.champion_pool))
                .child(match_history(&profile.recent_matches, state, cx)),
        )
        .into_any_element()
}

fn hero(profile: &PlayerProfile, cx: &mut Context<MainWindowView>) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xl()
                                .font_weight(gpui::FontWeight::BOLD)
                                .child(t(profile.riot_id.display())),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme::text_muted())
                                .child(t(format!(
                                    "{}  ·  Level {}  ·  {}",
                                    profile.riot_id.region.short_label(),
                                    profile.summoner_level,
                                    profile.source_label
                                ))),
                        ),
                )
                .child(refresh_row(cx, true)),
        )
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .children(profile.tags.iter().map(|tag| {
                    div()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(999.))
                        .bg(theme::elevated())
                        .text_xs()
                        .text_color(sentiment_color(&tag.sentiment))
                        .child(t(tag.label.clone()))
                })),
        )
        .into_any_element()
}

fn refresh_row(cx: &mut Context<MainWindowView>, labeled: bool) -> AnyElement {
    div()
        .id("refresh-profile")
        .px(px(10.))
        .h(px(28.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .bg(theme::elevated())
        .cursor(gpui::CursorStyle::PointingHand)
        .text_xs()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.set_tab(AppTab::Profile, cx);
                state.refresh_profile(cx);
            });
        }))
        .child(t(if labeled {
            "Refresh"
        } else {
            "Refresh profile"
        }))
        .into_any_element()
}

fn rank_card(title: &str, rank: Option<&RankedEntry>, history: &[LpSnapshot]) -> AnyElement {
    let delta = rank.and_then(|rank| lp_delta(history, rank.queue));
    card()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w(px(220.))
        .child(section_label(title))
        .child(match rank {
            Some(rank) => div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t(rank.display_rank())),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::text_muted())
                        .child(t(format!("{}W {}L", rank.wins, rank.losses))),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::winrate_color(rank.win_rate()))
                        .child(t(format_percent(rank.win_rate()))),
                ),
            None => div()
                .text_sm()
                .text_color(theme::text_muted())
                .child(t("Unranked")),
        })
        .when(delta.is_some(), |this| {
            let delta = delta.unwrap_or(0);
            this.child(
                div()
                    .text_xs()
                    .text_color(theme::signed_delta_color(delta))
                    .child(t(format!("LP {}", format_signed(delta)))),
            )
        })
        .into_any_element()
}

fn lp_delta(history: &[LpSnapshot], queue: QueueType) -> Option<i32> {
    let rows: Vec<&LpSnapshot> = history
        .iter()
        .filter(|row| row.queue_id == queue.queue_id())
        .collect();
    let (curr, prev) = rows.first().zip(rows.get(1))?;
    let won = curr.wins > prev.wins;
    Some(compute_lp_delta(prev, curr, won))
}

fn champion_pool(pool: &[ChampionPoolEntry]) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(280.))
        .min_h(px(0.))
        .gap(px(8.))
        .child(section_label("CHAMPION POOL"))
        .child(
            div()
                .flex()
                .text_xs()
                .text_color(theme::text_muted())
                .child(div().flex_1().child(t("Champion")))
                .child(div().w(px(48.)).child(t("Games")))
                .child(div().w(px(52.)).child(t("WR")))
                .child(div().w(px(52.)).child(t("KDA"))),
        )
        .child(
            div()
                .id("champion-pool-scroll")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(pool.iter().take(20).map(pool_row))
                .when(pool.is_empty(), |this| {
                    this.child(muted("No champion pool yet."))
                }),
        )
        .into_any_element()
}

fn pool_row(entry: &ChampionPoolEntry) -> AnyElement {
    div()
        .flex()
        .items_center()
        .text_sm()
        .child(div().flex_1().child(t(entry.champion_name.clone())))
        .child(div().w(px(48.)).child(t(entry.games.to_string())))
        .child(
            div()
                .w(px(52.))
                .text_color(theme::winrate_color(entry.win_rate()))
                .child(t(format_percent(entry.win_rate()))),
        )
        .child(
            div()
                .w(px(52.))
                .text_color(theme::kda_color(entry.kda()))
                .child(t(format_one_decimal(entry.kda()))),
        )
        .into_any_element()
}

fn match_history(
    matches: &[MatchSummary],
    state: gpui::Entity<AppState>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let item_lines: Vec<String> = {
        let app = state.read(cx);
        matches
            .iter()
            .map(|summary| {
                let names: Vec<String> = summary
                    .items
                    .iter()
                    .copied()
                    .filter(|id| *id != 0)
                    .take(7)
                    .map(|id| app.item_label(id))
                    .collect();
                if names.is_empty() {
                    "—".into()
                } else {
                    names.join(" · ")
                }
            })
            .collect()
    };
    card()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(420.))
        .min_h(px(0.))
        .gap(px(8.))
        .child(section_label("MATCH HISTORY"))
        .child(
            div()
                .id("match-history")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(
                    matches
                        .iter()
                        .zip(item_lines.iter())
                        .map(|(summary, items)| match_row(summary, items)),
                )
                .when(matches.is_empty(), |this| {
                    this.child(muted("No recent matches in this profile."))
                }),
        )
        .into_any_element()
}

fn match_row(summary: &MatchSummary, items: &str) -> AnyElement {
    let ratio = compute_kda_ratio(
        summary.kills as f32,
        summary.deaths as f32,
        summary.assists as f32,
    );
    let stripe = if summary.is_remake {
        theme::amber_warn()
    } else if summary.win {
        theme::green_win()
    } else {
        theme::red_chaos()
    };
    let result = if summary.is_remake {
        "Remake"
    } else if summary.win {
        "Win"
    } else {
        "Loss"
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(8.))
        .bg(theme::canvas())
        .child(div().w(px(4.)).h(px(36.)).rounded(px(999.)).bg(stripe))
        .child(
            div()
                .w(px(64.))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(stripe)
                .child(t(result)),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(t(format!(
                    "{}  ·  {}",
                    summary.champion_name,
                    summary.role.short_label()
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(t(format!(
                            "{}  ·  {}  ·  VS {}  ·  KP {}",
                            summary.queue.label(),
                            format_duration(summary.duration_secs),
                            summary.vision_score,
                            format_percent(summary.kill_participation)
                        ))),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .child(t(format!(
                    "{} / {} / {}",
                    summary.kills, summary.deaths, summary.assists
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::kda_color(ratio))
                        .child(t(format_kda(
                            summary.kills,
                            summary.deaths,
                            summary.assists,
                        ))),
                ),
        )
        .child(
            div()
                .w(px(88.))
                .text_xs()
                .text_color(theme::text_muted())
                .child(t(format!(
                    "{} CS  ·  {}/m",
                    summary.cs + summary.jungle_cs,
                    format_one_decimal(summary.cs_per_min())
                ))),
        )
        .child(
            div()
                .w(px(48.))
                .text_xs()
                .text_color(theme::signed_delta_color(summary.lp_delta.unwrap_or(0)))
                .child(t(summary
                    .lp_delta
                    .map(format_signed)
                    .unwrap_or_else(|| "—".into()))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(t(items.to_string())),
        )
        .into_any_element()
}
