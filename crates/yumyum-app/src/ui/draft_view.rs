//! Champ-select draft assistant (Wave 2 v3).
//!
//! Live sessions come from the League client. Outside champ select the same screen
//! runs a local sandbox so the radar, suggestions, and post-lock build can be reviewed
//! without a game.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, CursorStyle, Entity, FontWeight, ObjectFit, Window, div, img, prelude::*,
    px, rgb,
};
use yumyum_core::{
    ChampionBuild, DraftAnalysis, DraftEdge, DraftQuestion, DraftSeatView, DraftSuggestion,
    EditableRunePage, Role, RuneTreeCatalog, TierGrade, draft_edge,
};

use crate::icons::{IconKey, IconStore};
use crate::state::{AppState, ImportRequest};
use crate::theme::{self, TagTone};
use crate::ui::charts::{draft_radar_chart, win_probability_track_h};
use crate::ui::format::skill_priority;
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::main_window::MainWindowView;
use crate::ui::names::summoner_spell_name;
use crate::ui::role_icon::{
    RoleIconSize, RoleTone, role_filter_chip, role_icon, role_icon_path, role_icon_with_tooltip,
    role_name_tooltip,
};
use crate::ui::rune_matrix::{self, RuneMatrixMode};
use crate::ui::shadcn::{self, ButtonVariant, SegmentTone};
use crate::ui::t;
use crate::ui::text_input::TextInput;

pub fn draft_view(
    view: &mut MainWindowView,
    window: &Window,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        DraftModel::from_state(state)
    };
    if view.last_draft_question != model.question {
        view.last_draft_question = model.question;
        view.draft_show_all = false;
    }
    let show_all = view.draft_show_all;
    let viewport_w = f32::from(window.viewport_size().width);
    let content_w = (viewport_w - 236.0).max(320.0);
    let search = view.draft_search_input.clone();
    let search_focused = search.read(cx).is_focused(window);

    div()
        .id("draft-scroll")
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .gap(px(12.))
        .overflow_y_scroll()
        .overflow_x_hidden()
        .child(header(&model, content_w, cx))
        .child(body(
            &model,
            viewport_w,
            content_w,
            show_all,
            search,
            search_focused,
            cx,
        ))
        .into_any_element()
}

#[derive(Clone)]
struct Face {
    id: u32,
    name: String,
    path: Option<PathBuf>,
    loading_path: Option<PathBuf>,
}

impl Face {
    /// Tall Data Dragon loading art when it is cached, otherwise the square portrait.
    fn splash(&self) -> Option<&PathBuf> {
        self.loading_path.as_ref().or(self.path.as_ref())
    }
}

struct DraftModel {
    live: bool,
    sandbox: bool,
    aram: bool,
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
    rune_page: Option<(EditableRunePage, bool)>,
    rune_catalog: Arc<RuneTreeCatalog>,
    build_loading: bool,
    build_error: Option<String>,
    bench: Vec<Face>,
    faces: Vec<(u32, Face)>,
    icons: IconStore,
    matrix_label: Option<String>,
    lcu_connected: bool,
    flash_on_f: bool,
    swap_other_spells: bool,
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
            sandbox: state.draft.is_sandbox(),
            aram: analysis.as_ref().is_some_and(|analysis| analysis.aram)
                || board.is_some_and(|board| board.queue.is_aram()),
            question,
            queue: board
                .map(|board| board.queue.label().to_string())
                .unwrap_or_else(|| "Draft".to_string()),
            timer_fraction,
            timer_seconds,
            role,
            analysis,
            meta_loading: state.draft_meta.is_loading(),
            meta_error: state.draft_meta.error().map(str::to_string),
            status: state.draft_status.clone(),
            import_status: state.import_status.clone(),
            off_meta: state.draft_off_meta,
            pool_only: state.draft_pool_only,
            min_mastery: state.config.draft_min_mastery,
            build: state.builds.selected().cloned(),
            rune_page: state.current_rune_page(),
            rune_catalog: Arc::clone(&state.rune_catalog),
            build_loading: state.builds.is_loading(),
            build_error: state.builds.error().map(str::to_string),
            bench,
            faces,
            icons: state.icons.clone(),
            matrix_label: state.draft_matrix_caption(),
            lcu_connected: state.lcu.is_connected(),
            flash_on_f: state.config.flash_on_f,
            swap_other_spells: state.config.swap_other_spells,
        }
    }

    fn face(&self, id: u32) -> Face {
        self.faces
            .iter()
            .find(|(existing, _)| *existing == id)
            .map(|(_, face)| face.clone())
            .unwrap_or_else(|| Face {
                id,
                name: if id == 0 {
                    String::new()
                } else {
                    format!("Champion {id}")
                },
                path: None,
                loading_path: None,
            })
    }

    fn picking(&self) -> bool {
        self.question != DraftQuestion::Build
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
    let key = crate::icons::resolve_champion_key(&catalog, id, &resolved);
    let path = key
        .as_ref()
        .and_then(|key| state.icons.path(&IconKey::Champion(key.clone())));
    let loading_path = key
        .as_ref()
        .and_then(|key| state.icons.path(&IconKey::ChampionLoading(key.clone())));
    Face {
        id,
        name: if resolved == "Unknown" && id != 0 {
            format!("Champion {id}")
        } else {
            resolved
        },
        path,
        loading_path,
    }
}

