//! Champion tier list, with a route into the champion detail page.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, CursorStyle, FontWeight, IntoElement, ObjectFit, div, img, prelude::*, px,
};
use yumyum_core::{
    ChampionCatalog, GameflowPhase, QueueType, RankBucket, Role, TierGrade, TierListEntry,
    TierListFilter, TierListRegion, TierListSort, build_tier_list,
};

use crate::icons::{IconKey, IconStore, resolve_champion_key};
use crate::state::{AppState, BuildsFilterMenu};
use crate::theme;
use crate::ui::champion_detail_view;
use crate::ui::charts;
use crate::ui::main_window::MainWindowView;
use crate::ui::role_icon::role_filter_chip;
use crate::ui::shadcn::{self, ButtonVariant};
use crate::ui::t;

const TABLE_MIN_WIDTH: f32 = 720.0;

const RANKS: [RankBucket; 6] = [
    RankBucket::All,
    RankBucket::GoldPlus,
    RankBucket::PlatinumPlus,
    RankBucket::EmeraldPlus,
    RankBucket::DiamondPlus,
    RankBucket::MasterPlus,
];

const QUEUES: [(QueueType, &str); 3] = [
    (QueueType::RankedSolo, "Solo"),
    (QueueType::RankedFlex, "Flex"),
    (QueueType::Aram, "ARAM"),
];

pub fn builds_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let on_detail = view.state.read(cx).builds_selected_champion.is_some();
    let body = if on_detail {
        champion_detail_view::champion_detail(view, cx)
    } else {
        tier_list_page(view, cx)
    };
    div()
        .id("builds-scroll")
        .size_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .pb(px(12.))
        .overflow_y_scroll()
        .overflow_x_hidden()
        .child(body)
        .into_any_element()
}

fn tier_list_page(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        TierModel::capture(state)
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .when_some(model.banner.as_ref(), |page, banner| {
            page.child(champ_select_banner(banner, cx))
        })
        .child(page_header(&model))
        .child(command_bar(&model, view.champion_input.clone(), cx))
        .child(rankings_surface(&model, cx))
        .into_any_element()
}

struct TierModel {
    patch: String,
    loading: bool,
    error: Option<String>,
    meta_missing: bool,
    filter: TierListFilter,
    summary_champions: usize,
    has_trend: bool,
    rows: Vec<TierRow>,
    banner: Option<ChampBanner>,
    open_menu: Option<BuildsFilterMenu>,
}

struct ChampBanner {
    champion_id: Option<u32>,
    role: Role,
    champion: String,
    opponent: String,
    queue: String,
    portrait: Option<PathBuf>,
}

struct TierRow {
    rank: usize,
    champion_id: u32,
    role: Role,
    name: String,
    grade: TierGrade,
    off_meta: bool,
    win_rate: f32,
    pick_rate: f32,
    ban_rate: f32,
    #[allow(dead_code)]
    presence: f32,
    #[allow(dead_code)]
    kda: f32,
    games: u32,
    trend: Vec<f32>,
    delta: Option<f32>,
    portrait: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Rank,
    Champion,
    Tier,
    WinRate,
    PickRate,
    BanRate,
    Matches,
    Trend,
}

impl Column {
    const BASE: [Self; 7] = [
        Self::Rank,
        Self::Champion,
        Self::Tier,
        Self::WinRate,
        Self::PickRate,
        Self::BanRate,
        Self::Matches,
    ];

