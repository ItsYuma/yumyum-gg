use gpui::{AnyElement, Context, CursorStyle, Entity, FontWeight, div, prelude::*, px, rgb};
use yumyum_core::{
    DataSourceMode, LiveOverlayMode, OverlayDisplayMode, ProfileLossColor, ProfileWinColor, ThemeId,
};

use crate::state::AppState;
use crate::theme::{self, TagTone, ThemePalette};
use crate::ui::format::{data_source_label, overlay_mode_label};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn::{self, ButtonVariant};
use crate::ui::t;
use crate::ui::text_input::TextInput;
use crate::update::{self, UpdatePhase};

pub fn settings_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let capturing = view.live_hotkey_capture;
    let model = {
        let state = view.state.read(cx);
        SettingsModel {
            theme: state.config.theme,
            profile_win_color: state.config.profile_win_color,
            profile_loss_color: state.config.profile_loss_color,
            mode: state.config.data_source_mode,
            key_set: state.provider.riot_key_set(),
            yumyum_api: state.provider.yumyum_api_configured(),
            yumyum_analytics: state.provider.yumyum_analytics_configured(),
            hibernate: state.config.hibernate_main_window_in_game,
            poll: state.config.lcd_poll_interval_ms,
            repaints: state.overlay_repaint_count,
            overlays: state.config.overlays_enabled,
            gold: state.config.gold_diff_enabled,
            gold_mode: state.config.gold_diff_mode,
            build: state.config.build_overlay_enabled,
            build_mode: state.config.build_overlay_mode,
            opacity: state.config.overlay_opacity,
            scoreboard_scale: state.config.scoreboard_scale,
            scoreboard_offset_y: state.config.scoreboard_offset_y,
            scoreboard_row_step: state.config.scoreboard_row_step,
            scoreboard_left_col_x: state.config.scoreboard_left_col_x,
            scoreboard_right_col_x: state.config.scoreboard_right_col_x,
            gold_on_screen: state.gold_overlay_visible,
            build_on_screen: state.build_overlay_visible,
            benchmark_on_screen: state.benchmark_overlay_visible,
            skill_on_screen: state.skill_overlay_visible,
            trinket_on_screen: state.trinket_overlay_visible,
            live_win: state.config.show_live_win_prob_overlay,
            benchmark: state.config.show_live_benchmark_overlay,
            benchmark_mode: state.config.benchmark_overlay_mode,
            skill: state.config.skill_overlay_enabled,
            skill_mode: state.config.skill_overlay_mode,
            trinket: state.config.trinket_overlay_enabled,
            trinket_mode: state.config.trinket_overlay_mode,
            skill_bar_offset_x: state.config.skill_bar_offset_x,
            skill_bar_offset_y: state.config.skill_bar_offset_y,
            skill_bar_scale: state.config.skill_bar_scale,
            live_overlay: state.config.live_overlay_enabled,
            live_overlay_mode: state.config.live_overlay_mode,
            live_hotkey: state.config.live_overlay_hotkey.display(),
            capturing,
            auto_runes: state.config.auto_import_runes,
            auto_items: state.config.auto_import_items,
            auto_spells: state.config.auto_import_spells,
            flash_on_f: state.config.flash_on_f,
            draft_auto_switch: state.config.draft_auto_switch,
            draft_show_hovers: state.config.draft_show_hover_picks,
            matrix_status: state.draft_matrix_status_line(),
            matrix_note: state.matrix.note().map(str::to_string),
            matrix_source: state.matrix.source().map(str::to_string),
            matrix_loaded: state.matrix.is_loaded(),
            matrix_loading: state.matrix.is_loading(),
            post_game_auto_switch: state.config.post_game_auto_switch,
            status: state.settings_status.clone(),
            update: state.update.phase().clone(),
            lcu_connected: state.lcu.is_connected(),
            league_fullscreen_hint: state.league_fullscreen_hint(),
        }
    };

    div()
        .id("settings-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .w_full()
                .max_w(px(1124.))
                .flex()
                .flex_col()
                .gap(px(28.))
                .child(page_header())
                .child(updates_section(&model, cx))
                .child(theme_section(model.theme, cx))
                .child(profile_colors_section(
                    model.profile_win_color,
                    model.profile_loss_color,
                    cx,
                ))
                .child(data_source_section(
                    &model,
                    view.api_key_input.clone(),
                    view.yumyum_api_url_input.clone(),
                    view.analytics_url_input.clone(),
                    cx,
                ))
                .child(performance_section(&model, cx))
                .child(overlays_section(&model, cx))
                .child(auto_import_section(&model, cx))
                .child(draft_assistant_section(
                    &model,
                    view.matrix_url_input.clone(),
                    cx,
                ))
                .child(post_game_section(&model, cx))
                .child(footer(model.lcu_connected)),
        )
        .into_any_element()
}

