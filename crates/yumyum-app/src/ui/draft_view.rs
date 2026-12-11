//! Champ-select draft assistant.
//!
//! Live sessions come from the League client. Outside champ select the same screen
//! runs a local sandbox so the radar, suggestions, and post-lock build can be reviewed
//! without a game.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, Entity, ObjectFit, Window, div, img, prelude::*,
    px, rgb,
};
use yumyum_core::{
    ChampionBuild, DraftAnalysis, DraftQuestion, DraftSeatView, DraftStage, DraftSuggestion, Role,
};

use crate::icons::{IconKey, IconStore};
use crate::state::{AppState, ImportRequest};
use crate::theme;
use crate::ui::charts::{draft_radar_chart, win_probability_track};
use crate::ui::main_window::MainWindowView;
use crate::ui::names::{rune_name, rune_style_name, summoner_spell_name};
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::text_input::TextInput;
use crate::ui::widgets::t;

pub fn draft_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        DraftModel::from_state(&state)
    };
    let search = view.draft_search_input.clone();
    div()
        .id("draft-scroll")
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .gap(px(12.))
        .overflow_y_scroll()
        .overflow_x_hidden()
        .child(header(&model, cx))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .min_w(px(0.))
                .w_full()
                .gap(px(12.))
                .child(left_column(&model, search, cx))
                .child(right_column(&model, cx)),
        )
        .into_any_element()
}

struct Face {
    id: u32,
    name: String,
    path: Option<PathBuf>,
}

struct DraftModel {
    live: bool,
    sandbox: bool,
    aram: bool,
    stage: DraftStage,
    question: DraftQuestion,
    queue: String,
    timer_fraction: Option<f32>,
    timer_seconds: Option<u64>,
    role: Role,
    analysis: Option<DraftAnalysis>,
    meta_loading: bool,
    meta_error: Option<String>,
    status: Option<String>,
    import_status: Option<String>,
    off_meta: bool,
    pool_only: bool,
    min_mastery: u8,
    build: Option<ChampionBuild>,
    build_loading: bool,
    build_error: Option<String>,
    bench: Vec<Face>,
    faces: Vec<(u32, Face)>,
    icons: IconStore,
}

