//! Champion detail page opened from the tier list.

use std::sync::Arc;

use gpui::{AnyElement, Context, CursorStyle, FontWeight, IntoElement, Rgba, div, prelude::*, px};
use yumyum_core::{
    BuildRowHighlight, ChampionMatchupIntel, DamageType, DraftCounterEntry, DraftSynergyEntry,
    EditableRunePage, GameflowPhase, Role, RuneTreeCatalog, TierGrade, TierListFilter,
    TierListSort, build_tier_list, champion_roles_in_meta, lane_averages, order_summoner_spells,
};

use crate::icons::IconKey;
use crate::state::{
    AppState, BuildsDetailTab, BuildsFilterMenu, BuildsMatchupFilter, BuildsMatchupSort,
    ImportRequest,
};
use crate::theme;
use crate::ui::builds_view::{
    champion_paths, filter_menu_chips, filter_menu_tray, format_games, format_grouped,
    format_percent_value, format_rate, framed_icon, initials, inline_note, photo_delta, photo_ink,
    photo_scrim, photo_veil, role_switch, splash_fill, tier_badge,
};
use crate::ui::charts;
use crate::ui::main_window::MainWindowView;
use crate::ui::names::{rune_name, rune_style_name, summoner_spell_name};
use crate::ui::rune_editor;
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::widgets::t;

pub fn champion_detail(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        DetailModel::capture(state)
    };
    let Some(model) = model else {
        return div()
            .child(shadcn::button(
                "detail-back-missing",
                "← Tier list",
                ButtonVariant::Ghost,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.back_to_tier_list(cx));
                }),
            ))
            .into_any_element();
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(top_bar(&model, cx))
        .child(hero(&model, cx))
        .child(kpi_strip(model.kpis.as_ref(), model.grade))
        .child(detail_tabs(model.tab, cx))
        .child(match model.tab {
            BuildsDetailTab::Overview => overview_tab(&model, cx),
            BuildsDetailTab::Matchups => matchups_tab(&model, view.opponent_input.clone(), cx),
            BuildsDetailTab::Stats => stats_tab(&model),
        })
        .into_any_element()
}

struct DetailModel {
    role: Role,
    name: String,
    portrait: Option<std::path::PathBuf>,
    patch: String,
    filter: TierListFilter,
    menu: Option<BuildsFilterMenu>,
    tab: BuildsDetailTab,
    grade: Option<TierGrade>,
    damage: Option<DamageType>,
    roles: Vec<RoleShare>,
    opponent: Option<OpponentChip>,
    kpis: Option<Kpis>,
    import_status: Option<String>,
    next_buy: Option<NextBuy>,
    styles: Vec<StylePill>,
    good: Vec<RivalSplash>,
    tough: Vec<RivalSplash>,
    build_loading: bool,
    build_error: Option<String>,
    build: Option<BuildPanel>,
    rune_page: Option<(EditableRunePage, bool)>,
    rune_catalog: Arc<RuneTreeCatalog>,
    matchups: MatchupPanel,
    stats: Option<StatsPanel>,
}

struct RoleShare {
    role: Role,
    rate: Option<f32>,
}

struct OpponentChip {
    name: String,
}

struct Kpis {
    win_rate: f32,
    pick_rate: f32,
    ban_rate: f32,
    games: u32,
    lane_rank: usize,
    lane_count: usize,
}

struct NextBuy {
    name: String,
    affordable: bool,
    gold_left: u32,
}

struct StylePill {
    index: usize,
    label: String,
    win_rate: f32,
    matches: u32,
    active: bool,
    keystone: Option<std::path::PathBuf>,
    core_item: Option<std::path::PathBuf>,
}

struct RivalSplash {
    champion_id: u32,
    name: String,
    delta: f32,
    art: Option<std::path::PathBuf>,
}

struct BuildPanel {
    primary_style_name: String,
    primary_icon: Option<std::path::PathBuf>,
    keystone: Option<RuneSlot>,
    primary_minors: Vec<RuneSlot>,
    sub_style_name: String,
    sub_icon: Option<std::path::PathBuf>,
    secondary_minors: Vec<RuneSlot>,
    shards: Vec<RuneSlot>,
    spells: [SpellSlot; 2],
    flash_on_f: bool,
    swap_spells: bool,
    starting: Vec<ItemSlot>,
    core: Vec<ItemSlot>,
    fourth: Vec<ItemChoice>,
    fifth: Vec<ItemChoice>,
    sixth: Vec<ItemChoice>,
    priority: Vec<char>,
    skill_order: String,
    live: LiveFlags,
}

struct RuneSlot {
    name: String,
    icon: Option<std::path::PathBuf>,
}

struct SpellSlot {
    name: String,
    icon: Option<std::path::PathBuf>,
    key: &'static str,
}

struct ItemSlot {
    name: String,
    icon: Option<std::path::PathBuf>,
}

struct ItemChoice {
    item: ItemSlot,
    win_rate: f32,
    matches: u32,
}

struct LiveFlags {
    starting: bool,
    core: bool,
    fourth: bool,
    fifth: bool,
    sixth: bool,
}

impl LiveFlags {
    fn from_highlight(highlight: Option<BuildRowHighlight>) -> Self {
        match highlight {
            Some(BuildRowHighlight::Starting) => Self {
                starting: true,
                core: false,
                fourth: false,
                fifth: false,
                sixth: false,
            },
            Some(BuildRowHighlight::CoreAndFourth) => Self {
                starting: false,
                core: true,
                fourth: true,
                fifth: false,
                sixth: false,
            },
            Some(BuildRowHighlight::FourthAndFifth) => Self {
                starting: false,
                core: false,
                fourth: true,
                fifth: true,
                sixth: false,
            },
            Some(BuildRowHighlight::FifthAndSixth) => Self {
                starting: false,
                core: false,
                fourth: false,
                fifth: true,
                sixth: true,
            },
            None => Self {
                starting: false,
                core: false,
                fourth: false,
                fifth: false,
                sixth: false,
            },
        }
    }
}

struct MatchupPanel {
    loading: bool,
    error: Option<String>,
    has_intel: bool,
    filter: BuildsMatchupFilter,
    sort: BuildsMatchupSort,
    counters: Vec<CounterRow>,
    synergies: Vec<SynergyRow>,
}

struct CounterRow {
    champion_id: u32,
    name: String,
    hard: bool,
    win_rate: f32,
    games: u32,
    portrait: Option<std::path::PathBuf>,
}

struct SynergyRow {
    name: String,
    role: Role,
    win_rate: f32,
    games: u32,
    portrait: Option<std::path::PathBuf>,
}

struct StatsPanel {
    wins: u32,
    losses: u32,
    lane: LaneCompare,
    win_trend: Vec<(String, f32)>,
    pick_trend: Vec<(String, f32)>,
    ban_trend: Vec<(String, f32)>,
    power: f32,
}

struct LaneCompare {
    win: f32,
    win_lane: f32,
    pick: f32,
    pick_lane: f32,
    ban: f32,
    ban_lane: f32,
    kda: f32,
    kda_lane: f32,
}