    const WITH_TREND: [Self; 8] = [
        Self::Rank,
        Self::Champion,
        Self::Tier,
        Self::WinRate,
        Self::PickRate,
        Self::BanRate,
        Self::Matches,
        Self::Trend,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Rank => "#",
            Self::Champion => "Champion",
            Self::Tier => "Tier",
            Self::WinRate => "Win %",
            Self::PickRate => "Pick %",
            Self::BanRate => "Ban %",
            Self::Matches => "Matches",
            Self::Trend => "Trend",
        }
    }

    const fn width(self) -> Option<f32> {
        match self {
            Self::Rank => Some(40.),
            Self::Champion => None,
            Self::Tier => Some(48.),
            Self::WinRate => Some(120.),
            Self::PickRate => Some(84.),
            Self::BanRate => Some(84.),
            Self::Matches => Some(96.),
            Self::Trend => Some(112.),
        }
    }

    const fn sort_key(self) -> Option<TierListSort> {
        match self {
            Self::Rank => None,
            Self::Champion => Some(TierListSort::Champion),
            Self::Tier => Some(TierListSort::Tier),
            Self::WinRate => Some(TierListSort::WinRate),
            Self::PickRate => Some(TierListSort::PickRate),
            Self::BanRate => Some(TierListSort::BanRate),
            Self::Matches => Some(TierListSort::Games),
            Self::Trend => Some(TierListSort::Trend),
        }
    }

    const fn align_end(self) -> bool {
        matches!(
            self,
            Self::WinRate | Self::PickRate | Self::BanRate | Self::Matches | Self::Trend
        )
    }
}

impl TierModel {
    fn capture(state: &AppState) -> Self {
        let filter = state.tier_list_filter.clone();
        let catalog = state
            .champ_catalog
            .read()
            .unwrap_or_else(|err| err.into_inner());
        let banner = capture_banner(state, &catalog);
        let patch = state
            .tier_list
            .data()
            .map(|table| table.patch.clone())
            .filter(|patch| !patch.is_empty())
            .unwrap_or_else(|| state.ddragon_patch.clone());
        let rows: Vec<TierRow> = if let Some(table) = state.tier_list.data() {
            build_tier_list(table, &state.tier_list_history, &filter)
                .iter()
                .map(|entry| row_from(entry, &catalog, &state.icons))
                .collect()
        } else {
            Vec::new()
        };
        let has_trend = rows.iter().any(|row| row.trend.len() >= 3);
        let summary_champions = rows.len();
        Self {
            patch,
            loading: state.tier_list.is_loading(),
            error: state.tier_list.error().map(str::to_string),
            meta_missing: state.tier_list.data().is_none(),
            filter,
            summary_champions,
            has_trend,
            rows,
            banner,
            open_menu: state.builds_open_menu,
        }
    }
}

fn capture_banner(state: &AppState, catalog: &ChampionCatalog) -> Option<ChampBanner> {
    if state.gameflow_phase != GameflowPhase::ChampSelect {
        return None;
    }
    let select = state.draft.live_session()?;
    let champion_id = select.local_champion_id;
    let champion = champion_id
        .map(|id| catalog.name(id).to_string())
        .unwrap_or_else(|| "No champion".to_string());
    let portrait =
        champion_id.and_then(|id| champion_paths_with(catalog, &state.icons, id, &champion).0);
    let opponent = select
        .opponent_champion_id
        .map(|id| catalog.name(id).to_string())
        .unwrap_or_else(|| "No opponent".to_string());
    Some(ChampBanner {
        champion_id,
        role: select.local_role,
        champion,
        opponent,
        queue: select.queue.label().to_string(),
        portrait,
    })
}

fn row_from(entry: &TierListEntry, catalog: &ChampionCatalog, icons: &IconStore) -> TierRow {
    let (portrait, _) =
        champion_paths_with(catalog, icons, entry.champion_id, &entry.champion_name);
    TierRow {
        rank: entry.rank_in_list,
        champion_id: entry.champion_id,
        role: entry.role,
        name: entry.champion_name.clone(),
        grade: entry.grade,
        off_meta: entry.is_off_meta,
        win_rate: entry.win_rate,
        pick_rate: entry.pick_rate,
        ban_rate: entry.ban_rate,
        presence: entry.presence,
        kda: entry.kda,
        games: entry.play,
        trend: entry
            .trend
            .iter()
            .map(|point| point.win_rate * 100.0)
            .collect(),
        delta: entry.win_rate_delta_pp,
        portrait,
    }
}