fn body(
    model: &DraftModel,
    viewport_w: f32,
    content_w: f32,
    show_all: bool,
    search: Entity<TextInput>,
    search_focused: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let Some(analysis) = model.analysis.as_ref() else {
        return empty_state(cx);
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(arena(model, analysis, viewport_w, content_w, cx))
        .when(model.aram && !model.bench.is_empty(), |column| {
            column.child(bench_strip(model, cx))
        })
        .child(lower_stage(
            model,
            analysis,
            content_w,
            show_all,
            search,
            search_focused,
            cx,
        ))
        .into_any_element()
}

fn header(model: &DraftModel, content_w: f32, cx: &mut Context<MainWindowView>) -> AnyElement {
    let fraction = model.timer_fraction;
    let narrow = content_w < 1180.0;

    let bar = shadcn::card()
        .relative()
        .overflow_hidden()
        .w_full()
        .min_w(px(0.))
        .px(px(16.))
        .when(!narrow, |card| {
            card.h(px(56.))
                .flex()
                .items_center()
                .gap(px(16.))
                .child(header_leading(model))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(header_center(model, cx)),
                )
                .child(header_trailing(model, cx))
        })
        .when(narrow, |card| {
            card.py(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(header_leading(model))
                        .child(header_trailing(model, cx)),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_start()
                        .child(header_center(model, cx)),
                )
        })
        .when_some(fraction, |card, frac| card.child(timer_bar(frac)));

    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .w_full()
        .child(bar)
        .when_some(model.status.clone(), |col, msg| {
            col.child(div().mt(px(8.)).child(shadcn::alert("Draft", msg, false)))
        })
        .when_some(model.import_status.clone(), |col, msg| {
            let is_err = msg.to_ascii_lowercase().contains("fail")
                || msg.to_ascii_lowercase().contains("couldn't");
            col.child(div().mt(px(8.)).child(shadcn::alert("Import", msg, is_err)))
        })
        .into_any_element()
}

fn header_leading(model: &DraftModel) -> AnyElement {
    let seconds = model.timer_seconds;
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(phase_pill(model))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .whitespace_nowrap()
                .child(t(model.queue.clone())),
        )
        .when_some(seconds, |row, secs| {
            let timer_color = if secs <= 5 {
                theme::destructive()
            } else if secs <= 10 {
                theme::amber_warn()
            } else {
                theme::foreground()
            };
            row.child(div().text_color(theme::subtle_fg()).child(t("·")))
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(timer_color)
                        .whitespace_nowrap()
                        .child(t(format!("{secs}s"))),
                )
        })
        .when(model.sandbox && !model.live, |row| {
            row.child(shadcn::tag_pill("Sandbox", TagTone::Warning))
        })
        .when_some(model.matrix_label.clone(), |row, label| {
            row.child(
                div()
                    .font_family(theme::mono())
                    .text_size(px(11.))
                    .text_color(theme::subtle_fg())
                    .whitespace_nowrap()
                    .child(t(label)),
            )
        })
        .into_any_element()
}

fn phase_pill(model: &DraftModel) -> AnyElement {
    let p = theme::palette();
    let (label, bg, fg) = match model.question {
        DraftQuestion::Pick => ("PICK", rgb(p.primary_solid), rgb(p.primary_foreground)),
        DraftQuestion::Ban => ("BAN", rgb(p.destructive), theme::on_destructive()),
        DraftQuestion::Build => (
            "BUILD",
            theme::with_alpha(p.positive, 0.18),
            theme::green_win(),
        ),
    };
    div()
        .h(px(22.))
        .px(px(10.))
        .rounded(px(999.))
        .bg(bg)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(fg)
        .child(t(label))
        .into_any_element()
}

fn header_center(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(12.))
        .child(role_pills(model, cx))
        .child(mode_pills(model, cx))
        .into_any_element()
}

fn header_trailing(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(shadcn::button_sm_opts(
            "draft-refresh",
            if model.meta_loading {
                "Syncing…"
            } else {
                "Refresh"
            },
            Some(Glyph::Refresh),
            ButtonVariant::Ghost,
            model.meta_loading,
            cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.refresh_draft_meta(cx));
            }),
        ))
        .when(!model.live, |row| {
            row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::muted_fg())
                            .child(t("Sandbox")),
                    )
                    .child(shadcn::switch(
                        "draft-sandbox",
                        model.sandbox,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |state, cx| state.toggle_sandbox(cx));
                        }),
                    )),
            )
        })
        .when(model.sandbox, |row| {
            row.child(shadcn::button_sm(
                "draft-reset",
                "Reset",
                ButtonVariant::Ghost,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.reset_sandbox(cx));
                }),
            ))
        })
        .into_any_element()
}

fn timer_bar(fraction: f32) -> AnyElement {
    let fraction = fraction.clamp(0.0, 1.0);
    let fill = if fraction <= 0.15 {
        theme::amber_warn()
    } else {
        theme::primary()
    };
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(2.))
        .flex()
        .bg(theme::accent())
        .child(
            div()
                .h_full()
                .flex_grow((fraction * 100.0).max(0.01))
                .bg(fill),
        )
        .child(
            div()
                .h_full()
                .flex_grow(((1.0 - fraction) * 100.0).max(0.01)),
        )
        .into_any_element()
}

