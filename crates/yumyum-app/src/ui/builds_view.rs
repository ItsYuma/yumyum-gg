//! Champion tier list, with a route into the champion detail page.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, CursorStyle, FontWeight, IntoElement, ObjectFit, Rgba, div, img,
    prelude::*, px,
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
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::widgets::t;

const TABLE_MIN_WIDTH: f32 = 1080.0;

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
        .when(!model.spots.is_empty(), |page| {
            page.child(podium(&model, cx))
        })
        .child(rankings_surface(&model, cx))
        .into_any_element()
}

struct TierModel {
    patch: String,
    loading: bool,
    error: Option<String>,
    meta_missing: bool,
    filter: TierListFilter,
    counts: [usize; 6],
    all_count: usize,
    summary_champions: usize,
    summary_games: u32,
    spots: Vec<SpotCard>,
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

struct SpotCard {
    champion_id: u32,
    role: Role,
    name: String,
    grade: TierGrade,
    win_rate: f32,
    pick_rate: f32,
    ban_rate: f32,
    portrait: Option<PathBuf>,
    loading: Option<PathBuf>,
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
    presence: f32,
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
    Presence,
    Kda,
    Games,
    Trend,
}

impl Column {
    const ALL: [Self; 10] = [
        Self::Rank,
        Self::Champion,
        Self::Tier,
        Self::WinRate,
        Self::PickRate,
        Self::BanRate,
        Self::Presence,
        Self::Kda,
        Self::Games,
        Self::Trend,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Rank => "#",
            Self::Champion => "Champion",
            Self::Tier => "Tier",
            Self::WinRate => "Win rate",
            Self::PickRate => "Pick rate",
            Self::BanRate => "Ban rate",
            Self::Presence => "Presence",
            Self::Kda => "KDA",
            Self::Games => "Games",
            Self::Trend => "Trend",
        }
    }

    const fn width(self) -> Option<f32> {
        match self {
            Self::Rank => Some(44.),
            Self::Champion => None,
            Self::Tier => Some(48.),
            Self::WinRate => Some(118.),
            Self::PickRate => Some(78.),
            Self::BanRate => Some(78.),
            Self::Presence => Some(78.),
            Self::Kda => Some(56.),
            Self::Games => Some(72.),
            Self::Trend => Some(164.),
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
            Self::Presence => Some(TierListSort::Presence),
            Self::Kda => Some(TierListSort::Kda),
            Self::Games => Some(TierListSort::Games),
            Self::Trend => Some(TierListSort::Trend),
        }
    }