impl DraftModel {
    fn from_state(state: &AppState) -> Self {
        let analysis = state.current_draft_analysis();
        let board = state.draft_board();
        let question = state.draft_question_now();
        let role = state
            .draft_role_override
            .filter(|role| {
                matches!(
                    role,
                    Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
                )
            })
            .or_else(|| board.map(|board| board.local_role))
            .unwrap_or(Role::Mid);
        let (timer_fraction, timer_seconds) = board
            .and_then(|board| board.timer.as_ref())
            .map(|timer| {
                let left = if timer.epoch_ms == 0 {
                    timer.adjusted_time_left_ms
                } else {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_millis() as u64)
                        .unwrap_or(timer.epoch_ms);
                    timer
                        .adjusted_time_left_ms
                        .saturating_sub(now.saturating_sub(timer.epoch_ms))
                };
                let fraction = if timer.total_time_ms == 0 {
                    0.0
                } else {
                    left as f32 / timer.total_time_ms as f32
                };
                (fraction.clamp(0.0, 1.0), left / 1000)
            })
            .map(|(fraction, seconds)| (Some(fraction), Some(seconds)))
            .unwrap_or((None, None));
        let mut faces = Vec::new();
        let mut remember = |id: u32, name: &str| {
            if id == 0 || faces.iter().any(|(existing, _)| *existing == id) {
                return;
            }
            faces.push((id, face(state, id, name)));
        };
        if let Some(analysis) = &analysis {
            for seat in analysis
                .allies
                .seats
                .iter()
                .chain(analysis.enemies.seats.iter())
            {
                remember(seat.champion_id, &seat.champion_name);
            }
            for id in analysis
                .allies
                .bans
                .iter()
                .chain(analysis.enemies.bans.iter())
            {
                remember(*id, "");
            }
            for suggestion in &analysis.suggestions {
                remember(suggestion.champion_id, &suggestion.champion_name);
            }
            remember(analysis.spotlight.local_id, &analysis.spotlight.local_name);
            remember(analysis.spotlight.enemy_id, &analysis.spotlight.enemy_name);
        }
        let bench = board
            .map(|board| {
                board
                    .bench
                    .iter()
                    .copied()
                    .filter(|id| *id != 0)
                    .map(|id| {
                        remember(id, "");
                        face(state, id, "")
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            live: state.draft_is_live(),
            sandbox: state.draft_sandbox,
            aram: analysis.as_ref().is_some_and(|analysis| analysis.aram)
                || board.is_some_and(|board| board.queue.is_aram()),
            stage: board
                .map(yumyum_core::draft_stage)
                .unwrap_or(DraftStage::Idle),
            question,
            queue: board
                .map(|board| board.queue.label().to_string())
                .unwrap_or_else(|| "Draft".to_string()),
            timer_fraction,
            timer_seconds,
            role,
            analysis,
            meta_loading: state.draft_meta_loading,
            meta_error: state.draft_meta_error.clone(),
            status: state.draft_status.clone(),
            import_status: state.import_status.clone(),
            off_meta: state.draft_off_meta,
            pool_only: state.draft_pool_only,
            min_mastery: state.config.draft_min_mastery,
            build: state
                .available_builds
                .get(state.selected_build_idx)
                .cloned(),
            build_loading: state.build_loading,
            build_error: state.build_error.clone(),
            bench,
            faces,
            icons: state.icons.clone(),
        }
    }

    fn face(&self, id: u32) -> Face {
        self.faces
            .iter()
            .find(|(existing, _)| *existing == id)
            .map(|(_, face)| Face {
                id: face.id,
                name: face.name.clone(),
                path: face.path.clone(),
            })
            .unwrap_or(Face {
                id,
                name: if id == 0 {
                    String::new()
                } else {
                    format!("Champion {id}")
                },
                path: None,
            })
    }
}

fn face(state: &AppState, id: u32, name: &str) -> Face {
    let catalog = state
        .champ_catalog
        .read()
        .unwrap_or_else(|err| err.into_inner());
    let resolved = if name.is_empty() {
        catalog.name(id).to_string()
    } else {
        name.to_string()
    };
    let path = crate::icons::resolve_champion_key(&catalog, id, &resolved)
        .and_then(|key| state.icons.path(&IconKey::Champion(key)));
    Face {
        id,
        name: if resolved == "Unknown" && id != 0 {
            format!("Champion {id}")
        } else {
            resolved
        },
        path,
    }
}

fn header(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let phase = phase_copy(model);
    let seconds = model.timer_seconds;
    let fraction = model.timer_fraction;
    div()
        .bg(theme::card_bg())
        .text_color(theme::card_fg())
        .border_1()
        .border_color(theme::border())
        .rounded(px(10.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .child(
            div()
                .h(px(42.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w(px(0.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .overflow_hidden()
                        .child(shadcn::badge(phase, phase_badge(model)))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .whitespace_nowrap()
                                .child(t(model.queue.clone())),
                        )
                        .when(model.live, |row| {
                            row.child(shadcn::badge("LIVE", BadgeVariant::Positive))
                        })
                        .when(model.sandbox && !model.live, |row| {
                            row.child(shadcn::badge("SANDBOX", BadgeVariant::Warning))
                        })
                        .when(seconds.is_some(), |row| {
                            row.child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::gold_accent())
                                    .whitespace_nowrap()
                                    .child(t(format!("{}s", seconds.unwrap_or(0)))),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.))
                        .child(role_pills(model, cx))
                        .child(mode_pills(model, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.))
                        .child(shadcn::button(
                            "draft-refresh",
                            if model.meta_loading {
                                "Syncing"
                            } else {
                                "Refresh"
                            },
                            ButtonVariant::Outline,
                            cx.listener(|this, _, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.refresh_draft_meta(cx));
                            }),
                        ))
                        .when(!model.live, |row| {
                            row.child(shadcn::button(
                                "draft-sandbox",
                                "Sandbox",
                                if model.sandbox {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Secondary
                                },
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.toggle_sandbox(cx));
                                }),
                            ))
                            .when(model.sandbox, |row| {
                                row.child(shadcn::button(
                                    "draft-reset",
                                    "Reset",
                                    ButtonVariant::Outline,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.update(cx, |state, cx| state.reset_sandbox(cx));
                                    }),
                                ))
                            })
                        }),
                ),
        )
        .when(
            model.meta_error.is_some() || model.status.is_some(),
            |card| card.child(status_banner(model)),
        )
        .when(fraction.is_some(), |card| {
            card.child(timer_bar(fraction.unwrap_or(0.0)))
        })
        .into_any_element()
}

fn status_banner(model: &DraftModel) -> AnyElement {
    div()
        .px(px(12.))
        .py(px(4.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w(px(0.))
        .when(model.meta_error.is_some(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(theme::destructive())
                    .child(t(format!(
                        "OP.GG meta · {}",
                        model.meta_error.clone().unwrap_or_default()
                    ))),
            )
        })
        .when(model.status.is_some(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(theme::gold_accent())
                    .child(t(model.status.clone().unwrap_or_default())),
            )
        })
        .into_any_element()
}

fn timer_bar(fraction: f32) -> AnyElement {
    let fraction = fraction.clamp(0.0, 1.0);
    div()
        .h(px(3.))
        .w_full()
        .flex()
        .bg(theme::secondary())
        .child(
            div()
                .h_full()
                .flex_grow((fraction * 100.0).max(0.01))
                .bg(theme::gold_accent()),
        )
        .child(
            div()
                .h_full()
                .flex_grow(((1.0 - fraction) * 100.0).max(0.01)),
        )
        .into_any_element()
}