fn role_pills(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    if model.aram {
        return shadcn::tag_pill("ARAM", TagTone::Neutral);
    }
    shadcn::segmented(true)
        .children(Role::LANES.into_iter().enumerate().map(|(index, role)| {
            role_filter_chip(
                ("draft-role", index),
                role,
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
    shadcn::segmented(true)
        .children(
            modes
                .into_iter()
                .enumerate()
                .map(|(index, (question, label))| {
                    shadcn::segment(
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

fn empty_state(cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex_1()
        .w_full()
        .min_h(px(320.))
        .flex()
        .items_center()
        .justify_center()
        .child(shadcn::empty_state(
            "No champion select",
            "Draft opens automatically when champ select starts.",
            Some(shadcn::button(
                "draft-load-sample",
                "Load Sample Draft",
                ButtonVariant::Primary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.load_sample_draft(cx));
                }),
            )),
        ))
        .into_any_element()
}

fn arena(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    viewport_w: f32,
    content_w: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::card()
        .p(px(16.))
        .gap(px(16.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child(ban_probability_row(model, analysis))
        .child(shadcn::separator())
        .child(seat_radar_row(model, analysis, viewport_w, content_w, cx))
        .into_any_element()
}

fn ban_probability_row(model: &DraftModel, analysis: &DraftAnalysis) -> AnyElement {
    let share = analysis.win_probability.clamp(0.0, 1.0);
    let blue_pct = (share * 100.0).round() as i32;
    let red_pct = 100 - blue_pct;
    let edge = draft_edge(share);
    let edge_color = match edge {
        DraftEdge::Blue => theme::blue_order(),
        DraftEdge::Red => theme::red_chaos(),
        DraftEdge::Even => theme::muted_fg(),
    };

    div()
        .min_h(px(56.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(ban_slots(model, &analysis.allies.bans))
        .child(
            div()
                .w(px(360.))
                .max_w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(percent_label(blue_pct, theme::blue_order()))
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w(px(160.))
                                .pt(px(8.))
                                .pb(px(3.))
                                .child(win_probability_track_h(share, 8.0))
                                // 50% marker tick + chevron
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .child(glyph(Glyph::ChevronDown, 10., theme::subtle_fg()))
                                        .child(
                                            div()
                                                .mt(px(-2.))
                                                .w(px(2.))
                                                .h(px(14.))
                                                .rounded(px(1.))
                                                .bg(theme::foreground()),
                                        ),
                                ),
                        )
                        .child(percent_label(red_pct, theme::red_chaos())),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::muted_fg())
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .truncate()
                        .child(div().text_color(edge_color).child(t(edge.label())))
                        .when_some(edge_reason(analysis), |row, reason| {
                            row.child(t(format!("· {reason}")))
                        }),
                ),
        )
        .child(ban_slots(model, &analysis.enemies.bans))
        .into_any_element()
}

fn edge_reason(analysis: &DraftAnalysis) -> Option<&str> {
    analysis.verdict_reason.as_deref()
}

fn percent_label(percent: i32, color: gpui::Rgba) -> AnyElement {
    div()
        .flex_shrink_0()
        .font_family(theme::mono())
        .text_size(px(18.))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
        .whitespace_nowrap()
        .child(t(format!("{percent}%")))
        .into_any_element()
}

fn ban_slots(model: &DraftModel, bans: &[u32]) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .flex_shrink_0()
        .children(padded_bans(bans).into_iter().map(|id| {
            let face = model.face(id);
            let occupied = id != 0;
            let mut slot = div()
                .relative()
                .w(px(26.))
                .h(px(26.))
                .flex_shrink_0()
                .child(
                    div()
                        .size_full()
                        .rounded(px(999.))
                        .overflow_hidden()
                        .bg(theme::muted_bg())
                        .opacity(if occupied { 0.90 } else { 1.0 })
                        .when(occupied, |inner| {
                            if let Some(path) = &face.path {
                                inner.child(
                                    img(path.clone()).size_full().object_fit(ObjectFit::Cover),
                                )
                            } else {
                                inner
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::muted_fg())
                                    .child(t(initial(&face.name)))
                            }
                        }),
                );
            if occupied {
                slot = slot.child(
                    div()
                        .absolute()
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .w(px(14.))
                        .h(px(14.))
                        .rounded(px(999.))
                        .bg(theme::card_bg())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(glyph(Glyph::Ban, 12., theme::destructive())),
                );
            }
            slot
        }))
        .into_any_element()
}

fn padded_bans(bans: &[u32]) -> [u32; 5] {
    let mut slots = [0; 5];
    for (slot, id) in slots
        .iter_mut()
        .zip(bans.iter().copied().filter(|id| *id != 0))
    {
        *slot = id;
    }
    slots
}

fn seat_radar_row(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    viewport_w: f32,
    content_w: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let card_h = if viewport_w >= 1200.0 { 232.0 } else { 196.0 };
    let show_role_text = content_w >= 1100.0;
    let radar_below = content_w < 1060.0;

    if radar_below {
        return div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(team_seats(
                        model,
                        &analysis.allies.seats,
                        true,
                        card_h,
                        show_role_text,
                        cx,
                    ))
                    .child(team_seats(
                        model,
                        &analysis.enemies.seats,
                        false,
                        card_h,
                        show_role_text,
                        cx,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(radar_column(model, analysis, content_w)),
            )
            .into_any_element();
    }

    div()
        .flex()
        .items_start()
        .gap(px(16.))
        .w_full()
        .min_w(px(0.))
        .child(team_seats(
            model,
            &analysis.allies.seats,
            true,
            card_h,
            show_role_text,
            cx,
        ))
        .child(radar_column(model, analysis, content_w))
        .child(team_seats(
            model,
            &analysis.enemies.seats,
            false,
            card_h,
            show_role_text,
            cx,
        ))
        .into_any_element()
}

fn team_seats(
    model: &DraftModel,
    seats: &[DraftSeatView],
    allies: bool,
    card_h: f32,
    show_role_text: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .justify_center()
        .gap(px(6.))
        .items_stretch()
        .children(
            seats.iter().enumerate().map(|(index, seat)| {
                seat_card(model, seat, allies, index, card_h, show_role_text, cx)
            }),
        )
        .into_any_element()
}

fn seat_role_label(model: &DraftModel, seat: &DraftSeatView) -> &'static str {
    if model.aram {
        "ARAM"
    } else {
        seat.role.short_label()
    }
}

#[derive(Clone)]
struct DraggedSeat {
    enemy_side: bool,
    from_role: Role,
    champion_name: String,
    portrait: Option<PathBuf>,
}

struct DragSeatPreview {
    champion_name: String,
    portrait: Option<PathBuf>,
}

impl Render for DragSeatPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let mut card = div()
            .w(px(56.))
            .h(px(72.))
            .rounded(px(8.))
            .overflow_hidden()
            .relative()
            .border(px(1.5))
            .border_color(theme::primary())
            .bg(theme::secondary())
            .opacity(0.90)
            .shadow_md();
        if let Some(path) = self.portrait.clone() {
            card = card.child(
                img(path)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        } else {
            card = card.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_base()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::foreground())
                    .child(t(initial(&self.champion_name))),
            );
        }
        card
    }
}

fn seat_role_tip_id(allies: bool, index: usize) -> gpui::ElementId {
    gpui::ElementId::named_usize(
        if allies {
            "draft-seat-role-ally"
        } else {
            "draft-seat-role-enemy"
        },
        index,
    )
}

fn draft_seat_id(allies: bool, role: Role, index: usize, aram: bool) -> gpui::ElementId {
    if aram {
        gpui::ElementId::named_usize("draft-seat", index + if allies { 0 } else { 8 })
    } else {
        gpui::ElementId::named_usize(
            if allies {
                "draft-seat-ally"
            } else {
                "draft-seat-enemy"
            },
            usize::from(role.ugg_int()),
        )
    }
}

fn seat_card(
    model: &DraftModel,
    seat: &DraftSeatView,
    allies: bool,
    index: usize,
    card_h: f32,
    show_role_text: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let face = model.face(seat.champion_id);
    let occupied = seat.champion_id != 0;
    let name = if face.name.is_empty() {
        "Open".to_string()
    } else {
        face.name.clone()
    };
    let champion_id = seat.champion_id;
    let role = seat.role;
    let role_label = seat_role_label(model, seat);
    let enemy_side = !allies;
    let swap = enemy_side && !model.aram && occupied;
    let art_h = (card_h * 0.62).round();

    let (wr_text, wr_color) = match seat.meta_win_rate {
        Some(rate) if rate.is_finite() => {
            let pct = rate * 100.0;
            (format!("{pct:.0}%"), theme::meta_winrate_color(pct))
        }
        _ => ("—".to_string(), theme::subtle_fg()),
    };

    let mut art_box = div()
        .relative()
        .w_full()
        .h(px(art_h))
        .overflow_hidden()
        .bg(theme::muted_bg())
        .flex()
        .items_center()
        .justify_center();

    if occupied {
        let img_opacity = if seat.hovered && !seat.locked {
            0.85
        } else {
            1.0
        };
        if let Some(path) = face.splash() {
            art_box = art_box.child(
                img(path.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .opacity(img_opacity),
            );
        } else {
            art_box = art_box.child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::muted_fg())
                    .child(t(initial(&name))),
            );
        }
        if seat.hovered {
            art_box = art_box.child(
                div()
                    .absolute()
                    .top(px(6.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .h(px(16.))
                            .px(px(7.))
                            .rounded(px(999.))
                            .bg(theme::primary_solid())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::on_scrim())
                            .child(t("HOVER")),
                    ),
            );
        }
        if swap {
            art_box = art_box.child(
                div()
                    .id(gpui::ElementId::named_usize(
                        "draft-seat-swap",
                        usize::from(role.ugg_int()),
                    ))
                    .occlude()
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .w(px(20.))
                    .h(px(20.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .bg(theme::scrim_bg(0.55))
                    .hover(|style| style.bg(theme::scrim_bg(0.75)))
                    .child(glyph(Glyph::ArrowLeftRight, 12., theme::on_scrim()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.cycle_enemy_lane(champion_id, role, cx);
                        });
                    })),
            );
        }
    } else {
        let mark: AnyElement = if role_icon_path(role).is_some() {
            role_icon(role, RoleIconSize::Lg, RoleTone::Ghost).into_any_element()
        } else {
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::subtle_fg())
                .child(t("?"))
                .into_any_element()
        };
        art_box = art_box.child(
            div()
                .id(seat_role_tip_id(allies, index))
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .tooltip(role_name_tooltip(role))
                .child(mark),
        );
    }

    let role_tone = if seat.is_local {
        RoleTone::Active
    } else {
        RoleTone::Normal
    };
    let role_row = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .when(role_icon_path(role).is_some(), |row| {
            row.child(role_icon_with_tooltip(
                seat_role_tip_id(allies, index),
                role,
                RoleIconSize::Lg,
                role_tone,
            ))
        })
        .when(show_role_text, |row| {
            row.child(
                div()
                    .min_w(px(0.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::muted_fg())
                    .truncate()
                    .child(t(role_label)),
            )
        });

    let info_panel = div()
        .flex_1()
        .w_full()
        .min_w(px(0.))
        .bg(theme::secondary())
        .px(px(6.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(3.))
        .when(occupied, |col| {
            col.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .text_center()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground())
                    .truncate()
                    .child(t(name.clone())),
            )
            .child(role_row)
            .child(
                div()
                    .w_3_4()
                    .h(px(1.))
                    .my(px(1.))
                    .bg(theme::border_subtle()),
            )
            .child(
                div()
                    .font_family(theme::mono())
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(wr_color)
                    .child(t(wr_text)),
            )
        })
        .when(!occupied && show_role_text, |col| {
            col.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .text_center()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::muted_fg())
                    .truncate()
                    .child(t(role_label)),
            )
        });

    let mut card = div()
        .id(draft_seat_id(allies, role, index, model.aram))
        .flex_1()
        .min_w(px(44.))
        .max_w(px(84.))
        .h(px(card_h))
        .rounded(px(10.))
        .overflow_hidden()
        .bg(theme::secondary())
        .flex()
        .flex_col()
        .when(seat.is_local, |card| {
            card.border(px(1.5)).border_color(theme::primary())
        })
        .child(art_box)
        .child(info_panel);

    if occupied && !model.aram {
        let drag_name = if name == "Open" {
            if seat.champion_name.is_empty() {
                format!("#{champion_id}")
            } else {
                seat.champion_name.clone()
            }
        } else {
            name
        };
        card = card.cursor(CursorStyle::OpenHand).on_drag(
            DraggedSeat {
                enemy_side,
                from_role: role,
                champion_name: drag_name,
                portrait: face.splash().cloned(),
            },
            |dragged, _, _, cx| {
                cx.new(|_| DragSeatPreview {
                    champion_name: dragged.champion_name.clone(),
                    portrait: dragged.portrait.clone(),
                })
            },
        );
    }

    if !model.aram {
        card = card
            .drag_over::<DraggedSeat>(move |style, dragged, _, _| {
                if dragged.enemy_side == enemy_side && dragged.from_role != role {
                    style
                        .border(px(1.5))
                        .border_color(theme::primary())
                        .bg(theme::accent())
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedSeat, _, cx| {
                if dragged.enemy_side == enemy_side && dragged.from_role != role {
                    this.state.update(cx, |state, cx| {
                        state.move_draft_seat(enemy_side, dragged.from_role, role, cx);
                    });
                }
            }));
    }

    card.into_any_element()
}