    const fn align_end(self) -> bool {
        matches!(
            self,
            Self::WinRate
                | Self::PickRate
                | Self::BanRate
                | Self::Presence
                | Self::Kda
                | Self::Games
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
            .tier_list_meta
            .as_ref()
            .map(|table| table.patch.clone())
            .filter(|patch| !patch.is_empty())
            .unwrap_or_else(|| state.ddragon_patch.clone());
        let (counts, all_count, spots, rows) = if let Some(table) = &state.tier_list_meta {
            let mut counted_filter = filter.clone();
            counted_filter.tier = None;
            let counted = build_tier_list(table, &state.tier_list_history, &counted_filter);
            let counts = grade_counts(&counted);

            let mut spot_filter = filter.clone();
            spot_filter.sort = TierListSort::Tier;
            spot_filter.sort_asc = false;
            let spot_entries = build_tier_list(table, &state.tier_list_history, &spot_filter);
            let spots = spotlight_entries(&spot_entries)
                .into_iter()
                .map(|entry| spot_from(entry, &catalog, &state.icons))
                .collect();
            let rows = build_tier_list(table, &state.tier_list_history, &filter)
                .iter()
                .map(|entry| row_from(entry, &catalog, &state.icons))
                .collect();
            (counts, counted.len(), spots, rows)
        } else {
            ([0; 6], 0, Vec::new(), Vec::new())
        };
        let summary_games = rows
            .iter()
            .fold(0u32, |sum, row| sum.saturating_add(row.games));
        let summary_champions = rows.len();
        Self {
            patch,
            loading: state.tier_list_loading,
            error: state.tier_list_error.clone(),
            meta_missing: state.tier_list_meta.is_none(),
            filter,
            counts,
            all_count,
            summary_champions,
            summary_games,
            spots,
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
    let select = state.champ_select.as_ref()?;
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

fn spot_from(entry: &TierListEntry, catalog: &ChampionCatalog, icons: &IconStore) -> SpotCard {
    let (portrait, loading) =
        champion_paths_with(catalog, icons, entry.champion_id, &entry.champion_name);
    SpotCard {
        champion_id: entry.champion_id,
        role: entry.role,
        name: entry.champion_name.clone(),
        grade: entry.grade,
        win_rate: entry.win_rate,
        pick_rate: entry.pick_rate,
        ban_rate: entry.ban_rate,
        portrait,
        loading,
    }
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

fn grade_counts(entries: &[TierListEntry]) -> [usize; 6] {
    let mut counts = [0usize; 6];
    for entry in entries {
        let index = entry.grade.rank_order() as usize;
        if let Some(slot) = counts.get_mut(index) {
            *slot += 1;
        }
    }
    counts
}

fn spotlight_entries(entries: &[TierListEntry]) -> Vec<&TierListEntry> {
    let featured: Vec<_> = entries
        .iter()
        .filter(|entry| entry.grade == TierGrade::Z)
        .take(4)
        .collect();
    if featured.is_empty() {
        entries.iter().take(4).collect()
    } else {
        featured
    }
}

fn champ_select_banner(banner: &ChampBanner, cx: &mut Context<MainWindowView>) -> AnyElement {
    let champion_id = banner.champion_id;
    let role = banner.role;
    let line = format!(
        "{}, {} versus {}, {}",
        banner.champion,
        banner.role.short_label(),
        banner.opponent,
        banner.queue
    );
    div()
        .w_full()
        .min_w(px(0.))
        .min_h(px(56.))
        .px(px(12.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(10.))
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border())
        .child(framed_icon(
            banner.portrait.clone(),
            &initials(&banner.champion),
            36.,
            8.,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .overflow_hidden()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t("Champ select")),
                )
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t(line)),
                ),
        )
        .when(champion_id.is_some(), |row| {
            row.child(shadcn::button(
                "open-active-build",
                "Open build",
                ButtonVariant::Outline,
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
    let subtitle = if model.meta_missing && model.loading {
        "Fetching champion stats.".to_string()
    } else if model.summary_champions == 0 {
        "No champions in this filter.".to_string()
    } else {
        format!(
            "{} champions, {} games",
            model.summary_champions,
            format_games(model.summary_games)
        )
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::foreground())
                        .child(t("Champion tier list")),
                )
                .when(!model.patch.is_empty(), |row| {
                    row.child(shadcn::badge(
                        format!("Patch {}", model.patch),
                        BadgeVariant::Secondary,
                    ))
                })
                .when(model.loading, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(theme::muted_fg())
                            .child(t("Updating")),
                    )
                }),
        )
        .child(
            div()
                .text_sm()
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
                .h(px(40.))
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(8.))
                .overflow_x_scroll()
                .child(role_switch(model.filter.role, false, cx))
                .child(
                    div()
                        .w(px(240.))
                        .max_w(px(240.))
                        .flex_shrink_0()
                        .child(search),
                )
                .child(div().flex_1().min_w(px(8.)))
                .child(filter_menu_chips(&model.filter, model.open_menu, cx))
                .child(off_meta_chip(model.filter.off_meta, cx))
                .child(refresh_chip(cx)),
        )
        .when(model.open_menu.is_some(), |column| {
            column.child(filter_menu_tray(&model.filter, model.open_menu, cx))
        })
        .into_any_element()
}

pub(crate) fn role_switch(
    selected: Role,
    lanes_only: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut roles = Vec::new();
    if !lanes_only {
        roles.push(Role::All);
    }
    roles.extend(Role::LANES);
    let mut bar = div()
        .h(px(32.))
        .px(px(2.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(2.))
        .rounded(px(8.))
        .bg(theme::muted_bg());
    for role in roles {
        let active = selected == role;
        let key = role.ugg_int() as usize + if lanes_only { 32 } else { 0 };
        bar = bar.child(
            div()
                .id(("builds-role", key))
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .cursor(CursorStyle::PointingHand)
                .text_xs()
                .whitespace_nowrap()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .when(active, |tab| tab.bg(theme::card_bg()))
                .text_color(if active {
                    theme::foreground()
                } else {
                    theme::muted_fg()
                })
                .hover(|style| style.bg(theme::accent()).text_color(theme::foreground()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| {
                        if lanes_only {
                            state.close_builds_menu(cx);
                            state.set_builds_detail_role(role, cx);
                        } else {
                            state.set_tier_list_role(role, cx);
                        }
                    });
                }))
                .child(t(role.short_label())),
        );
    }
    bar.into_any_element()
}