fn phase_copy(model: &DraftModel) -> &'static str {
    match model.question {
        DraftQuestion::Ban => "BAN",
        DraftQuestion::Build => "LOCKED",
        DraftQuestion::Pick => match model.stage {
            DraftStage::Locked => "LOCKED",
            DraftStage::Ban => "BAN",
            DraftStage::Idle if model.analysis.is_none() && !model.live => "DRAFT",
            _ => "PICK",
        },
    }
}

fn phase_badge(model: &DraftModel) -> BadgeVariant {
    match model.question {
        DraftQuestion::Ban => BadgeVariant::Destructive,
        DraftQuestion::Build => BadgeVariant::Positive,
        DraftQuestion::Pick => BadgeVariant::Default,
    }
}

fn role_pills(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if model.aram {
        return div()
            .child(shadcn::badge("ARAM", BadgeVariant::Secondary))
            .into_any_element();
    }
    shadcn::tabs_list()
        .children(Role::LANES.into_iter().enumerate().map(|(index, role)| {
            shadcn::tabs_trigger(
                ("draft-role", index),
                role.short_label(),
                model.role == role,
                cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.set_draft_role(role, cx));
                }),
            )
        }))
        .into_any_element()
}

fn mode_pills(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let modes = [
        (DraftQuestion::Pick, "Pick"),
        (DraftQuestion::Ban, "Ban"),
        (DraftQuestion::Build, "Build"),
    ];
    shadcn::tabs_list()
        .children(
            modes
                .into_iter()
                .enumerate()
                .map(|(index, (question, label))| {
                    shadcn::tabs_trigger(
                        ("draft-mode", index),
                        label,
                        model.question == question,
                        cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.set_draft_question(question, cx));
                        }),
                    )
                }),
        )
        .into_any_element()
}

fn left_column(
    model: &DraftModel,
    search: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w(gpui::relative(0.36))
        .min_w(px(330.))
        .max_w(px(420.))
        .flex_shrink_0()
        .min_h(px(0.))
        .overflow_x_hidden()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(filter_strip(model, search, cx))
        .child(if model.question == DraftQuestion::Build {
            build_panel(model, cx)
        } else {
            suggestion_column(model, cx)
        })
        .into_any_element()
}

fn filter_strip(
    model: &DraftModel,
    search: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let floors = [(0_u8, "All"), (3, "M3+"), (5, "M5+"), (7, "M7+")];
    let pool_label = if model.question == DraftQuestion::Ban {
        "My Bans"
    } else {
        "My Pool"
    };
    shadcn::card()
        .p(px(8.))
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(search)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_w(px(0.))
                .overflow_x_hidden()
                .children(
                    floors
                        .into_iter()
                        .enumerate()
                        .map(|(index, (level, label))| {
                            filter_chip(
                                ("draft-mastery", index),
                                label,
                                model.min_mastery == level,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |state, cx| {
                                        state.set_draft_min_mastery(level, cx)
                                    });
                                }),
                            )
                        }),
                )
                .child(filter_chip(
                    "draft-off-meta",
                    "Off-Meta",
                    model.off_meta,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            let next = !state.draft_off_meta;
                            state.set_draft_off_meta(next, cx);
                        });
                    }),
                ))
                .child(filter_chip(
                    "draft-pool",
                    pool_label,
                    model.pool_only,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            let next = !state.draft_pool_only;
                            state.set_draft_pool_only(next, cx);
                        });
                    }),
                )),
        )
        .into_any_element()
}

fn filter_chip(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    div()
        .id(id)
        .h(px(22.))
        .px(px(6.))
        .flex_shrink_0()
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .line_height(px(14.))
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::MEDIUM
        })
        .bg(if active {
            rgb(p.card)
        } else {
            theme::with_alpha(p.muted, 0.0)
        })
        .border_1()
        .border_color(if active {
            rgb(p.primary)
        } else {
            rgb(p.border)
        })
        .text_color(if active {
            rgb(p.foreground)
        } else {
            rgb(p.muted_foreground)
        })
        .cursor(CursorStyle::PointingHand)
        .on_click(on_click)
        .child(t(label))
        .into_any_element()
}

