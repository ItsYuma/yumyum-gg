use std::collections::hash_map::Entry;
use std::path::PathBuf;

use gpui::{
    AnyElement, Context, CursorStyle, ObjectFit, Pixels, Rgba, Window, div, img, prelude::*, px,
};
use rustc_hash::FxHashMap;
use yumyum_core::{
    ChampionCatalog, ChampionPoolEntry, LpSnapshot, MatchDetail, MatchParticipant,
    MatchPlayerDetail, MatchSummary, PlayerProfile, QueueType, RankedEntry, Role, TagSentiment,
    TeamObjectives, ThemeId, compute_cs_per_min, compute_kda_ratio, compute_lp_delta, format_kda,
};

use crate::icons::{IconKey, IconStore, normalize_rank_tier, resolve_champion_key};
use crate::state::{
    AppState, AppTab, ExpandedMatchTab, ProfileDashboard, ProfileLiveSeat, ProfileQueueFilter,
};
use crate::theme;
use crate::ui::charts;
use crate::ui::format::{
    format_duration, format_gold, format_one_decimal, format_percent, format_relative_time,
    format_signed, multikill_label,
};
use crate::ui::main_window::MainWindowView;
use crate::ui::names::{rune_name, rune_style_name, summoner_spell_short};
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::widgets::t;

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
    view: &MainWindowView,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let state = view.state.clone();
    let model = {
        let app = view.state.read(cx);
        ProfileModel::capture(app)
    };
    let (tier, content_w) = LayoutTier::from_viewport(window.viewport_size().width);

    match model.profile {
        Some(ref profile) => div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .gap(px(12.))
            .child(loaded_profile(&model, profile, tier, content_w, state, cx))
            .into_any_element(),
        None => div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(12.))
            .child(theme_bar(model.theme, cx))
            .child(empty_profile(&model, cx))
            .into_any_element(),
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
    theme: ThemeId,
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
        let (icons, expanded_item_labels) = match app.current_profile.as_ref() {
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
        let match_detail_loading =
            app.expanded_match_id.is_some() && app.match_detail_loading == app.expanded_match_id;
        let dashboard = app
            .current_profile
            .as_ref()
            .map(|profile| app.profile_dashboard(&profile.riot_id));
        Self {
            theme: app.config.theme,
            queue_filter: app.profile_queue_filter,
            champion_filter: app.profile_champion_filter,
            expanded_match_id: app.expanded_match_id.clone(),
            expanded_match_tab: app.expanded_match_tab,
            expanded_match_detail: expanded_detail,
            match_detail_loading,
            match_detail_error: app.match_detail_error.clone(),
            loading: app.profile_loading,
            error: app.profile_error.clone(),
            profile: app.current_profile.clone(),
            dashboard,
            history: app.lp_history.clone(),
            icons,
            expanded_item_labels,
        }
    }
}