impl DetailModel {
    fn capture(state: &AppState) -> Option<Self> {
        let (champion_id, role) = state.builds_selected_champion?;
        let name = state.champion_name(champion_id);
        let (portrait, _) = champion_paths(state, champion_id, &name);
        let lane_count = lane_population(state, role);
        let (good, tough) = state
            .builds_matchup_intel
            .as_ref()
            .map(|intel| {
                (
                    rival_splashes(state, &intel.strong_counters, false),
                    rival_splashes(state, &intel.weak_counters, true),
                )
            })
            .unwrap_or_default();
        let entry = lane_entry(state, champion_id, role);
        let roles = role_shares(state, champion_id, role);
        let damage = state
            .builds_matchup_intel
            .as_ref()
            .map(|intel| intel.damage_type)
            .filter(|kind| *kind != DamageType::Unknown);
        let kpis = entry.as_ref().map(|entry| Kpis {
            win_rate: entry.win_rate,
            pick_rate: entry.pick_rate,
            ban_rate: entry.ban_rate,
            games: entry.play,
            lane_rank: entry.rank_in_list,
            lane_count,
        });
        let in_game =
            state.gameflow_phase == GameflowPhase::InProgress || state.live_state.is_some();
        let next_buy = if in_game {
            state.build_progress.as_ref().and_then(|progress| {
                progress.next_buy.as_ref().map(|advice| NextBuy {
                    name: advice.item_name.clone(),
                    affordable: advice.affordable_now,
                    gold_left: advice.gold_needed_from_pocket,
                })
            })
        } else {
            None
        };
        let highlight = if in_game {
            state
                .build_progress
                .as_ref()
                .map(|progress| progress.highlight)
        } else {
            None
        };
        let patch = state
            .tier_list_meta
            .as_ref()
            .map(|table| table.patch.clone())
            .filter(|patch| !patch.is_empty())
            .or_else(|| {
                state
                    .available_builds
                    .first()
                    .map(|build| build.patch.clone())
            })
            .filter(|patch| !patch.is_empty())
            .unwrap_or_else(|| state.ddragon_patch.clone());
        let styles = state
            .available_builds
            .iter()
            .enumerate()
            .map(|(index, build)| StylePill {
                index,
                label: build.style.label().to_string(),
                win_rate: build.win_rate(),
                matches: build.matches,
                active: index == state.selected_build_idx,
                keystone: build
                    .perk_ids
                    .first()
                    .copied()
                    .filter(|id| *id > 0)
                    .and_then(|id| state.icons.path(&IconKey::Rune(id))),
                core_item: build
                    .core_items
                    .first()
                    .copied()
                    .filter(|id| *id > 0)
                    .and_then(|id| state.icons.path(&IconKey::Item(id))),
            })
            .collect();
        let build = state
            .effective_selected_build()
            .map(|build| build_panel(state, &build, highlight));
        let (counters, synergies) = state
            .builds_matchup_intel
            .as_ref()
            .map(|intel| {
                visible_matchups(
                    intel,
                    state.builds_matchup_filter,
                    state.builds_matchup_sort,
                    &state.manual_opponent_query,
                )
            })
            .unwrap_or_default();
        Some(Self {
            role,
            name,
            portrait,
            patch,
            filter: state.tier_list_filter.clone(),
            menu: state.builds_open_menu,
            tab: state.builds_detail_tab,
            grade: entry.as_ref().map(|entry| entry.grade),
            damage,
            roles,
            opponent: state.manual_opponent_id.map(|id| OpponentChip {
                name: state.champion_name(id),
            }),
            kpis,
            import_status: state.import_status.clone(),
            next_buy,
            styles,
            good,
            tough,
            build_loading: state.build_loading,
            build_error: state.build_error.clone(),
            build,
            rune_page: state.current_rune_page(),
            rune_catalog: Arc::clone(&state.rune_catalog),
            matchups: MatchupPanel {
                loading: state.builds_matchup_loading,
                error: state.builds_matchup_error.clone(),
                has_intel: state.builds_matchup_intel.is_some(),
                filter: state.builds_matchup_filter,
                sort: state.builds_matchup_sort,
                counters: counters
                    .into_iter()
                    .map(|(entry, hard)| counter_row(state, entry, hard))
                    .collect(),
                synergies: synergies
                    .into_iter()
                    .map(|entry| synergy_row(state, entry))
                    .collect(),
            },
            stats: entry.as_ref().and_then(|entry| stats_from(state, entry)),
        })
    }
}

fn lane_entry(
    state: &AppState,
    champion_id: u32,
    role: Role,
) -> Option<yumyum_core::TierListEntry> {
    let table = state.tier_list_meta.as_ref()?;
    let filter = TierListFilter {
        role,
        off_meta: true,
        tier: None,
        search: String::new(),
        sort: TierListSort::Tier,
        sort_asc: false,
        ..state.tier_list_filter.clone()
    };
    build_tier_list(table, &state.tier_list_history, &filter)
        .into_iter()
        .find(|entry| entry.champion_id == champion_id && entry.role == role)
}