struct SettingsModel {
    theme: ThemeId,
    profile_win_color: ProfileWinColor,
    profile_loss_color: ProfileLossColor,
    mode: DataSourceMode,
    key_set: bool,
    yumyum_api: bool,
    yumyum_analytics: bool,
    hibernate: bool,
    poll: u64,
    repaints: u64,
    overlays: bool,
    gold: bool,
    gold_mode: OverlayDisplayMode,
    build: bool,
    build_mode: OverlayDisplayMode,
    opacity: f32,
    scoreboard_scale: f32,
    scoreboard_offset_y: i32,
    scoreboard_row_step: f32,
    scoreboard_left_col_x: f32,
    scoreboard_right_col_x: f32,
    gold_on_screen: bool,
    build_on_screen: bool,
    benchmark_on_screen: bool,
    skill_on_screen: bool,
    trinket_on_screen: bool,
    live_win: bool,
    benchmark: bool,
    benchmark_mode: OverlayDisplayMode,
    skill: bool,
    skill_mode: OverlayDisplayMode,
    trinket: bool,
    trinket_mode: OverlayDisplayMode,
    skill_bar_offset_x: i32,
    skill_bar_offset_y: i32,
    skill_bar_scale: f32,
    live_overlay: bool,
    live_overlay_mode: LiveOverlayMode,
    live_hotkey: String,
    capturing: bool,
    auto_runes: bool,
    auto_items: bool,
    auto_spells: bool,
    flash_on_f: bool,
    draft_auto_switch: bool,
    draft_show_hovers: bool,
    matrix_status: String,
    matrix_note: Option<String>,
    matrix_source: Option<String>,
    matrix_loaded: bool,
    matrix_loading: bool,
    post_game_auto_switch: bool,
    status: Option<String>,
    update: UpdatePhase,
    lcu_connected: bool,
    league_fullscreen_hint: Option<&'static str>,
}

fn page_header() -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .mb(px(-16.))
        .child(
            div()
                .text_size(px(24.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::foreground())
                .child(t("Settings")),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(theme::muted_fg())
                .child(t("App configuration and personalization")),
        )
        .into_any_element()
}

fn caps_label(label: &'static str) -> AnyElement {
    div()
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::subtle_fg())
        .child(t(label))
        .into_any_element()
}

fn updates_section(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let summary = update::phase_summary(&model.update);
    let failed = update::phase_failed(&model.update);
    let busy = update::phase_busy(&model.update);
    let can_install = update::phase_can_install(&model.update);
    let update_ready = update::phase_update_ready(&model.update);
    let remote_short = update::phase_offer(&model.update)
        .and_then(|offer| offer.remote_commit.as_deref())
        .filter(|sha| !sha.trim().is_empty())
        .map(update::short_sha);
    let ready_pill_text = match remote_short {
        Some(sha) => format!("Update available · {sha}"),
        None => "Update available".to_string(),
    };
    let check_label = match &model.update {
        UpdatePhase::Checking { .. } => "Checking…",
        UpdatePhase::Downloading(_) => "Downloading…",
        _ => "Check for updates",
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(caps_label("UPDATES"))
        .child(
            shadcn::card()
                .w_full()
                .min_h(px(64.))
                .px(px(16.))
                .py(px(12.))
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground())
                                        .child(t(format!("YumBao v{}", update::version_label()))),
                                )
                                .when(update_ready, |row| {
                                    row.child(shadcn::tag_pill(ready_pill_text, TagTone::Positive))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(if failed {
                                    theme::amber_warn()
                                } else if update::phase_highlight(&model.update) {
                                    theme::gold()
                                } else {
                                    theme::muted_fg()
                                })
                                .child(t(summary)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(shadcn::button_sm_opts(
                            "check-updates",
                            check_label,
                            None,
                            ButtonVariant::Outline,
                            busy,
                            cx.listener(|this, _, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.check_for_updates(false, cx));
                            }),
                        ))
                        .when(can_install, |row| {
                            row.child(shadcn::button_sm(
                                "install-update",
                                "Update and restart",
                                ButtonVariant::Primary,
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.install_update(cx));
                                }),
                            ))
                        })
                        .child(shadcn::button_sm_opts(
                            "open-github-releases",
                            "View repo",
                            Some(Glyph::Github),
                            ButtonVariant::Outline,
                            false,
                            cx.listener(|this, _, _, cx| {
                                if let Err(message) = update::open_release_page() {
                                    this.state.update(cx, |state, cx| {
                                        state.note_update_error(message, cx)
                                    });
                                }
                            }),
                        )),
                ),
        )
        .into_any_element()
}

fn theme_section(active: ThemeId, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::section(
        "Color Theme",
        "Choose the colors used in the window and overlays.",
        div().w_full().flex().flex_wrap().gap(px(12.)).children(
            ThemeId::ALL
                .iter()
                .copied()
                .enumerate()
                .map(|(i, id)| theme_preview_card(i, id, id == active, cx)),
        ),
    )
}

fn theme_preview_card(
    index: usize,
    id: ThemeId,
    selected: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let tp = ThemePalette::for_theme(id);
    let hover_border = theme::border();
    div()
        .id(("settings-theme", index))
        .relative()
        .flex_1()
        .min_w(px(120.))
        .rounded(px(12.))
        .overflow_hidden()
        .bg(theme::secondary())
        .border(px(if selected { 1.5 } else { 1.0 }))
        .border_color(if selected {
            theme::primary()
        } else {
            theme::border_subtle()
        })
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| {
            if selected {
                style
            } else {
                style.border_color(hover_border)
            }
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| state.set_theme(id, cx));
        }))
        .child(
            div()
                .w_full()
                .h(px(100.))
                .p(px(8.))
                .bg(rgb(tp.background))
                .child(mini_window_preview(tp)),
        )
        .child(
            div()
                .w_full()
                .h(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground())
                .child(t(id.label())),
        )
        .when(selected, |card| {
            card.child(
                div()
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .w(px(20.))
                    .h(px(20.))
                    .rounded(px(999.))
                    .bg(theme::primary_solid())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph(Glyph::Check, 12., theme::primary_fg())),
            )
        })
        .into_any_element()
}