fn champ_select_banner(banner: &ChampBanner, cx: &mut Context<MainWindowView>) -> AnyElement {
    let champion_id = banner.champion_id;
    let role = banner.role;
    let line = format!(
        "Champ select · {} {} vs {} · {}",
        banner.champion,
        role_display_label(banner.role),
        banner.opponent,
        banner.queue
    );
    div()
        .w_full()
        .min_w(px(0.))
        .min_h(px(48.))
        .px(px(12.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(10.))
        .bg(theme::with_alpha(theme::palette().primary, 0.10))
        .child(framed_icon(
            banner.portrait.clone(),
            &initials(&banner.champion),
            32.,
            7.,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground())
                .child(t(line)),
        )
        .when(champion_id.is_some(), |row| {
            row.child(shadcn::button_sm(
                "open-active-build",
                "Open build",
                ButtonVariant::Primary,
                cx.listener(move |this, _, _, cx| {
                    let Some(champion_id) = champion_id else {
                        return;
                    };
                    this.state.update(cx, |state, cx| {
                        state.open_champion_detail(champion_id, role, cx);
                    });
                }),
            ))
        })
        .into_any_element()
}

fn page_header(model: &TierModel) -> AnyElement {
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if !model.patch.is_empty() && model.patch != "syncing" {
        parts.push(format!("Patch {}", model.patch));
    }
    parts.push(rank_label(model.filter.rank_bucket).to_string());
    parts.push(queue_long_label(model.filter.queue).to_string());
    parts.push(model.filter.region.short_label().to_string());
    if model.summary_champions > 0 {
        parts.push(format!("{} champions", model.summary_champions));
    }
    let subtitle = parts.join(" · ");

    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t("Tier list")),
                )
                .when(model.loading, |row| {
                    row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::muted_fg())
                            .child(t("Updating…")),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme::muted_fg())
                .child(t(subtitle)),
        )
        .into_any_element()
}

fn command_bar(
    model: &TierModel,
    search: impl IntoElement,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .id("tier-command")
                .w_full()
                .min_h(px(36.))
                .min_w(px(0.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(role_switch(model.filter.role, cx))
                .child(
                    div()
                        .w(px(180.))
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .bg(theme::card_bg())
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .child(div().flex_1().min_w(px(0.)).child(search)),
                )
                .child(div().flex_1().min_w(px(0.)))
                .child(scope_chip(&model.filter, model.open_menu, cx))
                .child(tier_filter_segmented(model.filter.tier, cx))
                .child(overflow_button(model.open_menu, cx)),
        )
        .when(model.open_menu == Some(BuildsFilterMenu::Scope), |column| {
            column.child(scope_menu_tray(&model.filter, cx))
        })
        .when(
            model.open_menu == Some(BuildsFilterMenu::Overflow),
            |column| column.child(overflow_menu_tray(model.filter.off_meta, cx)),
        )
        .into_any_element()
}

fn role_switch(selected: Role, cx: &mut Context<MainWindowView>) -> AnyElement {
    let mut roles = Vec::with_capacity(6);
    roles.push(Role::All);
    roles.extend(Role::LANES);

    let mut bar = shadcn::segmented(false);
    for role in roles {
        bar = bar.child(role_filter_chip(
            ("builds-role", role.ugg_int() as usize),
            role,
            role_display_label(role),
            selected == role,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_tier_list_role(role, cx));
            }),
        ));
    }
    bar.into_any_element()
}

pub(crate) fn role_display_label(role: Role) -> &'static str {
    match role {
        Role::Adc => "BOT",
        other => other.short_label(),
    }
}