fn role_shares(state: &AppState, champion_id: u32, selected: Role) -> Vec<RoleShare> {
    let mut roles = state
        .tier_list_meta
        .as_ref()
        .map(|table| {
            champion_roles_in_meta(table, champion_id)
                .into_iter()
                .map(|(role, rate, _play)| RoleShare {
                    role,
                    rate: Some(unit_percent(rate)),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !roles.iter().any(|share| share.role == selected) {
        roles.insert(
            0,
            RoleShare {
                role: selected,
                rate: None,
            },
        );
    }
    roles
}

fn stats_from(state: &AppState, entry: &yumyum_core::TierListEntry) -> Option<StatsPanel> {
    let table = state.tier_list_meta.as_ref()?;
    let averages = lane_averages(table, entry.role);
    Some(StatsPanel {
        wins: entry.wins,
        losses: entry.play.saturating_sub(entry.wins),
        lane: LaneCompare {
            win: unit_percent(entry.win_rate),
            win_lane: unit_percent(averages.win_rate),
            pick: unit_percent(entry.pick_rate),
            pick_lane: unit_percent(averages.pick_rate),
            ban: unit_percent(entry.ban_rate),
            ban_lane: unit_percent(averages.ban_rate),
            kda: entry.kda,
            kda_lane: averages.kda,
        },
        win_trend: entry
            .trend
            .iter()
            .map(|point| (point.patch.clone(), unit_percent(point.win_rate)))
            .collect(),
        pick_trend: entry
            .trend
            .iter()
            .map(|point| (point.patch.clone(), unit_percent(point.pick_rate)))
            .collect(),
        ban_trend: entry
            .trend
            .iter()
            .map(|point| (point.patch.clone(), unit_percent(point.ban_rate)))
            .collect(),
        power: entry.power_score,
    })
}

fn build_panel(
    state: &AppState,
    build: &yumyum_core::ChampionBuild,
    highlight: Option<BuildRowHighlight>,
) -> BuildPanel {
    let perks = build.perk_ids.as_slice();
    let (spell_d, spell_f) = order_summoner_spells(
        build.summoner_spells,
        state.config.flash_on_f,
        state.config.swap_other_spells,
    );
    BuildPanel {
        primary_style_name: rune_style_name(build.primary_style_id).to_string(),
        primary_icon: rune_icon(state, build.primary_style_id),
        keystone: perks
            .first()
            .copied()
            .filter(|id| *id > 0)
            .map(|id| rune_slot(state, id)),
        primary_minors: perks
            .iter()
            .copied()
            .skip(1)
            .take(3)
            .filter(|id| *id > 0)
            .map(|id| rune_slot(state, id))
            .collect(),
        sub_style_name: rune_style_name(build.sub_style_id).to_string(),
        sub_icon: rune_icon(state, build.sub_style_id),
        secondary_minors: perks
            .iter()
            .copied()
            .skip(4)
            .take(2)
            .filter(|id| *id > 0)
            .map(|id| rune_slot(state, id))
            .collect(),
        shards: build
            .stat_shards
            .iter()
            .copied()
            .filter(|id| *id > 0)
            .take(3)
            .map(|id| rune_slot(state, id))
            .collect(),
        spells: [
            spell_slot(state, spell_d, "D"),
            spell_slot(state, spell_f, "F"),
        ],
        flash_on_f: state.config.flash_on_f,
        swap_spells: state.config.swap_other_spells,
        starting: build
            .starting_items
            .iter()
            .copied()
            .filter(|id| *id > 0)
            .map(|id| item_slot(state, id))
            .collect(),
        core: build
            .core_items
            .iter()
            .copied()
            .filter(|id| *id > 0)
            .map(|id| item_slot(state, id))
            .collect(),
        fourth: choice_slots(state, &build.fourth_options),
        fifth: choice_slots(state, &build.fifth_options),
        sixth: choice_slots(state, &build.sixth_options),
        priority: priority_letters(&build.skill_priority, &build.skill_order),
        skill_order: build.skill_order.to_ascii_uppercase(),
        live: LiveFlags::from_highlight(highlight),
    }
}

fn choice_slots(state: &AppState, options: &[yumyum_core::ItemOption]) -> Vec<ItemChoice> {
    options
        .iter()
        .filter(|option| option.item_id > 0)
        .take(3)
        .map(|option| ItemChoice {
            item: item_slot(state, option.item_id),
            win_rate: option.win_rate(),
            matches: option.matches,
        })
        .collect()
}

fn rune_slot(state: &AppState, id: u32) -> RuneSlot {
    RuneSlot {
        name: rune_name(id),
        icon: rune_icon(state, id),
    }
}

fn rune_icon(state: &AppState, id: u32) -> Option<std::path::PathBuf> {
    if id == 0 {
        None
    } else {
        state.icons.path(&IconKey::Rune(id))
    }
}

fn spell_slot(state: &AppState, id: u32, key: &'static str) -> SpellSlot {
    SpellSlot {
        name: summoner_spell_name(id).to_string(),
        icon: if id == 0 {
            None
        } else {
            state.icons.path(&IconKey::Spell(id))
        },
        key,
    }
}

fn item_slot(state: &AppState, id: u32) -> ItemSlot {
    ItemSlot {
        name: state.item_label(id),
        icon: state.icons.path(&IconKey::Item(id)),
    }
}

fn lane_population(state: &AppState, role: Role) -> usize {
    let Some(table) = state.tier_list_meta.as_ref() else {
        return 0;
    };
    let filter = TierListFilter {
        role,
        off_meta: true,
        tier: None,
        search: String::new(),
        sort: TierListSort::Tier,
        sort_asc: false,
        ..state.tier_list_filter.clone()
    };
    build_tier_list(table, &state.tier_list_history, &filter)
        .into_iter()
        .filter(|entry| entry.role == role)
        .count()
}

fn rival_splashes(state: &AppState, rows: &[DraftCounterEntry], tough: bool) -> Vec<RivalSplash> {
    let mut rows = rows.to_vec();
    if tough {
        rows.sort_by(|left, right| left.my_win_rate.total_cmp(&right.my_win_rate));
    } else {
        rows.sort_by(|left, right| right.my_win_rate.total_cmp(&left.my_win_rate));
    }
    rows.into_iter()
        .take(4)
        .map(|entry| {
            let (_, art) = champion_paths(state, entry.champion_id, &entry.champion_name);
            RivalSplash {
                champion_id: entry.champion_id,
                name: entry.champion_name,
                delta: unit_percent(entry.my_win_rate) - 50.0,
                art,
            }
        })
        .collect()
}

fn counter_row(state: &AppState, entry: DraftCounterEntry, hard: bool) -> CounterRow {
    let (portrait, _) = champion_paths(state, entry.champion_id, &entry.champion_name);
    CounterRow {
        champion_id: entry.champion_id,
        name: entry.champion_name,
        hard,
        win_rate: unit_percent(entry.my_win_rate),
        games: entry.play,
        portrait,
    }
}

fn synergy_row(state: &AppState, entry: DraftSynergyEntry) -> SynergyRow {
    let (portrait, _) = champion_paths(state, entry.champion_id, &entry.champion_name);
    SynergyRow {
        name: entry.champion_name,
        role: entry.position,
        win_rate: unit_percent(entry.win_rate),
        games: entry.play,
        portrait,
    }
}

fn visible_matchups(
    intel: &ChampionMatchupIntel,
    filter: BuildsMatchupFilter,
    sort: BuildsMatchupSort,
    query: &str,
) -> (Vec<(DraftCounterEntry, bool)>, Vec<DraftSynergyEntry>) {
    let mut counters = Vec::new();
    if matches!(
        filter,
        BuildsMatchupFilter::All | BuildsMatchupFilter::HardCounters
    ) {
        for entry in &intel.weak_counters {
            if name_hit(&entry.champion_name, query) {
                counters.push((entry.clone(), true));
            }
        }
    }
    if matches!(
        filter,
        BuildsMatchupFilter::All | BuildsMatchupFilter::EasyMatchups
    ) {
        for entry in &intel.strong_counters {
            if !name_hit(&entry.champion_name, query) {
                continue;
            }
            if let Some(existing) = counters
                .iter_mut()
                .find(|(row, _)| row.champion_id == entry.champion_id)
            {
                if entry.play > existing.0.play {
                    *existing = (entry.clone(), false);
                }
                continue;
            }
            counters.push((entry.clone(), false));
        }
    }
    sort_counters(&mut counters, filter, sort);
    let synergies = if matches!(
        filter,
        BuildsMatchupFilter::All | BuildsMatchupFilter::Synergies
    ) {
        let mut rows: Vec<_> = intel
            .synergies
            .iter()
            .filter(|entry| name_hit(&entry.champion_name, query))
            .cloned()
            .collect();
        sort_synergies(&mut rows, sort);
        rows
    } else {
        Vec::new()
    };
    (counters, synergies)
}

fn sort_counters(
    rows: &mut [(DraftCounterEntry, bool)],
    filter: BuildsMatchupFilter,
    sort: BuildsMatchupSort,
) {
    let worst_first =
        filter == BuildsMatchupFilter::HardCounters && sort == BuildsMatchupSort::WinRate;
    rows.sort_by(|left, right| {
        let ordering = match sort {
            BuildsMatchupSort::Games => right.0.play.cmp(&left.0.play),
            BuildsMatchupSort::WinRate => {
                let ordering = left.0.my_win_rate.total_cmp(&right.0.my_win_rate);
                if worst_first {
                    ordering
                } else {
                    ordering.reverse()
                }
            }
        };
        ordering
            .then(right.0.play.cmp(&left.0.play))
            .then(left.0.champion_id.cmp(&right.0.champion_id))
    });
}

fn sort_synergies(rows: &mut [DraftSynergyEntry], sort: BuildsMatchupSort) {
    rows.sort_by(|left, right| {
        let ordering = match sort {
            BuildsMatchupSort::Games => right.play.cmp(&left.play),
            BuildsMatchupSort::WinRate => right.win_rate.total_cmp(&left.win_rate),
        };
        ordering
            .then(right.play.cmp(&left.play))
            .then(left.champion_id.cmp(&right.champion_id))
            .then(left.position.ugg_int().cmp(&right.position.ugg_int()))
    });
}

fn name_hit(name: &str, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty() || name.to_lowercase().contains(&needle)
}

fn unit_percent(value: f32) -> f32 {
    if !value.is_finite() || value < 0.0 {
        0.0
    } else if value <= 1.0 {
        value * 100.0
    } else {
        value.min(100.0)
    }
}

fn priority_letters(priority: &str, order: &str) -> Vec<char> {
    let source = if priority.trim().is_empty() {
        order
    } else {
        priority
    };
    let mut letters = Vec::new();
    for ch in source.chars() {
        let ch = ch.to_ascii_uppercase();
        if matches!(ch, 'Q' | 'W' | 'E') && !letters.contains(&ch) {
            letters.push(ch);
        }
        if letters.len() == 3 {
            break;
        }
    }
    letters
}

fn top_bar(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .id("detail-command")
                .w_full()
                .h(px(40.))
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(8.))
                .overflow_x_scroll()
                .child(shadcn::button(
                    "detail-back",
                    "← Tier list",
                    ButtonVariant::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.back_to_tier_list(cx));
                    }),
                ))
                .child(
                    div()
                        .min_w(px(0.))
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .overflow_hidden()
                        .child(crumb("Tier list"))
                        .child(crumb("/"))
                        .child(
                            div()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t(model.name.clone())),
                        ),
                )
                .child(role_switch(model.role, true, cx))
                .child(filter_menu_chips(&model.filter, model.menu, cx)),
        )
        .when(model.menu.is_some(), |column| {
            column.child(filter_menu_tray(&model.filter, model.menu, cx))
        })
        .into_any_element()
}

