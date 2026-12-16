//! Champion detail page opened from the tier list.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, CursorStyle, FontWeight, IntoElement, Rgba, div, prelude::*, px, relative,
};
use yumyum_core::{
    BuildRowHighlight, ChampionMatchupIntel, DamageType, DraftCounterEntry, DraftSynergyEntry,
    EditableRunePage, GameflowPhase, Role, RuneTreeCatalog, TierGrade, TierListFilter,
    TierListSort, build_tier_list, champion_roles_in_meta, lane_averages, order_summoner_spells,
};

use crate::icons::{IconKey, IconStore};
use crate::state::{
    AppState, BuildsDetailTab, BuildsFilterMenu, BuildsMatchupFilter, BuildsMatchupSort,
    ImportRequest,
};
use crate::theme;
use crate::ui::builds_view::{
    champion_paths, format_games, format_grouped, format_percent_value, format_rate, framed_icon,
    initials, role_display_label, scope_chip, scope_menu_tray,
};
use crate::ui::charts;
use crate::ui::main_window::MainWindowView;
use crate::ui::names::summoner_spell_name;
use crate::ui::role_icon::role_filter_chip;
use crate::ui::rune_editor;
use crate::ui::rune_matrix::{self, RuneMatrixMode};
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::t;

pub fn champion_detail(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        DetailModel::capture(state)
    };
    let Some(model) = model else {
        return shadcn::empty_state(
            "Champion not found",
            "This champion isn't in the current catalog.",
            Some(shadcn::button_sm(
                "detail-back-missing",
                "‹ Tier list",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.back_to_tier_list(cx));
                }),
            )),
        );
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(back_row(&model, cx))
        .child(header_card(&model, cx))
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
    app_patch: String,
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
    active_build_meta: Option<(f32, u32)>,
    good: Vec<MatchupQuickRow>,
    tough: Vec<MatchupQuickRow>,
    build_loading: bool,
    build_error: Option<String>,
    build: Option<BuildPanel>,
    rune_page: Option<(EditableRunePage, bool)>,
    rune_edit_open: bool,
    rune_catalog: Arc<RuneTreeCatalog>,
    icons: IconStore,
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
    active: bool,
    keystone: Option<std::path::PathBuf>,
}

struct MatchupQuickRow {
    champion_id: u32,
    name: String,
    win_rate: f32,
    games: u32,
    portrait: Option<std::path::PathBuf>,
}

