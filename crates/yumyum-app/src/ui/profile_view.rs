use gpui::{AnyElement, Context, div, prelude::*, px};
use yumyum_core::{
    ChampionPoolEntry, LpSnapshot, MatchSummary, PlayerProfile, QueueType, RankedEntry,
    TagSentiment, ThemeId, compute_kda_ratio, compute_lp_delta, format_kda,
};

use crate::state::{AppState, AppTab, ProfileQueueFilter};
use crate::theme;
use crate::ui::format::{format_duration, format_one_decimal, format_percent, format_signed};
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::widgets::t;

pub fn profile_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let state = view.state.clone();
    let model = {
        let app = view.state.read(cx);
        ProfileModel::capture(app)
    };

    let body = match model.profile {
        Some(ref profile) => loaded_profile(
            profile,
            &model.history,
            model.queue_filter,
            model.loading,
            state,
            cx,
        ),
        None => empty_profile(&model, cx),
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .gap(px(12.))
        .child(theme_bar(model.theme, cx))
        .child(body)
        .into_any_element()
}

struct ProfileModel {
    theme: ThemeId,
    queue_filter: ProfileQueueFilter,
    loading: bool,
    error: Option<String>,
    profile: Option<PlayerProfile>,
    history: Vec<LpSnapshot>,
}

impl ProfileModel {
    fn capture(state: &AppState) -> Self {
        Self {
            theme: state.config.theme,
            queue_filter: state.profile_queue_filter,
            loading: state.profile_loading,
            error: state.profile_error.clone(),
            profile: state.current_profile.clone(),
            history: state.lp_history.clone(),
        }
    }
}

fn theme_bar(active: ThemeId, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .px(px(14.))
        .py(px(10.))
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
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t("Theme")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t("shadcn/ui semantic tokens · 5 palettes")),
                ),
        )
        .child(shadcn::theme_switcher("profile-theme", active, cx))
        .into_any_element()
}

fn empty_profile(model: &ProfileModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .child(
            shadcn::card_header()
                .child(shadcn::card_title("Summoner Profile"))
                .child(shadcn::card_description(
                    "Search Name#TAG in the top bar or load a demo snapshot to preview your shadcn/ui profile cards.",
                )),
        )
        .child(
            shadcn::card_content()
                .when(model.loading, |this| {
                    this.child(shadcn::alert(
                        "Fetching summoner",
                        "Resolving Riot ID, ranked tiers, champion pool, and recent matches...",
                        false,
                    ))
                })
                .when_some(model.error.clone(), |this, err| {
                    this.child(shadcn::alert("Lookup failed", err, true))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(shadcn::button(
                            "demo-profile",
                            "Load Demo Profile",
                            ButtonVariant::Primary,
                            cx.listener(|this, _, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.load_sample_profile(cx));
                            }),
                        ))
                        .child(shadcn::button(
                            "refresh-empty",
                            "Refresh",
                            ButtonVariant::Outline,
                            cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |state, cx| {
                                    state.set_tab(AppTab::Profile, cx);
                                    state.refresh_profile(cx);
                                });
                            }),
                        )),
                ),
        )
        .into_any_element()
}

fn loaded_profile(
    profile: &PlayerProfile,
    history: &[LpSnapshot],
    queue_filter: ProfileQueueFilter,
    loading: bool,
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
        .child(hero(profile, loading, cx))
        .child(
            div()
                .flex()
                .gap(px(12.))
                .child(rank_card("Ranked Solo / Duo", solo, history))
                .child(rank_card("Ranked Flex", flex, history))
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
                .child(match_history(
                    &profile.recent_matches,
                    queue_filter,
                    state,
                    cx,
                )),
        )
        .into_any_element()
}