pub(crate) fn scope_chip(
    filter: &TierListFilter,
    open: Option<BuildsFilterMenu>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let active = open == Some(BuildsFilterMenu::Scope);
    let label = if filter.region == TierListRegion::World {
        format!(
            "{} · {} ▾",
            rank_label(filter.rank_bucket),
            queue_label(filter.queue)
        )
    } else {
        format!(
            "{} · {} · {} ▾",
            rank_label(filter.rank_bucket),
            queue_label(filter.queue),
            filter.region.short_label()
        )
    };
    div()
        .id("builds-menu-scope")
        .h(px(32.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded(px(8.))
        .bg(if active {
            theme::accent()
        } else {
            theme::card_bg()
        })
        .cursor(CursorStyle::PointingHand)
        .text_xs()
        .whitespace_nowrap()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::foreground())
        .hover(|style| style.bg(theme::accent()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.toggle_builds_menu(BuildsFilterMenu::Scope, cx);
            });
        }))
        .child(t(label))
        .into_any_element()
}

pub(crate) fn scope_menu_tray(
    filter: &TierListFilter,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::menu_surface()
        .w_full()
        .min_w(px(0.))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(scope_row(
            "Rank",
            RANKS
                .into_iter()
                .map(|rank| {
                    tray_option(
                        ("tray-rank", rank.to_u8() as usize),
                        rank_label(rank),
                        filter.rank_bucket == rank,
                        Choice::Rank(rank),
                        cx,
                    )
                })
                .collect(),
        ))
        .child(scope_row(
            "Region",
            TierListRegion::ALL
                .into_iter()
                .enumerate()
                .map(|(index, region)| {
                    tray_option(
                        ("tray-region", index),
                        region.short_label(),
                        filter.region == region,
                        Choice::Region(region),
                        cx,
                    )
                })
                .collect(),
        ))
        .child(scope_row(
            "Queue",
            QUEUES
                .into_iter()
                .map(|(queue, label)| {
                    tray_option(
                        ("tray-queue", queue.queue_id() as usize),
                        label,
                        filter.queue == queue,
                        Choice::Queue(queue),
                        cx,
                    )
                })
                .collect(),
        ))
        .into_any_element()
}

fn scope_row(label: &'static str, options: Vec<AnyElement>) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .w(px(52.))
                .flex_shrink_0()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .child(t(label)),
        )
        .children(options)
        .into_any_element()
}

fn tier_filter_segmented(
    selected: Option<TierGrade>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut track = shadcn::segmented(false);
    track = track.child(
        div()
            .id("tier-pill-all")
            .w(px(28.))
            .h(px(24.))
            .rounded(px(6.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::PointingHand)
            .text_size(px(11.))
            .font_weight(if selected.is_none() {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .bg(if selected.is_none() {
                theme::accent()
            } else {
                theme::with_alpha(0x000000, 0.0)
            })
            .text_color(if selected.is_none() {
                theme::foreground()
            } else {
                theme::muted_fg()
            })
            .hover(|style| style.text_color(theme::foreground()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_tier_list_tier(None, cx));
            }))
            .child(t("All")),
    );
    for grade in TierGrade::ALL {
        let active = selected == Some(grade);
        track = track.child(
            div()
                .id(("tier-grade", grade.rank_order() as usize))
                .w(px(28.))
                .h(px(24.))
                .rounded(px(6.))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .cursor(CursorStyle::PointingHand)
                .bg(if active {
                    theme::accent()
                } else {
                    theme::with_alpha(0x000000, 0.0)
                })
                .hover(|style| style.bg(theme::with_alpha(theme::palette().accent, 0.6)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.set_tier_list_tier(Some(grade), cx));
                }))
                .child(
                    div()
                        .opacity(if active || selected.is_none() {
                            1.0
                        } else {
                            0.55
                        })
                        .child(shadcn::tier_badge(grade, 18.)),
                ),
        );
    }
    track.into_any_element()
}

fn overflow_button(open: Option<BuildsFilterMenu>, cx: &mut Context<MainWindowView>) -> AnyElement {
    let active = open == Some(BuildsFilterMenu::Overflow);
    div()
        .id("tier-overflow")
        .w(px(32.))
        .h(px(32.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .cursor(CursorStyle::PointingHand)
        .bg(if active {
            theme::accent()
        } else {
            theme::with_alpha(0x000000, 0.0)
        })
        .text_sm()
        .text_color(if active {
            theme::foreground()
        } else {
            theme::muted_fg()
        })
        .hover(|style| style.bg(theme::accent()).text_color(theme::foreground()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.toggle_builds_menu(BuildsFilterMenu::Overflow, cx);
            });
        }))
        .child(t("⋯"))
        .into_any_element()
}