struct BuildPanel {
    raw_build: yumyum_core::ChampionBuild,
    build_win_rate: f32,
    build_matches: u32,
    spells: [SpellSlot; 2],
    starting: Vec<ItemSlot>,
    boots: Vec<ItemChoice>,
    core: Vec<ItemSlot>,
    fourth: Vec<ItemChoice>,
    fifth: Vec<ItemChoice>,
    sixth: Vec<ItemChoice>,
    priority: Vec<char>,
    skill_order: String,
    live: LiveFlags,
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
            .builds_matchup
            .data()
            .map(|intel| split_matchup_quick_rows(state, intel))
            .unwrap_or_default();
        let entry = lane_entry(state, champion_id, role);
        let roles = role_shares(state, champion_id, role);
        let damage = state
            .builds_matchup
            .data()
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
        let in_game = state.gameflow_phase == GameflowPhase::InProgress || state.live.has_game();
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
            .tier_list
            .data()
            .map(|table| table.patch.clone())
            .filter(|patch| !patch.is_empty())
            .or_else(|| {
                state
                    .builds
                    .builds()
                    .first()
                    .map(|build| build.patch.clone())
            })
            .filter(|patch| !patch.is_empty())
            .unwrap_or_else(|| state.ddragon_patch.clone());
        let styles: Vec<StylePill> = state
            .builds
            .builds()
            .iter()
            .enumerate()
            .map(|(index, build)| StylePill {
                index,
                label: build.style.label().to_string(),
                win_rate: build.win_rate(),
                active: index == state.builds.selected_index(),
                keystone: build
                    .perk_ids
                    .first()
                    .copied()
                    .filter(|id| *id > 0)
                    .and_then(|id| state.icons.path(&IconKey::Rune(id))),
            })
            .collect();
        let active_build_meta = state
            .builds
            .builds()
            .get(state.builds.selected_index())
            .filter(|b| b.matches > 0)
            .map(|b| (b.win_rate(), b.matches));
        let build = state
            .effective_selected_build()
            .map(|build| build_panel(state, &build, highlight));
        let (counters, synergies) = state
            .builds_matchup
            .data()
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
            app_patch: state.ddragon_patch.clone(),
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
            active_build_meta,
            good,
            tough,
            build_loading: state.builds.is_loading(),
            build_error: state.builds.error().map(str::to_string),
            build,
            rune_page: state.current_rune_page(),
            rune_edit_open: state.builds_rune_edit_open,
            rune_catalog: Arc::clone(&state.rune_catalog),
            icons: state.icons.clone(),
            matchups: MatchupPanel {
                loading: state.builds_matchup.is_loading(),
                error: state.builds_matchup.error().map(str::to_string),
                has_intel: state.builds_matchup.data().is_some(),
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
    let table = state.tier_list.data()?;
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
        .tier_list
        .data()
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
    let table = state.tier_list.data()?;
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

fn is_boot_item(id: u32, catalog: Option<&yumyum_core::ItemCatalog>) -> bool {
    if catalog
        .and_then(|cat| cat.items.get(&id))
        .is_some_and(|item| item.is_boot)
    {
        return true;
    }
    matches!(
        id,
        1001 | 3006
            | 3009
            | 3010
            | 3013
            | 3020
            | 3047
            | 3111
            | 3117
            | 3158
            | 3170
            | 3171
            | 3172
            | 3173
            | 3174
            | 3175
            | 3176
    )
}

/// Deduplicates situational item candidates against `core_ids` and applies a
/// minimum sample-size floor (`max(10, ceil(1% of total_champion_matches))`),
/// falling back to highest-games items only when every candidate is below the floor.
pub(crate) fn sanitize_item_options(
    options: &[yumyum_core::ItemOption],
    core_ids: &[u32],
    total_champion_matches: u32,
) -> Vec<yumyum_core::ItemOption> {
    let mut deduped: Vec<yumyum_core::ItemOption> = Vec::new();
    for option in options {
        if option.item_id == 0 || core_ids.contains(&option.item_id) {
            continue;
        }
        if let Some(existing) = deduped
            .iter_mut()
            .find(|item| item.item_id == option.item_id)
        {
            if option.matches > existing.matches {
                *existing = option.clone();
            }
        } else {
            deduped.push(option.clone());
        }
    }

    let pct_floor = ((total_champion_matches as f32) * 0.01).ceil() as u32;
    let floor = 10u32.max(pct_floor);

    let mut eligible: Vec<yumyum_core::ItemOption> = deduped
        .iter()
        .filter(|option| option.matches >= floor)
        .cloned()
        .collect();

    if eligible.is_empty() {
        deduped.sort_by(|a, b| {
            b.matches
                .cmp(&a.matches)
                .then_with(|| b.win_rate().total_cmp(&a.win_rate()))
                .then_with(|| a.item_id.cmp(&b.item_id))
        });
        deduped.truncate(3);
        deduped
    } else {
        eligible.truncate(3);
        eligible
    }
}

fn build_panel(
    state: &AppState,
    build: &yumyum_core::ChampionBuild,
    highlight: Option<BuildRowHighlight>,
) -> BuildPanel {
    let (spell_d, spell_f) = order_summoner_spells(
        build.summoner_spells,
        state.config.flash_on_f,
        state.config.swap_other_spells,
    );
    let item_catalog = state.item_catalog.try_read().ok();
    let item_catalog_ref = item_catalog.as_deref();

    let mut boots: Vec<ItemChoice> = Vec::new();
    let mut core_ids: Vec<u32> = Vec::new();
    for &id in &build.core_items {
        if id == 0 {
            continue;
        }
        if is_boot_item(id, item_catalog_ref) && boots.len() < 2 {
            if !boots.iter().any(|b| b.item.name == state.item_label(id)) {
                boots.push(ItemChoice {
                    item: item_slot(state, id),
                    win_rate: build.win_rate(),
                    matches: build.matches,
                });
            }
        } else {
            core_ids.push(id);
        }
    }
    if boots.is_empty() {
        for option in build
            .fourth_options
            .iter()
            .chain(build.fifth_options.iter())
            .chain(build.sixth_options.iter())
        {
            if option.item_id > 0 && is_boot_item(option.item_id, item_catalog_ref) {
                let label = state.item_label(option.item_id);
                if !boots.iter().any(|b| b.item.name == label) {
                    boots.push(ItemChoice {
                        item: item_slot(state, option.item_id),
                        win_rate: option.win_rate(),
                        matches: option.matches,
                    });
                    if boots.len() >= 2 {
                        break;
                    }
                }
            }
        }
    }
    drop(item_catalog);

    let total_matches = build.matches;
    let fourth = choice_slots(
        state,
        &sanitize_item_options(&build.fourth_options, &core_ids, total_matches),
    );
    let fifth = choice_slots(
        state,
        &sanitize_item_options(&build.fifth_options, &core_ids, total_matches),
    );
    let sixth = choice_slots(
        state,
        &sanitize_item_options(&build.sixth_options, &core_ids, total_matches),
    );

    BuildPanel {
        raw_build: build.clone(),
        build_win_rate: build.win_rate(),
        build_matches: build.matches,
        spells: [
            spell_slot(state, spell_d, "D"),
            spell_slot(state, spell_f, "F"),
        ],
        starting: build
            .starting_items
            .iter()
            .copied()
            .filter(|id| *id > 0)
            .map(|id| item_slot(state, id))
            .collect(),
        boots,
        core: core_ids
            .into_iter()
            .map(|id| item_slot(state, id))
            .collect(),
        fourth,
        fifth,
        sixth,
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
    let Some(table) = state.tier_list.data() else {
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

fn split_matchup_quick_rows(
    state: &AppState,
    intel: &ChampionMatchupIntel,
) -> (Vec<MatchupQuickRow>, Vec<MatchupQuickRow>) {
    let mut pool: Vec<DraftCounterEntry> = Vec::new();
    for entry in intel
        .weak_counters
        .iter()
        .chain(intel.strong_counters.iter())
    {
        if let Some(existing) = pool
            .iter_mut()
            .find(|row| row.champion_id == entry.champion_id)
        {
            if entry.play > existing.play {
                *existing = entry.clone();
            }
        } else {
            pool.push(entry.clone());
        }
    }

    let mut tough_entries = intel.weak_counters.clone();
    tough_entries.sort_by(|a, b| {
        a.my_win_rate
            .total_cmp(&b.my_win_rate)
            .then_with(|| b.play.cmp(&a.play))
    });
    let mut strong_entries = intel.strong_counters.clone();
    strong_entries.sort_by(|a, b| {
        b.my_win_rate
            .total_cmp(&a.my_win_rate)
            .then_with(|| b.play.cmp(&a.play))
    });

    // If either side has fewer than 5 rows, backfill from the combined pool
    // without duplicating opponents already shown in the other column.
    if tough_entries.len() < 5 {
        let mut all_asc = pool.clone();
        all_asc.sort_by(|a, b| {
            a.my_win_rate
                .total_cmp(&b.my_win_rate)
                .then_with(|| b.play.cmp(&a.play))
        });
        let strong_top: Vec<u32> = strong_entries
            .iter()
            .take(5)
            .map(|e| e.champion_id)
            .collect();
        for entry in all_asc {
            if tough_entries.len() >= 5 {
                break;
            }
            if !tough_entries
                .iter()
                .any(|e| e.champion_id == entry.champion_id)
                && !strong_top.contains(&entry.champion_id)
            {
                tough_entries.push(entry);
            }
        }
    }
    if strong_entries.len() < 5 {
        let mut all_desc = pool;
        all_desc.sort_by(|a, b| {
            b.my_win_rate
                .total_cmp(&a.my_win_rate)
                .then_with(|| b.play.cmp(&a.play))
        });
        let tough_top: Vec<u32> = tough_entries
            .iter()
            .take(5)
            .map(|e| e.champion_id)
            .collect();
        for entry in all_desc {
            if strong_entries.len() >= 5 {
                break;
            }
            if !strong_entries
                .iter()
                .any(|e| e.champion_id == entry.champion_id)
                && !tough_top.contains(&entry.champion_id)
            {
                strong_entries.push(entry);
            }
        }
    }

    let to_rows = |entries: Vec<DraftCounterEntry>| -> Vec<MatchupQuickRow> {
        entries
            .into_iter()
            .take(5)
            .map(|entry| {
                let (portrait, _) = champion_paths(state, entry.champion_id, &entry.champion_name);
                MatchupQuickRow {
                    champion_id: entry.champion_id,
                    name: entry.champion_name,
                    win_rate: unit_percent(entry.my_win_rate),
                    games: entry.play,
                    portrait,
                }
            })
            .collect()
    };

    (to_rows(strong_entries), to_rows(tough_entries))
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

// ---------------------------------------------------------------------------
// Header Block (Back Row + Single Hero/KPI/Tabs Card)
// ---------------------------------------------------------------------------

fn back_row(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .w_full()
                .h(px(28.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(shadcn::button_sm(
                    "detail-back",
                    "‹ Tier list",
                    ButtonVariant::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.back_to_tier_list(cx));
                    }),
                ))
                .child(scope_chip(&model.filter, model.menu, cx)),
        )
        .when(model.menu == Some(BuildsFilterMenu::Scope), |column| {
            column.child(scope_menu_tray(&model.filter, cx))
        })
        .into_any_element()
}

fn header_card(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(hero_row(model, cx))
        .child(shadcn::separator())
        .child(detail_tabs_bar(model, cx))
        .into_any_element()
}

fn hero_row(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let show_patch =
        !model.patch.is_empty() && model.patch != "syncing" && model.patch != model.app_patch;
    div()
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .child(framed_icon(
            model.portrait.clone(),
            &initials(&model.name),
            64.,
            10.,
        ))
        .child(
            div()
                .min_w(px(160.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .overflow_hidden()
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(model.name.clone())),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(role_share_chips(&model.roles, model.role, cx))
                        .when_some(model.damage, |row, damage| row.child(damage_badge(damage)))
                        .when(show_patch, |row| {
                            row.child(shadcn::badge(
                                format!("Patch {}", model.patch),
                                BadgeVariant::Secondary,
                            ))
                        })
                        .when_some(model.opponent.as_ref(), |row, opponent| {
                            row.child(shadcn::button_sm(
                                "detail-clear-opponent",
                                format!("vs. {} ×", opponent.name),
                                ButtonVariant::Secondary,
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| {
                                        state.select_builds_opponent(None, cx);
                                    });
                                }),
                            ))
                        }),
                ),
        )
        .child(kpi_cluster(model.kpis.as_ref(), model.grade))
        .child(div().flex_1().min_w(px(8.)))
        .child(action_cluster(model, cx))
        .into_any_element()
}

fn role_share_chips(
    roles: &[RoleShare],
    selected: Role,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut track = shadcn::segmented(true);
    for share in roles {
        let role = share.role;
        let label = match share.rate {
            Some(rate) if rate > 0.0 => format!("{} {:.0}%", role_display_label(role), rate),
            _ => role_display_label(role).to_string(),
        };
        track = track.child(role_filter_chip(
            ("detail-share", role.ugg_int() as usize),
            role,
            label,
            role == selected,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_builds_detail_role(role, cx));
            }),
        ));
    }
    track.into_any_element()
}