pub(crate) fn filter_menu_chips(
    filter: &TierListFilter,
    open: Option<BuildsFilterMenu>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .child(menu_chip(
            "builds-menu-rank",
            format!("{} ▾", rank_label(filter.rank_bucket)),
            open == Some(BuildsFilterMenu::Rank),
            BuildsFilterMenu::Rank,
            cx,
        ))
        .child(menu_chip(
            "builds-menu-region",
            format!("{} ▾", filter.region.short_label()),
            open == Some(BuildsFilterMenu::Region),
            BuildsFilterMenu::Region,
            cx,
        ))
        .child(menu_chip(
            "builds-menu-queue",
            format!("{} ▾", queue_label(filter.queue)),
            open == Some(BuildsFilterMenu::Queue),
            BuildsFilterMenu::Queue,
            cx,
        ))
        .into_any_element()
}

fn menu_chip(
    id: &'static str,
    label: String,
    open: bool,
    menu: BuildsFilterMenu,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .id(id)
        .h(px(32.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(if open {
            theme::foreground()
        } else {
            theme::border()
        })
        .bg(if open {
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
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.toggle_builds_menu(menu, cx));
        }))
        .child(t(label))
        .into_any_element()
}

pub(crate) fn filter_menu_tray(
    filter: &TierListFilter,
    open: Option<BuildsFilterMenu>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let Some(menu) = open else {
        return div().into_any_element();
    };
    let mut tray = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .px(px(8.))
        .py(px(8.))
        .rounded(px(8.))
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::border_subtle());
    match menu {
        BuildsFilterMenu::Rank => {
            for rank in RANKS {
                tray = tray.child(tray_option(
                    ("tray-rank", rank.to_u8() as usize),
                    rank_label(rank),
                    filter.rank_bucket == rank,
                    Choice::Rank(rank),
                    cx,
                ));
            }
        }
        BuildsFilterMenu::Region => {
            for (index, region) in TierListRegion::ALL.into_iter().enumerate() {
                tray = tray.child(tray_option(
                    ("tray-region", index),
                    region.label(),
                    filter.region == region,
                    Choice::Region(region),
                    cx,
                ));
            }
        }
        BuildsFilterMenu::Queue => {
            for (queue, label) in QUEUES {
                tray = tray.child(tray_option(
                    ("tray-queue", queue.queue_id() as usize),
                    label,
                    filter.queue == queue,
                    Choice::Queue(queue),
                    cx,
                ));
            }
        }
    }
    tray.into_any_element()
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
        .h(px(30.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(if active {
            theme::foreground()
        } else {
            theme::border_subtle()
        })
        .bg(if active {
            theme::card_bg()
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
        .text_color(theme::foreground())
        .hover(|style| style.bg(theme::accent()))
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

fn off_meta_chip(active: bool, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .id("tier-off-meta")
        .h(px(32.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(if active {
            theme::foreground()
        } else {
            theme::border()
        })
        .bg(if active {
            theme::secondary()
        } else {
            theme::card_bg()
        })
        .cursor(CursorStyle::PointingHand)
        .text_xs()
        .whitespace_nowrap()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(theme::foreground())
        .hover(|style| style.bg(theme::accent()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.toggle_tier_list_off_meta(cx));
        }))
        .child(t(if active { "Off-meta on" } else { "Off-meta" }))
        .into_any_element()
}

fn refresh_chip(cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .id("tier-refresh")
        .h(px(32.))
        .px(px(8.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded(px(8.))
        .cursor(CursorStyle::PointingHand)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::muted_fg())
        .hover(|style| style.bg(theme::accent()).text_color(theme::foreground()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.refresh_tier_list(cx));
        }))
        .child(t("Refresh"))
        .into_any_element()
}

fn queue_label(queue: QueueType) -> &'static str {
    QUEUES
        .iter()
        .find(|(kind, _)| *kind == queue)
        .map(|(_, label)| *label)
        .unwrap_or("Solo")
}

#[derive(Clone, Copy)]
enum Choice {
    Rank(RankBucket),
    Queue(QueueType),
    Region(TierListRegion),
}

fn podium(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let title = if model.spots.iter().all(|spot| spot.grade == TierGrade::Z) {
        "Z tier"
    } else {
        "Spotlight"
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(title)),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .children(model.spots.iter().map(|spot| podium_card(spot, cx))),
        )
        .into_any_element()
}

fn podium_card(spot: &SpotCard, cx: &mut Context<MainWindowView>) -> AnyElement {
    let champion_id = spot.champion_id;
    let role = spot.role;
    let win_percent = spot.win_rate * 100.0;
    div()
        .id((
            "tier-spot",
            champion_id as usize * 8 + role.ugg_int() as usize,
        ))
        .relative()
        .h(px(184.))
        .min_w(px(168.))
        .flex_1()
        .rounded(px(12.))
        .overflow_hidden()
        .border_1()
        .border_color(theme::image_outline())
        .bg(theme::secondary())
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.border_color(theme::foreground()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.open_champion_detail(champion_id, role, cx);
            });
        }))
        .child(splash_fill(
            spot.loading.clone().or_else(|| spot.portrait.clone()),
            &spot.name,
        ))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(116.))
                .bg(photo_veil()),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(86.))
                .bg(photo_scrim()),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .px(px(10.))
                .pb(px(10.))
                .pt(px(8.))
                .flex()
                .flex_col()
                .justify_end()
                .gap(px(1.))
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(photo_ink())
                        .child(t(spot.name.clone())),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .text_color(photo_winrate(win_percent))
                        .child(t(format_rate(spot.win_rate))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(splash_stat(format!("Pick {}", format_rate(spot.pick_rate))))
                        .child(splash_stat(format!("Ban {}", format_rate(spot.ban_rate)))),
                ),
        )
        .child(
            div()
                .absolute()
                .top(px(8.))
                .left(px(8.))
                .child(splash_grade(spot.grade)),
        )
        .child(
            div()
                .absolute()
                .top(px(8.))
                .right(px(8.))
                .child(splash_role(spot.role)),
        )
        .into_any_element()
}

