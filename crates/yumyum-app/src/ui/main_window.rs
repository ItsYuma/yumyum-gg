use std::path::PathBuf;

use gpui::{
    AnyElement, Context, CursorStyle, Entity, FocusHandle, FontWeight, IntoElement, MouseButton,
    ObjectFit, Render, Subscription, Window, WindowControlArea, div, img, prelude::*, px,
};
use rustc_hash::FxHashMap;
use yumyum_core::{GameId, GameflowPhase, RiotId, Role};

use crate::icons::{IconKey, resolve_champion_key};
use crate::state::{AppState, AppTab};
use crate::theme;
use crate::ui::builds_view::{builds_view, initials};
use crate::ui::draft_view::draft_view;
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::live_view::live_view;
use crate::ui::post_game_view::post_game_view;
use crate::ui::profile_view::{ProfileComputedCache, profile_view};
use crate::ui::role_icon::{RoleIconSize, RoleTone, role_icon, role_icon_path};
use crate::ui::settings_view::settings_view;
use crate::ui::shadcn::{self, ButtonVariant};
use crate::ui::text_input::{TextInput, TextInputNavKey};
use crate::ui::{brand_icon, t};
use crate::update;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OmniItem {
    Champion {
        champion_id: u32,
        name: String,
        role: Role,
    },
    RecentSummoner(RiotId),
    SearchSummoner {
        query: String,
        region: String,
    },
}

fn fuzzy_champion_rank(name_lower: &str, query_lower: &str) -> Option<u8> {
    if name_lower.starts_with(query_lower) {
        return Some(0);
    }
    if name_lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|word| !word.is_empty() && word.starts_with(query_lower))
    {
        return Some(1);
    }
    if name_lower.contains(query_lower) {
        return Some(2);
    }
    // Normalized alphanumeric prefix/substring (e.g. "kaisa" -> "Kai'Sa", "ksante" -> "K'Sante")
    let clean_name: String = name_lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    let clean_query: String = query_lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if !clean_query.is_empty() && clean_name.starts_with(&clean_query) {
        return Some(0);
    }
    if !clean_query.is_empty() && clean_name.contains(&clean_query) {
        return Some(2);
    }
    // Subsequence fuzzy match (e.g. "mf" -> "Miss Fortune", "tf" -> "Twisted Fate")
    if !clean_query.is_empty() {
        let mut chars = clean_query.chars().peekable();
        for ch in clean_name.chars() {
            if chars.peek() == Some(&ch) {
                chars.next();
            }
        }
        if chars.peek().is_none() {
            return Some(3);
        }
    }
    None
}

/// Builds the unified Champion + Summoner autocomplete list for the top-bar omni-search.
pub(crate) fn build_omni_items(
    raw_query: &str,
    region: &str,
    champions: &[(u32, String, Role)],
    recent: &[RiotId],
) -> Vec<OmniItem> {
    let query = raw_query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let query_lower = query.to_ascii_lowercase();
    let has_hash = query.contains('#');
    let mut items = Vec::new();

    if has_hash {
        items.push(OmniItem::SearchSummoner {
            query: query.to_string(),
            region: region.to_string(),
        });
        for riot in recent {
            let full = format!("{}#{}", riot.game_name, riot.tag_line).to_ascii_lowercase();
            if full.contains(&query_lower) {
                items.push(OmniItem::RecentSummoner(riot.clone()));
            }
        }
        return items;
    }

    let mut matched_champs: Vec<(u8, usize, u32, String, Role)> = champions
        .iter()
        .filter_map(|(id, name, role)| {
            let rank = fuzzy_champion_rank(&name.to_ascii_lowercase(), &query_lower)?;
            Some((rank, name.len(), *id, name.clone(), *role))
        })
        .collect();
    matched_champs.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.3.cmp(&b.3))
    });
    for (_, _, champion_id, name, role) in matched_champs.into_iter().take(5) {
        items.push(OmniItem::Champion {
            champion_id,
            name,
            role,
        });
    }

    for riot in recent {
        let name_lower = riot.game_name.to_ascii_lowercase();
        let full = format!("{}#{}", riot.game_name, riot.tag_line).to_ascii_lowercase();
        if name_lower.contains(&query_lower) || full.contains(&query_lower) {
            items.push(OmniItem::RecentSummoner(riot.clone()));
        }
    }

    items.push(OmniItem::SearchSummoner {
        query: query.to_string(),
        region: region.to_string(),
    });

    items
}

fn step_live_lane(current: Option<Role>, delta: i32) -> Role {
    let lanes = Role::LANES;
    let Some(index) = current.and_then(|role| lanes.iter().position(|lane| *lane == role)) else {
        return if delta < 0 { Role::Support } else { Role::Top };
    };
    let last = lanes.len() as i32 - 1;
    let next = (index as i32 + delta).clamp(0, last) as usize;
    lanes[next]
}