fn mini_window_preview(p: ThemePalette) -> AnyElement {
    let bar_muted = theme::with_alpha(p.muted_foreground, 0.50);
    let rail_bar = theme::with_alpha(p.muted_foreground, 0.60);
    div()
        .size_full()
        .rounded(px(8.))
        .bg(rgb(p.card))
        .border_1()
        .border_color(rgb(p.border))
        .overflow_hidden()
        .flex()
        .flex_col()
        // Mini title bar
        .child(
            div()
                .w_full()
                .h(px(16.))
                .px(px(6.))
                .border_b_1()
                .border_color(rgb(p.border))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .w(px(6.))
                                .h(px(6.))
                                .rounded(px(999.))
                                .bg(rgb(p.primary)),
                        )
                        .child(
                            div()
                                .text_size(px(7.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.foreground))
                                .child(t("YumBao")),
                        ),
                )
                .child(div().w(px(38.)).h(px(6.)).rounded(px(3.)).bg(rgb(p.muted)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(
                            div()
                                .w(px(5.))
                                .h(px(5.))
                                .rounded(px(999.))
                                .bg(rgb(p.accent)),
                        )
                        .child(
                            div()
                                .w(px(5.))
                                .h(px(5.))
                                .rounded(px(999.))
                                .bg(rgb(p.accent)),
                        ),
                ),
        )
        // Mini body
        .child(
            div()
                .flex_1()
                .w_full()
                .flex()
                .overflow_hidden()
                // Mini left rail
                .child(
                    div()
                        .w(px(32.))
                        .h_full()
                        .p(px(4.))
                        .border_r_1()
                        .border_color(rgb(p.border))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children((0..4).map(|i| {
                            div()
                                .w_full()
                                .h(px(7.))
                                .px(px(2.))
                                .rounded(px(2.))
                                .when(i == 0, |row| row.bg(rgb(p.secondary)))
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .child(div().w(px(3.5)).h(px(3.5)).rounded(px(999.)).bg(
                                    if i == 0 {
                                        rgb(p.primary)
                                    } else {
                                        rgb(p.muted_foreground)
                                    },
                                ))
                                .child(div().w(px(14.)).h(px(2.5)).rounded(px(2.)).bg(rail_bar))
                        })),
                )
                // Mini content
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .p(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(
                            div()
                                .w_full()
                                .h(px(14.))
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(rgb(p.secondary))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .w(px(6.))
                                        .h(px(6.))
                                        .rounded(px(999.))
                                        .bg(rgb(p.primary)),
                                )
                                .child(div().w(px(22.)).h(px(3.)).rounded(px(2.)).bg(bar_muted))
                                .child(div().w(px(14.)).h(px(3.)).rounded(px(2.)).bg(bar_muted)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .w_full()
                                .flex()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(28.))
                                        .p(px(4.))
                                        .rounded(px(4.))
                                        .bg(rgb(p.secondary))
                                        .flex()
                                        .flex_col()
                                        .justify_center()
                                        .gap(px(3.))
                                        .child(
                                            div()
                                                .w(px(24.))
                                                .h(px(3.))
                                                .rounded(px(2.))
                                                .bg(bar_muted),
                                        )
                                        .child(
                                            div()
                                                .w(px(16.))
                                                .h(px(3.))
                                                .rounded(px(2.))
                                                .bg(bar_muted),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(28.))
                                        .p(px(4.))
                                        .rounded(px(4.))
                                        .bg(rgb(p.secondary))
                                        .flex()
                                        .flex_col()
                                        .justify_center()
                                        .gap(px(3.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(3.))
                                                .child(
                                                    div()
                                                        .w(px(4.))
                                                        .h(px(4.))
                                                        .rounded(px(999.))
                                                        .bg(rgb(p.primary)),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(18.))
                                                        .h(px(3.))
                                                        .rounded(px(2.))
                                                        .bg(bar_muted),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(14.))
                                                .h(px(3.))
                                                .rounded(px(2.))
                                                .bg(bar_muted),
                                        ),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn profile_colors_section(
    active_win: ProfileWinColor,
    active_loss: ProfileLossColor,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::section(
        "Profile Match Colors",
        "Choose the win and loss accent colors displayed on summoner profiles.",
        div()
            .flex()
            .flex_wrap()
            .gap(px(48.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(caps_label("WIN COLOR"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .children(ProfileWinColor::ALL.iter().copied().enumerate().map(
                                |(i, color)| {
                                    color_swatch_pill(
                                        ("settings-win-color", i),
                                        color.label(),
                                        color.swatch_hex(),
                                        color == active_win,
                                        cx.listener(move |this, _, _, cx| {
                                            this.state.update(cx, |state, cx| {
                                                state.set_profile_win_color(color, cx)
                                            });
                                        }),
                                    )
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(caps_label("LOSS COLOR"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .children(ProfileLossColor::ALL.iter().copied().enumerate().map(
                                |(i, color)| {
                                    color_swatch_pill(
                                        ("settings-loss-color", i),
                                        color.label(),
                                        color.swatch_hex(),
                                        color == active_loss,
                                        cx.listener(move |this, _, _, cx| {
                                            this.state.update(cx, |state, cx| {
                                                state.set_profile_loss_color(color, cx)
                                            });
                                        }),
                                    )
                                },
                            )),
                    ),
            ),
    )
}

fn color_swatch_pill(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    swatch_hex: u32,
    selected: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let swatch = rgb(swatch_hex);
    div()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .rounded(px(999.))
        .border(px(if selected { 1.5 } else { 1.0 }))
        .border_color(if selected {
            swatch
        } else {
            theme::border_subtle()
        })
        .bg(if selected {
            theme::with_alpha(swatch_hex, 0.12)
        } else {
            theme::secondary()
        })
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor(CursorStyle::PointingHand)
        .text_size(px(12.))
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected {
            theme::foreground()
        } else {
            theme::muted_fg()
        })
        .hover(move |style| {
            if selected {
                style
            } else {
                style.bg(theme::accent())
            }
        })
        .on_click(on_click)
        .when(selected, |pill| {
            pill.child(glyph(Glyph::Check, 12., theme::foreground()))
        })
        .child(div().w(px(10.)).h(px(10.)).rounded(px(999.)).bg(swatch))
        .child(t(label))
        .into_any_element()
}

fn data_source_section(
    model: &SettingsModel,
    api_key: Entity<TextInput>,
    yumyum_api_url: Entity<TextInput>,
    analytics_url: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let modes = [
        ("mode-hybrid", DataSourceMode::Hybrid, true),
        ("mode-yumyum", DataSourceMode::YumyumApiOnly, false),
        ("mode-riot", DataSourceMode::RiotOfficialOnly, false),
        ("mode-fallback", DataSourceMode::OpggMcpOnly, false),
    ];

    let mut seg = shadcn::segmented_lg();
    for (id, mode, has_zap) in modes {
        let active = model.mode == mode;
        seg = seg.child(shadcn::segment_lg(
            id,
            data_source_label(mode),
            (has_zap && active).then_some(Glyph::Zap),
            active,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_data_source(mode, cx));
            }),
        ));
    }

    shadcn::section(
        "Data Source",
        "Configure how champion builds, tier lists, and summoner profiles are fetched.",
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(seg)
            .child(
                div()
                    .max_w(px(640.))
                    .text_size(px(12.))
                    .text_color(theme::muted_fg())
                    .child(t(
                        "Hybrid uses the YumYum API when a URL is set, then a Riot key, then the fallback MCP. YumYum API mode never calls the fallback. Builds stay cached for 24 hours and profiles for 15 minutes. Champion icons and items come from Riot for each patch.",
                    )),
            )
            .child(source_status_line(model))
            .child(
                div()
                    .mt(px(4.))
                    .max_w(px(560.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(labeled_input("RIOT API KEY", api_key, None))
                    .child(labeled_input("YUMYUM API URL", yumyum_api_url, None))
                    .child(labeled_input(
                        "ANALYTICS CDN URL (OPTIONAL)",
                        analytics_url,
                        Some(
                            "Serves meta.json.gz, builds.json.gz and matchups.json.gz from yumyum-collector --export-dir.",
                        ),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(shadcn::button_sm(
                                "save-settings",
                                "Save",
                                ButtonVariant::Primary,
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.save_settings(cx));
                                }),
                            ))
                            .when_some(model.status.clone(), |row, msg| {
                                row.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(theme::gold())
                                        .child(t(msg)),
                                )
                            }),
                    ),
            ),
    )
}

fn source_status_line(model: &SettingsModel) -> AnyElement {
    let muted = theme::muted_fg();
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(10.))
        .font_family(theme::mono())
        .text_size(px(11.))
        .text_color(muted)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(t("Active route:"))
                .child(
                    div()
                        .text_color(theme::foreground())
                        .font_weight(FontWeight::MEDIUM)
                        .child(t(data_source_label(model.mode))),
                ),
        )
        .child(div().text_color(theme::subtle_fg()).child(t("·")))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(glyph(Glyph::Sparkles, 12., muted))
                .child(t(if model.yumyum_api {
                    "YumYum API connected"
                } else {
                    "YumYum API off"
                })),
        )
        .child(div().text_color(theme::subtle_fg()).child(t("·")))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(glyph(
                    if model.yumyum_analytics {
                        Glyph::Check
                    } else {
                        Glyph::Ban
                    },
                    12.,
                    muted,
                ))
                .child(t(if model.yumyum_analytics {
                    "Analytics CDN set"
                } else {
                    "Analytics CDN off"
                })),
        )
        .child(div().text_color(theme::subtle_fg()).child(t("·")))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(glyph(Glyph::Lock, 12., muted))
                .child(t(if model.key_set {
                    "Riot key saved"
                } else {
                    "no Riot key saved"
                })),
        )
        .into_any_element()
}

