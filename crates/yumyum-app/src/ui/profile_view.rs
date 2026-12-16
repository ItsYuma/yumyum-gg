use std::collections::hash_map::Entry;
use std::path::PathBuf;

use gpui::{
    AnyElement, Context, CursorStyle, FontWeight, ObjectFit, Pixels, Rgba, Window, div, img,
    prelude::*, px,
};
use rustc_hash::FxHashMap;
use yumyum_core::{
    ChampionCatalog, ChampionPoolEntry, LpSnapshot, MatchDetail, MatchParticipant,
    MatchPlayerDetail, MatchSummary, PlayerProfile, QueueType, RankedEntry, RiotId, Role,
    TagSentiment, TeamObjectives, compute_cs_per_min, compute_kda_ratio, format_kda,
};

use crate::icons::{IconKey, IconStore, normalize_rank_tier, resolve_champion_key};
use crate::state::{
    AppState, AppTab, ExpandedMatchTab, ProfileDashboard, ProfileLiveSeat, ProfileQueueFilter,
};
use crate::theme::{self, TagTone};
use crate::ui::charts;
use crate::ui::format::{
    format_duration, format_gold, format_one_decimal, format_percent, format_relative_time,
    format_signed, multikill_label,
};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::main_window::MainWindowView;
use crate::ui::names::{rune_name, rune_style_name, summoner_spell_short};
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::t;

#[derive(Clone, PartialEq, Eq)]
struct ProfileCacheKey {
    riot_id: RiotId,
    updated_at_epoch: i64,
    history_len: usize,
    queue_filter: ProfileQueueFilter,
    champion_filter: Option<u32>,
}

pub struct ProfileComputedCache {
    key: ProfileCacheKey,
    filtered_indices: Vec<usize>,
    recent_summary: RecentSummary,
    kda_trend_points: Vec<(f32, bool)>,
    rank_progression: charts::RankProgressionSeries,
    /// For each entry in `filtered_indices`, `(blue_indices, red_indices)` into `summary.participants`
    /// pre-sorted by `role_sort_key`.
    sorted_rosters: Vec<(Vec<usize>, Vec<usize>)>,
}

impl ProfileComputedCache {
    fn compute(key: ProfileCacheKey, profile: &PlayerProfile, history: &[LpSnapshot]) -> Self {
        let filtered_indices: Vec<usize> = profile
            .recent_matches
            .iter()
            .enumerate()
            .filter(|(_, summary)| {
                key.queue_filter.matches(summary.queue)
                    && key
                        .champion_filter
                        .is_none_or(|cid| summary.champion_id == cid)
            })
            .map(|(i, _)| i)
            .collect();

        let filtered_refs: Vec<&MatchSummary> = filtered_indices
            .iter()
            .map(|&i| &profile.recent_matches[i])
            .collect();

        let recent_summary = summarize_recent(&filtered_refs);
        let kda_trend_points =
            charts::compute_kda_trend_points(&filtered_refs[..filtered_refs.len().min(20)]);
        let solo = profile
            .ranks
            .iter()
            .find(|rank| rank.queue == QueueType::RankedSolo);
        let rank_progression = charts::compute_rank_progression(
            &profile.recent_matches,
            history,
            solo,
            QueueType::RankedSolo,
        );
        let sorted_rosters = filtered_refs
            .iter()
            .map(|summary| sort_roster_indices(&summary.participants))
            .collect();

        Self {
            key,
            filtered_indices,
            recent_summary,
            kda_trend_points,
            rank_progression,
            sorted_rosters,
        }
    }
}

fn sort_roster_indices(participants: &[MatchParticipant]) -> (Vec<usize>, Vec<usize>) {
    let mut blue: Vec<usize> = participants
        .iter()
        .enumerate()
        .filter(|(_, p)| p.team_id == 100)
        .map(|(i, _)| i)
        .collect();
    let mut red: Vec<usize> = participants
        .iter()
        .enumerate()
        .filter(|(_, p)| p.team_id == 200)
        .map(|(i, _)| i)
        .collect();
    if blue.is_empty() && red.is_empty() {
        let mid = participants.len().div_ceil(2);
        for i in 0..participants.len() {
            if i < mid {
                blue.push(i);
            } else {
                red.push(i);
            }
        }
    }
    blue.sort_by_key(|&i| role_sort_key(participants[i].role));
    red.sort_by_key(|&i| role_sort_key(participants[i].role));
    (blue, red)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayoutTier {
    Wide,
    Medium,
    Compact,
}

impl LayoutTier {
    fn from_viewport(viewport_width: Pixels) -> (Self, f32) {
        let content_w = (f32::from(viewport_width) - 232.0).max(320.0);
        let tier = if content_w >= 1040.0 {
            Self::Wide
        } else if content_w >= 760.0 {
            Self::Medium
        } else {
            Self::Compact
        };
        (tier, content_w)
    }
}

pub fn profile_view(
    view: &mut MainWindowView,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let model = {
        let app = view.state.read(cx);
        ProfileModel::capture(app)
    };
    let (tier, content_w) = LayoutTier::from_viewport(window.viewport_size().width);

    if let Some(ref profile) = model.profile {
        let cache_key = ProfileCacheKey {
            riot_id: profile.riot_id.clone(),
            updated_at_epoch: profile.updated_at_epoch,
            history_len: model.history.len(),
            queue_filter: model.queue_filter,
            champion_filter: model.champion_filter,
        };
        let needs_recompute = view
            .profile_cache
            .as_ref()
            .is_none_or(|cache| cache.key != cache_key);
        if needs_recompute {
            let new_profile_or_filter = true;
            if new_profile_or_filter {
                view.profile_visible_matches = 20;
            }
            view.profile_cache = Some(ProfileComputedCache::compute(
                cache_key,
                profile,
                &model.history,
            ));
        }
        let cache = view.profile_cache.as_ref().expect("cache populated");
        let visible_matches = view.profile_visible_matches;
        let show_all_pool = view.profile_show_all_pool;

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .gap(px(12.))
            .child(loaded_profile(
                &model,
                profile,
                cache,
                visible_matches,
                show_all_pool,
                view.profile_lp_timeframe,
                view.profile_lp_hover_idx,
                tier,
                content_w,
                cx,
            ))
            .into_any_element()
    } else if model.loading {
        loading_profile(tier)
    } else {
        empty_profile(&model, cx)
    }
}

struct ProfileIcons {
    profile: Option<PathBuf>,
    ranks: FxHashMap<String, PathBuf>,
    champs: FxHashMap<(u32, String), PathBuf>,
    items: FxHashMap<u32, PathBuf>,
    spells: FxHashMap<u32, PathBuf>,
    runes: FxHashMap<u32, PathBuf>,
}

impl ProfileIcons {
    fn resolve(
        profile: &PlayerProfile,
        icons: &IconStore,
        catalog: &ChampionCatalog,
        expanded_match_id: Option<&str>,
        expanded_detail: Option<&MatchDetail>,
        app: &AppState,
    ) -> (Self, FxHashMap<u32, String>) {
        let mut ranks = FxHashMap::default();
        let mut insert_rank = |tier: &str| {
            let norm = normalize_rank_tier(tier).to_string();
            if let Entry::Vacant(slot) = ranks.entry(norm.clone())
                && let Some(path) = icons.path(&IconKey::Rank(norm))
            {
                slot.insert(path);
            }
        };
        insert_rank("unranked");
        for tier in charts::RANK_TIERS {
            insert_rank(tier);
        }
        for rank in &profile.ranks {
            insert_rank(&rank.tier);
        }

        let mut champs = FxHashMap::default();
        let mut insert_champ = |id: u32, name: &str| {
            let key_pair = (id, name.to_string());
            if let Entry::Vacant(slot) = champs.entry(key_pair)
                && let Some(dd_key) = resolve_champion_key(catalog, id, name)
                && let Some(path) = icons.path(&IconKey::Champion(dd_key))
            {
                slot.insert(path);
            }
        };

        let mut items = FxHashMap::default();
        let mut spells = FxHashMap::default();
        let mut runes = FxHashMap::default();
        let mut expanded_item_labels = FxHashMap::default();

        for entry in &profile.champion_pool {
            insert_champ(entry.champion_id, &entry.champion_name);
        }

        for summary in &profile.recent_matches {
            insert_champ(summary.champion_id, &summary.champion_name);
            let is_expanded = expanded_match_id == Some(summary.match_id.as_str());

            for &item_id in &summary.items {
                if item_id > 0 {
                    if let Entry::Vacant(slot) = items.entry(item_id)
                        && let Some(path) = icons.path(&IconKey::Item(item_id))
                    {
                        slot.insert(path);
                    }
                    if is_expanded {
                        expanded_item_labels
                            .entry(item_id)
                            .or_insert_with(|| app.item_label(item_id));
                    }
                }
            }
            if summary.trinket_id > 0 {
                if let Entry::Vacant(slot) = items.entry(summary.trinket_id)
                    && let Some(path) = icons.path(&IconKey::Item(summary.trinket_id))
                {
                    slot.insert(path);
                }
                if is_expanded {
                    expanded_item_labels
                        .entry(summary.trinket_id)
                        .or_insert_with(|| app.item_label(summary.trinket_id));
                }
            }
            for spell_id in summary.summoner_spells {
                if spell_id > 0
                    && let Entry::Vacant(slot) = spells.entry(spell_id)
                    && let Some(path) = icons.path(&IconKey::Spell(spell_id))
                {
                    slot.insert(path);
                }
            }
            for rune_id in [summary.keystone_id, summary.sub_style_id] {
                if rune_id > 0
                    && let Entry::Vacant(slot) = runes.entry(rune_id)
                    && let Some(path) = icons.path(&IconKey::Rune(rune_id))
                {
                    slot.insert(path);
                }
            }
            for participant in &summary.participants {
                insert_champ(participant.champion_id, &participant.champion_name);
            }
        }

        if let Some(detail) = expanded_detail {
            for player in &detail.players {
                insert_champ(player.champion_id, &player.champion_name);
                if let Some(tier) = player.rank_tier.as_deref() {
                    insert_rank(tier);
                }
                for &item_id in &player.items {
                    if item_id > 0
                        && let Entry::Vacant(slot) = items.entry(item_id)
                        && let Some(path) = icons.path(&IconKey::Item(item_id))
                    {
                        slot.insert(path);
                    }
                }
                for extra_item in [player.trinket_id, player.role_bound_item] {
                    if extra_item > 0
                        && let Entry::Vacant(slot) = items.entry(extra_item)
                        && let Some(path) = icons.path(&IconKey::Item(extra_item))
                    {
                        slot.insert(path);
                    }
                }
                for spell_id in player.summoner_spells {
                    if spell_id > 0
                        && let Entry::Vacant(slot) = spells.entry(spell_id)
                        && let Some(path) = icons.path(&IconKey::Spell(spell_id))
                    {
                        slot.insert(path);
                    }
                }
                for rune_id in [player.keystone_id, player.sub_style_id] {
                    if rune_id > 0
                        && let Entry::Vacant(slot) = runes.entry(rune_id)
                        && let Some(path) = icons.path(&IconKey::Rune(rune_id))
                    {
                        slot.insert(path);
                    }
                }
            }
            for rune_id in [detail.primary_style, detail.sub_style]
                .into_iter()
                .chain(detail.runes.iter().copied())
                .chain(detail.stat_shards.iter().copied())
            {
                if rune_id > 0
                    && let Entry::Vacant(slot) = runes.entry(rune_id)
                    && let Some(path) = icons.path(&IconKey::Rune(rune_id))
                {
                    slot.insert(path);
                }
            }
        }

        let resolved = Self {
            profile: icons.path(&IconKey::Profile(profile.profile_icon_id)),
            ranks,
            champs,
            items,
            spells,
            runes,
        };
        (resolved, expanded_item_labels)
    }

    fn rank(&self, tier: &str) -> Option<PathBuf> {
        let norm = normalize_rank_tier(tier);
        self.ranks.get(norm).cloned()
    }

    fn champ(&self, id: u32, name: &str) -> Option<PathBuf> {
        self.champs.get(&(id, name.to_string())).cloned()
    }

    fn item(&self, id: u32) -> Option<PathBuf> {
        self.items.get(&id).cloned()
    }

    fn spell(&self, id: u32) -> Option<PathBuf> {
        self.spells.get(&id).cloned()
    }

    fn rune(&self, id: u32) -> Option<PathBuf> {
        self.runes.get(&id).cloned()
    }
}

struct ProfileModel {
    queue_filter: ProfileQueueFilter,
    champion_filter: Option<u32>,
    expanded_match_id: Option<String>,
    expanded_match_tab: ExpandedMatchTab,
    expanded_match_detail: Option<MatchDetail>,
    match_detail_loading: bool,
    match_detail_error: Option<String>,
    loading: bool,
    error: Option<String>,
    profile: Option<PlayerProfile>,
    dashboard: Option<ProfileDashboard>,
    history: Vec<LpSnapshot>,
    icons: Option<ProfileIcons>,
    expanded_item_labels: FxHashMap<u32, String>,
}

impl ProfileModel {
    fn capture(app: &AppState) -> Self {
        let expanded_detail = app
            .expanded_match_id
            .as_deref()
            .and_then(|id| app.match_details.get(id))
            .cloned();
        let (icons, expanded_item_labels) = match app.profile.data() {
            Some(profile) => {
                let catalog = app
                    .champ_catalog
                    .read()
                    .unwrap_or_else(|err| err.into_inner());
                let (resolved, labels) = ProfileIcons::resolve(
                    profile,
                    &app.icons,
                    &catalog,
                    app.expanded_match_id.as_deref(),
                    expanded_detail.as_ref(),
                    app,
                );
                (Some(resolved), labels)
            }
            None => (None, FxHashMap::default()),
        };
        let match_detail_loading = app
            .expanded_match_id
            .as_ref()
            .is_some_and(|id| app.match_detail.is_loading_match(id));
        let dashboard = app
            .profile
            .data()
            .map(|profile| app.profile_dashboard(&profile.riot_id));
        Self {
            queue_filter: app.profile_queue_filter,
            champion_filter: app.profile_champion_filter,
            expanded_match_id: app.expanded_match_id.clone(),
            expanded_match_tab: app.expanded_match_tab,
            expanded_match_detail: expanded_detail,
            match_detail_loading,
            match_detail_error: app.match_detail.error().map(str::to_string),
            loading: app.profile.is_loading(),
            error: app.profile.error().map(str::to_string),
            profile: app.profile.data().cloned(),
            dashboard,
            history: app.lp_history.clone(),
            icons,
            expanded_item_labels,
        }
    }
}

fn loading_profile(tier: LayoutTier) -> AnyElement {
    let left_w = if tier == LayoutTier::Wide {
        300.0
    } else {
        264.0
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            shadcn::card()
                .p(px(20.))
                .flex()
                .items_center()
                .gap(px(16.))
                .child(shadcn::skeleton("prof-skel-av", 56., 56., 999.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(shadcn::skeleton("prof-skel-name", 220., 22., 6.))
                        .child(shadcn::skeleton("prof-skel-sub", 300., 12., 5.)),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .gap(px(16.))
                .child(
                    div()
                        .w(px(left_w))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .children(
                            (0..3usize).map(|i| {
                                shadcn::skeleton(("prof-skel-left", i), left_w, 140., 12.)
                            }),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(shadcn::skeleton("prof-skel-hdr", 680., 140., 12.))
                        .children(
                            (0..4usize)
                                .map(|i| shadcn::skeleton(("prof-skel-row", i), 680., 96., 10.)),
                        ),
                ),
        )
        .into_any_element()
}

fn empty_profile(model: &ProfileModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .when_some(model.error.clone(), |col, err| {
            col.child(div().w(px(460.)).max_w_full().child(shadcn::alert(
                "Lookup failed",
                err,
                true,
            )))
        })
        .child(shadcn::empty_state(
            "Search a summoner",
            "Type Name#TAG in the search bar and press Enter.",
            None,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(shadcn::button_sm(
                    "open-client-profile",
                    "Open Client Profile",
                    ButtonVariant::Primary,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.open_client_profile(cx));
                    }),
                ))
                .child(shadcn::button_sm(
                    "demo-profile",
                    "Load Demo Profile",
                    ButtonVariant::Secondary,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.load_sample_profile(cx));
                    }),
                )),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn loaded_profile(
    model: &ProfileModel,
    profile: &PlayerProfile,
    cache: &ProfileComputedCache,
    visible_matches: usize,
    show_all_pool: bool,
    lp_timeframe: Option<charts::LpTimeframe>,
    lp_hover_idx: Option<usize>,
    tier: LayoutTier,
    content_w: f32,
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

    let error_banner = model.error.clone().map(|err| {
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(div().flex_1().child(shadcn::alert("Notice", err, true)))
            .child(shadcn::button_sm(
                "profile-retry-err",
                "Try again",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.refresh_profile(cx));
                }),
            ))
    });

    if tier == LayoutTier::Compact {
        return div()
            .id("profile-compact-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(hero(model, profile, cx))
                    .when_some(live_dashboard(model, cx), |col, card| col.child(card))
                    .when_some(error_banner, |col, el| col.child(el))
                    .child(solo_rank_card(model, solo))
                    .child(lp_trend_card(model, cache, lp_timeframe, lp_hover_idx, cx))
                    .child(compact_rank_card(model, "Ranked Flex", flex))
                    .children(
                        other
                            .iter()
                            .map(|rank| compact_rank_card(model, rank.queue.label(), Some(*rank))),
                    )
                    .child(champion_pool_card(
                        model,
                        &profile.champion_pool,
                        show_all_pool,
                        cx,
                    ))
                    .child(match_history_column(
                        model,
                        profile,
                        cache,
                        visible_matches,
                        tier,
                        content_w,
                        cx,
                    )),
            )
            .into_any_element();
    }

    let sidebar_w = match tier {
        LayoutTier::Wide => 300.0,
        LayoutTier::Medium | LayoutTier::Compact => 264.0,
    };

    div()
        .id("profile-scroll")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(hero(model, profile, cx))
                .when_some(live_dashboard(model, cx), |col, card| col.child(card))
                .when_some(error_banner, |col, el| col.child(el))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(16.))
                        .child(left_sidebar(
                            model,
                            profile,
                            cache,
                            solo,
                            flex,
                            &other,
                            sidebar_w,
                            show_all_pool,
                            lp_timeframe,
                            lp_hover_idx,
                            cx,
                        ))
                        .child(match_history_column(
                            model,
                            profile,
                            cache,
                            visible_matches,
                            tier,
                            (content_w - sidebar_w - 16.0).max(320.0),
                            cx,
                        )),
                ),
        )
        .into_any_element()
}

