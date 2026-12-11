use gpui::{
    AnyElement, Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*, px,
};
use yumyum_core::{GameId, GameflowPhase, TftDataProvider};
use yumyum_providers::{ProfileRoute, StubTftProvider, route_profile};

use crate::state::{AppState, AppTab};
use crate::theme;
use crate::ui::builds_view::builds_view;
use crate::ui::draft_view::draft_view;
use crate::ui::format::{data_source_label, phase_label};
use crate::ui::live_view::live_view;
use crate::ui::profile_view::profile_view;
use crate::ui::settings_view::settings_view;
use crate::ui::text_input::TextInput;
use crate::ui::widgets::{card, muted, pill_button, section_label, t};
use crate::update;

pub struct MainWindowView {
    pub state: Entity<AppState>,
    pub search_input: Entity<TextInput>,
    pub api_key_input: Entity<TextInput>,
    pub champion_input: Entity<TextInput>,
    pub opponent_input: Entity<TextInput>,
    pub draft_search_input: Entity<TextInput>,
    image_cache: Entity<gpui::RetainAllImageCache>,
    #[allow(dead_code)]
    input_sync: Option<Subscription>,
}

impl MainWindowView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let (search_text, api_key, champion, opponent) = {
            let app = state.read(cx);
            (
                app.search_text.clone(),
                app.api_key_draft.clone(),
                app.manual_champion_query.clone(),
                app.manual_opponent_query.clone(),
            )
        };
        let search_state = state.downgrade();
        let search_submit = state.downgrade();
        let search_input = cx.new(move |cx| {
            TextInput::new("search-riot-id", "Name#TAG", false, search_text, cx)
                .on_change(move |text, cx| {
                    search_state
                        .update(cx, |state, _| state.set_search_text(text))
                        .ok();
                })
                .on_submit(move |_text, _window, cx| {
                    search_submit
                        .update(cx, |state, cx| state.search_profile(cx))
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
        let champ_state = state.downgrade();
        let champion_input = cx.new(move |cx| {
            TextInput::new("build-champion", "Champion", false, champion, cx).on_change(
                move |text, cx| {
                    champ_state
                        .update(cx, |state, cx| state.set_champion_query(text, cx))
                        .ok();
                },
            )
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
        let draft_state = state.downgrade();
        let draft_search_input = cx.new(move |cx| {
            TextInput::new("draft-search", "Search champion", false, String::new(), cx).on_change(
                move |text, cx| {
                    draft_state
                        .update(cx, |state, cx| state.set_draft_search(text, cx))
                        .ok();
                },
            )
        });
        let image_cache = gpui::RetainAllImageCache::new(cx);
        let mut view = Self {
            state,
            search_input,
            api_key_input,
            champion_input,
            opponent_input,
            draft_search_input,
            image_cache,
            input_sync: None,
        };
        view.install_sync(cx);
        view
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
}

impl Render for MainWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = {
            let state = self.state.read(cx);
            TopSnapshot {
                game: state.active_game,
                tab: state.active_tab,
                region: state.search_region.short_label().to_string(),
                connected: state.lcu_connected,
                phase: phase_label(state.gameflow_phase).to_string(),
                patch: if state.ddragon_patch.is_empty() {
                    "syncing".into()
                } else {
                    state.ddragon_patch.clone()
                },
                client_game: state.client_game.display_name().to_string(),
                preview: state.preview_overlay_mode,
                lp_delta: state.last_lp_delta,
                loading: state.profile_loading,
                update_ready: update::phase_update_ready(&state.update_phase),
                in_champ_select: state.gameflow_phase == GameflowPhase::ChampSelect,
                recent: state
                    .recent_searches
                    .iter()
                    .map(|riot| riot.clone())
                    .collect(),
            }
        };

        gpui::image_cache(self.image_cache.clone())
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .bg(theme::canvas())
                    .text_color(theme::text_primary())
                    .font_family(".SystemUIFont")
                    .child(top_bar(self, &snapshot, cx))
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
                                    .p(px(16.))
                                    .child(body(self, &snapshot, window, cx)),
                            ),
                    ),
            )
    }
}