fn labeled_input(
    label: &'static str,
    input: Entity<TextInput>,
    helper: Option<&'static str>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(caps_label(label))
        .child(input)
        .when_some(helper, |col, text| {
            col.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::subtle_fg())
                    .child(t(text)),
            )
        })
        .into_any_element()
}

fn performance_section(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let poll_seg = shadcn::segmented(false)
        .child(shadcn::segment(
            "poll-200",
            "200ms",
            model.poll == 200,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_poll_interval(200, cx));
            }),
        ))
        .child(shadcn::segment(
            "poll-250",
            "250ms",
            model.poll == 250,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_poll_interval(250, cx));
            }),
        ))
        .child(shadcn::segment(
            "poll-500",
            "500ms",
            model.poll == 500,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_poll_interval(500, cx));
            }),
        ));

    shadcn::section(
        "Performance",
        "Keep idle CPU and GPU usage near zero during matches.",
        div()
            .flex()
            .flex_col()
            .child(shadcn::setting_row(
                "Hibernate main window in game",
                Some(t(
                    "The main window closes during a game so it stays out of the way.",
                )),
                shadcn::switch(
                    "hibernate-toggle",
                    model.hibernate,
                    cx.listener(|this, _, _, cx| {
                        let enabled = !this.state.read(cx).config.hibernate_main_window_in_game;
                        this.state
                            .update(cx, |state, cx| state.set_hibernate(enabled, cx));
                    }),
                ),
                false,
            ))
            .child(shadcn::setting_row(
                "LCD poll interval",
                Some(t(
                    "How often YumBao samples the local Live Client Data endpoint.",
                )),
                poll_seg,
                false,
            ))
            .child(shadcn::setting_row(
                "Overlay updates",
                Some(t(
                    "Idle cost stays at 0%. A count is added only while an overlay is on screen.",
                )),
                div()
                    .font_family(theme::mono())
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground())
                    .child(t(model.repaints.to_string())),
                true,
            )),
    )
}