fn chord_from_keystroke(stroke: &gpui::Keystroke) -> Option<yumyum_core::HotkeyChord> {
    let token = stroke
        .key_char
        .clone()
        .unwrap_or_else(|| stroke.key.clone());
    let mut chars = token.chars();
    let key = chars.next()?;
    if chars.next().is_some() || !key.is_ascii_alphanumeric() {
        return None;
    }
    let ctrl = stroke.modifiers.control || stroke.modifiers.platform;
    if !ctrl && !stroke.modifiers.shift && !stroke.modifiers.alt {
        return None;
    }
    Some(yumyum_core::HotkeyChord {
        ctrl,
        shift: stroke.modifiers.shift,
        alt: stroke.modifiers.alt,
        key,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum OmniSearchState {
    #[default]
    Closed,
    Open {
        selected: usize,
    },
}

impl OmniSearchState {
    fn on_query_changed(&mut self, query: &str) {
        if query.trim().is_empty() {
            *self = Self::Closed;
        } else {
            *self = Self::Open { selected: 0 };
        }
    }

    fn close(&mut self) -> bool {
        if matches!(self, Self::Closed) {
            return false;
        }
        *self = Self::Closed;
        true
    }

    fn on_nav(&mut self, nav: TextInputNavKey, item_count: usize) -> bool {
        let before = *self;
        match nav {
            TextInputNavKey::Escape => {
                self.close();
            }
            TextInputNavKey::Down if item_count > 0 => match self {
                Self::Closed => *self = Self::Open { selected: 0 },
                Self::Open { selected } => *selected = selected.wrapping_add(1) % item_count,
            },
            TextInputNavKey::Up if item_count > 0 => match self {
                Self::Closed => {
                    *self = Self::Open {
                        selected: item_count - 1,
                    };
                }
                Self::Open { selected } => {
                    *selected = selected.wrapping_add(item_count - 1) % item_count;
                }
            },
            TextInputNavKey::Down | TextInputNavKey::Up => {}
        }
        *self != before
    }

    fn selected_index(&self) -> Option<usize> {
        match self {
            Self::Closed => None,
            Self::Open { selected } => Some(*selected),
        }
    }
}

pub struct MainWindowView {
    pub state: Entity<AppState>,
    pub search_input: Entity<TextInput>,
    pub api_key_input: Entity<TextInput>,
    pub yumyum_api_url_input: Entity<TextInput>,
    pub analytics_url_input: Entity<TextInput>,
    pub champion_input: Entity<TextInput>,
    pub opponent_input: Entity<TextInput>,
    pub draft_search_input: Entity<TextInput>,
    pub matrix_url_input: Entity<TextInput>,
    pub draft_show_all: bool,
    pub last_draft_question: yumyum_core::DraftQuestion,
    pub profile_visible_matches: usize,
    pub profile_show_all_pool: bool,
    pub profile_cache: Option<ProfileComputedCache>,
    pub profile_lp_timeframe: Option<crate::ui::charts::LpTimeframe>,
    pub profile_lp_hover_idx: Option<usize>,
    pub live_drag_lane: Option<Role>,
    pub live_drag_hover: Option<Role>,
    pub live_drag_active: bool,
    pub live_drag_origin: (f32, f32),
    pub live_drag_cursor: (f32, f32),
    pub live_focused_lane: Option<Role>,
    pub live_menu_lane: Option<Role>,
    pub live_menu_swap: bool,
    pub live_hotkey_capture: bool,
    live_keys_armed: bool,
    pub focus: FocusHandle,
    omni: OmniSearchState,
    active_image_cache_tab: AppTab,
    image_cache: Entity<gpui::RetainAllImageCache>,
    #[allow(dead_code)]
    input_sync: Option<Subscription>,
}

impl MainWindowView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let (search_text, api_key, yumyum_api_url, analytics_url, champion, opponent, matrix_url) = {
            let app = state.read(cx);
            (
                app.search_text.clone(),
                app.api_key_draft.clone(),
                app.yumyum_api_url_draft.clone(),
                app.analytics_base_url_draft.clone(),
                app.manual_champion_query.clone(),
                app.manual_opponent_query.clone(),
                app.config.draft_matrix_url.clone(),
            )
        };
        let search_state = state.downgrade();
        let view_for_change = cx.weak_entity();
        let view_for_submit = cx.weak_entity();
        let view_for_nav = cx.weak_entity();
        let search_input = cx.new(move |cx| {
            TextInput::new(
                "search-riot-id",
                "Search champion or Name#TAG",
                false,
                search_text,
                cx,
            )
            .borderless()
            .on_change(move |text, cx| {
                search_state
                    .update(cx, |state, _| state.set_search_text(text))
                    .ok();
                view_for_change
                    .update(cx, |view, cx| {
                        view.omni.on_query_changed(text);
                        cx.notify();
                    })
                    .ok();
            })
            .on_key_nav(move |nav, _window, cx| {
                view_for_nav
                    .update(cx, |view, cx| {
                        view.handle_omni_nav(nav, cx);
                    })
                    .ok();
            })
            .on_submit(move |text, _window, cx| {
                let text = text.to_string();
                view_for_submit
                    .update(cx, |view, cx| {
                        view.handle_omni_submit(&text, cx);
                    })
                    .ok();
            })
        });
        let key_state = state.downgrade();
        let api_key_input = cx.new(move |cx| {
            TextInput::new("riot-api-key", "RGAPI-...", true, api_key, cx).on_change(
                move |text, cx| {
                    key_state
                        .update(cx, |state, _| state.set_api_key_draft(text))
                        .ok();
                },
            )
        });
        let yumyum_state = state.downgrade();
        let yumyum_api_url_input = cx.new(move |cx| {
            TextInput::new(
                "yumyum-api-url",
                "http://127.0.0.1:8080",
                false,
                yumyum_api_url,
                cx,
            )
            .on_change(move |text, cx| {
                yumyum_state
                    .update(cx, |state, _| state.set_yumyum_api_url_draft(text))
                    .ok();
            })
        });
        let analytics_state = state.downgrade();
        let analytics_url_input = cx.new(move |cx| {
            TextInput::new(
                "analytics-cdn-url",
                "https://cdn.example/analytics",
                false,
                analytics_url,
                cx,
            )
            .on_change(move |text, cx| {
                analytics_state
                    .update(cx, |state, _| state.set_analytics_base_url_draft(text))
                    .ok();
            })
        });
        let champ_state = state.downgrade();
        let champion_input = cx.new(move |cx| {
            TextInput::new("build-champion", "Search champion…", false, champion, cx)
                .borderless()
                .on_change(move |text, cx| {
                    champ_state
                        .update(cx, |state, cx| state.set_champion_query(text, cx))
                        .ok();
                })
        });
        let opp_state = state.downgrade();
        let opponent_input = cx.new(move |cx| {
            TextInput::new("build-opponent", "Opponent", false, opponent, cx).on_change(
                move |text, cx| {
                    opp_state
                        .update(cx, |state, cx| state.set_opponent_query(text, cx))
                        .ok();
                },
            )
        });
        let matrix_state = state.downgrade();
        let matrix_url_input = cx.new(move |cx| {
            TextInput::new(
                "draft-matrix-url",
                "https://github.com/.../draft-matrix-latest.json.gz",
                false,
                matrix_url,
                cx,
            )
            .on_submit(move |text, _window, cx| {
                let text = text.to_string();
                matrix_state
                    .update(cx, |state, cx| state.set_draft_matrix_url(text, cx))
                    .ok();
            })
        });
        let draft_state = state.downgrade();
        let draft_search_input = cx.new(move |cx| {
            TextInput::new("draft-search", "Search champion…", false, String::new(), cx)
                .borderless()
                .on_change(move |text, cx| {
                    draft_state
                        .update(cx, |state, cx| state.set_draft_search(text, cx))
                        .ok();
                })
        });
        let initial_tab = state.read(cx).active_tab;
        let image_cache = gpui::RetainAllImageCache::new(cx);
        let mut view = Self {
            state,
            search_input,
            api_key_input,
            yumyum_api_url_input,
            analytics_url_input,
            champion_input,
            opponent_input,
            draft_search_input,
            matrix_url_input,
            draft_show_all: false,
            last_draft_question: yumyum_core::DraftQuestion::Pick,
            profile_visible_matches: 20,
            profile_show_all_pool: false,
            profile_cache: None,
            profile_lp_timeframe: None,
            profile_lp_hover_idx: None,
            live_drag_lane: None,
            live_drag_hover: None,
            live_drag_active: false,
            live_drag_origin: (0.0, 0.0),
            live_drag_cursor: (0.0, 0.0),
            live_focused_lane: None,
            live_menu_lane: None,
            live_menu_swap: false,
            live_hotkey_capture: false,
            live_keys_armed: false,
            focus: cx.focus_handle(),
            omni: OmniSearchState::Closed,
            active_image_cache_tab: initial_tab,
            image_cache,
            input_sync: None,
        };
        view.install_sync(cx);
        view
    }

    fn on_app_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if self.live_hotkey_capture {
            if key == "escape" {
                self.live_hotkey_capture = false;
                cx.notify();
                return;
            }
            if let Some(chord) = chord_from_keystroke(&event.keystroke) {
                self.live_hotkey_capture = false;
                self.state
                    .update(cx, |state, cx| state.set_live_hotkey(chord, cx));
            }
            return;
        }
        let on_live = self.state.read(cx).active_tab == AppTab::LiveGame;
        if !on_live || self.live_text_focused(window, cx) {
            return;
        }
        let mods = event.keystroke.modifiers;
        if key == "escape" {
            self.live_menu_lane = None;
            self.live_focused_lane = None;
            self.live_drag_lane = None;
            self.live_drag_hover = None;
            self.live_drag_active = false;
            self.state
                .update(cx, |state, cx| state.clear_live_drawer(cx));
            cx.notify();
            return;
        }
        if mods.alt && (key == "up" || key == "down") {
            let lane = self
                .live_focused_lane
                .or(self.live_menu_lane)
                .or_else(|| self.state.read(cx).live_board.open_lane);
            if let Some(lane) = lane {
                let delta = if key == "up" { -1 } else { 1 };
                self.state
                    .update(cx, |state, cx| state.nudge_live_lane(lane, delta, cx));
                self.live_focused_lane = Some(step_live_lane(Some(lane), delta));
                cx.notify();
            }
            return;
        }
        if !mods.alt && !mods.control && !mods.platform && (key == "up" || key == "down") {
            let delta = if key == "up" { -1 } else { 1 };
            self.live_focused_lane = Some(step_live_lane(self.live_focused_lane, delta));
            cx.notify();
            return;
        }
        if key == "contextmenu" || key == "menu" || (key == "f10" && mods.shift) {
            if let Some(lane) = self.live_focused_lane.or(self.live_menu_lane) {
                self.live_menu_lane = Some(lane);
                self.live_menu_swap = false;
                cx.notify();
            }
            return;
        }
        if key == "enter"
            && let Some(lane) = self.live_focused_lane
        {
            self.state
                .update(cx, |state, cx| state.toggle_live_drawer(lane, cx));
        }
    }

    fn live_text_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.search_input.read(cx).is_focused(window)
            || self.champion_input.read(cx).is_focused(window)
            || self.opponent_input.read(cx).is_focused(window)
            || self.draft_search_input.read(cx).is_focused(window)
    }

    fn install_sync(&mut self, cx: &mut Context<Self>) {
        self.input_sync = Some(cx.observe(&self.state, |this, _, cx| {
            let (search_text, champion, opponent, draft_search) = {
                let state = this.state.read(cx);
                (
                    state.search_text.clone(),
                    state.manual_champion_query.clone(),
                    state.manual_opponent_query.clone(),
                    state.draft_search.clone(),
                )
            };
            this.search_input.update(cx, |input, cx| {
                if input.content() != search_text {
                    input.set_text_silent(search_text, cx);
                }
            });
            this.champion_input.update(cx, |input, cx| {
                if input.content() != champion {
                    input.set_text_silent(champion, cx);
                }
            });
            this.opponent_input.update(cx, |input, cx| {
                if input.content() != opponent {
                    input.set_text_silent(opponent, cx);
                }
            });
            this.draft_search_input.update(cx, |input, cx| {
                if input.content() != draft_search {
                    input.set_text_silent(draft_search, cx);
                }
            });
        }));
    }

    fn current_omni_items(&self, cx: &gpui::App) -> Vec<OmniItem> {
        let state = self.state.read(cx);
        let query = state.search_text.as_str();
        if query.trim().is_empty() {
            return Vec::new();
        }
        let region = state.search_region.short_label();
        let champions = champion_index_with_roles(state);
        build_omni_items(query, region, &champions, &state.recent_searches)
    }

    fn handle_omni_nav(&mut self, nav: TextInputNavKey, cx: &mut Context<Self>) {
        let item_count = match nav {
            TextInputNavKey::Escape => 0,
            TextInputNavKey::Down | TextInputNavKey::Up => self.current_omni_items(cx).len(),
        };
        if self.omni.on_nav(nav, item_count) {
            cx.notify();
        }
    }

    fn handle_omni_submit(&mut self, raw_text: &str, cx: &mut Context<Self>) {
        let items = self.current_omni_items(cx);
        if let Some(index) = self.omni.selected_index()
            && let Some(item) = items.get(index).or_else(|| items.first())
        {
            self.activate_omni_item(item.clone(), cx);
            return;
        }
        let query = raw_text.trim().to_string();
        self.omni.close();
        if !query.is_empty() {
            self.state.update(cx, |state, cx| {
                state.set_search_text(&query);
                state.set_tab(AppTab::Profile, cx);
                state.search_profile(cx);
            });
        }
        cx.notify();
    }

    fn activate_omni_item(&mut self, item: OmniItem, cx: &mut Context<Self>) {
        self.omni.close();
        match item {
            OmniItem::Champion {
                champion_id, role, ..
            } => {
                self.state.update(cx, |state, cx| {
                    state.set_tab(AppTab::Builds, cx);
                    state.open_champion_detail(champion_id, role, cx);
                });
            }
            OmniItem::RecentSummoner(riot) => {
                self.state.update(cx, |state, cx| {
                    state.open_recent(riot, cx);
                });
            }
            OmniItem::SearchSummoner { query, .. } => {
                self.state.update(cx, |state, cx| {
                    state.set_search_text(&query);
                    state.set_tab(AppTab::Profile, cx);
                    state.search_profile(cx);
                });
            }
        }
        cx.notify();
    }
}