fn kpi_cluster(kpis: Option<&Kpis>, grade: Option<TierGrade>) -> AnyElement {
    let Some(kpis) = kpis else {
        return div()
            .text_size(px(12.))
            .text_color(theme::muted_fg())
            .child(t("No lane stats for this role yet"))
            .into_any_element();
    };
    let win_percent = kpis.win_rate * 100.0;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(20.))
        .child(kpi_item(
            match grade {
                Some(grade) => shadcn::tier_badge(grade, 32.),
                None => kpi_mono("—".to_string(), theme::muted_fg()),
            },
            "Tier",
        ))
        .child(kpi_item(
            kpi_mono(
                rank_text(kpis.lane_rank, kpis.lane_count),
                theme::foreground(),
            ),
            "Rank",
        ))
        .child(kpi_item(
            kpi_mono(
                format_rate(kpis.win_rate),
                theme::meta_winrate_color(win_percent),
            ),
            "Win %",
        ))
        .child(kpi_item(
            kpi_mono(format_rate(kpis.pick_rate), theme::foreground()),
            "Pick %",
        ))
        .child(kpi_item(
            kpi_mono(format_rate(kpis.ban_rate), theme::foreground()),
            "Ban %",
        ))
        .child(kpi_item(
            kpi_mono(format_grouped(kpis.games), theme::foreground()),
            "Matches",
        ))
        .into_any_element()
}

fn kpi_mono(text: String, color: Rgba) -> AnyElement {
    div()
        .font_family(theme::mono())
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_color(color)
        .child(t(text))
        .into_any_element()
}

fn kpi_item(value: AnyElement, label: &'static str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .justify_center()
        .gap(px(2.))
        .child(value)
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::muted_fg())
                .child(t(label)),
        )
        .into_any_element()
}

