use gpui::{AnyElement, Context, CursorStyle, Entity, div, prelude::*, px, rgb};
use yumyum_core::{DataSourceMode, OverlayDisplayMode, ProfileLossColor, ProfileWinColor, ThemeId};

use crate::state::AppState;
use crate::theme;
use crate::ui::format::{data_source_label, overlay_mode_label};
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn;
use crate::ui::text_input::TextInput;
use crate::ui::widgets::{card, muted, pill_button, section_label, t};
use crate::update::{self, UpdatePhase};

pub fn settings_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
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
            live_win: state.config.show_live_win_prob_overlay,
            live_benchmark: state.config.show_live_benchmark_overlay,
            skill_trinket: state.config.show_skill_trinket_overlay,
            auto_runes: state.config.auto_import_runes,
            auto_items: state.config.auto_import_items,
            auto_spells: state.config.auto_import_spells,
            flash_on_f: state.config.flash_on_f,
            draft_auto_switch: state.config.draft_auto_switch,
            draft_show_hovers: state.config.draft_show_hover_picks,
            matrix_status: state.draft_matrix_status_line(),
            matrix_note: state.draft_matrix_note.clone(),
            matrix_source: state.draft_matrix_source.clone(),
            matrix_loaded: state.draft_matrix.is_some(),
            matrix_loading: state.draft_matrix_loading,
            post_game_auto_switch: state.config.post_game_auto_switch,
            status: state.settings_status.clone(),
            update: state.update_phase.clone(),
        }
    };
    div()
        .flex()
        .flex_col()
        .size_full()
        .gap(px(12.))
        .id("settings-scroll")
        .overflow_y_scroll()
        .child(updates_card(&model, cx))
        .child(theme_card(model.theme, cx))
        .child(profile_colors_card(
            model.profile_win_color,
            model.profile_loss_color,
            cx,
        ))
        .child(source_card(
            &model,
            view.api_key_input.clone(),
            view.yumyum_api_url_input.clone(),
            view.analytics_url_input.clone(),
            cx,
        ))
        .child(performance_card(&model, cx))
        .child(overlay_card(&model, cx))
        .child(import_card(&model, cx))
        .child(draft_card(&model, view.matrix_url_input.clone(), cx))
        .child(post_game_card(&model, cx))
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
    live_win: bool,
    live_benchmark: bool,
    skill_trinket: bool,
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
}

fn updates_card(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let summary = update::phase_summary(&model.update);
    let failed = update::phase_failed(&model.update);
    let can_install = update::phase_can_install(&model.update);
    let check_label = match &model.update {
        UpdatePhase::Checking { .. } => "Checking",
        UpdatePhase::Downloading(_) => "Downloading",
        _ => "Check for updates",
    };
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("UPDATES"))
        .child(muted(
            "Compares this program with the latest Windows build on GitHub, then replaces it and restarts.",
        ))
        .child(muted("github.com/ItsYuma/yumyum-gg"))
        .child(t(format!("This build   {}", update::version_label())))
        .child(
            div()
                .text_sm()
                .text_color(if failed {
                    theme::amber_warn()
                } else if update::phase_highlight(&model.update) {
                    theme::gold_accent()
                } else {
                    theme::text_primary()
                })
                .child(t(summary)),
        )
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .child(pill_button(
                    "check-updates",
                    check_label,
                    !can_install,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.check_for_updates(false, cx));
                    }),
                ))
                .when(can_install, |row| {
                    row.child(pill_button(
                        "install-update",
                        "Update and restart",
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.install_update(cx));
                        }),
                    ))
                })
                .child(pill_button(
                    "open-github-releases",
                    "View on GitHub",
                    false,
                    cx.listener(|this, _, _, cx| {
                        if let Err(message) = update::open_release_page() {
                            this.state
                                .update(cx, |state, cx| state.note_update_error(message, cx));
                        }
                    }),
                )),
        )
        .into_any_element()
}

fn theme_card(active: ThemeId, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .child(
            shadcn::card_header()
                .child(shadcn::card_title("Color Theme"))
                .child(shadcn::card_description(
                    "Choose the colors used in the window and overlays.",
                )),
        )
        .child(shadcn::card_content().child(shadcn::theme_switcher("settings-theme", active, cx)))
        .into_any_element()
}