fn champion_index_with_roles(state: &AppState) -> Vec<(u32, String, Role)> {
    let mut best_role: FxHashMap<u32, (Role, u32)> = FxHashMap::default();
    if let Some(table) = state.tier_list.data().or(state.draft_meta.data()) {
        for row in &table.lanes {
            if !Role::LANES.contains(&row.role) {
                continue;
            }
            let entry = best_role.entry(row.champion_id).or_insert((row.role, 0));
            if row.play > entry.1 {
                *entry = (row.role, row.play);
            }
        }
    }
    let catalog = state
        .champ_catalog
        .read()
        .unwrap_or_else(|err| err.into_inner());
    catalog
        .by_id
        .values()
        .map(|info| {
            let role = best_role
                .get(&info.id)
                .map(|(role, _)| *role)
                .unwrap_or(Role::Mid);
            (info.id, info.name.clone(), role)
        })
        .collect()
}

impl Render for MainWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = {
            let state = self.state.read(cx);
            TopSnapshot {
                game: state.active_game,
                tab: state.active_tab,
                region: state.search_region.short_label().to_string(),
                connected: state.lcu.is_connected(),
                phase: state.gameflow_phase,
                patch: if state.ddragon_patch.is_empty() {
                    "syncing".into()
                } else {
                    state.ddragon_patch.clone()
                },
                preview: state.live.preview_overlay(),
                lp_delta: state.last_lp_delta,
                loading: state.profile.is_loading(),
                update_ready: update::phase_update_ready(state.update.phase()),
                in_champ_select: state.gameflow_phase == GameflowPhase::ChampSelect,
                in_live_game: state.gameflow_phase.is_in_game()
                    || (state.live_board.roster.is_some()
                        && matches!(
                            state.live_board.screen,
                            yumyum_core::LiveScreen::Loading
                                | yumyum_core::LiveScreen::Loaded
                                | yumyum_core::LiveScreen::Partial
                        )),
                post_game_ready: state.post_game_unseen(),
                recent: state.recent_searches.clone(),
            }
        };

        if snapshot.tab != self.active_image_cache_tab {
            let leaving_heavy = matches!(
                self.active_image_cache_tab,
                AppTab::Profile | AppTab::Draft | AppTab::PostGame
            );
            self.active_image_cache_tab = snapshot.tab;
            if leaving_heavy {
                self.image_cache = gpui::RetainAllImageCache::new(cx);
            }
        }

        let omni_snapshot = self.omni.selected_index().and_then(|selected| {
            let state = self.state.read(cx);
            let query = state.search_text.trim().to_string();
            if query.is_empty() {
                return None;
            }
            let champions = champion_index_with_roles(state);
            let items = build_omni_items(
                &query,
                state.search_region.short_label(),
                &champions,
                &state.recent_searches,
            );
            if items.is_empty() {
                return None;
            }
            let catalog = state
                .champ_catalog
                .read()
                .unwrap_or_else(|err| err.into_inner());
            let icons: Vec<Option<PathBuf>> = items
                .iter()
                .map(|item| match item {
                    OmniItem::Champion {
                        champion_id, name, ..
                    } => resolve_champion_key(&catalog, *champion_id, name)
                        .and_then(|key| state.icons.path(&IconKey::Champion(key))),
                    _ => None,
                })
                .collect();
            Some((items, icons, selected))
        });

        if snapshot.tab == AppTab::LiveGame && !self.live_keys_armed {
            self.live_keys_armed = true;
            self.focus.focus(window, cx);
        }
        if snapshot.tab != AppTab::LiveGame {
            self.live_keys_armed = false;
        }
        if self.live_hotkey_capture {
            self.focus.focus(window, cx);
        }

        gpui::image_cache(self.image_cache.clone())
            .size_full()
            .child(
                div()
                    .id("app-root")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(MainWindowView::on_app_key))
                    .relative()
                    .flex()
                    .flex_col()
                    .size_full()
                    .bg(theme::canvas())
                    .text_color(theme::text_primary())
                    .font_family(".SystemUIFont")
                    .child(top_bar(self, &snapshot, window, cx))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(0.))
                            .child(nav_rail(&snapshot, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .h_full()
                                    .px(px(24.))
                                    .py(px(if snapshot.tab == AppTab::LiveGame {
                                        super::live_roster::live_tab_padding_y(f32::from(
                                            window.viewport_size().height,
                                        ))
                                    } else {
                                        20.
                                    }))
                                    .child(
                                        div()
                                            .w_full()
                                            .max_w(px(1280.))
                                            .h_full()
                                            .mx_auto()
                                            .child(body(self, &snapshot, window, cx)),
                                    ),
                            ),
                    )
                    .when_some(omni_snapshot, |root, (items, icons, selected)| {
                        root.child(omni_search_overlay(items, icons, selected, cx))
                    }),
            )
    }
}