fn action_cluster(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let failed = model.import_status.as_deref().is_some_and(import_failed);
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(6.))
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(6.))
                .child(shadcn::button_sm(
                    "detail-import-runes",
                    "Runes",
                    ButtonVariant::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.import_now(ImportRequest::runes(), cx));
                    }),
                ))
                .child(shadcn::button_sm(
                    "detail-import-items",
                    "Items",
                    ButtonVariant::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.import_now(ImportRequest::items(), cx));
                    }),
                ))
                .child(shadcn::button_sm(
                    "detail-import-spells",
                    "Spells",
                    ButtonVariant::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.import_now(ImportRequest::spells(), cx);
                        });
                    }),
                ))
                .child(shadcn::button(
                    "detail-import-all",
                    "Import all",
                    ButtonVariant::Primary,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.import_now(ImportRequest::all(), cx));
                    }),
                )),
        )
        .when_some(model.import_status.clone(), |column, status| {
            column.child(
                div()
                    .max_w(px(280.))
                    .text_size(px(11.))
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
        .text_size(px(11.))
        .child(div().text_color(theme::muted_fg()).child(t("Next buy")))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(buy.name.clone())),
        )
        .child(
            div()
                .font_family(theme::mono())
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

fn detail_tabs_bar(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let mut tabs = div().flex().items_end().gap(px(4.));
    for (index, tab) in BuildsDetailTab::ALL.iter().copied().enumerate() {
        let active = tab == model.tab;
        tabs = tabs.child(
            div()
                .id(("detail-tab", index))
                .h(px(40.))
                .px(px(12.))
                .flex()
                .items_center()
                .border_b_2()
                .border_color(if active {
                    theme::primary()
                } else {
                    theme::with_alpha(0x000000, 0.0)
                })
                .cursor(CursorStyle::PointingHand)
                .text_size(px(13.))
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

    div()
        .w_full()
        .px(px(16.))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(tabs)
        .when(model.styles.len() > 1, |bar| {
            bar.child(style_variants_segmented(&model.styles, cx))
        })
        .into_any_element()
}

fn style_variants_segmented(styles: &[StylePill], cx: &mut Context<MainWindowView>) -> AnyElement {
    let mut track = shadcn::segmented(true);
    for style in styles {
        let index = style.index;
        let active = style.active;
        track = track.child(
            div()
                .id(("detail-style", index))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(6.))
                .cursor(CursorStyle::PointingHand)
                .bg(if active {
                    theme::accent()
                } else {
                    theme::with_alpha(0x000000, 0.0)
                })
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
                .hover(|el| el.text_color(theme::foreground()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.select_build(index, cx));
                }))
                .child(framed_icon(style.keystone.clone(), "R", 18., 999.))
                .child(t(style.label.clone()))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .text_color(theme::meta_winrate_color(style.win_rate))
                        .child(t(format_percent_value(style.win_rate))),
                ),
        );
    }
    track.into_any_element()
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

// ---------------------------------------------------------------------------
// Overview / Build Tab
// ---------------------------------------------------------------------------

fn overview_tab(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(match &model.build {
            Some(build) => workbench(model, build, cx),
            None if model.build_loading => build_loading_skeleton(),
            None if model.build_error.is_some() => shadcn::error_state(
                "Couldn't load the build",
                model
                    .build_error
                    .as_deref()
                    .unwrap_or("Unknown error")
                    .to_string(),
                shadcn::button(
                    "detail-build-retry",
                    "Retry",
                    ButtonVariant::Secondary,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.retry_builds_champion(cx));
                    }),
                ),
            ),
            None => shadcn::empty_state(
                "No build yet",
                "There isn't a published build for this champion and role.",
                None,
            ),
        })
        .when(
            !model.good.is_empty() || !model.tough.is_empty() || model.matchups.loading,
            |page| page.child(matchup_spotlight(model, cx)),
        )
        .when_some(model.stats.as_ref(), |page, stats| {
            page.child(trend_row(&model.patch, stats))
        })
        .into_any_element()
}

fn build_loading_skeleton() -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_stretch()
        .gap(px(12.))
        .child(
            shadcn::card()
                .w(relative(0.38))
                .min_w(px(300.))
                .flex_shrink_0()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(shadcn::skeleton("sk-runes-title", 72., 12., 4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(10.))
                                .child(shadcn::skeleton("sk-rk-0", 40., 40., 999.))
                                .child(shadcn::skeleton("sk-rm-0", 30., 30., 999.))
                                .child(shadcn::skeleton("sk-rm-1", 30., 30., 999.))
                                .child(shadcn::skeleton("sk-rm-2", 30., 30., 999.)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(10.))
                                .child(shadcn::skeleton("sk-rs-0", 30., 30., 999.))
                                .child(shadcn::skeleton("sk-rs-1", 30., 30., 999.)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(shadcn::skeleton("sk-sh-0", 26., 26., 6.))
                        .child(shadcn::skeleton("sk-sh-1", 26., 26., 6.))
                        .child(shadcn::skeleton("sk-sh-2", 26., 26., 6.)),
                ),
        )
        .child(
            shadcn::card()
                .flex_1()
                .min_w(px(360.))
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(shadcn::skeleton("sk-sp-0", 32., 32., 6.))
                        .child(shadcn::skeleton("sk-sp-1", 32., 32., 6.)),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children((0..4usize).map(|idx| {
                            div()
                                .w_full()
                                .h(px(24.))
                                .rounded(px(5.))
                                .bg(theme::accent())
                                .child(shadcn::skeleton(("sk-skill", idx), 240., 24., 5.))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .children(
                            (0..6usize).map(|idx| shadcn::skeleton(("sk-item", idx), 36., 36., 6.)),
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
        .flex_wrap()
        .items_stretch()
        .gap(px(12.))
        .child(runes_column(model, build, cx))
        .child(kit_column(build))
        .into_any_element()
}

fn runes_column(
    model: &DetailModel,
    build: &BuildPanel,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let sublabel = model.active_build_meta.map(|(wr, matches)| {
        format!(
            "{} WR · {} games",
            format_percent_value(wr),
            format_games(matches)
        )
    });

    shadcn::card()
        .w(relative(0.42))
        .min_w(px(330.))
        .flex_shrink_0()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(section_title("Runes"))
                        .when_some(sublabel, |col, text| {
                            col.child(
                                div()
                                    .font_family(theme::mono())
                                    .text_size(px(11.))
                                    .text_color(theme::muted_fg())
                                    .child(t(text)),
                            )
                        }),
                )
                .when(model.rune_page.is_some(), |row| {
                    row.child(shadcn::button_sm(
                        "detail-rune-edit",
                        if model.rune_edit_open { "Done" } else { "Edit" },
                        ButtonVariant::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.toggle_rune_editor(cx));
                        }),
                    ))
                }),
        )
        .child(if model.rune_edit_open {
            match model.rune_page.as_ref() {
                Some(page) => {
                    rune_editor::render("builds", &page.0, page.1, &model.rune_catalog, cx)
                }
                None => rune_board(model, build),
            }
        } else {
            rune_board(model, build)
        })
        .into_any_element()
}