fn suggestion_column(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let Some(analysis) = &model.analysis else {
        return empty_prompt(model, cx);
    };
    if analysis.suggestions.is_empty() {
        return shadcn::card()
            .p(px(16.))
            .child(shadcn::card_description(
                "No champions match these filters. Turn on Off-Meta or lower the mastery floor.",
            ))
            .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w(px(0.))
        .children(
            analysis
                .suggestions
                .iter()
                .take(8)
                .enumerate()
                .map(|(index, suggestion)| suggestion_card(model, suggestion, index, cx)),
        )
        .into_any_element()
}

fn suggestion_card(
    model: &DraftModel,
    suggestion: &DraftSuggestion,
    index: usize,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let hero = index == 0;
    let face = model.face(suggestion.champion_id);
    let ban = model.question == DraftQuestion::Ban;
    let delta = suggestion.win_rate_delta_pp;
    let delta_color = if ban {
        if delta >= 1.0 {
            theme::red_chaos()
        } else {
            theme::text_muted()
        }
    } else if delta >= 1.0 {
        theme::green_win()
    } else if delta <= -1.0 {
        theme::destructive()
    } else {
        theme::text_muted()
    };
    let champion_id = suggestion.champion_id;
    let name = suggestion.champion_name.clone();
    let tier = suggestion.tier_label.clone();
    let reason = suggestion.reasons.first().cloned();
    let rates = rate_line(suggestion, hero);
    let height = if hero { 86. } else { 60. };
    let portrait_size = if hero { 44. } else { 36. };
    let commit = commit_label(model);
    let commit_variant = if ban {
        ButtonVariant::Destructive
    } else {
        ButtonVariant::Primary
    };
    shadcn::card()
        .id(("draft-suggestion", index))
        .h(px(height))
        .min_w(px(0.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .border_color(if hero {
            theme::gold_accent()
        } else {
            theme::border()
        })
        .when(hero, |card| {
            card.bg(theme::with_alpha(theme::palette().primary, 0.10))
        })
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::elevated()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.draft_choose(champion_id, false, cx));
        }))
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .min_w(px(0.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(portrait(&face, portrait_size, hero))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .min_w(px(0.))
                                        .flex_shrink_1()
                                        .text_size(if hero { px(14.) } else { px(13.) })
                                        .line_height(px(16.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(t(name)),
                                )
                                .when(!tier.is_empty(), |row| row.child(tier_badge(&tier)))
                                .when(hero && reason.is_some(), |row| {
                                    row.child(reason_chip(reason.clone().unwrap_or_default()))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .line_height(px(12.))
                                .text_color(theme::text_muted())
                                .truncate()
                                .child(t(rates)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .justify_center()
                        .gap(px(2.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(if hero { px(16.) } else { px(13.) })
                                .line_height(if hero { px(18.) } else { px(15.) })
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(delta_color)
                                .whitespace_nowrap()
                                .child(t(format!("{delta:+.1}%"))),
                        )
                        .child(action_pill(
                            ("draft-lock", index),
                            commit,
                            commit_variant,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.state.update(cx, |state, cx| {
                                    state.draft_choose(champion_id, true, cx)
                                });
                            }),
                        )),
                ),
        )
        .child(damage_bar(
            suggestion.physical_share,
            suggestion.magic_share,
            3.,
        ))
        .into_any_element()
}

fn commit_label(model: &DraftModel) -> &'static str {
    if model.question == DraftQuestion::Ban {
        "Ban"
    } else if model.live {
        "Lock"
    } else {
        "Pick"
    }
}

fn action_pill(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    variant: ButtonVariant,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, fg, border_col, hover_bg) = match variant {
        ButtonVariant::Destructive => (
            rgb(p.destructive),
            rgb(p.destructive_foreground),
            rgb(p.destructive),
            theme::with_alpha(p.destructive, 0.86),
        ),
        ButtonVariant::Primary => (
            rgb(p.primary),
            rgb(p.primary_foreground),
            rgb(p.primary),
            theme::with_alpha(p.primary, 0.86),
        ),
        _ => (
            rgb(p.secondary),
            rgb(p.secondary_foreground),
            rgb(p.border),
            rgb(p.accent),
        ),
    };
    div()
        .id(id)
        .h(px(22.))
        .px(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(999.))
        .border_1()
        .border_color(border_col)
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.))
        .line_height(px(14.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| style.bg(hover_bg))
        .on_click(on_click)
        .child(t(label))
        .into_any_element()
}

fn rate_line(suggestion: &DraftSuggestion, full: bool) -> String {
    if !suggestion.has_meta {
        return "No OP.GG sample".to_string();
    }
    let win_rate = suggestion.meta_win_rate * 100.0;
    let pick_rate = suggestion.pick_rate * 100.0;
    if full {
        format!(
            "{win_rate:.0}% WR · {pick_rate:.0}% PR · {:.0}% BR",
            suggestion.ban_rate * 100.0
        )
    } else {
        format!("{win_rate:.0}% WR · {pick_rate:.0}% PR")
    }
}

fn reason_badge(reason: &str) -> BadgeVariant {
    if reason.starts_with("Counters") || reason.starts_with("Threatens") {
        BadgeVariant::Destructive
    } else if reason.contains("Synergy") || reason == "OP Tier" {
        BadgeVariant::Positive
    } else if reason.starts_with("Mastery") || reason.starts_with("My ") {
        BadgeVariant::Warning
    } else {
        BadgeVariant::Outline
    }
}