fn radar_column(model: &DraftModel, analysis: &DraftAnalysis, content_w: f32) -> AnyElement {
    let axes = analysis
        .axes
        .iter()
        .map(|axis| (axis.label, axis.blue_share))
        .collect();
    let (col_w, radar_size) = if content_w >= 1180.0 {
        (264.0, 152.0)
    } else {
        (248.0, 136.0)
    };
    let mut column = div()
        .w(px(col_w))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .child(draft_radar_chart(axes, radar_size));
    if let Some(subtitle) = matchup_subtitle(model, analysis) {
        let role_text = if model.aram {
            "ARAM"
        } else {
            model.role.short_label()
        };
        column = column.child(
            div()
                .h(px(24.))
                .px(px(12.))
                .rounded(px(999.))
                .bg(theme::secondary())
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .max_w(px(col_w))
                .truncate()
                .child(t(format!("{subtitle} · {role_text} Matchup"))),
        );
    }
    column.into_any_element()
}

fn matchup_subtitle(model: &DraftModel, analysis: &DraftAnalysis) -> Option<String> {
    let spot = &analysis.spotlight;
    if spot.local_id == 0 || spot.enemy_id == 0 {
        return None;
    }
    let local = display_side(&spot.local_name, &model.face(spot.local_id).name);
    let enemy = display_side(&spot.enemy_name, &model.face(spot.enemy_id).name);
    Some(format!("{local} vs {enemy}"))
}