fn league_fullscreen_note(hint: &'static str) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex_shrink_0()
        .pb(px(8.))
        .text_size(px(12.))
        .text_color(theme::muted_fg())
        .child(t(hint))
        .into_any_element()
}

fn overlays_section(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let opacity_seg = shadcn::segmented(false).children(
        [
            ("op-75", 0.75_f32, "75%"),
            ("op-85", 0.85_f32, "85%"),
            ("op-92", 0.92_f32, "92%"),
            ("op-100", 1.0_f32, "100%"),
        ]
        .into_iter()
        .map(|(id, val, label)| {
            shadcn::segment(
                id,
                label,
                (val - model.opacity).abs() < 0.01,
                cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.set_opacity(val, cx));
                }),
            )
        }),
    );

    shadcn::section(
        "Overlays",
        "Gold diff is Ctrl+G. Build advisor is Ctrl+K. Live roster is Ctrl+Shift+L (hold). Skill-up, trinket, and benchmark each have their own window. Hold Tab samples the scoreboard key without eating it. Ctrl+Shift+Y brings the desktop window back.",
        div()
            .flex()
            .flex_col()
            .when_some(model.league_fullscreen_hint, |column, hint| {
                column.child(league_fullscreen_note(hint))
            })
            .child(shadcn::setting_row(
                "Overlays",
                Some(t("Enable or disable all in-game overlays.")),
                shadcn::switch(
                    "overlays-master",
                    model.overlays,
                    cx.listener({
                        let enabled = model.overlays;
                        move |this, _, _, cx| {
                            this.state.update(cx, |state, cx| {
                                state.set_overlays_enabled(!enabled, cx)
                            });
                        }
                    }),
                ),
                false,
            ))
            .child(overlay_setting(
                "Gold diff",
                OverlayControls {
                    on_screen: model.gold_on_screen,
                    enabled: model.gold,
                    mode: model.gold_mode,
                    switch_id: "gold-enabled",
                    mode_ids: ("gold-always", "gold-hold", "gold-never"),
                },
                |state, enabled, cx| state.set_gold_enabled(enabled, cx),
                |state, mode, cx| state.set_gold_mode(mode, cx),
                cx,
            ))
            .child(overlay_setting(
                "Build advisor",
                OverlayControls {
                    on_screen: model.build_on_screen,
                    enabled: model.build,
                    mode: model.build_mode,
                    switch_id: "build-enabled",
                    mode_ids: ("build-always", "build-hold", "build-never"),
                },
                |state, enabled, cx| state.set_build_overlay_enabled(enabled, cx),
                |state, mode, cx| state.set_build_mode(mode, cx),
                cx,
            ))
            .child(overlay_setting(
                "Live benchmark",
                OverlayControls {
                    on_screen: model.benchmark_on_screen,
                    enabled: model.benchmark,
                    mode: model.benchmark_mode,
                    switch_id: "bench-enabled",
                    mode_ids: ("bench-always", "bench-hold", "bench-never"),
                },
                |state, enabled, cx| state.set_live_benchmark_overlay(enabled, cx),
                |state, mode, cx| state.set_benchmark_mode(mode, cx),
                cx,
            ))
            .child(overlay_setting(
                "Skill-up highlight",
                OverlayControls {
                    on_screen: model.skill_on_screen,
                    enabled: model.skill,
                    mode: model.skill_mode,
                    switch_id: "skill-enabled",
                    mode_ids: ("skill-always", "skill-hold", "skill-never"),
                },
                |state, enabled, cx| state.set_skill_overlay_enabled(enabled, cx),
                |state, mode, cx| state.set_skill_mode(mode, cx),
                cx,
            ))
            .child(overlay_setting(
                "Trinket reminder",
                OverlayControls {
                    on_screen: model.trinket_on_screen,
                    enabled: model.trinket,
                    mode: model.trinket_mode,
                    switch_id: "trinket-enabled",
                    mode_ids: ("trinket-always", "trinket-hold", "trinket-never"),
                },
                |state, enabled, cx| state.set_trinket_overlay_enabled(enabled, cx),
                |state, mode, cx| state.set_trinket_mode(mode, cx),
                cx,
            ))
            .child(shadcn::setting_row(
                "Live roster overlay",
                Some(t(
                    "Hold shows the roster while the shortcut is held. Toggle keeps it up. Alt+X is rejected.",
                )),
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(shadcn::keycap(model.live_hotkey.clone()))
                    .child(shadcn::button_sm_opts(
                        "live-hotkey-record",
                        if model.capturing {
                            "Press shortcut…"
                        } else {
                            "Record shortcut"
                        },
                        None,
                        ButtonVariant::Secondary,
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.live_hotkey_capture = true;
                            cx.notify();
                        }),
                    ))
                    .child(shadcn::button_sm_opts(
                        "live-hotkey-reset",
                        "Reset Ctrl+Shift+L",
                        None,
                        ButtonVariant::Secondary,
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |state, cx| {
                                state.set_live_hotkey(yumyum_core::HotkeyChord::default(), cx);
                            });
                        }),
                    ))
                    .child(live_mode_button("live-mode-hold", "Hold", model.live_overlay_mode == LiveOverlayMode::Hold, LiveOverlayMode::Hold, cx))
                    .child(live_mode_button("live-mode-toggle", "Toggle", model.live_overlay_mode == LiveOverlayMode::Toggle, LiveOverlayMode::Toggle, cx))
                    .child(live_mode_button("live-mode-never", "Never", model.live_overlay_mode == LiveOverlayMode::Never, LiveOverlayMode::Never, cx))
                    .child(shadcn::switch(
                        "live-overlay-enabled",
                        model.live_overlay,
                        cx.listener({
                            let enabled = model.live_overlay;
                            move |this, _, _, cx| {
                                this.state.update(cx, |state, cx| {
                                    state.set_live_overlay_enabled(!enabled, cx);
                                });
                            }
                        }),
                    )),
                false,
            ))
            .child(shadcn::setting_row(
                "Live win probability",
                None,
                shadcn::switch(
                    "live-win",
                    model.live_win,
                    cx.listener({
                        let enabled = model.live_win;
                        move |this, _, _, cx| {
                            this.state.update(cx, |state, cx| {
                                state.set_live_win_prob_overlay(!enabled, cx)
                            });
                        }
                    }),
                ),
                false,
            ))
            .child(shadcn::setting_row("Opacity", None, opacity_seg, false))
            .child(
                div()
                    .w_full()
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground())
                                    .child(t("Scoreboard alignment")),
                            )
                            .child(
                                div()
                                    .max_w(px(560.))
                                    .text_size(px(12.))
                                    .text_color(theme::muted_fg())
                                    .child(t(
                                        "Gold diff shows while holding Tab over League's scoreboard. Use Overlays preview or nudge the values if your HUD scale differs.",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(nudge_button(
                                "sb-scale-dn",
                                format!(
                                    "Scale {}% −",
                                    (model.scoreboard_scale * 100.0).round() as i32
                                ),
                                cx,
                                |state, cx| state.nudge_scoreboard_scale(-0.05, cx),
                            ))
                            .child(nudge_button("sb-scale-up", "Scale +5%", cx, |state, cx| {
                                state.nudge_scoreboard_scale(0.05, cx)
                            }))
                            .child(nudge_button(
                                "sb-y-dn",
                                format!("Y {}px ↑", model.scoreboard_offset_y),
                                cx,
                                |state, cx| state.nudge_scoreboard_y(-10, cx),
                            ))
                            .child(nudge_button("sb-y-up", "Y +10px ↓", cx, |state, cx| {
                                state.nudge_scoreboard_y(10, cx)
                            }))
                            .child(nudge_button(
                                "sb-step-dn",
                                format!("Row {:.0} −", model.scoreboard_row_step),
                                cx,
                                |state, cx| state.nudge_scoreboard_row_step(-2.0, cx),
                            ))
                            .child(nudge_button("sb-step-up", "Row +2", cx, |state, cx| {
                                state.nudge_scoreboard_row_step(2.0, cx)
                            }))
                            .child(nudge_button(
                                "sb-lx-dn",
                                format!("Blue X {:.0} ←", model.scoreboard_left_col_x),
                                cx,
                                |state, cx| state.nudge_scoreboard_left_x(-10.0, cx),
                            ))
                            .child(nudge_button("sb-lx-up", "Blue X →", cx, |state, cx| {
                                state.nudge_scoreboard_left_x(10.0, cx)
                            }))
                            .child(nudge_button(
                                "sb-rx-dn",
                                format!("Red X {:.0} ←", model.scoreboard_right_col_x),
                                cx,
                                |state, cx| state.nudge_scoreboard_right_x(-10.0, cx),
                            ))
                            .child(nudge_button("sb-rx-up", "Red X →", cx, |state, cx| {
                                state.nudge_scoreboard_right_x(10.0, cx)
                            }))
                            .child(shadcn::button_sm(
                                "sb-reset",
                                "Reset",
                                ButtonVariant::Ghost,
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| {
                                        state.reset_scoreboard_calibration(cx)
                                    });
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .pt(px(6.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground())
                                    .child(t("Skill-up alignment")),
                            )
                            .child(
                                div()
                                    .max_w(px(560.))
                                    .text_size(px(12.))
                                    .text_color(theme::muted_fg())
                                    .child(t(
                                        "The highlight sits on the Q W E R bar. Turn on Overlays preview, then nudge it until the box frames your spells.",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(nudge_button(
                                "sk-x-dn",
                                format!("X {}px ←", model.skill_bar_offset_x),
                                cx,
                                |state, cx| state.nudge_skill_bar_x(-8, cx),
                            ))
                            .child(nudge_button("sk-x-up", "X +8px →", cx, |state, cx| {
                                state.nudge_skill_bar_x(8, cx)
                            }))
                            .child(nudge_button(
                                "sk-y-dn",
                                format!("Y {}px ↑", model.skill_bar_offset_y),
                                cx,
                                |state, cx| state.nudge_skill_bar_y(-8, cx),
                            ))
                            .child(nudge_button("sk-y-up", "Y +8px ↓", cx, |state, cx| {
                                state.nudge_skill_bar_y(8, cx)
                            }))
                            .child(nudge_button(
                                "sk-scale-dn",
                                format!(
                                    "Scale {}% −",
                                    (model.skill_bar_scale * 100.0).round() as i32
                                ),
                                cx,
                                |state, cx| state.nudge_skill_bar_scale(-0.05, cx),
                            ))
                            .child(nudge_button("sk-scale-up", "Scale +5%", cx, |state, cx| {
                                state.nudge_skill_bar_scale(0.05, cx)
                            }))
                            .child(shadcn::button_sm(
                                "sk-reset",
                                "Reset",
                                ButtonVariant::Ghost,
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| {
                                        state.reset_skill_bar_calibration(cx)
                                    });
                                }),
                            )),
                    ),
            ),
    )
}