fn reason_chip(reason: String) -> AnyElement {
    let hex = match reason_badge(&reason) {
        BadgeVariant::Destructive => theme::palette().destructive,
        BadgeVariant::Positive => theme::palette().positive,
        BadgeVariant::Warning => theme::palette().warning,
        _ => theme::palette().muted_foreground,
    };
    div()
        .max_w(px(108.))
        .h(px(16.))
        .px(px(5.))
        .flex_shrink_0()
        .rounded(px(999.))
        .border_1()
        .border_color(theme::with_alpha(hex, 0.55))
        .bg(theme::with_alpha(hex, 0.14))
        .text_size(px(10.))
        .line_height(px(14.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(hex))
        .truncate()
        .child(t(reason))
        .into_any_element()
}

fn tier_badge(label: &str) -> AnyElement {
    let hex = match label {
        "OP" => 0xEAB308,
        "S" => 0xC084FC,
        "A" => 0x22D3EE,
        "B" => 0x84CC16,
        "C" => 0xF59451,
        _ => 0x8B8FA3,
    };
    div()
        .h(px(16.))
        .px(px(5.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded(px(999.))
        .bg(theme::with_alpha(hex, 0.18))
        .border_1()
        .border_color(theme::with_alpha(hex, 0.7))
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(hex))
        .child(t(label.to_string()))
        .into_any_element()
}

fn damage_bar(physical: f32, magic: f32, height: f32) -> AnyElement {
    let (physical, magic) = normalized_shares(physical, magic);
    div()
        .h(px(height))
        .w_full()
        .overflow_hidden()
        .flex()
        .child(
            div()
                .h_full()
                .flex_grow((physical * 100.0).max(0.01))
                .bg(theme::amber_warn()),
        )
        .child(
            div()
                .h_full()
                .flex_grow((magic * 100.0).max(0.01))
                .bg(theme::blue_order()),
        )
        .into_any_element()
}

fn right_column(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let Some(analysis) = &model.analysis else {
        return div()
            .flex_1()
            .min_w(px(0.))
            .child(empty_prompt(model, cx))
            .into_any_element();
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .overflow_x_hidden()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(win_hero(model, analysis))
        .child(team_band(model, analysis, true, cx))
        .child(team_band(model, analysis, false, cx))
        .child(analytics(model, analysis, cx))
        .into_any_element()
}

fn win_hero(model: &DraftModel, analysis: &DraftAnalysis) -> AnyElement {
    let share = analysis.win_probability.clamp(0.0, 1.0);
    let blue_pct = (share * 100.0).round() as i32;
    let red_pct = 100 - blue_pct;
    shadcn::card()
        .px(px(12.))
        .py(px(8.))
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::blue_order())
                        .whitespace_nowrap()
                        .flex_shrink_0()
                        .child(t(format!("BLUE {blue_pct}%"))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .justify_center()
                        .child(matchup_pill(model, analysis)),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::red_chaos())
                        .whitespace_nowrap()
                        .flex_shrink_0()
                        .child(t(format!("RED {red_pct}%"))),
                ),
        )
        .child(win_probability_track(share))
        .into_any_element()
}

fn matchup_pill(model: &DraftModel, analysis: &DraftAnalysis) -> AnyElement {
    let spot = &analysis.spotlight;
    if spot.local_id == 0 && spot.enemy_id == 0 {
        return div()
            .h(px(24.))
            .px(px(8.))
            .rounded(px(999.))
            .bg(theme::elevated())
            .border_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .text_size(px(11.))
            .text_color(theme::text_muted())
            .child(t("Open lane"))
            .into_any_element();
    }
    let local = model.face(spot.local_id);
    let enemy = model.face(spot.enemy_id);
    div()
        .h(px(28.))
        .px(px(6.))
        .max_w(px(280.))
        .min_w(px(0.))
        .rounded(px(999.))
        .bg(theme::elevated())
        .border_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .gap(px(4.))
        .child(portrait(&local, 20., true))
        .child(
            div()
                .min_w(px(0.))
                .flex_1()
                .text_size(px(11.))
                .line_height(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .truncate()
                .child(t(format!(
                    "{} vs {}",
                    display_name(&local.name),
                    display_name(&enemy.name)
                ))),
        )
        .when(spot.counter_win_rate.is_some(), |pill| {
            pill.child(
                div()
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::gold_accent())
                    .whitespace_nowrap()
                    .child(t(format!(
                        "{:.0}%",
                        spot.counter_win_rate.unwrap_or(0.0) * 100.0
                    ))),
            )
        })
        .child(portrait(&enemy, 20., false))
        .into_any_element()
}

fn team_band(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    allies: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let team = if allies {
        &analysis.allies
    } else {
        &analysis.enemies
    };
    let title = if allies { "BLUE SIDE" } else { "RED SIDE" };
    let accent = if allies {
        theme::blue_order()
    } else {
        theme::red_chaos()
    };
    shadcn::card()
        .p(px(8.))
        .min_w(px(0.))
        .overflow_x_hidden()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(team_header(model, title, accent, team))
        .child(if model.aram {
            div()
                .flex()
                .gap(px(4.))
                .min_w(px(0.))
                .children(
                    team.seats
                        .iter()
                        .enumerate()
                        .map(|(index, seat)| seat_card(model, seat, allies, index, cx)),
                )
                .into_any_element()
        } else {
            lane_row(model, team.seats.as_slice(), &team.pairs, allies, cx)
        })
        .into_any_element()
}