struct TopSnapshot {
    game: GameId,
    tab: AppTab,
    region: String,
    connected: bool,
    phase: String,
    patch: String,
    client_game: String,
    preview: bool,
    lp_delta: Option<i32>,
    loading: bool,
    update_ready: bool,
    in_champ_select: bool,
    recent: Vec<yumyum_core::RiotId>,
}

fn top_bar(
    view: &MainWindowView,
    snapshot: &TopSnapshot,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    div()
        .h(px(64.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(12.))
        .bg(theme::surface())
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(22.))
                        .h(px(22.))
                        .rounded(px(6.))
                        .bg(theme::gold_accent()),
                )
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(t("YumYum.gg")),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(4.))
                .child(game_button(
                    "game-lol",
                    GameId::Lol,
                    "LoL",
                    snapshot.game,
                    cx,
                ))
                .child(game_button(
                    "game-tft",
                    GameId::Tft,
                    "TFT",
                    snapshot.game,
                    cx,
                )),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(view.search_input.clone())
                .child(pill_button(
                    "cycle-region",
                    snapshot.region.clone(),
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.cycle_search_region(cx));
                    }),
                ))
                .child(pill_button(
                    "search-profile",
                    if snapshot.loading {
                        "Searching"
                    } else {
                        "Search"
                    },
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.set_tab(AppTab::Profile, cx);
                            state.search_profile(cx);
                        });
                    }),
                )),
        )
        .child(pill_button(
            "preview-overlays",
            "Preview Overlays",
            snapshot.preview,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| state.toggle_preview(cx));
            }),
        ))
        .child(lcu_pill(snapshot, cx))
}

fn lcu_pill(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    let status = if snapshot.connected {
        format!(
            "LCU: Connected · {} · {} · {}",
            snapshot.phase, snapshot.client_game, snapshot.patch
        )
    } else {
        format!("LCU: Waiting · {}", snapshot.patch)
    };
    let lp = snapshot
        .lp_delta
        .map(|delta| format!("  LP {delta:+}"))
        .unwrap_or_default();
    div()
        .id("lcu-open-profile")
        .px(px(10.))
        .h(px(28.))
        .flex()
        .items_center()
        .rounded(px(999.))
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(theme::elevated())
        .border_1()
        .border_color(if snapshot.connected {
            theme::green_win()
        } else {
            theme::border()
        })
        .hover(|style| style.bg(theme::canvas()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.open_client_profile(cx));
        }))
        .text_xs()
        .child(t(format!("{status}{lp}")))
}

fn game_button(
    id: &'static str,
    game: GameId,
    label: &'static str,
    current: GameId,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    pill_button(
        id,
        label,
        game == current,
        cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| state.set_game(game, cx));
        }),
    )
}

fn nav_rail(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    let mut recent = Vec::new();
    for (index, riot) in snapshot.recent.iter().enumerate() {
        let riot = riot.clone();
        let label = riot.display();
        recent.push(div().w_full().overflow_hidden().child(pill_button(
            ("recent-search", index),
            label,
            false,
            cx.listener(move |this, _, _, cx| {
                let riot = riot.clone();
                this.state
                    .update(cx, |state, cx| state.open_recent(riot, cx));
            }),
        )));
    }
    div()
        .w(px(200.))
        .flex_shrink_0()
        .overflow_hidden()
        .h_full()
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .bg(theme::surface())
        .border_r_1()
        .border_color(theme::border())
        .child(nav_button(
            "nav-profile",
            "Profile",
            AppTab::Profile,
            snapshot.tab,
            false,
            true,
            false,
            cx,
        ))
        .child(nav_button(
            "nav-draft",
            "Draft",
            AppTab::Draft,
            snapshot.tab,
            false,
            false,
            snapshot.in_champ_select,
            cx,
        ))
        .child(nav_button(
            "nav-live",
            "Live Game",
            AppTab::LiveGame,
            snapshot.tab,
            false,
            false,
            false,
            cx,
        ))
        .child(nav_button(
            "nav-builds",
            "Builds",
            AppTab::Builds,
            snapshot.tab,
            false,
            false,
            false,
            cx,
        ))
        .child(nav_button(
            "nav-settings",
            if snapshot.update_ready {
                "Settings · New"
            } else {
                "Settings"
            },
            AppTab::Settings,
            snapshot.tab,
            snapshot.update_ready,
            false,
            false,
            cx,
        ))
        .child(div().flex_1())
        .child(section_label("RECENT"))
        .children(recent)
        .when(snapshot.recent.is_empty(), |this| {
            this.child(muted("Searches land here."))
        })
}