fn profile_colors_card(
    active_win: ProfileWinColor,
    active_loss: ProfileLossColor,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::card()
        .child(
            shadcn::card_header()
                .child(shadcn::card_title("Profile Match Colors"))
                .child(shadcn::card_description(
                    "Choose the win and loss accent colors displayed on summoner profiles.",
                )),
        )
        .child(
            shadcn::card_content()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(section_label("WIN COLOR"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.))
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
                        .gap(px(6.))
                        .child(section_label("LOSS COLOR"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.))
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
        .into_any_element()
}

fn color_swatch_pill(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    swatch_hex: u32,
    selected: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let swatch = rgb(swatch_hex);
    div()
        .id(id)
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(if selected { swatch } else { rgb(p.border) })
        .bg(if selected {
            theme::with_alpha(swatch_hex, 0.16)
        } else {
            rgb(p.secondary)
        })
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor(CursorStyle::PointingHand)
        .text_xs()
        .font_weight(if selected {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::MEDIUM
        })
        .text_color(if selected {
            rgb(p.foreground)
        } else {
            rgb(p.muted_foreground)
        })
        .hover(|style| style.bg(rgb(p.accent)))
        .on_click(on_click)
        .child(div().w(px(9.)).h(px(9.)).rounded(px(999.)).bg(swatch))
        .child(t(label))
        .into_any_element()
}

fn source_card(
    model: &SettingsModel,
    api_key: Entity<TextInput>,
    yumyum_api_url: Entity<TextInput>,
    analytics_url: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("DATA SOURCE"))
        .child(muted(
            "Champion icons and items come from Riot for each patch. Hybrid uses the YumYum API when a URL is set, then a Riot key, then OP.GG. YumYum API mode uses your API or an Analytics CDN and does not call OP.GG. Builds stay cached for 24 hours and profiles for 15 minutes.",
        ))
        .child(muted(
            "An Analytics CDN serves meta.json.gz, builds.json.gz, and matchups.json.gz from yumyum-collector --export-dir.",
        ))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .child(mode_button("mode-hybrid", DataSourceMode::Hybrid, model.mode, cx))
                .child(mode_button(
                    "mode-yumyum",
                    DataSourceMode::YumyumApiOnly,
                    model.mode,
                    cx,
                ))
                .child(mode_button(
                    "mode-riot",
                    DataSourceMode::RiotOfficialOnly,
                    model.mode,
                    cx,
                ))
                .child(mode_button(
                    "mode-opgg",
                    DataSourceMode::OpggMcpOnly,
                    model.mode,
                    cx,
                )),
        )
        .child(muted(source_status(model)))
        .child(section_label("RIOT API KEY"))
        .child(api_key)
        .child(section_label("YUMYUM API URL"))
        .child(yumyum_api_url)
        .child(section_label("ANALYTICS CDN URL (OPTIONAL)"))
        .child(analytics_url)
        .child(
            div().flex().items_center().gap(px(8.)).child(pill_button(
                "save-settings",
                "Save",
                true,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.save_settings(cx));
                }),
            )),
        )
        .when(model.status.is_some(), |this| {
            this.child(
                div()
                    .text_sm()
                    .text_color(theme::gold_accent())
                    .child(t(model.status.clone().unwrap_or_default())),
            )
        })
        .into_any_element()
}

fn source_status(model: &SettingsModel) -> String {
    let api = if model.yumyum_api {
        "YumYum API connected"
    } else {
        "YumYum API off"
    };
    let cdn = if model.yumyum_analytics {
        "Analytics CDN set"
    } else {
        "Analytics CDN off"
    };
    let key = if model.key_set {
        "Riot key saved"
    } else {
        "no Riot key saved"
    };
    format!(
        "Active route: {} · {} · {} · {}",
        data_source_label(model.mode),
        api,
        cdn,
        key
    )
}

fn mode_button(
    id: &'static str,
    mode: DataSourceMode,
    current: DataSourceMode,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    pill_button(
        id,
        data_source_label(mode),
        mode == current,
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.set_data_source(mode, cx));
        }),
    )
}