fn overflow_menu_tray(off_meta: bool, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_end()
        .child(
            shadcn::menu_surface()
                .w(px(196.))
                .p(px(4.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .id("tier-off-meta")
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor(CursorStyle::PointingHand)
                        .text_xs()
                        .text_color(theme::foreground())
                        .hover(|style| style.bg(theme::accent()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |state, cx| {
                                state.toggle_tier_list_off_meta(cx);
                                state.close_builds_menu(cx);
                            });
                        }))
                        .child(t("Show off-meta"))
                        .when(off_meta, |row| {
                            row.child(div().text_color(theme::primary()).child(t("✓")))
                        }),
                )
                .child(
                    div()
                        .id("tier-refresh")
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .cursor(CursorStyle::PointingHand)
                        .text_xs()
                        .text_color(theme::foreground())
                        .hover(|style| style.bg(theme::accent()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |state, cx| {
                                state.refresh_tier_list(cx);
                                state.close_builds_menu(cx);
                            });
                        }))
                        .child(t("Refresh")),
                ),
        )
        .into_any_element()
}

fn tray_option(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    choice: Choice,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(if active {
            theme::accent()
        } else {
            theme::muted_bg()
        })
        .cursor(CursorStyle::PointingHand)
        .text_xs()
        .whitespace_nowrap()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active {
            theme::foreground()
        } else {
            theme::muted_fg()
        })
        .hover(|style| style.bg(theme::accent()).text_color(theme::foreground()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| match choice {
                Choice::Rank(rank) => state.set_tier_list_rank(rank, cx),
                Choice::Queue(queue) => state.set_tier_list_queue(queue, cx),
                Choice::Region(region) => state.set_tier_list_region(region, cx),
            });
        }))
        .child(t(label))
        .into_any_element()
}

fn queue_label(queue: QueueType) -> &'static str {
    QUEUES
        .iter()
        .find(|(kind, _)| *kind == queue)
        .map(|(_, label)| *label)
        .unwrap_or("Solo")
}

fn queue_long_label(queue: QueueType) -> &'static str {
    match queue {
        QueueType::RankedSolo => "Solo/Duo",
        QueueType::RankedFlex => "Flex",
        QueueType::Aram => "ARAM",
        _ => "Solo/Duo",
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Rank(RankBucket),
    Queue(QueueType),
    Region(TierListRegion),
}

fn rankings_surface(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(table_body(model, cx))
        .into_any_element()
}

fn table_body(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if model.meta_missing && model.loading {
        return skeleton_table();
    }
    if model.meta_missing {
        if let Some(error) = &model.error {
            return shadcn::error_state(
                "Couldn't load the tier list",
                error.clone(),
                shadcn::button(
                    "tier-retry",
                    "Retry",
                    ButtonVariant::Secondary,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.refresh_tier_list(cx));
                    }),
                ),
            );
        }
        return shadcn::empty_state(
            "No tier list for this scope yet",
            "Stats haven't loaded for this rank and queue.",
            Some(shadcn::button(
                "tier-refresh-empty",
                "Refresh",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.refresh_tier_list(cx));
                }),
            )),
        );
    }
    if model.rows.is_empty() {
        return shadcn::empty_state(
            "No champions match",
            "Try a lower rank or another role.",
            Some(shadcn::button(
                "tier-reset-filters",
                "Reset filters",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.reset_tier_list_filters(cx));
                }),
            )),
        );
    }
    if let Some(error) = &model.error {
        return div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .p(px(12.))
                    .child(shadcn::alert("Couldn't refresh", error.clone(), true)),
            )
            .child(
                div()
                    .id("tier-table-scroll")
                    .w_full()
                    .min_w(px(0.))
                    .overflow_x_scroll()
                    .child(table_columns(model, cx)),
            )
            .into_any_element();
    }
    div()
        .id("tier-table-scroll")
        .w_full()
        .min_w(px(0.))
        .overflow_x_scroll()
        .child(table_columns(model, cx))
        .into_any_element()
}