struct TopSnapshot {
    game: GameId,
    tab: AppTab,
    region: String,
    connected: bool,
    phase: GameflowPhase,
    patch: String,
    preview: bool,
    lp_delta: Option<i32>,
    loading: bool,
    update_ready: bool,
    in_champ_select: bool,
    in_live_game: bool,
    post_game_ready: bool,
    recent: Vec<yumyum_core::RiotId>,
}

fn top_bar(
    view: &MainWindowView,
    snapshot: &TopSnapshot,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    let maximized = window.is_maximized();
    div()
        .h(px(44.))
        .w_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .bg(theme::canvas())
        .border_b_1()
        .border_color(theme::border_subtle())
        .window_control_area(WindowControlArea::Drag)
        .child(brand_cluster(snapshot, cx))
        .child(search_cluster(view, snapshot, window, cx))
        .child(
            div()
                .flex_1()
                .h_full()
                .self_stretch()
                .window_control_area(WindowControlArea::Drag),
        )
        .child(utility_cluster(snapshot, cx))
        .child(window_controls(maximized))
}

fn brand_cluster(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.))
        .pl(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(20.))
                        .h(px(20.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(img(brand_icon()).size_full().object_fit(ObjectFit::Contain)),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t("YumBao")),
                ),
        )
        .child(
            shadcn::segmented(false)
                .occlude()
                .child(shadcn::segment(
                    "game-lol",
                    "LoL",
                    snapshot.game == GameId::Lol,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.set_game(GameId::Lol, cx));
                    }),
                ))
                .child(shadcn::segment(
                    "game-tft",
                    "TFT",
                    snapshot.game == GameId::Tft,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.set_game(GameId::Tft, cx));
                    }),
                )),
        )
}

