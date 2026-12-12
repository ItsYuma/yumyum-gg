use std::sync::{Arc, OnceLock};

use gpui::{
    AnyElement, Context, Entity, Image, ImageFormat, IntoElement, MouseButton, ObjectFit, Render,
    Subscription, Window, WindowControlArea, div, img, prelude::*, px, rgb,
};
use yumyum_core::{GameId, GameflowPhase, TftDataProvider};
use yumyum_providers::{ProfileRoute, StubTftProvider, route_profile};

use crate::state::{AppState, AppTab};
use crate::theme;
use crate::ui::builds_view::builds_view;
use crate::ui::draft_view::draft_view;
use crate::ui::format::{data_source_label, phase_label};
use crate::ui::live_view::live_view;
use crate::ui::post_game_view::post_game_view;
use crate::ui::profile_view::profile_view;
use crate::ui::settings_view::settings_view;
use crate::ui::text_input::TextInput;
use crate::ui::widgets::{card, muted, section_label, t};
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
            yumyum_api_url_input,
            analytics_url_input,
            champion_input,
            opponent_input,
            draft_search_input,
            matrix_url_input,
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
                preview: state.preview_overlay_mode,
                lp_delta: state.last_lp_delta,
                loading: state.profile_loading,
                update_ready: update::phase_update_ready(&state.update_phase),
                in_champ_select: state.gameflow_phase == GameflowPhase::ChampSelect,
                post_game_ready: state.post_game_unseen(),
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
        .h(px(48.))
        .w_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .bg(theme::surface())
        .border_b_1()
        .border_color(theme::border())
        .window_control_area(WindowControlArea::Drag)
        .child(brand_cluster(snapshot, cx))
        .child(search_cluster(view, snapshot, cx))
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

fn brand_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../../../assets/yum-bao-icon.png").to_vec(),
        ))
    })
    .clone()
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
                        .w(px(22.))
                        .h(px(22.))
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
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t("YumBao")),
                        )
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::NORMAL)
                                .text_color(theme::text_muted())
                                .child(t(".gg")),
                        ),
                ),
        )
        .child(
            div()
                .occlude()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(7.))
                .bg(theme::canvas())
                .border_1()
                .border_color(theme::border())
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
}

fn search_cluster(
    view: &MainWindowView,
    snapshot: &TopSnapshot,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    div()
        .occlude()
        .flex_1()
        .max_w(px(440.))
        .min_w(px(0.))
        .ml(px(12.))
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(view.search_input.clone()),
        )
        .child(region_button(snapshot, cx))
        .child(search_button(snapshot, cx))
}

fn region_button(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    div()
        .id("cycle-region")
        .h(px(32.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(theme::canvas())
        .border_1()
        .border_color(theme::border())
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme::text_primary())
        .hover(|style| style.bg(theme::elevated()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.cycle_search_region(cx));
        }))
        .child(t(snapshot.region.clone()))
}

fn search_button(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    div()
        .id("search-profile")
        .h(px(32.))
        .px(px(14.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(theme::primary())
        .text_color(rgb(theme::palette().primary_foreground))
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .hover(|style| style.bg(theme::with_alpha(theme::palette().primary, 0.88)))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                state.set_tab(AppTab::Profile, cx);
                state.search_profile(cx);
            });
        }))
        .child(t(if snapshot.loading {
            "Searching"
        } else {
            "Search"
        }))
}

fn utility_cluster(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    let preview_label = if snapshot.preview {
        "Preview"
    } else {
        "Overlays"
    };
    div()
        .occlude()
        .ml(px(12.))
        .flex()
        .items_center()
        .min_w(px(0.))
        .gap(px(8.))
        .child(preview_button(snapshot, preview_label, cx))
        .child(lcu_pill(snapshot, cx))
        .child(
            div()
                .w(px(1.))
                .h(px(18.))
                .mx(px(4.))
                .flex_shrink_0()
                .bg(theme::border()),
        )
}

fn preview_button(
    snapshot: &TopSnapshot,
    label: &'static str,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    div()
        .id("preview-overlays")
        .h(px(28.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .cursor(gpui::CursorStyle::PointingHand)
        .border_1()
        .border_color(theme::border())
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if snapshot.preview {
            theme::text_primary()
        } else {
            theme::text_muted()
        })
        .hover(|style| {
            style
                .bg(theme::elevated())
                .text_color(theme::text_primary())
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |state, cx| state.toggle_preview(cx));
        }))
        .child(
            div()
                .w(px(6.))
                .h(px(6.))
                .rounded(px(999.))
                .flex_shrink_0()
                .bg(if snapshot.preview {
                    theme::primary()
                } else {
                    theme::text_muted()
                }),
        )
        .child(t(label))
}