fn skeleton_table() -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .children((0..10usize).map(|idx| {
            let last = idx == 9;
            div()
                .w_full()
                .h(px(44.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .when(!last, |row| {
                    row.border_b_1().border_color(theme::border_subtle())
                })
                .child(
                    div()
                        .w(px(40.))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .child(shadcn::skeleton(("sk-rank", idx), 18., 10., 4.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(shadcn::skeleton(("sk-port", idx), 28., 28., 6.))
                        .child(shadcn::skeleton(("sk-name", idx), 120., 10., 4.)),
                )
                .child(
                    div()
                        .w(px(48.))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .child(shadcn::skeleton(("sk-tier", idx), 24., 24., 6.)),
                )
                .child(
                    div()
                        .w(px(120.))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(shadcn::skeleton(("sk-wr", idx), 44., 10., 4.)),
                )
                .child(
                    div()
                        .w(px(84.))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(shadcn::skeleton(("sk-pr", idx), 44., 10., 4.)),
                )
                .child(
                    div()
                        .w(px(84.))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(shadcn::skeleton(("sk-br", idx), 44., 10., 4.)),
                )
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(shadcn::skeleton(("sk-games", idx), 44., 10., 4.)),
                )
        }))
        .into_any_element()
}

fn table_columns(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let last_idx = model.rows.len().saturating_sub(1);
    div()
        .min_w(px(TABLE_MIN_WIDTH))
        .flex()
        .flex_col()
        .child(table_header(&model.filter, model.has_trend, cx))
        .children(
            model
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| tier_row(row, model.has_trend, index == last_idx, cx)),
        )
        .into_any_element()
}

fn table_header(
    filter: &TierListFilter,
    has_trend: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let sort = filter.sort;
    let sort_asc = filter.sort_asc;
    let columns: &[Column] = if has_trend {
        &Column::WITH_TREND
    } else {
        &Column::BASE
    };
    let mut header = shadcn::table_header();
    for (index, &column) in columns.iter().enumerate() {
        let mark = column
            .sort_key()
            .map(|key| sort_indicator(sort, key, sort_asc))
            .unwrap_or("");
        let active = column.sort_key() == Some(sort);
        let cell = sized(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .overflow_hidden()
                .when(column.align_end(), |cell| cell.justify_end())
                .when(matches!(column, Column::Rank | Column::Tier), |cell| {
                    cell.justify_center()
                })
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(t(column.label())),
                )
                .when(!mark.is_empty(), |cell| {
                    cell.child(div().flex_shrink_0().child(t(mark)))
                }),
            column,
        );
        header = header.child(
            cell.id(("tier-sort", index))
                .cursor(CursorStyle::PointingHand)
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active {
                    theme::foreground()
                } else {
                    theme::muted_fg()
                })
                .hover(|style| style.text_color(theme::foreground()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = column.sort_key().unwrap_or(TierListSort::Tier);
                    this.state
                        .update(cx, |state, cx| state.set_tier_list_sort(next, cx));
                })),
        );
    }
    header.into_any_element()
}