fn search_cluster(
    view: &MainWindowView,
    snapshot: &TopSnapshot,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    let focused = view.search_input.read(cx).is_focused(window);
    div()
        .occlude()
        .flex_1()
        .max_w(px(360.))
        .min_w(px(0.))
        .ml(px(16.))
        .h(px(32.))
        .pl(px(10.))
        .pr(px(6.))
        .rounded(px(8.))
        .bg(theme::card_bg())
        .border_1()
        .border_color(if focused {
            theme::ring()
        } else {
            theme::with_alpha(0x000000, 0.0)
        })
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(view.search_input.clone()),
        )
        .child(if snapshot.loading {
            div()
                .flex_shrink_0()
                .text_size(px(11.))
                .text_color(theme::muted_fg())
                .child(t("Searching…"))
                .into_any_element()
        } else {
            div()
                .id("cycle-region")
                .h(px(20.))
                .px(px(6.))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor(CursorStyle::PointingHand)
                .bg(theme::accent())
                .font_family(theme::mono())
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .hover(|style| style.text_color(theme::foreground()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.cycle_search_region(cx));
                }))
                .child(t(snapshot.region.clone()))
                .into_any_element()
        })
}

fn utility_cluster(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    div()
        .occlude()
        .ml(px(12.))
        .mr(px(8.))
        .flex()
        .items_center()
        .min_w(px(0.))
        .gap(px(8.))
        .child(preview_button(snapshot, cx))
        .child(lcu_pill(snapshot, cx))
}

fn preview_button(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    div()
        .id("preview-overlays")
        .h(px(26.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .cursor(CursorStyle::PointingHand)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if snapshot.preview {
            theme::primary()
        } else {
            theme::muted_fg()
        })
        .hover(|style| style.bg(theme::accent()).text_color(theme::foreground()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |state, cx| state.toggle_preview(cx));
        }))
        .child(t("Overlays"))
}

fn lcu_pill(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    let status = if snapshot.connected {
        match snapshot.phase {
            GameflowPhase::ChampSelect => "Champ select".to_string(),
            GameflowPhase::InProgress => "In game".to_string(),
            _ if snapshot.patch != "syncing" => format!("Connected · Patch {}", snapshot.patch),
            _ => "Connected".to_string(),
        }
    } else {
        "Waiting for League".to_string()
    };
    let dot = if snapshot.connected {
        theme::green_win()
    } else {
        theme::amber_warn()
    };
    div()
        .id("lcu-open-profile")
        .h(px(26.))
        .px(px(10.))
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(6.))
        .overflow_hidden()
        .rounded(px(7.))
        .cursor(CursorStyle::PointingHand)
        .bg(theme::card_bg())
        .hover(|style| style.bg(theme::accent()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.open_client_profile(cx));
        }))
        .child(
            div()
                .w(px(6.))
                .h(px(6.))
                .rounded(px(999.))
                .flex_shrink_0()
                .bg(dot),
        )
        .child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_xs()
                .text_color(theme::text_primary())
                .child(t(status)),
        )
        .when_some(snapshot.lp_delta, |row, delta| {
            row.child(
                div()
                    .flex_shrink_0()
                    .font_family(theme::mono())
                    .text_xs()
                    .text_color(theme::signed_delta_color(delta))
                    .child(t(format!("{delta:+} LP"))),
            )
        })
}