fn display_side(primary: &str, fallback: &str) -> String {
    if !primary.is_empty() && primary != "Unknown" {
        primary.to_string()
    } else if !fallback.is_empty() {
        fallback.to_string()
    } else {
        "Open".to_string()
    }
}

fn lower_stage(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    content_w: f32,
    show_all: bool,
    search: Entity<TextInput>,
    search_focused: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let picking = model.picking();
    let cols = if content_w >= 960.0 {
        5
    } else if content_w >= 780.0 {
        4
    } else {
        3
    };
    let total_suggestions = analysis.suggestions.len().min(8);

    shadcn::card()
        .p(px(16.))
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child(stage_toolbar(
            model,
            picking,
            content_w,
            cols,
            total_suggestions,
            show_all,
            search,
            search_focused,
            cx,
        ))
        .child(if picking {
            suggestion_strip(model, analysis, content_w, cols, show_all, cx)
        } else {
            build_panel(model, cx)
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn stage_toolbar(
    model: &DraftModel,
    picking: bool,
    content_w: f32,
    cols: usize,
    total_suggestions: usize,
    show_all: bool,
    search: Entity<TextInput>,
    search_focused: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let search_w = if content_w >= 1180.0 { 220.0 } else { 160.0 };
    let mut row = div()
        .min_h(px(30.))
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(12.))
                .min_w(px(0.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .whitespace_nowrap()
                        .child(t(question_title(model.question))),
                )
                .when(picking, |row| row.child(filter_chips(model, cx))),
        );
    if picking {
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .flex_shrink_0()
                .when(total_suggestions > cols, |right| {
                    right.child(shadcn::button_sm(
                        "draft-show-all",
                        if show_all {
                            "Show less".to_string()
                        } else {
                            format!("Show all {total_suggestions}")
                        },
                        ButtonVariant::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.draft_show_all = !this.draft_show_all;
                            cx.notify();
                        }),
                    ))
                })
                .child(
                    div()
                        .w(px(search_w))
                        .h(px(30.))
                        .pl(px(10.))
                        .pr(px(8.))
                        .rounded(px(8.))
                        .bg(if search_focused {
                            theme::card_bg()
                        } else {
                            theme::muted_bg()
                        })
                        .border_1()
                        .border_color(if search_focused {
                            theme::ring()
                        } else {
                            theme::with_alpha(0x000000, 0.0)
                        })
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(glyph(Glyph::Search, 14., theme::subtle_fg()))
                        .child(div().flex_1().min_w(px(0.)).child(search)),
                ),
        );
    }
    row.into_any_element()
}