fn theme_bar(active: ThemeId, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .px(px(14.))
        .py(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t("Appearance")),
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
                    "Open the summoner connected to the League client, or search any Name#TAG.",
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
                            "open-client-profile",
                            "Open Client Profile",
                            ButtonVariant::Primary,
                            cx.listener(|this, _, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.open_client_profile(cx));
                            }),
                        ))
                        .child(shadcn::button(
                            "demo-profile",
                            "Load Demo Profile",
                            ButtonVariant::Secondary,
                            cx.listener(|this, _, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.load_sample_profile(cx));
                            }),
                        ))
                        .child(shadcn::button(
                            "refresh-empty",
                            "Refresh",
                            ButtonVariant::Ghost,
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
    model: &ProfileModel,
    profile: &PlayerProfile,
    tier: LayoutTier,
    content_w: f32,
    _state: gpui::Entity<AppState>,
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
                    .gap(px(10.))
                    .child(hero(model, profile, cx))
                    .when_some(live_dashboard(model, cx), |col, card| col.child(card))
                    .when_some(model.error.clone(), |col, err| {
                        col.child(shadcn::alert("Notice", err, true).into_any_element())
                    })
                    .child(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(240.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .child(solo_rank_card(model, solo))
                                    .child(lp_trend_card(model, profile, solo)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(compact_rank_card(model, "Ranked Flex", flex))
                                    .children(other.iter().map(|rank| {
                                        compact_rank_card(model, rank.queue.label(), Some(*rank))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(240.))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .child(champion_pool_card(model, &profile.champion_pool, cx)),
                    )
                    .child(match_history_column(model, profile, tier, content_w, cx)),
            )
            .into_any_element();
    }

    let sidebar_w = match tier {
        LayoutTier::Wide => 280.0,
        LayoutTier::Medium => 248.0,
        LayoutTier::Compact => 248.0,
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .gap(px(12.))
        .child(hero(model, profile, cx))
        .when_some(live_dashboard(model, cx), |col, card| col.child(card))
        .when_some(model.error.clone(), |col, err| {
            col.child(shadcn::alert("Notice", err, true))
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .gap(px(12.))
                .child(left_sidebar(
                    model, profile, solo, flex, &other, sidebar_w, cx,
                ))
                .child(match_history_column(
                    model,
                    profile,
                    tier,
                    (content_w - sidebar_w - 12.0).max(320.0),
                    cx,
                )),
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
    let team_color = if seat.team == "Blue" {
        theme::blue_order()
    } else {
        theme::red_chaos()
    };
    let mut chips = Vec::new();
    if let Some(score) = &seat.score {
        chips.push(stat_chip("Level", score.level.to_string()));
        chips.push(stat_chip(
            "KDA",
            format!("{}/{}/{}", score.kills, score.deaths, score.assists),
        ));
        chips.push(stat_chip(
            "CS",
            format!(
                "{} ({}/m)",
                score.creep_score,
                format_one_decimal(score.cs_per_min)
            ),
        ));
        if let Some(gold) = score.current_gold {
            chips.push(stat_chip("Gold", format_gold(gold)));
        }
        if let Some(gpm) = score.gold_per_min {
            chips.push(stat_chip("GPM", format_one_decimal(gpm)));
        }
        if let Some(kp) = score.kill_participation {
            chips.push(stat_chip("KP", format_percent(kp)));
        }
        if let Some(vision) = score.vision_per_min {
            chips.push(stat_chip("Vision", format_one_decimal(vision)));
        }
        if score.is_dead {
            chips.push(stat_chip("Status", "Dead".into()));
        }
    }
    if let Some(rank) = &seat.rank {
        chips.push(stat_chip("Rank", rank.clone()));
    }
    if let Some(record) = &seat.champion_record {
        chips.push(stat_chip("Champion", record.clone()));
    }
    if let Some(on_role) = seat.on_role {
        chips.push(stat_chip(
            "Role fit",
            if on_role { "Main" } else { "Off-role" }.into(),
        ));
    }

    let items = seat
        .score
        .as_ref()
        .map(|score| score.items.join("  ·  "))
        .filter(|items| !items.is_empty());

    shadcn::card()
        .flex_shrink_0()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .flex_wrap()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::muted_fg())
                                .child(t("LIVE DASHBOARD")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::foreground())
                                        .child(t(seat.champion.clone())),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme::muted_fg())
                                        .child(t(seat.role.clone())),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(team_color)
                                        .child(t(seat.team)),
                                )
                                .child(shadcn::badge(
                                    format!("{} · {}", seat.queue, seat.clock),
                                    BadgeVariant::Outline,
                                ))
                                .when(seat.is_local, |row| {
                                    row.child(shadcn::badge("You", BadgeVariant::Positive))
                                })
                                .when(preview, |row| {
                                    row.child(shadcn::badge("Preview", BadgeVariant::Secondary))
                                })
                                .children(seat.tags.iter().map(|tag| {
                                    shadcn::badge(tag.clone(), BadgeVariant::Secondary)
                                })),
                        ),
                )
                .child(shadcn::button(
                    "profile-open-live",
                    "Live Game",
                    ButtonVariant::Outline,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.set_tab(AppTab::LiveGame, cx));
                    }),
                )),
        )
        .child(div().flex().flex_wrap().gap(px(8.)).children(chips))
        .when_some(items, |card, items| {
            card.child(
                div()
                    .text_xs()
                    .text_color(theme::muted_fg())
                    .child(t(items)),
            )
        })
        .into_any_element()
}

fn stat_chip(label: &str, value: String) -> AnyElement {
    div()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_xs()
                .text_color(theme::muted_fg())
                .child(t(label)),
        )
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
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
    let p = theme::palette();
    let profile_icon_path = model.icons.as_ref().and_then(|icons| icons.profile.clone());

    let avatar_widget = if let Some(path) = profile_icon_path {
        div()
            .relative()
            .w(px(64.))
            .h(px(64.))
            .flex_shrink_0()
            .child(framed_icon(
                Some(path),
                64.,
                14.,
                theme::primary(),
                theme::accent(),
                div(),
            ))
            .child(
                div()
                    .absolute()
                    .bottom(px(-6.))
                    .left(px(10.))
                    .right(px(10.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(6.))
                            .bg(theme::primary())
                            .border_1()
                            .border_color(theme::card_bg())
                            .text_size(px(10.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::primary_fg())
                            .child(t(profile.summoner_level.to_string())),
                    ),
            )
            .into_any_element()
    } else {
        shadcn::avatar(initials, profile.summoner_level)
    };

    shadcn::card()
        .flex_shrink_0()
        .px(px(16.))
        .py(px(12.))
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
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
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_xl()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::foreground())
                                        .child(t(profile.riot_id.game_name.clone())),
                                )
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme::muted_fg())
                                        .child(t(format!("#{}", profile.riot_id.tag_line))),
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
                        .child(
                            div()
                                .text_xs()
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
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(5.))
                                    .children(profile.tags.iter().map(|tag| {
                                        let variant = match tag.sentiment {
                                            TagSentiment::Positive => BadgeVariant::Positive,
                                            TagSentiment::Warning => BadgeVariant::Warning,
                                            TagSentiment::Neutral => BadgeVariant::Secondary,
                                        };
                                        shadcn::badge(tag.label.clone(), variant)
                                    })),
                            )
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(shadcn::button(
                            "refresh-profile",
                            if model.loading {
                                "Updating..."
                            } else {
                                "Update"
                            },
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
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(10.))
                        .bg(theme::with_alpha(p.muted, 0.55))
                        .border_1()
                        .border_color(theme::border())
                        .child(shadcn::theme_switcher("profile-theme", model.theme, cx)),
                ),
        )
        .into_any_element()
}