fn team_header(
    model: &DraftModel,
    title: &str,
    accent: gpui::Rgba,
    team: &yumyum_core::TeamDraftModel,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .min_w(px(0.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w(px(0.))
                .flex_1()
                .overflow_hidden()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(accent)
                        .whitespace_nowrap()
                        .flex_shrink_0()
                        .child(t(title.to_string())),
                )
                .child(damage_pill(team.physical_share, team.magic_share)),
        )
        .child(ban_cluster(model, &team.bans))
        .into_any_element()
}

fn damage_pill(physical: f32, magic: f32) -> AnyElement {
    let (physical, magic) = normalized_shares(physical, magic);
    div()
        .h(px(20.))
        .px(px(6.))
        .min_w(px(0.))
        .rounded(px(999.))
        .bg(theme::elevated())
        .border_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .whitespace_nowrap()
                .child(t(format!(
                    "AD {:.0}% · AP {:.0}%",
                    physical * 100.0,
                    magic * 100.0
                ))),
        )
        .child(
            div()
                .w(px(40.))
                .flex_shrink_0()
                .child(damage_bar(physical, magic, 4.)),
        )
        .into_any_element()
}

fn normalized_shares(physical: f32, magic: f32) -> (f32, f32) {
    if physical <= 0.0 && magic <= 0.0 {
        (0.5, 0.5)
    } else {
        let physical = physical.clamp(0.0, 1.0);
        let magic = if magic > 0.0 {
            magic.clamp(0.0, 1.0)
        } else {
            1.0 - physical
        };
        (physical, magic)
    }
}

fn lane_row(
    model: &DraftModel,
    seats: &[DraftSeatView],
    pairs: &[yumyum_core::PairSynergy],
    allies: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut row = div()
        .flex()
        .items_stretch()
        .gap(px(4.))
        .min_w(px(0.))
        .w_full();
    for (index, seat) in seats.iter().enumerate() {
        if let Some(pair) = pairs.iter().find(|pair| pair.right == seat.role) {
            row = row.child(synergy_chip(pair.value, allies));
        }
        row = row.child(seat_card(model, seat, allies, index, cx));
    }
    row.into_any_element()
}

fn synergy_chip(value: f32, allies: bool) -> AnyElement {
    let positive = value >= 0.0;
    let color = if positive {
        if allies {
            theme::blue_order()
        } else {
            theme::red_chaos()
        }
    } else {
        theme::text_muted()
    };
    div()
        .h(px(18.))
        .px(px(4.))
        .flex_shrink_0()
        .self_center()
        .rounded(px(6.))
        .bg(theme::with_alpha(
            if allies {
                theme::BLUE_ORDER
            } else {
                theme::RED_CHAOS
            },
            0.14,
        ))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(color)
        .whitespace_nowrap()
        .child(t(format!("{:+.1}", value * 100.0)))
        .into_any_element()
}

fn seat_card(
    model: &DraftModel,
    seat: &DraftSeatView,
    allies: bool,
    index: usize,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let face = model.face(seat.champion_id);
    let champion_id = seat.champion_id;
    let role = seat.role;
    let border = if seat.is_local {
        theme::gold_accent()
    } else if seat.hovered {
        theme::text_muted()
    } else if allies {
        theme::with_alpha(theme::BLUE_ORDER, 0.45)
    } else {
        theme::with_alpha(theme::RED_CHAOS, 0.45)
    };
    let win_rate = seat
        .meta_win_rate
        .map(|rate| format!("{:.0}%", rate * 100.0))
        .unwrap_or_else(|| "—".to_string());
    div()
        .id(("draft-seat", index + if allies { 0 } else { 8 }))
        .relative()
        .flex_1()
        .min_w(px(0.))
        .p(px(6.))
        .rounded(px(8.))
        .bg(theme::elevated())
        .border_1()
        .border_color(border)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .child(t(if model.aram {
                    "ARAM"
                } else {
                    seat.role.short_label()
                })),
        )
        .child(portrait(&face, 44., seat.is_local))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(11.))
                .line_height(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_center()
                .truncate()
                .child(t(if face.name.is_empty() {
                    "Open".to_string()
                } else {
                    face.name.clone()
                })),
        )
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .child(t(win_rate)),
        )
        .when(!allies && !model.aram && champion_id != 0, |card| {
            card.child(swap_pill(
                ("draft-swap", index + 8),
                cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| {
                        state.cycle_enemy_lane(champion_id, role, cx);
                    });
                }),
            ))
        })
        .into_any_element()
}

fn swap_pill(
    id: impl Into<gpui::ElementId>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .absolute()
        .bottom(px(3.))
        .right(px(3.))
        .h(px(18.))
        .px(px(6.))
        .rounded(px(999.))
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border())
        .text_size(px(10.))
        .line_height(px(12.))
        .text_color(theme::text_muted())
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(theme::elevated()).text_color(theme::foreground()))
        .on_click(on_click)
        .child(t("⇄"))
        .into_any_element()
}