fn rune_board(model: &DetailModel, build: &BuildPanel) -> AnyElement {
    match model.rune_page.as_ref() {
        Some((page, _)) => rune_matrix::render_page(
            page,
            &model.rune_catalog,
            &model.icons,
            RuneMatrixMode::Full,
        ),
        None => rune_matrix::render_build(
            &build.raw_build,
            &model.rune_catalog,
            &model.icons,
            RuneMatrixMode::Full,
        ),
    }
}

fn kit_column(build: &BuildPanel) -> AnyElement {
    shadcn::card()
        .flex_1()
        .min_w(px(360.))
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
                .items_start()
                .gap(px(28.))
                .child(spells_block(build))
                .child(priority_block(&build.priority)),
        )
        .child(skill_path_section(&build.skill_order))
        .child(shadcn::separator())
        .child(item_path(build))
        .into_any_element()
}

fn spells_block(build: &BuildPanel) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(field_label("Summoner spells"))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .children(build.spells.iter().map(spell_tile)),
        )
        .into_any_element()
}

fn spell_tile(spell: &SpellSlot) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(3.))
        .child(framed_icon(
            spell.icon.clone(),
            &initials(&spell.name),
            32.,
            6.,
        ))
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(10.))
                .text_color(theme::muted_fg())
                .child(t(spell.key)),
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
            let mut row = div().h(px(32.)).flex().items_center().gap(px(6.));
            for (index, letter) in letters.iter().enumerate() {
                if index > 0 {
                    row = row.child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme::subtle_fg())
                            .child(t("›")),
                    );
                }
                row = row.child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(letter.to_string())),
                );
            }
            row.into_any_element()
        })
        .into_any_element()
}

fn skill_path_section(order: &str) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(field_label("Skill path"))
        .child(skill_matrix(order))
        .into_any_element()
}

fn skill_matrix(order: &str) -> AnyElement {
    if order.trim().is_empty() {
        return div()
            .text_xs()
            .text_color(theme::muted_fg())
            .child(t("Level-by-level order is not available for this build."))
            .into_any_element();
    }
    let mut body = div().flex().flex_col().gap(px(3.));
    for skill in ['Q', 'W', 'E', 'R'] {
        let mut skill_row = div().flex().items_center().gap(px(3.));
        skill_row = skill_row.child(
            div()
                .w(px(20.))
                .h(px(24.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(skill.to_string())),
        );
        for level in 1..=18 {
            let taken = skill_at(order, level) == Some(skill);
            skill_row = skill_row.child(skill_cell(taken, skill == 'R', level));
        }
        body = body.child(skill_row);
    }
    shadcn::card_inset()
        .w_full()
        .p(px(8.))
        .child(
            div()
                .id("skill-matrix-scroll")
                .w_full()
                .min_w(px(0.))
                .overflow_x_scroll()
                .child(body),
        )
        .into_any_element()
}

fn skill_at(order: &str, level: u32) -> Option<char> {
    order
        .chars()
        .nth(level.saturating_sub(1) as usize)
        .map(|ch| ch.to_ascii_uppercase())
        .filter(|ch| matches!(ch, 'Q' | 'W' | 'E' | 'R'))
}

fn skill_cell(active: bool, is_ult: bool, level: u32) -> AnyElement {
    let mut cell = div()
        .w(px(24.))
        .h(px(24.))
        .flex_shrink_0()
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center();
    if active {
        let (bg, fg) = if is_ult {
            (theme::gold(), theme::gold_fg())
        } else {
            (theme::primary_solid(), theme::primary_fg())
        };
        cell = cell
            .bg(bg)
            .text_color(fg)
            .font_family(theme::mono())
            .text_size(px(10.))
            .font_weight(FontWeight::BOLD)
            .child(t(level.to_string()));
    } else {
        cell = cell.bg(theme::with_alpha(theme::palette().secondary, 0.75));
    }
    cell.into_any_element()
}

fn item_path(build: &BuildPanel) -> AnyElement {
    let build_meta = (build.build_matches > 0).then(|| {
        (
            format_percent_value(build.build_win_rate),
            theme::meta_winrate_color(build.build_win_rate),
            format!("{} games", format_games(build.build_matches)),
        )
    });

    // Top band (surface_1): Starting | Boots | Core Build with subtle 1px vertical dividers
    let mut top_sections: Vec<AnyElement> = Vec::new();
    if !build.starting.is_empty() {
        top_sections.push(path_group(
            "Starting",
            build.live.starting,
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(item_flow(&build.starting, 34., false))
                .when_some(build_meta.clone(), |col, (wr, color, games)| {
                    col.child(inline_wr_games(wr, color, games))
                })
                .into_any_element(),
        ));
    }
    if !build.boots.is_empty() {
        let mut boots_row = div().flex().items_center().gap(px(10.));
        for boot in build.boots.iter().take(2) {
            boots_row = boots_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(framed_icon(
                        boot.item.icon.clone(),
                        &initials(&boot.item.name),
                        34.,
                        6.,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_family(theme::mono())
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::meta_winrate_color(boot.win_rate))
                                    .child(t(format_percent_value(boot.win_rate))),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::muted_fg())
                                    .child(t(format!("{} games", format_games(boot.matches)))),
                            ),
                    ),
            );
        }
        top_sections.push(path_group("Boots", false, boots_row.into_any_element()));
    }
    if !build.core.is_empty() {
        top_sections.push(path_group(
            "Core Build",
            build.live.core,
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(item_flow(&build.core, 36., true))
                .when_some(build_meta, |col, (wr, color, games)| {
                    col.child(inline_wr_games(wr, color, games))
                })
                .into_any_element(),
        ));
    }

    let mut top_band = div()
        .w_full()
        .min_w(px(0.))
        .p(px(12.))
        .rounded(px(8.))
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::border_subtle())
        .flex()
        .flex_wrap()
        .items_stretch()
        .gap(px(16.));
    for (idx, section) in top_sections.into_iter().enumerate() {
        if idx > 0 {
            top_band = top_band.child(div().w(px(1.)).self_stretch().bg(theme::border_subtle()));
        }
        top_band = top_band.child(section);
    }

    // Bottom band: balanced 3-column equal-width grid for 4th / 5th / 6th Item
    let has_situational =
        !build.fourth.is_empty() || !build.fifth.is_empty() || !build.sixth.is_empty();
    let bottom_band = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(12.))
        .child(option_column("4th Item", &build.fourth, build.live.fourth))
        .child(option_column("5th Item", &build.fifth, build.live.fifth))
        .child(option_column("6th Item", &build.sixth, build.live.sixth));

    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(top_band)
        .when(has_situational, |col| col.child(bottom_band))
        .into_any_element()
}