fn crumb(text: &str) -> AnyElement {
    div()
        .text_sm()
        .text_color(theme::muted_fg())
        .flex_shrink_0()
        .child(t(text.to_string()))
        .into_any_element()
}

fn hero(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .rounded(px(12.))
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border())
        .child(portrait_mark(model))
        .child(
            div()
                .flex_1()
                .min_w(px(220.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .overflow_hidden()
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::foreground())
                        .child(t(model.name.clone())),
                )
                .child(identity_chips(model, cx))
                .child(role_share_chips(&model.roles, model.role, cx)),
        )
        .child(action_cluster(model, cx))
        .into_any_element()
}

fn portrait_mark(model: &DetailModel) -> AnyElement {
    let mut frame = div()
        .relative()
        .w(px(76.))
        .h(px(76.))
        .flex_shrink_0()
        .child(framed_icon(
            model.portrait.clone(),
            &initials(&model.name),
            76.,
            12.,
        ));
    if let Some(grade) = model.grade {
        frame = frame.child(
            div()
                .absolute()
                .top(px(-6.))
                .left(px(-6.))
                .child(tier_badge(grade)),
        );
    }
    frame.into_any_element()
}

fn identity_chips(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .when(!model.patch.is_empty(), |row| {
            row.child(shadcn::badge(
                format!("Patch {}", model.patch),
                BadgeVariant::Secondary,
            ))
        })
        .when_some(model.damage, |row, damage| row.child(damage_badge(damage)))
        .when_some(model.opponent.as_ref(), |row, opponent| {
            let label = format!("vs. {} ×", opponent.name);
            row.child(shadcn::button(
                "detail-clear-opponent",
                label,
                ButtonVariant::Outline,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| {
                        state.select_builds_opponent(None, cx);
                    });
                }),
            ))
        })
        .into_any_element()
}

fn role_share_chips(
    roles: &[RoleShare],
    selected: Role,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
    for share in roles {
        let role = share.role;
        let active = role == selected;
        let label = match share.rate {
            Some(rate) if rate > 0.0 => format!("{} {:.0}%", role.short_label(), rate),
            _ => role.short_label().to_string(),
        };
        row = row.child(
            div()
                .id(("detail-share", role.ugg_int() as usize))
                .h(px(24.))
                .px(px(8.))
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
                    theme::secondary()
                } else {
                    theme::muted_bg()
                })
                .cursor(CursorStyle::PointingHand)
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(theme::foreground())
                .hover(|style| style.bg(theme::accent()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.set_builds_detail_role(role, cx));
                }))
                .child(t(label)),
        );
    }
    row.into_any_element()
}

fn action_cluster(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let failed = model.import_status.as_deref().is_some_and(import_failed);
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(8.))
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(6.))
                .child(import_button(
                    "detail-import-runes",
                    "Runes",
                    ImportRequest::runes(),
                    ButtonVariant::Outline,
                    cx,
                ))
                .child(import_button(
                    "detail-import-items",
                    "Items",
                    ImportRequest::items(),
                    ButtonVariant::Outline,
                    cx,
                ))
                .child(import_button(
                    "detail-import-spells",
                    "Spells",
                    ImportRequest::spells(),
                    ButtonVariant::Outline,
                    cx,
                ))
                .child(import_button(
                    "detail-import-all",
                    "Import All",
                    ImportRequest::all(),
                    ButtonVariant::Primary,
                    cx,
                )),
        )
        .when_some(model.import_status.clone(), |column, status| {
            column.child(
                div()
                    .max_w(px(280.))
                    .text_xs()
                    .text_color(if failed {
                        theme::destructive()
                    } else {
                        theme::muted_fg()
                    })
                    .child(t(status)),
            )
        })
        .when_some(model.next_buy.as_ref(), |column, buy| {
            column.child(next_buy_line(buy))
        })
        .into_any_element()
}

fn next_buy_line(buy: &NextBuy) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t("Next buy")),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(buy.name.clone())),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if buy.affordable {
                    theme::green_win()
                } else {
                    theme::muted_fg()
                })
                .child(t(if buy.affordable {
                    "Ready".to_string()
                } else {
                    format!("{}g", buy.gold_left)
                })),
        )
        .into_any_element()
}

fn kpi_strip(kpis: Option<&Kpis>, grade: Option<TierGrade>) -> AnyElement {
    let Some(kpis) = kpis else {
        return inline_note(
            "No lane stats",
            "This champion has no row for the selected role in the current tier list.",
            false,
        );
    };
    let win_percent = kpis.win_rate * 100.0;
    div()
        .id("detail-kpis")
        .w_full()
        .min_w(px(0.))
        .flex()
        .overflow_x_scroll()
        .rounded(px(10.))
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border())
        .child(kpi_cell(tier_value(grade), "Tier", false))
        .child(kpi_cell(
            kpi_value(
                rank_text(kpis.lane_rank, kpis.lane_count),
                theme::foreground(),
            ),
            "Rank",
            false,
        ))
        .child(kpi_cell(
            kpi_value(
                format_rate(kpis.win_rate),
                theme::winrate_color(win_percent),
            ),
            "Win rate",
            false,
        ))
        .child(kpi_cell(
            kpi_value(format_rate(kpis.pick_rate), theme::foreground()),
            "Pick rate",
            false,
        ))
        .child(kpi_cell(
            kpi_value(format_rate(kpis.ban_rate), theme::foreground()),
            "Ban rate",
            false,
        ))
        .child(kpi_cell(
            kpi_value(format_grouped(kpis.games), theme::foreground()),
            "Matches",
            true,
        ))
        .into_any_element()
}

fn tier_value(grade: Option<TierGrade>) -> AnyElement {
    match grade {
        Some(grade) => {
            let (_, ink, _) = theme::tier_grade_colors(grade);
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(ink)
                .child(t(grade.label().to_string()))
                .into_any_element()
        }
        None => kpi_value("—".to_string(), theme::muted_fg()),
    }
}

fn kpi_value(text: String, color: Rgba) -> AnyElement {
    div()
        .text_lg()
        .font_weight(FontWeight::BOLD)
        .whitespace_nowrap()
        .text_color(color)
        .child(t(text))
        .into_any_element()
}

fn kpi_cell(value: AnyElement, label: &str, last: bool) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(108.))
        .px(px(8.))
        .py(px(12.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.))
        .when(!last, |cell| {
            cell.border_r_1().border_color(theme::border_subtle())
        })
        .child(value)
        .child(
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(label.to_string())),
        )
        .into_any_element()
}

fn rank_text(rank: usize, total: usize) -> String {
    if rank == 0 {
        "—".to_string()
    } else if total == 0 {
        format!("#{rank}")
    } else {
        format!("#{rank} / {total}")
    }
}

fn detail_tabs(selected: BuildsDetailTab, cx: &mut Context<MainWindowView>) -> AnyElement {
    let mut tabs = div()
        .w_full()
        .flex()
        .items_end()
        .border_b_1()
        .border_color(theme::border());
    for (index, tab) in BuildsDetailTab::ALL.iter().copied().enumerate() {
        let active = tab == selected;
        tabs = tabs.child(
            div()
                .id(("detail-tab", index))
                .h(px(40.))
                .px(px(14.))
                .mb(px(-1.))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(if active {
                    theme::foreground()
                } else {
                    theme::with_alpha(0x000000, 0.0)
                })
                .cursor(CursorStyle::PointingHand)
                .text_sm()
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
                    this.state
                        .update(cx, |state, cx| state.set_builds_detail_tab(tab, cx));
                }))
                .child(t(tab.label())),
        );
    }
    tabs.into_any_element()
}