fn performance_card(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("PERFORMANCE"))
        .child(muted(
            "In a game, the main window closes so it stays out of the way. The screen updates only when something changes.",
        ))
        .child(pill_button(
            "hibernate-toggle",
            if model.hibernate {
                "Hibernate Main Window In-Game"
            } else {
                "Keep Main Window Open In-Game"
            },
            model.hibernate,
            cx.listener(move |this, _, _, cx| {
                let enabled = !this.state.read(cx).config.hibernate_main_window_in_game;
                this.state
                    .update(cx, |state, cx| state.set_hibernate(enabled, cx));
            }),
        ))
        .child(section_label("LCD POLL"))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(poll_button("poll-200", 200, model.poll, cx))
                .child(poll_button("poll-250", 250, model.poll, cx))
                .child(poll_button("poll-500", 500, model.poll, cx)),
        )
        .child(
            card()
                .bg(theme::canvas())
                .child(section_label("OVERLAY"))
                .child(t(format!("Overlay updates  {}", model.repaints)))
                .child(muted(
                    "Idle cost stays at 0%. A count is added only while an overlay is on screen.",
                )),
        )
        .into_any_element()
}

fn poll_button(
    id: &'static str,
    millis: u64,
    current: u64,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    pill_button(
        id,
        format!("{millis}ms"),
        millis == current,
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.set_poll_interval(millis, cx));
        }),
    )
}

fn overlay_card(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("OVERLAYS"))
        .child(muted(
            "Gold diff is Ctrl+G. Build advisor is Ctrl+K. Hold Tab samples the scoreboard key without eating it. Ctrl+Shift+Y brings the desktop window back.",
        ))
        .child(toggle_line(
            "overlays-master",
            "Overlays",
            model.overlays,
            cx,
            |state, enabled, cx| state.set_overlays_enabled(enabled, cx),
        ))
        .child(toggle_line(
            "gold-enabled",
            "Gold Diff",
            model.gold,
            cx,
            |state, enabled, cx| state.set_gold_enabled(enabled, cx),
        ))
        .child(mode_row(model.gold_mode, true, cx))
        .child(muted(if model.gold_on_screen {
            "Gold diff is on screen"
        } else {
            "Gold diff is hidden"
        }))
        .child(toggle_line(
            "build-enabled",
            "Build Advisor",
            model.build,
            cx,
            |state, enabled, cx| state.set_build_overlay_enabled(enabled, cx),
        ))
        .child(mode_row(model.build_mode, false, cx))
        .child(muted(if model.build_on_screen {
            "Build advisor is on screen"
        } else {
            "Build advisor is hidden"
        }))
        .child(toggle_line(
            "live-win",
            "Live win probability",
            model.live_win,
            cx,
            |state, enabled, cx| state.set_live_win_prob_overlay(enabled, cx),
        ))
        .child(toggle_line(
            "live-bench",
            "Live perf benchmark",
            model.live_benchmark,
            cx,
            |state, enabled, cx| state.set_live_benchmark_overlay(enabled, cx),
        ))
        .child(toggle_line(
            "live-skill",
            "Skill-up & trinket hints",
            model.skill_trinket,
            cx,
            |state, enabled, cx| state.set_skill_trinket_overlay(enabled, cx),
        ))
        .child(section_label("OPACITY"))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(opacity_button("op-75", 0.75, model.opacity, cx))
                .child(opacity_button("op-85", 0.85, model.opacity, cx))
                .child(opacity_button("op-92", 0.92, model.opacity, cx))
                .child(opacity_button("op-100", 1.0, model.opacity, cx)),
        )
        .child(section_label("SCOREBOARD ALIGNMENT"))
        .child(muted(
            "Gold diff shows while holding Tab over League's scoreboard. Use Preview Overlays or nudge values if your HUD scale differs.",
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .child(nudge_button(
                    "sb-scale-dn",
                    format!("Scale {}%  −", (model.scoreboard_scale * 100.0).round() as i32),
                    cx,
                    |state, cx| state.nudge_scoreboard_scale(-0.05, cx),
                ))
                .child(nudge_button(
                    "sb-scale-up",
                    "Scale +5%",
                    cx,
                    |state, cx| state.nudge_scoreboard_scale(0.05, cx),
                ))
                .child(nudge_button(
                    "sb-y-dn",
                    format!("Y {}px  ↑", model.scoreboard_offset_y),
                    cx,
                    |state, cx| state.nudge_scoreboard_y(-10, cx),
                ))
                .child(nudge_button("sb-y-up", "Y +10px ↓", cx, |state, cx| {
                    state.nudge_scoreboard_y(10, cx)
                }))
                .child(nudge_button(
                    "sb-step-dn",
                    format!("Row {:.0}  −", model.scoreboard_row_step),
                    cx,
                    |state, cx| state.nudge_scoreboard_row_step(-2.0, cx),
                ))
                .child(nudge_button("sb-step-up", "Row +2", cx, |state, cx| {
                    state.nudge_scoreboard_row_step(2.0, cx)
                }))
                .child(nudge_button(
                    "sb-lx-dn",
                    format!("Blue X {:.0}  ←", model.scoreboard_left_col_x),
                    cx,
                    |state, cx| state.nudge_scoreboard_left_x(-10.0, cx),
                ))
                .child(nudge_button("sb-lx-up", "Blue X →", cx, |state, cx| {
                    state.nudge_scoreboard_left_x(10.0, cx)
                }))
                .child(nudge_button(
                    "sb-rx-dn",
                    format!("Red X {:.0}  ←", model.scoreboard_right_col_x),
                    cx,
                    |state, cx| state.nudge_scoreboard_right_x(-10.0, cx),
                ))
                .child(nudge_button("sb-rx-up", "Red X →", cx, |state, cx| {
                    state.nudge_scoreboard_right_x(10.0, cx)
                }))
                .child(nudge_button("sb-reset", "Reset", cx, |state, cx| {
                    state.reset_scoreboard_calibration(cx)
                })),
        )
        .into_any_element()
}