fn inline_wr_games(wr: String, color: Rgba, games: String) -> AnyElement {
    div()
        .flex()
        .items_baseline()
        .gap(px(6.))
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(t(wr)),
        )
        .child(
            div()
                .text_size(px(10.))
                .text_color(theme::muted_fg())
                .child(t(games)),
        )
        .into_any_element()
}

fn path_group(title: &str, live: bool, body: AnyElement) -> AnyElement {
    div()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(live, |group| {
            group
                .px(px(8.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(theme::with_alpha(theme::palette().accent, 0.60))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(field_label(title))
                .when(live, |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .w(px(6.))
                                    .h(px(6.))
                                    .rounded(px(999.))
                                    .bg(theme::green_win()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::green_win())
                                    .child(t("Live")),
                            ),
                    )
                }),
        )
        .child(body)
        .into_any_element()
}

fn item_flow(items: &[ItemSlot], size: f32, arrows: bool) -> AnyElement {
    let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
    for (index, item) in items.iter().enumerate() {
        if arrows && index > 0 {
            row = row.child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::subtle_fg())
                    .child(t("›")),
            );
        }
        row = row.child(framed_icon(
            item.icon.clone(),
            &initials(&item.name),
            size,
            6.,
        ));
    }
    row.into_any_element()
}

fn option_column(title: &str, options: &[ItemChoice], live: bool) -> AnyElement {
    let mut column = div().w_full().min_w(px(0.)).flex().flex_col().gap(px(8.));
    if options.is_empty() {
        column = column.child(div().text_xs().text_color(theme::subtle_fg()).child(t("—")));
    }
    for option in options.iter().take(3) {
        column = column.child(
            div()
                .w_full()
                .min_w(px(0.))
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
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_primary())
                                .child(t(option.item.name.clone())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .font_family(theme::mono())
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::meta_winrate_color(option.win_rate))
                                        .child(t(format_percent_value(option.win_rate))),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme::muted_fg())
                                        .truncate()
                                        .child(t(format!(
                                            "{} games",
                                            format_games(option.matches)
                                        ))),
                                ),
                        ),
                ),
        );
    }
    div()
        .flex_1()
        .min_w(px(0.))
        .child(path_group(title, live, column.into_any_element()))
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Matchups Card (2-Column Split: Tough Matchups | Strong Against)
// ---------------------------------------------------------------------------

fn matchup_spotlight(model: &DetailModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if model.good.is_empty() && model.tough.is_empty() {
        if model.matchups.loading {
            return matchups_loading_skeleton();
        }
        return div().into_any_element();
    }

    shadcn::card()
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_stretch()
                .gap(px(16.))
                .when(!model.tough.is_empty(), |row| {
                    row.child(matchup_quick_column(
                        "Tough Matchups",
                        &model.tough,
                        true,
                        cx,
                    ))
                })
                .when(!model.tough.is_empty() && !model.good.is_empty(), |row| {
                    row.child(div().w(px(1.)).self_stretch().bg(theme::border_subtle()))
                })
                .when(!model.good.is_empty(), |row| {
                    row.child(matchup_quick_column(
                        "Strong Against",
                        &model.good,
                        false,
                        cx,
                    ))
                }),
        )
        .child(div().w_full().flex().justify_end().child(shadcn::button_sm(
            "detail-all-matchups",
            "All matchups ›",
            ButtonVariant::Ghost,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.set_builds_detail_tab(BuildsDetailTab::Matchups, cx);
                });
            }),
        )))
        .into_any_element()
}