fn lcu_pill(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
    let status = if snapshot.connected {
        format!("Connected · {}", snapshot.phase)
    } else {
        "Waiting".to_string()
    };
    let dot = if snapshot.connected {
        theme::green_win()
    } else {
        theme::amber_warn()
    };
    div()
        .id("lcu-open-profile")
        .h(px(28.))
        .px(px(10.))
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(6.))
        .overflow_hidden()
        .rounded(px(6.))
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(theme::canvas())
        .border_1()
        .border_color(theme::border())
        .hover(|style| style.bg(theme::elevated()))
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
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(theme::text_muted())
                .child(t(snapshot.patch.clone())),
        )
        .when_some(snapshot.lp_delta, |row, delta| {
            row.child(
                div()
                    .flex_shrink_0()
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
                .bg(theme::surface())
                .border_1()
                .border_color(theme::text_primary()),
        )
        .into_any_element()
}

fn game_button(
    id: &'static str,
    game: GameId,
    label: &'static str,
    current: GameId,
    cx: &mut Context<MainWindowView>,
) -> impl IntoElement {
    let active = game == current;
    div()
        .id(id)
        .h(px(24.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor(gpui::CursorStyle::PointingHand)
        .text_xs()
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::MEDIUM
        })
        .text_color(if active {
            theme::text_primary()
        } else {
            theme::text_muted()
        })
        .when(active, |segment| segment.bg(theme::elevated()))
        .when(!active, |segment| {
            segment.hover(|style| {
                style
                    .bg(theme::elevated())
                    .text_color(theme::text_primary())
            })
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| state.set_game(game, cx));
        }))
        .child(t(label))
}

fn nav_rail(snapshot: &TopSnapshot, cx: &mut Context<MainWindowView>) -> impl IntoElement {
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
                .cursor(gpui::CursorStyle::PointingHand)
                .hover(|style| style.bg(theme::elevated()))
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
        .w(px(200.))
        .flex_shrink_0()
        .overflow_hidden()
        .h_full()
        .pt(px(10.))
        .px(px(10.))
        .pb(px(12.))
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
            "nav-post-game",
            "Post-Game",
            AppTab::PostGame,
            snapshot.tab,
            snapshot.post_game_ready,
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
            "Settings",
            AppTab::Settings,
            snapshot.tab,
            snapshot.update_ready,
            false,
            false,
            cx,
        ))
        .child(div().flex_1())
        .child(div().px(px(8.)).pt(px(6.)).child(section_label("RECENT")))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(recent),
        )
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
        .relative()
        .w_full()
        .h(px(34.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .cursor(gpui::CursorStyle::PointingHand)
        .when(active, |row| row.bg(theme::elevated()))
        .text_color(if active {
            theme::text_primary()
        } else {
            theme::text_muted()
        })
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::NORMAL
        })
        .hover(|style| {
            style
                .bg(theme::elevated())
                .text_color(theme::text_primary())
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
                    .top(px(9.))
                    .w(px(2.5))
                    .h(px(16.))
                    .rounded(px(999.))
                    .bg(theme::primary()),
            )
        })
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
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(t(label)),
        )
        .when(highlight, |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(theme::with_alpha(theme::palette().primary, 0.16))
                    .text_color(theme::primary())
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(t("New")),
            )
        })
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
        && snapshot.tab != AppTab::PostGame
    {
        return tft_view(view, cx);
    }
    match snapshot.tab {
        AppTab::Profile => profile_view(view, window, cx),
        AppTab::Draft => draft_view(view, cx),
        AppTab::LiveGame => live_view(view, cx),
        AppTab::PostGame => post_game_view(view, cx),
        AppTab::Builds => builds_view(view, cx),
        AppTab::Settings => settings_view(view, cx),
    }
}

fn tft_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let (mode, key_set, profile_line, recent) = {
        let state = view.state.read(cx);
        let route = route_profile(
            state.config.data_source_mode,
            state.provider.riot_key_set(),
            state.provider.yumyum_api_configured(),
        );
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
        ProfileRoute::Yumyum => "YumYum API",
        ProfileRoute::YumyumThenRiotThenOpgg => "YumYum API, then Riot, then OP.GG",
        ProfileRoute::YumyumThenOpgg => "YumYum API, then OP.GG",
        ProfileRoute::MissingYumyum => "needs a YumYum API URL",
    }
}