fn ban_cluster(model: &DraftModel, bans: &[u32]) -> AnyElement {
    let mut slots: Vec<u32> = bans.iter().copied().filter(|id| *id != 0).collect();
    slots.truncate(5);
    while slots.len() < 5 {
        slots.push(0);
    }
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_shrink_0()
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .whitespace_nowrap()
                .child(t("BANS")),
        )
        .children(slots.into_iter().map(|id| {
            let face = model.face(id);
            portrait(&face, 24., false)
        }))
        .into_any_element()
}

fn analytics(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let axes = analysis
        .axes
        .iter()
        .map(|axis| (axis.label, axis.blue_share))
        .collect();
    shadcn::card()
        .p(px(8.))
        .w_full()
        .min_w(px(0.))
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(draft_radar_chart(axes, 158.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(8.))
                .child(section_label("MATCHUP"))
                .child(spotlight(model, analysis))
                .child(section_label("AXIS EDGE"))
                .child(axis_summary(analysis))
                .when(!analysis.insights.is_empty(), |column| {
                    column.child(
                        div().flex().gap(px(4.)).flex_wrap().min_w(px(0.)).children(
                            analysis.insights.iter().map(|insight| {
                                shadcn::badge(insight.clone(), BadgeVariant::Outline)
                            }),
                        ),
                    )
                })
                .when(model.aram && !model.bench.is_empty(), |column| {
                    column.child(bench_strip(model, cx))
                }),
        )
        .into_any_element()
}

fn section_label(text: &'static str) -> AnyElement {
    div()
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(theme::text_muted())
        .child(t(text))
        .into_any_element()
}

fn axis_summary(analysis: &DraftAnalysis) -> AnyElement {
    let mut axes = analysis.axes.clone();
    axes.sort_by(|left, right| {
        let left_edge = (left.blue_share - 0.5).abs();
        let right_edge = (right.blue_share - 0.5).abs();
        right_edge
            .partial_cmp(&left_edge)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    axes.truncate(3);
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w(px(0.))
        .children(axes.into_iter().map(|axis| {
            let share = axis.blue_share.clamp(0.0, 1.0);
            let blue_pct = (share * 100.0).round() as i32;
            let red_pct = 100 - blue_pct;
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .child(
                    div()
                        .w(px(72.))
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(t(axis.label.to_ascii_uppercase())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(36.))
                        .h(px(6.))
                        .rounded(px(999.))
                        .overflow_hidden()
                        .flex()
                        .bg(theme::red_chaos())
                        .child(
                            div()
                                .h_full()
                                .flex_grow((share * 100.0).max(0.01))
                                .bg(theme::blue_order()),
                        )
                        .child(div().h_full().flex_grow(((1.0 - share) * 100.0).max(0.01))),
                )
                .child(
                    div()
                        .w(px(52.))
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .text_color(theme::foreground())
                        .text_right()
                        .child(t(format!("{blue_pct}–{red_pct}"))),
                )
        }))
        .into_any_element()
}

fn spotlight(model: &DraftModel, analysis: &DraftAnalysis) -> AnyElement {
    let spot = &analysis.spotlight;
    if spot.local_id == 0 && spot.enemy_id == 0 {
        return div()
            .text_size(px(11.))
            .text_color(theme::text_muted())
            .child(t("Lane matchup opens once both champions show."))
            .into_any_element();
    }
    let local = model.face(spot.local_id);
    let enemy = model.face(spot.enemy_id);
    let detail = match spot.counter_win_rate {
        Some(rate) => format!("{:.0}% counter WR", rate * 100.0),
        None if spot.source == "OP.GG meta" => "Meta edge".to_string(),
        None => "No counter sample".to_string(),
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(portrait(&local, 36., true))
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
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .truncate()
                        .child(t(format!(
                            "{} vs {}",
                            display_name(&local.name),
                            display_name(&enemy.name)
                        ))),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(t(detail)),
                ),
        )
        .child(portrait(&enemy, 36., false))
        .into_any_element()
}

fn display_name(name: &str) -> &str {
    if name.is_empty() { "Open" } else { name }
}

fn bench_strip(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w(px(0.))
        .overflow_x_hidden()
        .child(section_label("BENCH"))
        .children(model.bench.iter().enumerate().map(|(index, face)| {
            let champion_id = face.id;
            div()
                .id(("draft-bench", index))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .cursor(CursorStyle::PointingHand)
                .hover(|style| style.opacity(0.82))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.swap_aram_bench(champion_id, cx));
                }))
                .child(portrait(face, 32., false))
        }))
        .into_any_element()
}