fn live_dashboard(model: &ProfileModel, cx: &mut Context<MainWindowView>) -> Option<AnyElement> {
    let dash = model.dashboard.as_ref()?;
    let seat = dash.seat.as_ref()?;
    Some(seat_dashboard(seat, dash.preview, cx))
}

fn seat_dashboard(
    seat: &ProfileLiveSeat,
    preview: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut cells = Vec::new();
    if let Some(score) = &seat.score {
        cells.push(flat_stat("Level", score.level.to_string()));
        cells.push(flat_stat(
            "KDA",
            format!("{}/{}/{}", score.kills, score.deaths, score.assists),
        ));
        cells.push(flat_stat(
            "CS",
            format!(
                "{} ({}/m)",
                score.creep_score,
                format_one_decimal(score.cs_per_min)
            ),
        ));
        if let Some(gold) = score.current_gold {
            cells.push(flat_stat("Gold", format_gold(gold)));
        }
        if let Some(gpm) = score.gold_per_min {
            cells.push(flat_stat("GPM", format_one_decimal(gpm)));
        }
        if let Some(kp) = score.kill_participation {
            cells.push(flat_stat("KP", format_percent(kp)));
        }
        if let Some(vision) = score.vision_per_min {
            cells.push(flat_stat("Vision", format_one_decimal(vision)));
        }
        if score.is_dead {
            cells.push(flat_stat("Status", "Dead".into()));
        }
    }
    if let Some(rank) = &seat.rank {
        cells.push(flat_stat("Rank", rank.clone()));
    }
    if let Some(record) = &seat.champion_record {
        cells.push(flat_stat("Champion", record.clone()));
    }
    if let Some(on_role) = seat.on_role {
        cells.push(flat_stat(
            "Role fit",
            if on_role { "Main" } else { "Off-role" }.into(),
        ));
    }

    shadcn::card()
        .flex_shrink_0()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(7.))
                                .h(px(7.))
                                .rounded(px(999.))
                                .bg(theme::green_win())
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t(format!("In game · {}", seat.queue))),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::muted_fg())
                                .child(t(format!("{} · {}", seat.champion, seat.clock))),
                        )
                        .when(preview, |row| {
                            row.child(shadcn::tag_pill("Preview", TagTone::Neutral))
                        }),
                )
                .child(shadcn::button_sm(
                    "profile-open-live",
                    "Open Live Game",
                    ButtonVariant::Outline,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.set_tab(AppTab::LiveGame, cx));
                    }),
                )),
        )
        .when(!cells.is_empty(), |card| {
            card.child(div().flex().flex_wrap().gap(px(20.)).children(cells))
        })
        .into_any_element()
}

fn flat_stat(label: &'static str, value: String) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::muted_fg())
                .child(t(label)),
        )
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(value)),
        )
        .into_any_element()
}