fn question_title(question: DraftQuestion) -> &'static str {
    match question {
        DraftQuestion::Pick => "Recommended Picks",
        DraftQuestion::Ban => "Recommended Bans",
        DraftQuestion::Build => "Build",
    }
}

fn filter_chips(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let floors = [(0_u8, "All"), (3, "M3+"), (5, "M5+"), (7, "M7+")];
    shadcn::segmented(true)
        .children(
            floors
                .into_iter()
                .enumerate()
                .map(|(index, (level, label))| {
                    shadcn::segment_tone(
                        ("draft-mastery", index),
                        label,
                        model.min_mastery == level,
                        SegmentTone::Primary,
                        cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.set_draft_min_mastery(level, cx));
                        }),
                    )
                }),
        )
        .child(
            div()
                .w(px(1.))
                .h(px(14.))
                .mx(px(2.))
                .bg(theme::border_subtle())
                .flex_shrink_0(),
        )
        .child(shadcn::segment_tone(
            "draft-off-meta",
            "Off-Meta",
            model.off_meta,
            SegmentTone::Primary,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    let next = !state.draft_off_meta;
                    state.set_draft_off_meta(next, cx);
                });
            }),
        ))
        .child(shadcn::segment_tone(
            "draft-pool",
            "My Pool",
            model.pool_only,
            SegmentTone::Primary,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    let next = !state.draft_pool_only;
                    state.set_draft_pool_only(next, cx);
                });
            }),
        ))
        .into_any_element()
}

fn suggestion_strip(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    content_w: f32,
    cols: usize,
    show_all: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    if let Some(error) = &model.meta_error {
        return shadcn::error_state(
            "Couldn't load suggestions",
            error.clone(),
            shadcn::button_sm(
                "draft-retry-meta",
                "Retry",
                ButtonVariant::Secondary,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.refresh_draft_meta(cx));
                }),
            ),
        );
    }

    let inner_w = (content_w.min(1280.0) - 32.0).max(280.0);
    let tile_w = ((inner_w - 8.0 * (cols.saturating_sub(1) as f32)) / cols as f32).max(148.0);

    if model.meta_loading && analysis.suggestions.is_empty() {
        return div()
            .w_full()
            .flex()
            .gap(px(8.))
            .children((0..cols).map(|i| shadcn::skeleton(("draft-skel", i), tile_w, 96., 10.)))
            .into_any_element();
    }

    let limit = if show_all { 8 } else { cols };
    let shown: Vec<&DraftSuggestion> = analysis.suggestions.iter().take(limit).collect();

    if shown.is_empty() {
        return shadcn::empty_state(
            "No matching champions",
            "Nothing fits these filters.",
            Some(shadcn::button_sm(
                "draft-clear-filters",
                "Clear filters",
                ButtonVariant::Ghost,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| {
                        state.set_draft_min_mastery(0, cx);
                        state.set_draft_off_meta(false, cx);
                        state.set_draft_pool_only(false, cx);
                    });
                }),
            )),
        );
    }

    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .when(show_all, |row| row.flex_wrap())
        .gap(px(8.))
        .children(shown.into_iter().enumerate().map(|(index, suggestion)| {
            suggestion_tile(model, suggestion, index, tile_w, !show_all, cx)
        }))
        .into_any_element()
}