fn matchups_loading_skeleton() -> AnyElement {
    let col = |prefix: &'static str| {
        div()
            .flex_1()
            .min_w(px(220.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .children((0..5usize).map(|idx| {
                div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(shadcn::skeleton((prefix, idx * 3), 24., 24., 6.))
                    .child(shadcn::skeleton((prefix, idx * 3 + 1), 100., 10., 4.))
                    .child(div().flex_1())
                    .child(shadcn::skeleton((prefix, idx * 3 + 2), 44., 10., 4.))
            }))
    };
    shadcn::card()
        .w_full()
        .p(px(16.))
        .flex()
        .flex_wrap()
        .gap(px(20.))
        .child(col("sk-mt"))
        .child(col("sk-mg"))
        .into_any_element()
}

fn matchup_quick_column(
    title: &'static str,
    rows: &[MatchupQuickRow],
    tough: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let hover_bg = theme::with_alpha(theme::palette().accent, 0.55);
    div()
        .flex_1()
        .min_w(px(240.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().pb(px(4.)).child(field_label(title)))
        .children(rows.iter().map(|row| {
            let champion_id = row.champion_id;
            let wr_color = if tough {
                theme::red_chaos()
            } else {
                theme::green_win()
            };
            div()
                .id(("spotlight-rival", champion_id as usize))
                .w_full()
                .h(px(36.))
                .px(px(6.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor(CursorStyle::PointingHand)
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| {
                        state.select_builds_opponent(Some(champion_id), cx);
                    });
                }))
                .child(framed_icon(
                    row.portrait.clone(),
                    &initials(&row.name),
                    24.,
                    6.,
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
                        .child(t(row.name.clone())),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(wr_color)
                        .child(t(format_percent_value(row.win_rate))),
                )
                .child(
                    div()
                        .w(px(48.))
                        .flex()
                        .justify_end()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .text_color(theme::subtle_fg())
                        .child(t(format_games(row.games))),
                )
        }))
        .into_any_element()
}

fn has_multi_patch_trends(stats: &StatsPanel) -> bool {
    stats.win_trend.len() >= 2 || stats.pick_trend.len() >= 2 || stats.ban_trend.len() >= 2
}

fn single_patch_kpi_strip(patch: &str, stats: &StatsPanel) -> AnyElement {
    let patch_label = stats
        .win_trend
        .last()
        .map(|(p, _)| p.as_str())
        .filter(|p| !p.is_empty())
        .unwrap_or(patch);
    let wr = stats
        .win_trend
        .last()
        .map(|(_, v)| *v)
        .unwrap_or(stats.lane.win);
    let pr = stats
        .pick_trend
        .last()
        .map(|(_, v)| *v)
        .unwrap_or(stats.lane.pick);
    let br = stats
        .ban_trend
        .last()
        .map(|(_, v)| *v)
        .unwrap_or(stats.lane.ban);

    let sep = || {
        div()
            .text_size(px(12.))
            .text_color(theme::subtle_fg())
            .child(t("·"))
    };
    let metric = |label: &'static str, value: String, color: Rgba| {
        div()
            .flex()
            .items_baseline()
            .gap(px(5.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::muted_fg())
                    .child(t(label)),
            )
            .child(
                div()
                    .font_family(theme::mono())
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(t(value)),
            )
    };

    shadcn::card()
        .w_full()
        .h(px(44.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(format!("Patch {patch_label}"))),
        )
        .child(sep())
        .child(metric(
            "Win rate",
            format_percent_value(wr),
            theme::meta_winrate_color(wr),
        ))
        .child(sep())
        .child(metric(
            "Pick rate",
            format_percent_value(pr),
            theme::foreground(),
        ))
        .child(sep())
        .child(metric(
            "Ban rate",
            format_percent_value(br),
            theme::foreground(),
        ))
        .into_any_element()
}

fn trend_row(patch: &str, stats: &StatsPanel) -> AnyElement {
    if !has_multi_patch_trends(stats) {
        return single_patch_kpi_strip(patch, stats);
    }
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
    shadcn::card()
        .flex_1()
        .min_w(px(220.))
        .p(px(14.))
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

// ---------------------------------------------------------------------------
// Matchups Tab
// ---------------------------------------------------------------------------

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
            shadcn::card()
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
        .min_h(px(36.))
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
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
    let mut bar = shadcn::segmented(false);
    for (index, filter) in BuildsMatchupFilter::ALL.iter().copied().enumerate() {
        bar = bar.child(shadcn::segment(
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
    let mut bar = shadcn::segmented(false);
    for (index, sort) in BuildsMatchupSort::ALL.iter().copied().enumerate() {
        bar = bar.child(shadcn::segment(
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

fn matchup_body(panel: &MatchupPanel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if panel.loading {
        return shadcn::empty_state(
            "Loading matchups",
            "Fetching counters and duo synergies for this champion.",
            None,
        );
    }
    if let Some(error) = &panel.error {
        return shadcn::error_state(
            "Couldn't load matchups",
            error.clone(),
            shadcn::button(
                "detail-matchup-retry",
                "Retry",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.retry_builds_champion(cx));
                }),
            ),
        );
    }
    if !panel.has_intel {
        return shadcn::empty_state(
            "No matchup data",
            "Counters are not available for this champion yet.",
            Some(shadcn::button(
                "detail-matchup-empty",
                "Retry",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.retry_builds_champion(cx));
                }),
            )),
        );
    }
    if panel.counters.is_empty() && panel.synergies.is_empty() {
        return shadcn::empty_state(
            "No matchups",
            "Nothing matches this search or filter.",
            Some(shadcn::button(
                "detail-matchup-reset",
                "Reset filters",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.reset_builds_matchup_filters(cx));
                }),
            )),
        );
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
        .h(px(48.))
        .flex()
        .items_center()
        .gap(px(10.))
        .border_b_1()
        .border_color(theme::border_subtle())
        .child(framed_icon(
            row.portrait.clone(),
            &initials(&row.name),
            32.,
            6.,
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
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(row.name.clone())),
                )
                .child(
                    div()
                        .text_size(px(11.))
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
                .font_family(theme::mono())
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::meta_winrate_color(row.win_rate))
                .child(t(format_percent_value(row.win_rate))),
        )
        .child(
            div()
                .w(px(52.))
                .flex_shrink_0()
                .font_family(theme::mono())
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
                .font_family(theme::mono())
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(format!("{} games", format_games(row.games)))),
        )
        .child(shadcn::button_sm(
            ("view-vs", champion_id as usize),
            "View vs build",
            ButtonVariant::Secondary,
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
        .h(px(48.))
        .flex()
        .items_center()
        .gap(px(10.))
        .border_b_1()
        .border_color(theme::border_subtle())
        .child(framed_icon(
            row.portrait.clone(),
            &initials(&row.name),
            32.,
            6.,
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
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(row.name.clone())),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(role_display_label(row.role))),
                ),
        )
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::meta_winrate_color(row.win_rate))
                .child(t(format_percent_value(row.win_rate))),
        )
        .child(
            div()
                .font_family(theme::mono())
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(format!("{} games", format_games(row.games)))),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Stats & Trends Tab
// ---------------------------------------------------------------------------