fn hero(
    model: &ProfileModel,
    profile: &PlayerProfile,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let initials = summoner_initials(&profile.riot_id.game_name);
    let profile_icon_path = model.icons.as_ref().and_then(|icons| icons.profile.clone());

    let avatar_widget = if let Some(path) = profile_icon_path {
        div()
            .relative()
            .w(px(56.))
            .h(px(56.))
            .flex_shrink_0()
            .child(
                div()
                    .size_full()
                    .rounded(px(999.))
                    .p(px(2.))
                    .border(px(2.))
                    .border_color(theme::primary())
                    .bg(theme::card_bg())
                    .child(
                        div()
                            .size_full()
                            .rounded(px(999.))
                            .overflow_hidden()
                            .child(img(path).size_full().object_fit(ObjectFit::Cover)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(-6.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .h(px(16.))
                            .px(px(7.))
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
                            .child(t(profile.summoner_level.to_string())),
                    ),
            )
            .into_any_element()
    } else {
        shadcn::avatar(initials, profile.summoner_level)
    };

    shadcn::card()
        .flex_shrink_0()
        .p(px(20.))
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .min_w(px(0.))
                .child(avatar_widget)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .min_w(px(0.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(px(22.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme::foreground())
                                        .child(t(profile.riot_id.game_name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(22.))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme::subtle_fg())
                                        .child(t(format!("#{}", profile.riot_id.tag_line))),
                                )
                                .child(div().ml(px(4.)).child(shadcn::badge(
                                    profile.riot_id.region.short_label(),
                                    BadgeVariant::Secondary,
                                ))),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::muted_fg())
                                .child(t(format!(
                                    "Level {} · {} recent matches · {} champions",
                                    profile.summoner_level,
                                    profile.recent_matches.len(),
                                    profile.champion_pool.len(),
                                ))),
                        )
                        .when(!profile.tags.is_empty(), |col| {
                            col.child(
                                div()
                                    .mt(px(4.))
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .children(profile.tags.iter().map(|tag| {
                                        let tone = match tag.sentiment {
                                            TagSentiment::Positive => TagTone::Positive,
                                            TagSentiment::Warning => TagTone::Warning,
                                            TagSentiment::Neutral => TagTone::Neutral,
                                        };
                                        shadcn::tag_pill(tag.label.clone(), tone)
                                    })),
                            )
                        }),
                ),
        )
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(shadcn::button_disabled(
                    "refresh-profile",
                    if model.loading {
                        "Updating…"
                    } else {
                        "Update"
                    },
                    ButtonVariant::Primary,
                    model.loading,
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
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn left_sidebar(
    model: &ProfileModel,
    profile: &PlayerProfile,
    cache: &ProfileComputedCache,
    solo: Option<&RankedEntry>,
    flex: Option<&RankedEntry>,
    other: &[&RankedEntry],
    width: f32,
    show_all_pool: bool,
    lp_timeframe: Option<charts::LpTimeframe>,
    lp_hover_idx: Option<usize>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(solo_rank_card(model, solo))
        .child(lp_trend_card(model, cache, lp_timeframe, lp_hover_idx, cx))
        .child(compact_rank_card(model, "Ranked Flex", flex))
        .children(
            other
                .iter()
                .map(|rank| compact_rank_card(model, rank.queue.label(), Some(*rank))),
        )
        .child(champion_pool_card(
            model,
            &profile.champion_pool,
            show_all_pool,
            cx,
        ))
        .into_any_element()
}

fn solo_rank_card(model: &ProfileModel, rank: Option<&RankedEntry>) -> AnyElement {
    let tier_key = rank.map(|r| r.tier.as_str()).unwrap_or("UNRANKED");
    let emblem_path = model.icons.as_ref().and_then(|icons| icons.rank(tier_key));
    let unranked = rank.is_none();

    shadcn::card()
        .flex_shrink_0()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t("Ranked Solo / Duo")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(
                    div()
                        .w(px(72.))
                        .h(px(72.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(unranked, |box_el| box_el.opacity(0.40))
                        .child(if let Some(path) = emblem_path {
                            img(path)
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element()
                        } else {
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::muted_fg())
                                .child(t(tier_short(tier_key)))
                                .into_any_element()
                        }),
                )
                .child(match rank {
                    Some(rank) => {
                        let wr = rank.win_rate();
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground())
                                    .truncate()
                                    .child(t(tier_division_label(rank))),
                            )
                            .child(
                                div()
                                    .font_family(theme::mono())
                                    .text_size(px(13.))
                                    .text_color(theme::muted_fg())
                                    .child(t(format!("{} LP", rank.lp.max(0)))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .font_family(theme::mono())
                                    .text_size(px(12.))
                                    .child(
                                        div()
                                            .text_color(theme::muted_fg())
                                            .child(t(format!("{}W {}L ·", rank.wins, rank.losses))),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme::winrate_color(wr))
                                            .child(t(format!("{} WR", format_percent(wr)))),
                                    ),
                            )
                            .into_any_element()
                    }
                    None => div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("Unranked")),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::muted_fg())
                                .child(t("No ranked games yet")),
                        )
                        .into_any_element(),
                }),
        )
        .when_some(rank.filter(|r| !is_apex_tier(&r.tier)), |card, r| {
            let pct = (r.lp.clamp(0, 100)) as f32;
            card.child(
                div()
                    .w_full()
                    .h(px(6.))
                    .rounded(px(999.))
                    .overflow_hidden()
                    .bg(theme::accent())
                    .flex()
                    .when(pct > 0.5, |bar| {
                        bar.child(
                            div()
                                .h_full()
                                .flex_grow(pct.max(0.01))
                                .bg(theme::green_win()),
                        )
                    })
                    .child(div().h_full().flex_grow((100.0 - pct).max(0.01))),
            )
        })
        .into_any_element()
}

fn lp_trend_card(
    model: &ProfileModel,
    cache: &ProfileComputedCache,
    lp_timeframe: Option<charts::LpTimeframe>,
    lp_hover_idx: Option<usize>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let series = &cache.rank_progression;
    let active_tf = lp_timeframe.unwrap_or_else(|| charts::default_lp_timeframe(&series.points));
    let filtered = charts::filter_lp_points_by_timeframe(&series.points, active_tf);
    let has_curve = filtered.len() >= 2;
    let net_delta = charts::series_net_delta(&filtered);

    let now_epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let rank_icons: Vec<(usize, Option<PathBuf>)> = charts::RANK_TIERS
        .iter()
        .enumerate()
        .map(|(tier_idx, tier_name)| {
            let path = model.icons.as_ref().and_then(|icons| icons.rank(tier_name));
            (tier_idx, path)
        })
        .collect();

    let p = theme::palette();
    let mut tf_toggle = div()
        .w_full()
        .mt(px(6.))
        .mb(px(8.))
        .h(px(24.))
        .p(px(2.))
        .rounded(px(6.))
        .bg(theme::secondary())
        .flex()
        .items_center()
        .gap(px(2.));
    for (idx, tf) in charts::LpTimeframe::ALL.iter().copied().enumerate() {
        let active = tf == active_tf;
        tf_toggle = tf_toggle.child(
            div()
                .id(("lp-tf", idx))
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.))
                .whitespace_nowrap()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .bg(if active {
                    theme::accent()
                } else {
                    theme::with_alpha(p.background, 0.0)
                })
                .text_color(if active {
                    theme::foreground()
                } else {
                    theme::muted_fg()
                })
                .hover(move |style| {
                    if active {
                        style
                    } else {
                        style.text_color(theme::foreground())
                    }
                })
                .cursor(CursorStyle::PointingHand)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.profile_lp_timeframe = Some(tf);
                    this.profile_lp_hover_idx = None;
                    cx.notify();
                }))
                .child(t(tf.label())),
        );
    }

    let delta_pill = net_delta.map(|lp| {
        let (arrow, col) = if lp >= 0 {
            ("▲", theme::green_win())
        } else {
            ("▼", theme::red_chaos())
        };
        div()
            .font_family(theme::mono())
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(col)
            .whitespace_nowrap()
            .child(t(format!("{arrow} {} LP", format_signed(lp))))
            .into_any_element()
    });

    let view_weak = cx.weak_entity();
    let on_hover = move |idx: Option<usize>, cx: &mut gpui::App| {
        view_weak
            .update(cx, |this, cx| {
                if this.profile_lp_hover_idx != idx {
                    this.profile_lp_hover_idx = idx;
                    cx.notify();
                }
            })
            .ok();
    };

    shadcn::card()
        .flex_shrink_0()
        .overflow_hidden()
        .p(px(14.))
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t("LP History")),
                )
                .when_some(delta_pill, |row, pill| row.child(pill)),
        )
        .child(tf_toggle)
        .child(if has_curve {
            charts::rank_progression_chart(
                filtered,
                rank_icons,
                148.,
                lp_hover_idx,
                now_epoch_secs,
                on_hover,
            )
        } else {
            div()
                .text_size(px(12.))
                .text_color(theme::muted_fg())
                .child(t("Refresh after ranked games to plot your LP climb."))
                .into_any_element()
        })
        .into_any_element()
}

fn compact_rank_card(model: &ProfileModel, title: &str, rank: Option<&RankedEntry>) -> AnyElement {
    let tier_key = rank.map(|r| r.tier.as_str()).unwrap_or("UNRANKED");
    let emblem_path = model.icons.as_ref().and_then(|icons| icons.rank(tier_key));
    let unranked = rank.is_none();

    shadcn::card()
        .flex_shrink_0()
        .p(px(14.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .w(px(40.))
                .h(px(40.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .when(unranked, |box_el| box_el.opacity(0.40))
                .child(if let Some(path) = emblem_path {
                    img(path)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::muted_fg())
                        .child(t(tier_short(tier_key)))
                        .into_any_element()
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(title.to_string())),
                )
                .child(match rank {
                    Some(rank) => {
                        let wr = rank.win_rate();
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme::muted_fg())
                                    .truncate()
                                    .child(t(format!(
                                        "{} · {} LP",
                                        tier_division_label(rank),
                                        rank.lp.max(0)
                                    ))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .font_family(theme::mono())
                                    .text_size(px(11.))
                                    .child(
                                        div()
                                            .text_color(theme::muted_fg())
                                            .child(t(format!("{}W {}L ·", rank.wins, rank.losses))),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme::winrate_color(wr))
                                            .child(t(format!("{} WR", format_percent(wr)))),
                                    ),
                            )
                            .into_any_element()
                    }
                    None => div()
                        .text_size(px(12.))
                        .text_color(theme::muted_fg())
                        .child(t("Unranked"))
                        .into_any_element(),
                }),
        )
        .into_any_element()
}

fn champion_pool_card(
    model: &ProfileModel,
    pool: &[ChampionPoolEntry],
    show_all: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let total_capped = pool.len().min(24);
    let shown_count = if show_all {
        total_capped
    } else {
        total_capped.min(8)
    };

    shadcn::card()
        .flex_shrink_0()
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("Champion Stats")),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::muted_fg())
                                .child(t("Click a champion to filter")),
                        ),
                )
                .when(model.champion_filter.is_some(), |hdr| {
                    hdr.child(shadcn::button_sm(
                        "clear-champ-filter",
                        "Clear",
                        ButtonVariant::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.clear_profile_champion_filter(cx));
                        }),
                    ))
                }),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(
                    pool.iter()
                        .take(shown_count)
                        .enumerate()
                        .map(|(idx, entry)| {
                            pool_row(
                                idx,
                                entry,
                                model.icons.as_ref().and_then(|icons| {
                                    icons.champ(entry.champion_id, &entry.champion_name)
                                }),
                                model.champion_filter == Some(entry.champion_id),
                                cx,
                            )
                        }),
                )
                .when(pool.is_empty(), |this| {
                    this.child(shadcn::alert(
                        "No champion stats",
                        "Search a player with ranked or normal games to populate their pool.",
                        false,
                    ))
                })
                .when(total_capped > 8, |col| {
                    col.child(
                        div()
                            .pt(px(6.))
                            .flex()
                            .justify_center()
                            .child(shadcn::button_sm(
                                "pool-show-all",
                                if show_all {
                                    "Show fewer".to_string()
                                } else {
                                    format!("Show all {total_capped}")
                                },
                                ButtonVariant::Ghost,
                                cx.listener(|this, _, _, cx| {
                                    this.profile_show_all_pool = !this.profile_show_all_pool;
                                    cx.notify();
                                }),
                            )),
                    )
                }),
        )
        .into_any_element()
}