fn window_controls(maximized: bool) -> impl IntoElement {
    div()
        .h_full()
        .self_stretch()
        .flex()
        .flex_shrink_0()
        .items_stretch()
        .child(caption_button(
            "win-min",
            WindowControlArea::Min,
            false,
            |window, _| window.minimize_window(),
            div().w(px(10.)).h(px(1.)).bg(theme::text_primary()),
        ))
        .child(caption_button(
            "win-max",
            WindowControlArea::Max,
            false,
            |window, _| window.zoom_window(),
            if maximized {
                restore_glyph()
            } else {
                div()
                    .w(px(10.))
                    .h(px(10.))
                    .rounded(px(1.))
                    .border_1()
                    .border_color(theme::text_primary())
                    .into_any_element()
            },
        ))
        .child(caption_button(
            "win-close",
            WindowControlArea::Close,
            true,
            |window, cx| {
                window.remove_window();
                cx.quit();
            },
            div()
                .text_size(px(11.))
                .line_height(px(12.))
                .child(t("✕"))
                .into_any_element(),
        ))
}

fn caption_button(
    id: &'static str,
    area: WindowControlArea,
    close: bool,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
    glyph: impl IntoElement,
) -> impl IntoElement {
    div()
        .id(id)
        .occlude()
        .w(px(44.))
        .h_full()
        .self_stretch()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .text_color(theme::text_primary())
        .hover(move |style| {
            if close {
                style
                    .bg(theme::window_close_hover_bg())
                    .text_color(theme::window_close_hover_fg())
            } else {
                style.bg(theme::elevated())
            }
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(glyph)
}

fn restore_glyph() -> AnyElement {
    div()
        .relative()
        .w(px(10.))
        .h(px(10.))
        .child(
            div()
                .absolute()
                .top(px(0.))
                .right(px(0.))
                .w(px(8.))
                .h(px(8.))
                .rounded(px(1.))
                .border_1()
                .border_color(theme::text_primary()),
        )
        .child(
            div()
                .absolute()
                .left(px(0.))
                .bottom(px(0.))
                .w(px(8.))
                .h(px(8.))
                .rounded(px(1.))
                .bg(theme::canvas())
                .border_1()
                .border_color(theme::text_primary()),
        )
        .into_any_element()
}

fn nav_rail(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    let hover_bg = theme::with_alpha(theme::palette().accent, 0.55);
    let mut recent = Vec::new();
    for (index, riot) in snapshot.recent.iter().enumerate() {
        let riot = riot.clone();
        let name = riot.game_name.clone();
        let tag = format!("#{}", riot.tag_line);
        recent.push(
            div()
                .id(("recent-search", index))
                .w_full()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_start()
                .gap(px(4.))
                .overflow_hidden()
                .cursor(CursorStyle::PointingHand)
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let riot = riot.clone();
                    this.state
                        .update(cx, |state, cx| state.open_recent(riot, cx));
                }))
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child(t(name)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(t(tag)),
                ),
        );
    }
    div()
        .w(px(188.))
        .flex_shrink_0()
        .overflow_hidden()
        .h_full()
        .pt(px(12.))
        .px(px(10.))
        .pb(px(12.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .bg(theme::canvas())
        .border_r_1()
        .border_color(theme::border_subtle())
        .child(nav_button(
            "nav-profile",
            "Profile",
            Glyph::User,
            AppTab::Profile,
            snapshot.tab,
            None,
            true,
            false,
            cx,
        ))
        .child(nav_button(
            "nav-draft",
            "Draft",
            Glyph::Swords,
            AppTab::Draft,
            snapshot.tab,
            None,
            false,
            snapshot.in_champ_select,
            cx,
        ))
        .child(nav_button(
            "nav-live",
            "Live",
            Glyph::Radio,
            AppTab::LiveGame,
            snapshot.tab,
            None,
            false,
            snapshot.in_live_game,
            cx,
        ))
        .child(nav_button(
            "nav-post-game",
            "Post-Game",
            Glyph::ChartLine,
            AppTab::PostGame,
            snapshot.tab,
            snapshot.post_game_ready.then_some("New"),
            false,
            false,
            cx,
        ))
        .child(nav_button(
            "nav-builds",
            "Builds",
            Glyph::BookMarked,
            AppTab::Builds,
            snapshot.tab,
            None,
            false,
            false,
            cx,
        ))
        .child(nav_button(
            "nav-settings",
            "Settings",
            Glyph::Settings,
            AppTab::Settings,
            snapshot.tab,
            snapshot.update_ready.then_some("Update"),
            false,
            false,
            cx,
        ))
        .child(div().flex_1())
        .child(
            div()
                .px(px(8.))
                .pt(px(6.))
                .pb(px(2.))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .child(t("Recent")),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(recent),
        )
        .when(snapshot.recent.is_empty(), |this| {
            this.child(
                div()
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(theme::subtle_fg())
                    .child(t("No recent searches")),
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn nav_button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    icon: Glyph,
    tab: AppTab,
    current: AppTab,
    badge_text: Option<&'static str>,
    opens_client: bool,
    live: bool,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    let active = tab == current;
    let hover_bg = theme::with_alpha(theme::palette().accent, 0.55);
    let icon_color = if active {
        theme::primary()
    } else {
        theme::muted_fg()
    };
    div()
        .id(id)
        .relative()
        .w_full()
        .h(px(32.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(px(7.))
        .cursor(CursorStyle::PointingHand)
        .when(active, |row| row.bg(theme::elevated()))
        .text_size(px(13.))
        .text_color(if active {
            theme::foreground()
        } else {
            theme::muted_fg()
        })
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .hover(move |style| {
            style
                .bg(if active { theme::elevated() } else { hover_bg })
                .text_color(theme::foreground())
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                if opens_client {
                    state.open_client_profile(cx);
                } else {
                    state.set_tab(tab, cx);
                }
            });
        }))
        .when(active, |row| {
            row.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(8.))
                    .w(px(2.5))
                    .h(px(16.))
                    .rounded(px(999.))
                    .bg(theme::primary()),
            )
        })
        .child(glyph(icon, 16., icon_color))
        .when(live, |row| {
            row.child(
                div()
                    .w(px(6.))
                    .h(px(6.))
                    .rounded(px(999.))
                    .bg(theme::green_win())
                    .flex_shrink_0(),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(t(label)),
        )
        .when_some(badge_text, |row, text| {
            row.child(
                div()
                    .flex_shrink_0()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(theme::with_alpha(theme::palette().primary, 0.16))
                    .text_color(theme::primary())
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(t(text)),
            )
        })
}

fn body(
    view: &mut MainWindowView,
    snapshot: &TopSnapshot,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    if snapshot.game == GameId::Tft
        && snapshot.tab != AppTab::Settings
        && snapshot.tab != AppTab::Draft
        && snapshot.tab != AppTab::PostGame
    {
        return tft_empty_state(cx);
    }
    match snapshot.tab {
        AppTab::Profile => profile_view(view, window, cx),
        AppTab::Draft => draft_view(view, window, cx),
        AppTab::LiveGame => live_view(view, window, cx),
        AppTab::PostGame => post_game_view(view, window, cx),
        AppTab::Builds => builds_view(view, cx),
        AppTab::Settings => settings_view(view, cx),
    }
}

fn tft_empty_state(cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(shadcn::empty_state(
            "TFT is coming soon",
            "Comps and augment overlays are in progress. Draft, Post-Game and Settings still work for League.",
            Some(shadcn::button(
                "tft-back",
                "Back to LoL",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.set_game(GameId::Lol, cx));
                }),
            )),
        ))
        .into_any_element()
}