fn hero(profile: &PlayerProfile, loading: bool, cx: &mut Context<MainWindowView>) -> AnyElement {
    let initials = summoner_initials(&profile.riot_id.game_name);
    shadcn::card()
        .child(
            div()
                .p(px(16.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .child(shadcn::avatar(initials, profile.summoner_level))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .text_xl()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::foreground())
                                                .child(t(profile.riot_id.display())),
                                        )
                                        .child(shadcn::badge(
                                            profile.riot_id.region.short_label(),
                                            BadgeVariant::Outline,
                                        ))
                                        .child(shadcn::badge(
                                            profile.source_label.clone(),
                                            BadgeVariant::Secondary,
                                        )),
                                )
                                .child(shadcn::card_description(format!(
                                    "Level {} · {} recent matches · {} champions",
                                    profile.summoner_level,
                                    profile.recent_matches.len(),
                                    profile.champion_pool.len(),
                                ))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(shadcn::button(
                            "refresh-profile",
                            if loading { "Updating..." } else { "Update" },
                            ButtonVariant::Primary,
                            cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |state, cx| {
                                    state.set_tab(AppTab::Profile, cx);
                                    state.refresh_profile(cx);
                                });
                            }),
                        ))
                        .child(shadcn::button(
                            "profile-to-builds",
                            "Builds",
                            ButtonVariant::Outline,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.set_tab(AppTab::Builds, cx));
                            }),
                        )),
                ),
        )
        .when(!profile.tags.is_empty(), |card| {
            card.child(shadcn::separator()).child(
                div()
                    .px(px(16.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .children(profile.tags.iter().map(|tag| {
                        let variant = match tag.sentiment {
                            TagSentiment::Positive => BadgeVariant::Positive,
                            TagSentiment::Warning => BadgeVariant::Warning,
                            TagSentiment::Neutral => BadgeVariant::Secondary,
                        };
                        shadcn::badge(tag.label.clone(), variant)
                    })),
            )
        })
        .into_any_element()
}

fn rank_card(title: &str, rank: Option<&RankedEntry>, history: &[LpSnapshot]) -> AnyElement {
    let delta = rank.and_then(|rank| lp_delta(history, rank.queue));
    shadcn::card()
        .flex_1()
        .min_w(px(230.))
        .child(
            shadcn::card_header()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(shadcn::card_description(title.to_string()))
                        .when_some(delta, |row, lp| {
                            let variant = if lp > 0 {
                                BadgeVariant::Positive
                            } else if lp < 0 {
                                BadgeVariant::Destructive
                            } else {
                                BadgeVariant::Secondary
                            };
                            row.child(shadcn::badge(format!("{} LP", format_signed(lp)), variant))
                        }),
                )
                .child(shadcn::card_title(match rank {
                    Some(rank) => rank.display_rank(),
                    None => "Unranked".to_string(),
                })),
        )
        .child(
            shadcn::card_content().child(match rank {
                Some(rank) => {
                    let wr = rank.win_rate();
                    let lp_pct = (rank.lp.clamp(0, 100)) as f32;
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .justify_between()
                                        .text_xs()
                                        .child(
                                            div()
                                                .text_color(theme::muted_fg())
                                                .child(t("LP Progress")),
                                        )
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(theme::foreground())
                                                .child(t(format!("{} / 100", rank.lp.max(0)))),
                                        ),
                                )
                                .child(shadcn::progress_bar(lp_pct, theme::primary())),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .justify_between()
                                        .text_xs()
                                        .child(
                                            div().text_color(theme::muted_fg()).child(t(format!(
                                                "{}W {}L",
                                                rank.wins, rank.losses
                                            ))),
                                        )
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(theme::winrate_color(wr))
                                                .child(t(format!("{} WR", format_percent(wr)))),
                                        ),
                                )
                                .child(shadcn::progress_bar(wr, theme::winrate_color(wr))),
                        )
                        .into_any_element()
                }
                None => div()
                    .text_xs()
                    .text_color(theme::muted_fg())
                    .child(t("Play placements to unlock rank tracking."))
                    .into_any_element(),
            }),
        )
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
    shadcn::card()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(300.))
        .min_h(px(0.))
        .child(
            shadcn::card_header()
                .child(shadcn::card_title("Champion Pool"))
                .child(shadcn::card_description(
                    "Most played champions this season",
                )),
        )
        .child(shadcn::separator())
        .child(
            div()
                .px(px(16.))
                .py(px(8.))
                .flex()
                .items_center()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::muted_fg())
                .child(div().flex_1().child(t("Champion")))
                .child(div().w(px(58.)).child(t("Games")))
                .child(div().w(px(96.)).child(t("Win Rate")))
                .child(div().w(px(60.)).flex().justify_end().child(t("KDA"))),
        )
        .child(shadcn::separator())
        .child(
            div()
                .id("champion-pool-scroll")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(pool.iter().take(20).map(pool_row))
                .when(pool.is_empty(), |this| {
                    this.p(px(8.)).child(shadcn::alert(
                        "No champion stats",
                        "Search a player with ranked or normal games to populate their pool.",
                        false,
                    ))
                }),
        )
        .into_any_element()
}

fn pool_row(entry: &ChampionPoolEntry) -> AnyElement {
    let wr = entry.win_rate();
    let kda = entry.kda();
    let kda_variant = if kda >= 5.0 {
        BadgeVariant::Default
    } else if kda >= 3.0 {
        BadgeVariant::Positive
    } else if kda >= 2.0 {
        BadgeVariant::Secondary
    } else {
        BadgeVariant::Destructive
    };

    div()
        .px(px(8.))
        .py(px(7.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::with_alpha(theme::palette().border, 0.0))
        .hover(|style| style.bg(theme::accent()).border_color(theme::border()))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_sm()
        .child(
            div()
                .flex_1()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::foreground())
                .child(t(entry.champion_name.clone())),
        )
        .child(div().w(px(58.)).flex().child(shadcn::badge(
            format!("{}g", entry.games),
            BadgeVariant::Secondary,
        )))
        .child(
            div()
                .w(px(96.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::winrate_color(wr))
                        .child(t(format_percent(wr))),
                )
                .child(shadcn::progress_bar(wr, theme::winrate_color(wr))),
        )
        .child(
            div()
                .w(px(60.))
                .flex()
                .justify_end()
                .child(shadcn::badge(format_one_decimal(kda), kda_variant)),
        )
        .into_any_element()
}