fn left_sidebar(
    model: &ProfileModel,
    profile: &PlayerProfile,
    solo: Option<&RankedEntry>,
    flex: Option<&RankedEntry>,
    other: &[&RankedEntry],
    width: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .gap(px(10.))
        .child(solo_rank_card(model, solo))
        .child(lp_trend_card(model, profile, solo))
        .child(compact_rank_card(model, "Ranked Flex", flex))
        .children(
            other
                .iter()
                .map(|rank| compact_rank_card(model, rank.queue.label(), Some(*rank))),
        )
        .child(champion_pool_card(model, &profile.champion_pool, cx))
        .into_any_element()
}

fn solo_rank_card(model: &ProfileModel, rank: Option<&RankedEntry>) -> AnyElement {
    let delta = rank.and_then(|rank| lp_delta(&model.history, rank.queue));
    let tier_key = rank.map(|r| r.tier.as_str()).unwrap_or("UNRANKED");
    let emblem_path = model.icons.as_ref().and_then(|icons| icons.rank(tier_key));
    let p = theme::palette();

    shadcn::card()
        .flex_shrink_0()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::muted_fg())
                        .child(t("Ranked Solo / Duo")),
                )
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
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(framed_icon(
                    emblem_path,
                    56.,
                    12.,
                    theme::border(),
                    theme::with_alpha(p.muted, 0.7),
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::muted_fg())
                        .child(t(tier_short(tier_key))),
                ))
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
                                    .flex()
                                    .items_baseline()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::foreground())
                                            .child(t(tier_division_label(rank))),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::primary())
                                            .child(t(format!("{} LP", rank.lp.max(0)))),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_xs()
                                    .child(
                                        div()
                                            .text_color(theme::muted_fg())
                                            .child(t(format!("{}W {}L", rank.wins, rank.losses))),
                                    )
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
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
                        .gap(px(2.))
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::foreground())
                                .child(t("Unranked")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::muted_fg())
                                .child(t("Play placements to unlock rank tracking.")),
                        )
                        .into_any_element(),
                }),
        )
        .when_some(rank.filter(|r| !is_apex_tier(&r.tier)), |card, r| {
            card.child(shadcn::progress_bar(
                (r.lp.clamp(0, 100)) as f32,
                theme::primary(),
            ))
        })
        .into_any_element()
}

fn lp_trend_card(
    model: &ProfileModel,
    profile: &PlayerProfile,
    solo: Option<&RankedEntry>,
) -> AnyElement {
    let series = charts::compute_rank_progression(
        &profile.recent_matches,
        &model.history,
        solo,
        QueueType::RankedSolo,
    );
    let has_curve = series.points.len() >= 2;
    let delta_30d = series.delta_30d;
    let delta_7d = series.delta_7d;

    let rank_icons: Vec<(usize, Option<PathBuf>)> = series
        .tier_bands
        .iter()
        .map(|&(tier_idx, tier_name, _)| {
            let path = model.icons.as_ref().and_then(|icons| icons.rank(tier_name));
            (tier_idx, path)
        })
        .collect();

    let delta_pill = |label: &'static str, delta: Option<i32>| -> AnyElement {
        let p = theme::palette();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(theme::muted_fg())
                    .child(t(label)),
            )
            .child(match delta {
                Some(lp) => {
                    let (arrow, col) = if lp >= 0 {
                        ("▲", theme::profile_win())
                    } else {
                        ("▼", theme::profile_loss())
                    };
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .bg(theme::with_alpha(p.muted, 0.85))
                        .border_1()
                        .border_color(theme::border())
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(div().text_size(px(8.)).text_color(col).child(t(arrow)))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::foreground())
                                .child(t(format!("{} LP", format_signed(lp)))),
                        )
                        .into_any_element()
                }
                None => div()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .bg(theme::with_alpha(p.muted, 0.6))
                    .text_size(px(10.))
                    .text_color(theme::muted_fg())
                    .child(t("—"))
                    .into_any_element(),
            })
            .into_any_element()
    };

    shadcn::card()
        .flex_shrink_0()
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(6.))
                .child(delta_pill("30d", delta_30d))
                .child(delta_pill("7d", delta_7d)),
        )
        .child(charts::rank_progression_chart(series, rank_icons, 132.))
        .when(!has_curve, |card| {
            card.child(
                div()
                    .text_size(px(10.))
                    .text_color(theme::muted_fg())
                    .child(t("Refresh after ranked games to plot your LP climb.")),
            )
        })
        .into_any_element()
}