fn pool_row(
    idx: usize,
    entry: &ChampionPoolEntry,
    champ_icon: Option<PathBuf>,
    selected: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let wr = entry.win_rate();
    let kda = entry.kda();
    let champ_id = entry.champion_id;
    let initials = summoner_initials(&entry.champion_name);
    let p = theme::palette();

    div()
        .id(("champ-pool-row", idx))
        .w_full()
        .h(px(56.))
        .px(px(8.))
        .rounded(px(8.))
        .bg(if selected {
            theme::with_alpha(p.primary, 0.14)
        } else {
            theme::with_alpha(p.card, 0.0)
        })
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::accent()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.toggle_profile_champion_filter(champ_id, cx);
            });
        }))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(framed_icon(
            champ_icon,
            36.,
            999.,
            theme::border(),
            theme::secondary(),
            div()
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::muted_fg())
                .child(t(initials)),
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
                        .text_size(px(12.))
                        .line_height(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .truncate()
                        .child(t(entry.champion_name.clone())),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .line_height(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::kda_color(kda))
                        .child(t(format!("{}:1 KDA", format_one_decimal(kda)))),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .line_height(px(13.))
                        .text_color(theme::muted_fg())
                        .truncate()
                        .child(t(format!(
                            "{:.1} / {:.1} / {:.1}",
                            entry.avg_kills, entry.avg_deaths, entry.avg_assists
                        ))),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::winrate_color(wr))
                                .child(t(format!("{} WR", format_percent(wr)))),
                        )
                        .child(
                            div()
                                .text_color(theme::muted_fg())
                                .child(t(format!("· {}G", entry.games))),
                        ),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(format!("{:.0} CS", entry.avg_cs))),
                ),
        )
        .into_any_element()
}

fn match_history_column(
    model: &ProfileModel,
    profile: &PlayerProfile,
    cache: &ProfileComputedCache,
    visible_matches: usize,
    tier: LayoutTier,
    avail_w: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let total_matches = profile.recent_matches.len();
    let filtered_count = cache.filtered_indices.len();
    let shown_count = filtered_count.min(visible_matches);

    let filtered_champ_name = model.champion_filter.and_then(|cid| {
        profile
            .champion_pool
            .iter()
            .find(|c| c.champion_id == cid)
            .map(|c| c.champion_name.clone())
            .or_else(|| {
                profile
                    .recent_matches
                    .iter()
                    .find(|m| m.champion_id == cid)
                    .map(|m| m.champion_name.clone())
            })
    });

    let queue_tabs: Vec<AnyElement> = ProfileQueueFilter::ALL
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, filter)| {
            shadcn::tab_underline(
                ("profile-queue-tab", idx),
                filter.label(),
                filter == model.queue_filter,
                cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.set_profile_queue_filter(filter, cx));
                }),
            )
        })
        .collect();

    let header_card = shadcn::card()
        .w_full()
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(36.))
                .px(px(16.))
                .flex()
                .items_stretch()
                .justify_between()
                .gap(px(10.))
                .border_b_1()
                .border_color(theme::border_subtle())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("Match History")),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::muted_fg())
                                .child(t(format!("Showing {shown_count} of {total_matches}"))),
                        )
                        .when_some(filtered_champ_name, |row, cname| {
                            row.child(
                                div()
                                    .id("active-champ-chip")
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.update(cx, |state, cx| {
                                            state.clear_profile_champion_filter(cx);
                                        });
                                    }))
                                    .child(shadcn::tag_pill(
                                        format!("Champion: {cname} ✕"),
                                        TagTone::Neutral,
                                    )),
                            )
                        }),
                )
                .child(shadcn::tabs_underline(queue_tabs)),
        )
        .when(filtered_count > 0, |card| {
            card.child(recent_summary_strip(model, cache, tier, avail_w))
        });

    let remaining = filtered_count.saturating_sub(shown_count);

    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(header_card)
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(
                    cache
                        .filtered_indices
                        .iter()
                        .take(shown_count)
                        .enumerate()
                        .map(|(filtered_idx, &orig_idx)| {
                            let summary = &profile.recent_matches[orig_idx];
                            let roster = &cache.sorted_rosters[filtered_idx];
                            match_card(
                                filtered_idx,
                                summary,
                                roster,
                                model,
                                profile,
                                tier,
                                avail_w,
                                cx,
                            )
                        }),
                )
                .when(filtered_count == 0, |col| {
                    col.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(div().flex_1().child(shadcn::alert(
                                "No matches in this filter",
                                "Switch queue tabs, clear the champion filter, or click Update to load recent games.",
                                false,
                            )))
                            .child(shadcn::button_sm(
                                "profile-show-all-queues",
                                "Show all queues",
                                ButtonVariant::Ghost,
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| {
                                        state.set_profile_queue_filter(
                                            ProfileQueueFilter::All,
                                            cx,
                                        );
                                        state.clear_profile_champion_filter(cx);
                                    });
                                }),
                            )),
                    )
                })
                .when(remaining > 0, |col| {
                    col.child(
                        div()
                            .pt(px(4.))
                            .pb(px(8.))
                            .flex()
                            .justify_center()
                            .child(shadcn::button(
                                "profile-show-more",
                                "Show 20 more",
                                ButtonVariant::Secondary,
                                cx.listener(|this, _, _, cx| {
                                    this.profile_visible_matches =
                                        this.profile_visible_matches.saturating_add(20);
                                    cx.notify();
                                }),
                            )),
                    )
                }),
        )
        .into_any_element()
}

struct RecentChampAggregate {
    champion_id: u32,
    champion_name: String,
    games: u32,
    wins: u32,
    kills: u32,
    deaths: u32,
    assists: u32,
}

impl RecentChampAggregate {
    fn win_rate(&self) -> f32 {
        if self.games == 0 {
            0.0
        } else {
            100.0 * self.wins as f32 / self.games as f32
        }
    }
}

struct RecentSummary {
    wins: u32,
    losses: u32,
    win_rate: f32,
    avg_k: f32,
    avg_d: f32,
    avg_a: f32,
    avg_kda: f32,
    avg_cs_per_min: f32,
    avg_vision_per_game: f32,
    top_champs: Vec<RecentChampAggregate>,
}

fn summarize_recent(matches: &[&MatchSummary]) -> RecentSummary {
    let mut games = 0u32;
    let mut wins = 0u32;
    let mut kills = 0u32;
    let mut deaths = 0u32;
    let mut assists = 0u32;
    let mut cs_m_sum = 0.0f32;
    let mut vision_sum = 0u32;
    let mut by_champ: FxHashMap<u32, RecentChampAggregate> = FxHashMap::default();

    for m in matches.iter().copied().filter(|m| !m.is_remake) {
        games += 1;
        wins += u32::from(m.win);
        kills += m.kills;
        deaths += m.deaths;
        assists += m.assists;
        cs_m_sum += m.cs_per_min();
        vision_sum += m.vision_score;
        let entry = by_champ
            .entry(m.champion_id)
            .or_insert_with(|| RecentChampAggregate {
                champion_id: m.champion_id,
                champion_name: m.champion_name.clone(),
                games: 0,
                wins: 0,
                kills: 0,
                deaths: 0,
                assists: 0,
            });
        entry.games += 1;
        entry.wins += u32::from(m.win);
        entry.kills += m.kills;
        entry.deaths += m.deaths;
        entry.assists += m.assists;
    }

    let losses = games.saturating_sub(wins);
    let div_g = games.max(1) as f32;
    let win_rate = if games == 0 {
        0.0
    } else {
        100.0 * wins as f32 / div_g
    };

    let mut top_champs: Vec<RecentChampAggregate> = by_champ.into_values().collect();
    top_champs.sort_by(|a, b| {
        b.games
            .cmp(&a.games)
            .then(b.wins.cmp(&a.wins))
            .then(a.champion_id.cmp(&b.champion_id))
    });
    top_champs.truncate(3);

    RecentSummary {
        wins,
        losses,
        win_rate,
        avg_k: kills as f32 / div_g,
        avg_d: deaths as f32 / div_g,
        avg_a: assists as f32 / div_g,
        avg_kda: compute_kda_ratio(kills as f32, deaths as f32, assists as f32),
        avg_cs_per_min: cs_m_sum / div_g,
        avg_vision_per_game: vision_sum as f32 / div_g,
        top_champs,
    }
}