fn splash_stat(text: String) -> AnyElement {
    div()
        .text_xs()
        .text_color(photo_muted())
        .child(t(text))
        .into_any_element()
}

pub(crate) fn splash_fill(path: Option<PathBuf>, name: &str) -> AnyElement {
    if let Some(path) = path {
        img(path)
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element()
    } else {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .text_2xl()
            .font_weight(FontWeight::BOLD)
            .text_color(theme::muted_fg())
            .child(t(initials(name)))
            .into_any_element()
    }
}

fn splash_role(role: Role) -> AnyElement {
    div()
        .h(px(22.))
        .px(px(6.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .bg(theme::with_alpha(0x09090B, 0.78))
        .border_1()
        .border_color(theme::with_alpha(0xFFFFFF, 0.16))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(photo_ink())
        .child(t(role.short_label()))
        .into_any_element()
}

fn rankings_surface(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .rounded(px(12.))
        .overflow_hidden()
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border())
        .child(tier_filter_bar(model, cx))
        .child(table_body(model, cx))
        .into_any_element()
}

fn tier_filter_bar(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let selected = model.filter.tier;
    let mut bar = div()
        .id("tier-grade-bar")
        .w_full()
        .h(px(44.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .overflow_x_scroll()
        .border_b_1()
        .border_color(theme::border_subtle());
    bar = bar.child(tier_choice(
        "tier-pill-all",
        "All",
        model.all_count,
        selected.is_none(),
        None,
        cx,
    ));
    for grade in TierGrade::ALL {
        let count = model
            .counts
            .get(grade.rank_order() as usize)
            .copied()
            .unwrap_or(0);
        bar = bar.child(tier_choice(
            ("tier-grade", grade.rank_order() as usize),
            grade.label(),
            count,
            selected == Some(grade),
            Some(grade),
            cx,
        ));
    }
    bar.into_any_element()
}

fn tier_choice(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    count: usize,
    active: bool,
    tier: Option<TierGrade>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let graded = tier.is_some();
    let (fill, ink, line) = tier.map(theme::tier_grade_colors).unwrap_or((
        theme::secondary(),
        theme::foreground(),
        theme::border(),
    ));
    div()
        .id(id)
        .h(px(28.))
        .px(px(8.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.))
        .rounded(px(6.))
        .cursor(CursorStyle::PointingHand)
        .bg(if active { fill } else { theme::muted_bg() })
        .border_1()
        .border_color(if active { line } else { theme::border_subtle() })
        .hover(move |style| style.bg(if graded { fill } else { theme::accent() }))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.set_tier_list_tier(tier, cx));
        }))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if graded { ink } else { theme::foreground() })
                .child(t(label)),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .child(t(count.to_string())),
        )
        .into_any_element()
}