fn overlay_status_chip(on_screen: bool) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .font_family(theme::mono())
        .text_size(px(11.))
        .text_color(theme::muted_fg())
        .child(
            div()
                .w(px(6.))
                .h(px(6.))
                .rounded(px(999.))
                .bg(if on_screen {
                    theme::green_win()
                } else {
                    theme::subtle_fg()
                }),
        )
        .child(t(if on_screen { "On screen" } else { "Hidden" }))
        .into_any_element()
}

fn live_mode_button(
    id: &'static str,
    label: &'static str,
    selected: bool,
    mode: LiveOverlayMode,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::button_sm_opts(
        id,
        label,
        None,
        if selected {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        },
        false,
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.set_live_overlay_mode(mode, cx));
        }),
    )
}

struct OverlayControls {
    on_screen: bool,
    enabled: bool,
    mode: OverlayDisplayMode,
    switch_id: &'static str,
    mode_ids: (&'static str, &'static str, &'static str),
}

fn overlay_setting(
    title: &'static str,
    controls: OverlayControls,
    set_enabled: impl Fn(&mut AppState, bool, &mut Context<AppState>) + 'static + Copy,
    set_mode: impl Fn(&mut AppState, OverlayDisplayMode, &mut Context<AppState>) + 'static + Copy,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::setting_row(
        title,
        None,
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(10.))
            .child(overlay_status_chip(controls.on_screen))
            .child(overlay_mode_seg(
                controls.mode,
                controls.mode_ids,
                set_mode,
                cx,
            ))
            .child(shadcn::switch(
                controls.switch_id,
                controls.enabled,
                cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| set_enabled(state, !controls.enabled, cx));
                }),
            )),
        false,
    )
}