fn build_panel(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let Some(build) = &model.build else {
        return shadcn::card()
            .p(px(10.))
            .min_w(px(0.))
            .overflow_x_hidden()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(shadcn::card_title("Build"))
            .child(shadcn::card_description(if model.build_loading {
                "Loading the OP.GG build for the locked champion."
            } else if let Some(error) = &model.build_error {
                error.as_str()
            } else {
                "Lock a champion to load runes, spells, and the item path."
            }))
            .into_any_element();
    };
    let win_rate = if build.matches == 0 {
        0.0
    } else {
        100.0 * build.wins as f32 / build.matches as f32
    };
    shadcn::card()
        .p(px(10.))
        .min_w(px(0.))
        .overflow_x_hidden()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(shadcn::card_title(format!(
            "{} · {}",
            build.champion_name,
            build.role.short_label()
        )))
        .child(shadcn::card_description(format!(
            "OP.GG {:.1}% WR over {} games",
            win_rate, build.matches
        )))
        .child(item_line(model, "Start", &build.starting_items))
        .child(item_line(model, "Core", &build.core_items))
        .child(item_line(
            model,
            "4th",
            &build
                .fourth_options
                .iter()
                .map(|option| option.item_id)
                .take(3)
                .collect::<Vec<_>>(),
        ))
        .child(line(
            "Runes",
            &format!(
                "{} / {}",
                rune_style_name(build.primary_style_id),
                rune_style_name(build.sub_style_id)
            ),
        ))
        .child(line(
            "Shards",
            &build
                .perk_ids
                .iter()
                .map(|id| rune_name(*id))
                .collect::<Vec<_>>()
                .join(" · "),
        ))
        .child(line(
            "Spells",
            &format!(
                "{} / {}",
                summoner_spell_name(build.summoner_spells[0]),
                summoner_spell_name(build.summoner_spells[1])
            ),
        ))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .child(import_button(
                    "draft-import-all",
                    "Import All",
                    ImportRequest::all(),
                    cx,
                ))
                .child(import_button(
                    "draft-import-runes",
                    "Runes",
                    ImportRequest::runes(),
                    cx,
                ))
                .child(import_button(
                    "draft-import-items",
                    "Items",
                    ImportRequest::items(),
                    cx,
                ))
                .child(import_button(
                    "draft-import-spells",
                    "Spells",
                    ImportRequest::spells(),
                    cx,
                )),
        )
        .when(model.import_status.is_some(), |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(theme::gold_accent())
                    .child(t(model.import_status.clone().unwrap_or_default())),
            )
        })
        .into_any_element()
}

fn item_line(model: &DraftModel, title: &str, ids: &[u32]) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w(px(0.))
        .w_full()
        .overflow_x_hidden()
        .child(
            div()
                .w(px(52.))
                .text_xs()
                .text_color(theme::text_muted())
                .child(t(title.to_string())),
        )
        .children(ids.iter().copied().filter(|id| *id != 0).map(|id| {
            let path = icon_path(model, &IconKey::Item(id));
            portrait(
                &Face {
                    id,
                    name: id.to_string(),
                    path,
                },
                28.,
                false,
            )
        }))
        .into_any_element()
}

fn icon_path(model: &DraftModel, key: &IconKey) -> Option<PathBuf> {
    model.icons.path(key)
}

fn line(title: &str, value: &str) -> AnyElement {
    div()
        .flex()
        .gap(px(8.))
        .min_w(px(0.))
        .w_full()
        .text_xs()
        .child(
            div()
                .w(px(52.))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(t(title.to_string())),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .whitespace_normal()
                .child(t(value.to_string())),
        )
        .into_any_element()
}

fn import_button(
    id: &'static str,
    label: &'static str,
    request: ImportRequest,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::button(
        id,
        label,
        if label == "Import All" {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        },
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.import_now(request, cx));
        }),
    )
}

fn empty_prompt(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(shadcn::card_title("No champion select"))
        .child(shadcn::card_description(
            "Queue up on the Rift or in ARAM and the draft lands here on its own. Or load a sample draft to try the radar, bans, and build import.",
        ))
        .child(shadcn::button(
            "draft-load-sample",
            "Load Sample Draft",
            ButtonVariant::Primary,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.load_sample_draft(cx));
            }),
        ))
        .when(model.live, |card| {
            card.child(shadcn::card_description(
                "Waiting for the League champ-select session.",
            ))
        })
        .into_any_element()
}

fn portrait(face: &Face, size: f32, local: bool) -> AnyElement {
    let border = if local {
        theme::gold_accent()
    } else {
        theme::border()
    };
    let initial = face
        .name
        .chars()
        .find(|ch| ch.is_ascii_alphabetic())
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "·".to_string());
    let radius = (size * 0.18).clamp(3.0, 8.0);
    let mut box_el = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .border_1()
        .border_color(border)
        .bg(theme::elevated())
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();
    if let Some(path) = &face.path {
        box_el = box_el.child(
            img(path.clone())
                .size_full()
                .rounded(px(radius))
                .object_fit(ObjectFit::Cover),
        );
    } else {
        box_el = box_el.child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::text_muted())
                .child(t(initial)),
        );
    }
    box_el.into_any_element()
}