fn table_body(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if model.meta_missing && model.loading {
        return div()
            .w_full()
            .px(px(12.))
            .py(px(12.))
            .child(inline_note(
                "Loading tier list",
                "Fetching champion stats for this queue and rank.",
                false,
            ))
            .into_any_element();
    }
    if model.meta_missing {
        if let Some(error) = &model.error {
            return failure_block(
                "Couldn't refresh the tier list",
                error,
                true,
                "tier-retry",
                "Retry",
                cx,
            );
        }
        return failure_block(
            "Tier list is empty",
            "Stats have not loaded for this queue and rank yet.",
            false,
            "tier-refresh-empty",
            "Refresh",
            cx,
        );
    }
    if model.rows.is_empty() {
        return div()
            .w_full()
            .px(px(12.))
            .py(px(12.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .child(inline_note(
                "No champions",
                "Nothing matches these filters.",
                false,
            ))
            .child(shadcn::button(
                "tier-reset-filters",
                "Reset filters",
                ButtonVariant::Outline,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.reset_tier_list_filters(cx));
                }),
            ))
            .into_any_element();
    }
    if let Some(error) = &model.error {
        return div()
            .w_full()
            .flex()
            .flex_col()
            .child(div().px(px(12.)).pt(px(12.)).child(inline_note(
                "Couldn't refresh the tier list",
                error,
                true,
            )))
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

fn table_columns(model: &TierModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .min_w(px(TABLE_MIN_WIDTH))
        .flex()
        .flex_col()
        .child(table_header(&model.filter, cx))
        .children(model.rows.iter().map(|row| tier_row(row, cx)))
        .into_any_element()
}

fn failure_block(
    title: &str,
    message: &str,
    destructive: bool,
    button_id: &'static str,
    button_label: &'static str,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w_full()
        .px(px(12.))
        .py(px(12.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .child(inline_note(title, message, destructive))
        .child(shadcn::button(
            button_id,
            button_label,
            ButtonVariant::Outline,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.refresh_tier_list(cx));
            }),
        ))
        .into_any_element()
}

fn table_header(filter: &TierListFilter, cx: &mut Context<MainWindowView>) -> AnyElement {
    let sort = filter.sort;
    let sort_asc = filter.sort_asc;
    let mut header = div()
        .w_full()
        .h(px(36.))
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .border_b_1()
        .border_color(theme::border_subtle());
    for (index, column) in Column::ALL.into_iter().enumerate() {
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
                .child(div().w(px(12.)).flex_shrink_0().child(t(mark))),
            column,
        );
        header = header.child(
            cell.id(("tier-sort", index))
                .cursor(CursorStyle::PointingHand)
                .text_xs()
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

fn tier_row(row: &TierRow, cx: &mut Context<MainWindowView>) -> AnyElement {
    let champion_id = row.champion_id;
    let role = row.role;
    let win_percent = row.win_rate * 100.0;
    div()
        .id((
            "tier-row",
            champion_id as usize * 8 + role.ugg_int() as usize,
        ))
        .w_full()
        .h(px(54.))
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .border_b_1()
        .border_color(theme::border_subtle())
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::accent()))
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
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(row.rank.to_string())),
            Column::Rank,
        ))
        .child(sized(champion_cell(row), Column::Champion))
        .child(sized(
            div()
                .flex()
                .items_center()
                .justify_center()
                .child(tier_badge(row.grade)),
            Column::Tier,
        ))
        .child(sized(win_cell(row, win_percent), Column::WinRate))
        .child(sized(rate_cell(row.pick_rate), Column::PickRate))
        .child(sized(rate_cell(row.ban_rate), Column::BanRate))
        .child(sized(rate_cell(row.presence), Column::Presence))
        .child(sized(
            div()
                .flex()
                .items_center()
                .justify_end()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::kda_color(row.kda))
                .child(t(format_kda(row.kda))),
            Column::Kda,
        ))
        .child(sized(
            div()
                .flex()
                .items_center()
                .justify_end()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(format_games(row.games))),
            Column::Games,
        ))
        .child(sized(trend_cell(row), Column::Trend))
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
            36.,
            8.,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .overflow_hidden()
                .child(
                    div()
                        .min_w(px(0.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::foreground())
                                .child(t(row.name.clone())),
                        )
                        .when(row.off_meta, |line| {
                            line.child(shadcn::badge("Off-meta", BadgeVariant::Outline))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t(row.role.short_label())),
                ),
        )
}