fn stats_tab(model: &DetailModel) -> AnyElement {
    let Some(stats) = &model.stats else {
        return shadcn::empty_state(
            "No lane stats",
            "This champion is not in the tier list for the selected role.",
            None,
        );
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(12.))
                .child(win_pane(stats))
                .child(lane_pane(&stats.lane)),
        )
        .child(if has_multi_patch_trends(stats) {
            div()
                .w_full()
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
                .into_any_element()
        } else {
            single_patch_kpi_strip(&model.patch, stats)
        })
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(12.))
                .child(role_pane(&model.roles))
                .child(power_pane(stats.power, model.grade, model.damage)),
        )
        .into_any_element()
}

fn win_pane(stats: &StatsPanel) -> AnyElement {
    shadcn::card()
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
                        .font_family(theme::mono())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::green_win())
                        .child(t(format!("{} wins", stats.wins))),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::red_chaos())
                        .child(t(format!("{} losses", stats.losses))),
                ),
        )
        .into_any_element()
}

fn lane_pane(lane: &LaneCompare) -> AnyElement {
    shadcn::card()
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
            fill: theme::meta_winrate_color(lane.win),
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
    shadcn::card()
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
                                .child(t(role_display_label(share.role))),
                        )
                        .child(
                            div()
                                .font_family(theme::mono())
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
    shadcn::card()
        .flex_1()
        .min_w(px(240.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_title("Damage profile"))
        .child(
            div()
                .font_family(theme::mono())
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
                .when_some(grade, |row, grade| {
                    row.child(shadcn::tier_badge(grade, 20.))
                })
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
    let label = match kind {
        DamageType::Ad => "AD",
        DamageType::Ap => "AP",
        DamageType::Mixed => "Mixed",
        DamageType::Unknown => "Unknown",
    };
    shadcn::badge(label, BadgeVariant::Secondary)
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

fn section_title(text: &str) -> AnyElement {
    div()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::foreground())
        .child(t(text.to_string()))
        .into_any_element()
}

fn field_label(text: &str) -> AnyElement {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::muted_fg())
        .child(t(text.to_string()))
        .into_any_element()
}

fn import_failed(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("fail") || lower.contains("error") || lower.contains("not connected")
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

    #[test]
    fn sanitize_item_options_deduplicates_core_and_enforces_sample_floor() {
        use yumyum_core::ItemOption;

        let core = [3031, 3046, 3036];
        let options = vec![
            // Duplicate of core item -> must be dropped
            ItemOption {
                item_id: 3031,
                wins: 500,
                matches: 900,
            },
            // 100% WR / 1 game anomaly -> below floor, must be dropped
            ItemOption {
                item_id: 3026,
                wins: 1,
                matches: 1,
            },
            // Valid items (>= 10 games and >= 1% of 1000 = 10)
            ItemOption {
                item_id: 3072,
                wins: 120,
                matches: 200,
            },
            // Duplicate situational item with fewer games -> keep the 200-game one
            ItemOption {
                item_id: 3072,
                wins: 15,
                matches: 20,
            },
            ItemOption {
                item_id: 3094,
                wins: 90,
                matches: 150,
            },
            ItemOption {
                item_id: 3139,
                wins: 18,
                matches: 30,
            },
            ItemOption {
                item_id: 3033,
                wins: 12,
                matches: 20,
            },
        ];

        let sanitized = super::sanitize_item_options(&options, &core, 1000);
        let ids: Vec<u32> = sanitized.iter().map(|o| o.item_id).collect();
        assert_eq!(ids, vec![3072, 3094, 3139]);
        assert_eq!(sanitized[0].matches, 200);

        // High total matches (5000 -> 1% floor = 50): 30-game item drops below 50
        let high_floor = super::sanitize_item_options(&options, &core, 5000);
        let high_ids: Vec<u32> = high_floor.iter().map(|o| o.item_id).collect();
        assert_eq!(high_ids, vec![3072, 3094]);

        // Fallback when ALL candidates are below floor: sorts by highest games descending
        let tiny = vec![
            ItemOption {
                item_id: 3026,
                wins: 1,
                matches: 1,
            },
            ItemOption {
                item_id: 3072,
                wins: 4,
                matches: 6,
            },
            ItemOption {
                item_id: 3094,
                wins: 3,
                matches: 4,
            },
        ];
        let fallback = super::sanitize_item_options(&tiny, &core, 1000);
        let fallback_ids: Vec<u32> = fallback.iter().map(|o| o.item_id).collect();
        assert_eq!(fallback_ids, vec![3072, 3094, 3026]);
    }
}
