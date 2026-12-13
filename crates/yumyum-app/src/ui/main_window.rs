use gpui::{
    AnyElement, Context, CursorStyle, Entity, FontWeight, IntoElement, MouseButton, ObjectFit,
    Render, Subscription, Window, WindowControlArea, div, img, prelude::*, px, rgb,
};
use yumyum_core::{GameId, GameflowPhase};

use crate::state::{AppState, AppTab};
use crate::theme;
use crate::ui::builds_view::builds_view;
use crate::ui::draft_view::draft_view;
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::live_view::live_view;
use crate::ui::post_game_view::post_game_view;
use crate::ui::profile_view::{ProfileComputedCache, profile_view};
use crate::ui::settings_view::settings_view;
use crate::ui::shadcn::{self, ButtonVariant};
use crate::ui::text_input::TextInput;
use crate::ui::{brand_icon, t};
use crate::update;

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
        let search_submit = state.downgrade();
        let search_input = cx.new(move |cx| {
            TextInput::new("search-riot-id", "Name#TAG", false, search_text, cx)
                .borderless()
                .on_change(move |text, cx| {
                    search_state
                        .update(cx, |state, _| state.set_search_text(text))
                        .ok();
                })
                .on_submit(move |_text, _window, cx| {
                    search_submit
                        .update(cx, |state, cx| {
                            state.set_tab(AppTab::Profile, cx);
                            state.search_profile(cx);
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
            TextInput::new(
                "draft-search",
                "Search champion…",
                false,
                String::new(),
                cx,
            )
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
            active_image_cache_tab: initial_tab,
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
                phase: state.gameflow_phase,
                patch: if state.ddragon_patch.is_empty() {
                    "syncing".into()
                } else {
                    state.ddragon_patch.clone()
                },
                preview: state.preview_overlay_mode,
                lp_delta: state.last_lp_delta,
                loading: state.profile_loading,
                update_ready: update::phase_update_ready(&state.update_phase),
                in_champ_select: state.gameflow_phase == GameflowPhase::ChampSelect,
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
                                    .py(px(20.))
                                    .child(
                                        div()
                                            .w_full()
                                            .max_w(px(1280.))
                                            .h_full()
                                            .mx_auto()
                                            .child(body(self, &snapshot, window, cx)),
                                    ),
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
    phase: GameflowPhase,
    patch: String,
    preview: bool,
    lp_delta: Option<i32>,
    loading: bool,
    update_ready: bool,
    in_champ_select: bool,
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
                        .flex()
                        .items_baseline()
                        .gap(px(0.))
                        .text_size(px(13.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("Bao")),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme::muted_fg())
                                .child(t(".gg")),
                        ),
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
        .hover(|style| {
            style
                .bg(theme::accent())
                .text_color(theme::foreground())
        })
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
                style.bg(rgb(0xC42B1C)).text_color(rgb(0xFFFFFF))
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
            "Live Game",
            Glyph::Radio,
            AppTab::LiveGame,
            snapshot.tab,
            None,
            false,
            false,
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
        AppTab::LiveGame => live_view(view, cx),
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