fn win_cell(row: &TierRow, win_percent: f32) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(4.))
        .child(
            div()
                .w_full()
                .flex()
                .justify_end()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::winrate_color(win_percent))
                .child(t(format_rate(row.win_rate))),
        )
        .child(shadcn::progress_bar(
            win_percent,
            theme::winrate_color(win_percent),
        ))
}

fn rate_cell(fraction: f32) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::foreground())
        .child(t(format_rate(fraction)))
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
        .child(if row.trend.is_empty() {
            div()
                .w(px(72.))
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t("—"))
                .into_any_element()
        } else {
            charts::patch_trend_sparkline(row.trend.clone(), 72., 26.)
        })
        .child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(delta_color(row.delta))
                .child(t(format_trend_delta(row.delta))),
        )
}

fn sized(cell: gpui::Div, column: Column) -> gpui::Div {
    match column.width() {
        Some(width) => cell.w(px(width)).flex_shrink_0(),
        None => cell.flex_1().min_w(px(220.)).overflow_hidden(),
    }
}

pub(crate) fn tier_badge(grade: TierGrade) -> AnyElement {
    let (fill, ink, line) = theme::tier_grade_colors(grade);
    div()
        .w(px(28.))
        .h(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(line)
        .bg(fill)
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .text_color(ink)
        .child(t(grade.label().to_string()))
        .into_any_element()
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

fn format_kda(kda: f32) -> String {
    if kda.is_finite() {
        format!("{kda:.2}")
    } else {
        "0.00".to_string()
    }
}

fn format_trend_delta(delta: Option<f32>) -> String {
    match delta {
        Some(value) if value.is_finite() && value.abs() < 0.05 => "0.0%".to_string(),
        Some(value) if value.is_finite() && value > 0.0 => format!("+{value:.1}%"),
        Some(value) if value.is_finite() => format!("{value:.1}%"),
        _ => "1p".to_string(),
    }
}

/// Light ink for type on the always-dark champion splash. Theme foreground
/// flips on Paper and would disappear on this overlay.
pub(crate) fn photo_ink() -> Rgba {
    theme::with_alpha(0xFAFAFA, 0.96)
}

pub(crate) fn photo_muted() -> Rgba {
    theme::with_alpha(0xE4E4E7, 0.78)
}

pub(crate) fn photo_scrim() -> Rgba {
    theme::with_alpha(0x09090B, 0.86)
}

pub(crate) fn photo_veil() -> Rgba {
    theme::with_alpha(0x09090B, 0.42)
}

pub(crate) fn photo_winrate(percent: f32) -> Rgba {
    if percent >= 53.0 {
        theme::with_alpha(0x4ADE80, 1.0)
    } else if percent >= 49.0 {
        photo_ink()
    } else {
        theme::with_alpha(0xFB7185, 1.0)
    }
}

pub(crate) fn photo_delta(delta: f32) -> Rgba {
    if delta > 0.05 {
        theme::with_alpha(0x4ADE80, 1.0)
    } else if delta < -0.05 {
        theme::with_alpha(0xFB7185, 1.0)
    } else {
        photo_ink()
    }
}

pub(crate) fn splash_grade(grade: TierGrade) -> AnyElement {
    div()
        .w(px(28.))
        .h(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::with_alpha(0x09090B, 0.78))
        .border_1()
        .border_color(theme::with_alpha(0xFFFFFF, 0.18))
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .text_color(splash_grade_ink(grade))
        .child(t(grade.label().to_string()))
        .into_any_element()
}

fn splash_grade_ink(grade: TierGrade) -> Rgba {
    theme::with_alpha(
        match grade {
            TierGrade::Z => 0xC084FC,
            TierGrade::S => 0xFBBF24,
            TierGrade::A => 0x34D399,
            TierGrade::B => 0x60A5FA,
            TierGrade::C => 0xE7E5E4,
            TierGrade::D => 0xFB7185,
        },
        1.0,
    )
}

pub(crate) fn inline_note(title: &str, message: &str, destructive: bool) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if destructive {
                    theme::destructive()
                } else {
                    theme::foreground()
                })
                .child(t(title.to_string())),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(message.to_string())),
        )
        .into_any_element()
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
        assert_eq!(format_trend_delta(None), "1p");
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