fn toggle_line(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    cx: &mut Context<MainWindowView>,
    apply: impl Fn(&mut AppState, bool, &mut Context<AppState>) + 'static + Copy,
) -> AnyElement {
    pill_button(
        id,
        if enabled {
            format!("{label} on")
        } else {
            format!("{label} off")
        },
        enabled,
        cx.listener(move |this, _, _, cx| {
            let next = !enabled;
            this.state.update(cx, |state, cx| apply(state, next, cx));
        }),
    )
}

fn mode_row(
    current: OverlayDisplayMode,
    gold: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let (always, hold, never) = if gold {
        ("gold-always", "gold-hold", "gold-never")
    } else {
        ("build-always", "build-hold", "build-never")
    };
    div()
        .flex()
        .gap(px(6.))
        .child(mode_choice(
            always,
            OverlayDisplayMode::Always,
            current,
            gold,
            cx,
        ))
        .child(mode_choice(
            hold,
            OverlayDisplayMode::Hold,
            current,
            gold,
            cx,
        ))
        .child(mode_choice(
            never,
            OverlayDisplayMode::Never,
            current,
            gold,
            cx,
        ))
        .into_any_element()
}

fn mode_choice(
    id: &'static str,
    mode: OverlayDisplayMode,
    current: OverlayDisplayMode,
    gold: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    pill_button(
        id,
        overlay_mode_label(mode),
        mode == current,
        cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| {
                if gold {
                    state.set_gold_mode(mode, cx);
                } else {
                    state.set_build_mode(mode, cx);
                }
            });
        }),
    )
}

fn opacity_button(
    id: &'static str,
    opacity: f32,
    current: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    pill_button(
        id,
        format!("{}%", (opacity * 100.0).round() as u32),
        (opacity - current).abs() < 0.01,
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.set_opacity(opacity, cx));
        }),
    )
}

fn import_card(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("LCU AUTO-IMPORT"))
        .child(muted(
            "When a champ-select build changes, Bao.gg writes only the pieces you enable: one rune page, the item set, and the current spell selection.",
        ))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .child(bool_toggle("auto-runes", "Auto Runes", model.auto_runes, cx, |state, on, cx| {
                    state.set_auto_runes(on, cx);
                }))
                .child(bool_toggle("auto-items", "Auto Items", model.auto_items, cx, |state, on, cx| {
                    state.set_auto_items(on, cx);
                }))
                .child(bool_toggle(
                    "auto-spells",
                    "Auto Spells",
                    model.auto_spells,
                    cx,
                    |state, on, cx| state.set_auto_spells(on, cx),
                ))
                .child(bool_toggle(
                    "flash-slot",
                    if model.flash_on_f {
                        "Flash on F"
                    } else {
                        "Flash on D"
                    },
                    model.flash_on_f,
                    cx,
                    |state, on, cx| state.set_flash_on_f(on, cx),
                )),
        )
        .into_any_element()
}