fn overlay_mode_seg(
    current: OverlayDisplayMode,
    ids: (&'static str, &'static str, &'static str),
    set_mode: impl Fn(&mut AppState, OverlayDisplayMode, &mut Context<AppState>) + 'static + Copy,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let modes = [
        (ids.0, OverlayDisplayMode::Always),
        (ids.1, OverlayDisplayMode::Hold),
        (ids.2, OverlayDisplayMode::Never),
    ];
    shadcn::segmented(false)
        .children(modes.into_iter().map(|(id, mode)| {
            shadcn::segment(
                id,
                overlay_mode_label(mode),
                mode == current,
                cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| set_mode(state, mode, cx));
                }),
            )
        }))
        .into_any_element()
}

fn auto_import_section(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let flash_seg = shadcn::segmented(false)
        .child(shadcn::segment(
            "flash-d",
            "D",
            !model.flash_on_f,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_flash_on_f(false, cx));
            }),
        ))
        .child(shadcn::segment(
            "flash-f",
            "F",
            model.flash_on_f,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_flash_on_f(true, cx));
            }),
        ));

    shadcn::section(
        "Auto-import",
        "When a champ-select build changes, YumBao writes only the pieces you enable: one rune page, the item set, and the current spell selection.",
        div()
            .flex()
            .flex_col()
            .child(shadcn::setting_row(
                "Auto Runes",
                None,
                shadcn::switch(
                    "auto-runes",
                    model.auto_runes,
                    cx.listener({
                        let on = model.auto_runes;
                        move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.set_auto_runes(!on, cx));
                        }
                    }),
                ),
                false,
            ))
            .child(shadcn::setting_row(
                "Auto Items",
                None,
                shadcn::switch(
                    "auto-items",
                    model.auto_items,
                    cx.listener({
                        let on = model.auto_items;
                        move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.set_auto_items(!on, cx));
                        }
                    }),
                ),
                false,
            ))
            .child(shadcn::setting_row(
                "Auto Spells",
                None,
                shadcn::switch(
                    "auto-spells",
                    model.auto_spells,
                    cx.listener({
                        let on = model.auto_spells;
                        move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.set_auto_spells(!on, cx));
                        }
                    }),
                ),
                false,
            ))
            .child(shadcn::setting_row("Flash key", None, flash_seg, true)),
    )
}