fn suggestion_tile(
    model: &DraftModel,
    suggestion: &DraftSuggestion,
    index: usize,
    tile_w: f32,
    single_row: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let face = model.face(suggestion.champion_id);
    let name = if suggestion.champion_name.is_empty() {
        face.name.clone()
    } else {
        suggestion.champion_name.clone()
    };
    let champion_id = suggestion.champion_id;
    let tier_grade = suggestion
        .has_meta
        .then(|| TierGrade::from_draft_label(&suggestion.tier_label))
        .flatten();

    let global_wr_text = if suggestion.has_meta {
        format!("{:.1}% WR", suggestion.meta_win_rate * 100.0)
    } else {
        "— WR".to_string()
    };

    let lane_matchup = suggestion.vs_win_rate.map(|vs_wr| {
        let opp = suggestion
            .vs_champion_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or("lane");
        let color = if vs_wr >= 51.0 {
            theme::green_win()
        } else if vs_wr <= 49.0 {
            theme::red_chaos()
        } else {
            theme::muted_fg()
        };
        (format!("{vs_wr:.1}% vs {opp}"), color)
    });

    let delta = suggestion.win_prob_delta_pp;
    let delta_text = if !delta.is_finite() || delta.abs() < 0.05 {
        "0.0% team win".to_string()
    } else {
        format!("{delta:+.1}% team win")
    };
    let delta_color = if delta > 0.05 {
        theme::green_win()
    } else if delta < -0.05 {
        theme::red_chaos()
    } else {
        theme::muted_fg()
    };

    div()
        .id(("draft-pick-tile", index))
        .when(single_row, |tile| tile.flex_1().min_w(px(148.)))
        .when(!single_row, |tile| tile.w(px(tile_w)).flex_shrink_0())
        .h(px(96.))
        .p(px(10.))
        .rounded(px(10.))
        .bg(theme::secondary())
        .hover(|style| style.bg(theme::accent()))
        .cursor(CursorStyle::PointingHand)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.draft_choose(champion_id, true, cx));
        }))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(square_portrait(&face, 48., 8.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(3.))
                // Row 1: name + Set B tier badge
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .truncate()
                                .child(t(name)),
                        )
                        .when_some(tier_grade, |row, grade| {
                            row.child(shadcn::tier_badge(grade, 20.))
                        }),
                )
                // Metric 1: Global WR
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .line_height(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .truncate()
                        .child(t(global_wr_text)),
                )
                // Metric 2: Lane Matchup WR (omitted cleanly when enemy laner is unknown)
                .when_some(lane_matchup, |col, (text, color)| {
                    col.child(
                        div()
                            .font_family(theme::mono())
                            .text_size(px(12.))
                            .line_height(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .truncate()
                            .child(t(text)),
                    )
                })
                // Metric 3: Team ΔWP
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(11.))
                        .line_height(px(13.))
                        .text_color(delta_color)
                        .truncate()
                        .child(t(delta_text)),
                ),
        )
        .into_any_element()
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|ch| ch.is_ascii_alphabetic())
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "·".to_string())
}

fn bench_strip(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    shadcn::card()
        .p(px(12.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t("Bench")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .children(model.bench.iter().enumerate().map(|(index, face)| {
                    let champion_id = face.id;
                    div()
                        .id(("draft-bench", index))
                        .flex_shrink_0()
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.opacity(0.82))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.swap_aram_bench(champion_id, cx));
                        }))
                        .child(square_portrait(face, 36., 8.))
                })),
        )
        .into_any_element()
}

fn build_panel(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let Some(build) = &model.build else {
        if model.build_loading {
            return div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(shadcn::skeleton("draft-build-skel-0", 240., 18., 6.))
                .child(shadcn::skeleton("draft-build-skel-1", 420., 36., 8.))
                .child(shadcn::skeleton("draft-build-skel-2", 420., 36., 8.))
                .into_any_element();
        }
        if let Some(error) = &model.build_error {
            return shadcn::alert("Couldn't load build", error.clone(), true);
        }
        return shadcn::card_description(
            "Lock a champion to load runes, spells, and the item path.",
        );
    };

    let (spell_d, spell_f) = yumyum_core::order_summoner_spells(
        build.summoner_spells,
        model.flash_on_f,
        model.swap_other_spells,
    );

    let matrix = match model.rune_page.as_ref() {
        Some((page, _)) => rune_matrix::render_page(
            page,
            &model.rune_catalog,
            &model.icons,
            RuneMatrixMode::Compact,
        ),
        None => rune_matrix::render_build(
            build,
            &model.rune_catalog,
            &model.icons,
            RuneMatrixMode::Compact,
        ),
    };

    div()
        .w_full()
        .min_w(px(0.))
        .overflow_x_hidden()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(format!(
                            "{} · {}",
                            build.champion_name,
                            build.role.short_label()
                        ))),
                )
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(12.))
                        .text_color(theme::muted_fg())
                        .child(t(format!(
                            "{:.1}% WR · {} games",
                            build.win_rate(),
                            build.matches
                        ))),
                ),
        )
        // Compact 2-column horizontal band: Left = Full Rune Matrix, Right = Spells + Skills + Items + Import
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(20.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(320.))
                        .p(px(12.))
                        .rounded(px(10.))
                        .bg(theme::secondary())
                        .border_1()
                        .border_color(theme::border_subtle())
                        .child(matrix),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(280.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(20.))
                                .child(spell_strip(model, spell_d, spell_f))
                                .child(skill_order_strip(&skill_line(build))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .when(!build.starting_items.is_empty(), |col| {
                                    col.child(item_strip(
                                        model,
                                        "Start",
                                        &build.starting_items,
                                        false,
                                    ))
                                })
                                .when(!build.core_items.is_empty(), |col| {
                                    col.child(item_strip(model, "Core", &build.core_items, true))
                                }),
                        )
                        .when(model.lcu_connected, |col| {
                            col.child(div().pt(px(4.)).flex().items_center().gap(px(8.)).child(
                                import_button(
                                    "draft-import-all",
                                    "Import to Client",
                                    ImportRequest::all(),
                                    ButtonVariant::Primary,
                                    cx,
                                ),
                            ))
                        }),
                ),
        )
        .into_any_element()
}