fn draft_card(
    model: &SettingsModel,
    matrix_url: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let refresh_label = if model.matrix_loading {
        "Refreshing"
    } else {
        "Refresh from GitHub"
    };
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("DRAFT ASSISTANT"))
        .child(muted(
            "Opens the Draft tab when champ select starts, and shows hovered champions before they lock. Suggestions use meta data, your mastery, and a 5v5 matrix when one is loaded.",
        ))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .child(bool_toggle(
                    "draft-auto-switch",
                    "Auto-switch to Draft",
                    model.draft_auto_switch,
                    cx,
                    |state, on, cx| state.set_draft_auto_switch(on, cx),
                ))
                .child(bool_toggle(
                    "draft-show-hovers",
                    "Show Hover Picks",
                    model.draft_show_hovers,
                    cx,
                    |state, on, cx| state.set_draft_show_hovers(on, cx),
                )),
        )
        .child(section_label("5v5 MATRIX"))
        .child(
            div()
                .text_sm()
                .text_color(theme::text_primary())
                .child(t(model.matrix_status.clone())),
        )
        .when(model.matrix_source.is_some(), |card| {
            card.child(muted(model.matrix_source.clone().unwrap_or_default()))
        })
        .when(model.matrix_note.is_some(), |card| {
            let note = model.matrix_note.clone().unwrap_or_default();
            let warn = note.starts_with("Couldn't");
            card.child(
                div()
                    .text_sm()
                    .text_color(if warn {
                        theme::amber_warn()
                    } else {
                        theme::text_muted()
                    })
                    .child(t(note)),
            )
        })
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .child(pill_button(
                    "draft-matrix-refresh",
                    refresh_label,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.refresh_draft_matrix(cx));
                    }),
                ))
                .child(pill_button(
                    "draft-matrix-import",
                    "Import .json.gz",
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.import_draft_matrix_file(cx));
                    }),
                ))
                .when(model.matrix_loaded, |row| {
                    row.child(pill_button(
                        "draft-matrix-clear",
                        "Clear",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.clear_draft_matrix(cx));
                        }),
                    ))
                }),
        )
        .child(matrix_url)
        .child(pill_button(
            "draft-matrix-save-url",
            "Save URL",
            false,
            cx.listener(|this, _, _, cx| {
                let url = this.matrix_url_input.read(cx).content().to_string();
                this.state
                    .update(cx, |state, cx| state.set_draft_matrix_url(url, cx));
                let stored = this.state.read(cx).config.draft_matrix_url.clone();
                this.matrix_url_input.update(cx, |input, cx| {
                    if input.content() != stored {
                        input.set_text_silent(stored, cx);
                    }
                });
            }),
        ))
        .into_any_element()
}

fn post_game_card(model: &SettingsModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label("POST-GAME"))
        .child(muted(
            "Opens the Post-Game tab when a League match ends, with the scoreboard and the ranked LP change.",
        ))
        .child(bool_toggle(
            "post-game-auto-switch",
            "Auto-open on End of Game",
            model.post_game_auto_switch,
            cx,
            |state, on, cx| state.set_post_game_auto_switch(on, cx),
        ))
        .into_any_element()
}

fn bool_toggle(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    cx: &mut Context<MainWindowView>,
    apply: impl Fn(&mut AppState, bool, &mut Context<AppState>) + 'static + Copy,
) -> AnyElement {
    toggle_line(id, label, enabled, cx, apply)
}

fn nudge_button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    cx: &mut Context<MainWindowView>,
    apply: impl Fn(&mut AppState, &mut Context<AppState>) + 'static + Copy,
) -> AnyElement {
    pill_button(
        id,
        label,
        false,
        cx.listener(move |this, _, _, cx| {
            this.state.update(cx, |state, cx| apply(state, cx));
        }),
    )
}