fn compact_rank_card(model: &ProfileModel, title: &str, rank: Option<&RankedEntry>) -> AnyElement {
    let tier_key = rank.map(|r| r.tier.as_str()).unwrap_or("UNRANKED");
    let emblem_path = model.icons.as_ref().and_then(|icons| icons.rank(tier_key));
    let p = theme::palette();

    shadcn::card()
        .flex_shrink_0()
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(framed_icon(
            emblem_path,
            40.,
            10.,
            theme::border(),
            theme::with_alpha(p.muted, 0.7),
            div()
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::muted_fg())
                .child(t(tier_short(tier_key))),
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::muted_fg())
                        .child(t(title.to_string())),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::foreground())
                        .truncate()
                        .child(t(match rank {
                            Some(rank) => rank.display_rank(),
                            None => "Unranked".to_string(),
                        })),
                ),
        )
        .when_some(rank, |row, rank| {
            let wr = rank.win_rate();
            row.child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::winrate_color(wr))
                            .child(t(format_percent(wr))),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::muted_fg())
                            .child(t(format!("{}W {}L", rank.wins, rank.losses))),
                    ),
            )
        })
        .into_any_element()
}

fn champion_pool_card(
    model: &ProfileModel,
    pool: &[ChampionPoolEntry],
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let p = theme::palette();

    shadcn::card()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(
            div()
                .flex_shrink_0()
                .px(px(14.))
                .py(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("Champion Stats")),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::muted_fg())
                                .child(t("Click a champion to filter")),
                        ),
                )
                .when(model.champion_filter.is_some(), |hdr| {
                    hdr.child(shadcn::button(
                        "clear-champ-filter",
                        "Clear",
                        ButtonVariant::Outline,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.clear_profile_champion_filter(cx));
                        }),
                    ))
                }),
        )
        .child(shadcn::separator())
        .child(
            div()
                .id("champion-pool-scroll")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .p(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(pool.iter().take(24).enumerate().map(|(idx, entry)| {
                            pool_row(
                                idx,
                                entry,
                                model
                                    .icons
                                    .as_ref()
                                    .and_then(|icons| {
                                        icons.champ(entry.champion_id, &entry.champion_name)
                                    }),
                                model.champion_filter == Some(entry.champion_id),
                                &p,
                                cx,
                            )
                        }))
                        .when(pool.is_empty(), |this| {
                            this.p(px(6.)).child(shadcn::alert(
                                "No champion stats",
                                "Search a player with ranked or normal games to populate their pool.",
                                false,
                            ))
                        }),
                ),
        )
        .into_any_element()
}

fn pool_row(
    idx: usize,
    entry: &ChampionPoolEntry,
    champ_icon: Option<PathBuf>,
    selected: bool,
    palette: &theme::ThemePalette,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let wr = entry.win_rate();
    let kda = entry.kda();
    let champ_id = entry.champion_id;
    let initials = summoner_initials(&entry.champion_name);

    div()
        .id(("champ-pool-row", idx))
        .w_full()
        .flex_shrink_0()
        .px(px(8.))
        .py(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(if selected {
            theme::with_alpha(0xFFFFFF, 0.28)
        } else {
            theme::with_alpha(palette.border, 0.0)
        })
        .bg(if selected {
            theme::with_alpha(palette.primary, 0.14)
        } else {
            theme::with_alpha(palette.card, 0.0)
        })
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::accent()).border_color(theme::border()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.toggle_profile_champion_filter(champ_id, cx);
            });
        }))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(framed_icon(
            champ_icon,
            32.,
            8.,
            theme::border(),
            theme::secondary(),
            div()
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::BOLD)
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
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .truncate()
                        .child(t(entry.champion_name.clone())),
                )
                .child(
                    div()
                        .text_size(px(11.))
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
                .w(px(50.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(1.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::kda_color(kda))
                        .child(t(format!("{}:1", format_one_decimal(kda)))),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(format!("{:.0} CS", entry.avg_cs))),
                ),
        )
        .child(
            div()
                .w(px(44.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(1.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::winrate_color(wr))
                        .child(t(format_percent(wr))),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(format!("{}g", entry.games))),
                ),
        )
        .into_any_element()
}

fn match_history_column(
    model: &ProfileModel,
    profile: &PlayerProfile,
    tier: LayoutTier,
    avail_w: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let matches = &profile.recent_matches;
    let filtered: Vec<&MatchSummary> = matches
        .iter()
        .filter(|summary| {
            model.queue_filter.matches(summary.queue)
                && model
                    .champion_filter
                    .is_none_or(|cid| summary.champion_id == cid)
        })
        .collect();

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

    let mut tabs = shadcn::tabs_list();
    for (idx, filter) in ProfileQueueFilter::ALL.iter().copied().enumerate() {
        tabs = tabs.child(shadcn::tabs_trigger(
            ("profile-queue-tab", idx),
            filter.label(),
            filter == model.queue_filter,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_profile_queue_filter(filter, cx));
            }),
        ));
    }

    let list_inner = div()
        .w_full()
        .max_w(px(1160.))
        .p(px(6.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(
            filtered
                .iter()
                .enumerate()
                .map(|(idx, summary)| match_card(idx, summary, model, profile, tier, avail_w, cx)),
        )
        .when(filtered.is_empty(), |this| {
            this.child(shadcn::alert(
                "No matches in this filter",
                "Switch queue tabs, clear the champion filter, or click Update to load recent games.",
                false,
            ))
        });

    let mut card = shadcn::card()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .when(tier != LayoutTier::Compact, |c| c.flex_1().min_h(px(0.)))
        .when(tier == LayoutTier::Compact, |c| c.w_full().flex_shrink_0())
        .child(
            div()
                .flex_shrink_0()
                .px(px(16.))
                .py(px(12.))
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
                        .when_some(filtered_champ_name, |row, cname| {
                            row.child(shadcn::button(
                                "active-champ-chip",
                                format!("Champion: {cname} ×"),
                                ButtonVariant::Secondary,
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| {
                                        state.clear_profile_champion_filter(cx);
                                    });
                                }),
                            ))
                        }),
                )
                .child(tabs),
        )
        .when(!filtered.is_empty(), |card| {
            card.child(shadcn::separator())
                .child(recent_summary_strip(model, &filtered, tier, avail_w))
        })
        .child(shadcn::separator());

    if tier == LayoutTier::Compact {
        card = card.child(list_inner);
    } else {
        card = card.child(
            div()
                .id("match-history")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(list_inner),
        );
    }

    card.into_any_element()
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

    fn kda(&self) -> f32 {
        compute_kda_ratio(self.kills as f32, self.deaths as f32, self.assists as f32)
    }
}