fn overview_tab(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .when(!model.styles.is_empty(), |page| {
            page.child(style_row(&model.styles, cx))
        })
        .when(model.build_loading, |page| {
            page.child(inline_note(
                "Loading build",
                "Fetching runes, items, and skill order.",
                false,
            ))
        })
        .when(model.build_error.is_some(), |page| {
            page.child(retry_block(
                "Couldn't load the build",
                model.build_error.as_deref().unwrap_or("Unknown error"),
                true,
                "detail-build-retry",
                cx,
            ))
        })
        .child(match &model.build {
            Some(build) => workbench(model, build, cx),
            None if model.build_loading || model.build_error.is_some() => div().into_any_element(),
            None => retry_block(
                "No build yet",
                "No published build for this champion and role.",
                false,
                "detail-build-empty",
                cx,
            ),
        })
        .when(
            !model.good.is_empty() || !model.tough.is_empty() || model.matchups.loading,
            |page| page.child(matchup_spotlight(model, cx)),
        )
        .when_some(model.stats.as_ref(), |page, stats| {
            page.child(trend_row(stats))
        })
        .into_any_element()
}

fn style_row(styles: &[StylePill], cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .id("build-styles")
        .w_full()
        .min_w(px(0.))
        .overflow_x_scroll()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(styles.iter().map(|style| style_card(style, cx))),
        )
        .into_any_element()
}

fn style_card(style: &StylePill, cx: &mut Context<MainWindowView>) -> AnyElement {
    let index = style.index;
    div()
        .id(("detail-style", index))
        .h(px(64.))
        .px(px(10.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(if style.active {
            theme::foreground()
        } else {
            theme::border()
        })
        .bg(if style.active {
            theme::secondary()
        } else {
            theme::card_bg()
        })
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::accent()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.select_build(index, cx));
        }))
        .child(framed_icon(style.keystone.clone(), "R", 28., 6.))
        .child(framed_icon(style.core_item.clone(), "I", 28., 6.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_nowrap()
                        .text_color(theme::foreground())
                        .child(t(style.label.clone())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::winrate_color(style.win_rate))
                                .child(t(format_percent_value(style.win_rate))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::muted_fg())
                                .child(t(format!("{} games", format_games(style.matches)))),
                        ),
                ),
        )
        .into_any_element()
}

fn workbench(
    model: &DetailModel,
    build: &BuildPanel,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(16.))
                .child(runes_column(model, build, cx))
                .child(kit_column(build)),
        )
        .child(skill_surface(build))
        .into_any_element()
}

fn runes_column(
    model: &DetailModel,
    build: &BuildPanel,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    surface()
        .flex_1()
        .min_w(px(300.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_title("Runes"))
        .child(rune_board(build))
        .when_some(model.rune_page.as_ref(), |column, page| {
            column.child(rune_editor::render(
                "builds",
                &page.0,
                page.1,
                &model.rune_catalog,
                cx,
            ))
        })
        .into_any_element()
}

fn rune_board(build: &BuildPanel) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(rune_tree(
            &build.primary_style_name,
            build.primary_icon.clone(),
            build.keystone.as_ref(),
            &build.primary_minors,
        ))
        .child(rune_tree(
            &build.sub_style_name,
            build.sub_icon.clone(),
            None,
            &build.secondary_minors,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(field_label("Stat shards"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .children(build.shards.iter().map(|shard| {
                            framed_icon(shard.icon.clone(), &initials(&shard.name), 28., 6.)
                        })),
                ),
        )
        .into_any_element()
}

fn rune_tree(
    name: &str,
    icon: Option<std::path::PathBuf>,
    keystone: Option<&RuneSlot>,
    minors: &[RuneSlot],
) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w(px(0.))
                .child(framed_icon(icon, &initials(name), 22., 5.))
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(name.to_string())),
                ),
        )
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(8.))
                .flex_wrap()
                .when_some(keystone, |row, rune| {
                    row.child(framed_icon(
                        rune.icon.clone(),
                        &initials(&rune.name),
                        38.,
                        8.,
                    ))
                })
                .children(
                    minors
                        .iter()
                        .map(|rune| framed_icon(rune.icon.clone(), &initials(&rune.name), 28., 6.)),
                ),
        )
        .into_any_element()
}

fn kit_column(build: &BuildPanel) -> AnyElement {
    surface()
        .flex_1()
        .min_w(px(320.))
        .max_w(px(560.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_wrap()
                .gap(px(16.))
                .child(spells_block(build))
                .child(priority_block(&build.priority)),
        )
        .child(div().w_full().h(px(1.)).bg(theme::border_subtle()))
        .child(item_path(build))
        .into_any_element()
}

fn spells_block(build: &BuildPanel) -> AnyElement {
    let flash = if build.flash_on_f {
        "Flash on F"
    } else {
        "Flash on D"
    };
    div()
        .flex_1()
        .min_w(px(180.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(field_label("Summoner spells"))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .children(build.spells.iter().map(spell_tile)),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(flash)),
        )
        .when(build.swap_spells, |column| {
            column.child(
                div()
                    .text_xs()
                    .text_color(theme::muted_fg())
                    .child(t("Other spells swap")),
            )
        })
        .into_any_element()
}

fn spell_tile(spell: &SpellSlot) -> AnyElement {
    div()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .relative()
                .w(px(38.))
                .h(px(38.))
                .flex_shrink_0()
                .child(framed_icon(
                    spell.icon.clone(),
                    &initials(&spell.name),
                    38.,
                    8.,
                ))
                .child(
                    div()
                        .absolute()
                        .bottom(px(-2.))
                        .right(px(-2.))
                        .min_w(px(14.))
                        .h(px(14.))
                        .px(px(3.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .bg(photo_scrim())
                        .text_size(px(9.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(photo_ink())
                        .child(t(spell.key)),
                ),
        )
        .child(
            div()
                .max_w(px(120.))
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_sm()
                .text_color(theme::foreground())
                .child(t(spell.name.clone())),
        )
        .into_any_element()
}

fn priority_block(letters: &[char]) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(field_label("Skill priority"))
        .child(if letters.is_empty() {
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t("Not available"))
                .into_any_element()
        } else {
            let mut row = div().flex().items_center().gap(px(4.));
            for (index, letter) in letters.iter().enumerate() {
                if index > 0 {
                    row = row.child(div().text_sm().text_color(theme::muted_fg()).child(t("→")));
                }
                let first = index == 0;
                row = row.child(
                    div()
                        .w(px(28.))
                        .h(px(28.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(if first {
                            theme::foreground()
                        } else {
                            theme::border_subtle()
                        })
                        .bg(if first {
                            theme::secondary()
                        } else {
                            theme::muted_bg()
                        })
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::foreground())
                        .child(t(letter.to_string())),
                );
            }
            row.into_any_element()
        })
        .into_any_element()
}

fn item_path(build: &BuildPanel) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(16.))
                .child(path_group(
                    "Starting",
                    build.live.starting,
                    item_flow(&build.starting, 36., false),
                ))
                .child(path_group(
                    "Core items",
                    build.live.core,
                    item_flow(&build.core, 38., true),
                )),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(16.))
                .child(option_column("4th item", &build.fourth, build.live.fourth))
                .child(option_column("5th item", &build.fifth, build.live.fifth))
                .child(option_column("6th item", &build.sixth, build.live.sixth)),
        )
        .into_any_element()
}

fn path_group(title: &str, live: bool, body: AnyElement) -> AnyElement {
    div()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .when(live, |group| {
            group
                .px(px(8.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(theme::accent())
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(title.to_string())),
                )
                .when(live, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::green_win())
                            .child(t("Live")),
                    )
                }),
        )
        .child(body)
        .into_any_element()
}

fn item_flow(items: &[ItemSlot], size: f32, arrows: bool) -> AnyElement {
    if items.is_empty() {
        return div()
            .text_xs()
            .text_color(theme::muted_fg())
            .child(t("—"))
            .into_any_element();
    }
    let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
    for (index, item) in items.iter().enumerate() {
        if arrows && index > 0 {
            row = row.child(div().text_sm().text_color(theme::muted_fg()).child(t("→")));
        }
        row = row.child(framed_icon(
            item.icon.clone(),
            &initials(&item.name),
            size,
            8.,
        ));
    }
    row.into_any_element()
}