fn omni_search_overlay(
    items: Vec<OmniItem>,
    icons: Vec<Option<PathBuf>>,
    selected: usize,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let selected = selected.min(items.len().saturating_sub(1));
    let hover_bg = theme::accent();
    let active_bg = theme::accent();

    let mut list = div()
        .id("omni-search-list")
        .w_full()
        .max_h(px(360.))
        .overflow_y_scroll()
        .py(px(6.))
        .flex()
        .flex_col();

    let has_champs = items
        .iter()
        .any(|item| matches!(item, OmniItem::Champion { .. }));
    let mut champ_header_done = false;
    let mut summoner_header_done = false;

    for (idx, (item, icon)) in items.into_iter().zip(icons).enumerate() {
        let is_champ = matches!(item, OmniItem::Champion { .. });
        if is_champ && !champ_header_done {
            champ_header_done = true;
            list = list.child(omni_section_header("Champions"));
        } else if !is_champ && !summoner_header_done {
            summoner_header_done = true;
            if has_champs {
                list = list.child(div().my(px(4.)).child(shadcn::separator()));
            }
            list = list.child(omni_section_header("Summoners"));
        }

        let is_selected = idx == selected;
        let item_for_click = item.clone();
        let row = div()
            .id(("omni-item", idx))
            .w_full()
            .h(px(36.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor(CursorStyle::PointingHand)
            .when(is_selected, |el| el.bg(active_bg))
            .hover(move |style| style.bg(hover_bg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.activate_omni_item(item_for_click.clone(), cx);
            }));

        let row = match item {
            OmniItem::Champion { name, role, .. } => {
                let mut portrait = div()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded(px(5.))
                    .overflow_hidden()
                    .flex_shrink_0()
                    .bg(theme::card_bg())
                    .border_1()
                    .border_color(theme::image_outline())
                    .flex()
                    .items_center()
                    .justify_center();
                if let Some(path) = icon {
                    portrait = portrait.child(img(path).size_full().object_fit(ObjectFit::Cover));
                } else {
                    portrait = portrait
                        .text_size(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::muted_fg())
                        .child(t(initials(&name)));
                }
                row.child(portrait)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::foreground())
                            .child(t(name)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(6.))
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme::card_bg())
                            .border_1()
                            .border_color(theme::border_subtle())
                            .font_family(theme::mono())
                            .text_size(px(10.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_selected {
                                theme::primary()
                            } else {
                                theme::muted_fg()
                            })
                            .when(role_icon_path(role).is_some(), |chip| {
                                chip.child(role_icon(
                                    role,
                                    RoleIconSize::Md,
                                    if is_selected {
                                        RoleTone::Active
                                    } else {
                                        RoleTone::Muted
                                    },
                                ))
                            })
                            .child(t(role.short_label().to_ascii_uppercase())),
                    )
            }
            OmniItem::RecentSummoner(riot) => row
                .child(glyph(Glyph::User, 14., theme::muted_fg()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .items_baseline()
                        .gap(px(4.))
                        .overflow_hidden()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground())
                                .child(t(riot.game_name)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(theme::mono())
                                .text_size(px(11.))
                                .text_color(theme::muted_fg())
                                .child(t(format!("#{}", riot.tag_line))),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .text_color(theme::subtle_fg())
                        .child(t("Recent")),
                ),
            OmniItem::SearchSummoner { query, region } => row
                .child(glyph(Glyph::Search, 14., theme::primary()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground())
                        .child(t(format!("Search summoner \"{query}\" on {region}"))),
                ),
        };

        list = list.child(row);
    }

    // Full-window transparent click-away backdrop (below the 44px top bar) + floating popover
    div()
        .id("omni-search-backdrop")
        .absolute()
        .top(px(44.))
        .left_0()
        .right_0()
        .bottom_0()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.omni.close();
                cx.notify();
            }),
        )
        .child(
            div()
                .occlude()
                .absolute()
                .top(px(4.))
                .left(px(200.))
                .w(px(360.))
                .rounded(px(10.))
                .bg(theme::secondary())
                .border_1()
                .border_color(theme::border())
                .shadow_lg()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(list),
        )
        .into_any_element()
}