fn recent_summary_strip(
    model: &ProfileModel,
    cache: &ProfileComputedCache,
    tier: LayoutTier,
    avail_w: f32,
) -> AnyElement {
    let stats = &cache.recent_summary;
    let p = theme::palette();

    let show_sparkline = tier == LayoutTier::Wide || avail_w >= 580.0;
    let max_champs = match tier {
        LayoutTier::Wide => 3,
        LayoutTier::Medium => 3,
        LayoutTier::Compact => 2,
    };

    let strip_divider = || {
        div()
            .w(px(1.))
            .h(px(38.))
            .bg(theme::border_subtle())
            .flex_shrink_0()
    };

    let farm_stat_row = |label: &'static str, value: String| {
        div()
            .flex()
            .items_baseline()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::muted_fg())
                    .whitespace_nowrap()
                    .child(t(label)),
            )
            .child(
                div()
                    .font_family(theme::mono())
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground())
                    .whitespace_nowrap()
                    .child(t(value)),
            )
    };

    div()
        .w_full()
        .h(px(68.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(16.))
        // Segment 1: Win Rate (50px donut + 60% / 12W 8L)
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(charts::winrate_donut_chart(stats.wins, stats.losses, 50.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .font_family(theme::mono())
                                .text_size(px(16.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::winrate_color(stats.win_rate))
                                .whitespace_nowrap()
                                .child(t(format_percent(stats.win_rate))),
                        )
                        .child(
                            div()
                                .font_family(theme::mono())
                                .text_size(px(11.))
                                .text_color(theme::muted_fg())
                                .whitespace_nowrap()
                                .child(t(format!("{}W {}L", stats.wins, stats.losses))),
                        ),
                ),
        )
        .child(strip_divider())
        // Segment 2: KDA (no CS/m on this line so it never truncates)
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_start()
                .justify_center()
                .gap(px(2.))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(16.))
                        .line_height(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::kda_color(stats.avg_kda))
                        .whitespace_nowrap()
                        .child(t(format!("{:.2} KDA", stats.avg_kda))),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .whitespace_nowrap()
                        .child(t(format!(
                            "{:.1} / {:.1} / {:.1}",
                            stats.avg_k, stats.avg_d, stats.avg_a,
                        ))),
                ),
        )
        .child(strip_divider())
        // Segment 3: Avg Farm & Vision (CS/m + Vis/g)
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(4.))
                .child(farm_stat_row(
                    "CS/m",
                    format_one_decimal(stats.avg_cs_per_min),
                ))
                .child(farm_stat_row(
                    "Vis/g",
                    format_one_decimal(stats.avg_vision_per_game),
                )),
        )
        // Segment 4: KDA Trend Sparkline (flex-fills available width)
        .when(show_sparkline, |row| {
            row.child(strip_divider()).child(
                div()
                    .flex_1()
                    .min_w(px(140.))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_start()
                    .justify_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::muted_fg())
                            .child(t("KDA Trend")),
                    )
                    .child(charts::trend_sparkline_chart_fill(
                        cache.kda_trend_points.clone(),
                        Some(3.0),
                        theme::muted_fg(),
                        theme::with_alpha(p.muted_foreground, 0.12),
                        36.,
                    )),
            )
        })
        // Segment 5: Top Champions (label over 3 circular 26px icons + 11px WR%)
        .when(!stats.top_champs.is_empty(), |row| {
            row.child(strip_divider()).child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .justify_center()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::muted_fg())
                            .child(t("Top Champions")),
                    )
                    .child(div().flex().items_center().gap(px(10.)).children(
                        stats.top_champs.iter().take(max_champs).map(|agg| {
                            let wr = agg.win_rate();
                            let icon = model
                                .icons
                                .as_ref()
                                .and_then(|icons| icons.champ(agg.champion_id, &agg.champion_name));
                            let initials = summoner_initials(&agg.champion_name);
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(2.))
                                .child(framed_icon(
                                    icon,
                                    26.,
                                    999.,
                                    theme::border(),
                                    theme::secondary(),
                                    div()
                                        .text_size(px(9.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme::muted_fg())
                                        .child(t(initials)),
                                ))
                                .child(
                                    div()
                                        .font_family(theme::mono())
                                        .text_size(px(11.))
                                        .line_height(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::winrate_color(wr))
                                        .child(t(format_percent(wr))),
                                )
                        }),
                    )),
            )
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn match_card(
    match_idx: usize,
    summary: &MatchSummary,
    sorted_roster: &(Vec<usize>, Vec<usize>),
    model: &ProfileModel,
    profile: &PlayerProfile,
    tier: LayoutTier,
    avail_w: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let ratio = compute_kda_ratio(
        summary.kills as f32,
        summary.deaths as f32,
        summary.assists as f32,
    );
    let outcome_color = theme::outcome_ink(summary.win, summary.is_remake);
    let (outcome, tint, tint_hover) = if summary.is_remake {
        ("REMAKE", theme::remake_tint(), theme::remake_tint_hover())
    } else if summary.win {
        ("WIN", theme::win_tint(), theme::win_tint_hover())
    } else {
        ("LOSS", theme::loss_tint(), theme::loss_tint_hover())
    };

    let expanded = model.expanded_match_id.as_deref() == Some(summary.match_id.as_str());
    let match_id_for_toggle = summary.match_id.clone();

    let compact = tier == LayoutTier::Compact;
    let show_teams = !compact && avail_w >= 700.0;

    let champ_icon = model
        .icons
        .as_ref()
        .and_then(|icons| icons.champ(summary.champion_id, &summary.champion_name));
    let rel_time = format_relative_time(summary.creation_epoch_ms);
    let multikill = multikill_label(summary.max_multikill);

    let tracked_lp = summary.lp_delta.filter(|&v| v != 0);
    let is_ranked_queue = matches!(summary.queue, QueueType::RankedSolo | QueueType::RankedFlex);
    let lp_line: Option<AnyElement> = if let Some(lp) = tracked_lp {
        let (arrow, col) = if lp > 0 {
            ("▲", theme::profile_win())
        } else {
            ("▼", theme::profile_loss())
        };
        Some(
            div()
                .font_family(theme::mono())
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .text_color(col)
                .whitespace_nowrap()
                .child(t(format!("{arrow} {} LP", format_signed(lp))))
                .into_any_element(),
        )
    } else if is_ranked_queue && !summary.is_remake {
        Some(
            div()
                .font_family(theme::mono())
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::muted_fg())
                .whitespace_nowrap()
                .child(t("? LP"))
                .into_any_element(),
        )
    } else {
        None
    };

    // Zone 1: Meta (w-[86px] shrink_0)
    let zone_meta = div()
        .w(px(86.))
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .truncate()
                .child(t(summary.queue.label())),
        )
        .when(!rel_time.is_empty(), |col| {
            col.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::muted_fg())
                    .truncate()
                    .child(t(rel_time)),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(outcome_color)
                        .whitespace_nowrap()
                        .child(t(outcome)),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .whitespace_nowrap()
                        .child(t(format_duration(summary.duration_secs))),
                ),
        )
        .when_some(lp_line, |col, lp_el| col.child(lp_el));

    // Zone 2: Champ + Spells/Runes (w-[92px] shrink_0: 44px portrait + 2x2 20px icons, gap-[3px])
    let champ_avatar = div()
        .relative()
        .w(px(44.))
        .h(px(44.))
        .flex_shrink_0()
        .child(framed_icon(
            champ_icon,
            44.,
            999.,
            theme::border(),
            theme::secondary(),
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::muted_fg())
                .child(t(summoner_initials(&summary.champion_name))),
        ))
        .when(summary.level > 0, |box_el| {
            box_el.child(
                div()
                    .absolute()
                    .bottom(px(-2.))
                    .right(px(-2.))
                    .w(px(15.))
                    .h(px(15.))
                    .rounded(px(999.))
                    .bg(theme::secondary())
                    .border_1()
                    .border_color(theme::card_bg())
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(theme::mono())
                    .text_size(px(9.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground())
                    .child(t(summary.level.to_string())),
            )
        });

    let keystone_fallback = if summary.keystone_id > 0 {
        rune_short(summary.keystone_id)
    } else {
        "K".to_string()
    };
    let sub_fallback = if summary.sub_style_id > 0 {
        rune_style_short(summary.sub_style_id)
    } else {
        "S".to_string()
    };

    let rune_spell_grid = div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(framed_icon(
                    model
                        .icons
                        .as_ref()
                        .and_then(|icons| icons.rune(summary.keystone_id)),
                    20.,
                    5.,
                    theme::border(),
                    theme::muted_bg(),
                    div()
                        .text_size(px(8.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::muted_fg())
                        .child(t(keystone_fallback)),
                ))
                .child(framed_icon(
                    model
                        .icons
                        .as_ref()
                        .and_then(|icons| icons.rune(summary.sub_style_id)),
                    20.,
                    5.,
                    theme::border(),
                    theme::muted_bg(),
                    div()
                        .text_size(px(8.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::muted_fg())
                        .child(t(sub_fallback)),
                )),
        )
        .child(div().flex().items_center().gap(px(3.)).children(
            summary.summoner_spells.into_iter().map(|spell_id| {
                let icon = model.icons.as_ref().and_then(|icons| icons.spell(spell_id));
                framed_icon(
                    icon,
                    20.,
                    5.,
                    theme::border(),
                    theme::secondary(),
                    div()
                        .text_size(px(8.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::muted_fg())
                        .child(t(if spell_id > 0 {
                            summoner_spell_short(spell_id)
                        } else {
                            "-"
                        })),
                )
            }),
        ));

    let zone_champ = div()
        .w(px(92.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(5.))
        .child(champ_avatar)
        .child(rune_spell_grid);

    // Zone 3: KDA & Farm (w-[126px] shrink_0, 3 tight stacked lines)
    let farm_vis_line = if summary.queue.is_aram() && summary.vision_score == 0 {
        format!(
            "{} CS ({}/m) · {} KP",
            summary.cs + summary.jungle_cs,
            format_one_decimal(summary.cs_per_min()),
            format_percent(summary.kill_participation),
        )
    } else {
        format!(
            "{} CS ({}/m) · {} Vis",
            summary.cs + summary.jungle_cs,
            format_one_decimal(summary.cs_per_min()),
            summary.vision_score,
        )
    };

    let zone_kda = div()
        .w(px(126.))
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(3.))
                .font_family(theme::mono())
                .text_size(px(14.))
                .line_height(px(16.))
                .font_weight(FontWeight::BOLD)
                .whitespace_nowrap()
                .child(
                    div()
                        .text_color(theme::foreground())
                        .child(t(summary.kills.to_string())),
                )
                .child(div().text_color(theme::subtle_fg()).child(t("/")))
                .child(
                    div()
                        .text_color(theme::foreground())
                        .child(t(summary.deaths.to_string())),
                )
                .child(div().text_color(theme::subtle_fg()).child(t("/")))
                .child(
                    div()
                        .text_color(theme::foreground())
                        .child(t(summary.assists.to_string())),
                ),
        )
        .child(
            div()
                .font_family(theme::mono())
                .text_size(px(12.))
                .line_height(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::kda_color(ratio))
                .whitespace_nowrap()
                .child(t(format!(
                    "{} KDA",
                    format_kda(summary.kills, summary.deaths, summary.assists)
                ))),
        )
        .child(
            div()
                .text_size(px(11.))
                .line_height(px(14.))
                .text_color(theme::muted_fg())
                .whitespace_nowrap()
                .child(t(farm_vis_line)),
        )
        .when_some(multikill, |col, label| {
            col.child(
                div()
                    .mt(px(1.))
                    .flex()
                    .child(shadcn::tag_pill(format!("{label} Kill"), TagTone::Gold)),
            )
        });

    // Zone 4: Items (w-[112px] shrink_0 — 4x2 grid of 24px icons, gap-[3px], trinket top-right)
    let item_slot = |slot_idx: usize| -> AnyElement {
        let item_id = summary.items.get(slot_idx).copied().unwrap_or(0);
        if item_id > 0 {
            framed_icon(
                model.icons.as_ref().and_then(|icons| icons.item(item_id)),
                24.,
                5.,
                theme::border(),
                theme::secondary(),
                div()
                    .text_size(px(8.))
                    .text_color(theme::muted_fg())
                    .child(t("•")),
            )
        } else {
            div()
                .w(px(24.))
                .h(px(24.))
                .rounded(px(5.))
                .bg(theme::muted_bg())
                .flex_shrink_0()
                .into_any_element()
        }
    };

    let trinket_slot = if summary.trinket_id > 0 {
        framed_icon(
            model
                .icons
                .as_ref()
                .and_then(|icons| icons.item(summary.trinket_id)),
            24.,
            5.,
            theme::border(),
            theme::secondary(),
            div()
                .text_size(px(8.))
                .text_color(theme::muted_fg())
                .child(t("•")),
        )
    } else {
        div()
            .w(px(24.))
            .h(px(24.))
            .rounded(px(5.))
            .bg(theme::muted_bg())
            .flex_shrink_0()
            .into_any_element()
    };

    let empty_slot = || {
        div()
            .w(px(24.))
            .h(px(24.))
            .rounded(px(5.))
            .bg(theme::muted_bg())
            .flex_shrink_0()
    };

    let zone_items = div()
        .w(px(112.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(3.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(item_slot(0))
                .child(item_slot(1))
                .child(item_slot(2))
                .child(trinket_slot),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(item_slot(3))
                .child(item_slot(4))
                .child(item_slot(5))
                .child(empty_slot()),
        );

    // Zone 5: Score ring (w-[46px] shrink_0, 36px badge centered)
    let ring_col = if summary.is_remake {
        theme::muted_fg()
    } else {
        outcome_color
    };
    let zone_ring = div()
        .w(px(46.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .when_some(summary.carry_score, |wrap, score| {
            wrap.child(charts::score_ring(score, 36., ring_col))
        });

    // Zone 7: Chevron (w-[20px] shrink_0)
    let chevron = div()
        .w(px(20.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(glyph(
            if expanded {
                Glyph::ChevronUp
            } else {
                Glyph::ChevronDown
            },
            14.,
            theme::muted_fg(),
        ));

    let base_row = div()
        .id(("match-card", match_idx))
        .relative()
        .w_full()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(tint)
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| style.bg(tint_hover))
        .on_click(cx.listener(move |this, _, _, cx| {
            let id = match_id_for_toggle.clone();
            this.state
                .update(cx, |state, cx| state.toggle_expanded_match(id, cx));
        }))
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.))
                .bg(outcome_color),
        );
    let row = if !compact {
        base_row
            .h(px(96.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(zone_meta)
            .child(zone_champ)
            .child(zone_kda)
            .child(zone_items)
            .child(zone_ring)
            .when(show_teams, |row| {
                row.child(participants_grid(
                    match_idx,
                    summary,
                    sorted_roster,
                    model,
                    profile,
                    cx,
                ))
            })
            .when(!show_teams, |row| row.child(div().flex_1()))
            .child(chevron)
    } else {
        base_row
            .min_h(px(96.))
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(zone_meta)
                    .child(zone_champ)
                    .child(zone_kda)
                    .child(zone_ring)
                    .child(div().ml_auto().child(chevron)),
            )
            .child(zone_items)
    };

    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(row)
        .when(expanded, |col| {
            col.child(div().mt(px(4.)).child(expanded_match_panel(
                match_idx, summary, model, profile, tier, cx,
            )))
        })
        .into_any_element()
}

fn participants_grid(
    match_idx: usize,
    summary: &MatchSummary,
    sorted_roster: &(Vec<usize>, Vec<usize>),
    model: &ProfileModel,
    profile: &PlayerProfile,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    if summary.participants.is_empty() {
        return div()
            .flex_1()
            .min_w(px(196.))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.))
            .text_color(theme::subtle_fg())
            .child(t("Roster unavailable"))
            .into_any_element();
    }

    let mut row_counter = 0usize;
    let mut render_team = |indices: &[usize], counter: &mut usize| -> AnyElement {
        let mut rows = Vec::with_capacity(indices.len());
        for &part_idx in indices.iter().take(5) {
            if let Some(part) = summary.participants.get(part_idx) {
                let slot_idx = *counter;
                *counter += 1;
                rows.push(participant_chip(
                    match_idx * 16 + slot_idx,
                    part,
                    model
                        .icons
                        .as_ref()
                        .and_then(|icons| icons.champ(part.champion_id, &part.champion_name)),
                    profile,
                    cx,
                ));
            }
        }
        div()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(1.))
            .children(rows)
            .into_any_element()
    };

    let blue_col = render_team(&sorted_roster.0, &mut row_counter);
    let red_col = render_team(&sorted_roster.1, &mut row_counter);

    div()
        .flex_1()
        .min_w(px(196.))
        .overflow_hidden()
        .flex()
        .items_start()
        .gap(px(8.))
        .child(blue_col)
        .child(red_col)
        .into_any_element()
}

fn participant_chip(
    element_seq: usize,
    part: &MatchParticipant,
    champ_icon: Option<PathBuf>,
    profile: &PlayerProfile,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let is_self = !part.riot_name.is_empty()
        && part
            .riot_name
            .eq_ignore_ascii_case(&profile.riot_id.game_name)
        && (part.tag_line.is_empty()
            || part
                .tag_line
                .eq_ignore_ascii_case(&profile.riot_id.tag_line));
    let display = if part.riot_name.is_empty() {
        part.champion_name.clone()
    } else {
        part.riot_name.clone()
    };
    let clickable = !part.riot_name.is_empty() && !part.tag_line.is_empty();
    let initials = summoner_initials(&part.champion_name);

    let icon_box = framed_icon(
        champ_icon,
        14.,
        999.,
        theme::border(),
        theme::secondary(),
        div()
            .text_size(px(7.))
            .font_weight(FontWeight::BOLD)
            .text_color(theme::muted_fg())
            .child(t(initials)),
    );

    let name_el = div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .text_size(px(11.))
        .font_weight(if is_self {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if is_self {
            theme::foreground()
        } else {
            theme::muted_fg()
        })
        .child(t(display));

    let base = div()
        .w_full()
        .min_w(px(0.))
        .overflow_hidden()
        .h(px(16.))
        .px(px(2.))
        .rounded(px(3.))
        .flex()
        .items_center()
        .gap(px(4.))
        .child(icon_box)
        .child(name_el);

    if clickable {
        let name = part.riot_name.clone();
        let tag = part.tag_line.clone();
        let region = profile.riot_id.region;
        base.id(("match-p", element_seq))
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(theme::with_alpha(theme::palette().accent, 0.7)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.state.update(cx, |state, cx| {
                    state.open_participant_profile(name.clone(), tag.clone(), region, cx);
                });
            }))
            .into_any_element()
    } else {
        base.into_any_element()
    }
}