struct RecentSummary {
    games: u32,
    wins: u32,
    losses: u32,
    win_rate: f32,
    avg_k: f32,
    avg_d: f32,
    avg_a: f32,
    avg_kda: f32,
    avg_kp: f32,
    avg_cs_per_min: f32,
    top_champs: Vec<RecentChampAggregate>,
}

fn summarize_recent(matches: &[&MatchSummary]) -> RecentSummary {
    let mut games = 0u32;
    let mut wins = 0u32;
    let mut kills = 0u32;
    let mut deaths = 0u32;
    let mut assists = 0u32;
    let mut kp_sum = 0.0f32;
    let mut cs_m_sum = 0.0f32;
    let mut by_champ: FxHashMap<u32, RecentChampAggregate> = FxHashMap::default();

    for m in matches.iter().copied().filter(|m| !m.is_remake) {
        games += 1;
        wins += u32::from(m.win);
        kills += m.kills;
        deaths += m.deaths;
        assists += m.assists;
        kp_sum += m.kill_participation;
        cs_m_sum += m.cs_per_min();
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
        games,
        wins,
        losses,
        win_rate,
        avg_k: kills as f32 / div_g,
        avg_d: deaths as f32 / div_g,
        avg_a: assists as f32 / div_g,
        avg_kda: compute_kda_ratio(kills as f32, deaths as f32, assists as f32),
        avg_kp: kp_sum / div_g,
        avg_cs_per_min: cs_m_sum / div_g,
        top_champs,
    }
}