fn option_column(title: &str, options: &[ItemChoice], live: bool) -> AnyElement {
    path_group(
        title,
        live,
        if options.is_empty() {
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t("—"))
                .into_any_element()
        } else {
            let mut column = div().flex().flex_col().gap(px(8.));
            for option in options.iter().take(3) {
                column =
                    column.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(framed_icon(
                                option.item.icon.clone(),
                                &initials(&option.item.name),
                                32.,
                                6.,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme::winrate_color(option.win_rate))
                                            .child(t(format_percent_value(option.win_rate))),
                                    )
                                    .child(div().text_xs().text_color(theme::muted_fg()).child(t(
                                        format!("{} games", format_games(option.matches)),
                                    ))),
                            ),
                    );
            }
            column.into_any_element()
        },
    )
}

fn skill_surface(build: &BuildPanel) -> AnyElement {
    surface()
        .w_full()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title("Skill path"))
        .child(skill_matrix(&build.skill_order))
        .into_any_element()
}

fn skill_matrix(order: &str) -> AnyElement {
    if order.trim().is_empty() {
        return inline_note(
            "Skill path",
            "The level-by-level order is not available for this build.",
            false,
        );
    }
    let mut body = div().flex().flex_col().gap(px(3.));
    for skill in ['Q', 'W', 'E', 'R'] {
        let mut skill_row = div().flex().items_center().gap(px(3.));
        skill_row = skill_row.child(
            div()
                .w(px(22.))
                .h(px(26.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::foreground())
                .child(t(skill.to_string())),
        );
        for level in 1..=18 {
            let taken = skill_at(order, level) == Some(skill);
            skill_row = skill_row.child(skill_cell(taken, level));
        }
        body = body.child(skill_row);
    }
    div()
        .id("skill-matrix-scroll")
        .w_full()
        .min_w(px(0.))
        .overflow_x_scroll()
        .child(body)
        .into_any_element()
}

fn skill_at(order: &str, level: u32) -> Option<char> {
    order
        .chars()
        .nth(level.saturating_sub(1) as usize)
        .map(|ch| ch.to_ascii_uppercase())
        .filter(|ch| matches!(ch, 'Q' | 'W' | 'E' | 'R'))
}

fn skill_cell(active: bool, level: u32) -> AnyElement {
    let mut cell = div()
        .w(px(26.))
        .h(px(26.))
        .flex_shrink_0()
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center();
    if active {
        cell = cell
            .bg(theme::primary())
            .text_color(theme::primary_fg())
            .text_size(px(10.))
            .font_weight(FontWeight::BOLD)
            .child(t(level.to_string()));
    } else {
        cell = cell.bg(theme::muted_bg());
    }
    cell.into_any_element()
}

fn matchup_spotlight(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if model.good.is_empty() && model.tough.is_empty() {
        return if model.matchups.loading {
            inline_note(
                "Loading matchups",
                "Fetching who this champion beats and who beats them.",
                false,
            )
        } else {
            div().into_any_element()
        };
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_end()
        .gap(px(16.))
        .when(!model.good.is_empty(), |row| {
            row.child(splash_group("Good against", &model.good, cx))
        })
        .child(all_matchups_card(cx))
        .when(!model.tough.is_empty(), |row| {
            row.child(splash_group("Tough matchups", &model.tough, cx))
        })
        .into_any_element()
}

fn splash_group(title: &str, rows: &[RivalSplash], cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(200.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(field_label(title))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(rows.iter().map(|row| rival_card(row, cx))),
        )
        .into_any_element()
}

fn rival_card(row: &RivalSplash, cx: &mut Context<MainWindowView>) -> AnyElement {
    let champion_id = row.champion_id;
    div()
        .id(("spotlight-rival", champion_id as usize))
        .relative()
        .w(px(86.))
        .h(px(148.))
        .flex_shrink_0()
        .rounded(px(8.))
        .overflow_hidden()
        .border_1()
        .border_color(theme::image_outline())
        .bg(theme::secondary())
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.border_color(theme::foreground()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.select_builds_opponent(Some(champion_id), cx);
            });
        }))
        .child(splash_fill(row.art.clone(), &row.name))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(78.))
                .bg(photo_veil()),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(52.))
                .bg(photo_scrim()),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .px(px(6.))
                .pb(px(6.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(photo_delta(row.delta))
                        .child(t(format_delta(row.delta))),
                )
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(photo_ink())
                        .child(t(row.name.clone())),
                ),
        )
        .into_any_element()
}

fn all_matchups_card(cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .id("detail-all-matchups")
        .w(px(86.))
        .h(px(148.))
        .flex_shrink_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::secondary())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .px(px(6.))
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::accent()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.set_builds_detail_tab(BuildsDetailTab::Matchups, cx);
            });
        }))
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::foreground())
                .child(t("+")),
        )
        .child(
            div()
                .text_xs()
                .text_center()
                .text_color(theme::muted_fg())
                .child(t("All matchups")),
        )
        .into_any_element()
}

fn trend_row(stats: &StatsPanel) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_start()
        .gap(px(12.))
        .child(trend_pane(
            "Win rate trend",
            &stats.win_trend,
            Some(50.0),
            theme::green_win(),
            theme::with_alpha(theme::palette().positive, 0.2),
        ))
        .child(trend_pane(
            "Pick rate trend",
            &stats.pick_trend,
            None,
            theme::blue_order(),
            theme::with_alpha(theme::blue_order_hex(), 0.2),
        ))
        .child(trend_pane(
            "Ban rate trend",
            &stats.ban_trend,
            None,
            theme::amber_warn(),
            theme::with_alpha(theme::palette().warning, 0.2),
        ))
        .into_any_element()
}

fn trend_pane(
    title: &str,
    points: &[(String, f32)],
    baseline: Option<f32>,
    line: Rgba,
    fill: Rgba,
) -> AnyElement {
    surface()
        .flex_1()
        .min_w(px(220.))
        .p(px(12.))
        .child(if points.is_empty() {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(section_title(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t("No patch history yet.")),
                )
                .into_any_element()
        } else {
            charts::patch_trend_detail_chart(
                title,
                points.to_vec(),
                baseline,
                "%",
                line,
                fill,
                112.,
            )
        })
        .into_any_element()
}

fn matchups_tab(
    model: &DetailModel,
    opponent_input: impl IntoElement,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let panel = &model.matchups;
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(matchup_filters(panel, opponent_input, cx))
        .child(
            surface()
                .w_full()
                .px(px(12.))
                .py(px(4.))
                .child(matchup_body(panel, cx)),
        )
        .into_any_element()
}

fn matchup_filters(
    panel: &MatchupPanel,
    opponent_input: impl IntoElement,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .id("matchup-command")
        .w_full()
        .h(px(40.))
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_x_scroll()
        .child(
            div()
                .w(px(220.))
                .max_w(px(220.))
                .flex_shrink_0()
                .child(opponent_input),
        )
        .child(matchup_filter_segments(panel.filter, cx))
        .child(div().flex_1().min_w(px(8.)))
        .child(matchup_sort_segments(panel.sort, cx))
        .into_any_element()
}

fn matchup_filter_segments(
    selected: BuildsMatchupFilter,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut bar = segment_bar();
    for (index, filter) in BuildsMatchupFilter::ALL.iter().copied().enumerate() {
        bar = bar.child(segment(
            ("matchup-filter", index),
            filter.label(),
            filter == selected,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_builds_matchup_filter(filter, cx));
            }),
        ));
    }
    bar.into_any_element()
}