fn expanded_match_panel(
    match_idx: usize,
    summary: &MatchSummary,
    model: &ProfileModel,
    profile: &PlayerProfile,
    tier: LayoutTier,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut tabs = shadcn::segmented(true);
    for (idx, tab) in ExpandedMatchTab::ALL.iter().copied().enumerate() {
        tabs = tabs.child(shadcn::segment(
            ("match-detail-tab", match_idx * 4 + idx),
            tab.label(),
            tab == model.expanded_match_tab,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_expanded_match_tab(tab, cx));
            }),
        ));
    }

    let body = if model.match_detail_loading && model.expanded_match_detail.is_none() {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(
                (0..6usize).map(|i| shadcn::skeleton(("match-detail-skel", i), 640., 32., 6.)),
            )
            .into_any_element()
    } else if let Some(detail) = model.expanded_match_detail.as_ref() {
        match model.expanded_match_tab {
            ExpandedMatchTab::PostGame => {
                expanded_scoreboard_tab(match_idx, summary, detail, model, profile, tier, cx)
            }
            ExpandedMatchTab::Build => expanded_build_tab(summary, detail, model),
            ExpandedMatchTab::Graphs => expanded_graphs_tab(summary, detail, model),
        }
    } else {
        let retry_id = summary.match_id.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when_some(model.match_detail_error.clone(), |col, err| {
                col.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(div().flex_1().child(shadcn::alert(
                            "Detailed scoreboard unavailable",
                            err,
                            true,
                        )))
                        .child(shadcn::button_sm(
                            ("retry-match-detail", match_idx),
                            "Retry",
                            ButtonVariant::Ghost,
                            cx.listener(move |this, _, _, cx| {
                                let id = retry_id.clone();
                                this.state.update(cx, |state, cx| {
                                    state.toggle_expanded_match(id.clone(), cx);
                                    state.toggle_expanded_match(id, cx);
                                });
                            }),
                        )),
                )
            })
            .child(expanded_quick_stats(summary, model))
            .into_any_element()
    };

    div()
        .p(px(16.))
        .rounded(px(10.))
        .bg(theme::muted_bg())
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.))
                .child(tabs)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(shadcn::tag_pill(
                            format!("{} · {}", summary.champion_name, summary.role.short_label()),
                            TagTone::Neutral,
                        ))
                        .child(shadcn::tag_pill(
                            format!("KP {}", format_percent(summary.kill_participation)),
                            TagTone::Neutral,
                        ))
                        .when_some(summary.carry_score, |row, score| {
                            row.child(shadcn::tag_pill(
                                format!("Carry {score}"),
                                if score >= 85 {
                                    TagTone::Gold
                                } else {
                                    TagTone::Primary
                                },
                            ))
                        }),
                ),
        )
        .child(body)
        .into_any_element()
}