fn spell_strip(model: &DraftModel, spell_d: u32, spell_f: u32) -> AnyElement {
    let tile = |id: u32, key: &'static str| {
        let path = (id > 0)
            .then(|| model.icons.path(&IconKey::Spell(id)))
            .flatten();
        let name = summoner_spell_name(id);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .child(square_portrait(
                &Face {
                    id,
                    name: name.to_string(),
                    path,
                    loading_path: None,
                },
                32.,
                6.,
            ))
            .child(
                div()
                    .font_family(theme::mono())
                    .text_size(px(10.))
                    .text_color(theme::muted_fg())
                    .child(t(key)),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .child(t("Spells")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(tile(spell_d, "D"))
                .child(tile(spell_f, "F")),
        )
        .into_any_element()
}

fn skill_order_strip(order: &str) -> AnyElement {
    let letters: Vec<char> = order
        .chars()
        .filter(|ch| matches!(ch.to_ascii_uppercase(), 'Q' | 'W' | 'E'))
        .map(|ch| ch.to_ascii_uppercase())
        .take(3)
        .collect();
    let mut row = div().h(px(32.)).flex().items_center().gap(px(6.));
    for (idx, letter) in letters.iter().enumerate() {
        if idx > 0 {
            row = row.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::subtle_fg())
                    .child(t(">")),
            );
        }
        row = row.child(
            div()
                .w(px(24.))
                .h(px(24.))
                .rounded(px(6.))
                .bg(theme::secondary())
                .border_1()
                .border_color(theme::border_subtle())
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::mono())
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(letter.to_string())),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .child(t("Skill Order")),
        )
        .child(row)
        .into_any_element()
}

fn skill_line(build: &ChampionBuild) -> String {
    let raw = if build.skill_priority.trim().is_empty() {
        build.skill_order.as_str()
    } else {
        build.skill_priority.as_str()
    };
    skill_priority(raw)
}

fn item_strip(model: &DraftModel, title: &str, ids: &[u32], arrows: bool) -> AnyElement {
    let mut row = div().flex().items_center().flex_wrap().gap(px(6.));
    let valid: Vec<u32> = ids.iter().copied().filter(|id| *id != 0).collect();
    for (idx, id) in valid.into_iter().enumerate() {
        if arrows && idx > 0 {
            row = row.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::subtle_fg())
                    .child(t("›")),
            );
        }
        let path = model.icons.path(&IconKey::Item(id));
        row = row.child(square_portrait(
            &Face {
                id,
                name: id.to_string(),
                path,
                loading_path: None,
            },
            32.,
            6.,
        ));
    }
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .min_w(px(0.))
        .w_full()
        .child(
            div()
                .w(px(44.))
                .flex_shrink_0()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted_fg())
                .child(t(title.to_string())),
        )
        .child(row)
        .into_any_element()
}

fn import_button(
    id: &'static str,
    label: &'static str,
    request: ImportRequest,
    variant: ButtonVariant,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::button_sm(
        id,
        label,
        variant,
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.import_now(request, cx));
        }),
    )
}

fn square_portrait(face: &Face, size: f32, radius: f32) -> AnyElement {
    let occupied = face.id != 0;
    let mut tile = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::muted_bg())
        .border_1()
        .border_color(theme::image_outline())
        .flex()
        .items_center()
        .justify_center();
    if occupied {
        if let Some(path) = &face.path {
            tile = tile.child(img(path.clone()).size_full().object_fit(ObjectFit::Cover));
        } else {
            tile = tile.child(
                div()
                    .text_size(px((size * 0.42).clamp(10.0, 14.0)))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text_muted())
                    .child(t(initial(&face.name))),
            );
        }
    }
    tile.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::edge_reason;
    use yumyum_core::{DraftAnalysis, DraftQuestion, DraftStage, LaneSpotlight, TeamDraftModel};

    fn team() -> TeamDraftModel {
        TeamDraftModel {
            seats: Vec::new(),
            pairs: Vec::new(),
            bans: Vec::new(),
            picked: 0,
            meta_mean: 0.5,
            early: 0.0,
            mid: 0.0,
            late: 0.0,
            damage: 0.0,
            frontline: 0.0,
            synergy: 0.0,
            physical_share: 0.5,
            magic_share: 0.5,
        }
    }

    fn analysis(reason: Option<&str>) -> DraftAnalysis {
        DraftAnalysis {
            stage: DraftStage::Pick,
            question: DraftQuestion::Pick,
            aram: false,
            suggestions: Vec::new(),
            allies: team(),
            enemies: team(),
            axes: Vec::new(),
            win_probability: 0.6,
            verdict_reason: reason.map(str::to_string),
            insights: vec!["Strong bot synergy".into(), "You counter Ahri".into()],
            spotlight: LaneSpotlight {
                local_id: 0,
                local_name: String::new(),
                enemy_id: 0,
                enemy_name: String::new(),
                counter_win_rate: None,
                source: "none",
            },
        }
    }

    #[test]
    fn edge_reason_reads_the_verdict_line_only() {
        assert_eq!(
            edge_reason(&analysis(Some("Stronger meta picks"))),
            Some("Stronger meta picks")
        );
        assert_eq!(edge_reason(&analysis(None)), None);
    }
}