fn matchup_sort_segments(
    selected: BuildsMatchupSort,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut bar = segment_bar();
    for (index, sort) in BuildsMatchupSort::ALL.iter().copied().enumerate() {
        bar = bar.child(segment(
            ("matchup-sort", index),
            sort.label(),
            sort == selected,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_builds_matchup_sort(sort, cx));
            }),
        ));
    }
    bar.into_any_element()
}

fn segment_bar() -> gpui::Div {
    div()
        .h(px(32.))
        .px(px(2.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(2.))
        .rounded(px(8.))
        .bg(theme::muted_bg())
}

fn segment(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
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
        .on_click(on_click)
        .child(t(label))
        .into_any_element()
}

fn matchup_body(panel: &MatchupPanel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if panel.loading {
        return inline_note(
            "Loading matchups",
            "Fetching counters and duo synergies for this champion.",
            false,
        );
    }
    if let Some(error) = &panel.error {
        return retry_block(
            "Couldn't load matchups",
            error,
            true,
            "detail-matchup-retry",
            cx,
        );
    }
    if !panel.has_intel {
        return retry_block(
            "No matchup data",
            "Counters are not available for this champion yet.",
            false,
            "detail-matchup-empty",
            cx,
        );
    }
    if panel.counters.is_empty() && panel.synergies.is_empty() {
        return div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .py(px(8.))
            .child(inline_note(
                "No matchups",
                "Nothing matches this search or filter.",
                false,
            ))
            .child(shadcn::button(
                "detail-matchup-reset",
                "Reset filters",
                ButtonVariant::Outline,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.reset_builds_matchup_filters(cx));
                }),
            ))
            .into_any_element();
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .when(!panel.counters.is_empty(), |column| {
            column
                .child(div().pt(px(8.)).child(section_title(match panel.filter {
                    BuildsMatchupFilter::HardCounters => "Hard counters",
                    BuildsMatchupFilter::EasyMatchups => "Easy matchups",
                    _ => "Counters",
                })))
                .children(panel.counters.iter().map(|row| counter_line(row, cx)))
        })
        .when(!panel.synergies.is_empty(), |column| {
            column
                .child(div().pt(px(12.)).child(section_title("Duo synergies")))
                .children(panel.synergies.iter().map(synergy_line))
        })
        .into_any_element()
}

fn counter_line(row: &CounterRow, cx: &mut Context<MainWindowView>) -> AnyElement {
    let champion_id = row.champion_id;
    let delta = row.win_rate - 50.0;
    div()
        .w_full()
        .min_w(px(0.))
        .h(px(54.))
        .flex()
        .items_center()
        .gap(px(10.))
        .border_b_1()
        .border_color(theme::border_subtle())
        .child(framed_icon(
            row.portrait.clone(),
            &initials(&row.name),
            36.,
            8.,
        ))
        .child(
            div()
                .min_w(px(96.))
                .flex_1()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(row.name.clone())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t(if row.hard { "Hard" } else { "Easy" })),
                ),
        )
        .child(
            div()
                .w(px(140.))
                .min_w(px(80.))
                .flex_1()
                .child(charts::matchup_winrate_bar(row.win_rate)),
        )
        .child(
            div()
                .w(px(64.))
                .flex_shrink_0()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::winrate_color(row.win_rate))
                .child(t(format_percent_value(row.win_rate))),
        )
        .child(
            div()
                .w(px(52.))
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if delta > 0.05 {
                    theme::green_win()
                } else if delta < -0.05 {
                    theme::red_chaos()
                } else {
                    theme::muted_fg()
                })
                .child(t(signed_points(delta))),
        )
        .child(
            div()
                .w(px(72.))
                .flex_shrink_0()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(format!("{} games", format_games(row.games)))),
        )
        .child(shadcn::button(
            ("view-vs", champion_id as usize),
            "View vs build",
            ButtonVariant::Outline,
            cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.select_builds_opponent(Some(champion_id), cx);
                });
            }),
        ))
        .into_any_element()
}

fn synergy_line(row: &SynergyRow) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .h(px(54.))
        .flex()
        .items_center()
        .gap(px(10.))
        .border_b_1()
        .border_color(theme::border_subtle())
        .child(framed_icon(
            row.portrait.clone(),
            &initials(&row.name),
            36.,
            8.,
        ))
        .child(
            div()
                .min_w(px(96.))
                .flex_1()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(row.name.clone())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted_fg())
                        .child(t(row.role.short_label())),
                ),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::winrate_color(row.win_rate))
                .child(t(format_percent_value(row.win_rate))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(format!("{} games", format_games(row.games)))),
        )
        .into_any_element()
}

fn stats_tab(model: &DetailModel) -> AnyElement {
    let Some(stats) = &model.stats else {
        return inline_note(
            "No lane stats",
            "This champion is not in the tier list for the selected role.",
            false,
        );
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(16.))
                .child(win_pane(stats))
                .child(lane_pane(&stats.lane)),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(16.))
                .child(trend_pane(
                    "Win rate trend",
                    &stats.win_trend,
                    Some(50.0),
                    theme::green_win(),
                    theme::with_alpha(theme::palette().positive, 0.2),
                ))
                .child(trend_pane(
                    "Pick rate trend",
                    &stats.pick_trend,
                    None,
                    theme::blue_order(),
                    theme::with_alpha(theme::blue_order_hex(), 0.2),
                )),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(16.))
                .child(role_pane(&model.roles))
                .child(power_pane(stats.power, model.grade, model.damage)),
        )
        .into_any_element()
}

fn win_pane(stats: &StatsPanel) -> AnyElement {
    surface()
        .flex_1()
        .min_w(px(240.))
        .p(px(16.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .child(section_title("Win rate"))
        .child(charts::winrate_donut_chart(stats.wins, stats.losses, 92.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::green_win())
                        .child(t(format!("{} wins", stats.wins))),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::red_chaos())
                        .child(t(format!("{} losses", stats.losses))),
                ),
        )
        .into_any_element()
}

fn lane_pane(lane: &LaneCompare) -> AnyElement {
    surface()
        .flex_1()
        .min_w(px(280.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title("Lane benchmark"))
        .child(compare_row(CompareSpec {
            label: "Win rate",
            value: format_percent_value(lane.win),
            ratio: (lane.win / 100.0).clamp(0.0, 1.0),
            fill: theme::winrate_color(lane.win),
            delta: lane.win - lane.win_lane,
            suffix: " pp",
        }))
        .child(compare_row(CompareSpec {
            label: "Pick rate",
            value: format_percent_value(lane.pick),
            ratio: (lane.pick / 20.0).clamp(0.0, 1.0),
            fill: theme::blue_order(),
            delta: lane.pick - lane.pick_lane,
            suffix: " pp",
        }))
        .child(compare_row(CompareSpec {
            label: "Ban rate",
            value: format_percent_value(lane.ban),
            ratio: (lane.ban / 30.0).clamp(0.0, 1.0),
            fill: theme::amber_warn(),
            delta: lane.ban - lane.ban_lane,
            suffix: " pp",
        }))
        .child(compare_row(CompareSpec {
            label: "KDA",
            value: format_kda(lane.kda),
            ratio: (lane.kda / 6.0).clamp(0.0, 1.0),
            fill: theme::kda_color(lane.kda),
            delta: lane.kda - lane.kda_lane,
            suffix: "",
        }))
        .into_any_element()
}

struct CompareSpec {
    label: &'static str,
    value: String,
    ratio: f32,
    fill: Rgba,
    delta: f32,
    suffix: &'static str,
}

fn compare_row(spec: CompareSpec) -> AnyElement {
    let (text, variant) = signed_badge(spec.delta, spec.suffix);
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().min_w(px(0.)).child(charts::stat_bar_row(
            spec.label, spec.value, spec.ratio, spec.fill,
        )))
        .child(shadcn::badge(text, variant))
        .into_any_element()
}