fn recent_summary_strip(
    model: &ProfileModel,
    matches: &[&MatchSummary],
    tier: LayoutTier,
    avail_w: f32,
) -> AnyElement {
    let stats = summarize_recent(matches);
    let p = theme::palette();

    let show_sparkline = tier == LayoutTier::Wide || avail_w >= 620.0;
    let max_champs = if avail_w >= 760.0 {
        3
    } else if avail_w >= 540.0 {
        2
    } else {
        1
    };

    let kda_pts = charts::compute_kda_trend_points(matches);
    let sparkline_block = div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::muted_fg())
                        .child(t("KDA Trend")),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::kda_color(stats.avg_kda))
                        .child(t(format!("{:.2}", stats.avg_kda))),
                ),
        )
        .child(charts::trend_sparkline_chart(
            kda_pts,
            Some(3.0),
            theme::primary(),
            theme::with_alpha(p.primary, 0.16),
            152.,
            40.,
        ));

    div()
        .w_full()
        .flex_shrink_0()
        .px(px(16.))
        .py(px(10.))
        .bg(theme::with_alpha(p.muted, 0.45))
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(14.))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(charts::winrate_donut_chart(stats.wins, stats.losses, 56.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::winrate_color(stats.win_rate))
                                .child(t(format!("{} WR", format_percent(stats.win_rate)))),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::muted_fg())
                                .child(t(format!("Last {} games", stats.games))),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::muted_fg())
                                .child(t(format!("{}W {}L", stats.wins, stats.losses))),
                        ),
                ),
        )
        .child(div().w(px(1.)).h(px(36.)).bg(theme::border()))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::kda_color(stats.avg_kda))
                        .child(t(format!("{:.2} KDA", stats.avg_kda))),
                )
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(
                            div()
                                .text_color(theme::foreground())
                                .child(t(format!("{:.1} / ", stats.avg_k))),
                        )
                        .child(
                            div()
                                .text_color(theme::red_chaos())
                                .child(t(format!("{:.1}", stats.avg_d))),
                        )
                        .child(
                            div()
                                .text_color(theme::foreground())
                                .child(t(format!(" / {:.1}", stats.avg_a))),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .child(t(format!(
                            "KP {} · {} CS/m",
                            format_percent(stats.avg_kp),
                            format_one_decimal(stats.avg_cs_per_min)
                        ))),
                ),
        )
        .when(show_sparkline, |row| {
            row.child(div().w(px(1.)).h(px(36.)).bg(theme::border()))
                .child(sparkline_block)
        })
        .when(!stats.top_champs.is_empty(), |row| {
            row.child(div().w(px(1.)).h(px(36.)).bg(theme::border()))
                .child(div().flex().items_center().gap(px(12.)).children(
                    stats.top_champs.into_iter().take(max_champs).map(|agg| {
                        let wr = agg.win_rate();
                        let kda = agg.kda();
                        let losses = agg.games.saturating_sub(agg.wins);
                        let icon = model
                            .icons
                            .as_ref()
                            .and_then(|icons| icons.champ(agg.champion_id, &agg.champion_name));
                        let initials = summoner_initials(&agg.champion_name);
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(framed_icon(
                                icon,
                                34.,
                                8.,
                                theme::border(),
                                theme::secondary(),
                                div()
                                    .text_size(px(10.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::muted_fg())
                                    .child(t(initials)),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .gap(px(3.))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_color(theme::winrate_color(wr))
                                                    .child(t(format_percent(wr))),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(theme::muted_fg())
                                                    .child(t(format!("({}W {losses}L)", agg.wins))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(theme::kda_color(kda))
                                            .child(t(format!("{kda:.2} KDA"))),
                                    ),
                            )
                    }),
                ))
        })
        .into_any_element()
}

fn match_card(
    match_idx: usize,
    summary: &MatchSummary,
    model: &ProfileModel,
    profile: &PlayerProfile,
    tier: LayoutTier,
    avail_w: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let p = theme::palette();
    let ratio = compute_kda_ratio(
        summary.kills as f32,
        summary.deaths as f32,
        summary.assists as f32,
    );
    let (stripe, stripe_hex, outcome, tint, border_col) = if summary.is_remake {
        (
            theme::amber_warn(),
            p.warning,
            "REMAKE",
            theme::with_alpha(p.warning, 0.08),
            theme::with_alpha(p.warning, 0.35),
        )
    } else if summary.win {
        let win_hex = theme::profile_win_hex();
        (
            theme::profile_win(),
            win_hex,
            "WIN",
            theme::with_alpha(win_hex, 0.08),
            theme::with_alpha(win_hex, 0.35),
        )
    } else {
        let loss_hex = theme::profile_loss_hex();
        (
            theme::profile_loss(),
            loss_hex,
            "LOSS",
            theme::with_alpha(loss_hex, 0.08),
            theme::with_alpha(loss_hex, 0.35),
        )
    };

    let expanded = model.expanded_match_id.as_deref() == Some(summary.match_id.as_str());
    let match_id_for_toggle = summary.match_id.clone();

    let single_row_roster = match tier {
        LayoutTier::Wide => true,
        LayoutTier::Medium => avail_w >= 650.0,
        LayoutTier::Compact => false,
    };
    let (meta_w, champ_zone_w, champ_sz, sub_sz, kda_w, items_w, item_sz, roster_w) = match tier {
        LayoutTier::Wide => (86.0, 92.0, 44.0, 20.0, 96.0, 102.0, 23.0, 218.0),
        LayoutTier::Medium => (78.0, 86.0, 40.0, 18.0, 88.0, 94.0, 21.0, 188.0),
        LayoutTier::Compact => (78.0, 86.0, 40.0, 18.0, 88.0, 94.0, 21.0, 188.0),
    };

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
                .my(px(2.))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_sm()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(col)
                .child(div().text_size(px(10.)).child(t(arrow)))
                .child(t(format!("{} LP", lp.abs())))
                .into_any_element(),
        )
    } else if is_ranked_queue && !summary.is_remake {
        Some(
            div()
                .my(px(2.))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::muted_fg())
                .child(t("? LP"))
                .into_any_element(),
        )
    } else {
        None
    };

    let zone_meta = div()
        .w(px(meta_w))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::foreground())
                .truncate()
                .child(t(summary.queue.label())),
        )
        .when(!rel_time.is_empty(), |col| {
            col.child(
                div()
                    .text_size(px(10.))
                    .text_color(theme::muted_fg())
                    .child(t(rel_time)),
            )
        })
        .when_some(lp_line, |col, lp_el| col.child(lp_el))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(stripe)
                        .child(t(outcome)),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme::muted_fg())
                        .child(t(format_duration(summary.duration_secs))),
                ),
        );

    let champ_avatar = div()
        .relative()
        .w(px(champ_sz))
        .h(px(champ_sz))
        .flex_shrink_0()
        .child(framed_icon(
            champ_icon,
            champ_sz,
            10.,
            theme::border(),
            theme::secondary(),
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::muted_fg())
                .child(t(summoner_initials(&summary.champion_name))),
        ))
        .when(summary.level > 0, |box_el| {
            box_el.child(
                div()
                    .absolute()
                    .bottom(px(-2.))
                    .left(px(-2.))
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(6.))
                    .bg(theme::card_bg())
                    .border_1()
                    .border_color(theme::border())
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::foreground())
                    .child(t(summary.level.to_string())),
            )
        });

    let spells_col =
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .children(summary.summoner_spells.into_iter().map(|spell_id| {
                let icon = model.icons.as_ref().and_then(|icons| icons.spell(spell_id));
                framed_icon(
                    icon,
                    sub_sz,
                    5.,
                    theme::border(),
                    theme::secondary(),
                    div()
                        .text_size(px(9.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::muted_fg())
                        .child(t(if spell_id > 0 {
                            summoner_spell_short(spell_id)
                        } else {
                            "-"
                        })),
                )
            }));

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
    let runes_col = div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(framed_icon(
            model
                .icons
                .as_ref()
                .and_then(|icons| icons.rune(summary.keystone_id)),
            sub_sz,
            999.,
            theme::border(),
            theme::muted_bg(),
            div()
                .text_size(px(9.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::muted_fg())
                .child(t(keystone_fallback)),
        ))
        .child(framed_icon(
            model
                .icons
                .as_ref()
                .and_then(|icons| icons.rune(summary.sub_style_id)),
            sub_sz,
            999.,
            theme::border(),
            theme::muted_bg(),
            div()
                .text_size(px(9.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::muted_fg())
                .child(t(sub_fallback)),
        ));

    let zone_champ = div()
        .w(px(champ_zone_w))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(3.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(champ_avatar)
                .child(spells_col)
                .child(runes_col),
        )
        .when_some(multikill, |col, label| {
            col.child(
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(6.))
                    .bg(theme::with_alpha(p.warning, 0.18))
                    .border_1()
                    .border_color(theme::with_alpha(p.warning, 0.45))
                    .text_size(px(9.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::amber_warn())
                    .child(t(label)),
            )
        });

    let secondary_stat = if summary.queue.is_aram() && summary.vision_score == 0 {
        format!("{} KP", format_percent(summary.kill_participation))
    } else {
        format!("{} vision", summary.vision_score)
    };

    let zone_kda = div()
        .w(px(kda_w))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .flex()
                .items_baseline()
                .text_sm()
                .font_weight(gpui::FontWeight::BOLD)
                .child(
                    div()
                        .text_color(theme::foreground())
                        .child(t(format!("{} / ", summary.kills))),
                )
                .child(
                    div()
                        .text_color(theme::red_chaos())
                        .child(t(summary.deaths.to_string())),
                )
                .child(
                    div()
                        .text_color(theme::foreground())
                        .child(t(format!(" / {}", summary.assists))),
                ),
        )
        .child(
            div()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::kda_color(ratio))
                .child(t(format!(
                    "{} KDA",
                    format_kda(summary.kills, summary.deaths, summary.assists)
                ))),
        )
        .child(
            div()
                .text_size(px(10.))
                .text_color(theme::muted_fg())
                .child(t(format!(
                    "{} CS ({})",
                    summary.cs + summary.jungle_cs,
                    format_one_decimal(summary.cs_per_min())
                ))),
        )
        .child(
            div()
                .text_size(px(10.))
                .text_color(theme::muted_fg())
                .child(t(secondary_stat)),
        );

    let item_slot = |slot_idx: usize| -> AnyElement {
        let item_id = summary.items.get(slot_idx).copied().unwrap_or(0);
        if item_id > 0 {
            framed_icon(
                model.icons.as_ref().and_then(|icons| icons.item(item_id)),
                item_sz,
                6.,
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
                .rounded(px(6.))
                .bg(theme::with_alpha(p.muted, 0.72))
                .border_1()
                .border_color(theme::with_alpha(p.border, 0.65))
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
            item_sz,
            999.,
            theme::with_alpha(p.primary, 0.6),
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
            .rounded(px(999.))
            .bg(theme::with_alpha(p.muted, 0.55))
            .border_1()
            .border_color(theme::with_alpha(p.border, 0.6))
            .flex_shrink_0()
            .into_any_element()
    };

    let empty_grid_corner = div()
        .w(px(item_sz))
        .h(px(item_sz))
        .rounded(px(6.))
        .bg(theme::with_alpha(p.muted, 0.4))
        .border_1()
        .border_color(theme::with_alpha(p.border, 0.45))
        .flex_shrink_0();

    // U.GG 4x2 item grid: items 0..2 + trinket on top row, items 3..5 + corner slot on bottom row.
    let zone_items = div()
        .w(px(items_w))
        .flex_shrink_0()
        .flex()
        .flex_col()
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
                .child(empty_grid_corner),
        );

    let zone_participants = participants_grid(
        match_idx,
        summary,
        model,
        profile,
        if single_row_roster {
            Some(roster_w)
        } else {
            None
        },
        cx,
    );

    let mut content_col = div()
        .flex_1()
        .min_w(px(0.))
        .px(px(9.))
        .py(px(5.))
        .flex()
        .flex_col()
        .gap(px(4.));

    let mut top_zones = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .child(zone_meta)
        .child(zone_champ)
        .child(zone_kda)
        .child(zone_items)
        .when_some(summary.carry_score, |row, score| {
            row.child(charts::score_ring_badge(score, summary.win))
        });

    if single_row_roster {
        top_zones = top_zones.child(zone_participants);
        content_col = content_col.child(top_zones);
    } else {
        content_col = content_col.child(top_zones).child(zone_participants);
    }

    let top_row = div()
        .id(("match-card", match_idx))
        .w_full()
        .min_h(px(74.))
        .flex()
        .items_stretch()
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::with_alpha(p.accent, 0.32)))
        .on_click(cx.listener(move |this, _, _, cx| {
            let id = match_id_for_toggle.clone();
            this.state
                .update(cx, |state, cx| state.toggle_expanded_match(id, cx));
        }))
        .child(div().w(px(4.)).bg(stripe).flex_shrink_0())
        .child(content_col)
        .child(
            div()
                .w(px(22.))
                .flex_shrink_0()
                .bg(theme::with_alpha(stripe_hex, 0.18))
                .border_l_1()
                .border_color(border_col)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.))
                .text_color(stripe)
                .child(t(if expanded { "▲" } else { "▼" })),
        );

    div()
        .w_full()
        .flex_shrink_0()
        .rounded(px(10.))
        .bg(tint)
        .border_1()
        .border_color(border_col)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(top_row)
        .when(expanded, |card| {
            card.child(shadcn::separator()).child(expanded_match_panel(
                match_idx, summary, model, profile, tier, cx,
            ))
        })
        .into_any_element()
}