fn expanded_scoreboard_tab(
    match_idx: usize,
    summary: &MatchSummary,
    detail: &MatchDetail,
    model: &ProfileModel,
    profile: &PlayerProfile,
    tier: LayoutTier,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut blue: Vec<&MatchPlayerDetail> = detail
        .players
        .iter()
        .filter(|pl| pl.team_id == 100)
        .collect();
    let mut red: Vec<&MatchPlayerDetail> = detail
        .players
        .iter()
        .filter(|pl| pl.team_id == 200)
        .collect();
    blue.sort_by_key(|pl| role_sort_key(pl.role));
    red.sort_by_key(|pl| role_sort_key(pl.role));

    let max_damage = detail
        .players
        .iter()
        .map(|pl| pl.damage)
        .max()
        .unwrap_or(1)
        .max(1);

    let blue_won = detail.winning_team == 100
        || (detail.winning_team == 0
            && blue.iter().any(|pl| is_profile_player(pl, profile)) == summary.win);

    let (
        first_team,
        first_obj,
        first_name,
        first_won,
        second_team,
        second_obj,
        second_name,
        second_won,
    ) = if blue_won {
        (
            blue,
            &detail.team_blue,
            "Blue Team",
            true,
            red,
            &detail.team_red,
            "Red Team",
            false,
        )
    } else {
        (
            red,
            &detail.team_red,
            "Red Team",
            true,
            blue,
            &detail.team_blue,
            "Blue Team",
            false,
        )
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(scoreboard_team_table(
            match_idx * 32,
            first_name,
            first_won,
            first_obj,
            &first_team,
            max_damage,
            summary.duration_secs,
            model,
            profile,
            tier,
            cx,
        ))
        .child(scoreboard_team_table(
            match_idx * 32 + 16,
            second_name,
            second_won,
            second_obj,
            &second_team,
            max_damage,
            summary.duration_secs,
            model,
            profile,
            tier,
            cx,
        ))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn scoreboard_team_table(
    base_seq: usize,
    team_name: &str,
    won: bool,
    objectives: &TeamObjectives,
    players: &[&MatchPlayerDetail],
    max_damage: u32,
    duration_secs: u32,
    model: &ProfileModel,
    profile: &PlayerProfile,
    tier: LayoutTier,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let p = theme::palette();
    let (accent, accent_hex) = if won {
        (theme::profile_win(), theme::profile_win_hex())
    } else {
        (theme::profile_loss(), theme::profile_loss_hex())
    };
    let header_bg = theme::with_alpha(accent_hex, 0.14);
    let border_col = theme::with_alpha(accent_hex, 0.32);

    let team_kills: u32 = objectives
        .kills
        .max(players.iter().map(|pl| pl.kills).sum());
    let team_gold: u32 = objectives.gold.max(players.iter().map(|pl| pl.gold).sum());

    let top_carry_idx = players
        .iter()
        .enumerate()
        .filter_map(|(i, pl)| pl.carry_score.map(|s| (i, s)))
        .max_by_key(|(_, s)| *s)
        .map(|(i, _)| i);

    let compact = tier == LayoutTier::Compact;
    let obj_text = if objectives.hordes > 0 {
        format!(
            "{} Kills · {}g · {} Towers · {} Dragons · {} Barons · {} Grubs",
            team_kills,
            format_gold(team_gold),
            objectives.towers,
            objectives.dragons,
            objectives.barons,
            objectives.hordes
        )
    } else {
        format!(
            "{} Kills · {}g · {} Towers · {} Dragons · {} Barons",
            team_kills,
            format_gold(team_gold),
            objectives.towers,
            objectives.dragons,
            objectives.barons
        )
    };

    div()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(border_col)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .bg(header_bg)
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(accent)
                                .child(t(if won { "Victory" } else { "Defeat" })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::muted_fg())
                                .child(t(format!("({team_name})"))),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(obj_text)),
                ),
        )
        .when(!compact, |tbl| {
            tbl.child(
                div()
                    .w_full()
                    .px(px(8.))
                    .py(px(3.))
                    .bg(theme::with_alpha(p.muted, 0.35))
                    .border_t_1()
                    .border_color(theme::with_alpha(p.border, 0.4))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::muted_fg())
                    .child(div().w(px(164.)).flex_shrink_0().child(t("Player")))
                    .child(
                        div()
                            .w(px(44.))
                            .flex_shrink_0()
                            .text_center()
                            .child(t("Carry")),
                    )
                    .child(
                        div()
                            .w(px(104.))
                            .flex_shrink_0()
                            .text_center()
                            .child(t("KDA")),
                    )
                    .child(
                        div()
                            .w(px(76.))
                            .flex_shrink_0()
                            .text_center()
                            .child(t("Damage")),
                    )
                    .child(
                        div()
                            .w(px(44.))
                            .flex_shrink_0()
                            .text_center()
                            .child(t("Gold")),
                    )
                    .child(
                        div()
                            .w(px(46.))
                            .flex_shrink_0()
                            .text_center()
                            .child(t("CS")),
                    )
                    .child(
                        div()
                            .w(px(40.))
                            .flex_shrink_0()
                            .text_center()
                            .child(t("Wards")),
                    )
                    .child(
                        div()
                            .w(px(82.))
                            .flex_shrink_0()
                            .text_center()
                            .child(t("Items")),
                    ),
            )
        })
        .children(players.iter().enumerate().map(|(i, pl)| {
            let badge = if top_carry_idx == Some(i) {
                Some(if won { "MVP" } else { "ACE" })
            } else {
                None
            };
            scoreboard_player_row(
                base_seq + i,
                pl,
                won,
                badge,
                team_kills,
                max_damage,
                duration_secs,
                compact,
                model,
                profile,
                cx,
            )
        }))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn scoreboard_player_row(
    seq: usize,
    pl: &MatchPlayerDetail,
    team_won: bool,
    mvp_badge: Option<&'static str>,
    team_kills: u32,
    max_damage: u32,
    duration_secs: u32,
    compact: bool,
    model: &ProfileModel,
    profile: &PlayerProfile,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let p = theme::palette();
    let is_self = is_profile_player(pl, profile);
    let ratio = pl.kda_ratio();
    let kp = pl.kill_participation.unwrap_or_else(|| {
        if team_kills == 0 {
            0.0
        } else {
            100.0 * (pl.kills + pl.assists) as f32 / team_kills as f32
        }
    });
    let total_cs = pl.total_cs();
    let cs_m = compute_cs_per_min(total_cs, duration_secs);
    let dmg_ratio = (pl.damage as f32 / max_damage.max(1) as f32).clamp(0.0, 1.0);
    let champ_icon = model
        .icons
        .as_ref()
        .and_then(|icons| icons.champ(pl.champion_id, &pl.champion_name));

    let clickable = !pl.riot_name.is_empty() && !pl.tag_line.is_empty();
    let name_text = if pl.riot_name.is_empty() {
        pl.champion_name.clone()
    } else {
        pl.riot_name.clone()
    };

    let base_name = div()
        .text_xs()
        .font_weight(if is_self {
            gpui::FontWeight::BOLD
        } else {
            gpui::FontWeight::SEMIBOLD
        })
        .text_color(if is_self {
            theme::primary()
        } else {
            theme::foreground()
        })
        .truncate()
        .child(t(name_text));

    let name_el: AnyElement = if clickable {
        let name = pl.riot_name.clone();
        let tag = pl.tag_line.clone();
        let region = profile.riot_id.region;
        base_name
            .id(("sb-player", seq))
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.text_color(theme::primary()))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.state.update(cx, |state, cx| {
                    state.open_participant_profile(name.clone(), tag.clone(), region, cx);
                });
            }))
            .into_any_element()
    } else {
        base_name.into_any_element()
    };

    let item_sz = if compact { 18.0 } else { 19.0 };
    let render_item_slot = |item_id: u32, rounded: f32| -> AnyElement {
        if item_id > 0 {
            framed_icon(
                model.icons.as_ref().and_then(|icons| icons.item(item_id)),
                item_sz,
                rounded,
                theme::border(),
                theme::secondary(),
                div()
                    .text_size(px(8.))
                    .text_color(theme::muted_fg())
                    .child(t("•")),
            )
        } else {
            div()
                .w(px(item_sz))
                .h(px(item_sz))
                .rounded(px(rounded))
                .bg(theme::with_alpha(p.muted, 0.55))
                .border_1()
                .border_color(theme::with_alpha(p.border, 0.5))
                .flex_shrink_0()
                .into_any_element()
        }
    };

    // 4x2 compact item grid: items[0..3] + trinket on top; items[3..6] + role_bound_item on bottom.
    let items_grid = div()
        .w(px(82.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(render_item_slot(pl.items.first().copied().unwrap_or(0), 3.))
                .child(render_item_slot(pl.items.get(1).copied().unwrap_or(0), 3.))
                .child(render_item_slot(pl.items.get(2).copied().unwrap_or(0), 3.))
                .child(render_item_slot(pl.trinket_id, 999.)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(render_item_slot(pl.items.get(3).copied().unwrap_or(0), 3.))
                .child(render_item_slot(pl.items.get(4).copied().unwrap_or(0), 3.))
                .child(render_item_slot(pl.items.get(5).copied().unwrap_or(0), 3.))
                .child(render_item_slot(pl.role_bound_item, 3.)),
        );

    let champ_block = div()
        .w(px(164.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .relative()
                .w(px(28.))
                .h(px(28.))
                .flex_shrink_0()
                .child(framed_icon(
                    champ_icon,
                    28.,
                    5.,
                    if is_self {
                        theme::primary()
                    } else {
                        theme::border()
                    },
                    theme::secondary(),
                    div()
                        .text_size(px(8.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::muted_fg())
                        .child(t(summoner_initials(&pl.champion_name))),
                ))
                .when(pl.level > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(-2.))
                            .left(px(-2.))
                            .px(px(3.))
                            .rounded(px(6.))
                            .bg(theme::card_bg())
                            .border_1()
                            .border_color(theme::border())
                            .text_size(px(8.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::foreground())
                            .child(t(pl.level.to_string())),
                    )
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .children(pl.summoner_spells.into_iter().map(|sid| {
                    framed_icon(
                        model.icons.as_ref().and_then(|icons| icons.spell(sid)),
                        13.,
                        3.,
                        theme::border(),
                        theme::secondary(),
                        div()
                            .text_size(px(7.))
                            .text_color(theme::muted_fg())
                            .child(t("-")),
                    )
                })),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(framed_icon(
                    model
                        .icons
                        .as_ref()
                        .and_then(|icons| icons.rune(pl.keystone_id)),
                    13.,
                    999.,
                    theme::border(),
                    theme::muted_bg(),
                    div()
                        .text_size(px(7.))
                        .text_color(theme::muted_fg())
                        .child(t("K")),
                ))
                .child(framed_icon(
                    model
                        .icons
                        .as_ref()
                        .and_then(|icons| icons.rune(pl.sub_style_id)),
                    13.,
                    999.,
                    theme::border(),
                    theme::muted_bg(),
                    div()
                        .text_size(px(7.))
                        .text_color(theme::muted_fg())
                        .child(t("S")),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(name_el)
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(theme::muted_fg())
                        .truncate()
                        .child(t(pl
                            .rank_short()
                            .unwrap_or_else(|| pl.role.short_label().to_string()))),
                ),
        );

    let carry_block = div()
        .w(px(44.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(1.))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(match pl.carry_score {
                    Some(s) if s >= 85 => theme::green_win(),
                    Some(s) if s >= 70 => theme::foreground(),
                    _ => theme::muted_fg(),
                })
                .child(t(pl
                    .carry_score
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "—".to_string()))),
        )
        .when_some(mvp_badge, |col, tag| {
            col.child(
                div()
                    .px(px(4.))
                    .rounded(px(4.))
                    .bg(if tag == "MVP" {
                        theme::with_alpha(p.warning, 0.22)
                    } else {
                        theme::with_alpha(p.primary, 0.22)
                    })
                    .text_size(px(8.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(if tag == "MVP" {
                        theme::amber_warn()
                    } else {
                        theme::primary()
                    })
                    .child(t(tag)),
            )
        });

    let kda_block = div()
        .w(px(104.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(4.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(format!("{}/{}/{}", pl.kills, pl.deaths, pl.assists))),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(theme::muted_fg())
                        .child(t(format!("({:.0}%)", kp.min(100.0)))),
                ),
        )
        .child(
            div()
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::kda_color(ratio))
                .child(t(format!(
                    "{} KDA",
                    format_kda(pl.kills, pl.deaths, pl.assists)
                ))),
        );

    let dmg_bar_col = if team_won {
        theme::blue_order()
    } else {
        theme::red_chaos()
    };
    let dmg_block = div()
        .w(px(76.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(format_gold(pl.damage))),
        )
        .child(shadcn::progress_bar(dmg_ratio * 100.0, dmg_bar_col));

    let gold_block = div()
        .w(px(44.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::foreground())
                .child(t(format_gold(pl.gold))),
        );

    let cs_block = div()
        .w(px(46.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::foreground())
                .child(t(total_cs.to_string())),
        )
        .child(
            div()
                .text_size(px(9.))
                .text_color(theme::muted_fg())
                .child(t(format!("{cs_m:.1}/m"))),
        );

    let wards_block = div()
        .w(px(40.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::foreground())
                .child(t(pl.wards_placed.to_string())),
        )
        .when(pl.control_wards > 0, |col| {
            col.child(
                div()
                    .text_size(px(9.))
                    .text_color(theme::muted_fg())
                    .child(t(format!("{} pink", pl.control_wards))),
            )
        });

    div()
        .w_full()
        .px(px(8.))
        .py(px(3.))
        .border_t_1()
        .border_color(theme::with_alpha(p.border, 0.55))
        .bg(if is_self {
            theme::with_alpha(p.primary, 0.14)
        } else {
            theme::with_alpha(p.card, 0.0)
        })
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
        .child(champ_block)
        .child(carry_block)
        .child(kda_block)
        .child(dmg_block)
        .child(gold_block)
        .child(cs_block)
        .child(wards_block)
        .child(items_grid)
        .into_any_element()
}

fn expanded_build_tab(
    summary: &MatchSummary,
    detail: &MatchDetail,
    model: &ProfileModel,
) -> AnyElement {
    let p = theme::palette();
    let mut item_ids: Vec<u32> = summary.items.iter().copied().filter(|id| *id > 0).collect();
    if summary.trinket_id > 0 {
        item_ids.push(summary.trinket_id);
    }

    let primary_runes: Vec<u32> = detail.runes.iter().copied().take(4).collect();
    let secondary_runes: Vec<u32> = detail.runes.iter().copied().skip(4).take(2).collect();

    let rune_chip = |rune_id: u32, size: f32| -> AnyElement {
        div()
            .px(px(8.))
            .py(px(5.))
            .rounded(px(8.))
            .bg(theme::with_alpha(p.muted, 0.55))
            .border_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .gap(px(6.))
            .child(framed_icon(
                model.icons.as_ref().and_then(|icons| icons.rune(rune_id)),
                size,
                999.,
                theme::border(),
                theme::secondary(),
                div()
                    .text_size(px(9.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::muted_fg())
                    .child(t(rune_short(rune_id))),
            ))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::foreground())
                    .child(t(rune_name(rune_id))),
            )
            .into_any_element()
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::muted_fg())
                        .child(t("Items Built")),
                )
                .child(item_icon_cards_row(&item_ids, model)),
        )
        .when(
            !detail.runes.is_empty() || !detail.stat_shards.is_empty(),
            |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::muted_fg())
                                .child(t(format!(
                                    "Runes · {} + {}",
                                    rune_style_name(detail.primary_style),
                                    rune_style_name(detail.sub_style)
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(
                                    primary_runes.into_iter().enumerate().map(|(i, id)| {
                                        rune_chip(id, if i == 0 { 26. } else { 20. })
                                    }),
                                )
                                .children(secondary_runes.into_iter().map(|id| rune_chip(id, 20.)))
                                .children(
                                    detail
                                        .stat_shards
                                        .iter()
                                        .copied()
                                        .map(|id| rune_chip(id, 18.)),
                                ),
                        ),
                )
            },
        )
        .when(!detail.skill_path.is_empty(), |col| {
            col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::muted_fg())
                            .child(t("Skill Order")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(4.))
                            .children(detail.skill_path.iter().take(18).enumerate().map(
                                |(idx, key)| {
                                    let key_col = match key.as_str() {
                                        "Q" => theme::blue_order(),
                                        "W" => theme::green_win(),
                                        "E" => theme::amber_warn(),
                                        "R" => theme::primary(),
                                        _ => theme::muted_fg(),
                                    };
                                    div()
                                        .w(px(24.))
                                        .h(px(26.))
                                        .rounded(px(5.))
                                        .bg(theme::with_alpha(p.muted, 0.65))
                                        .border_1()
                                        .border_color(theme::border())
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .text_size(px(8.))
                                                .text_color(theme::muted_fg())
                                                .child(t(format!("{}", idx + 1))),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(key_col)
                                                .child(t(key.clone())),
                                        )
                                },
                            )),
                    ),
            )
        })
        .into_any_element()
}