fn role_pane(roles: &[RoleShare]) -> AnyElement {
    surface()
        .flex_1()
        .min_w(px(240.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title("Role distribution"))
        .children(roles.iter().map(|share| {
            let percent = share.rate.unwrap_or(0.0);
            let value = match share.rate {
                Some(rate) => format!("{rate:.0}%"),
                None => "—".to_string(),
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
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::foreground())
                                .child(t(share.role.short_label().to_string())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t(value)),
                        ),
                )
                .child(shadcn::progress_bar(percent, theme::primary()))
                .into_any_element()
        }))
        .into_any_element()
}

fn power_pane(power: f32, grade: Option<TierGrade>, damage: Option<DamageType>) -> AnyElement {
    surface()
        .flex_1()
        .min_w(px(240.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_title("Damage profile"))
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::foreground())
                .child(t(format!("{power:.2}"))),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .when_some(grade, |row, grade| row.child(tier_badge(grade)))
                .child(damage_badge(damage.unwrap_or(DamageType::Unknown))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(damage_sentence(damage))),
        )
        .into_any_element()
}

fn damage_badge(kind: DamageType) -> AnyElement {
    let (label, color) = match kind {
        DamageType::Ad => ("AD", theme::amber_warn()),
        DamageType::Ap => ("AP", theme::blue_order()),
        DamageType::Mixed => ("Mixed", theme::primary()),
        DamageType::Unknown => ("Unknown", theme::muted_fg()),
    };
    div()
        .h(px(22.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::secondary())
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(t(label))
        .into_any_element()
}

fn damage_sentence(kind: Option<DamageType>) -> String {
    match kind {
        Some(DamageType::Ad) => "Damage profile is AD.".to_string(),
        Some(DamageType::Ap) => "Damage profile is AP.".to_string(),
        Some(DamageType::Mixed) => "Damage profile is mixed.".to_string(),
        _ => "Damage profile is not reported for this role.".to_string(),
    }
}

fn signed_badge(delta: f32, suffix: &str) -> (String, BadgeVariant) {
    let variant = if delta.is_finite() && delta > 0.05 {
        BadgeVariant::Positive
    } else if delta.is_finite() && delta < -0.05 {
        BadgeVariant::Destructive
    } else {
        BadgeVariant::Secondary
    };
    let text = if !delta.is_finite() || delta.abs() < 0.05 {
        format!("0.0{suffix}")
    } else if delta > 0.0 {
        format!("+{delta:.1}{suffix}")
    } else {
        format!("{delta:.1}{suffix}")
    };
    (text, variant)
}

fn signed_points(delta: f32) -> String {
    if !delta.is_finite() || delta.abs() < 0.05 {
        "0.0".to_string()
    } else if delta > 0.0 {
        format!("+{delta:.1}")
    } else {
        format!("{delta:.1}")
    }
}

fn format_delta(delta: f32) -> String {
    if !delta.is_finite() || delta.abs() < 0.05 {
        "0.0%".to_string()
    } else if delta > 0.0 {
        format!("+{delta:.1}%")
    } else {
        format!("{delta:.1}%")
    }
}

fn surface() -> gpui::Div {
    div()
        .min_w(px(0.))
        .rounded(px(12.))
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border())
}

fn section_title(text: &str) -> AnyElement {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::foreground())
        .child(t(text.to_string()))
        .into_any_element()
}

fn field_label(text: &str) -> AnyElement {
    div()
        .text_xs()
        .text_color(theme::muted_fg())
        .child(t(text.to_string()))
        .into_any_element()
}

fn import_failed(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("fail") || lower.contains("error") || lower.contains("not connected")
}

fn import_button(
    id: &'static str,
    label: &'static str,
    request: ImportRequest,
    variant: ButtonVariant,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::button(
        id,
        label,
        variant,
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.import_now(request, cx));
        }),
    )
}

fn retry_block(
    title: &str,
    message: &str,
    destructive: bool,
    id: &'static str,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .child(inline_note(title, message, destructive))
        .child(shadcn::button(
            id,
            "Retry",
            ButtonVariant::Outline,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.retry_builds_champion(cx));
            }),
        ))
        .into_any_element()
}

fn format_kda(kda: f32) -> String {
    if kda.is_finite() {
        format!("{kda:.2}")
    } else {
        "0.00".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{name_hit, priority_letters, unit_percent, visible_matchups};
    use crate::state::{BuildsMatchupFilter, BuildsMatchupSort};
    use yumyum_core::{
        ChampionMatchupIntel, DamageType, DraftCounterEntry, DraftSynergyEntry, Role,
    };

    fn counter(id: u32, name: &str, win_rate: f32, play: u32) -> DraftCounterEntry {
        DraftCounterEntry {
            champion_id: id,
            champion_name: name.into(),
            my_win_rate: win_rate,
            counter_win_rate: 1.0 - win_rate,
            play,
        }
    }

    fn synergy(id: u32, name: &str, role: Role, win_rate: f32, play: u32) -> DraftSynergyEntry {
        DraftSynergyEntry {
            champion_id: id,
            champion_name: name.into(),
            position: role,
            win_rate,
            score: 0.0,
            play,
        }
    }

    fn intel() -> ChampionMatchupIntel {
        ChampionMatchupIntel {
            champion_id: 103,
            role: Role::Mid,
            damage_type: DamageType::Ap,
            weak_counters: vec![
                counter(238, "Zed", 0.46, 800),
                counter(91, "Talon", 0.42, 400),
            ],
            strong_counters: vec![
                counter(134, "Syndra", 0.54, 900),
                counter(238, "Zed", 0.48, 100),
            ],
            synergies: vec![synergy(222, "Jinx", Role::Adc, 0.53, 700)],
        }
    }

    fn names(rows: &[(DraftCounterEntry, bool)]) -> Vec<&str> {
        rows.iter()
            .map(|(entry, _)| entry.champion_name.as_str())
            .collect()
    }

    #[test]
    fn matchup_filters_sort_and_search() {
        let sample = intel();
        let (hard, synergies) = visible_matchups(
            &sample,
            BuildsMatchupFilter::HardCounters,
            BuildsMatchupSort::WinRate,
            "",
        );
        assert_eq!(names(&hard), vec!["Talon", "Zed"]);
        assert!(hard.iter().all(|(_, hard)| *hard));
        assert!(synergies.is_empty());

        let (easy, _) = visible_matchups(
            &sample,
            BuildsMatchupFilter::EasyMatchups,
            BuildsMatchupSort::WinRate,
            "",
        );
        assert_eq!(names(&easy), vec!["Syndra", "Zed"]);

        let (all, synergies) = visible_matchups(
            &sample,
            BuildsMatchupFilter::All,
            BuildsMatchupSort::WinRate,
            "",
        );
        assert_eq!(names(&all), vec!["Syndra", "Zed", "Talon"]);
        assert!(
            all.iter()
                .any(|(entry, hard)| entry.champion_name == "Zed" && *hard)
        );
        assert_eq!(synergies.len(), 1);

        let (games, _) = visible_matchups(
            &sample,
            BuildsMatchupFilter::HardCounters,
            BuildsMatchupSort::Games,
            "",
        );
        assert_eq!(names(&games), vec!["Zed", "Talon"]);

        let (searched, synergies) = visible_matchups(
            &sample,
            BuildsMatchupFilter::All,
            BuildsMatchupSort::WinRate,
            "sy",
        );
        assert_eq!(names(&searched), vec!["Syndra"]);
        assert!(synergies.is_empty());

        let (_, only_synergy) = visible_matchups(
            &sample,
            BuildsMatchupFilter::Synergies,
            BuildsMatchupSort::Games,
            "",
        );
        assert_eq!(only_synergy[0].champion_name, "Jinx");
        assert!(name_hit("Ahri", ""));
        assert!(!name_hit("Ahri", "zed"));
        assert!((unit_percent(0.524) - 52.4).abs() < 0.05);
        assert_eq!(priority_letters("qwe", ""), vec!['Q', 'W', 'E']);
        assert_eq!(priority_letters("", "WEQQ"), vec!['W', 'E', 'Q']);
    }
}