fn draft_assistant_section(
    model: &SettingsModel,
    matrix_url: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let refresh_label = if model.matrix_loading {
        "Refreshing…"
    } else {
        "Refresh from GitHub"
    };

    shadcn::section(
        "Draft Assistant",
        "Opens the Draft tab when champ select starts, and shows hovered champions before they lock. Suggestions use meta data, your mastery, and a 5v5 matrix when loaded.",
        div()
            .flex()
            .flex_col()
            .child(shadcn::setting_row(
                "Auto-switch to Draft",
                None,
                shadcn::switch(
                    "draft-auto-switch",
                    model.draft_auto_switch,
                    cx.listener({
                        let on = model.draft_auto_switch;
                        move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.set_draft_auto_switch(!on, cx));
                        }
                    }),
                ),
                false,
            ))
            .child(shadcn::setting_row(
                "Show hover picks",
                None,
                shadcn::switch(
                    "draft-show-hovers",
                    model.draft_show_hovers,
                    cx.listener({
                        let on = model.draft_show_hovers;
                        move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.set_draft_show_hovers(!on, cx));
                        }
                    }),
                ),
                false,
            ))
            .child(
                div()
                    .w_full()
                    .max_w(px(560.))
                    .pt(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground())
                            .child(t("5v5 matrix")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::muted_fg())
                            .child(t(model.matrix_status.clone())),
                    )
                    .when_some(model.matrix_source.clone(), |col, src| {
                        col.child(
                            div()
                                .font_family(theme::mono())
                                .text_size(px(11.))
                                .text_color(theme::subtle_fg())
                                .child(t(src)),
                        )
                    })
                    .when_some(model.matrix_note.clone(), |col, note| {
                        let warn = note.starts_with("Couldn't");
                        col.child(
                            div()
                                .text_size(px(12.))
                                .text_color(if warn {
                                    theme::amber_warn()
                                } else {
                                    theme::muted_fg()
                                })
                                .child(t(note)),
                        )
                    })
                    .child(matrix_url)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(shadcn::button_sm(
                                "draft-matrix-save-url",
                                "Save URL",
                                ButtonVariant::Primary,
                                cx.listener(|this, _, _, cx| {
                                    let url = this.matrix_url_input.read(cx).content().to_string();
                                    this.state.update(cx, |state, cx| {
                                        state.set_draft_matrix_url(url, cx)
                                    });
                                    let stored =
                                        this.state.read(cx).config.draft_matrix_url.clone();
                                    this.matrix_url_input.update(cx, |input, cx| {
                                        if input.content() != stored {
                                            input.set_text_silent(stored, cx);
                                        }
                                    });
                                }),
                            ))
                            .child(shadcn::button_sm(
                                "draft-matrix-import",
                                "Import .json.gz",
                                ButtonVariant::Secondary,
                                cx.listener(|this, _, _, cx| {
                                    this.state
                                        .update(cx, |state, cx| state.import_draft_matrix_file(cx));
                                }),
                            ))
                            .child(shadcn::button_sm_opts(
                                "draft-matrix-refresh",
                                refresh_label,
                                None,
                                ButtonVariant::Secondary,
                                model.matrix_loading,
                                cx.listener(|this, _, _, cx| {
                                    this.state
                                        .update(cx, |state, cx| state.refresh_draft_matrix(cx));
                                }),
                            ))
                            .when(model.matrix_loaded, |row| {
                                row.child(shadcn::button_sm(
                                    "draft-matrix-clear",
                                    "Clear",
                                    ButtonVariant::Ghost,
                                    cx.listener(|this, _, _, cx| {
                                        this.state
                                            .update(cx, |state, cx| state.clear_draft_matrix(cx));
                                    }),
                                ))
                            }),
                    ),
            ),
    )
}

fn post_game_section(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::section(
        "Post-Game",
        "Opens the Post-Game tab when a League match ends, with the scoreboard and the ranked LP change.",
        shadcn::setting_row(
            "Auto-open on End of Game",
            None,
            shadcn::switch(
                "post-game-auto-switch",
                model.post_game_auto_switch,
                cx.listener({
                    let on = model.post_game_auto_switch;
                    move |this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.set_post_game_auto_switch(!on, cx));
                    }
                }),
            ),
            true,
        ),
    )
}

fn footer(connected: bool) -> AnyElement {
    let conn = if connected {
        "Connected to League Client"
    } else {
        "Waiting for League"
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(shadcn::separator())
        .child(
            div()
                .py(px(16.))
                .text_size(px(11.))
                .text_color(theme::subtle_fg())
                .child(t(format!("YumBao Desktop App · Windows x64 · {conn}"))),
        )
        .into_any_element()
}

fn nudge_button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    cx: &mut Context<MainWindowView>,
    apply: impl Fn(&mut AppState, &mut Context<AppState>) + 'static + Copy,
) -> AnyElement {
    shadcn::button_sm(
        id,
        label,
        ButtonVariant::Secondary,
        cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| apply(state, cx));
        }),
    )
}