fn expanded_graphs_tab(
    summary: &MatchSummary,
    detail: &MatchDetail,
    model: &ProfileModel,
) -> AnyElement {
    let p = theme::palette();
    let op_points: Vec<(f32, bool)> = detail
        .op_score_timeline
        .iter()
        .map(|&(_, score)| (score, score >= 60.0))
        .collect();
    let blue_dmg: u32 = detail
        .players
        .iter()
        .filter(|pl| pl.team_id == 100)
        .map(|pl| pl.damage)
        .sum();
    let red_dmg: u32 = detail
        .players
        .iter()
        .filter(|pl| pl.team_id == 200)
        .map(|pl| pl.damage)
        .sum();
    let total_dmg = (blue_dmg + red_dmg).max(1) as f32;
    let total_gold = (detail.team_blue.gold + detail.team_red.gold).max(1) as f32;
    let total_kills = (detail.team_blue.kills + detail.team_red.kills).max(1) as f32;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .when_some(detail.average_tier.clone(), |col, tier_label| {
            col.child(div().flex().items_center().gap(px(6.)).child(shadcn::badge(
                format!("Avg Tier: {tier_label}"),
                BadgeVariant::Outline,
            )))
        })
        .when(op_points.len() >= 2, |col| {
            let final_score = op_points.last().map(|pt| pt.0).unwrap_or(0.0);
            col.child(
                div()
                    .w_full()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(theme::with_alpha(p.muted, 0.35))
                    .border_1()
                    .border_color(theme::border())
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground())
                                    .child(t("OP Score Timeline (0–100)")),
                            )
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::primary())
                                    .child(t(format!("Final: {final_score:.0}"))),
                            ),
                    )
                    .child(charts::trend_sparkline_chart(
                        op_points,
                        Some(50.0),
                        theme::primary(),
                        theme::with_alpha(p.primary, 0.18),
                        420.,
                        72.,
                    )),
            )
        })
        .when(detail.gold_diff_frames.len() >= 2, |col| {
            col.child(charts::gold_diff_timeline_chart(
                detail.gold_diff_frames.clone(),
                128.,
            ))
        })
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(14.))
                .child(div().flex_1().min_w(px(200.)).child(charts::stat_bar_row(
                    "Team Kills (Blue vs Red)",
                    format!("{} vs {}", detail.team_blue.kills, detail.team_red.kills),
                    detail.team_blue.kills as f32 / total_kills,
                    theme::blue_order(),
                )))
                .child(div().flex_1().min_w(px(200.)).child(charts::stat_bar_row(
                    "Team Gold (Blue vs Red)",
                    format!(
                        "{} vs {}",
                        format_gold(detail.team_blue.gold),
                        format_gold(detail.team_red.gold)
                    ),
                    detail.team_blue.gold as f32 / total_gold,
                    theme::amber_warn(),
                )))
                .child(div().flex_1().min_w(px(200.)).child(charts::stat_bar_row(
                    "Team Damage (Blue vs Red)",
                    format!("{} vs {}", format_gold(blue_dmg), format_gold(red_dmg)),
                    blue_dmg as f32 / total_dmg,
                    theme::red_chaos(),
                ))),
        )
        .child(expanded_quick_stats(summary, model))
        .into_any_element()
}

fn expanded_quick_stats(summary: &MatchSummary, model: &ProfileModel) -> AnyElement {
    let mut item_ids: Vec<u32> = summary.items.iter().copied().filter(|id| *id > 0).collect();
    if summary.trinket_id > 0 {
        item_ids.push(summary.trinket_id);
    }

    let total_cs = summary.cs + summary.jungle_cs;
    let cs_per_min = summary.cs_per_min();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(16.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(charts::stat_bar_row(
                            "Damage to Champions",
                            format_gold(summary.damage),
                            summary.damage as f32 / 45_000.0,
                            theme::red_chaos(),
                        ))
                        .child(charts::stat_bar_row(
                            "Gold Earned",
                            format_gold(summary.gold),
                            summary.gold as f32 / 18_000.0,
                            theme::amber_warn(),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(charts::stat_bar_row(
                            "CS / min",
                            format!("{cs_per_min:.1} CS/m ({total_cs} total)"),
                            cs_per_min / 10.0,
                            theme::blue_order(),
                        ))
                        .child(charts::stat_bar_row(
                            "Vision Score",
                            format!("{} vision", summary.vision_score),
                            summary.vision_score as f32 / 50.0,
                            theme::green_win(),
                        ))
                        .when_some(summary.carry_score, |col, score| {
                            col.child(charts::stat_bar_row(
                                "Carry Score",
                                format!("{score} (Avg 75)"),
                                score as f32 / 150.0,
                                theme::primary(),
                            ))
                        }),
                ),
        )
        .when(!item_ids.is_empty(), |col| {
            col.child(item_icon_cards_row(&item_ids, model))
        })
        .into_any_element()
}

fn item_icon_cards_row(item_ids: &[u32], model: &ProfileModel) -> AnyElement {
    let p = theme::palette();
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
        .children(item_ids.iter().copied().map(|id| {
            let label = model
                .expanded_item_labels
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("Item {id}"));
            div()
                .px(px(7.))
                .py(px(4.))
                .rounded(px(8.))
                .bg(theme::with_alpha(p.muted, 0.55))
                .border_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .gap(px(6.))
                .child(framed_icon(
                    model.icons.as_ref().and_then(|icons| icons.item(id)),
                    24.,
                    5.,
                    theme::border(),
                    theme::secondary(),
                    div()
                        .text_size(px(8.))
                        .text_color(theme::muted_fg())
                        .child(t("•")),
                ))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::foreground())
                        .child(t(label)),
                )
        }))
        .into_any_element()
}

fn is_profile_player(pl: &MatchPlayerDetail, profile: &PlayerProfile) -> bool {
    !pl.riot_name.is_empty()
        && pl
            .riot_name
            .eq_ignore_ascii_case(&profile.riot_id.game_name)
        && (pl.tag_line.is_empty() || pl.tag_line.eq_ignore_ascii_case(&profile.riot_id.tag_line))
}

fn framed_icon(
    path: Option<PathBuf>,
    size: f32,
    radius: f32,
    _border_col: Rgba,
    bg_col: Rgba,
    fallback: impl IntoElement,
) -> AnyElement {
    let mut box_el = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .border_1()
        .border_color(theme::with_alpha(0xFFFFFF, 0.10))
        .bg(bg_col)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();

    if let Some(path) = path {
        box_el = box_el.child(
            img(path)
                .size_full()
                .rounded(px(radius))
                .object_fit(ObjectFit::Cover),
        );
    } else {
        box_el = box_el.child(fallback);
    }

    box_el.into_any_element()
}

fn tier_division_label(rank: &RankedEntry) -> String {
    if rank.tier.is_empty() || rank.tier.eq_ignore_ascii_case("UNRANKED") {
        "Unranked".to_string()
    } else if is_apex_tier(&rank.tier) || rank.division.is_empty() {
        capitalize(&rank.tier)
    } else {
        format!("{} {}", capitalize(&rank.tier), rank.division)
    }
}

fn is_apex_tier(tier: &str) -> bool {
    matches!(
        tier.to_ascii_uppercase().as_str(),
        "MASTER" | "GRANDMASTER" | "CHALLENGER"
    )
}

fn tier_short(tier: &str) -> &'static str {
    match tier.to_ascii_uppercase().as_str() {
        "IRON" => "IRN",
        "BRONZE" => "BRZ",
        "SILVER" => "SLV",
        "GOLD" => "GLD",
        "PLATINUM" => "PLT",
        "EMERALD" => "EMR",
        "DIAMOND" => "DIA",
        "MASTER" => "MST",
        "GRANDMASTER" => "GM",
        "CHALLENGER" => "CHL",
        _ => "UNR",
    }
}

fn rune_short(rune_id: u32) -> String {
    let name = rune_name(rune_id);
    name.split_whitespace()
        .filter_map(|part| part.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

fn rune_style_short(style_id: u32) -> String {
    rune_style_name(style_id)
        .chars()
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

const fn role_sort_key(role: Role) -> u8 {
    match role {
        Role::Top => 0,
        Role::Jungle => 1,
        Role::Mid => 2,
        Role::Adc => 3,
        Role::Support => 4,
        Role::None | Role::All => 5,
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            first.to_uppercase().collect::<String>() + &chars.as_str().to_ascii_lowercase()
        }
    }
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