fn participants_grid(
    match_idx: usize,
    summary: &MatchSummary,
    model: &ProfileModel,
    profile: &PlayerProfile,
    fixed_width: Option<f32>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    if summary.participants.is_empty() {
        return div()
            .when_some(fixed_width, |d, w| d.w(px(w)).flex_shrink_0())
            .when(fixed_width.is_none(), |d| d.w_full())
            .text_size(px(11.))
            .text_color(theme::muted_fg())
            .child(t("Roster unavailable"))
            .into_any_element();
    }

    let mut team_blue: Vec<&MatchParticipant> = summary
        .participants
        .iter()
        .filter(|part| part.team_id == 100)
        .collect();
    let mut team_red: Vec<&MatchParticipant> = summary
        .participants
        .iter()
        .filter(|part| part.team_id == 200)
        .collect();

    if team_blue.is_empty() && team_red.is_empty() {
        let mid = summary.participants.len().div_ceil(2);
        for (i, part) in summary.participants.iter().enumerate() {
            if i < mid {
                team_blue.push(part);
            } else {
                team_red.push(part);
            }
        }
    }

    team_blue.sort_by_key(|part| role_sort_key(part.role));
    team_red.sort_by_key(|part| role_sort_key(part.role));

    let mut row_counter = 0usize;
    let mut render_team = |team: Vec<&MatchParticipant>, counter: &mut usize| -> AnyElement {
        let mut rows = Vec::with_capacity(team.len());
        for part in team {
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
        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .children(rows)
            .into_any_element()
    };

    let blue_col = render_team(team_blue, &mut row_counter);
    let red_col = render_team(team_red, &mut row_counter);

    div()
        .when_some(fixed_width, |d, w| d.w(px(w)).flex_shrink_0())
        .when(fixed_width.is_none(), |d| d.w_full())
        .flex()
        .items_start()
        .gap(px(6.))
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
        15.,
        if is_self { 999. } else { 3. },
        if is_self {
            theme::primary()
        } else {
            theme::border()
        },
        theme::secondary(),
        div()
            .text_size(px(7.))
            .font_weight(gpui::FontWeight::BOLD)
            .text_color(theme::muted_fg())
            .child(t(initials)),
    );

    let name_el = div()
        .flex_1()
        .min_w(px(0.))
        .truncate()
        .text_size(px(10.))
        .font_weight(if is_self {
            gpui::FontWeight::BOLD
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(if is_self {
            theme::foreground()
        } else {
            theme::muted_fg()
        })
        .child(t(display));

    let base = div()
        .h(px(15.))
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
    let p = theme::palette();

    let mut tabs = shadcn::tabs_list();
    for (idx, tab) in ExpandedMatchTab::ALL.iter().copied().enumerate() {
        tabs = tabs.child(shadcn::tabs_trigger(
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
            .gap(px(10.))
            .child(shadcn::alert(
                "Loading full match breakdown...",
                "Fetching 10-player scoreboard, damage, gold, carry scores, and team objectives...",
                false,
            ))
            .child(expanded_quick_stats(summary, model))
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
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when_some(model.match_detail_error.clone(), |col, err| {
                col.child(shadcn::alert("Detailed scoreboard unavailable", err, true))
            })
            .child(expanded_quick_stats(summary, model))
            .into_any_element()
    };

    div()
        .px(px(12.))
        .py(px(10.))
        .bg(theme::with_alpha(p.card, 0.88))
        .flex()
        .flex_col()
        .gap(px(10.))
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
                        .child(shadcn::badge(
                            format!("{} · {}", summary.champion_name, summary.role.short_label()),
                            BadgeVariant::Outline,
                        ))
                        .child(shadcn::badge(
                            format!("KP {}", format_percent(summary.kill_participation)),
                            BadgeVariant::Secondary,
                        ))
                        .when_some(summary.carry_score, |row, score| {
                            row.child(shadcn::badge(
                                format!("Carry {score}"),
                                if score >= 85 {
                                    BadgeVariant::Default
                                } else {
                                    BadgeVariant::Secondary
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

fn lp_delta(history: &[LpSnapshot], queue: QueueType) -> Option<i32> {
    let rows: Vec<&LpSnapshot> = history
        .iter()
        .filter(|row| row.queue_id == queue.queue_id())
        .collect();
    let (curr, prev) = rows.first().zip(rows.get(1))?;
    let won = curr.wins > prev.wins;
    Some(compute_lp_delta(prev, curr, won))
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