fn omni_section_header(title: &'static str) -> AnyElement {
    div()
        .px(px(12.))
        .pt(px(4.))
        .pb(px(2.))
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::subtle_fg())
        .child(t(title.to_ascii_uppercase()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_champs() -> Vec<(u32, String, Role)> {
        vec![
            (98, "Shen".into(), Role::Top),
            (102, "Shyvana".into(), Role::Jungle),
            (35, "Shaco".into(), Role::Jungle),
            (134, "Syndra".into(), Role::Mid),
            (145, "Kai'Sa".into(), Role::Adc),
            (897, "K'Sante".into(), Role::Top),
            (21, "Miss Fortune".into(), Role::Adc),
        ]
    }

    fn sample_recent() -> Vec<RiotId> {
        vec![
            RiotId {
                game_name: "AgenticAI".into(),
                tag_line: "MAO".into(),
                region: yumyum_core::Region::Euw1,
            },
            RiotId {
                game_name: "ShenMain".into(),
                tag_line: "EUW".into(),
                region: yumyum_core::Region::Euw1,
            },
        ]
    }

    #[test]
    fn omni_search_matches_champions_and_recent_when_no_hash() {
        let items = build_omni_items("she", "EUW", &sample_champs(), &sample_recent());
        assert!(matches!(
            items.first(),
            Some(OmniItem::Champion { name, role: Role::Top, .. }) if name == "Shen"
        ));
        assert!(items.iter().any(|item| matches!(
            item,
            OmniItem::RecentSummoner(r) if r.game_name == "ShenMain"
        )));
        assert!(matches!(
            items.last(),
            Some(OmniItem::SearchSummoner { query, region }) if query == "she" && region == "EUW"
        ));
    }

    #[test]
    fn omni_search_hides_champions_and_prioritizes_summoner_when_hash_present() {
        let items = build_omni_items("AgenticAI#MAO", "EUW", &sample_champs(), &sample_recent());
        assert!(
            !items
                .iter()
                .any(|item| matches!(item, OmniItem::Champion { .. }))
        );
        assert!(matches!(
            items.first(),
            Some(OmniItem::SearchSummoner { query, region }) if query == "AgenticAI#MAO" && region == "EUW"
        ));
        assert!(items.iter().any(|item| matches!(
            item,
            OmniItem::RecentSummoner(r) if r.game_name == "AgenticAI" && r.tag_line == "MAO"
        )));
    }

    #[test]
    fn omni_search_handles_apostrophes_and_subsequence_fuzzy_matching() {
        let kaisa = build_omni_items("kaisa", "NA", &sample_champs(), &[]);
        assert!(matches!(
            kaisa.first(),
            Some(OmniItem::Champion { name, .. }) if name == "Kai'Sa"
        ));

        let mf = build_omni_items("mf", "NA", &sample_champs(), &[]);
        assert!(matches!(
            mf.first(),
            Some(OmniItem::Champion { name, .. }) if name == "Miss Fortune"
        ));
    }

    #[test]
    fn omni_state_opens_on_query_and_closes_when_cleared() {
        let mut omni = OmniSearchState::Closed;
        omni.on_query_changed("  ahri  ");
        assert_eq!(omni, OmniSearchState::Open { selected: 0 });
        assert_eq!(omni.selected_index(), Some(0));
        assert!(omni.on_nav(TextInputNavKey::Down, 4));
        assert_eq!(omni.selected_index(), Some(1));
        omni.on_query_changed("yasuo");
        assert_eq!(omni, OmniSearchState::Open { selected: 0 });
        omni.on_query_changed("   ");
        assert_eq!(omni, OmniSearchState::Closed);
        assert_eq!(omni.selected_index(), None);
        omni.on_query_changed("");
        assert_eq!(omni, OmniSearchState::Closed);
    }

    #[test]
    fn omni_state_nav_wraps_opens_from_closed_and_ignores_an_empty_list() {
        let mut omni = OmniSearchState::Closed;
        assert!(!omni.on_nav(TextInputNavKey::Down, 0));
        assert!(!omni.on_nav(TextInputNavKey::Up, 0));
        assert!(!omni.on_nav(TextInputNavKey::Escape, 3));
        assert!(!omni.close());
        assert_eq!(omni, OmniSearchState::Closed);

        assert!(omni.on_nav(TextInputNavKey::Down, 3));
        assert_eq!(omni, OmniSearchState::Open { selected: 0 });
        assert!(omni.on_nav(TextInputNavKey::Up, 3));
        assert_eq!(omni, OmniSearchState::Open { selected: 2 });
        assert!(omni.on_nav(TextInputNavKey::Down, 3));
        assert_eq!(omni, OmniSearchState::Open { selected: 0 });

        let mut from_end = OmniSearchState::Closed;
        assert!(from_end.on_nav(TextInputNavKey::Up, 3));
        assert_eq!(from_end, OmniSearchState::Open { selected: 2 });

        let mut single = OmniSearchState::Open { selected: 0 };
        assert!(!single.on_nav(TextInputNavKey::Down, 1));
        assert!(!single.on_nav(TextInputNavKey::Up, 1));
        assert_eq!(single, OmniSearchState::Open { selected: 0 });

        let mut open = OmniSearchState::Open { selected: 1 };
        assert!(!open.on_nav(TextInputNavKey::Down, 0));
        assert!(!open.on_nav(TextInputNavKey::Up, 0));
        assert_eq!(open, OmniSearchState::Open { selected: 1 });
        assert!(open.on_nav(TextInputNavKey::Escape, 0));
        assert_eq!(open, OmniSearchState::Closed);
        assert!(!open.on_nav(TextInputNavKey::Escape, 4));
        assert!(!open.close());
    }
}