fn tier_row(
    row: &TierRow,
    has_trend: bool,
    last: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let champion_id = row.champion_id;
    let role = row.role;
    let win_percent = row.win_rate * 100.0;
    shadcn::table_row(
        (
            "tier-row",
            champion_id as usize * 8 + role.ugg_int() as usize,
        ),
        last,
    )
    .on_click(cx.listener(move |this, _, _, cx| {
        this.state.update(cx, |state, cx| {
            state.open_champion_detail(champion_id, role, cx);
        });
    }))
    .child(sized(
        div()
            .flex()
            .items_center()
            .justify_center()
            .font_family(theme::mono())
            .text_size(px(12.))
            .text_color(theme::subtle_fg())
            .child(t(row.rank.to_string())),
        Column::Rank,
    ))
    .child(sized(champion_cell(row), Column::Champion))
    .child(sized(
        div()
            .flex()
            .items_center()
            .justify_center()
            .child(shadcn::tier_badge(row.grade, 24.)),
        Column::Tier,
    ))
    .child(sized(win_cell(row, win_percent), Column::WinRate))
    .child(shadcn::td_num(
        format_rate(row.pick_rate),
        theme::foreground(),
        84.,
        false,
    ))
    .child(shadcn::td_num(
        format_rate(row.ban_rate),
        theme::foreground(),
        84.,
        false,
    ))
    .child(
        div()
            .w(px(96.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_end()
            .font_family(theme::mono())
            .text_size(px(12.))
            .text_color(theme::muted_fg())
            .child(t(format_grouped(row.games))),
    )
    .when(has_trend, |el| {
        el.child(sized(trend_cell(row), Column::Trend))
    })
    .into_any_element()
}

fn champion_cell(row: &TierRow) -> gpui::Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(10.))
        .overflow_hidden()
        .child(framed_icon(
            row.portrait.clone(),
            &initials(&row.name),
            28.,
            6.,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_baseline()
                .gap(px(6.))
                .overflow_hidden()
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(row.name.clone())),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(role_display_label(row.role))),
                )
                .when(row.off_meta, |line| {
                    line.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(theme::subtle_fg())
                            .child(t("Off-meta")),
                    )
                }),
        )
}

fn win_cell(row: &TierRow, win_percent: f32) -> gpui::Div {
    let color = theme::meta_winrate_color(win_percent);
    let frac = ((win_percent - 44.0) / 14.0).clamp(0.0, 1.0);
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_end()
        .justify_center()
        .gap(px(3.))
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(t(format_rate(row.win_rate))),
        )
        .child(shadcn::micro_bar(frac, color, 64.))
}

fn trend_cell(row: &TierRow) -> gpui::Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(6.))
        .overflow_hidden()
        .child(if row.trend.len() >= 3 {
            charts::patch_trend_sparkline(row.trend.clone(), 56., 20.)
        } else {
            div().w(px(56.)).into_any_element()
        })
        .child(
            div()
                .flex_shrink_0()
                .font_family(theme::mono())
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(delta_color(row.delta))
                .child(t(format_trend_delta(row.delta))),
        )
}

fn sized(cell: gpui::Div, column: Column) -> gpui::Div {
    match column.width() {
        Some(width) => cell.w(px(width)).flex_shrink_0(),
        None => cell.flex_1().min_w(px(200.)).overflow_hidden(),
    }
}

pub(crate) fn framed_icon(
    path: Option<PathBuf>,
    fallback: &str,
    size: f32,
    radius: f32,
) -> AnyElement {
    let mut tile = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::image_outline())
        .flex()
        .items_center()
        .justify_center();
    if let Some(path) = path {
        tile = tile.child(img(path).size_full().object_fit(ObjectFit::Cover));
    } else {
        tile = tile.child(
            div()
                .text_size(px((size * 0.36).clamp(11., 22.)))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::muted_fg())
                .child(t(fallback.to_string())),
        );
    }
    tile.into_any_element()
}

pub(crate) fn initials(name: &str) -> String {
    name.chars()
        .find(|ch| ch.is_ascii_alphabetic())
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "·".to_string())
}

pub(crate) fn champion_paths(
    state: &AppState,
    id: u32,
    name: &str,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let catalog = state
        .champ_catalog
        .read()
        .unwrap_or_else(|err| err.into_inner());
    champion_paths_with(&catalog, &state.icons, id, name)
}

fn champion_paths_with(
    catalog: &ChampionCatalog,
    icons: &IconStore,
    id: u32,
    name: &str,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let Some(key) = resolve_champion_key(catalog, id, name) else {
        return (None, None);
    };
    (
        icons.path(&IconKey::Champion(key.clone())),
        icons.path(&IconKey::ChampionLoading(key)),
    )
}