fn nav_button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    tab: AppTab,
    current: AppTab,
    highlight: bool,
    opens_client: bool,
    live: bool,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    let active = tab == current;
    div()
        .id(id)
        .h(px(36.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(8.))
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(if active {
            theme::elevated()
        } else {
            theme::surface()
        })
        .text_color(if active || highlight {
            theme::gold_accent()
        } else {
            theme::text_primary()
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
        .when(live, |row| {
            row.child(
                div()
                    .w(px(8.))
                    .h(px(8.))
                    .rounded(px(999.))
                    .bg(theme::green_win())
                    .flex_shrink_0(),
            )
        })
        .child(t(label))
}

fn body(
    view: &MainWindowView,
    snapshot: &TopSnapshot,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    if snapshot.game == GameId::Tft
        && snapshot.tab != AppTab::Settings
        && snapshot.tab != AppTab::Draft
    {
        return tft_view(view, cx);
    }
    match snapshot.tab {
        AppTab::Profile => profile_view(view, window, cx),
        AppTab::Draft => draft_view(view, cx),
        AppTab::LiveGame => live_view(view, cx),
        AppTab::Builds => builds_view(view, cx),
        AppTab::Settings => settings_view(view, cx),
    }
}

fn tft_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let (mode, key_set, profile_line, recent) = {
        let state = view.state.read(cx);
        let route = route_profile(state.config.data_source_mode, state.provider.riot_key_set());
        let profile_line = state.current_profile.as_ref().map(|profile| {
            format!(
                "{} · level {} · {} · {}",
                profile.riot_id.display(),
                profile.summoner_level,
                profile.source_label,
                profile.ranks.len()
            )
        });
        (
            route,
            state.provider.riot_key_set(),
            profile_line,
            state.recent_searches.len(),
        )
    };
    let provider = StubTftProvider::new();
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .size_full()
        .child(
            div()
                .text_xl()
                .font_weight(gpui::FontWeight::BOLD)
                .child(t("Teamfight Tactics")),
        )
        .child(muted(
            "Search Name#TAG above. TFT profiles use the same Riot API and SQLite partition as League.",
        ))
        .child(
            div()
                .flex()
                .gap(px(12.))
                .child(status_card(
                    "STORAGE",
                    "SQLite yumyum.db keeps TFT profiles, LP history, and recent searches on their own game id.",
                ))
                .child(status_card(
                    "RIOT TFT API",
                    &format!(
                        "{} · key {} · route {}",
                        data_source_label({
                            let state = view.state.read(cx);
                            state.config.data_source_mode
                        }),
                        if key_set { "set" } else { "missing" },
                        route_label(mode)
                    ),
                ))
                .child(status_card(
                    "COMP PROVIDER",
                    &format!("{} is wired and returns an empty comp list.", provider.name()),
                )),
        )
        .child(card().flex().flex_col().gap(px(6.)).child(section_label("PROFILE")).child(
            t(profile_line.unwrap_or_else(|| {
                format!("No TFT profile loaded. {recent} recent TFT searches are saved.")
            })),
        ))
        .child(
            card()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(section_label("COMP & AUGMENT OVERLAYS"))
                .child(muted(
                    "Coming next. The desktop shell, per-game storage, and TftDataProvider slot are already in place for comp recommendations and augment overlays.",
                )),
        )
        .into_any_element()
}

fn status_card(title: &str, body: &str) -> AnyElement {
    card()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(section_label(title))
        .child(div().text_sm().child(t(body.to_string())))
        .into_any_element()
}

fn route_label(route: ProfileRoute) -> &'static str {
    match route {
        ProfileRoute::Opgg => "OP.GG",
        ProfileRoute::Riot => "Riot official",
        ProfileRoute::RiotThenOpgg => "Riot, then OP.GG",
        ProfileRoute::MissingRiotKey => "needs a Riot API key",
    }
}