fn match_history(
    matches: &[MatchSummary],
    queue_filter: ProfileQueueFilter,
    state: gpui::Entity<AppState>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let filtered: Vec<&MatchSummary> = matches
        .iter()
        .filter(|summary| queue_filter.matches(summary.queue))
        .collect();

    let item_lists: Vec<Vec<String>> = {
        let app = state.read(cx);
        filtered
            .iter()
            .map(|summary| {
                summary
                    .items
                    .iter()
                    .copied()
                    .filter(|id| *id != 0)
                    .take(4)
                    .map(|id| app.item_label(id))
                    .collect()
            })
            .collect()
    };

    let mut tabs = shadcn::tabs_list();
    for (idx, filter) in ProfileQueueFilter::ALL.iter().copied().enumerate() {
        tabs = tabs.child(shadcn::tabs_trigger(
            ("profile-queue-tab", idx),
            filter.label(),
            filter == queue_filter,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_profile_queue_filter(filter, cx));
            }),
        ));
    }

    shadcn::card()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(450.))
        .min_h(px(0.))
        .child(
            div()
                .p(px(16.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(shadcn::card_title("Match History"))
                        .child(shadcn::card_description(format!(
                            "Showing {} of {} games",
                            filtered.len(),
                            matches.len()
                        ))),
                )
                .child(tabs),
        )
        .child(shadcn::separator())
        .child(
            div()
                .id("match-history")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(
                    filtered
                        .iter()
                        .zip(item_lists.iter())
                        .map(|(summary, items)| match_row(summary, items)),
                )
                .when(filtered.is_empty(), |this| {
                    this.child(shadcn::alert(
                        "No matches in this queue",
                        "Switch queue tabs above or refresh the profile to load more matches.",
                        false,
                    ))
                }),
        )
        .into_any_element()
}

fn match_row(summary: &MatchSummary, items: &[String]) -> AnyElement {
    let ratio = compute_kda_ratio(
        summary.kills as f32,
        summary.deaths as f32,
        summary.assists as f32,
    );
    let (stripe, result_label, result_variant) = if summary.is_remake {
        (theme::amber_warn(), "Remake", BadgeVariant::Warning)
    } else if summary.win {
        (theme::green_win(), "Win", BadgeVariant::Positive)
    } else {
        (theme::red_chaos(), "Loss", BadgeVariant::Destructive)
    };

    div()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(10.))
        .bg(theme::background())
        .border_1()
        .border_color(theme::border())
        .hover(|style| style.bg(theme::accent()))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(div().w(px(4.)).h(px(42.)).rounded(px(999.)).bg(stripe))
        .child(
            div()
                .w(px(74.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(shadcn::badge(result_label, result_variant))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t(format_duration(summary.duration_secs))),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(160.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t(summary.champion_name.clone())),
                        )
                        .child(shadcn::badge(
                            summary.role.short_label(),
                            BadgeVariant::Outline,
                        ))
                        .child(shadcn::badge(
                            summary.queue.label(),
                            BadgeVariant::Secondary,
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t(format!(
                            "{} CS ({}/m) · VS {} · KP {}",
                            summary.cs + summary.jungle_cs,
                            format_one_decimal(summary.cs_per_min()),
                            summary.vision_score,
                            format_percent(summary.kill_participation)
                        ))),
                ),
        )
        .child(
            div()
                .w(px(92.))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(format!(
                            "{} / {} / {}",
                            summary.kills, summary.deaths, summary.assists
                        ))),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::kda_color(ratio))
                        .child(t(format_kda(
                            summary.kills,
                            summary.deaths,
                            summary.assists,
                        ))),
                ),
        )
        .when_some(summary.lp_delta, |row, lp| {
            let variant = if lp > 0 {
                BadgeVariant::Positive
            } else if lp < 0 {
                BadgeVariant::Destructive
            } else {
                BadgeVariant::Secondary
            };
            row.child(shadcn::badge(format!("{} LP", format_signed(lp)), variant))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .flex_wrap()
                .children(
                    items
                        .iter()
                        .map(|name| shadcn::badge(name.clone(), BadgeVariant::Secondary)),
                ),
        )
        .into_any_element()
}

fn summoner_initials(name: &str) -> String {
    let chars: String = name
        .split_whitespace()
        .filter_map(|part| part.chars().next())
        .take(2)
        .collect();
    if chars.is_empty() {
        name.chars().take(2).collect::<String>().to_uppercase()
    } else {
        chars.to_uppercase()
    }
}