pub(crate) fn rank_label(rank: RankBucket) -> &'static str {
    match rank {
        RankBucket::All => "All",
        RankBucket::GoldPlus => "Gold+",
        RankBucket::PlatinumPlus => "Plat+",
        RankBucket::EmeraldPlus => "Emerald+",
        RankBucket::DiamondPlus => "Diamond+",
        RankBucket::MasterPlus => "Master+",
    }
}

pub(crate) fn format_grouped(value: u32) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub(crate) fn format_games(games: u32) -> String {
    if games >= 1_000_000 {
        format!("{:.1}m", games as f32 / 1_000_000.0)
    } else if games >= 1_000 {
        format!("{:.1}k", games as f32 / 1_000.0)
    } else {
        games.to_string()
    }
}

pub(crate) fn format_rate(fraction: f32) -> String {
    let percent = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0) * 100.0
    } else {
        0.0
    };
    format!("{percent:.1}%")
}

pub(crate) fn format_percent_value(percent: f32) -> String {
    if percent.is_finite() {
        format!("{percent:.1}%")
    } else {
        "0.0%".to_string()
    }
}

fn format_trend_delta(delta: Option<f32>) -> String {
    match delta {
        Some(value) if value.is_finite() && value.abs() < 0.05 => "0.0%".to_string(),
        Some(value) if value.is_finite() && value > 0.0 => format!("+{value:.1}%"),
        Some(value) if value.is_finite() => format!("{value:.1}%"),
        _ => String::new(),
    }
}

fn delta_color(delta: Option<f32>) -> gpui::Rgba {
    match delta {
        Some(value) if value.is_finite() && value > 0.05 => theme::green_win(),
        Some(value) if value.is_finite() && value < -0.05 => theme::red_chaos(),
        _ => theme::muted_fg(),
    }
}

fn sort_indicator(active: TierListSort, column: TierListSort, sort_asc: bool) -> &'static str {
    if active != column {
        return "";
    }
    let ascending = if column == TierListSort::Champion {
        !sort_asc
    } else {
        sort_asc
    };
    if ascending { "▲" } else { "▼" }
}

#[cfg(test)]
mod tests {
    use super::{format_games, format_grouped, format_rate, format_trend_delta, sort_indicator};
    use yumyum_core::TierListSort;

    #[test]
    fn games_and_rates_use_one_decimal_groups() {
        assert_eq!(format_games(842), "842");
        assert_eq!(format_games(1_000), "1.0k");
        assert_eq!(format_games(12_400), "12.4k");
        assert_eq!(format_games(1_240_000), "1.2m");
        assert_eq!(format_rate(0.5), "50.0%");
        assert_eq!(format_rate(0.0), "0.0%");
        assert_eq!(format_trend_delta(Some(1.2)), "+1.2%");
        assert_eq!(format_trend_delta(Some(-0.6)), "-0.6%");
        assert_eq!(format_trend_delta(Some(0.01)), "0.0%");
        assert_eq!(format_trend_delta(None), "");
        assert_eq!(format_grouped(842), "842");
        assert_eq!(format_grouped(44_726), "44,726");
        assert_eq!(format_grouped(1_000_000), "1,000,000");
    }

    #[test]
    fn sort_arrows_follow_the_visible_order() {
        assert_eq!(
            sort_indicator(TierListSort::Tier, TierListSort::Tier, false),
            "▼"
        );
        assert_eq!(
            sort_indicator(TierListSort::Tier, TierListSort::WinRate, false),
            ""
        );
        assert_eq!(
            sort_indicator(TierListSort::Champion, TierListSort::Champion, false),
            "▲"
        );
        assert_eq!(
            sort_indicator(TierListSort::Champion, TierListSort::Champion, true),
            "▼"
        );
        assert_eq!(
            sort_indicator(TierListSort::WinRate, TierListSort::WinRate, true),
            "▲"
        );
        assert_eq!(
            sort_indicator(TierListSort::Games, TierListSort::Games, false),
            "▼"
        );
    }
}
